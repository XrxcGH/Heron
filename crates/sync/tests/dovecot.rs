//! Syncs with a real Dovecot, which scripts/dovecot/start.sh sets up. Without `HERON_DOVECOT`, the folder that the
//! script was given, every test does nothing.
//!
//! Each test has a user of its own. It changes mail with `doveadm`, and reads the server with its own small IMAP client,
//! never through Heron. Every sync is checked to change nothing there.

use heron_net::{
    imap::{Auth, Connector, Imap, ImapError},
    setup::{Login, Security, Server},
};
use heron_store::{Folder, KeyError, KeyStore, MailError, Secret, Store};
use heron_sync::{sync_once, watch, Account, Credential, Event, Host, Problem, SyncError};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    env, fmt,
    fs::{self, File},
    future::Future,
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
    time::{sleep, timeout},
};
use zeroize::Zeroizing;

const PASSWORD: &str = "made-up-password";
/// Dovecot as it comes, over TLS and without.
const FULL: u16 = 10993;
const PLAIN: u16 = 10143;
/// Without CONDSTORE and QRESYNC.
const BASIC: u16 = 10994;

fn server_dir() -> Option<PathBuf> {
    env::var_os("HERON_DOVECOT").map(PathBuf::from)
}

/// Keys in files, so that a second process finds the same ones.
struct FileKeys(PathBuf);

impl KeyStore for FileKeys {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
        match fs::read(self.0.join(name)) {
            Ok(bytes) => Ok(Some(Secret::new(bytes))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(KeyError::Unavailable),
        }
    }

    fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
        fs::write(self.0.join(name), value.bytes()).map_err(|_| KeyError::Unavailable)
    }

    fn delete(&self, name: &str) -> Result<(), KeyError> {
        let _ = fs::remove_file(self.0.join(name));
        Ok(())
    }
}

struct TestHost {
    store: RefCell<Store>,
    events: RefCell<Vec<Event>>,
    /// Says each use of the store on standard output, for the process that will kill this one.
    steps: bool,
    /// So many seconds are added to the time.
    later: Cell<i64>,
}

impl TestHost {
    fn open(dir: &Path, keys: &FileKeys) -> TestHost {
        TestHost {
            store: RefCell::new(Store::open(dir, keys).unwrap()),
            events: RefCell::default(),
            steps: false,
            later: Cell::new(0),
        }
    }

    /// The account of `user`, which is added if the store does not have it.
    fn account(&self, user: &str, port: u16, keys: &FileKeys) -> Account {
        let address = format!("{user}@example.com");
        let find = || {
            let all = self.store.borrow().accounts().unwrap();
            all.into_iter().find(|one| one.address == address)
        };
        if find().is_none() {
            let secret = Secret::new(PASSWORD.into());
            let mut store = self.store.borrow_mut();
            store.add_account(user, &address, "imap", "{}", keys, &secret).unwrap();
        }
        Account {
            id: find().unwrap().id,
            server: Server {
                host: "127.0.0.1".into(),
                port,
                security: Security::Tls,
                login: Login::Name,
            },
            name: user.into(),
        }
    }
}

impl Host for TestHost {
    fn with<T>(&self, mut work: impl FnMut(&mut Store) -> Result<T, MailError>) -> Result<T, SyncError> {
        if self.steps {
            println!("step");
        }
        Ok(work(&mut self.store.borrow_mut())?)
    }

    async fn sign_in(&self, _fresh: bool) -> Result<Credential, ImapError> {
        Ok(Credential::Password(Zeroizing::new(PASSWORD.into())))
    }

    fn event(&self, event: Event) {
        self.events.borrow_mut().push(event);
    }

    fn now(&self) -> i64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        since.as_secs() as i64 + self.later.get()
    }
}

/// A message on the server. Its `Debug` leaves out the content, which would fill the log.
#[derive(Clone, PartialEq, Eq)]
struct Letter {
    uid: u32,
    flags: BTreeSet<String>,
    received: String,
    body: Vec<u8>,
}

impl fmt::Debug for Letter {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Letter {
            uid,
            flags,
            received,
            body,
        } = self;
        write!(f, "{uid} {flags:?} {received} ({} bytes)", body.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Mailbox {
    /// The counts, the next number, UIDVALIDITY, and HIGHESTMODSEQ.
    status: String,
    mail: Vec<Letter>,
}

/// Everything on the server that Heron could change.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    /// By the names as the server writes them.
    folders: BTreeMap<String, Mailbox>,
    subscribed: BTreeSet<String>,
}

/// One reply, with `{}` in the text where each literal was.
struct Reply {
    text: String,
    literals: Vec<Vec<u8>>,
}

/// The test's own IMAP client, which only reads. EXAMINE leaves \Recent as it is.
struct Own(BufReader<TcpStream>);

impl Own {
    fn connect(user: &str) -> Own {
        let stream = TcpStream::connect(("127.0.0.1", PLAIN)).expect("Dovecot is running");
        stream.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        let mut own = Own(BufReader::new(stream));
        assert!(own.reply().text.starts_with("* OK"));
        own.command(&format!("LOGIN {user} {PASSWORD}"));
        own
    }

