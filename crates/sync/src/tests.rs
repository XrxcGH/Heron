use crate::{engine, *};
use heron_net::imap::{
    made_up::{Change, Fails, How, MadeFolder, MadeUp, Mail, State as Made, ALL_MAIL, NAME, PASSWORD, TOKEN},
    MOST_MESSAGE,
};
use heron_net::setup::CheckError;
use heron_store::{Folder, MemoryKeys, Refused, Secret, View};
use std::collections::BTreeSet;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    future::{poll_fn, Future},
    io,
    pin::pin,
    task::Poll,
};
use tokio::time::sleep;

const TRASH: &str = "[Gmail]/Trash";

pub(crate) struct TestHost {
    dir: tempfile::TempDir,
    keys: MemoryKeys,
    pub store: RefCell<Store>,
    pub events: RefCell<Vec<Event>>,
    /// After this many more calls, the disk is full.
    room: Cell<Option<usize>>,
    /// Signs in as with Google, with a token that is too old at first.
    token: bool,
    sign_ins: Cell<usize>,
    /// So many seconds are added to the time.
    later: Cell<i64>,
}

impl Host for TestHost {
    fn with<T>(&self, mut work: impl FnMut(&mut Store) -> Result<T, MailError>) -> Result<T, SyncError> {
        match self.room.get() {
            Some(0) => return Err(MailError::File(io::ErrorKind::StorageFull.into()).into()),
            room => self.room.set(room.map(|left| left - 1)),
        }
        Ok(work(&mut self.store.borrow_mut())?)
    }

    async fn sign_in(&self, fresh: bool) -> Result<Credential, ImapError> {
        self.sign_ins.set(self.sign_ins.get() + 1);
        let secret = |text: &str| Zeroizing::new(text.to_string());
        Ok(match (self.token, fresh) {
            (false, _) => Credential::Password(secret(PASSWORD)),
            (true, false) => Credential::Token(secret("old-token")),
            (true, true) => Credential::Token(secret(TOKEN)),
        })
    }

    fn event(&self, event: Event) {
        self.events.borrow_mut().push(event);
    }

    fn now(&self) -> i64 {
        engine::now() + self.later.get()
    }
}

/// A stored message, as the window sees it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Seen {
    raw: Vec<u8>,
    uid: String,
    read: bool,
    starred: bool,
    /// The views that show its conversation.
    views: Vec<String>,
}

const VIEWS: [Folder; 6] = [
    Folder::Inbox,
    Folder::Drafts,
    Folder::Sent,
    Folder::Archive,
    Folder::Spam,
    Folder::Trash,
];

impl TestHost {
    fn new(gmail: bool) -> TestHost {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let mut store = Store::open(dir.path(), &keys).unwrap();
        let kind = if gmail { "gmail" } else { "imap" };
        let secret = Secret::new(b"made-up".to_vec());
        store.add_account("Studio", NAME, kind, "{}", &keys, &secret).unwrap();
        TestHost {
            dir,
            keys,
            store: RefCell::new(store),
            events: RefCell::default(),
            room: Cell::new(None),
            token: false,
            sign_ins: Cell::new(0),
            later: Cell::new(0),
        }
    }

    /// As after a new start of Heron.
    pub fn reopened(self) -> TestHost {
        drop(self.store);
        TestHost {
            store: RefCell::new(Store::open(self.dir.path(), &self.keys).unwrap()),
            ..self
        }
    }

    fn id(&self) -> i64 {
        self.store.borrow().accounts().unwrap()[0].id
    }

    fn mail(&self) -> Vec<Seen> {
        let store = self.store.borrow();
        let mut all: BTreeMap<String, Seen> = BTreeMap::new();
        for folder in VIEWS {
            let view = View {
                account: None,
                folder: folder.clone(),
            };
            for row in store.list(&view, 0, 1000, &[]).unwrap().rows {
                let conversation = store.conversation(&row.id, &folder).unwrap().unwrap();
                for message in conversation.messages {
                    let id = store.message_id(&message.id).unwrap();
                    let seen = all.entry(message.id.clone()).or_insert_with(|| Seen {
                        raw: store.original(id).unwrap_or_default(),
                        uid: message.id,
                        read: message.read,
                        starred: message.starred,
                        views: vec![],
                    });
                    seen.views.push(format!("{folder:?}"));
                }
            }
        }
        let mut all: Vec<Seen> = all.into_values().collect();
        all.sort();
        all
    }

    /// The same for any store, without the ids that each one makes for itself.
    fn content(&self) -> Vec<(Vec<u8>, bool, bool, Vec<String>)> {
        let mail = self.mail().into_iter();
        mail.map(|one| (one.raw, one.read, one.starred, one.views)).collect()
    }

    /// The message that the server had as number `uid` at first.
    fn message(&self, uid: u32) -> Option<Seen> {
        self.mail().into_iter().find(|one| one.raw == Mail::new(uid).body)
    }

    fn mod_seq(&self, path: &str) -> Option<u64> {
        let folders = self.store.borrow().folders(self.id()).unwrap();
        folders.into_iter().find(|one| one.path == path).unwrap().mod_seq
    }

    fn mod_seqs(&self) -> Vec<Option<u64>> {
        let folders = self.store.borrow().folders(self.id()).unwrap();
        folders.into_iter().map(|one| one.mod_seq).collect()
    }

    fn folder(&self, path: &str) -> i64 {
        let folders = self.store.borrow().folders(self.id()).unwrap();
        folders.into_iter().find(|one| one.path == path).unwrap().id
    }
}

pub(crate) struct Rig {
    pub server: MadeUp,
    pub host: TestHost,
    connector: Connector,
    account: Account,
}

impl Rig {
    pub async fn new(made: Made) -> Rig {
        let host = TestHost::new(made.gmail);
        let server = MadeUp::start(made).await;
        let account = Account {
            id: host.id(),
            server: server.server(),
            name: NAME.into(),
        };
        Rig {
            connector: server.connector().with_round(Duration::from_millis(100)),
            server,
            host,
            account,
        }
    }

    pub async fn sync(&self) -> Result<(), SyncError> {
        sync_once(&self.host, &self.connector, &self.account).await
    }

    /// With a store that has nothing yet.
    fn forget(&mut self, gmail: bool) {
        self.host = TestHost::new(gmail);
        self.account.id = self.host.id();
    }

    /// Everything that a person could see on the server.
    fn on_server(&self) -> String {
        let state = self.server.state();
        format!("{:?} {}", state.folders, state.mod_seq)
    }

    /// The commands that loaded texts since the last call.
    pub fn loaded(&self) -> Vec<String> {
        let commands = std::mem::take(&mut self.server.state().commands);
        commands.into_iter().filter(|one| one.contains("BODY")).collect()
    }
}

/// QRESYNC, CONDSTORE, and neither.
fn kinds(count: u32) -> [Made; 3] {
    let mut all = [Made::gmail(count), Made::gmail(count), Made::gmail(count)];
    all[0].qresync = true;
    all[2].condstore = false;
    all
}

#[tokio::test]
async fn a_second_sync_downloads_nothing_and_the_server_is_only_read() {
    let mut servers = kinds(12).to_vec();
    servers.push(Made::plain(12));
    for made in servers {
        let rig = Rig::new(made).await;
        let before = rig.on_server();
        rig.sync().await.unwrap();
        let mail = rig.host.mail();
        assert_eq!(mail.len(), 12);
        for uid in (1..=12).map(|n| n * 2) {
            assert!(rig.host.message(uid).is_some(), "{uid}");
        }
        let events = rig.host.events.take();
        assert!(events.contains(&Event::Progress { done: 12, total: 12 }), "{events:?}");
        assert!(events
            .iter()
            .any(|one| matches!(one, Event::Changed { lists: true, .. })));
        assert!(rig.host.store.borrow().accounts().unwrap()[0].last_sync.is_some());

        rig.sync().await.unwrap();
        assert_eq!(rig.host.events.take(), []);
        assert_eq!(rig.host.mail(), mail);
        for command in &rig.server.state().commands {
            let starts = [
                "CAPABILITY",
                "AUTHENTICATE PLAIN",
                "ENABLE QRESYNC",
                "LIST ",
                "EXAMINE ",
                "UID SEARCH ALL",
                "UID FETCH ",
            ];
            assert!(starts.iter().any(|start| command.starts_with(start)), "{command}");
        }
        assert_eq!(rig.on_server(), before);
        assert!(!rig.loaded().is_empty());
        rig.sync().await.unwrap();
        assert_eq!(rig.loaded(), [""; 0]);
    }
}

