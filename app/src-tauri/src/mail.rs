//! What the page asks for to show real mail, and what it hears when that changes. The answers have the types of
//! `app/src/mail/source.ts`. A call that fails says only that it failed, because a reason could hold mail.

use crate::storage::Storage;
use heron_core::Stored;
use heron_net::{
    imap::utf7,
    setup::{CheckError, Side},
    signin::SignInError,
};
use heron_store::{Folder, View};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tauri::{async_runtime::spawn_blocking, AppHandle, Emitter, Manager};

/// The most rows of a list in one answer, far more than the tallest window asks for, and the most conversations that
/// the page looks for in a list.
const MOST_ROWS: usize = 1000;
const MOST_KEPT: usize = 4;
/// Progress reaches the page at most this often.
const APART: Duration = Duration::from_millis(250);

/// Why an account has no mail, as the page says it. The database holds it as the code of `code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "from", rename_all = "camelCase")]
pub enum Problem {
    Check { side: Side, error: CheckError },
    SignIn { error: SignInError },
    Sync { error: Trouble },
}

/// What stops a sync after the sign-in worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Trouble {
    /// The daily limit of the provider.
    Limit,
    DiskFull,
    /// The stored mail cannot be read or written.
    Database,
    /// The server keeps something back, so nothing is removed.
    Held,
}

/// The code of `Trouble::Held`.
pub const HELD: &str = "sync.held";

const TROUBLES: [Trouble; 4] = [Trouble::Limit, Trouble::DiskFull, Trouble::Database, Trouble::Held];

const CHECKS: [CheckError; 10] = [
    CheckError::Unreachable,
    CheckError::Certificate,
    CheckError::NoEncryption,
    CheckError::OldEncryption,
    CheckError::Refused,
    CheckError::NoPasswords,
    CheckError::Busy,
    CheckError::TooSlow,
    CheckError::Characters,
    CheckError::Unexpected,
];
const SIGN_INS: [SignInError; 12] = [
    SignInError::ClientFile,
    SignInError::NoSecret,
    SignInError::Declined,
    SignInError::NoPermission,
    SignInError::TooSlow,
    SignInError::Withdrawn,
    SignInError::UnknownClient,
    SignInError::NotAllowed,
    SignInError::Unreachable,
    SignInError::NoReturn,
    SignInError::Unexpected,
    SignInError::OtherAccount,
];

impl Problem {
    /// What `Store::set_problem` takes. A code never changes once a release has it.
    pub fn code(self) -> &'static str {
        match self {
            Problem::Check { side, error } => {
                let [reading, sending] = match error {
                    CheckError::Unreachable => ["reading.unreachable", "sending.unreachable"],
                    CheckError::Certificate => ["reading.certificate", "sending.certificate"],
                    CheckError::NoEncryption => ["reading.noEncryption", "sending.noEncryption"],
                    CheckError::OldEncryption => ["reading.oldEncryption", "sending.oldEncryption"],
                    CheckError::Refused => ["reading.refused", "sending.refused"],
                    CheckError::NoPasswords => ["reading.noPasswords", "sending.noPasswords"],
                    CheckError::Busy => ["reading.busy", "sending.busy"],
                    CheckError::TooSlow => ["reading.tooSlow", "sending.tooSlow"],
                    CheckError::Characters => ["reading.characters", "sending.characters"],
                    CheckError::Unexpected => ["reading.unexpected", "sending.unexpected"],
                };
                match side {
                    Side::Reading => reading,
                    Side::Sending => sending,
                }
            }
            Problem::SignIn { error } => match error {
                SignInError::ClientFile => "signIn.clientFile",
                SignInError::NoSecret => "signIn.noSecret",
                SignInError::Declined => "signIn.declined",
                SignInError::NoPermission => "signIn.noPermission",
                SignInError::TooSlow => "signIn.tooSlow",
                SignInError::Withdrawn => "signIn.withdrawn",
                SignInError::UnknownClient => "signIn.unknownClient",
                SignInError::NotAllowed => "signIn.notAllowed",
                SignInError::Unreachable => "signIn.unreachable",
                SignInError::NoReturn => "signIn.noReturn",
                SignInError::Unexpected => "signIn.unexpected",
                SignInError::OtherAccount => "signIn.otherAccount",
            },
            Problem::Sync { error } => match error {
                Trouble::Limit => "sync.limit",
                Trouble::DiskFull => "sync.diskFull",
                Trouble::Database => "sync.database",
                Trouble::Held => HELD,
            },
        }
    }

    fn all() -> impl Iterator<Item = Problem> {
        let checks = [Side::Reading, Side::Sending]
            .into_iter()
            .flat_map(|side| CHECKS.map(|error| Problem::Check { side, error }));
        let sign_ins = SIGN_INS.map(|error| Problem::SignIn { error });
        checks
            .chain(sign_ins)
            .chain(TROUBLES.map(|error| Problem::Sync { error }))
    }

    /// A code of a newer version reads as unexpected.
    pub fn read(code: &str) -> Problem {
        let unexpected = Problem::Check {
            side: Side::Reading,
            error: CheckError::Unexpected,
        };
        Problem::all()
            .find(|problem| problem.code() == code)
            .unwrap_or(unexpected)
    }
}