    fn reply(&mut self) -> Reply {
        let mut reply = Reply {
            text: String::new(),
            literals: vec![],
        };
        loop {
            let mut line = vec![];
            self.0.read_until(b'\n', &mut line).unwrap();
            assert!(line.ends_with(b"\r\n"), "the server ended the connection");
            let line = String::from_utf8_lossy(&line[..line.len() - 2]).into_owned();
            let literal = line.strip_suffix('}').and_then(|start| start.rsplit_once('{'));
            let Some((before, length)) = literal.and_then(|(a, n)| Some((a, n.parse::<usize>().ok()?))) else {
                reply.text.push_str(&line);
                return reply;
            };
            reply.text.push_str(before);
            reply.text.push_str("{}");
            let mut bytes = vec![0; length];
            self.0.read_exact(&mut bytes).unwrap();
            reply.literals.push(bytes);
        }
    }

    fn command(&mut self, command: &str) -> Vec<Reply> {
        let line = format!("t {command}\r\n");
        self.0.get_mut().write_all(line.as_bytes()).unwrap();
        let mut replies = vec![];
        loop {
            let reply = self.reply();
            if let Some(end) = reply.text.strip_prefix("t ") {
                assert!(end.starts_with("OK"), "{command}: {end}");
                return replies;
            }
            replies.push(reply);
        }
    }

    /// The folder names of LIST or LSUB.
    fn names(&mut self, command: &str) -> BTreeSet<String> {
        let replies = self.command(&format!("{command} \"\" \"*\""));
        replies
            .into_iter()
            .filter(|reply| reply.text.starts_with(&format!("* {command} ")) && !reply.text.contains("\\Noselect"))
            .map(|mut reply| {
                // After the marks come the separator, such as "." in quotes, and the name.
                let (_, rest) = reply.text.split_once(") ").unwrap();
                let (_, name) = rest.split_once(' ').unwrap();
                match name.strip_prefix('"') {
                    _ if name == "{}" => String::from_utf8(reply.literals.remove(0)).unwrap(),
                    Some(inner) => {
                        let inner = inner.strip_suffix('"').unwrap();
                        inner.replace("\\\"", "\"").replace("\\\\", "\\")
                    }
                    None => name.to_string(),
                }
            })
            .collect()
    }