#[tokio::test]
async fn a_cut_at_any_place_loses_nothing_and_stores_nothing_twice() {
    let mut rig = Rig::new(Made::gmail(8)).await;
    rig.sync().await.unwrap();
    let whole = rig.host.content();
    assert_eq!(whole.len(), 8);
    let mut cuts = 0;
    for at in (0..).step_by(173) {
        rig.forget(true);
        rig.server.state().cut = Some(at);
        let first = rig.sync().await;
        // Still there, so the whole exchange is shorter.
        if rig.server.state().cut.take().is_some() {
            first.unwrap();
            break;
        }
        if let Err(error) = first {
            assert!(
                matches!(error, SyncError::Imap(error) if error.retries()),
                "cut at {at}: {error}"
            );
        }
        rig.sync().await.unwrap();
        assert_eq!(rig.host.content(), whole, "cut at {at}");
        cuts += 1;
    }
    assert!(cuts > 10, "{cuts}");
}

#[tokio::test]
async fn changes_made_elsewhere_arrive_without_loading_anything_again() {
    for made in kinds(10) {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        rig.loaded();
        rig.host.events.take();
        let kept = rig.host.message(10).unwrap();
        rig.server.change(ALL_MAIL, 4, |mail| mail.flags.push("\\Seen".into()));
        rig.server.change(ALL_MAIL, 6, |mail| {
            mail.labels = vec!["\"\\\\Inbox\"".into(), "Work".into()];
        });
        rig.server.delete(ALL_MAIL, 8);
        let new = rig.server.arrive(ALL_MAIL);
        rig.sync().await.unwrap();

        assert_eq!(rig.loaded(), [format!("UID FETCH {new} (UID BODY.PEEK[])")]);
        assert_eq!(rig.host.mail().len(), 10);
        assert!(rig.host.message(4).unwrap().read);
        assert!(rig.host.message(8).is_none());
        assert!(rig.host.message(new).is_some());
        assert_eq!(rig.host.message(10).unwrap(), kept);
        let store = rig.host.store.borrow();
        let account = store.accounts().unwrap().remove(0).uid;
        let labels: Vec<String> = store
            .other_folders(&account)
            .unwrap()
            .into_iter()
            .map(|one| one.name)
            .collect();
        assert_eq!(labels, ["Trip \"plans\"", "Work"]);
        // Only the conversations of the four messages.
        let events = rig.host.events.borrow();
        let named: BTreeSet<&String> = events
            .iter()
            .filter_map(|one| match one {
                Event::Changed { conversations, .. } => Some(conversations),
                _ => None,
            })
            .flatten()
            .collect();
        assert!((1..=3).contains(&named.len()), "{events:?}");
    }
}

#[tokio::test]
async fn a_message_moved_to_trash_keeps_its_id() {
    for made in kinds(4) {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        let before = rig.host.message(4).unwrap();
        rig.server.move_mail(ALL_MAIL, 4, TRASH);
        rig.sync().await.unwrap();
        let after = rig.host.message(4).unwrap();
        assert_eq!(after.uid, before.uid);
        assert!(after.views.contains(&"Trash".to_string()), "{after:?}");
        assert_eq!(rig.host.mail().len(), 4);
    }
}

#[tokio::test]
async fn a_renumbered_folder_keeps_ids_wherever_the_connection_is_cut() {
    for (made, path) in [(Made::gmail(6), ALL_MAIL), (Made::plain(6), "INBOX")] {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        let before = rig.host.mail();
        assert_eq!(before.len(), 6);
        for at in (0..).step_by(251) {
            rig.server.renumber(path);
            rig.server.state().cut = Some(at);
            let first = rig.sync().await;
            let cut = rig.server.state().cut.take().is_none();
            if cut {
                rig.sync().await.unwrap();
            } else {
                first.unwrap();
            }
            assert_eq!(rig.host.mail(), before, "cut at {at}");
            if !cut {
                break;
            }
        }
    }
}

#[tokio::test]
async fn an_account_that_moves_ends_with_the_mail_of_its_new_server() {
    let mut rig = Rig::new(Made::plain(6)).await;
    rig.sync().await.unwrap();
    let ids = |rig: &Rig| [4, 8, 12].map(|uid| rig.host.message(uid).unwrap().uid);
    let before = ids(&rig);

    // The same UIDVALIDITY, and numbers that the first server gave to other messages.
    let mut made = Made::plain(0);
    let there = [(2, 8), (4, 12), (6, 100), (9, 4)];
    made.folder("INBOX").mail = there.map(|(number, mail)| (number, Mail::new(mail))).into();
    let second = MadeUp::start(made).await;
    let uid = rig.host.store.borrow().accounts().unwrap()[0].uid.clone();
    let secret = Secret::new(b"made-up".to_vec());
    rig.host
        .store
        .borrow_mut()
        .change_account(&uid, "Studio", "imap", "{}", true, &MemoryKeys::default(), &secret)
        .unwrap();
    rig.account.server = second.server();
    rig.connector = second.connector().with_round(Duration::from_millis(100));
    rig.server = second;
    rig.sync().await.unwrap();

    let mut mail: Vec<Vec<u8>> = rig.host.mail().into_iter().map(|one| one.raw).collect();
    let mut expected: Vec<Vec<u8>> = there.map(|(_, mail)| Mail::new(mail).body).into();
    mail.sort();
    expected.sort();
    assert_eq!(mail, expected);
    assert_eq!(ids(&rig), before);
}

#[tokio::test]
async fn hiding_all_mail_and_showing_it_again_keeps_ids() {
    let rig = Rig::new(Made::gmail(4)).await;
    rig.sync().await.unwrap();
    let before: Vec<String> = rig.host.mail().into_iter().map(|one| one.uid).collect();

    let folders = rig.server.state().folders.clone();
    let mut hidden = folders.clone();
    let all = hidden.remove(2);
    hidden[0].mail = all.mail;
    rig.server.state().folders = hidden;
    rig.sync().await.unwrap();
    let mail = rig.host.mail();
    assert_eq!(mail.iter().map(|one| one.uid.clone()).collect::<Vec<_>>(), before);
    assert!(mail.iter().all(|one| one.views == ["Inbox"]), "{mail:?}");

    rig.server.state().folders = folders;
    rig.sync().await.unwrap();
    let after: Vec<String> = rig.host.mail().into_iter().map(|one| one.uid).collect();
    assert_eq!(after, before);
}

#[tokio::test]
async fn a_list_without_an_inbox_changes_nothing() {
    for made in [Made::gmail(3), Made::plain(3)] {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        let mail = rig.host.mail();
        rig.server
            .state()
            .folders
            .retain(|one| one.path != "INBOX" && one.path != ALL_MAIL);
        let error = rig.sync().await.unwrap_err();
        assert_eq!(
            error.problem(),
            Problem::Server(ImapError::Server(CheckError::Unexpected))
        );
        assert_eq!(rig.host.mail(), mail);
    }
}

#[tokio::test]
async fn a_refused_message_arrives_later_and_one_always_refused_holds_nothing_up() {
    let mut made = Made::gmail(10);
    made.refused = [4].into();
    let rig = Rig::new(made).await;
    rig.sync().await.unwrap();
    assert_eq!(rig.host.mail().len(), 9);
    rig.server.state().refused.clear();
    rig.sync().await.unwrap();
    assert_eq!(rig.host.mail().len(), 10);

    let mut made = Made::gmail(10);
    made.refused = [4].into();
    let rig = Rig::new(made).await;
    rig.sync().await.unwrap();
    rig.sync().await.unwrap();
    rig.loaded();
    // Not due again yet, and it may be one that moved, so nothing is removed.
    rig.server.delete(ALL_MAIL, 6);
    rig.sync().await.unwrap();
    assert_eq!(rig.loaded(), [""; 0]);
    assert_eq!(rig.host.mail().len(), 9);
    // After the third time, it no longer holds anything up.
    let folder = rig.host.folder(ALL_MAIL);
    rig.host.store.borrow_mut().add_refused(folder, 7, 4, 0).unwrap();
    rig.sync().await.unwrap();
    assert_eq!(rig.host.mail().len(), 8);
}