/// The accounts that sync now, by uid, with how many messages are done of how many. Only in memory.
#[derive(Default)]
pub struct Syncing(Mutex<Progress>);

#[derive(Default)]
struct Progress {
    accounts: HashMap<String, (usize, usize)>,
    /// When the page last heard of it.
    told: Option<Instant>,
}

impl Syncing {
    fn lock(&self) -> MutexGuard<'_, Progress> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the page has to hear of it now.
    fn set(&self, id: &str, done: usize, total: usize, now: Instant) -> bool {
        let mut progress = self.lock();
        let started = progress.accounts.insert(id.to_string(), (done, total)).is_none();
        // shortcut: a count that is skipped stays unsaid until the next one. Send it later if a sync can stall long.
        let due = started || progress.told.is_none_or(|told| now.duration_since(told) >= APART);
        if due {
            progress.told = Some(now);
        }
        due
    }

    /// Whether it was syncing.
    fn clear(&self, id: &str) -> bool {
        self.lock().accounts.remove(id).is_some()
    }
}

/// What to read again.
#[derive(Debug, Clone, Serialize)]
struct Change {
    lists: bool,
    conversations: Vec<String>,
}

/// Tells the page that stored mail or an account changed. It reads the accounts again after every one of these.
pub fn changed(app: &AppHandle, lists: bool, conversations: Vec<String>) {
    let _ = app.emit_to("main", "mail", Change { lists, conversations });
}

/// The account with this uid syncs, and has `done` of `total` messages.
pub fn set_progress(app: &AppHandle, id: &str, done: usize, total: usize) {
    if app.state::<Syncing>().set(id, done, total, Instant::now()) {
        changed(app, false, vec![]);
    }
}

/// The account no longer syncs. Store its last sync or its problem first.
pub fn clear_progress(app: &AppHandle, id: &str) {
    if app.state::<Syncing>().clear(id) {
        changed(app, false, vec![]);
    }
}

/// The page counts in milliseconds, and the database in seconds.
pub fn millis(seconds: i64) -> i64 {
    seconds.saturating_mul(1000)
}

#[derive(Debug, Serialize)]
#[serde(tag = "is", rename_all = "camelCase")]
enum AccountState {
    Ready,
    Syncing { done: usize, total: usize },
    Problem { problem: Problem },
}