    fn snapshot(user: &str) -> Snapshot {
        let mut own = Own::connect(user);
        let mut folders = BTreeMap::new();
        for name in own.names("LIST") {
            let quoted = format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
            let items = "MESSAGES RECENT UIDNEXT UIDVALIDITY UNSEEN HIGHESTMODSEQ";
            let status = own.command(&format!("STATUS {quoted} ({items})"));
            let status = status.iter().find_map(|reply| {
                let (_, values) = reply.text.strip_prefix("* STATUS ")?.rsplit_once('(')?;
                Some(values.to_string())
            });
            own.command(&format!("EXAMINE {quoted}"));
            let mut mail: Vec<Letter> = own
                .command("UID FETCH 1:* (UID FLAGS INTERNALDATE BODY.PEEK[])")
                .into_iter()
                .filter(|reply| reply.text.contains(" FETCH ("))
                .map(|mut reply| {
                    let after = |what: &str| reply.text.split_once(what).unwrap().1;
                    let digits = after("UID ").split(|c: char| !c.is_ascii_digit()).next().unwrap();
                    let flags = after("FLAGS (").split_once(')').unwrap().0;
                    Letter {
                        uid: digits.parse().unwrap(),
                        flags: flags.split_whitespace().map(str::to_string).collect(),
                        received: after("INTERNALDATE \"").split_once('"').unwrap().0.to_string(),
                        body: reply.literals.remove(0),
                    }
                })
                .collect();
            mail.sort_by_key(|one| one.uid);
            let status = status.unwrap();
            folders.insert(name, Mailbox { status, mail });
        }
        let subscribed = own.names("LSUB");
        Snapshot { folders, subscribed }
    }
}

/// What a person does elsewhere.
fn doveadm(args: &[&str], input: &[u8]) {
    let config = server_dir().unwrap().join("full.conf");
    let mut child = Command::new("doveadm")
        .arg("-c")
        .arg(config)
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .expect("doveadm runs");
    child.stdin.take().unwrap().write_all(input).unwrap();
    assert!(child.wait().unwrap().success(), "doveadm {args:?}");
}

fn deliver(user: &str, folder: &str, message: &[u8]) {
    doveadm(&["save", "-u", user, "-m", folder], message);
}

/// A message of its own for each `tag`. With `attached` above 0, it has an attachment of about that many bytes.
fn message(tag: &str, attached: usize) -> Vec<u8> {
    // A Message-ID has no spaces.
    let id = tag.replace(' ', "-");
    let head = format!(
        "From: \"Zo\u{eb} \\\"Z\\\" Example\" <zoe@example.com>\r\nTo: sam@example.net\r\n\
         Subject: Gr\u{fc}\u{df}e \"{tag}\"\r\nDate: Thu, 12 Mar 2026 10:00:00 +0000\r\n\
         Message-ID: <{id}@example.com>\r\nMIME-Version: 1.0\r\n"
    );
    let text = format!("Content-Type: text/plain; charset=utf-8\r\n\r\nMessage {tag}.\r\n");
    if attached == 0 {
        return format!("{head}{text}").into_bytes();
    }
    // Each line of 76 characters is 57 bytes of "ABC".
    let file = format!("{}\r\n", "QUJD".repeat(19)).repeat(attached / 57 + 1);
    format!(
        "{head}Content-Type: multipart/mixed; boundary=part\r\n\r\n--part\r\n{text}--part\r\n\
         Content-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{tag}.bin\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{file}--part--\r\n"
    )
    .into_bytes()
}

/// A message in the store.
#[derive(PartialEq, Eq)]
struct Kept {
    uid: u32,
    body: Vec<u8>,
    read: bool,
    starred: bool,
    id: String,
}

/// The stored mail of an account, by folder and number.
fn stored(host: &TestHost, account: &Account) -> BTreeMap<String, Vec<Kept>> {
    let store = host.store.borrow();
    let mut all = BTreeMap::new();
    for folder in store.folders(account.id).unwrap() {
        let view = match folder.role.as_deref() {
            Some("trash") => Folder::Trash,
            Some("spam") => Folder::Spam,
            _ => Folder::Inbox,
        };
        let mut mail = vec![];
        if let Some(validity) = folder.uid_validity {
            for uid in store.known_numbers(folder.id, validity).unwrap() {
                let found = store.conversations_at(folder.id, validity, &[uid]).unwrap();
                let conversation = store.conversation(&found[0], &view).unwrap().unwrap();
                assert_eq!(conversation.messages.len(), 1, "{} {uid}", folder.path);
                let one = &conversation.messages[0];
                mail.push(Kept {
                    uid,
                    body: store.original(store.message_id(&one.id).unwrap()).unwrap(),
                    read: one.read,
                    starred: one.starred,
                    id: one.id.clone(),
                });
            }
        }
        all.insert(folder.path, mail);
    }
    all
}

fn count(host: &TestHost, account: &Account) -> usize {
    let store = host.store.borrow();
    let all = store.accounts().unwrap();
    let uid = &all.iter().find(|one| one.id == account.id).unwrap().uid;
    store.count_messages(uid).unwrap()
}

/// Every folder and message of the server is stored once, byte for byte, and nothing else is.
fn assert_complete(host: &TestHost, account: &Account) {
    let server = Own::snapshot(&account.name);
    let stored = stored(host, account);
    assert_eq!(
        stored.keys().collect::<Vec<_>>(),
        server.folders.keys().collect::<Vec<_>>()
    );
    for (name, mailbox) in &server.folders {
        let there = mailbox.mail.iter().map(|one| {
            let has = |flag: &str| one.flags.contains(flag);
            (one.uid, &one.body, has("\\Seen"), has("\\Flagged"))
        });
        let here = stored[name]
            .iter()
            .map(|one| (one.uid, &one.body, one.read, one.starred));
        let numbers: Vec<u32> = stored[name].iter().map(|one| one.uid).collect();
        assert!(
            here.eq(there),
            "{name}: stored {numbers:?}, on the server {:?}",
            mailbox.mail
        );
    }
    let total: usize = server.folders.values().map(|one| one.mail.len()).sum();
    assert_eq!(count(host, account), total);
}

/// The id that the window has for each message, by its content.
fn ids(host: &TestHost, account: &Account) -> BTreeMap<Vec<u8>, String> {
    let all = stored(host, account).into_values().flatten();
    all.map(|one| (one.body, one.id)).collect()
}

struct Rig {
    dir: tempfile::TempDir,
    keys: FileKeys,
    host: TestHost,
    account: Account,
    connector: Connector,
}

impl Rig {
    /// `None` without a server.
    fn new(user: &str, port: u16) -> Option<Rig> {
        let root = fs::read(server_dir()?.join("ca.der")).expect("the certificate of the test server");
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("keys")).unwrap();
        let keys = FileKeys(dir.path().join("keys"));
        let host = TestHost::open(&dir.path().join("store"), &keys);
        let account = host.account(user, port, &keys);
        Some(Rig {
            dir,
            keys,
            host,
            account,
            connector: Connector::trusting(&root),
        })
    }