#[tokio::test]
async fn numbers_that_are_missing_from_the_list_remove_nothing() {
    for made in [Made::gmail(4), Made::plain(4)] {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        let mail = rig.host.mail();
        rig.server.state().answers = vec![("UID SEARCH ALL", "* SEARCH 2\r\n".into())];
        rig.sync().await.unwrap();
        assert_eq!(rig.host.mail(), mail);
    }
}

#[tokio::test]
async fn a_long_download_pauses_and_removes_nothing_until_it_is_done() {
    let rig = Rig::new(Made::gmail(4)).await;
    rig.sync().await.unwrap();
    let before = rig.host.message(4).unwrap();
    rig.server.move_mail(ALL_MAIL, 4, TRASH);
    let new = rig.server.arrive(ALL_MAIL);
    let once = || async {
        let mut imap = crate::engine::connect(&rig.host, &rig.connector, &rig.account).await?;
        let memory = &mut Default::default();
        crate::engine::sync(&rig.host, &mut imap, &rig.account, Duration::ZERO, memory).await
    };
    // All Mail comes before Trash.
    assert!(once().await.unwrap().more);
    assert!(rig.host.message(new).is_some());
    assert_eq!(rig.host.message(4).unwrap(), before);
    assert!(!once().await.unwrap().more);
    let after = rig.host.message(4).unwrap();
    assert_eq!(after.uid, before.uid);
    assert!(after.views.contains(&"Trash".to_string()), "{after:?}");
}

#[tokio::test]
async fn a_reply_read_only_in_part_is_asked_for_again() {
    for made in kinds(6).into_iter().take(2) {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        let mod_seq = rig.host.mod_seq(ALL_MAIL);
        rig.server.change(ALL_MAIL, 4, |mail| mail.flags.push("\\Seen".into()));
        let new = rig.server.arrive(ALL_MAIL);
        rig.server.state().partial = [4, new].into();
        rig.sync().await.unwrap();
        assert_eq!(rig.host.mod_seq(ALL_MAIL), mod_seq);
        assert!(!rig.host.message(4).unwrap().read);
        assert!(rig.host.message(new).is_none());

        rig.server.state().partial.clear();
        rig.sync().await.unwrap();
        assert!(rig.host.message(4).unwrap().read);
        assert!(rig.host.message(new).is_some());
    }
}

#[tokio::test]
async fn a_message_that_was_gone_before_it_arrived_holds_nothing_up() {
    for (made, path) in [(Made::gmail(6), ALL_MAIL), (Made::plain(6), "INBOX")] {
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        let new = rig.server.arrive(path);
        rig.server.state().partial = [new].into();
        rig.sync().await.unwrap();
        rig.server.state().partial.clear();
        rig.server.delete(path, new);
        rig.server.delete(path, 6);
        rig.sync().await.unwrap();
        assert!(rig.host.message(6).is_none());
        assert_eq!(rig.host.mail().len(), 5);
        let folder = rig.host.folder(path);
        assert_eq!(rig.host.store.borrow().refused(folder, 7).unwrap(), []);
    }
}

/// A server that says BYE and hangs up at a FETCH of `bad`, with the folder where that message is.
async fn hanging(mut made: Made, path: &str, bad: u32, at: &'static str) -> Rig {
    made.folder(path);
    (made.hangs_up, made.hangs_up_at) = ([bad].into(), at);
    Rig::new(made).await
}

/// Syncs until one works, which must be the fourth at the latest. Each one before ends with the connection.
async fn until_synced(rig: &Rig) {
    for _ in 0..3 {
        match rig.sync().await {
            Ok(()) => return,
            Err(error) => assert_eq!(error.problem(), Problem::Server(ImapError::Unreadable)),
        }
    }
    rig.sync().await.unwrap();
}

#[tokio::test]
async fn a_message_that_ends_the_connection_holds_nothing_else_up() {
    let mut plain = Made::plain(60);
    plain.folder("Sent").mail = [(1, Mail::new(1001))].into();
    for (made, path, others) in [(Made::gmail(60), ALL_MAIL, 59), (plain, "INBOX", 60)] {
        let rig = hanging(made, path, 60, "BODY.PEEK[]").await;
        until_synced(&rig).await;
        assert_eq!(rig.host.mail().len(), others);
        assert!(rig.host.message(60).is_none());
        let folder = rig.host.folder(path);
        let waiting = || rig.host.store.borrow().refused(folder, 7).unwrap();
        assert!(matches!(
            waiting()[..],
            [Refused {
                server_uid: 60,
                tries: 2,
                ..
            }]
        ));

        // It may be one that moved, so nothing is removed yet.
        rig.server.delete(path, 4);
        rig.sync().await.unwrap();
        assert!(rig.host.message(4).is_some());
        // The third time. These words are the server's own, so from then on it holds nothing up.
        rig.host.later.set(5 * 60 + 1);
        assert!(rig.sync().await.is_err());
        rig.sync().await.unwrap();
        assert!(rig.host.message(4).is_none());

        rig.server.state().hangs_up.clear();
        rig.host.later.set(24 * 60 * 60);
        rig.sync().await.unwrap();
        assert!(rig.host.message(60).is_some());
        assert_eq!(waiting(), []);
    }
}

#[tokio::test]
async fn a_connection_that_ends_at_the_details_is_passed_too() {
    let mut made = Made::gmail(10);
    made.folder(ALL_MAIL).mail.get_mut(&4).unwrap().size = Some(MOST_MESSAGE + 1);
    let rig = hanging(made, ALL_MAIL, 8, "INTERNALDATE").await;
    until_synced(&rig).await;
    assert_eq!(rig.host.mail().len(), 8);
    // The one that is too large was lost with the rest, and is not waited for.
    let folder = rig.host.folder(ALL_MAIL);
    let waiting = rig.host.store.borrow().refused(folder, 7).unwrap();
    assert!(matches!(waiting[..], [Refused { server_uid: 8, .. }]), "{waiting:?}");
}

#[tokio::test]
async fn the_old_copy_of_a_refused_message_stays_until_it_leaves_the_server() {
    let rig = Rig::new(Made::gmail(6)).await;
    rig.sync().await.unwrap();
    let [gone, unreadable] = [6, 4].map(|uid| rig.host.message(uid).unwrap().uid);
    rig.server.delete(ALL_MAIL, 6);
    rig.server.renumber(ALL_MAIL);
    rig.server.state().refused = [1004].into();
    rig.sync().await.unwrap();
    assert!(rig.host.store.borrow().message_id(&gone).is_ok());
    // Twice more, and not due again.
    let folder = rig.host.folder(ALL_MAIL);
    for _ in 0..2 {
        rig.host
            .store
            .borrow_mut()
            .add_refused(folder, 8, 1004, i64::MAX / 2)
            .unwrap();
    }
    rig.sync().await.unwrap();
    assert!(rig.host.store.borrow().message_id(&unreadable).is_ok());
    rig.server.delete(ALL_MAIL, 1004);
    rig.sync().await.unwrap();
    for uid in [&gone, &unreadable] {
        assert!(rig.host.store.borrow().message_id(uid).is_err());
    }
}

#[tokio::test]
async fn changed_flags_arrive_when_the_server_counts_from_lower_or_not_at_all() {
    for mut made in kinds(6).into_iter().take(2) {
        made.mod_seq = 10;
        let rig = Rig::new(made).await;
        rig.sync().await.unwrap();
        // The change keeps its old count, so asking for what is newer gives nothing.
        for (uid, no_mod_seq) in [(4, false), (6, true)] {
            {
                let mut state = rig.server.state();
                (state.mod_seq, state.no_mod_seq) = (5, no_mod_seq);
                let mail = state.folder(ALL_MAIL).mail.get_mut(&uid).unwrap();
                mail.flags.push("\\Seen".into());
            }
            rig.sync().await.unwrap();
            assert!(rig.host.message(uid).unwrap().read, "{no_mod_seq}");
            rig.server.state().mod_seq = 10;
        }
    }
}

