//! Reads mail over IMAP, and changes nothing on the server.
//!
//! An [`Imap`] is one connection. It is signed in only after the certificate of the server was verified, it sends only
//! commands that read, and every wait has a limit. After an error other than [`ImapError::Rejected`], drop it and
//! connect again.
//!
//! The replies are read here and not by a library, because the usual one ends the connection at the first reply that it
//! cannot read, such as a Gmail label that the server sends as a literal.

mod folders;
#[cfg(any(test, feature = "made-up-server"))]
pub mod made_up;
mod read;
#[cfg(test)]
mod tests;

pub use folders::{utf7, Folder, Role};

use crate::{
    setup::{
        check::{connect_with, imap_password, Kind, Secure, Status},
        CheckError, Server,
    },
    web,
};
use base64::{prelude::BASE64_STANDARD, Engine};
use read::{Fetch, Source};
use std::{
    collections::{BTreeMap, BTreeSet},
    future::{pending, Future},
    ops::{ControlFlow, RangeInclusive},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::{sleep, timeout, timeout_at, Instant},
};
use tokio_rustls::{client::TlsStream, TlsConnector};
use zeroize::Zeroizing;

/// For connecting and signing in together.
const LONGEST_SIGN_IN: Duration = Duration::from_secs(60);
/// One round of waiting for news. A server can keep quiet in IDLE, and a dead connection shows only when something is
/// asked, so every round ends before a minute. That is also far below the 29 minutes of the standard and the 10 minutes
/// of Gmail.
const ROUND: Duration = Duration::from_secs(40);
/// A larger message is not loaded. Gmail takes up to 50 MB and most others less, and a whole message is held in memory.
pub const MOST_MESSAGE: u32 = 64 << 20;
/// Far more than a folder holds. A server cannot fill the memory with numbers.
const MOST_MESSAGES: usize = 1_000_000;
/// For one command whose answers are kept. A million messages with their labels stay below this.
const MOST_BYTES: usize = 256 << 20;
/// Messages in one command, which keeps the line short enough for every server.
const GROUP: usize = 500;
const BODY_GROUP: usize = 25;
/// Refused messages in one call. A server that refuses everything is not asked for every message alone.
const MOST_REFUSED: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ImapError {
    /// What can also happen when servers are set up: unreachable, certificate, refused password, busy, too slow, and so
    /// on.
    #[error(transparent)]
    Server(#[from] CheckError),
    #[error("the server does not accept the sign-in from the browser")]
    Token,
    #[error("a limit of the server for this account is used up")]
    Limit,
    #[error("the connection was lost")]
    Lost,
    #[error("the server refused the request")]
    Rejected,
}

impl ImapError {
    /// Whether to try again later. Otherwise stop, and tell the person. After [`ImapError::Token`], a new access token
    /// can help.
    pub fn retries(self) -> bool {
        use CheckError::*;
        !matches!(
            self,
            ImapError::Token
                | ImapError::Server(Certificate | NoEncryption | OldEncryption | Refused | NoPasswords | Characters)
        )
    }
}

/// How certificates are checked.
#[derive(Clone)]
pub struct Connector {
    tls: TlsConnector,
    round: Duration,
}

impl Connector {
    fn new(tls: TlsConnector) -> Connector {
        Connector { tls, round: ROUND }
    }

    /// Trusts this certificate, in DER, and no other. For tests with a server that made its own.
    #[cfg(any(test, feature = "made-up-server"))]
    pub fn trusting(root: &[u8]) -> Connector {
        use rustls::{pki_types::CertificateDer, ClientConfig, RootCertStore};
        let mut roots = RootCertStore::empty();
        let root = CertificateDer::from(root.to_vec());
        roots.add(root).expect("the certificate can be read");
        let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the provider has the default versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Connector::new(std::sync::Arc::new(config).into())
    }

    /// For tests, which cannot wait a whole round.
    #[cfg(any(test, feature = "made-up-server"))]
    pub fn with_round(self, round: Duration) -> Connector {
        Connector { round, ..self }
    }
}

impl Default for Connector {
    fn default() -> Self {
        Connector::new(web::tls().into())
    }
}

/// What proves who signs in. It has no `Debug`, so it cannot end up in a log.
#[derive(Clone, Copy)]
pub enum Auth<'a> {
    Password(&'a str),
    /// An access token of Google.
    Token(&'a str),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Offers {
    /// Gmail's ids and labels.
    pub gmail: bool,
    pub qresync: bool,
    pub condstore: bool,
    pub idle: bool,
}

/// What is stored about a folder from the last time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub uid_validity: u32,
    pub mod_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// When this differs from the stored one, every stored number of the folder is worthless.
    pub uid_validity: u32,
    /// Store it only after all changes up to it are stored.
    pub mod_seq: Option<u64>,
    pub exists: u32,
    /// What changed since [`Known`]. Only with QRESYNC, and only while the numbers still count.
    pub since: Option<Since>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Since {
    pub changes: Changes,
    /// Numbers that are gone. A range can also cover numbers that never existed.
    pub gone: Vec<RangeInclusive<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub uid: u32,
    /// Such as `\Seen`.
    pub flags: Vec<String>,
    /// Only for Gmail. System labels keep their names, such as `\Inbox`.
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub changed: Vec<State>,
    /// Changed, but the reply could not be read in full. Ask for these again.
    pub unread: Vec<u32>,
    /// A reply could not be read at all. Then do not store the new `mod_seq`, and compare the whole folder.
    pub lost: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub uid: u32,
    /// When the server received it, in seconds since 1970.
    pub received: i64,
    pub size: u32,
    pub flags: Vec<String>,
    pub gmail: Option<Gmail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gmail {
    pub id: u64,
    pub thread: u64,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub got: Vec<Detail>,
    /// The server does not give these. Try them again later.
    pub refused: Vec<u32>,
    /// Asked for, and not fully arrived. Some may be gone from the server.
    pub missing: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Messages {
    /// Above [`MOST_MESSAGE`], and not loaded.
    pub too_large: Vec<u32>,
    pub refused: Vec<u32>,
    pub missing: Vec<u32>,
}

pub struct Imap {
    stream: BufReader<TlsStream<TcpStream>>,
    offers: Offers,
    tag: u32,
    /// A command did not finish, so what arrives now cannot be matched to a question.
    broken: bool,
    /// The server mentioned a change since the folder was opened or its numbers were asked for.
    news: bool,
    round: Duration,
}

impl std::fmt::Debug for Imap {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Imap")
    }
}

impl Imap {
    /// Connects, signs in, and asks what the server offers.
    pub async fn connect(
        connector: &Connector,
        server: &Server,
        name: &str,
        auth: Auth<'_>,
    ) -> Result<Imap, ImapError> {
        let (Auth::Password(secret) | Auth::Token(secret)) = auth;
        if name.is_empty() || [name, secret].iter().any(|text| text.contains(['\0', '\r', '\n'])) {
            return Err(CheckError::Characters.into());
        }
        let work = async {
            let mut wire = connect_with(server, Kind::Imap, &connector.tls).await?;
            sign_in(&mut wire, name, auth).await?;
            Ok::<_, ImapError>(wire.into_stream())
        };
        let stream = timeout(LONGEST_SIGN_IN, work)
            .await
            .map_err(|_| CheckError::TooSlow)??;
        let mut imap = Imap {
            stream,
            offers: Offers::default(),
            tag: 0,
            broken: false,
            news: false,
            round: connector.round,
        };
        let mut words = BTreeSet::new();
        imap.command("CAPABILITY", |reply| {
            if let Some(list) = reply.strip_prefix(b"CAPABILITY ") {
                words.extend(String::from_utf8_lossy(list).split(' ').map(str::to_uppercase));
            }
        })
        .await?;
        let has = |word: &str| words.contains(word);
        imap.offers = Offers {
            gmail: has("X-GM-EXT-1"),
            qresync: has("QRESYNC"),
            condstore: has("CONDSTORE") || has("QRESYNC"),
            idle: has("IDLE"),
        };
        if imap.offers.qresync {
            match imap.command("ENABLE QRESYNC", |_| {}).await {
                Err(ImapError::Rejected) => imap.offers.qresync = false,
                other => other?,
            }
        }
        Ok(imap)
    }

    pub fn offers(&self) -> Offers {
        self.offers
    }

    pub async fn folders(&mut self) -> Result<Vec<Folder>, ImapError> {
        let mut listed = vec![];
        self.command("LIST \"\" \"*\"", |reply| {
            if listed.len() < folders::MOST_FOLDERS {
                listed.extend(folders::listed(reply));
            }
        })
        .await?;
        Ok(folders::with_roles(listed, self.offers.gmail))
    }

    /// Opens a folder for reading only.
    pub async fn open(&mut self, path: &str, known: Option<Known>) -> Result<Opened, ImapError> {
        let how = match known {
            Some(k) if self.offers.qresync && k.mod_seq > 0 => {
                format!(" (QRESYNC ({} {}))", k.uid_validity, k.mod_seq)
            }
            _ if self.offers.condstore => " (CONDSTORE)".into(),
            _ => String::new(),
        };
        let path = path.replace('\\', "\\\\").replace('"', "\\\"");
        let gmail = self.offers.gmail;
        let (mut validity, mut mod_seq, mut exists, mut since) = (None, None, None, Since::default());
        self.command(&format!("EXAMINE \"{path}\"{how}"), |reply| {
            if reply.starts_with(b"OK [CLOSED]") {
                // What came before was about the folder that was open until now.
                since = Since::default();
            } else if let Some(value) = read::code(reply, "UIDVALIDITY") {
                validity = u32::try_from(value).ok();
            } else if let Some(value) = read::code(reply, "HIGHESTMODSEQ") {
                mod_seq = Some(value);
            } else if let Some(count) = read::exists(reply) {
                exists = Some(count);
            } else if let Some(gone) = read::vanished(reply) {
                match gone {
                    Some(gone) if since.gone.len() + gone.len() <= MOST_MESSAGES => since.gone.extend(gone),
                    _ => since.changes.lost = true,
                }
            } else if let Some(fetch) = read::fetch(reply) {
                add_change(&mut since.changes, fetch, gmail);
            }
        })
        .await?;
        // What EXISTS said here is the state of the folder, and not news.
        self.news = false;
        let uid_validity = validity.ok_or(CheckError::Unexpected)?;
        // Without it, a folder with mail could look empty.
        let exists = exists.ok_or(CheckError::Unexpected)?;
        let counts = known.is_some_and(|k| k.uid_validity == uid_validity && k.mod_seq > 0);
        Ok(Opened {
            uid_validity,
            mod_seq,
            exists,
            since: (self.offers.qresync && counts).then_some(since),
        })
    }

    /// Flags and labels that changed after `mod_seq`, in the open folder. Needs CONDSTORE, and says nothing about
    /// deletions.
    pub async fn changes_since(&mut self, mod_seq: u64) -> Result<Changes, ImapError> {
        self.states_with(&format!(" (CHANGEDSINCE {mod_seq})")).await
    }

    /// Flags and labels of every message in the open folder, for a full comparison.
    pub async fn states(&mut self) -> Result<Changes, ImapError> {
        self.states_with("").await
    }

    async fn states_with(&mut self, modifier: &str) -> Result<Changes, ImapError> {
        let gmail = self.offers.gmail;
        let labels = if gmail { " X-GM-LABELS" } else { "" };
        let mut changes = Changes::default();
        self.command(&format!("UID FETCH 1:* (UID FLAGS{labels}){modifier}"), |reply| {
            if let Some(fetch) = read::fetch(reply) {
                add_change(&mut changes, fetch, gmail);
            }
        })
        .await?;
        Ok(changes)
    }

    /// The numbers of all messages in the open folder, in order.
    pub async fn numbers(&mut self) -> Result<Vec<u32>, ImapError> {
        self.news = false;
        let (mut all, mut answered, mut bad) = (BTreeSet::new(), false, false);
        self.command("UID SEARCH ALL", |reply| {
            if let Some(found) = read::search(reply) {
                answered = true;
                match found {
                    Some(found) if all.len() + found.len() <= MOST_MESSAGES => all.extend(found),
                    _ => bad = true,
                }
            }
        })
        .await?;
        // Without an answer that can be read, the folder would look empty, and its mail would be removed.
        if !answered || bad {
            self.broken = true;
            return Err(CheckError::Unexpected.into());
        }
        Ok(all.into_iter().collect())
    }

    /// Dates, sizes, flags, and for Gmail ids and labels.
    pub async fn details(&mut self, uids: &[u32]) -> Result<Details, ImapError> {
        let gmail = self.offers.gmail;
        let more = if gmail {
            " X-GM-MSGID X-GM-THRID X-GM-LABELS"
        } else {
            ""
        };
        let mut got = BTreeMap::new();
        let items = format!("UID FLAGS INTERNALDATE RFC822.SIZE{more}");
        let (refused, missing) = self
            .groups(uids, GROUP, &items, |uid, fetch| {
                let (Some(received), Some(size), Some(flags)) = (fetch.date, fetch.size, fetch.flags) else {
                    return ControlFlow::Continue(false);
                };
                let gmail = match (gmail, fetch.id, fetch.thread, fetch.labels) {
                    (false, ..) => None,
                    (true, Some(id), Some(thread), Some(labels)) => Some(Gmail { id, thread, labels }),
                    (true, ..) => return ControlFlow::Continue(false),
                };
                let detail = Detail {
                    uid,
                    received,
                    size,
                    flags,
                    gmail,
                };
                got.insert(uid, detail);
                ControlFlow::Continue(true)
            })
            .await?;
        Ok(Details {
            got: got.into_values().collect(),
            refused,
            missing,
        })
    }

    /// Whole messages, each given to `take` as soon as it arrives. The groups are asked for in the order of `uids`.
    /// If `take` returns false, nothing more is loaded, the result is an error, and the connection is of no use any
    /// more.
    pub async fn messages(
        &mut self,
        uids: &[u32],
        mut take: impl FnMut(u32, &[u8]) -> bool,
    ) -> Result<Messages, ImapError> {
        let mut sizes = BTreeMap::new();
        let (mut refused, mut missing) = self
            .groups(uids, GROUP, "UID RFC822.SIZE", |uid, fetch| {
                ControlFlow::Continue(fetch.size.map(|size| sizes.insert(uid, size)).is_some())
            })
            .await?;
        let fits = |uid: &u32| sizes.get(uid).is_some_and(|size| *size <= MOST_MESSAGE);
        let too_large = uids
            .iter()
            .filter(|uid| sizes.contains_key(uid) && !fits(uid))
            .copied()
            .collect();
        let wanted: Vec<u32> = uids.iter().filter(|uid| fits(uid)).copied().collect();
        let (more_refused, more_missing) = self
            .groups(&wanted, BODY_GROUP, "UID BODY.PEEK[]", |uid, fetch| match fetch.body {
                Some(body) if take(uid, &body) => ControlFlow::Continue(true),
                Some(_) => ControlFlow::Break(()),
                None => ControlFlow::Continue(false),
            })
            .await?;
        refused.extend(more_refused);
        missing.extend(more_missing);
        Ok(Messages {
            too_large,
            refused,
            missing,
        })
    }

    /// Fetches `items` for `uids`. `take` says whether a reply held all of them. Gives the numbers that the server
    /// refused, and those that did not fully arrive.
    async fn groups(
        &mut self,
        uids: &[u32],
        most: usize,
        items: &str,
        mut take: impl FnMut(u32, Fetch) -> ControlFlow<(), bool>,
    ) -> Result<(Vec<u32>, Vec<u32>), ImapError> {
        let mut parts: Vec<Vec<u32>> = uids.chunks(most).rev().map(<[u32]>::to_vec).collect();
        let (mut got, mut refused) = (BTreeSet::new(), vec![]);
        while let Some(mut part) = parts.pop() {
            part.retain(|uid| *uid > 0 && !got.contains(uid));
            part.sort_unstable();
            part.dedup();
            if part.is_empty() {
                continue;
            }
            let command = format!("UID FETCH {} ({items})", ranges(&part));
            let result = self
                .command_until(&command, |reply| {
                    let Some(Some(fetch)) = read::fetch(reply) else {
                        return ControlFlow::Continue(());
                    };
                    if let Some(uid) = fetch.uid {
                        if part.binary_search(&uid).is_ok() && !got.contains(&uid) && take(uid, fetch)? {
                            got.insert(uid);
                        }
                    }
                    ControlFlow::Continue(())
                })
                .await;
            match result {
                Ok(()) => {}
                // A server can refuse a whole group for one message in it. Smaller groups find that one.
                Err(ImapError::Rejected) if refused.len() < MOST_REFUSED => {
                    part.retain(|uid| !got.contains(uid));
                    if let [uid] = part[..] {
                        refused.push(uid);
                    } else {
                        let (first, second) = part.split_at(part.len() / 2);
                        parts.extend([second.to_vec(), first.to_vec()]);
                    }
                }
                Err(ImapError::Rejected) => {}
                Err(error) => return Err(error),
            }
        }
        let mut seen: BTreeSet<u32> = got.into_iter().chain(refused.iter().copied()).collect();
        let missing = uids.iter().filter(|uid| seen.insert(**uid)).copied().collect();
        Ok((refused, missing))
    }

    /// Waits one round, less than a minute, for the server to mention a change in the open folder. Call it again and
    /// again.
    pub async fn wait(&mut self) -> Result<bool, ImapError> {
        self.wait_until(pending()).await
    }

    /// Like [`Imap::wait`], and ends early when `stop` does. The connection stays good, which it would not if the
    /// future of `wait` were dropped.
    pub async fn wait_until(&mut self, stop: impl Future<Output = ()>) -> Result<bool, ImapError> {
        if !self.news && self.offers.idle {
            self.idle(stop).await?;
        } else if !self.news {
            let round = self.round;
            tokio::select! {
                () = stop => {}
                () = sleep(round) => {
                    let mut flags = false;
                    self.command("NOOP", |reply| flags |= read::fetch(reply).is_some())
                        .await?;
                    self.news |= flags;
                }
            }
        }
        Ok(std::mem::take(&mut self.news))
    }

    async fn idle(&mut self, stop: impl Future<Output = ()>) -> Result<(), ImapError> {
        let tag = self.send("IDLE").await?;
        loop {
            let reply = self.stream.response().await?;
            if reply.starts_with(b"+") {
                break;
            }
            let reply = reply.strip_prefix(b"* ").ok_or(ImapError::Rejected)?;
            self.note(reply)?;
        }
        let end = Instant::now() + self.round;
        tokio::pin!(stop);
        while !self.news {
            // Waiting for the first byte can be given up without losing any of the reply.
            let first = tokio::select! {
                () = &mut stop => break,
                first = timeout_at(end, self.stream.fill_buf()) => first,
            };
            match first {
                Err(_) => break,
                Ok(Ok(bytes)) if !bytes.is_empty() => {}
                Ok(_) => return Err(ImapError::Lost),
            }
            let reply = self.stream.response().await?;
            if let Some(reply) = reply.strip_prefix(b"* ") {
                self.note(reply)?;
            }
        }
        self.write("DONE").await?;
        let mut flags = false;
        self.finish(tag, MOST_BYTES, |reply| {
            flags |= read::fetch(reply).is_some();
            ControlFlow::Continue(())
        })
        .await?;
        self.news |= flags;
        Ok(())
    }

    /// For a reply that nobody asked for.
    fn note(&mut self, reply: &[u8]) -> Result<(), ImapError> {
        if let Some(why) = reply.strip_prefix(b"BYE") {
            return Err(trouble(why).unwrap_or(ImapError::Lost));
        }
        self.news |= read::mentions(reply) || read::fetch(reply).is_some();
        Ok(())
    }

    /// Runs one command, and gives every reply to `on`, without its `* `.
    async fn command(&mut self, command: &str, mut on: impl FnMut(&[u8])) -> Result<(), ImapError> {
        self.command_until(command, |reply| {
            on(reply);
            ControlFlow::Continue(())
        })
        .await
    }

    /// Like `command`, and gives the connection up when `on` says so.
    async fn command_until(
        &mut self,
        command: &str,
        on: impl FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<(), ImapError> {
        // Messages are handed on as they arrive. Everything else is kept, so it has a limit.
        let most = match command.contains("BODY.PEEK[]") {
            true => usize::MAX,
            false => MOST_BYTES,
        };
        let tag = self.send(command).await?;
        self.finish(tag, most, on).await
    }

    async fn send(&mut self, command: &str) -> Result<u32, ImapError> {
        if self.broken {
            return Err(ImapError::Lost);
        }
        self.tag += 1;
        self.write(&format!("h{} {command}", self.tag)).await?;
        Ok(self.tag)
    }

    /// The only place that sends after the sign-in.
    async fn write(&mut self, line: &str) -> Result<(), ImapError> {
        if !only_reads(line) {
            return Err(CheckError::Unexpected.into());
        }
        // Until the answer is complete.
        self.broken = true;
        let line = format!("{line}\r\n");
        let work = async {
            self.stream.write_all(line.as_bytes()).await?;
            self.stream.flush().await
        };
        timeout(read::PATIENCE, work)
            .await
            .map_err(|_| CheckError::TooSlow)?
            .map_err(|_| ImapError::Lost)
    }

    async fn finish(
        &mut self,
        tag: u32,
        most: usize,
        mut on: impl FnMut(&[u8]) -> ControlFlow<()>,
    ) -> Result<(), ImapError> {
        let tag = format!("h{tag} ");
        let mut bytes = 0usize;
        for _ in 0..2 * MOST_MESSAGES {
            let reply = self.stream.response().await?;
            bytes = bytes.saturating_add(reply.len());
            if bytes > most {
                break;
            }
            if let Some(reply) = reply.strip_prefix(b"* ") {
                if let Some(why) = reply.strip_prefix(b"BYE") {
                    return Err(trouble(why).unwrap_or(ImapError::Lost));
                }
                self.news |= read::mentions(reply);
                if on(reply).is_break() {
                    // The rest of the answer is still on the way, so `broken` stays.
                    return Err(ImapError::Lost);
                }
            } else if let Some(end) = reply.strip_prefix(tag.as_bytes()) {
                self.broken = false;
                return match end.split(|b| *b == b' ').next() {
                    Some(word) if word.eq_ignore_ascii_case(b"OK") => Ok(()),
                    Some(word) if word.eq_ignore_ascii_case(b"NO") => Err(trouble(end).unwrap_or(ImapError::Rejected)),
                    _ => Err(CheckError::Unexpected.into()),
                };
            }
        }
        Err(CheckError::Unexpected.into())
    }
}

async fn sign_in(wire: &mut Secure, name: &str, auth: Auth<'_>) -> Result<(), ImapError> {
    let (status, lines) = match auth {
        Auth::Password(password) => imap_password(wire, name, password).await?,
        Auth::Token(token) => {
            let (mut status, mut lines) = wire.imap("AUTHENTICATE XOAUTH2").await?;
            if status == Status::GoOn {
                wire.send(&xoauth2(name, token)).await?;
                (status, lines) = wire.imap_answer().await?;
            }
            // Google says first what is wrong, and then waits for an empty line.
            if status == Status::GoOn {
                wire.send("").await?;
                (status, lines) = wire.imap_answer().await?;
            }
            (status, lines)
        }
    };
    let said = lines.join("\n");
    match (status, auth) {
        (Status::Ok, _) => Ok(()),
        (Status::No, Auth::Password(_)) => Err(trouble(said.as_bytes()).unwrap_or(CheckError::Refused.into())),
        (Status::No, Auth::Token(_)) => Err(trouble(said.as_bytes()).unwrap_or(ImapError::Token)),
        _ => Err(CheckError::Unexpected.into()),
    }
}

fn xoauth2(name: &str, token: &str) -> Zeroizing<String> {
    // All the space at once, because a text that grows leaves copies of the token behind.
    let mut all = Zeroizing::new(String::with_capacity(name.len() + token.len() + 32));
    for part in ["user=", name, "\x01auth=Bearer ", token, "\x01\x01"] {
        all.push_str(part);
    }
    let mut encoded = Zeroizing::new(String::with_capacity(all.len().div_ceil(3) * 4));
    BASE64_STANDARD.encode_string(all.as_bytes(), &mut encoded);
    encoded
}

/// What the words of a server say about trying again. Gmail has no codes for some of these.
fn trouble(text: &[u8]) -> Option<ImapError> {
    let text = String::from_utf8_lossy(text).to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if says(&["overquota", "exceeded", "bandwidth limit"]) {
        Some(ImapError::Limit)
    } else if says(&["[unavailable]", "[inuse]", "[limit]", "too many"]) {
        Some(CheckError::Busy.into())
    } else {
        None
    }
}

/// True for the few commands that only read. Nothing can hide behind a line break.
fn only_reads(line: &str) -> bool {
    let line = line.to_uppercase();
    if line.contains(char::is_control) {
        return false;
    }
    if line == "DONE" {
        return true;
    }
    let Some((_, command)) = line.split_once(' ') else {
        return false;
    };
    if let Some(what) = command.strip_prefix("UID FETCH ") {
        // BODY[, BINARY[, and RFC822 mark a message as read. BODY.PEEK[] and RFC822.SIZE do not.
        return !what.contains("BODY[")
            && !what.contains("BINARY")
            && !what.replace("RFC822.SIZE", "").contains("RFC822");
    }
    ["CAPABILITY", "ENABLE QRESYNC", "NOOP", "IDLE", "UID SEARCH ALL"].contains(&command)
        || ["LIST ", "EXAMINE "].iter().any(|start| command.starts_with(start))
}

/// Numbers that follow each other become one range, so that commands stay short. No range covers a number that is not
/// wanted.
fn ranges(sorted: &[u32]) -> String {
    let mut all: Vec<(u32, u32)> = vec![];
    for &uid in sorted {
        match all.last_mut() {
            Some((_, end)) if end.checked_add(1) == Some(uid) => *end = uid,
            _ => all.push((uid, uid)),
        }
    }
    let text = |(start, end): &(u32, u32)| match start == end {
        true => start.to_string(),
        false => format!("{start}:{end}"),
    };
    all.iter().map(text).collect::<Vec<_>>().join(",")
}

/// A change counts only when it names the flags, and for Gmail the labels. `None` is a reply that could not be read.
fn add_change(changes: &mut Changes, fetch: Option<Fetch>, gmail: bool) {
    let Some(Fetch {
        uid: Some(uid),
        flags,
        labels,
        ..
    }) = fetch
    else {
        changes.lost = true;
        return;
    };
    if changes.changed.len() + changes.unread.len() >= MOST_MESSAGES {
        changes.lost = true;
        return;
    }
    match (flags, labels) {
        (Some(flags), labels) if labels.is_some() || !gmail => changes.changed.push(State {
            uid,
            flags,
            labels: labels.unwrap_or_default(),
        }),
        _ => changes.unread.push(uid),
    }
}
