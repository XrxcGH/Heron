//! Opens Heron's mail database, and tells the window what is wrong when it cannot.

use crate::{sync, tray};
use heron_store::{is_damage, KeyError, KeyStore, MailError, OpenError, Store, WindowsKeys};
use serde::{Deserialize, Serialize};
use std::{
    env,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard, PoisonError, TryLockError,
    },
    thread,
};
use tauri::{async_runtime::spawn_blocking, AppHandle, Emitter, Manager, State};

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "is", rename_all = "camelCase")]
pub enum Stored {
    Ready,
    /// The database is open, and the person was not told yet about mail that was set aside, or that this is an older copy.
    Aside {
        folders: Vec<String>,
        /// Copies in those folders that Heron can still read.
        copies: Vec<String>,
        older: bool,
    },
    Unreadable,
    KeyMissing,
    KeyDamaged,
    /// Windows did not let Heron use its key.
    KeyRefused,
    /// The disk did not let Heron read the database.
    DiskUnreadable,
    InUse,
    Newer,
    Failed {
        reason: String,
    },
}

/// The problem that the person saw when they chose to start again.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Shown {
    Unreadable,
    KeyMissing,
}

pub struct Storage {
    dir: PathBuf,
    keys: Result<Box<dyn KeyStore>, String>,
    /// Stays open while Heron runs.
    store: Mutex<Option<Store>>,
    /// A later read found damage beyond single messages. Only starting again ends this.
    wide: AtomicBool,
    /// Tells the page about that.
    tell: Box<dyn Fn() + Send + Sync>,
    /// Called after the database was opened.
    ready: Box<dyn Fn() + Send + Sync>,
    /// The database that opened is an older copy, or mail was set aside, so newer mail can still need files that it
    /// does not know.
    keep_files: AtomicBool,
}

/// How many damaged messages one use of the database sets aside. The store says that the damage is wide before that.
const MOST_MARKED: usize = 32;

const TEST_FOLDER: &str = "HERON_TEST_FOLDER";
/// A setting of a database that is an older copy. Its folder of attachments can hold files of newer mail.
const KEEP_FILES: &str = "keep files";

/// What Heron calls its entries in Windows.
pub fn name() -> &'static str {
    match env::var_os(TEST_FOLDER) {
        Some(_) => "Heron test",
        None => "Heron",
    }
}

/// Where a downloaded update waits for the next start. A test has its own folder here too.
pub fn updates_folder(data: &Path) -> PathBuf {
    own_folder(data).join("updates")
}

/// Where the temporary copies of opened attachments go.
pub fn opened_folder(data: &Path) -> PathBuf {
    own_folder(data).join("opened")
}

fn own_folder(data: &Path) -> PathBuf {
    env::var_os(TEST_FOLDER).map_or_else(|| data.to_path_buf(), PathBuf::from)
}

/// The file that keeps the size and place of the window. A name alone is in the app's own folder, and a test has a
/// whole path in its folder.
pub fn window_file() -> String {
    let name = tauri_plugin_window_state::DEFAULT_FILENAME;
    env::var_os(TEST_FOLDER).map_or_else(
        || name.into(),
        |folder| Path::new(&folder).join(name).to_string_lossy().into_owned(),
    )
}

/// The test of the finished app sets HERON_TEST_FOLDER, so that it never touches real mail or the real key.
pub fn for_app(data: PathBuf, app: AppHandle) -> Storage {
    let dir = env::var_os(TEST_FOLDER).map_or_else(|| data.join("mail"), PathBuf::from);
    let keys = WindowsKeys::new(name())
        .map(|keys| Box::new(keys) as Box<dyn KeyStore>)
        .map_err(|error| error.to_string());
    let mut storage = Storage::new(dir, keys);
    let handle = app.clone();
    storage.ready = Box::new(move || sync::start(&handle));
    storage.tell = Box::new(move || {
        let _ = app.emit_to("main", "storage", Stored::Unreadable);
        // As in `open_mail`, because Heron may be without its window.
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || tray::show(&handle));
    });
    storage
}