#[tokio::test]
async fn a_folder_of_all_mail_elsewhere_than_gmail_is_left_out() {
    let mut made = Made::plain(3);
    let mut everything = made.folders[0].clone();
    everything.path = "Everything".into();
    everything.marks = "\\HasNoChildren".into();
    everything.mail.retain(|uid, _| *uid == 2);
    everything.mail.insert(100, Mail::new(100));
    made.folders.push(everything);
    let rig = Rig::new(made).await;
    // As a plain folder first, which is how an account has it from before.
    rig.sync().await.unwrap();
    let count = || {
        let store = rig.host.store.borrow();
        let account = store.accounts().unwrap().remove(0).uid;
        store.count_messages(&account).unwrap()
    };
    assert_eq!(count(), 5);
    let inbox = rig.host.message(4).unwrap();

    rig.server.state().folder("Everything").marks = "\\All".into();
    rig.sync().await.unwrap();
    assert_eq!((count(), rig.host.mail().len()), (3, 3));
    assert!(rig.host.message(2).is_some());
    assert_eq!(rig.host.message(4).unwrap(), inbox);
}

#[tokio::test]
async fn a_server_that_always_has_news_is_synced_less_often() {
    let mut made = Made::gmail(2);
    made.nags = true;
    let rig = Rig::new(made).await;
    let check = Notify::new();
    watching(&rig, &check, async {
        let start = Instant::now();
        let waits = || rig.server.state().commands.iter().filter(|one| *one == "IDLE").count();
        until(|| waits() >= 4).await;
        // The second comes after one second, and the third after two.
        assert!(start.elapsed() >= Duration::from_secs(3), "{:?}", start.elapsed());
    })
    .await;
}

#[tokio::test]
async fn a_message_that_is_too_large_is_skipped() {
    let mut made = Made::gmail(4);
    made.folder(ALL_MAIL).mail.get_mut(&4).unwrap().size = Some(MOST_MESSAGE + 1);
    let rig = Rig::new(made).await;
    rig.sync().await.unwrap();
    rig.sync().await.unwrap();
    assert_eq!(rig.host.mail().len(), 3);
    let folder = rig.host.folder(ALL_MAIL);
    assert_eq!(rig.host.store.borrow().refused(folder, 7).unwrap(), []);
}

#[tokio::test]
async fn a_damaged_message_comes_back() {
    let rig = Rig::new(Made::gmail(4)).await;
    rig.sync().await.unwrap();
    let before = rig.host.message(4).unwrap();
    let id = rig.host.store.borrow().message_id(&before.uid).unwrap();
    assert!(rig.host.store.borrow_mut().mark_damaged(id).unwrap());
    rig.loaded();
    rig.sync().await.unwrap();
    assert_eq!(rig.loaded(), ["UID FETCH 4 (UID BODY.PEEK[])"]);
    assert_eq!(rig.host.message(4).unwrap(), before);
}

#[tokio::test]
async fn a_full_disk_loses_nothing() {
    let mut rig = Rig::new(Made::gmail(6)).await;
    rig.sync().await.unwrap();
    let whole = rig.host.content();
    for room in (0..).step_by(3) {
        rig.forget(true);
        rig.host.room.set(Some(room));
        let first = rig.sync().await;
        if rig.host.room.take() != Some(0) {
            first.unwrap();
            break;
        }
        if let Err(error) = first {
            assert_eq!(error.problem(), Problem::DiskFull, "{room}");
        }
        // Where the next sync starts is stored only after every message.
        if rig.host.mail().len() < 6 {
            assert!(rig.host.mod_seqs().iter().all(Option::is_none), "{room}");
        }
        rig.sync().await.unwrap();
        assert_eq!(rig.host.content(), whole, "{room}");
    }
}

/// Drops the future after it was polled this many times.
async fn stopped<F: Future>(future: F, mut polls: usize) -> Option<F::Output> {
    let mut future = pin!(future);
    poll_fn(|context| {
        if polls == 0 {
            return Poll::Ready(None);
        }
        polls -= 1;
        future.as_mut().poll(context).map(Some)
    })
    .await
}

#[tokio::test]
async fn a_sync_that_is_stopped_at_any_place_continues() {
    let rig = Rig::new(Made::gmail(8)).await;
    for polls in 1.. {
        if let Some(done) = stopped(rig.sync(), polls).await {
            done.unwrap();
            break;
        }
    }
    let mail = rig.host.mail();
    assert_eq!(mail.len(), 8);
    for uid in (1..=8).map(|n| n * 2) {
        assert!(rig.host.message(uid).is_some(), "{uid}");
    }

    rig.server.move_mail(ALL_MAIL, 4, TRASH);
    rig.server.delete(ALL_MAIL, 6);
    rig.server.renumber(ALL_MAIL);
    for polls in 1.. {
        if let Some(done) = stopped(rig.sync(), polls).await {
            done.unwrap();
            break;
        }
    }
    let after = rig.host.mail();
    assert_eq!(after.len(), 7);
    for one in &after {
        assert!(
            mail.iter().any(|old| old.uid == one.uid && old.raw == one.raw),
            "{one:?}"
        );
    }
}

#[tokio::test]
async fn an_old_token_is_renewed_once() {
    let mut rig = Rig::new(Made::gmail(1)).await;
    rig.host.token = true;
    rig.sync().await.unwrap();
    assert_eq!(rig.host.sign_ins.get(), 2);
    assert_eq!(rig.host.mail().len(), 1);
}

#[tokio::test]
async fn a_daily_limit_ends_the_sync() {
    let mut made = Made::gmail(2);
    made.over_limit = true;
    let rig = Rig::new(made).await;
    let error = rig.sync().await.unwrap_err();
    assert_eq!(error.problem(), Problem::Server(ImapError::Limit));
    rig.server.state().over_limit = false;
    rig.sync().await.unwrap();
    assert_eq!(rig.host.mail().len(), 2);
}

async fn until(mut done: impl FnMut() -> bool) {
    while !done() {
        sleep(Duration::from_millis(20)).await;
    }
}

/// Runs the watch beside `script`, which must end first.
async fn watching(rig: &Rig, check: &Notify, script: impl Future<Output = ()>) {
    let watch = watch(&rig.host, &rig.connector, &rig.account, check);
    let both = async {
        tokio::select! {
            () = watch => panic!("the watch ended"),
            () = script => {}
        }
    };
    timeout(Duration::from_secs(60), both).await.unwrap();
}

#[tokio::test]
async fn new_mail_arrives_with_and_without_idle() {
    for idle in [true, false] {
        let mut made = Made::gmail(2);
        made.idle = idle;
        let rig = Rig::new(made).await;
        let check = Notify::new();
        let well = |rig: &Rig| rig.host.events.borrow().contains(&Event::State(None));
        watching(&rig, &check, async {
            until(|| well(&rig)).await;
            rig.server.arrive(ALL_MAIL);
            until(|| rig.host.mail().len() == 3).await;
            // Asked for, which does not cost a new sign-in.
            rig.host.events.take();
            check.notify_one();
            until(|| well(&rig)).await;
            assert_eq!(rig.host.sign_ins.get(), 1);
        })
        .await;
    }
}

#[tokio::test]
async fn after_a_daily_limit_the_watch_waits_until_asked() {
    let mut made = Made::gmail(2);
    made.over_limit = true;
    let rig = Rig::new(made).await;
    let check = Notify::new();
    let limit = Event::State(Some(Problem::Server(ImapError::Limit)));
    watching(&rig, &check, async {
        until(|| rig.host.events.borrow().contains(&limit)).await;
        rig.server.state().over_limit = false;
        sleep(Duration::from_millis(500)).await;
        assert_eq!(rig.host.sign_ins.get(), 1);
        check.notify_one();
        until(|| rig.host.mail().len() == 2).await;
    })
    .await;
}

#[tokio::test]
async fn the_watch_ends_when_the_account_is_removed() {
    let rig = Rig::new(Made::gmail(2)).await;
    let check = Notify::new();
    let watch = watch(&rig.host, &rig.connector, &rig.account, &check);
    let remove = async {
        until(|| rig.host.events.borrow().contains(&Event::State(None))).await;
        let mut store = rig.host.store.borrow_mut();
        let uid = store.accounts().unwrap().remove(0).uid;
        store.begin_removing(&uid).unwrap();
        check.notify_one();
    };
    let both = async { tokio::join!(watch, remove) };
    timeout(Duration::from_secs(60), both).await.unwrap();
}