    /// With a store that has nothing yet, in `dir`.
    fn store_in(&mut self, dir: &Path) {
        self.host = TestHost::open(dir, &self.keys);
        self.account = self
            .host
            .account(&self.account.name, self.account.server.port, &self.keys);
    }

    /// Syncs, and checks that nothing on the server changed.
    async fn sync(&self) -> Result<(), SyncError> {
        let before = Own::snapshot(&self.account.name);
        let result = sync_once(&self.host, &self.connector, &self.account).await;
        assert_eq!(Own::snapshot(&self.account.name), before, "the server changed");
        result
    }

    async fn sync_completely(&self) {
        self.sync().await.unwrap();
        assert_complete(&self.host, &self.account);
    }
}

/// Passes bytes to Dovecot and back, TLS and all.
struct Proxy {
    port: u16,
    /// Bytes from the server so far.
    sent: Arc<AtomicUsize>,
    /// The next connection ends after this many bytes from the server.
    cut: Arc<AtomicUsize>,
}

impl Proxy {
    async fn start() -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let sent = Arc::new(AtomicUsize::new(0));
        let cut = Arc::new(AtomicUsize::new(usize::MAX));
        let (count, limit) = (sent.clone(), cut.clone());
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let (count, mut left) = (count.clone(), limit.swap(usize::MAX, Ordering::SeqCst));
                tokio::spawn(async move {
                    let server = tokio::net::TcpStream::connect(("127.0.0.1", FULL)).await.unwrap();
                    let (mut from_client, mut to_client) = client.into_split();
                    let (mut from_server, mut to_server) = server.into_split();
                    let back = async {
                        let mut bytes = vec![0; 4096];
                        while left > 0 {
                            let Ok(read @ 1..) = from_server.read(&mut bytes).await else {
                                break;
                            };
                            let pass = read.min(left);
                            if to_client.write_all(&bytes[..pass]).await.is_err() {
                                break;
                            }
                            count.fetch_add(pass, Ordering::SeqCst);
                            left -= pass;
                        }
                    };
                    // The end of either direction drops both connections.
                    tokio::select! {
                        _ = tokio::io::copy(&mut from_client, &mut to_server) => {}
                        () = back => {}
                    }
                });
            }
        });
        Proxy { port, sent, cut }
    }
}

#[tokio::test]
async fn the_first_sync_brings_everything_and_the_second_loads_nothing() {
    let user = "first";
    let Some(mut rig) = Rig::new(user, FULL) else { return };
    for (folder, tag) in [("Reisen f\u{fc}r Zo\u{eb}", "accents"), ("Trip \"plans\"", "quotes")] {
        doveadm(&["mailbox", "create", "-u", user, folder], b"");
        deliver(user, folder, &message(tag, 0));
    }
    for tag in ["one", "two", "three"] {
        deliver(user, "INBOX", &message(tag, 0));
    }
    deliver(user, "INBOX", &message("file", 300_000));
    deliver(user, "Sent", &message("sent", 0));
    deliver(user, "Trash", &message("trash", 0));
    doveadm(
        &["flags", "add", "-u", user, "\\Seen", "mailbox", "INBOX", "uid", "1"],
        b"",
    );
    doveadm(
        &["flags", "add", "-u", user, "\\Flagged", "mailbox", "INBOX", "uid", "2"],
        b"",
    );
    let proxy = Proxy::start().await;
    rig.account.server.port = proxy.port;

    rig.sync_completely().await;
    let server = Own::snapshot(user);
    for name in ["Reisen f&APw-r Zo&AOs-", "Trip \"plans\""] {
        assert_eq!(server.folders[name].mail.len(), 1, "{name}");
    }
    {
        let store = rig.host.store.borrow();
        // The one with the file was the fourth in the inbox.
        let found = stored_id(&store, &rig.account, "INBOX", 4);
        let bytes = store.attachment(found.0, found.1).unwrap();
        assert!(
            bytes.len() >= 300_000 && bytes.starts_with(b"ABCABC"),
            "{}",
            bytes.len()
        );
    }

    let mail = ids(&rig.host, &rig.account);
    rig.host.events.take();
    proxy.sent.store(0, Ordering::SeqCst);
    rig.sync_completely().await;
    assert_eq!(ids(&rig.host, &rig.account), mail);
    let events = rig.host.events.take();
    assert!(
        !events.iter().any(|one| matches!(one, Event::Progress { .. })),
        "{events:?}"
    );
    // The attachment alone is six times this.
    let sent = proxy.sent.load(Ordering::SeqCst);
    assert!(sent < 50_000, "{sent}");
}

