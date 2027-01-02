//! A made-up mail server on this computer, for tests. It acts like Gmail or like a plainer server, and can be worse
//! than both.
//!
//! Change [`State`] through [`MadeUp::state`] to set up a fault. [`MadeUp::arrive`], [`MadeUp::change`], and
//! [`MadeUp::delete`] do what a person does elsewhere, and tell open connections.

use super::{Auth, Connector, Imap, ImapError};
use crate::setup::{Login, Security, Server};
use base64::{prelude::BASE64_STANDARD, Engine};
use rustls::{pki_types::CertificateDer, ServerConfig};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::broadcast::{self, Receiver},
};
use tokio_rustls::TlsAcceptor;

pub const NAME: &str = "sam@example.com";
pub const PASSWORD: &str = "made-up password";
pub const TOKEN: &str = "made-up-token";
pub const ALL_MAIL: &str = "[Gmail]/All Mail";

#[derive(Debug, Clone)]
pub struct Mail {
    pub id: u64,
    pub thread: u64,
    /// As the server writes them, so that a test can make odd ones.
    pub labels: Vec<String>,
    pub flags: Vec<String>,
    pub date: String,
    pub body: Vec<u8>,
    /// Said instead of the true size.
    pub size: Option<u32>,
    pub mod_seq: u64,
}