#[test]
fn waits_are_spread_and_never_longer() {
    for _ in 0..100 {
        let wait = spread(FIRST);
        assert!(wait >= FIRST / 2 && wait <= FIRST, "{wait:?}");
    }
}

/// One sync as the watch runs it, which keeps `memory`. A server that stalls is waited for in paused time.
async fn watched(rig: &Rig, memory: &mut engine::Memory, limit: Duration) -> Result<(), SyncError> {
    {
        let mut state = rig.server.state();
        state.stalled = false;
        state.commands.clear();
    }
    memory.progressed = false;
    let sync = async {
        let mut imap = engine::connect(&rig.host, &rig.connector, &rig.account).await?;
        let seen = engine::sync(&rig.host, &mut imap, &rig.account, limit, memory).await;
        seen.map(drop)
    };
    let clock = async {
        until(|| rig.server.state().stalled).await;
        // What the server sent before it stalled arrives in real time.
        sleep(Duration::from_millis(200)).await;
        tokio::time::pause();
        std::future::pending::<()>().await
    };
    let result = tokio::select! {
        result = sync => result,
        () = clock => unreachable!(),
    };
    if rig.server.state().stalled {
        tokio::time::resume();
    }
    result
}

/// The folders that were opened, or the numbers of each FETCH that holds `at`.
fn asked(rig: &Rig, at: &str) -> Vec<String> {
    let commands = &rig.server.state().commands;
    let word = |one: &String| match at {
        "EXAMINE" => one
            .strip_prefix("EXAMINE \"")
            .and_then(|rest| rest.split('"').next())
            .map(String::from),
        _ => one
            .contains(at)
            .then(|| one.split(' ').nth(2).unwrap_or_default().to_string()),
    };
    commands.iter().filter_map(word).collect()
}

/// A plain server with 2, 4, and 6 in the inbox, and two messages in Sent.
fn two_folders() -> Made {
    let mut made = Made::plain(3);
    made.folder("Sent").mail = [(1, Mail::new(1001)), (2, Mail::new(1002))].into();
    made
}

fn fails(at: &'static str, path: &str, uid: Option<u32>, how: How) -> Option<Fails> {
    let path = path.into();
    Some(Fails { at, path, uid, how })
}

#[tokio::test]
async fn each_way_a_server_fails_at_each_step() {
    use CheckError::{Busy, TooSlow, Unexpected};
    let no = How::Says("NO [NONEXISTENT] no");
    let ways = [
        (How::Drop, ImapError::Lost),
        (How::Bye("FETCH failed"), ImapError::Unreadable),
        (How::Stall, ImapError::Server(TooSlow)),
        (How::Says("BAD no"), ImapError::Server(Unexpected)),
        (no, ImapError::Rejected),
        (How::Says("NO [UNAVAILABLE] later"), ImapError::Server(Busy)),
        (How::TooLarge, ImapError::Server(Unexpected)),
    ];
    let steps = [
        ("EXAMINE", "Sent", None),
        ("EXAMINE", "INBOX", None),
        ("INTERNALDATE", "INBOX", Some(4)),
        ("BODY.PEEK[]", "INBOX", Some(4)),
    ];
    let every: &[&str] = &["Archive", "INBOX", "Sent", "Trash"];
    let halves: &[&str] = &["2,4,6", "4", "6", "1:2"];
    for (at, path, uid) in steps {
        for (how, error) in ways {
            // For three syncs in a row: the error, what was asked, and whether the waits start again.
            let (bad, ok) = (Some(error), None);
            let expected: [(Option<ImapError>, &[&str], bool); 3] = match (at, path, how == no) {
                // A folder that has mail to download is opened a second time.
                ("EXAMINE", "Sent", false) => [
                    (bad, &["Archive", "INBOX", "Sent"], false),
                    (ok, &["Archive", "INBOX", "Trash", "INBOX"], true),
                    (ok, &["Archive", "INBOX", "Trash"], false),
                ],
                ("EXAMINE", "Sent", true) => [
                    (ok, &["Archive", "INBOX", "Sent", "Trash", "INBOX"], true),
                    (ok, every, false),
                    (ok, every, false),
                ],
                ("EXAMINE", _, false) => [
                    (bad, &["Archive", "INBOX"], false),
                    (bad, &["Archive", "INBOX"], false),
                    (bad, &["Archive", "Sent", "Trash", "Sent"], true),
                ],
                ("EXAMINE", _, true) => [
                    (bad, &["Archive", "INBOX", "Sent", "Trash", "Sent"], true),
                    (bad, every, false),
                    (bad, every, false),
                ],
                (_, _, true) => [(ok, halves, true), (ok, &["4"], true), (ok, &[], false)],
                ("INTERNALDATE", _, false) => [
                    (bad, &["2,4,6"], false),
                    (bad, &["6", "4"], true),
                    (bad, &["2", "1:2", "4"], true),
                ],
                _ => [
                    (bad, &["2,4,6"], true),
                    (bad, &["6", "4"], true),
                    (bad, &["1:2", "4"], true),
                ],
            };
            let rig = Rig::new(two_folders()).await;
            rig.server.state().fails = fails(at, path, uid, how);
            let mut memory = engine::Memory::default();
            for (number, (error, commands, progressed)) in expected.into_iter().enumerate() {
                let row = format!("{at} {path} {how:?}, sync {}", number + 1);
                let result = watched(&rig, &mut memory, Duration::MAX).await;
                let found = result.as_ref().err().map(SyncError::problem);
                assert_eq!(found, error.map(Problem::Server), "{row}");
                assert_eq!(asked(&rig, at), commands, "{row}");
                assert_eq!(memory.progressed, progressed, "{row}");
                if let Err(error) = result {
                    let mut wait = FIRST * 4;
                    pause_after(&error, memory.progressed, &mut wait);
                    assert_eq!(wait, if progressed { FIRST * 2 } else { FIRST * 8 }, "{row}");
                }
            }
            let there: &[u32] = match (at, path) {
                ("EXAMINE", "INBOX") => &[1001, 1002],
                ("EXAMINE", _) => &[2, 4, 6],
                _ => &[2, 6, 1001, 1002],
            };
            for uid in there {
                assert!(rig.host.message(*uid).is_some(), "{at} {path} {how:?}: {uid}");
            }
        }
    }
}

#[tokio::test]
async fn a_folder_that_was_left_out_is_tried_again_later() {
    let rig = Rig::new(two_folders()).await;
    rig.server.state().fails = fails("EXAMINE", "Sent", None, How::Drop);
    let mut memory = engine::Memory::default();
    assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
    rig.server.state().fails = None;
    let done = || rig.host.store.borrow().accounts().unwrap()[0].last_sync.is_some();
    watched(&rig, &mut memory, Duration::MAX).await.unwrap();
    // Sent was never fetched, so this was no whole sync.
    assert!(rig.host.message(1001).is_none() && !done());
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5 * 60 + 1)).await;
    tokio::time::resume();
    watched(&rig, &mut memory, Duration::MAX).await.unwrap();
    assert!(rig.host.message(1001).is_some() && done());
}

#[tokio::test]
async fn the_inbox_is_tried_again_soon_and_when_the_person_asks() {
    let rig = Rig::new(two_folders()).await;
    let mut memory = engine::Memory::default();
    rig.server.state().fails = fails("EXAMINE", "INBOX", None, How::Drop);
    // However often it failed, it waits no longer.
    for _ in 0..4 {
        assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(5 * 60 + 1)).await;
        tokio::time::resume();
        assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
        assert!(asked(&rig, "EXAMINE").contains(&"INBOX".to_string()));
    }
    rig.server.state().fails = None;
    assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
    assert!(rig.host.message(2).is_none());
    memory.retry();
    watched(&rig, &mut memory, Duration::MAX).await.unwrap();
    assert!(rig.host.message(2).is_some());
}

#[tokio::test]
async fn after_a_drop_the_lost_ones_come_before_newer_mail() {
    let rig = Rig::new(two_folders()).await;
    rig.server.state().fails = fails("BODY.PEEK[]", "INBOX", Some(4), How::Drop);
    assert!(rig.sync().await.is_err());
    rig.server.state().fails = None;
    let new = rig.server.arrive("INBOX");
    rig.server.state().commands.clear();
    rig.sync().await.unwrap();
    assert_eq!(asked(&rig, "BODY.PEEK[]"), ["6", "4", &new.to_string(), "1:2"]);
}

