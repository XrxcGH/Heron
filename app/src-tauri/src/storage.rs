//! Opens Heron's mail database, and tells the window what is wrong when it cannot.

use crate::tray;
use heron_store::{is_damage, KeyError, KeyStore, MailError, OpenError, Store, WindowsKeys};
use serde::{Deserialize, Serialize};
use std::{
    env,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError, TryLockError},
    thread,
};
use tauri::{async_runtime::spawn_blocking, AppHandle, Manager, State};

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
}

const TEST_FOLDER: &str = "HERON_TEST_FOLDER";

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

/// The test of the finished app sets HERON_TEST_FOLDER, so that it never touches real mail or the real key.
pub fn for_app(data: PathBuf) -> Storage {
    let dir = env::var_os(TEST_FOLDER).map_or_else(|| data.join("mail"), PathBuf::from);
    let keys = WindowsKeys::new(name())
        .map(|keys| Box::new(keys) as Box<dyn KeyStore>)
        .map_err(|error| error.to_string());
    Storage::new(dir, keys)
}

impl Storage {
    pub fn new(dir: PathBuf, keys: Result<Box<dyn KeyStore>, String>) -> Self {
        Storage {
            dir,
            keys,
            store: Mutex::new(None),
        }
    }

    /// Opens the database if it is not open yet. Also answers for an open one, because the page can reload.
    pub fn open(&self) -> Stored {
        match &self.keys {
            Ok(keys) => opened(&mut self.store(), &self.dir, keys.as_ref()),
            Err(reason) => Stored::Failed { reason: reason.clone() },
        }
    }

    /// Sets a database that cannot be read aside, after the person chose that. Never deletes anything.
    /// Does nothing when the problem is another one by now, because the person has not read what starting again does for it.
    fn start_again(&self, shown: Shown) -> Stored {
        let keys = match &self.keys {
            Ok(keys) => keys.as_ref(),
            Err(reason) => return Stored::Failed { reason: reason.clone() },
        };
        let mut store = self.store();
        let made_room = match (opened(&mut store, &self.dir, keys), shown) {
            (Stored::Unreadable, Shown::Unreadable) => Store::set_aside(&self.dir).map(drop),
            (Stored::KeyMissing, Shown::KeyMissing) => new_key(&self.dir, keys),
            (other, _) => return other,
        };
        match made_room {
            Ok(()) => opened(&mut store, &self.dir, keys),
            Err(error) => problem(error),
        }
    }

    fn aside_told(&self) {
        if let Some(store) = self.store().as_mut() {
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

    /// Uses the open database. Fails when it is not open.
    pub fn with<T>(&self, work: impl FnOnce(&mut Store, &dyn KeyStore) -> Result<T, MailError>) -> Result<T, ()> {
        let keys = self.keys.as_ref().map_err(drop)?;
        work(self.store().as_mut().ok_or(())?, keys.as_ref()).map_err(drop)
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
        OpenError::InUse => Stored::InUse,
        OpenError::Newer => Stored::Newer,
        other => Stored::Failed {
            reason: other.to_string(),
        },
    }
}

/// Before Heron ends.
pub fn close(app: &AppHandle) {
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
mod tests {
    use super::*;
    use heron_store::{MemoryKeys, Secret};
    use std::{fs, sync::Arc};

    /// Keys that outlive a `Storage`, as Windows keeps them when Heron stops.
    #[derive(Clone, Default)]
    struct Keys(Arc<MemoryKeys>);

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

    fn storage(dir: &Path, keys: &Keys) -> Storage {
        Storage::new(dir.to_path_buf(), Ok(Box::new(keys.clone())))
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