/// The id of the message at this number, and the position of its first attachment.
fn stored_id(store: &Store, account: &Account, path: &str, uid: u32) -> (i64, usize) {
    let folders = store.folders(account.id).unwrap();
    let folder = folders.iter().find(|one| one.path == path).unwrap();
    let found = store
        .conversations_at(folder.id, folder.uid_validity.unwrap(), &[uid])
        .unwrap();
    let conversation = store.conversation(&found[0], &Folder::Inbox).unwrap().unwrap();
    let one = &conversation.messages[0];
    (store.message_id(&one.id).unwrap(), one.attachments[0].position)
}

async fn changes_made_elsewhere(user: &str, port: u16, qresync: bool) {
    let Some(rig) = Rig::new(user, port) else { return };
    // The settings of the server did what this test is for.
    let imap = Imap::connect(&rig.connector, &rig.account.server, user, Auth::Password(PASSWORD));
    let offers = imap.await.unwrap().offers();
    assert_eq!(
        (offers.qresync, offers.condstore, offers.idle),
        (qresync, qresync, true)
    );

    for tag in ["stays", "read", "starred", "moved", "deleted"] {
        deliver(user, "INBOX", &message(tag, 0));
    }
    for folder in ["Work", "Gone"] {
        doveadm(&["mailbox", "create", "-u", user, folder], b"");
        deliver(user, folder, &message(folder, 0));
    }
    rig.sync_completely().await;
    let before = ids(&rig.host, &rig.account);

    let uid = |command: &[&str], number: &str| {
        let mut args = command.to_vec();
        args.extend(["mailbox", "INBOX", "uid", number]);
        doveadm(&args, b"");
    };
    deliver(user, "INBOX", &message("new", 0));
    uid(&["flags", "add", "-u", user, "\\Seen"], "2");
    uid(&["flags", "add", "-u", user, "\\Flagged"], "3");
    uid(&["move", "-u", user, "Archive"], "4");
    uid(&["expunge", "-u", user], "5");
    doveadm(&["mailbox", "create", "-u", user, "Fresh"], b"");
    deliver(user, "Fresh", &message("fresh", 0));
    doveadm(&["mailbox", "rename", "-u", user, "Work", "Work 2"], b"");
    doveadm(&["mailbox", "delete", "-u", user, "Gone"], b"");

    rig.sync_completely().await;
    let after = ids(&rig.host, &rig.account);
    // Those that stayed in their folder keep their ids.
    let stored = stored(&rig.host, &rig.account);
    assert_eq!(stored["INBOX"].len(), 4);
    for one in stored["INBOX"].iter().filter(|one| one.uid <= 3) {
        assert_eq!(before[&one.body], after[&one.body], "{}", one.uid);
    }
    assert!(!stored.contains_key("Gone") && !stored.contains_key("Work"));
}

#[tokio::test]
async fn changes_made_elsewhere_arrive_with_qresync() {
    changes_made_elsewhere("with-qresync", FULL, true).await;
}

#[tokio::test]
async fn changes_made_elsewhere_arrive_without_qresync_and_condstore() {
    changes_made_elsewhere("without-qresync", BASIC, false).await;
}

#[tokio::test]
async fn a_connection_that_drops_inside_a_message_loses_nothing() {
    let user = "cut";
    let Some(mut rig) = Rig::new(user, FULL) else { return };
    for tag in ["one", "two", "three", "four"] {
        deliver(user, "INBOX", &message(tag, 150_000));
    }
    let proxy = Proxy::start().await;
    rig.account.server.port = proxy.port;
    rig.sync_completely().await;
    let whole = proxy.sent.load(Ordering::SeqCst);
    // Almost everything that the server sends is the four messages.
    assert!(whole > 800_000, "{whole}");

    for percent in [10, 30, 45, 60, 80, 95] {
        rig.store_in(&rig.dir.path().join(format!("cut {percent}")));
        rig.account.server.port = proxy.port;
        proxy.cut.store(whole / 100 * percent, Ordering::SeqCst);
        let error = rig.sync().await.unwrap_err();
        assert!(
            matches!(error, SyncError::Imap(error) if error.retries()),
            "cut at {percent}: {error}"
        );
        assert!(count(&rig.host, &rig.account) < 4, "cut at {percent}");
        rig.sync_completely().await;
    }
}