#[tokio::test]
async fn a_first_sync_counts_only_when_nothing_is_left() {
    let rig = Rig::new(two_folders()).await;
    let account = || rig.host.store.borrow().accounts().unwrap().remove(0);
    rig.host
        .store
        .borrow_mut()
        .set_problem(rig.account.id, Some("old"))
        .unwrap();
    let mut memory = engine::Memory::default();
    // Stops after the inbox.
    watched(&rig, &mut memory, Duration::ZERO).await.unwrap();
    assert_eq!((account().last_sync, account().problem), (None, None));
    watched(&rig, &mut memory, Duration::MAX).await.unwrap();
    assert!(account().last_sync.is_some());
}

#[tokio::test]
async fn a_server_in_trouble_for_everything_gives_up_no_message() {
    let rig = Rig::new(Made::plain(3)).await;
    rig.server.state().fails = fails("INTERNALDATE", "INBOX", None, How::Says("NO [UNAVAILABLE] later"));
    let mut memory = engine::Memory::default();
    // Each message is asked for alone once.
    for _ in 0..3 {
        assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
        // Nothing got anywhere, so the waits keep growing.
        assert!(!memory.progressed);
    }
    rig.server.state().fails = None;
    watched(&rig, &mut memory, Duration::MAX).await.unwrap();
    assert_eq!(rig.host.mail().len(), 3);
}

#[tokio::test]
async fn only_a_refusal_of_the_server_lets_removing_go_on() {
    let ways = [
        (How::Drop, true),
        (How::Bye("Server shutting down."), true),
        (How::Bye("Disconnected for inactivity."), true),
        (How::Bye("FETCH failed"), false),
        (How::Says("NO [UNAVAILABLE] later"), true),
        (How::Says("BAD no"), false),
    ];
    for (how, holds) in ways {
        let rig = Rig::new(two_folders()).await;
        rig.sync().await.unwrap();
        let new = rig.server.arrive("INBOX");
        rig.server.delete("INBOX", 2);
        rig.server.state().fails = fails("BODY.PEEK[]", "INBOX", Some(new), how);
        // With the others, then alone twice.
        for _ in 0..3 {
            assert!(rig.sync().await.is_err(), "{how:?}");
        }
        let folder = rig.host.folder("INBOX");
        let one = rig.host.store.borrow().refused(folder, 7).unwrap()[0];
        assert_eq!((one.tries, one.last < 0), (2, holds), "{how:?}");
        // Due for the third time, and then not again.
        rig.host.later.set(5 * 60 + 1);
        assert!(rig.sync().await.is_err(), "{how:?}");
        // What is held back for good is said.
        let end = Event::State(holds.then_some(Problem::Held));
        let check = Notify::new();
        watching(&rig, &check, until(|| rig.host.events.borrow().contains(&end))).await;
        assert_eq!(rig.host.message(2).is_some(), holds, "{how:?}");
        // Until the message arrives.
        rig.server.state().fails = None;
        rig.host.later.set(24 * 60 * 60);
        rig.host.events.take();
        let well = Event::State(None);
        watching(&rig, &check, until(|| rig.host.events.borrow().contains(&well))).await;
        assert!(
            rig.host.message(2).is_none() && rig.host.message(new).is_some(),
            "{how:?}"
        );
    }
}

/// One sync, and whether something was held back at its end.
async fn held(rig: &Rig, memory: &mut engine::Memory) -> bool {
    let mut imap = engine::connect(&rig.host, &rig.connector, &rig.account).await.unwrap();
    let seen = engine::sync(&rig.host, &mut imap, &rig.account, Duration::MAX, memory).await;
    seen.unwrap().held
}

#[tokio::test]
async fn what_is_held_back_stays_so_until_its_folder_says_otherwise() {
    let rig = Rig::new(two_folders()).await;
    rig.sync().await.unwrap();
    let new = rig.server.arrive("Sent");
    rig.server.delete("INBOX", 2);
    rig.server.state().fails = fails("BODY.PEEK[]", "Sent", Some(new), How::Drop);
    for later in [0, 0, 0, 5 * 60 + 1] {
        rig.host.later.set(later);
        assert!(rig.sync().await.is_err());
    }
    let mut memory = engine::Memory::default();
    // Mail that arrives beside it changes nothing.
    for _ in 0..3 {
        let other = rig.server.arrive("INBOX");
        assert!(held(&rig, &mut memory).await);
        assert!(rig.host.message(other).is_some() && rig.host.message(2).is_some());
    }
    // Nor does a folder that stays closed, or that is left out after it ended the connection.
    rig.server.state().fails = fails("EXAMINE", "Sent", None, How::Says("NO [NONEXISTENT] no"));
    assert!(held(&rig, &mut memory).await, "closed");
    assert!(rig.host.message(2).is_some(), "closed");
    rig.server.state().fails = fails("EXAMINE", "Sent", None, How::Drop);
    assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
    assert!(held(&rig, &mut memory).await, "left out");
    assert!(rig.host.message(2).is_some(), "left out");
    // It leaves the server.
    rig.server.state().fails = None;
    rig.server.delete("Sent", new);
    memory.retry();
    assert!(!held(&rig, &mut memory).await);
    assert!(rig.host.message(2).is_none());
}

#[tokio::test]
async fn a_message_that_was_lost_on_its_way_to_a_closed_folder_stays() {
    for (drops, broke) in [(1, false), (2, false), (1, true)] {
        let rig = Rig::new(two_folders()).await;
        rig.sync().await.unwrap();
        let new = rig.server.move_mail("INBOX", 2, "Sent");
        rig.server.state().fails = fails("BODY.PEEK[]", "Sent", Some(new), How::Drop);
        for _ in 0..drops {
            assert!(rig.sync().await.is_err());
        }
        let mut memory = engine::Memory::default();
        if broke {
            // The folder ends the connection first, and is left out until its wait is over.
            rig.server.state().fails = fails("EXAMINE", "Sent", None, How::Drop);
            assert!(watched(&rig, &mut memory, Duration::MAX).await.is_err());
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(5 * 60 + 1)).await;
            tokio::time::resume();
        }
        rig.server.state().fails = fails("EXAMINE", "Sent", None, How::Says("NO [NONEXISTENT] no"));
        assert!(held(&rig, &mut memory).await, "{drops} {broke}");
        let mail = rig.host.content();
        assert!(rig.host.message(2).is_some(), "{drops}");
        rig.server.state().fails = None;
        assert!(!held(&rig, &mut memory).await, "{drops}");
        assert_eq!(rig.host.content().len(), mail.len(), "{drops}");
    }
}

#[tokio::test]
async fn a_folder_that_always_counts_more_than_it_lists_is_said() {
    let rig = Rig::new(two_folders()).await;
    rig.sync().await.unwrap();
    rig.server.state().answers = vec![("UID SEARCH ALL", "* SEARCH 2\r\n".into())];
    let mut memory = engine::Memory::default();
    for said in [false, false, true, true] {
        assert_eq!(held(&rig, &mut memory).await, said);
    }
    assert!(rig.host.message(2).is_some());
    rig.server.state().answers.clear();
    assert!(!held(&rig, &mut memory).await);
}

#[tokio::test]
async fn the_word_of_the_server_counts_from_one_after_a_drop() {
    let rig = Rig::new(two_folders()).await;
    rig.sync().await.unwrap();
    let new = rig.server.arrive("INBOX");
    rig.server.delete("INBOX", 2);
    let folder = rig.host.folder("INBOX");
    let tries = || rig.host.store.borrow().refused(folder, 7).unwrap()[0].tries;
    let day = 24 * 60 * 60;
    // With the others, and then alone three times.
    rig.server.state().fails = fails("BODY.PEEK[]", "INBOX", Some(new), How::Drop);
    for later in [0, 0, 0, day] {
        rig.host.later.set(later);
        assert!(rig.sync().await.is_err());
    }
    assert_eq!(tries(), 3);
    rig.server.state().fails = fails("BODY.PEEK[]", "INBOX", Some(new), How::Bye("FETCH failed"));
    for (count, later) in [(1, 2 * day), (2, 3 * day)] {
        rig.host.later.set(later);
        assert!(rig.sync().await.is_err());
        assert_eq!(tries(), count);
        assert!(rig.host.message(2).is_some(), "{count}");
    }
    // Not due, so this one ends well, and still removes nothing.
    rig.sync().await.unwrap();
    assert!(rig.host.message(2).is_some());
    rig.host.later.set(4 * day);
    assert!(rig.sync().await.is_err());
    rig.sync().await.unwrap();
    assert!(rig.host.message(2).is_none());
}