#[derive(Debug, Serialize)]
struct Other {
    id: String,
    name: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccount {
    id: String,
    name: String,
    address: String,
    others: Vec<Other>,
    state: AccountState,
    last_sync: Option<i64>,
}

#[derive(Debug, Serialize)]
struct Person {
    name: String,
    address: String,
}

impl From<heron_store::Person> for Person {
    fn from(person: heron_store::Person) -> Person {
        Person {
            name: person.name,
            address: person.address,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MailRow {
    id: String,
    account_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also: Vec<String>,
    subject: String,
    people: Vec<Person>,
    preview: String,
    date: i64,
    count: usize,
    unread: bool,
    starred: bool,
    attachment: bool,
}

#[derive(Debug, Serialize)]
pub struct MailSlice {
    total: usize,
    rows: Vec<MailRow>,
    at: Vec<Option<usize>>,
}

#[derive(Debug, Serialize)]
struct File {
    name: String,
    size: usize,
    /// Where it is in the message.
    position: usize,
    /// Whether it is still on this computer.
    kept: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredMessage {
    id: String,
    from: Person,
    to: Vec<Person>,
    date: i64,
    read: bool,
    preview: String,
    damaged: bool,
    cut_off: bool,
    attachments: Vec<File>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailConversation {
    id: String,
    account_id: String,
    subject: String,
    spam: bool,
    messages: Vec<StoredMessage>,
}

/// A folder as the page names it. The account is `all` for the folder of every account together.
#[derive(Deserialize)]
pub struct FolderRef {
    account: String,
    folder: String,
    /// Of another folder or label.
    id: Option<String>,
}

impl FolderRef {
    fn view(self) -> Result<View, ()> {
        let folder = match self.folder.as_str() {
            "inbox" => Folder::Inbox,
            "drafts" => Folder::Drafts,
            "sent" => Folder::Sent,
            "archive" => Folder::Archive,
            "spam" => Folder::Spam,
            "trash" => Folder::Trash,
            "other" => Folder::Other(self.id.ok_or(())?),
            _ => return Err(()),
        };
        let account = Some(self.account).filter(|account| account != "all");
        Ok(View { account, folder })
    }
}

/// The same as `folderKey` of the page.
fn folder_key(view: &View) -> String {
    let account = view.account.as_deref().unwrap_or("all");
    let folder = match &view.folder {
        Folder::Inbox => "inbox",
        Folder::Drafts => "drafts",
        Folder::Sent => "sent",
        Folder::Archive => "archive",
        Folder::Spam => "spam",
        Folder::Trash => "trash",
        Folder::Other(id) => return format!("{account}/other/{id}"),
    };
    format!("{account}/{folder}")
}

fn accounts(storage: &Storage, syncing: &Syncing) -> Result<Vec<MailAccount>, ()> {
    let found = storage.with(|store, _| {
        let mut found = vec![];
        for account in store.accounts()?.into_iter().filter(|account| !account.removing) {
            let mut others = store.other_folders(&account.uid)?;
            // The labels of Gmail with All Mail are stored as people read them, and a path as its server writes it.
            let labels = account.kind == "gmail"
                && store
                    .folders(account.id)?
                    .iter()
                    .any(|folder| folder.role.as_deref() == Some("all"));
            if !labels {
                others.iter_mut().for_each(|one| one.name = utf7(&one.name));
                others.sort_by_cached_key(|one| one.name.to_lowercase());
            }
            found.push((account, others));
        }
        Ok(found)
    })?;
    let progress = syncing.lock();
    let listed = found.into_iter().map(|(account, others)| {
        let state = match (progress.accounts.get(&account.uid), &account.problem) {
            // Said all the time, because each sync ends with it again. A first sync says how far it is.
            (Some(_), Some(code)) if code == HELD && account.last_sync.is_some() => AccountState::Problem {
                problem: Problem::read(code),
            },
            (Some(&(done, total)), _) => AccountState::Syncing { done, total },
            (None, Some(code)) => AccountState::Problem {
                problem: Problem::read(code),
            },
            (None, None) => AccountState::Ready,
        };
        let others = others.into_iter().map(|other| Other {
            id: other.id,
            name: other.name,
        });
        MailAccount {
            id: account.uid,
            name: account.name,
            address: account.address,
            others: others.collect(),
            state,
            last_sync: account.last_sync.map(millis),
        }
    });
    Ok(listed.collect())
}

fn unread(storage: &Storage) -> Result<HashMap<String, usize>, ()> {
    let counts = storage.with(|store, _| store.unread_counts())?;
    Ok(counts.iter().map(|(view, count)| (folder_key(view), *count)).collect())
}

fn list(
    storage: &Storage,
    folder: FolderRef,
    from: usize,
    count: usize,
    mut keep: Vec<String>,
) -> Result<MailSlice, ()> {
    let view = folder.view()?;
    keep.truncate(MOST_KEPT);
    let slice = storage.with(|store, _| store.list(&view, from, count.min(MOST_ROWS), &keep))?;
    let rows = slice.rows.into_iter().map(|row| MailRow {
        id: row.id,
        account_id: row.account,
        also: row.also,
        subject: row.subject,
        people: row.people.into_iter().map(Person::from).collect(),
        preview: row.preview,
        date: millis(row.date),
        count: row.count,
        unread: row.unread,
        starred: row.starred,
        attachment: row.attachment,
    });
    Ok(MailSlice {
        total: slice.total,
        rows: rows.collect(),
        at: slice.kept,
    })
}

fn conversation(storage: &Storage, id: &str, folder: FolderRef) -> Result<Option<MailConversation>, ()> {
    let view = folder.view()?;
    let found = storage.with(|store, _| store.conversation(id, &view.folder))?;
    Ok(found.map(|found| {
        let messages = found.messages.into_iter().map(|message| StoredMessage {
            id: message.id,
            from: message.from.into(),
            to: message.to.into_iter().chain(message.cc).map(Person::from).collect(),
            date: millis(message.date),
            read: message.read,
            preview: message.preview,
            damaged: message.damaged,
            cut_off: message.cut_off,
            attachments: message
                .attachments
                .into_iter()
                .map(|file| File {
                    name: file.name,
                    size: file.size,
                    position: file.position,
                    kept: file.kept,
                })
                .collect(),
        });
        MailConversation {
            id: found.id,
            account_id: found.account,
            subject: found.subject,
            spam: found.spam,
            messages: messages.collect(),
        }
    }))
}

/// A stored message by the uid that the page has, with its row, and without the bytes of its attachments.
pub fn message(storage: &Storage, uid: &str) -> Result<(i64, Stored), ()> {
    storage.with(|store, _| {
        let id = store.message_id(uid)?;
        Ok((id, store.message(id)?))
    })
}

/// Which part of a message its text calls `cid:name`.
pub fn part_named(message: &Stored, name: &str) -> Option<usize> {
    message.parts.iter().position(|part| {
        let id = part.attachment.as_ref().and_then(|file| file.content_id.as_deref());
        id == Some(name)
    })
}

/// The bytes of the picture inside a message that its text calls `cid:name`.
pub fn picture(storage: &Storage, row: i64, message: &Stored, name: &str) -> Option<Vec<u8>> {
    let position = part_named(message, name)?;
    storage.with(|store, _| store.attachment(row, position)).ok()
}

/// The database can take a while, so it works away from the window.
async fn away<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&Storage, &Syncing) -> Result<T, ()> + Send + 'static,
) -> Result<T, ()> {
    spawn_blocking(move || work(&app.state::<Storage>(), &app.state::<Syncing>()))
        .await
        .map_err(drop)?
}

#[tauri::command]
pub async fn mail_accounts(app: AppHandle) -> Result<Vec<MailAccount>, ()> {
    away(app, |storage, syncing| {
        // The page asks this as it starts, maybe before its call that opens the database is done. Without this,
        // sample mail would show for a moment, and the tray would count it.
        storage.open();
        accounts(storage, syncing)
    })
    .await
}

#[tauri::command]
pub async fn mail_unread(app: AppHandle) -> Result<HashMap<String, usize>, ()> {
    away(app, |storage, _| unread(storage)).await
}

/// The page also sends the Inbox tab, which real mail does not have yet.
#[tauri::command]
pub async fn list_mail(
    app: AppHandle,
    folder: FolderRef,
    from: usize,
    count: usize,
    keep: Vec<String>,
) -> Result<MailSlice, ()> {
    away(app, move |storage, _| list(storage, folder, from, count, keep)).await
}

#[tauri::command]
pub async fn read_conversation(app: AppHandle, id: String, folder: FolderRef) -> Result<Option<MailConversation>, ()> {
    away(app, move |storage, _| conversation(storage, &id, folder)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{
        tests::{account, add, add_damaged, storage, Keys},
        Stored as Opened,
    };
    use serde_json::{from_value, json, to_value, Value};

    fn folder(account: &str, name: &str) -> FolderRef {
        from_value(json!({ "account": account, "folder": name })).unwrap()
    }

    fn rows(storage: &Storage, account: &str, name: &str) -> Value {
        to_value(list(storage, folder(account, name), 0, 200, vec![]).unwrap()).unwrap()
    }

    fn shown(storage: &Storage, id: &str, name: &str) -> Value {
        to_value(conversation(storage, id, folder("all", name)).unwrap()).unwrap()
    }

    const NOTE: &str = "Message-ID: <a@example.com>\r\nFrom: Ana <ana@example.net>\r\nTo: Sam <sam@example.com>\r\nCc: Kim <kim@example.org>\r\nSubject: Note\r\n\r\nHello there";
    const GONE: &str = "Message-ID: <b@example.com>\r\nFrom: Ana <ana@example.net>\r\nSubject: Old\r\n\r\nBye";

    #[test]
    fn the_page_gets_accounts_lists_and_conversations_in_its_own_words() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let folders = [("INBOX", Some("inbox")), ("Bin", Some("trash")), ("Plans", None)];
        let (row, uid, boxes) = account(&mail, "sam@example.com", &folders);
        add(&mail, row, boxes[0], 1, NOTE);
        add(&mail, row, boxes[1], 2, GONE);
        let syncing = Syncing::default();

        let listed = to_value(accounts(&mail, &syncing).unwrap()).unwrap();
        let other = listed[0]["others"][0]["id"].as_str().unwrap().to_string();
        let expected = json!([{ "id": uid, "name": "Studio", "address": "sam@example.com",
            "others": [{ "id": other, "name": "Plans" }], "state": { "is": "ready" }, "lastSync": null }]);
        assert_eq!(listed, expected);

        let mut counts = HashMap::new();
        for (folder, count) in [("inbox", 1), ("trash", 1)] {
            counts.insert(format!("all/{folder}"), count);
            counts.insert(format!("{uid}/{folder}"), count);
        }
        assert_eq!(unread(&mail).unwrap(), counts);

        let inbox = rows(&mail, "all", "inbox");
        let id = inbox["rows"][0]["id"].as_str().unwrap().to_string();
        let ana = json!({ "name": "Ana", "address": "ana@example.net" });
        let expected = json!({ "total": 1, "at": [], "rows": [{ "id": id, "accountId": uid, "subject": "Note",
            "people": [ana], "preview": "Hello there", "date": 1000, "count": 1, "unread": true, "starred": false,
            "attachment": false }] });
        assert_eq!(inbox, expected);
        let kept = list(&mail, folder(&uid, "inbox"), 0, 200, vec![id.clone(), "gone".into()]).unwrap();
        assert_eq!(kept.at, [Some(0), None]);

        let found = shown(&mail, &id, "inbox");
        let message = found["messages"][0]["id"].as_str().unwrap().to_string();
        let to =
            json!([{ "name": "Sam", "address": "sam@example.com" }, { "name": "Kim", "address": "kim@example.org" }]);
        let expected = json!({ "id": id, "accountId": uid, "subject": "Note", "spam": false, "messages": [{
            "id": message, "from": ana, "to": to, "date": 1000, "read": false, "preview": "Hello there",
            "damaged": false, "cutOff": false, "attachments": [] }] });
        assert_eq!(found, expected);

        // Mail in the trash shows only there.
        let binned = rows(&mail, &uid, "trash")["rows"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(shown(&mail, &binned, "inbox"), Value::Null);
        assert_eq!(shown(&mail, &binned, "trash")["subject"], "Old");
        assert!(list(&mail, folder("all", "else"), 0, 1, vec![]).is_err());

        // An account that is being removed shows nowhere.
        mail.with(|store, _| store.begin_removing(&uid)).unwrap();
        assert_eq!(to_value(accounts(&mail, &syncing).unwrap()).unwrap(), json!([]));
        assert_eq!(unread(&mail).unwrap(), HashMap::new());
        assert_eq!(rows(&mail, "all", "inbox")["total"], 0);
        assert_eq!(shown(&mail, &id, "inbox"), Value::Null);
    }

    #[test]
    fn a_very_tall_window_gets_more_rows_than_the_page_usually_keeps() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let (row, _, boxes) = account(&mail, "sam@example.com", &[("INBOX", Some("inbox"))]);
        for number in 1..=201 {
            let raw = format!("Message-ID: <{number}@example.com>\r\nSubject: Note {number}\r\n\r\nHello");
            add(&mail, row, boxes[0], number, &raw);
        }
        let slice = list(&mail, folder("all", "inbox"), 0, 300, vec![]).unwrap();
        assert_eq!((slice.total, slice.rows.len()), (201, 201));
    }

    #[test]
    fn a_row_for_a_message_in_two_accounts_names_both() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let folders = [("INBOX", Some("inbox"))];
        let (first, uid, boxes) = account(&mail, "sam@example.com", &folders);
        let (second, also, others) = account(&mail, "sam@example.net", &folders);
        let dated = format!("Date: Mon, 5 Jan 2026 10:00:00 +0000\r\n{NOTE}");
        add(&mail, first, boxes[0], 1, &dated);
        add(&mail, second, others[0], 1, &dated);
        let inbox = rows(&mail, "all", "inbox");
        assert_eq!(inbox["total"], 1);
        assert_eq!(inbox["rows"][0]["accountId"], uid.as_str());
        assert_eq!(inbox["rows"][0]["also"], json!([also]));
    }

    #[test]
    fn folders_are_named_as_people_read_them() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let paths = [
            ("INBOX", Some("inbox")),
            ("Zoo", None),
            ("Gr&APYA3w-e", None),
            ("A &- B", None),
        ];
        account(&mail, "sam@example.com", &paths);
        let listed = to_value(accounts(&mail, &Syncing::default()).unwrap()).unwrap();
        let names: Vec<_> = listed[0]["others"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| &one["name"])
            .collect();
        assert_eq!(names, ["A & B", "Gr\u{f6}\u{df}e", "Zoo"]);
    }

    #[test]
    fn gmail_without_all_mail_has_paths_and_with_it_labels() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let row = mail
            .with(|store, keys| {
                let secret = heron_store::Secret::new(vec![1]);
                store.add_account("Studio", "sam@example.com", "gmail", "{}", keys, &secret)?;
                let row = store.accounts()?[0].id;
                store.set_folders(row, &[("INBOX", Some("inbox")), ("Gr&APYA3w-e", None)])?;
                Ok(row)
            })
            .unwrap();
        let names = || {
            let listed = to_value(accounts(&mail, &Syncing::default()).unwrap()).unwrap();
            let others = listed[0]["others"].as_array().unwrap().clone();
            others.into_iter().map(|one| one["name"].clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(), ["Gr\u{f6}\u{df}e"]);
        // A label is stored decoded, so what looks like the coded form is the name itself.
        mail.with(|store, _| store.set_folders(row, &[("All", Some("all"))]))
            .unwrap();
        let all = mail
            .with(|store, _| {
                let folder = store.folders(row)?.into_iter().find(|folder| folder.path == "All");
                let folder = folder.unwrap().id;
                store.set_uid_validity(folder, 7)?;
                Ok(folder)
            })
            .unwrap();
        add(&mail, row, all, 1, NOTE);
        mail.with(|store, _| store.set_labels(all, 7, &[(1, vec!["A &- B".into()])]).map(drop))
            .unwrap();
        assert_eq!(names(), ["A &- B"]);
    }

    #[test]
    fn an_account_says_how_far_it_is_and_then_what_went_wrong() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let (row, uid, _) = account(&mail, "sam@example.com", &[("INBOX", Some("inbox"))]);
        let refused = Problem::Check {
            side: Side::Sending,
            error: CheckError::Refused,
        };
        mail.with(|store, _| {
            store.set_synced(row, 50)?;
            store.set_problem(row, Some(refused.code()))
        })
        .unwrap();
        let syncing = Syncing::default();
        let state = |syncing: &Syncing| {
            let listed = to_value(accounts(&mail, syncing).unwrap()).unwrap();
            assert_eq!(listed[0]["lastSync"], 50_000);
            listed[0]["state"].clone()
        };
        let problem = json!({ "from": "check", "side": "sending", "error": "refused" });
        assert_eq!(state(&syncing), json!({ "is": "problem", "problem": problem }));

        let start = Instant::now();
        assert!(syncing.set(&uid, 0, 9, start));
        assert!(!syncing.set(&uid, 1, 9, start + APART / 2));
        assert_eq!(state(&syncing), json!({ "is": "syncing", "done": 1, "total": 9 }));
        assert!(syncing.set(&uid, 2, 9, start + APART));
        // What the server keeps back is said while new mail arrives too.
        mail.with(|store, _| store.set_problem(row, Some(HELD))).unwrap();
        let held = json!({ "from": "sync", "error": "held" });
        assert_eq!(state(&syncing), json!({ "is": "problem", "problem": held }));
        mail.with(|store, _| store.set_problem(row, Some(refused.code())))
            .unwrap();
        assert!(syncing.clear(&uid));
        assert!(!syncing.clear(&uid));
        assert_eq!(state(&syncing), json!({ "is": "problem", "problem": problem }));
    }