#[tokio::test]
async fn a_new_uidvalidity_keeps_ids_and_loses_nothing() {
    let user = "renumbered";
    let Some(rig) = Rig::new(user, FULL) else { return };
    doveadm(&["mailbox", "create", "-u", user, "Kept"], b"");
    for number in 0..4 {
        deliver(user, "INBOX", &message(&format!("inbox {number}"), 0));
        deliver(user, "Kept", &message(&format!("kept {number}"), 1000));
    }
    rig.sync_completely().await;
    let before = ids(&rig.host, &rig.account);
    let old = Own::snapshot(user);
    let validity = |snapshot: &Snapshot, name: &str| {
        let words: Vec<&str> = snapshot.folders[name].status.split([' ', ')']).collect();
        let at = words.iter().position(|word| *word == "UIDVALIDITY").unwrap();
        words[at + 1].parse::<u32>().unwrap()
    };

    // The same numbers under a new UIDVALIDITY.
    let next = (validity(&old, "INBOX") + 1000).to_string();
    doveadm(
        &["mailbox", "update", "-u", user, "--uid-validity", &next, "INBOX"],
        b"",
    );
    // A folder that is made again gives the old numbers to other messages.
    doveadm(&["mailbox", "delete", "-u", user, "Kept"], b"");
    doveadm(&["mailbox", "create", "-u", user, "Kept"], b"");
    for one in old.folders["Kept"].mail.iter().rev() {
        deliver(user, "Kept", &one.body);
    }
    let new = Own::snapshot(user);
    for name in ["INBOX", "Kept"] {
        assert_ne!(validity(&new, name), validity(&old, name), "{name}");
    }

    rig.sync_completely().await;
    assert_eq!(ids(&rig.host, &rig.account), before);
}

#[tokio::test]
async fn a_full_disk_says_so_and_loses_nothing() {
    let user = "full";
    let Some(mut rig) = Rig::new(user, FULL) else { return };
    let small = server_dir().unwrap().join("small");
    rig.store_in(&small.join("store"));
    for tag in ["one", "two"] {
        deliver(user, "INBOX", &message(tag, 1000));
    }
    rig.sync_completely().await;
    let before = ids(&rig.host, &rig.account);

    // Fills the disk, and gives back less than one attachment takes.
    let ballast = small.join("ballast");
    let mut file = File::create(&ballast).unwrap();
    let block = [1; 4096];
    let mut size = 0;
    let error = loop {
        match file.write_all(&block) {
            Ok(()) => size += block.len() as u64,
            Err(error) => break error,
        }
        assert!(size < 64 << 20, "the disk is not a small one");
    };
    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    file.set_len(size - (256 << 10)).unwrap();
    for tag in ["three", "four"] {
        deliver(user, "INBOX", &message(tag, 2_000_000));
    }

    let error = rig.sync().await.unwrap_err();
    assert_eq!(error.problem(), Problem::DiskFull, "{error}");
    assert_eq!(ids(&rig.host, &rig.account), before);

    // The room comes back only when the file is closed too.
    drop(file);
    fs::remove_file(&ballast).unwrap();
    rig.sync_completely().await;
    let after = ids(&rig.host, &rig.account);
    assert_eq!(after.len(), 4);
    assert!(before.iter().all(|(body, id)| after[body] == *id));
}

/// The files in the inbox of `user`.
#[cfg(unix)]
fn inbox_files(user: &str) -> Vec<PathBuf> {
    let maildir = server_dir().unwrap().join("mail").join(user).join("Maildir");
    ["new", "cur"]
        .into_iter()
        .flat_map(|part| fs::read_dir(maildir.join(part)).unwrap())
        .map(|one| one.unwrap().path())
        .collect()
}

/// A file name without its flags, which stays when Dovecot moves the file.
#[cfg(unix)]
fn base(file: &Path) -> String {
    let name = file.file_name().unwrap().to_string_lossy();
    name.split(':').next().unwrap().to_string()
}

/// Syncs while Dovecot cannot read one file of the inbox, and makes it readable again.
#[cfg(unix)]
async fn sync_without(rig: &Rig, name: &str) -> Result<(), SyncError> {
    use std::os::unix::fs::PermissionsExt;
    let mode = |mode: u32| {
        let files = inbox_files(&rig.account.name);
        let file = files.into_iter().find(|file| base(file) == name);
        let file = file.unwrap_or_else(|| panic!("the file {name} is gone"));
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        file
    };
    let file = mode(0);
    assert!(
        fs::read(file).is_err(),
        "the file can still be read, so this runs as root"
    );
    let result = sync_once(&rig.host, &rig.connector, &rig.account).await;
    mode(0o600);
    result
}