impl Storage {
    pub fn new(dir: PathBuf, keys: Result<Box<dyn KeyStore>, String>) -> Self {
        Storage {
            dir,
            keys,
            store: Mutex::new(None),
            wide: AtomicBool::new(false),
            tell: Box::new(|| {}),
            ready: Box::new(|| {}),
            keep_files: AtomicBool::new(false),
        }
    }

    /// Opens the database if it is not open yet. Also answers for an open one, because the page can reload.
    pub fn open(&self) -> Stored {
        match &self.keys {
            Ok(keys) => self.noticing(|store| self.opened(store, keys.as_ref())),
            Err(_) => Stored::KeyRefused,
        }
    }

    /// Sets a database that cannot be read aside, after the person chose that. Never deletes anything.
    /// Does nothing when the problem is another one by now, because the person has not read what starting again does for it.
    fn start_again(&self, shown: Shown) -> Stored {
        let keys = match &self.keys {
            Ok(keys) => keys.as_ref(),
            Err(_) => return Stored::KeyRefused,
        };
        self.noticing(|store| {
            let made_room = match (self.opened(store, keys), shown) {
                (Stored::Unreadable, Shown::Unreadable) => Store::set_aside(&self.dir).map(drop),
                (Stored::KeyMissing, Shown::KeyMissing) => new_key(&self.dir, keys),
                (other, _) => return other,
            };
            match made_room {
                Ok(()) => {
                    self.wide.store(false, Ordering::Relaxed);
                    self.opened(store, keys)
                }
                Err(error) => problem(error),
            }
        })
    }

    /// Runs `work`, and says when it opened the database.
    fn noticing(&self, work: impl FnOnce(&mut Option<Store>) -> Stored) -> Stored {
        let mut store = self.store();
        let was_open = store.is_some();
        let stored = work(&mut store);
        let new = store.as_ref().filter(|_| !was_open);
        if let Some(new) = new {
            let keep = !new.aside.is_empty()
                || !new.copies.is_empty()
                || new.older
                || !matches!(new.setting(KEEP_FILES), Ok(None));
            self.keep_files.store(keep, Ordering::Relaxed);
        }
        let opened = new.is_some();
        drop(store);
        if opened {
            (self.ready)();
        }
        stored
    }

    /// Deletes attachment files that no message uses, unless they can be the files of newer mail.
    pub fn remove_leftovers(&self) {
        if !self.keep_files.load(Ordering::Relaxed) {
            let _ = self.with(|store, _| store.remove_leftovers().map(drop));
        }
    }

    fn aside_told(&self) {
        if let Some(store) = self.store().as_mut() {
            // Written first, because after this the database no longer says that it is an older copy.
            // shortcut: its folder then keeps every leftover for good. Delete those older than the copy when space matters.
            if store.older && store.set_setting(KEEP_FILES, "1").is_err() {
                return;
            }
            // After an error, the next start says it again.
            let _ = store.aside_was_told();
        }
    }

    /// Closes the database, so that the newest mail is not only in its log. Does not wait for an upgrade, which can take long.
    fn close(&self) {
        match self.store.try_lock() {
            Ok(mut store) => drop(store.take()),
            Err(TryLockError::Poisoned(error)) => drop(error.into_inner().take()),
            Err(TryLockError::WouldBlock) => {}
        }
    }

    /// Uses the open database. Fails when it is not open. Every use goes through here, because after damage the
    /// database has to be opened again. Then `work` runs once more, so it has to be safe to repeat.
    pub fn with<T>(&self, work: impl FnMut(&mut Store, &dyn KeyStore) -> Result<T, MailError>) -> Result<T, ()> {
        self.try_with(work).map_err(drop)
    }