/// What a person did elsewhere before the sync that is cut.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Before {
    Nothing,
    Renumbered,
    Moved,
    /// Only at Gmail: All Mail was hidden, or shown again.
    Hidden,
    Shown,
}

/// Its mail is then in the inbox only. Gives the folders from before.
fn hide_all_mail(rig: &Rig) -> Vec<MadeFolder> {
    let mut state = rig.server.state();
    let folders = state.folders.clone();
    let all = state.folders.remove(2);
    state.folders[0].mail = all.mail;
    folders
}

/// An account whose next sync has this to do.
async fn about_to_sync(gmail: bool, before: Before) -> Rig {
    let (mut made, inbox, trash) = match gmail {
        true => (Made::gmail(3), ALL_MAIL, TRASH),
        false => (two_folders(), "INBOX", "Trash"),
    };
    let mail = &mut made.folder(inbox).mail;
    mail.get_mut(&4).unwrap().flags.push("\\Seen".into());
    mail.get_mut(&6).unwrap().flags.push("\\Flagged".into());
    let rig = Rig::new(made).await;
    if before != Before::Nothing {
        rig.sync().await.unwrap();
    }
    match before {
        Before::Nothing => {}
        Before::Renumbered => rig.server.renumber(inbox),
        Before::Moved => drop(rig.server.move_mail(inbox, 4, trash)),
        Before::Hidden => drop(hide_all_mail(&rig)),
        Before::Shown => {
            let folders = hide_all_mail(&rig);
            rig.sync().await.unwrap();
            rig.server.state().folders = folders;
        }
    }
    rig
}

fn paths(rig: &Rig) -> Vec<String> {
    let folders = rig.host.store.borrow().folders(rig.host.id()).unwrap();
    folders.into_iter().map(|one| one.path).collect()
}

#[tokio::test]
async fn a_cut_at_every_step_takes_nothing_away_and_shows_nothing_twice() {
    let both = [Before::Nothing, Before::Renumbered, Before::Moved];
    let only_gmail = [Before::Hidden, Before::Shown];
    for (gmail, all) in [(false, both.to_vec()), (true, [&both[..], &only_gmail].concat())] {
        for before in all {
            let rig = about_to_sync(gmail, before).await;
            rig.server.state().sent.clear();
            rig.sync().await.unwrap();
            let whole = (rig.host.content(), paths(&rig));
            // After each reply, also a short one, and at many places inside the long ones.
            let (mut end, mut steps) = (0, BTreeSet::new());
            for sent in &rig.server.state().sent {
                steps.insert(end);
                end += sent;
            }
            steps.extend((0..end).step_by(97));
            let mut cuts = 0;
            for at in steps {
                let case = format!("gmail {gmail}, {before:?}, cut at {at}");
                let rig = about_to_sync(gmail, before).await;
                let shown = rig.host.mail();
                rig.server.state().cut = Some(at);
                let first = rig.sync().await;
                assert!(first.is_err() && rig.server.state().cut.is_none(), "{case}");
                // Elsewhere than at Gmail, a moved message is a new one, and both show until the old one goes.
                let moved = |raw: &[u8]| !gmail && before == Before::Moved && raw == Mail::new(4).body;
                let check = |now: &[Seen]| {
                    for old in &shown {
                        let mut same = now.iter().filter(|one| one.raw == old.raw);
                        assert!(
                            same.any(|one| one.uid == old.uid || moved(&old.raw)),
                            "{case}: {old:?} is gone"
                        );
                    }
                    for one in now {
                        let count = now.iter().filter(|other| other.raw == one.raw).count();
                        assert!(count == 1 || moved(&one.raw), "{case}: twice {one:?}");
                    }
                };
                check(&rig.host.mail());
                // A second cut somewhere else, which can come when a lost message is asked for alone.
                rig.server.state().cut = Some((at * 7 + 31) % end);
                let _ = rig.sync().await;
                rig.server.state().cut = None;
                check(&rig.host.mail());
                rig.sync().await.unwrap();
                check(&rig.host.mail());
                assert_eq!((rig.host.content(), paths(&rig)), whole, "{case}");
                cuts += 1;
            }
            assert!(cuts > 5, "gmail {gmail}, {before:?}: {cuts}");
        }
    }
}