/// A file that its user may not read is a failure inside Dovecot 2.3 (`do_open` in maildir-mail.c), and for any such
/// failure of a FETCH it says `* BYE FETCH failed` and hangs up (`cmd_fetch_finish` in cmd-fetch.c, with
/// `imap_fetch_failure` as it comes).
#[cfg(unix)]
#[tokio::test]
async fn a_message_that_dovecot_cannot_read_holds_nothing_else_up() {
    let user = "unreadable";
    let Some(rig) = Rig::new(user, FULL) else { return };
    let users = fs::read_to_string(server_dir().unwrap().join("users")).unwrap();
    assert!(
        users.lines().any(|line| line.starts_with("unreadable:")),
        "add \"unreadable\" to the users in scripts/dovecot/start.sh"
    );
    for tag in ["one", "two", "bad", "four", "five", "six"] {
        deliver(user, "INBOX", &message(tag, 0));
    }
    deliver(user, "Sent", &message("sent", 0));
    // While every file can be read, which is also how the server is looked at.
    let mut server = Own::snapshot(user);
    let holds = |file: &PathBuf| String::from_utf8_lossy(&fs::read(file).unwrap()).contains("Message bad.");
    let bad: Vec<String> = inbox_files(user)
        .iter()
        .filter(|file| holds(file))
        .map(|file| base(file))
        .collect();
    assert_eq!(bad.len(), 1, "the files of the message: {bad:?}");
    let bad = &bad[0];
    let numbers = || -> Vec<u32> {
        let stored = stored(&rig.host, &rig.account);
        stored["INBOX"].iter().map(|one| one.uid).collect()
    };
    let lost = |result: Result<(), SyncError>, when: &str| match result {
        Err(SyncError::Imap(ImapError::Unreadable)) => {}
        other => panic!("{when}: Dovecot should have hung up at the message, and the sync gave {other:?}"),
    };

    lost(sync_without(&rig, bad).await, "the first sync");
    assert_eq!(Own::snapshot(user), server, "the server changed");
    // The log is written by a process of its own.
    let log = server_dir().unwrap().join("full.log");
    let said = || {
        let all = fs::read_to_string(&log).unwrap_or_default();
        all.lines()
            .any(|line| line.contains("(unreadable)") && line.contains("FETCH failed"))
    };
    let logged = timeout(Duration::from_secs(30), until(said)).await;
    assert!(logged.is_ok(), "no \"FETCH failed\" for this user in {}", log.display());

    let mut syncs = 1;
    loop {
        let result = sync_without(&rig, bad).await;
        assert_eq!(Own::snapshot(user), server, "the server changed");
        syncs += 1;
        if result.is_ok() {
            break;
        }
        lost(result, &format!("sync {syncs}"));
        assert!(
            syncs < 4,
            "still not past the message after {syncs} syncs, stored {:?}",
            numbers()
        );
    }
    assert_eq!(numbers(), [1, 2, 4, 5, 6], "all but the unreadable one");
    assert_eq!(stored(&rig.host, &rig.account)["Sent"].len(), 1, "the folder after it");

    // Until the third try it may be one that moved, so nothing goes. Then mail that is deleted elsewhere goes here too.
    doveadm(&["expunge", "-u", user, "mailbox", "INBOX", "uid", "5"], b"");
    server = Own::snapshot(user);
    sync_without(&rig, bad).await.unwrap();
    assert_eq!(numbers(), [1, 2, 4, 5, 6], "nothing goes yet");
    rig.host.later.set(5 * 60 + 1);
    lost(sync_without(&rig, bad).await, "the third try");
    let result = sync_without(&rig, bad).await;
    assert!(result.is_ok(), "nothing asks for the unreadable one now: {result:?}");
    assert_eq!(numbers(), [1, 2, 4, 6], "removals work again");
    assert_eq!(Own::snapshot(user), server, "the server changed");

    // Readable again, and due.
    rig.host.later.set(24 * 60 * 60);
    rig.sync_completely().await;
}

/// The process that `a_kill_while_mail_is_stored_loses_nothing` starts and kills. On its own it does nothing.
#[tokio::test]
async fn killed_child() {
    let Some(dir) = env::var_os("HERON_KILLED").map(PathBuf::from) else {
        return;
    };
    let root = fs::read(server_dir().unwrap().join("ca.der")).unwrap();
    let keys = FileKeys(dir.join("keys"));
    let mut host = TestHost::open(&dir.join("store"), &keys);
    let account = host.account("killed", FULL, &keys);
    host.steps = true;
    sync_once(&host, &Connector::trusting(&root), &account).await.unwrap();
}