    #[test]
    fn every_problem_is_read_back_from_its_code() {
        for problem in Problem::all() {
            assert_eq!(Problem::read(problem.code()), problem);
            // The code has the words of the page, so that it says the same as the answer.
            let value = to_value(problem).unwrap();
            let side = value["side"].as_str().or(value["from"].as_str()).unwrap();
            let code = format!("{side}.{}", value["error"].as_str().unwrap());
            assert_eq!(problem.code(), code);
        }
        assert_eq!(Problem::all().count(), 36);
        let unexpected = json!({ "from": "check", "side": "reading", "error": "unexpected" });
        assert_eq!(to_value(Problem::read("reading.fromLater")).unwrap(), unexpected);
    }

    #[test]
    fn a_damaged_message_is_set_apart_and_does_not_stop_the_removal_of_its_account() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let (row, uid, boxes) = account(&mail, "sam@example.com", &[("INBOX", Some("inbox"))]);
        add(&mail, row, boxes[0], 1, NOTE);
        drop(mail);
        add_damaged(dir.path(), &keys, row, boxes[0], 2);
        add_damaged(dir.path(), &keys, row, boxes[0], 3);
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let inbox = rows(&mail, "all", "inbox");
        let [third, second, first] = [0, 1, 2].map(|at| inbox["rows"][at]["id"].as_str().unwrap().to_string());
        let uid_of = |id: &str| {
            shown(&mail, id, "inbox")["messages"][0]["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let (whole, broken) = (uid_of(&first), uid_of(&second));
        assert!(message(&mail, &broken).is_err());
        assert_eq!(shown(&mail, &second, "inbox")["messages"][0]["damaged"], true);
        assert_eq!(shown(&mail, &third, "inbox")["messages"][0]["damaged"], false);
        assert!(message(&mail, &whole).is_ok());
        // The third is found damaged only now, while it is removed.
        mail.with(|store, _| store.begin_removing(&uid)).unwrap();
        while mail.with(|store, _| store.remove_messages(&uid, 500)).unwrap() > 0 {}
        mail.with(|store, keys| store.remove_account(&uid, keys)).unwrap();
        assert_eq!(mail.open(), Opened::Ready);
        assert_eq!(mail.with(|store, _| store.accounts()).map(|all| all.len()), Ok(0));
    }

    #[test]
    fn only_the_picture_that_is_named_is_read_from_a_stored_message() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Opened::Ready);
        let (row, _, boxes) = account(&mail, "sam@example.com", &[("INBOX", Some("inbox"))]);
        let raw = "Message-ID: <p@example.com>\r\nSubject: Picture\r\nContent-Type: multipart/related; boundary=b\r\n\r\n--b\r\nContent-Type: text/html\r\n\r\n<img src=cid:two@x>\r\n--b\r\nContent-Type: image/png\r\nContent-ID: <one@x>\r\n\r\nfirst\r\n--b\r\nContent-Type: image/png\r\nContent-ID: <two@x>\r\n\r\nsecond\r\n--b--";
        let id = add(&mail, row, boxes[0], 1, raw);
        let uid = rows(&mail, "all", "inbox")["rows"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let uid = shown(&mail, &uid, "inbox")["messages"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let (found, stored) = message(&mail, &uid).unwrap();
        assert_eq!(found, id);
        assert_eq!(picture(&mail, found, &stored, "two@x").unwrap(), b"second");
        assert_eq!(picture(&mail, found, &stored, "three@x"), None);
        assert!(message(&mail, "gone").is_err());
    }
}