    /// The same, and says why it failed. `None` when the database is not open.
    pub fn try_with<T>(
        &self,
        mut work: impl FnMut(&mut Store, &dyn KeyStore) -> Result<T, MailError>,
    ) -> Result<T, Option<MailError>> {
        let keys = self.keys.as_ref().map_err(|_| None)?.as_ref();
        let mut open = self.store();
        let mut failed = None;
        for _ in 0..MOST_MARKED {
            let store = open.as_mut().ok_or(None)?;
            let error = match work(store, keys) {
                Ok(done) => return Ok(done),
                Err(error) => error,
            };
            if !store.is_damage(&error) {
                return Err(Some(error));
            }
            let damaged = match error {
                MailError::MessageDamaged(id) => Some(id),
                _ => None,
            };
            failed = Some(error);
            let Some(id) = damaged else {
                break;
            };
            // One that was marked before is refused without being read, and the database is still good.
            if !store.is_damage(&MailError::Unknown) {
                return Err(failed);
            }
            if store.reopen(keys).is_err() || !matches!(store.mark_damaged(id), Ok(true)) {
                break;
            }
        }
        // The damage is wide.
        *open = None;
        self.wide.store(true, Ordering::Relaxed);
        drop(open);
        (self.tell)();
        Err(failed)
    }

    fn opened(&self, store: &mut Option<Store>, keys: &dyn KeyStore) -> Stored {
        if self.wide.load(Ordering::Relaxed) {
            return Stored::Unreadable;
        }
        opened(store, &self.dir, keys)
    }

    fn store(&self) -> MutexGuard<'_, Option<Store>> {
        self.store.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn opened(store: &mut Option<Store>, dir: &Path, keys: &dyn KeyStore) -> Stored {
    let open = match store {
        Some(open) => open,
        None => match Store::open(dir, keys) {
            Ok(new) => store.insert(new),
            Err(error) => return problem(error),
        },
    };
    if open.aside.is_empty() && !open.older {
        return Stored::Ready;
    }
    let shown = |paths: &[PathBuf]| paths.iter().map(|path| path.display().to_string()).collect();
    Stored::Aside {
        folders: shown(&open.aside),
        copies: shown(&open.copies),
        older: open.older,
    }
}

/// Only a database that is in place is set aside, because without one this would make an empty folder.
fn new_key(dir: &Path, keys: &dyn KeyStore) -> Result<(), OpenError> {
    match Store::replace_lost_key(dir, keys) {
        Err(OpenError::KeyMissing) => {
            Store::set_aside(dir)?;
            Store::replace_lost_key(dir, keys)
        }
        done => done,
    }
}

fn problem(error: OpenError) -> Stored {
    match error {
        OpenError::Unreadable => Stored::Unreadable,
        OpenError::Database(ref cause) | OpenError::Upgrade(ref cause) if is_damage(cause) => Stored::Unreadable,
        OpenError::KeyMissing => Stored::KeyMissing,
        OpenError::Key(KeyError::Damaged) => Stored::KeyDamaged,
        OpenError::Key(KeyError::Unavailable) => Stored::KeyRefused,
        error if error.is_of_the_disk() => Stored::DiskUnreadable,
        OpenError::InUse => Stored::InUse,
        OpenError::Newer => Stored::Newer,
        other => Stored::Failed {
            reason: other.to_string(),
        },
    }
}

/// Before Heron ends.
pub fn close(app: &AppHandle) {
    sync::stop(app);
    if let Some(storage) = app.try_state::<Storage>() {
        storage.close();
    }
}

/// The store can try for seconds, so it works away from the window.
async fn away(app: AppHandle, work: impl FnOnce(&Storage) -> Stored + Send + 'static) -> Stored {
    spawn_blocking(move || work(&app.state::<Storage>()))
        .await
        .unwrap_or_else(|error| Stored::Failed {
            reason: error.to_string(),
        })
}

#[tauri::command]
pub async fn open_mail(app: AppHandle) -> Stored {
    let stored = away(app.clone(), Storage::open).await;
    if stored != Stored::Ready {
        // Windows can start Heron without its window, and nobody would see what is wrong there.
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || tray::show(&handle));
    }
    stored
}

#[tauri::command]
pub async fn start_again(app: AppHandle, shown: Shown) -> Stored {
    away(app, move |storage| storage.start_again(shown)).await
}

/// Opens the folder that holds the mail that was set aside. The page cannot say which folder.
#[tauri::command]
pub async fn show_aside(storage: State<'_, Storage>) -> Result<(), ()> {
    let dir = storage.dir.clone();
    // On a thread of its own, because Windows can take seconds to start the file manager.
    thread::spawn(move || {
        let _ = open::that_detached(dir);
    });
    Ok(())
}