#[tokio::test]
async fn a_kill_while_mail_is_stored_loses_nothing() {
    let user = "killed";
    let Some(rig) = Rig::new(user, FULL) else { return };
    for number in 0..300 {
        let attached = if number % 5 == 0 { 20_000 } else { 0 };
        deliver(user, "INBOX", &message(&format!("number {number}"), attached));
    }
    let Rig {
        dir,
        keys,
        host,
        account,
        connector,
    } = rig;
    // Gives the store up to the other process.
    drop(host);
    let before = Own::snapshot(user);
    let bodies: BTreeSet<&Vec<u8>> = before.folders["INBOX"].mail.iter().map(|one| &one.body).collect();
    let mut partly = 0;
    for round in 0..6 {
        let mut random = [0];
        getrandom::fill(&mut random).unwrap();
        // After this many uses of the store. The other process goes on while the kill is on its way.
        let after = 30 + usize::from(random[0] % 30);
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["killed_child", "--exact", "--nocapture"])
            .env("HERON_KILLED", dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        // The pipe stays open until the kill, so that the child does not fail at its next line.
        let mut lines = lines.map(Result::unwrap);
        let steps = lines.by_ref().filter(|line| line.ends_with("step")).take(after).count();
        child.kill().unwrap();
        let status = child.wait().unwrap();
        // No exit code means that the kill ended it.
        assert!(status.code().is_none_or(|code| code == 0), "round {round}: {status}");
        assert!(steps > 0, "round {round}");

        let host = TestHost::open(&dir.path().join("store"), &keys);
        host.store.borrow_mut().remove_leftovers().unwrap();
        let mail = stored(&host, &account).remove("INBOX").unwrap_or_default();
        let whole: BTreeSet<&Vec<u8>> = mail.iter().map(|one| &one.body).collect();
        assert_eq!(whole.len(), mail.len(), "round {round}: one is there twice");
        assert_eq!(count(&host, &account), mail.len(), "round {round}");
        assert!(whole.is_subset(&bodies), "round {round}: one is not whole");
        partly += usize::from(!mail.is_empty() && mail.len() < bodies.len());
        assert_eq!(Own::snapshot(user), before, "round {round}: the server changed");
    }
    assert!(partly > 0, "no kill came while mail was stored");

    let host = TestHost::open(&dir.path().join("store"), &keys);
    sync_once(&host, &connector, &account).await.unwrap();
    assert_complete(&host, &account);
    assert_eq!(Own::snapshot(user), before, "the server changed");
}

#[tokio::test]
async fn one_message_in_two_accounts_is_kept_twice() {
    let Some(rig) = Rig::new("two-a", FULL) else { return };
    let second = rig.host.account("two-b", FULL, &rig.keys);
    let same = message("same", 50_000);
    for user in ["two-a", "two-b"] {
        deliver(user, "INBOX", &same);
    }
    rig.sync_completely().await;
    let before = Own::snapshot("two-b");
    sync_once(&rig.host, &rig.connector, &second).await.unwrap();
    assert_complete(&rig.host, &second);
    assert_eq!(Own::snapshot("two-b"), before, "the server changed");
    let (a, b) = (ids(&rig.host, &rig.account), ids(&rig.host, &second));
    assert_eq!(a.keys().collect::<Vec<_>>(), b.keys().collect::<Vec<_>>());
    assert_ne!(a, b);

    let first = Own::snapshot("two-a");
    {
        let mut store = rig.host.store.borrow_mut();
        let all = store.accounts().unwrap();
        let uid = &all.iter().find(|one| one.id == rig.account.id).unwrap().uid;
        store.begin_removing(uid).unwrap();
        while store.remove_messages(uid, 10).unwrap() > 0 {}
        store.remove_account(uid, &rig.keys).unwrap();
        store.remove_leftovers().unwrap();
        assert_eq!(store.accounts().unwrap().len(), 1);
    }
    assert_complete(&rig.host, &second);
    assert_eq!(ids(&rig.host, &second), b);
    {
        let store = rig.host.store.borrow();
        let (id, position) = stored_id(&store, &second, "INBOX", 1);
        assert!(store.attachment(id, position).unwrap().len() >= 50_000);
    }
    assert_eq!(Own::snapshot("two-a"), first, "the server changed");
}

async fn until(mut done: impl FnMut() -> bool) {
    while !done() {
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn new_mail_arrives_while_watching() {
    let user = "watch";
    let Some(mut rig) = Rig::new(user, FULL) else { return };
    // So long that only IDLE can bring the news in time.
    rig.connector = rig.connector.with_round(Duration::from_secs(600));
    deliver(user, "INBOX", &message("old", 0));
    let check = Notify::new();
    let well = || rig.host.events.borrow().contains(&Event::State(None));
    let script = async {
        until(well).await;
        for (number, tag) in [(2, "first"), (3, "second")] {
            rig.host.events.take();
            deliver(user, "INBOX", &message(tag, 0));
            let before = Own::snapshot(user);
            let arrived = until(|| count(&rig.host, &rig.account) == number && well());
            timeout(Duration::from_secs(30), arrived).await.expect(tag);
            assert_eq!(Own::snapshot(user), before, "the server changed");
        }
        assert_complete(&rig.host, &rig.account);
    };
    run_beside(watch(&rig.host, &rig.connector, &rig.account, &check), script).await;
}

/// Runs the watch beside `script`, which must end first.
async fn run_beside(watch: impl Future<Output = ()>, script: impl Future<Output = ()>) {
    let both = async {
        tokio::select! {
            () = watch => panic!("the watch ended"),
            () = script => {}
        }
    };
    timeout(Duration::from_secs(120), both).await.unwrap();
}