/// What people can do elsewhere at any moment, and whether it moves a message to a folder that Heron looks at earlier.
fn changes(gmail: bool) -> [(&'static str, Change, bool); 7] {
    match gmail {
        true => [
            (
                "new",
                |made| {
                    made.arrive(ALL_MAIL);
                },
                false,
            ),
            ("deleted", |made| drop(made.delete(ALL_MAIL, 4)), false),
            (
                "read",
                |made| made.change(ALL_MAIL, 4, |mail| mail.flags.push("\\Seen".into())),
                false,
            ),
            (
                "moved on",
                |made| {
                    made.move_mail(ALL_MAIL, 4, TRASH);
                },
                false,
            ),
            (
                "moved back",
                |made| {
                    made.move_mail(TRASH, 1, ALL_MAIL);
                },
                true,
            ),
            (
                "no folder",
                |made| made.folders.retain(|one| one.path != "[Gmail]/Spam"),
                false,
            ),
            ("renumbered", |made| made.renumber(ALL_MAIL), false),
        ],
        false => [
            (
                "new",
                |made| {
                    made.arrive("INBOX");
                },
                false,
            ),
            ("deleted", |made| drop(made.delete("INBOX", 4)), false),
            (
                "read",
                |made| made.change("INBOX", 4, |mail| mail.flags.push("\\Seen".into())),
                false,
            ),
            (
                "moved on",
                |made| {
                    made.move_mail("INBOX", 4, "Trash");
                },
                false,
            ),
            (
                "moved back",
                |made| {
                    made.move_mail("INBOX", 4, "Archive");
                },
                true,
            ),
            ("no folder", |made| made.folders.retain(|one| one.path != "Sent"), false),
            ("renumbered", |made| made.renumber("INBOX"), false),
        ],
    }
}

/// Syncs while `change` happens at the command `at`, or, with `cut`, after a connection that ended at the byte `at`.
/// Gives `false` when the sync was over before.
async fn changed_at(gmail: bool, (name, change, back): (&str, Change, bool), at: usize, cut: bool) -> bool {
    let case = format!("gmail {gmail}, {name}, at {at}, cut {cut}");
    let (mut made, inbox) = match gmail {
        true => (Made::gmail(4), ALL_MAIL),
        false => (two_folders(), "INBOX"),
    };
    if gmail {
        made.folder(TRASH).mail = [(1, Mail::new(1001))].into();
    }
    let mut rig = Rig::new(made).await;
    rig.sync().await.unwrap();
    let shown = rig.host.mail();
    // So that each of the three passes has something to do.
    rig.server.arrive(inbox);
    rig.server.delete(inbox, 2);
    {
        let mut state = rig.server.state();
        match cut {
            true => state.cut = Some(at),
            false => state.then = Some((at, change)),
        }
    }
    let first = rig.sync().await;
    let happened = {
        let mut state = rig.server.state();
        let happened = state.cut.take().is_none() && state.then.take().is_none();
        if cut {
            change(&mut state);
        }
        happened
    };
    match first {
        Ok(()) => {}
        Err(SyncError::Imap(error)) if happened && error.retries() => {}
        Err(error) => panic!("{case}: {error}"),
    }
    // What the server still has does not go from here. Heron looks at one folder after the other, so a message that moves
    // to an earlier one in that moment goes, and the next whole sync brings it back.
    let check = || {
        let now = rig.host.mail();
        let state = rig.server.state();
        let there = |raw: &[u8]| {
            state
                .folders
                .iter()
                .any(|one| one.mail.values().any(|mail| mail.body == raw))
        };
        for old in shown.iter().filter(|old| !back && there(&old.raw)) {
            assert!(now.iter().any(|one| one.raw == old.raw), "{case}: {old:?} is gone");
        }
    };
    check();
    // The next sync is cut too.
    rig.server.state().cut = Some((at * 389 + 97) % 4000);
    let _ = rig.sync().await;
    rig.server.state().cut = None;
    check();
    rig.sync().await.unwrap();
    let after = (rig.host.content(), paths(&rig));
    rig.forget(gmail);
    rig.sync().await.unwrap();
    assert_eq!(after, (rig.host.content(), paths(&rig)), "{case}");
    happened
}

#[tokio::test]
async fn a_change_at_every_command_of_a_sync_loses_nothing() {
    for gmail in [false, true] {
        for change in changes(gmail) {
            let mut at = 0;
            while changed_at(gmail, change, at, false).await {
                at += 1;
            }
            assert!(at > 8, "gmail {gmail}, {}: {at}", change.0);
        }
    }
}

#[tokio::test]
async fn a_change_between_a_cut_and_the_next_sync_loses_nothing() {
    for gmail in [false, true] {
        for change in changes(gmail) {
            let mut at = 0;
            while changed_at(gmail, change, at, true).await {
                at += 211;
            }
            assert!(at > 1000, "gmail {gmail}, {}: {at}", change.0);
        }
    }
}

fn only_reads(rig: &Rig, case: &str) {
    for command in &rig.server.state().commands {
        let starts = [
            "CAPABILITY",
            "AUTHENTICATE ",
            "ENABLE ",
            "LIST ",
            "EXAMINE ",
            "UID SEARCH ",
            "UID FETCH ",
            "IDLE",
            "DONE",
            "NOOP",
            "LOGOUT",
            "SEARCH ",
        ];
        assert!(
            starts.iter().any(|start| command.starts_with(start)),
            "{case}: {command}"
        );
        assert!(!command.contains("BODY["), "{case}: {command}");
    }
}

/// An account that changes its server, cut at every step, twice.
#[tokio::test]
async fn an_account_that_moves_keeps_its_mail_wherever_the_connection_is_cut() {
    for (from_gmail, to_gmail) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut at = 0;
        let mut cuts = 0;
        loop {
            let case = format!("{from_gmail} to {to_gmail}, cut at {at}");
            let mut rig = Rig::new(if from_gmail { Made::gmail(5) } else { Made::plain(5) }).await;
            rig.sync().await.unwrap();
            let before = rig.host.mail();
            let second = MadeUp::start(if to_gmail { Made::gmail(6) } else { Made::plain(6) }).await;
            let uid = rig.host.store.borrow().accounts().unwrap()[0].uid.clone();
            let secret = Secret::new(b"made-up".to_vec());
            let kind = if to_gmail { "gmail" } else { "imap" };
            rig.host
                .store
                .borrow_mut()
                .change_account(&uid, "Studio", kind, "{}", true, &MemoryKeys::default(), &secret)
                .unwrap();
            rig.account.server = second.server();
            rig.connector = second.connector().with_round(Duration::from_millis(100));
            rig.server = second;
            let check = |step: &str| {
                let now = rig.host.mail();
                for old in &before {
                    let count = now.iter().filter(|one| one.raw == old.raw).count();
                    assert_eq!(count, 1, "{case}, {step}: {}", String::from_utf8_lossy(&old.raw[..30]));
                }
            };
            check("before");
            rig.server.state().cut = Some(at);
            let _ = rig.sync().await;
            let cut = rig.server.state().cut.take().is_none();
            check("first");
            rig.server.state().cut = Some((at * 7 + 31) % 6000);
            let _ = rig.sync().await;
            rig.server.state().cut = None;
            check("second");
            rig.sync().await.unwrap();
            check("end");
            only_reads(&rig, &case);
            let after = (rig.host.content(), paths(&rig));
            rig.forget(to_gmail);
            rig.sync().await.unwrap();
            assert_eq!(after, (rig.host.content(), paths(&rig)), "{case}");
            if !cut {
                break;
            }
            at += 137;
            cuts += 1;
        }
        assert!(cuts > 10);
    }
}

#[tokio::test]
async fn the_server_is_only_read_whatever_changes_at_any_time() {
    for gmail in [false, true] {
        for (name, change, _) in changes(gmail) {
            for at in 0..30 {
                let rig = Rig::new(if gmail {
                    let mut m = Made::gmail(4);
                    m.folder(TRASH).mail = [(1, Mail::new(1001))].into();
                    m
                } else {
                    two_folders()
                })
                .await;
                rig.sync().await.unwrap();
                rig.server.state().then = Some((at, change));
                let _ = rig.sync().await;
                let _ = rig.sync().await;
                only_reads(&rig, name);
            }
        }
    }
}

/// Capitals and words after "FETCH failed" make no difference. A code that means trouble does.
#[tokio::test]
async fn only_a_goodbye_about_the_message_lets_the_old_copy_go() {
    for (how, holds) in [
        (
            How::Bye("FETCH FAILED: Internal error occurred. Refer to server log."),
            false,
        ),
        (How::Bye("fetch failed"), false),
        (How::Bye("FETCH failed [UNAVAILABLE]"), true),
        (How::Bye("[UNAVAILABLE] FETCH failed"), true),
        (How::Bye("Too many connections"), true),
        (How::Bye("Internal error, FETCH failed"), true),
    ] {
        let rig = Rig::new(two_folders()).await;
        rig.sync().await.unwrap();
        let new = rig.server.arrive("INBOX");
        rig.server.delete("INBOX", 2);
        rig.server.state().fails = fails("BODY.PEEK[]", "INBOX", Some(new), how);
        for _ in 0..3 {
            assert!(rig.sync().await.is_err(), "{how:?}");
        }
        rig.host.later.set(301);
        assert!(rig.sync().await.is_err(), "{how:?}");
        rig.sync().await.unwrap();
        assert_eq!(rig.host.message(2).is_some(), holds, "{how:?}");
    }
}

#[tokio::test]
async fn held_back_is_said_while_mail_arrives_and_until_the_message_is_gone() {
    let rig = Rig::new(two_folders()).await;
    rig.sync().await.unwrap();
    let bad = rig.server.arrive("INBOX");
    rig.server.delete("INBOX", 2);
    rig.server.state().fails = fails("BODY.PEEK[]", "INBOX", Some(bad), How::Drop);
    for _ in 0..3 {
        assert!(rig.sync().await.is_err());
    }
    rig.host.later.set(301);
    assert!(rig.sync().await.is_err());
    rig.host.events.take();
    let check = Notify::new();
    let states = |rig: &Rig| {
        rig.host
            .events
            .borrow()
            .iter()
            .filter(|e| matches!(e, Event::State(_)))
            .cloned()
            .collect::<Vec<_>>()
    };
    watching(&rig, &check, async {
        until(|| !states(&rig).is_empty()).await;
        for _ in 0..3 {
            let uid = rig.server.arrive("INBOX");
            until(|| rig.host.message(uid).is_some()).await;
            sleep(Duration::from_millis(200)).await;
        }
        let all = states(&rig);
        assert!(
            all.len() > 3 && all.iter().all(|one| *one == Event::State(Some(Problem::Held))),
            "{all:?}"
        );
        assert!(rig.host.message(2).is_some());
        assert!(rig.host.store.borrow().accounts().unwrap()[0].last_sync.is_some());
        rig.server.delete("INBOX", bad);
        until(|| states(&rig).contains(&Event::State(None))).await;
    })
    .await;
    assert!(rig.host.message(2).is_none());
    assert_eq!(rig.host.sign_ins.get(), 6, "one connection for the whole watch");
}

/// One message in the middle of 300 ends the connection in words.
#[tokio::test]
async fn one_bad_message_in_many_keeps_no_other_back() {
    let rig = Rig::new(Made::plain(300)).await;
    rig.server.state().fails = fails(
        "BODY.PEEK[]",
        "INBOX",
        Some(400),
        How::Bye("FETCH failed: Internal error occurred."),
    );
    let mut syncs = 0;
    while rig.sync().await.is_err() {
        syncs += 1;
        assert!(syncs < 12);
    }
    assert_eq!(rig.host.mail().len(), 299);
}