#[tauri::command]
pub async fn aside_told(app: AppHandle) {
    let _ = spawn_blocking(move || app.state::<Storage>().aside_told()).await;
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use heron_core::parse;
    use heron_store::{Arrived, MemoryKeys, Place, Secret};
    use std::{
        fs,
        sync::{atomic::AtomicUsize, Arc},
    };

    /// Keys that outlive a `Storage`, as Windows keeps them when Heron stops.
    #[derive(Clone, Default)]
    pub(crate) struct Keys(Arc<MemoryKeys>);

    impl KeyStore for Keys {
        fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
            self.0.set(name, value)
        }
        fn delete(&self, name: &str) -> Result<(), KeyError> {
            self.0.delete(name)
        }
    }

    const GARBAGE: [u8; 8192] = [7; 8192];

    pub(crate) fn storage(dir: &Path, keys: &Keys) -> Storage {
        Storage::new(dir.to_path_buf(), Ok(Box::new(keys.clone())))
    }

    /// An account with these folders, each numbered with UIDVALIDITY 7. Returns its row, its uid, and the folder rows.
    pub(crate) fn account(
        storage: &Storage,
        address: &str,
        folders: &[(&str, Option<&str>)],
    ) -> (i64, String, Vec<i64>) {
        storage
            .with(|store, keys| {
                store.add_account("Studio", address, "imap", "{}", keys, &Secret::new(vec![1]))?;
                let account = store.accounts()?.pop().unwrap();
                store.set_folders(account.id, folders)?;
                let stored = store.folders(account.id)?;
                let mut rows = vec![];
                for (path, _) in folders {
                    let folder = stored.iter().find(|folder| folder.path == *path).unwrap().id;
                    store.set_uid_validity(folder, 7)?;
                    rows.push(folder);
                }
                Ok((account.id, account.uid, rows))
            })
            .unwrap()
    }

    /// Stores a message that the server has under this number, which is also when it arrived, in seconds.
    pub(crate) fn add(storage: &Storage, account: i64, folder: i64, number: u32, raw: &str) -> i64 {
        storage
            .with(|store, _| {
                let place = Place {
                    folder,
                    server_uid: Some(number),
                    seen: false,
                    flagged: false,
                    answered: false,
                };
                let gmail = store
                    .accounts()?
                    .iter()
                    .any(|one| one.id == account && one.kind == "gmail");
                let arrived = Arrived {
                    account,
                    received: number.into(),
                    gmail: gmail.then_some((number.into(), number.into())),
                    uid_validity: Some(7),
                    place,
                };
                store.add_message(&parse(raw.as_bytes()), arrived, &[])
            })
            .unwrap()
    }

    /// Adds a message with a long text, and damages one page in the middle of that text. Closes the database before
    /// and after, so that everything is in its file and the new pages are at its end.
    pub(crate) fn add_damaged(dir: &Path, keys: &Keys, account: i64, folder: i64, number: u32) -> i64 {
        let file = dir.join("heron.db");
        let length = || fs::metadata(&file).unwrap().len() as usize;
        let before = length();
        let mail = storage(dir, keys);
        assert_eq!(mail.open(), Stored::Ready);
        let text = "a line of a long text\r\n".repeat(10_000);
        let raw = format!("Message-ID: <long{number}@example.com>\r\nSubject: Long {number}\r\n\r\n{text}");
        let id = add(&mail, account, folder, number, &raw);
        drop(mail);
        let page = (before + length()) / 2 / 4096;
        let mut bytes = fs::read(&file).unwrap();
        bytes[page * 4096 + 2000] ^= 1;
        fs::write(&file, bytes).unwrap();
        id
    }

    fn folders(dir: &Path) -> usize {
        let entries = fs::read_dir(dir).unwrap().map(Result::unwrap);
        entries
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("Damaged mail"))
            .count()
    }

    fn aside(dir: &Path) -> Stored {
        Stored::Aside {
            folders: vec![dir.join("Damaged mail 1").display().to_string()],
            copies: vec![],
            older: false,
        }
    }

    #[test]
    fn many_damaged_messages_are_wide_until_the_person_starts_again() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::Ready);
        let (row, _, boxes) = account(&mail, "ana@example.com", &[("INBOX", Some("inbox"))]);
        drop(mail);
        let ids: Vec<i64> = (1..=21)
            .map(|number| add_damaged(dir.path(), &keys, row, boxes[0], number))
            .collect();
        let told = Arc::new(AtomicUsize::new(0));
        let count = told.clone();
        let mut mail = storage(dir.path(), &keys);
        mail.tell = Box::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(mail.open(), Stored::Ready);
        let read = |id: i64| mail.with(|store, _| store.message(id).map(drop));
        // The store lets 20 wait, and the database stays open.
        for &id in &ids[..20] {
            assert_eq!(read(id), Err(()));
            assert!(mail.store().is_some(), "{id}");
        }
        // One that is marked already changes nothing.
        assert_eq!(read(ids[0]), Err(()));
        assert!(mail.store().is_some());
        assert_eq!(told.load(Ordering::Relaxed), 0);
        assert_eq!(read(ids[20]), Err(()));
        assert!(mail.store().is_none());
        assert_eq!(told.load(Ordering::Relaxed), 1);
        assert_eq!(read(ids[0]), Err(()));
        assert_eq!(told.load(Ordering::Relaxed), 1);
        assert_eq!(mail.open(), Stored::Unreadable);
        assert_eq!(mail.start_again(Shown::Unreadable), aside(dir.path()));
        assert_eq!(mail.with(|store, _| store.accounts()).map(|all| all.len()), Ok(0));
    }

    #[test]
    fn an_older_copy_is_said_until_told() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        assert_eq!(storage(dir.path(), &keys).open(), Stored::Ready);
        fs::rename(dir.path().join("heron.db"), dir.path().join("heron.db.before-upgrade")).unwrap();
        let mail = storage(dir.path(), &keys);
        let older = Stored::Aside {
            folders: vec![],
            copies: vec![],
            older: true,
        };
        assert_eq!(mail.open(), older);
        mail.aside_told();
        assert_eq!(mail.open(), Stored::Ready);
    }

    /// A folder with a database that nothing can read, and a key.
    fn damaged() -> (tempfile::TempDir, Keys) {
        let dir = tempfile::tempdir().unwrap();
        let keys = Keys::default();
        keys.set("Database key", &Secret::random().unwrap()).unwrap();
        fs::write(dir.path().join("heron.db"), GARBAGE).unwrap();
        (dir, keys)
    }

    #[test]
    fn opened_attachments_have_a_folder_of_their_own_below_the_data() {
        // The test of the finished app is the only one that names another folder.
        if env::var_os(TEST_FOLDER).is_none() {
            let data = Path::new("data");
            assert_eq!(opened_folder(data), data.join("opened"));
            assert_ne!(opened_folder(data), updates_folder(data));
        }
    }

    #[test]
    fn opening_is_said_once_and_leftovers_stay_with_an_older_copy() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let told = Arc::new(AtomicUsize::new(0));
        let count = told.clone();
        let mut mail = storage(dir.path(), &keys);
        mail.ready = Box::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(mail.open(), Stored::Ready);
        assert_eq!(mail.open(), Stored::Ready);
        assert_eq!(told.load(Ordering::Relaxed), 1);
        let (row, _, boxes) = account(&mail, "ana@example.com", &[("INBOX", Some("inbox"))]);
        let raw = "Message-ID: <f@example.com>\r\nContent-Type: application/pdf; name=a.pdf\r\n\r\nPDF";
        add(&mail, row, boxes[0], 1, raw);
        // The folder of the attachment is the one that has a file with a name that Heron makes.
        let files = files_below(dir.path());
        let used = files
            .iter()
            .find(|file| file.file_name().is_some_and(|name| name.len() == 32))
            .unwrap();
        let stray = used.with_file_name("0".repeat(32));
        fs::write(&stray, "x").unwrap();
        mail.keep_files.store(true, Ordering::Relaxed);
        mail.remove_leftovers();
        assert!(stray.exists());
        mail.keep_files.store(false, Ordering::Relaxed);
        mail.remove_leftovers();
        assert!(!stray.exists() && used.exists());
        drop(mail);
        fs::rename(dir.path().join("heron.db"), dir.path().join("heron.db.before-upgrade")).unwrap();
        let mail = storage(dir.path(), &keys);
        assert!(matches!(mail.open(), Stored::Aside { older: true, .. }));
        assert!(mail.keep_files.load(Ordering::Relaxed));
    }

    #[test]
    fn the_files_of_newer_mail_stay_at_every_later_start() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::Ready);
        let (row, _, boxes) = account(&mail, "ana@example.com", &[("INBOX", Some("inbox"))]);
        let raw = "Message-ID: <f@example.com>\r\nContent-Type: application/pdf; name=a.pdf\r\n\r\nPDF";
        add(&mail, row, boxes[0], 1, raw);
        let files = files_below(dir.path());
        let used = files
            .iter()
            .find(|file| file.file_name().is_some_and(|name| name.len() == 32))
            .unwrap();
        // As a file of a message that the older copy does not know.
        let newer = used.with_file_name("0".repeat(32));
        fs::write(&newer, "x").unwrap();
        drop(mail);
        fs::rename(dir.path().join("heron.db"), dir.path().join("heron.db.before-upgrade")).unwrap();
        let mail = storage(dir.path(), &keys);
        assert!(matches!(mail.open(), Stored::Aside { older: true, .. }));
        mail.aside_told();
        drop(mail);
        for _ in 0..2 {
            let mail = storage(dir.path(), &keys);
            assert_eq!(mail.open(), Stored::Ready);
            mail.remove_leftovers();
            assert!(newer.exists());
        }
    }

    fn files_below(dir: &Path) -> Vec<PathBuf> {
        let entries = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
        entries
            .flat_map(|path| match path.is_dir() {
                true => files_below(&path),
                false => vec![path],
            })
            .collect()
    }

    #[test]
    fn windows_that_refuses_the_key_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let mail = Storage::new(dir.path().into(), Err("made up".into()));
        assert_eq!(mail.open(), Stored::KeyRefused);
        assert_eq!(mail.start_again(Shown::KeyMissing), Stored::KeyRefused);
        assert_eq!(problem(KeyError::Unavailable.into()), Stored::KeyRefused);
        let broken = std::io::Error::from_raw_os_error(23);
        assert_eq!(problem(broken.into()), Stored::DiskUnreadable);
    }

    #[test]
    fn a_new_folder_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let mail = storage(dir.path(), &Keys::default());
        assert_eq!(mail.open(), Stored::Ready);
        assert_eq!(mail.open(), Stored::Ready);
        assert_eq!(mail.start_again(Shown::Unreadable), Stored::Ready);
        assert_eq!(folders(dir.path()), 0);
    }

    #[test]
    fn damage_is_set_aside_only_when_asked_and_said_until_told() {
        let (dir, keys) = damaged();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::Unreadable);
        assert_eq!(fs::read(dir.path().join("heron.db")).unwrap(), GARBAGE);
        assert_eq!(folders(dir.path()), 0);
        assert_eq!(mail.start_again(Shown::Unreadable), aside(dir.path()));
        assert_eq!(fs::read(dir.path().join("Damaged mail 1/heron.db")).unwrap(), GARBAGE);
        assert_eq!(mail.open(), aside(dir.path()));
        drop(mail);
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), aside(dir.path()));
        mail.aside_told();
        assert_eq!(mail.open(), Stored::Ready);
        drop(mail);
        assert_eq!(storage(dir.path(), &keys).open(), Stored::Ready);
    }

    #[test]
    fn a_lost_key_sets_the_database_aside_and_makes_a_new_one() {
        let (dir, keys) = damaged();
        keys.delete("Database key").unwrap();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::KeyMissing);
        assert_eq!(folders(dir.path()), 0);
        assert_eq!(mail.start_again(Shown::KeyMissing), aside(dir.path()));
        assert_eq!(fs::read(dir.path().join("Damaged mail 1/heron.db")).unwrap(), GARBAGE);
        assert!(keys.get("Database key").unwrap().is_some());
    }

    #[test]
    fn a_lost_key_without_a_database_makes_no_extra_folder() {
        let (dir, keys) = damaged();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.start_again(Shown::Unreadable), aside(dir.path()));
        drop(mail);
        fs::remove_file(dir.path().join("heron.db")).unwrap();
        keys.delete("Database key").unwrap();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::KeyMissing);
        assert_eq!(mail.start_again(Shown::KeyMissing), aside(dir.path()));
        assert_eq!(folders(dir.path()), 1);
    }

    fn log_has_content(dir: &Path) -> bool {
        fs::metadata(dir.join("heron.db-wal")).is_ok_and(|log| log.len() > 0)
    }

    #[test]
    fn closing_leaves_nothing_in_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let mail = storage(dir.path(), &Keys::default());
        assert_eq!(mail.open(), Stored::Ready);
        mail.store().as_ref().unwrap().set_setting("mode", "dark").unwrap();
        assert!(log_has_content(dir.path()));
        mail.close();
        assert!(!log_has_content(dir.path()));
        assert_eq!(mail.open(), Stored::Ready);
        let store = mail.store();
        assert_eq!(
            store.as_ref().unwrap().setting("mode").unwrap().as_deref(),
            Some("dark")
        );
    }

    #[test]
    fn closing_does_not_wait_for_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let mail = storage(dir.path(), &Keys::default());
        assert_eq!(mail.open(), Stored::Ready);
        // As while an upgrade runs.
        let busy = mail.store();
        mail.close();
        assert!(busy.is_some());
    }

    #[test]
    fn a_log_without_its_database_is_set_aside_with_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("heron.db-wal"), GARBAGE).unwrap();
        let keys = Keys::default();
        keys.set("Database key", &Secret::random().unwrap()).unwrap();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::Unreadable);
        assert_eq!(mail.start_again(Shown::Unreadable), aside(dir.path()));
        assert_eq!(
            fs::read(dir.path().join("Damaged mail 1/heron.db-wal")).unwrap(),
            GARBAGE
        );
    }

    #[test]
    fn a_second_copy_is_told_that_the_mail_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Keys::default();
        let first = storage(dir.path(), &keys);
        assert_eq!(first.open(), Stored::Ready);
        let second = storage(dir.path(), &keys);
        assert_eq!(second.open(), Stored::InUse);
        assert_eq!(second.start_again(Shown::KeyMissing), Stored::InUse);
    }

    #[test]
    fn a_key_that_went_away_after_damage_was_shown_changes_nothing() {
        let (dir, keys) = damaged();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::Unreadable);
        keys.delete("Database key").unwrap();
        assert_eq!(mail.start_again(Shown::Unreadable), Stored::KeyMissing);
        assert_eq!(fs::read(dir.path().join("heron.db")).unwrap(), GARBAGE);
        assert_eq!(folders(dir.path()), 0);
        assert!(keys.get("Database key").unwrap().is_none());
    }

    #[test]
    fn a_key_that_came_back_after_it_was_missing_changes_nothing() {
        let (dir, keys) = damaged();
        let key = keys.get("Database key").unwrap().unwrap();
        keys.delete("Database key").unwrap();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::KeyMissing);
        keys.set("Database key", &key).unwrap();
        assert_eq!(mail.start_again(Shown::KeyMissing), Stored::Unreadable);
        assert_eq!(fs::read(dir.path().join("heron.db")).unwrap(), GARBAGE);
        assert_eq!(folders(dir.path()), 0);
        assert!(keys.get("Database key").unwrap() == Some(key));
    }

    #[test]
    fn a_damaged_key_is_left_alone_until_the_person_removes_it() {
        let (dir, keys) = damaged();
        let short = Secret::new(vec![7; 16]);
        keys.set("Database key", &short).unwrap();
        let mail = storage(dir.path(), &keys);
        assert_eq!(mail.open(), Stored::KeyDamaged);
        assert_eq!(mail.start_again(Shown::KeyMissing), Stored::KeyDamaged);
        assert_eq!(fs::read(dir.path().join("heron.db")).unwrap(), GARBAGE);
        assert_eq!(folders(dir.path()), 0);
        assert!(keys.get("Database key").unwrap() == Some(short));
        keys.delete("Database key").unwrap();
        assert_eq!(mail.open(), Stored::KeyMissing);
    }
}