impl Mail {
    /// The body holds lines that look like replies.
    pub fn new(uid: u32) -> Mail {
        let trap = "h1 OK fake\r\n* 5 EXISTS\r\n)\r\n* BYE\r\n{3}\r\n";
        let text = "text ".repeat(uid as usize % 40);
        Mail {
            id: 1_278_455_344_230_334_865 + u64::from(uid),
            thread: 1_278_455_344_230_000_000 + u64::from(uid / 3),
            labels: vec!["\"\\\\Inbox\"".into(), "\"Trip \\\"plans\\\"\"".into()],
            flags: vec![],
            date: "17-Jul-1996 02:44:25 -0700".into(),
            body: format!("Message-ID: <{uid}@example.com>\r\nSubject: Number {uid}\r\n\r\n{trap}{text}\r\n")
                .into_bytes(),
            size: None,
            mod_seq: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MadeFolder {
    pub path: String,
    /// Such as `\All \HasNoChildren`.
    pub marks: String,
    pub validity: u32,
    pub mail: BTreeMap<u32, Mail>,
    gone: Vec<(u32, u64)>,
}

impl MadeFolder {
    pub fn new(path: &str, marks: &str, count: u32) -> MadeFolder {
        MadeFolder {
            path: path.into(),
            marks: marks.into(),
            validity: 7,
            mail: (1..=count).map(|n| (n * 2, Mail::new(n * 2))).collect(),
            gone: vec![],
        }
    }
}

/// What happens on the server.
pub type Change = fn(&mut State);

#[derive(Debug, Clone)]
pub struct State {
    pub gmail: bool,
    pub qresync: bool,
    pub condstore: bool,
    pub idle: bool,
    pub folders: Vec<MadeFolder>,
    pub mod_seq: u64,
    /// Every command that arrived, without its tag. Passwords and tokens are not commands.
    pub commands: Vec<String>,
    /// Ends the connection after this many more bytes, once.
    pub cut: Option<usize>,
    /// How many bytes each reply had.
    pub sent: Vec<usize>,
    /// A FETCH that includes one of these is refused after half of the others.
    pub refused: BTreeSet<u32>,
    /// Their flags come under a name that nobody knows.
    pub partial: BTreeSet<u32>,
    /// Their reply does not close its list.
    pub broken: BTreeSet<u32>,
    /// A FETCH of `hangs_up_at` that includes one of these sends what comes before it, says BYE, and ends the
    /// connection, as Dovecot does for a message that it cannot read.
    pub hangs_up: BTreeSet<u32>,
    pub hangs_up_at: &'static str,
    /// Says EXISTS at each IDLE, also when nothing arrived.
    pub nags: bool,
    /// Offers IDLE and refuses it.
    pub no_idle: bool,
    /// Opening a folder says NOMODSEQ.
    pub no_mod_seq: bool,
    /// A search, and a FETCH from number 1, do only this many of the highest numbers (RFC 9738).
    pub message_limit: Option<usize>,
    /// A FETCH ends the connection with the words of a daily limit.
    pub over_limit: bool,
    /// A sign-in is refused because there are too many connections.
    pub full: bool,
    /// Commands get no answer.
    pub mute: bool,
    /// IDLE says nothing until it ends.
    pub quiet: bool,
    /// For a command that starts with the first text, the second is all that comes before its end. One that starts with
    /// `NO ` or `BAD ` is the end itself.
    pub answers: Vec<(&'static str, String)>,
    pub fails: Option<Fails>,
    /// A command was left without an end.
    pub stalled: bool,
    /// After this many more commands, this happens on the server, once, before the next one is answered.
    pub then: Option<(usize, Change)>,
}

/// A fault at the commands for the folder `path` that hold `at`: `EXAMINE`, `INTERNALDATE`, or `BODY.PEEK[]`. With
/// `uid`, only a FETCH that includes this number, after what comes before it.
#[derive(Debug, Clone)]
pub struct Fails {
    pub at: &'static str,
    pub path: String,
    pub uid: Option<u32>,
    pub how: How,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Ends the connection without a word.
    Drop,
    /// Says BYE with these words, and ends the connection.
    Bye(&'static str),
    /// Says nothing more.
    Stall,
    /// Starts a reply above every limit.
    TooLarge,
    /// This is the end of the command.
    Says(&'static str),
}

impl State {
    /// A Gmail account with `count` messages in All Mail.
    pub fn gmail(count: u32) -> State {
        State {
            gmail: true,
            qresync: false,
            condstore: true,
            idle: true,
            folders: vec![
                MadeFolder::new("INBOX", "\\HasNoChildren", 0),
                MadeFolder::new("[Gmail]", "\\HasChildren \\Noselect", 0),
                MadeFolder::new(ALL_MAIL, "\\All \\HasNoChildren", count),
                MadeFolder::new("[Gmail]/Spam", "\\HasNoChildren \\Junk", 0),
                MadeFolder::new("[Gmail]/Trash", "\\HasNoChildren \\Trash", 0),
            ],
            mod_seq: 1,
            commands: vec![],
            cut: None,
            sent: vec![],
            refused: BTreeSet::new(),
            partial: BTreeSet::new(),
            broken: BTreeSet::new(),
            hangs_up: BTreeSet::new(),
            hangs_up_at: "BODY.PEEK[]",
            nags: false,
            no_idle: false,
            no_mod_seq: false,
            message_limit: None,
            over_limit: false,
            full: false,
            mute: false,
            quiet: false,
            answers: vec![],
            fails: None,
            stalled: false,
            then: None,
        }
    }

    /// A server without what Gmail adds, with `count` messages in the inbox.
    pub fn plain(count: u32) -> State {
        State {
            gmail: false,
            condstore: false,
            folders: vec![
                MadeFolder::new("INBOX", "\\HasNoChildren", count),
                MadeFolder::new("Sent", "\\HasNoChildren \\Sent", 0),
                MadeFolder::new("Archive", "\\HasNoChildren \\Archive", 0),
                MadeFolder::new("Trash", "\\HasNoChildren \\Trash", 0),
            ],
            ..State::gmail(0)
        }
    }

    pub fn folder(&mut self, path: &str) -> &mut MadeFolder {
        self.folders
            .iter_mut()
            .find(|f| f.path == path)
            .expect("the folder exists")
    }
}

pub struct MadeUp {
    state: Arc<Mutex<State>>,
    news: broadcast::Sender<String>,
    port: u16,
    root: CertificateDer<'static>,
}

impl MadeUp {
    pub async fn start(state: State) -> MadeUp {
        let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let root: CertificateDer<'static> = made.cert.der().clone();
        let config = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![root.clone()], made.signing_key.serialize_der().try_into().unwrap())
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(state));
        let news = broadcast::channel(64).0;
        let (shared, tell) = (state.clone(), news.clone());
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (acceptor, shared, news) = (acceptor.clone(), shared.clone(), tell.subscribe());
                tokio::spawn(async move {
                    if let Ok(stream) = acceptor.accept(stream).await {
                        serve(stream, shared, news).await;
                    }
                });
            }
        });
        MadeUp {
            state,
            news,
            port,
            root,
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn server(&self) -> Server {
        Server {
            host: "127.0.0.1".into(),
            port: self.port,
            security: Security::Tls,
            login: Login::Address,
        }
    }

    /// Trusts the certificate of this server, and no other.
    pub fn connector(&self) -> Connector {
        Connector::trusting(&self.root)
    }

    pub async fn connect(&self) -> Result<Imap, ImapError> {
        Imap::connect(&self.connector(), &self.server(), NAME, Auth::Password(PASSWORD)).await
    }

    /// New mail in a folder. Gives its number.
    pub fn arrive(&self, path: &str) -> u32 {
        let mut state = self.state();
        let uid = state.arrive(path);
        let _ = self
            .news
            .send(format!("* {} EXISTS\r\n", state.folder(path).mail.len()));
        uid
    }

    pub fn change(&self, path: &str, uid: u32, change: impl FnOnce(&mut Mail)) {
        let mut state = self.state();
        state.change(path, uid, change);
        let flags = state.folder(path).mail[&uid].flags.join(" ");
        let _ = self.news.send(format!("* 1 FETCH (UID {uid} FLAGS ({flags}))\r\n"));
    }

    pub fn delete(&self, path: &str, uid: u32) {
        self.state().delete(path, uid);
        let _ = self.news.send("* 1 EXPUNGE\r\n".to_string());
    }

    /// Moves a message, which keeps everything but its number. Gives the new one.
    pub fn move_mail(&self, from: &str, uid: u32, to: &str) -> u32 {
        let new = self.state().move_mail(from, uid, to);
        let _ = self.news.send("* 1 EXPUNGE\r\n".to_string());
        new
    }

    /// Gives every message of a folder a new number, under a new UIDVALIDITY.
    pub fn renumber(&self, path: &str) {
        self.state().renumber(path);
    }
}

/// What people do elsewhere. `MadeUp` also tells a client that waits.
impl State {
    pub fn arrive(&mut self, path: &str) -> u32 {
        self.mod_seq += 1;
        let mod_seq = self.mod_seq;
        let mail = &mut self.folder(path).mail;
        let uid = mail.keys().last().map_or(1, |last| last + 3);
        let new = Mail::new(uid);
        mail.insert(uid, Mail { mod_seq, ..new });
        uid
    }

    pub fn change(&mut self, path: &str, uid: u32, change: impl FnOnce(&mut Mail)) {
        self.mod_seq += 1;
        let mod_seq = self.mod_seq;
        let mail = self.folder(path).mail.get_mut(&uid).expect("the message exists");
        change(mail);
        mail.mod_seq = mod_seq;
    }

    pub fn delete(&mut self, path: &str, uid: u32) -> Mail {
        self.mod_seq += 1;
        let mod_seq = self.mod_seq;
        let folder = self.folder(path);
        folder.gone.push((uid, mod_seq));
        folder.mail.remove(&uid).expect("the message exists")
    }

    pub fn move_mail(&mut self, from: &str, uid: u32, to: &str) -> u32 {
        let mail = self.delete(from, uid);
        let mod_seq = self.mod_seq;
        let there = &mut self.folder(to).mail;
        let new = there.keys().last().map_or(1, |last| last + 3);
        there.insert(new, Mail { mod_seq, ..mail });
        new
    }

    pub fn renumber(&mut self, path: &str) {
        self.mod_seq += 1;
        let folder = self.folder(path);
        folder.validity += 1;
        let mail = std::mem::take(&mut folder.mail);
        folder.mail = mail.into_iter().map(|(uid, mail)| (uid + 1000, mail)).collect();
        folder.gone.clear();
    }
}

/// Sends, unless the connection is to be cut on the way. Returns whether it goes on.
async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    state: &Mutex<State>,
    bytes: &[u8],
) -> bool {
    let cut = {
        let mut state = state.lock().unwrap();
        state.sent.push(bytes.len());
        match state.cut {
            Some(left) if left < bytes.len() => {
                state.cut = None;
                Some(left)
            }
            Some(left) => {
                state.cut = Some(left - bytes.len());
                None
            }
            None => None,
        }
    };
    let part = &bytes[..cut.unwrap_or(bytes.len())];
    let sent = stream.write_all(part).await.is_ok() && stream.flush().await.is_ok();
    if cut.is_some() {
        close(stream).await;
    }
    sent && cut.is_none()
}

/// Reads until the other side leaves, so that what was sent is not thrown away with the connection.
async fn close<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut BufReader<S>) {
    let _ = stream.shutdown().await;
    while stream.read(&mut [0; 4096]).await.is_ok_and(|length| length > 0) {}
}

async fn line<S: AsyncRead + Unpin>(stream: &mut BufReader<S>) -> Option<String> {
    let mut line = String::new();
    let length = stream.read_line(&mut line).await.ok()?;
    (length > 0).then(|| line.trim_end_matches(['\r', '\n']).to_string())
}

async fn serve<S: AsyncRead + AsyncWrite + Unpin>(stream: S, state: Arc<Mutex<State>>, mut news: Receiver<String>) {
    let mut stream = BufReader::new(stream);
    if !send(&mut stream, &state, b"* OK ready\r\n").await {
        return;
    }
    let mut open = String::new();
    let mut validity = None;
    while let Some(full) = line(&mut stream).await {
        let Some((tag, command)) = full.split_once(' ') else {
            return;
        };
        let up = command.to_uppercase();
        let (mute, answer, lost) = {
            let mut state = state.lock().unwrap();
            state.commands.push(command.to_string());
            match state.then.take() {
                Some((0, change)) => change(&mut state),
                Some((left, change)) => state.then = Some((left - 1, change)),
                None => {}
            }
            let answer = state.answers.iter().find(|a| command.starts_with(a.0));
            let now = state.folders.iter().find(|one| one.path == open);
            let lost = validity.is_some() && now.map(|one| one.validity) != validity;
            (state.mute, answer.map(|a| a.1.clone()), lost)
        };
        // No server goes on with a folder that was deleted or numbered again while it was open.
        if lost {
            send(&mut stream, &state, b"* BYE The folder changed.\r\n").await;
            return close(&mut stream).await;
        }
        if mute {
            continue;
        }
        let mut out = vec![];
        let limit_code;
        let mut end = "OK done";
        let mut fails = None;
        let said;
        if let Some(answer) = answer {
            if answer.starts_with("NO ") || answer.starts_with("BAD ") {
                said = answer;
                end = &said;
            } else {
                out = answer.into_bytes();
            }
        } else if up == "CAPABILITY" {
            let state = state.lock().unwrap();
            let offered = [
                (state.gmail, " X-GM-EXT-1"),
                (state.condstore, " CONDSTORE"),
                (state.qresync, " QRESYNC"),
                (state.idle, " IDLE"),
            ];
            let offered: String = offered.iter().filter(|o| o.0).map(|o| o.1).collect();
            out = format!("* CAPABILITY IMAP4rev1 AUTH=PLAIN AUTH=XOAUTH2 ENABLE{offered}\r\n").into_bytes();
        } else if let Some(way) = up.strip_prefix("AUTHENTICATE ") {
            if !send(&mut stream, &state, b"+ \r\n").await {
                return;
            }
            let Some(given) = line(&mut stream).await else {
                return;
            };
            let expected = match way {
                "PLAIN" => format!("\0{NAME}\0{PASSWORD}"),
                _ => format!("user={NAME}\x01auth=Bearer {TOKEN}\x01\x01"),
            };
            if state.lock().unwrap().full {
                end = "NO [ALERT] Too many simultaneous connections. (Failure)";
            } else if given != BASE64_STANDARD.encode(expected) {
                if way == "XOAUTH2" {
                    let why = b"+ eyJzdGF0dXMiOiI0MDAifQ==\r\n";
                    if !send(&mut stream, &state, why).await || line(&mut stream).await.is_none() {
                        return;
                    }
                }
                end = "NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)";
            }
        } else if up.starts_with("LIST ") {
            for folder in &state.lock().unwrap().folders {
                let path = folder.path.replace('\\', "\\\\").replace('"', "\\\"");
                out.extend(format!("* LIST ({}) \"/\" \"{path}\"\r\n", folder.marks).bytes());
            }
        } else if up.starts_with("EXAMINE ") {
            // The path stands in quotes, with its own quotes and backslashes escaped.
            let quoted = command[8..].split(" (").next().unwrap_or_default();
            let path = quoted[1..quoted.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\");
            let state = state.lock().unwrap();
            let fault = state
                .fails
                .as_ref()
                .filter(|one| one.at == "EXAMINE" && one.path == path);
            fails = fault.map(|one| one.how);
            match examine(&state, &path, &up).filter(|_| fails.is_none()) {
                Some(replies) => {
                    validity = state
                        .folders
                        .iter()
                        .find(|one| one.path == path)
                        .map(|one| one.validity);
                    (out, open) = (replies, path);
                    news = news.resubscribe();
                    end = "OK [READ-ONLY] done";
                }
                None => end = "NO [NONEXISTENT] Unknown Mailbox (Failure)",
            }
        } else if up == "UID SEARCH ALL" || up.starts_with("UID SEARCH UID 1:") {
            let mut state = state.lock().unwrap();
            let top = up.rsplit_once(':').map_or(u32::MAX, |(_, top)| top.parse().unwrap());
            let mut found: Vec<u32> = state.folder(&open).mail.range(..=top).map(|(uid, _)| *uid).collect();
            if let Some(code) = cut_short(&mut found, state.message_limit) {
                limit_code = code;
                end = &limit_code;
            }
            let numbers: String = found.iter().map(|uid| format!(" {uid}")).collect();
            out = format!("* SEARCH{numbers}\r\n").into_bytes();
        } else if up.starts_with("UID FETCH ") {
            let (over, hung_up, refused, code) = {
                let mut state = state.lock().unwrap();
                let words: Vec<&str> = up.splitn(4, ' ').collect();
                let (set, items) = (words[2], words[3]);
                let since = items.split("CHANGEDSINCE ").nth(1);
                let since = since.map_or(0, |n| n.trim_end_matches(')').parse().unwrap());
                let mut wanted = within(state.folder(&open), set);
                let refused = wanted.iter().any(|uid| state.refused.contains(uid));
                if refused {
                    wanted.retain(|uid| !state.refused.contains(uid));
                    wanted.truncate(wanted.len() / 2);
                }
                let code = match set.starts_with("1:") {
                    true => cut_short(&mut wanted, state.message_limit),
                    false => None,
                };
                let fatal = wanted.iter().position(|uid| state.hangs_up.contains(uid));
                let fatal = fatal.filter(|_| items.contains(state.hangs_up_at));
                wanted.truncate(fatal.unwrap_or(wanted.len()));
                let fault = state.fails.as_ref();
                let fault = fault.filter(|one| one.path == open && items.contains(one.at));
                let before = fault.and_then(|one| match one.uid {
                    Some(uid) => wanted.iter().position(|number| *number == uid),
                    None => Some(0),
                });
                if let Some(before) = before {
                    wanted.truncate(before);
                    fails = fault.map(|one| one.how);
                }
                out = fetches(&state, &open, &wanted, since, items);
                (state.over_limit, fatal.is_some(), refused, code)
            };
            if let Some(code) = code {
                limit_code = code;
                end = &limit_code;
            }
            if hung_up {
                out.extend(b"* BYE FETCH failed\r\n");
                send(&mut stream, &state, &out).await;
                return close(&mut stream).await;
            }
            if over {
                send(
                    &mut stream,
                    &state,
                    b"* BYE Account exceeded command or bandwidth limits.\r\n",
                )
                .await;
                return close(&mut stream).await;
            }
            if refused {
                end = "NO Some messages could not be FETCHed (Failure)";
            }
        } else if up == "IDLE" && state.lock().unwrap().no_idle {
            end = "NO IDLE is not allowed";
        } else if up == "IDLE" {
            if !send(&mut stream, &state, b"+ idling\r\n").await {
                return;
            }
            if state.lock().unwrap().nags && !send(&mut stream, &state, b"* 2 EXISTS\r\n").await {
                return;
            }
            let quiet = state.lock().unwrap().quiet;
            loop {
                tokio::select! {
                    said = news.recv(), if !quiet => {
                        if let Ok(said) = said {
                            if !send(&mut stream, &state, said.as_bytes()).await {
                                return;
                            }
                        }
                    }
                    // Only waits, so that giving it up for news loses nothing of the line.
                    _ = stream.fill_buf() => break,
                }
            }
            let done = line(&mut stream).await.is_some();
            if !done {
                return;
            }
            while let Ok(said) = news.try_recv() {
                out.extend(said.bytes());
            }
        } else if up == "NOOP" {
            while let Ok(said) = news.try_recv() {
                out.extend(said.bytes());
            }
        } else if up != "ENABLE QRESYNC" {
            end = "BAD unknown command";
        }
        match fails {
            None => {}
            Some(How::Says(said)) => end = said,
            Some(how @ (How::Drop | How::Bye(_))) => {
                if let How::Bye(words) = how {
                    out.extend(format!("* BYE {words}\r\n").bytes());
                }
                send(&mut stream, &state, &out).await;
                return close(&mut stream).await;
            }
            Some(how) => {
                if how == How::TooLarge {
                    out.extend(b"* 1 FETCH (X {999999999}\r\n");
                } else {
                    state.lock().unwrap().stalled = true;
                }
                send(&mut stream, &state, &out).await;
                // Until the other side gives up.
                while line(&mut stream).await.is_some() {}
                return;
            }
        }
        out.extend(format!("{tag} {end}\r\n").bytes());
        if !send(&mut stream, &state, &out).await {
            return;
        }
    }
}

fn examine(state: &State, path: &str, up: &str) -> Option<Vec<u8>> {
    let folder = state.folders.iter().find(|f| f.path == path)?;
    if folder.marks.contains("\\Noselect") {
        return None;
    }
    let mut out = format!(
        "* FLAGS (\\Seen \\Flagged)\r\n* {} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY {}] ok\r\n",
        folder.mail.len(),
        folder.validity
    )
    .into_bytes();
    if state.no_mod_seq {
        out.extend(b"* OK [NOMODSEQ] ok\r\n");
    } else if state.condstore {
        out.extend(format!("* OK [HIGHESTMODSEQ {}] ok\r\n", state.mod_seq).bytes());
    }
    if let Some(known) = up.split("(QRESYNC (").nth(1) {
        let mut known = known.trim_end_matches(')').split(' ');
        let same = known.next() == Some(&folder.validity.to_string());
        let since: u64 = known.next()?.parse().ok()?;
        if same {
            let gone = folder.gone.iter().filter(|g| g.1 > since);
            let gone: Vec<String> = gone.map(|g| g.0.to_string()).collect();
            if !gone.is_empty() {
                out.extend(format!("* VANISHED (EARLIER) {}\r\n", gone.join(",")).bytes());
            }
            let all: Vec<u32> = folder.mail.keys().copied().collect();
            let items = match state.gmail {
                true => "(UID FLAGS X-GM-LABELS)",
                false => "(UID FLAGS)",
            };
            out.extend(fetches(state, path, &all, since, items));
        }
    }
    Some(out)
}

/// Keeps the highest numbers that the limit allows, and gives the end that says so.
fn cut_short(found: &mut Vec<u32>, limit: Option<usize>) -> Option<String> {
    let limit = limit.filter(|limit| found.len() > *limit)?;
    found.drain(..found.len() - limit);
    Some(format!("OK [MESSAGELIMIT {limit} {}] done", found[0]))
}

fn within(folder: &MadeFolder, set: &str) -> Vec<u32> {
    let mut all = BTreeSet::new();
    for part in set.split(',') {
        let (first, last) = part.split_once(':').unwrap_or((part, part));
        let first: u32 = first.parse().unwrap();
        let last: u32 = last.parse().unwrap_or(u32::MAX);
        all.extend(folder.mail.range(first..=last).map(|(uid, _)| *uid));
    }
    all.into_iter().collect()
}

fn fetches(state: &State, path: &str, wanted: &[u32], since: u64, items: &str) -> Vec<u8> {
    let folder = state
        .folders
        .iter()
        .find(|f| f.path == path)
        .expect("the folder is open");
    let mut out = vec![];
    for (at, (uid, mail)) in folder.mail.iter().enumerate() {
        if !wanted.contains(uid) || (since > 0 && mail.mod_seq <= since) {
            continue;
        }
        let mut reply = format!("* {} FETCH (UID {uid}", at + 1);
        if items.contains("FLAGS") {
            let name = if state.partial.contains(uid) { "FLAGZ" } else { "FLAGS" };
            reply += &format!(" {name} ({})", mail.flags.join(" "));
        }
        if items.contains("INTERNALDATE") {
            reply += &format!(" INTERNALDATE \"{}\"", mail.date);
        }
        if items.contains("RFC822.SIZE") {
            let size = mail.size.unwrap_or(mail.body.len() as u32);
            reply += &format!(" RFC822.SIZE {size}");
        }
        if items.contains("X-GM-MSGID") {
            reply += &format!(" X-GM-MSGID {} X-GM-THRID {}", mail.id, mail.thread);
        }
        if items.contains("X-GM-LABELS") {
            reply += &format!(" X-GM-LABELS ({})", mail.labels.join(" "));
        }
        if since > 0 {
            reply += &format!(" MODSEQ ({})", mail.mod_seq);
        }
        out.extend(reply.bytes());
        if items.contains("BODY.PEEK[]") {
            out.extend(format!(" BODY[] {{{}}}\r\n", mail.body.len()).bytes());
            out.extend(&mail.body);
        }
        if !state.broken.contains(uid) {
            out.push(b')');
        }
        out.extend(b"\r\n");
    }
    out
}
