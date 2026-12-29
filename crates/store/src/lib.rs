//! Heron's encrypted database. Nothing here uses the network or the window.

mod files;
mod keys;

// SQLCipher calls this crate by name, so it only has to be in the program.
use aws_lc_sqlcipher as _;
use rusqlite::{
    ffi,
    hooks::{AuthAction, AuthContext, Authorization},
    Connection, ErrorCode, OptionalExtension,
};
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
};
use zeroize::Zeroizing;

pub use files::{Arrived, MailError, OldAttachments, Place};
#[cfg(windows)]
pub use keys::WindowsKeys;
pub use keys::{KeyError, KeyStore, MemoryKeys, Secret};

const FILE: &str = "heron.db";
/// A copy made before an upgrade, and used if the database is gone at the next start.
const COPY: &str = "heron.db.before-upgrade";
const LOCK: &str = "heron.lock";
const ASIDE: &str = "Damaged mail";
const KEY: &str = "Database key";
const TRIES: u32 = 10;
const PAUSE: Duration = Duration::from_millis(100);

/// Each entry upgrades the database by one version. An entry never changes once a release has it.
const UPGRADES: &[&str] = &[include_str!("schema.sql")];

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("another program is using the stored mail")]
    InUse,
    #[error("the key for the stored mail is missing")]
    KeyMissing,
    /// The first page fails its check, which looks the same for both causes.
    #[error("the stored mail has another key, or is damaged")]
    Unreadable,
    #[error("the stored mail comes from a newer version of Heron")]
    Newer,
    #[error("the stored mail could not be upgraded, and is unchanged: {0}")]
    Upgrade(rusqlite::Error),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    File(#[from] io::Error),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
}

pub struct Store {
    db: Connection,
    /// Holds a folder of encrypted attachments for each database.
    files: PathBuf,
    /// Held until the database is closed.
    _lock: File,
}

impl Store {
    /// Opens the database in `dir`, or makes one if there is none. A database that cannot be opened is left as it is.
    pub fn open(dir: &Path, keys: &dyn KeyStore) -> Result<Store, OpenError> {
        open(dir, keys, UPGRADES)
    }

    /// Moves a database that cannot be read, and its copy from an upgrade, into a folder of their own, so that the next `open` makes a
    /// new one. Returns that folder. Nothing is deleted, and the key stays. The database must be closed.
    pub fn set_aside(dir: &Path) -> Result<PathBuf, OpenError> {
        let _lock = lock(dir)?;
        let names = [
            // The copy first. Without its database, the next start would bring it back.
            COPY.to_string(),
            format!("{COPY}.part"),
            format!("{FILE}-wal"),
            format!("{FILE}-shm"),
            FILE.to_string(),
        ];
        let aside = new_folder(dir)?;
        for name in names {
            let from = dir.join(&name);
            // A name that cannot be read is an error, and not a reason to leave the file.
            if from.try_exists()? {
                patiently(|| fs::rename(&from, aside.join(&name)))?;
            }
        }
        Ok(aside)
    }

    pub fn setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        self.db
            .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| row.get(0))
            .optional()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO setting (key, value) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value, changed = unixepoch()",
            [key, value],
        )?;
        Ok(())
    }
}

fn open(dir: &Path, keys: &dyn KeyStore, upgrades: &[&str]) -> Result<Store, OpenError> {
    fs::create_dir_all(dir)?;
    // First, because two copies that start together could each make a key, and mail stored with one of them would be lost.
    let lock = lock(dir)?;
    let file = dir.join(FILE);
    let mut exists = has_content(&file)?;
    if !exists && has_content(&dir.join(COPY))? {
        // Whatever is left of the lost database would change the copy.
        for end in ["-wal", "-shm"] {
            remove(&dir.join(format!("{FILE}{end}")))?;
        }
        patiently(|| fs::rename(dir.join(COPY), &file))?;
        exists = true;
    }
    let mut key = find_key(keys, exists)?;
    let made = key.is_none();
    if made {
        // Stored before the database is made, so no database is ever without its key.
        let new = Secret::random()?;
        keep_key(keys, &new)?;
        key = Some(new);
    }
    let key = key.unwrap();

    let mut db = connect(&file, &key)?;
    let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? as usize;
    if version > upgrades.len() {
        return Err(OpenError::Newer);
    }
    if version < upgrades.len() {
        if version > 0 {
            db = copy(db, dir, &key)?;
        }
        upgrade(&mut db, version, upgrades).map_err(OpenError::Upgrade)?;
    }
    // Windows can report that a key is stored and still lose it. This is the last moment when nothing depends on it yet.
    if made && !matches!(keys.get(KEY), Ok(Some(stored)) if stored == key) {
        if let Err(error) = keep_key(keys, &key) {
            drop(db);
            fs::remove_file(&file)?;
            return Err(error.into());
        }
    }
    // The upgrade is one transaction, so a copy that is still here is no longer needed. If something holds it, the next start tries again.
    let _ = fs::remove_file(dir.join(COPY));
    Ok(Store {
        db,
        files: dir.join(files::FOLDER),
        _lock: lock,
    })
}

fn lock(dir: &Path) -> Result<File, OpenError> {
    let lock = File::create(dir.join(LOCK))?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => OpenError::InUse,
        TryLockError::Error(error) => error.into(),
    })?;
    Ok(lock)
}

/// The first free one of `Damaged mail 1`, `Damaged mail 2`, and so on.
fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    for number in 1.. {
        let folder = dir.join(format!("{ASIDE} {number}"));
        match fs::create_dir(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => return made.map(|()| folder),
        }
    }
    unreachable!("there are more numbers than folders")
}

/// Whether an error means that the database is damaged, and not that it is busy, full, or used wrongly. Damage after the first page
/// shows only when something reads it.
pub fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// False for an empty file too, which is what remains when Heron stops just after it makes one.
fn has_content(file: &Path) -> io::Result<bool> {
    match fs::metadata(file) {
        Ok(about) => Ok(about.is_file() && about.len() > 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Tries for up to a second, because a virus scanner or backup program can hold a file for a moment.
fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..TRIES {
        match action() {
            Err(_) => sleep(PAUSE),
            done => return done,
        }
    }
    action()
}

/// The stored key, or `None` if there is none and no database needs it.
fn find_key(keys: &dyn KeyStore, needed: bool) -> Result<Option<Secret>, OpenError> {
    for tries_left in (0..=TRIES).rev() {
        match keys.get(KEY)? {
            // SQLCipher would accept a shorter key, even an empty one, and encrypt with that.
            Some(key) if key.bytes().len() != 32 => return Err(KeyError::Damaged.into()),
            Some(key) => return Ok(Some(key)),
            None if !needed => return Ok(None),
            None if tries_left > 0 => sleep(PAUSE),
            None => {}
        }
    }
    Err(OpenError::KeyMissing)
}

/// Stores the key, and makes sure that it is there.
fn keep_key(keys: &dyn KeyStore, key: &Secret) -> Result<(), KeyError> {
    for _ in 0..TRIES {
        keys.set(KEY, key)?;
        if keys.get(KEY)?.as_ref() == Some(key) {
            return Ok(());
        }
        sleep(PAUSE);
    }
    Err(KeyError::Unavailable)
}

fn connect(file: &Path, key: &Secret) -> Result<Connection, OpenError> {
    let db = Connection::open(file)?;
    let mut hex = Zeroizing::new(String::with_capacity(key.bytes().len() * 2));
    for byte in key.bytes() {
        for half in [byte >> 4, byte & 15] {
            hex.push(char::from_digit(half.into(), 16).unwrap());
        }
    }
    // SQLCipher otherwise writes its own errors to the console.
    db.execute_batch("PRAGMA cipher_log_level = NONE")?;
    db.execute_batch(&Zeroizing::new(format!("PRAGMA key = \"x'{}'\"", hex.as_str())))?;
    // Setting a key always succeeds. The first read shows whether it is the right one.
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::NotADatabase) => OpenError::Unreadable,
            _ => error.into(),
        })?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
    Ok(db)
}

/// Runs every step in one transaction. If anything fails, or Heron stops, the database is as it was.
fn upgrade(db: &mut Connection, version: usize, upgrades: &[&str]) -> rusqlite::Result<()> {
    // Rebuilding a table drops the old one, which would delete every row that refers to it. This has no effect inside a transaction.
    db.execute_batch("PRAGMA foreign_keys = OFF; BEGIN IMMEDIATE")?;
    // No step can end the transaction and leave a half-upgraded database.
    db.authorizer(Some(|about: AuthContext<'_>| match about.action {
        AuthAction::Transaction { .. } | AuthAction::Savepoint { .. } => Authorization::Deny,
        _ => Authorization::Allow,
    }))?;
    let result = run_steps(db, version, upgrades);
    db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    result.and_then(|()| db.execute_batch("COMMIT")).inspect_err(|_| {
        // If this fails too, closing the database undoes the changes.
        let _ = db.execute_batch("ROLLBACK");
    })?;
    db.execute_batch("PRAGMA foreign_keys = ON")
}

fn run_steps(db: &Connection, version: usize, upgrades: &[&str]) -> rusqlite::Result<()> {
    for sql in &upgrades[version..] {
        db.execute_batch(sql)?;
    }
    db.pragma_update(None, "user_version", upgrades.len() as u32)?;
    let broken: i64 = db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| row.get(0))?;
    if broken > 0 {
        let why = format!("{broken} rows refer to something that is gone");
        return Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some(why),
        ));
    }
    Ok(())
}

/// Copies the database beside itself. It is closed first, so everything is in the one file.
fn copy(db: Connection, dir: &Path, key: &Secret) -> Result<Connection, OpenError> {
    // A checkpoint that another program blocks is not an error. It says so in its result.
    let blocked: bool = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    if blocked {
        return Err(OpenError::InUse);
    }
    db.close().map_err(|(_, error)| error)?;
    let part = dir.join(format!("{COPY}.part"));
    // Not `fs::copy`, which would also copy that a file is read-only.
    let mut to = patiently(|| File::create(&part))?;
    io::copy(&mut File::open(dir.join(FILE))?, &mut to)?;
    to.sync_all()?;
    drop(to);
    // Only a whole copy ever has this name.
    patiently(|| fs::rename(&part, dir.join(COPY)))?;
    connect(&dir.join(FILE), key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn all_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()).collect();
        // Windows lets no one read a locked file. This one is always empty.
        files.retain(|path| !path.ends_with(LOCK));
        files.sort();
        files
            .into_iter()
            .map(|path| (path.clone(), fs::read(path).unwrap()))
            .collect()
    }

    fn holds(bytes: &[u8], text: &str) -> bool {
        bytes.windows(text.len()).any(|window| window == text.as_bytes())
    }

    fn count(store: &Store, table: &str) -> i64 {
        store
            .db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_new_database_gets_a_key_and_keeps_what_is_stored() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let inside = dir.path().join("made").join("on demand");
        let store = Store::open(&inside, &keys).unwrap();
        assert_eq!(store.setting("mode").unwrap(), None);
        store.set_setting("mode", "light").unwrap();
        store.set_setting("mode", "dark").unwrap();
        drop(store);
        assert_eq!(keys.get(KEY).unwrap().unwrap().bytes().len(), 32);
        assert_eq!(
            Store::open(&inside, &keys).unwrap().setting("mode").unwrap().as_deref(),
            Some("dark")
        );
    }

    /// `testdata/made-by-libtomcrypt.db` was made by SQLCipher 4.21.0 with its own LibTomCrypt provider, and a key of 32 times 0x42.
    #[test]
    fn a_database_made_with_other_crypto_opens() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        keys.set(KEY, &Secret::new(vec![0x42; 32])).unwrap();
        fs::write(
            dir.path().join(FILE),
            include_bytes!("../testdata/made-by-libtomcrypt.db"),
        )
        .unwrap();
        // Not through `open`, because the sample holds only settings and cannot be upgraded.
        let db = connect(&dir.path().join(FILE), &keys.get(KEY).unwrap().unwrap()).unwrap();
        let by: String = db
            .query_row("SELECT value FROM setting WHERE key = 'made by'", [], |row| row.get(0))
            .unwrap();
        let provider: String = db.query_row("PRAGMA cipher_provider", [], |row| row.get(0)).unwrap();
        assert_eq!((by.as_str(), provider.as_str()), ("libtomcrypt", "aws-lc"));
    }

    #[test]
    fn stored_text_and_the_key_are_in_no_file() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        store.set_setting("zanzibar", &"mongoose ".repeat(5000)).unwrap();
        // Once with the change still in the log, and once with it in the database.
        for _ in 0..2 {
            let files = all_files(dir.path());
            assert!(files.iter().any(|(_, bytes)| bytes.len() > 40_000));
            for (path, bytes) in files {
                for text in ["zanzibar", "mongoose", "SQLite format", "CREATE TABLE"] {
                    assert!(!holds(&bytes, text), "{text} is in {path:?}");
                }
                assert!(!bytes
                    .windows(32)
                    .any(|window| window == keys.get(KEY).unwrap().unwrap().bytes()));
            }
            store
                .db
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap();
        }
    }

    #[test]
    fn a_database_that_cannot_be_opened_is_left_alone() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        let before = all_files(dir.path());

        let none = MemoryKeys::default();
        assert!(matches!(Store::open(dir.path(), &none), Err(OpenError::KeyMissing)));
        assert_eq!(none.get(KEY).unwrap(), None);
        none.set(KEY, &Secret::random().unwrap()).unwrap();
        assert!(matches!(Store::open(dir.path(), &none), Err(OpenError::Unreadable)));
        assert!(matches!(open(dir.path(), &keys, &[]), Err(OpenError::Newer)));

        assert!(before == all_files(dir.path()));
        assert_eq!(
            Store::open(dir.path(), &keys)
                .unwrap()
                .setting("mode")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
    }

    #[test]
    fn a_first_start_that_was_cut_off_starts_again() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        fs::write(dir.path().join(FILE), "").unwrap();
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        // The key was stored, but the database was never made.
        let other = tempfile::tempdir().unwrap();
        Store::open(other.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
    }

    /// Says that it stored a key, and forgets it a few times. Then it cannot find it a few times.
    struct Forgetful {
        inside: MemoryKeys,
        forgets: Mutex<u32>,
        misses: Mutex<u32>,
    }

    impl Forgetful {
        fn new(forgets: u32, misses: u32) -> Self {
            Forgetful {
                inside: MemoryKeys::default(),
                forgets: Mutex::new(forgets),
                misses: Mutex::new(misses),
            }
        }

        fn less(count: &Mutex<u32>) -> bool {
            let mut count = count.lock().unwrap();
            let any = *count > 0;
            *count = count.saturating_sub(1);
            any
        }
    }

    impl KeyStore for Forgetful {
        fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
            match self.inside.get(name)? {
                Some(_) if Self::less(&self.misses) => Ok(None),
                key => Ok(key),
            }
        }

        fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
            if Self::less(&self.forgets) {
                return Ok(());
            }
            self.inside.set(name, value)
        }

        fn delete(&self, name: &str) -> Result<(), KeyError> {
            self.inside.delete(name)
        }
    }

    #[test]
    fn a_key_that_windows_loses_is_stored_again() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Forgetful::new(3, 2);
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        *keys.misses.lock().unwrap() = 3;
        assert_eq!(
            Store::open(dir.path(), &keys)
                .unwrap()
                .setting("mode")
                .unwrap()
                .as_deref(),
            Some("dark")
        );

        // When it cannot be stored at all, no database is made that nobody could open.
        let dir = tempfile::tempdir().unwrap();
        let result = Store::open(dir.path(), &Forgetful::new(u32::MAX, 0));
        assert!(matches!(result, Err(OpenError::Key(KeyError::Unavailable))));
        assert!(!dir.path().join(FILE).exists());
    }

    /// Loses the key for good after it was read back once.
    struct Losing(MemoryKeys, Mutex<u32>);

    impl KeyStore for Losing {
        fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
            *self.1.lock().unwrap() += 1;
            Ok(self.0.get(name)?.filter(|_| *self.1.lock().unwrap() <= 2))
        }

        fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
            self.0.set(name, value)
        }

        fn delete(&self, name: &str) -> Result<(), KeyError> {
            self.0.delete(name)
        }
    }

    #[test]
    fn a_new_database_whose_key_is_lost_at_once_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let result = Store::open(dir.path(), &Losing(MemoryKeys::default(), Mutex::new(0)));
        assert!(matches!(result, Err(OpenError::Key(KeyError::Unavailable))));
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn a_key_of_the_wrong_length_is_refused() {
        for length in [0, 16, 31, 33, 48] {
            let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
            let bad = Secret::new(vec![7; length]);
            keys.set(KEY, &bad).unwrap();
            assert!(
                matches!(Store::open(dir.path(), &keys), Err(OpenError::Key(KeyError::Damaged))),
                "{length}"
            );
            assert!(!dir.path().join(FILE).exists());
            assert!(keys.get(KEY).unwrap() == Some(bad));
        }
    }

    #[test]
    fn a_database_that_is_gone_comes_back_from_its_copy() {
        for gone in [true, false] {
            let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
            Store::open(dir.path(), &keys)
                .unwrap()
                .set_setting("mode", "dark")
                .unwrap();
            fs::rename(dir.path().join(FILE), dir.path().join(COPY)).unwrap();
            fs::write(dir.path().join("heron.db-wal"), "left over").unwrap();
            if !gone {
                fs::write(dir.path().join(FILE), "").unwrap();
            }
            assert_eq!(
                Store::open(dir.path(), &keys)
                    .unwrap()
                    .setting("mode")
                    .unwrap()
                    .as_deref(),
                Some("dark")
            );
        }
    }

    #[test]
    fn a_damaged_database_is_set_aside_and_nothing_is_deleted() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let at = |name: &str| dir.path().join(name);
        for number in 1..=2 {
            let store = Store::open(dir.path(), &keys).unwrap();
            assert_eq!(store.setting("mode").unwrap(), None, "a new one is empty");
            store.set_setting("mode", "dark").unwrap();
            assert!(matches!(Store::set_aside(dir.path()), Err(OpenError::InUse)));
            assert!(!at(&format!("{ASIDE} {number}")).exists());
            drop(store);
            let key = keys.get(KEY).unwrap();
            let mut damaged = fs::read(at(FILE)).unwrap();
            damaged[100] ^= 1;
            fs::write(at(FILE), &damaged).unwrap();
            for more in [COPY, "heron.db.before-upgrade.part", "heron.db-wal", "heron.db-shm"] {
                fs::write(at(more), more).unwrap();
            }
            assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::Unreadable)));

            let aside = Store::set_aside(dir.path()).unwrap();
            assert_eq!(aside, at(&format!("{ASIDE} {number}")));
            assert!(fs::read(aside.join(FILE)).unwrap() == damaged);
            for more in [COPY, "heron.db.before-upgrade.part"] {
                assert_eq!(fs::read_to_string(aside.join(more)).unwrap(), more);
            }
            let left = fs::read_dir(dir.path()).unwrap().map(|one| one.unwrap().file_name());
            let left: Vec<_> = left
                .filter(|name| name.to_string_lossy().starts_with("heron.db"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
            assert!(keys.get(KEY).unwrap() == key);
        }
    }

    #[test]
    fn damage_after_the_first_page_is_told_apart() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        store.set_setting("long", &"x".repeat(100_000)).unwrap();
        let wrong = store.db.execute_batch("SELECT nothing FROM nowhere").unwrap_err();
        assert!(!is_damage(&wrong));
        drop(store);
        let mut bytes = fs::read(dir.path().join(FILE)).unwrap();
        // One byte in the middle of every page but the first.
        for place in (4096 + 2000..bytes.len()).step_by(4096) {
            bytes[place] ^= 1;
        }
        fs::write(dir.path().join(FILE), bytes).unwrap();
        match Store::open(dir.path(), &keys) {
            Ok(store) => assert!(is_damage(&store.setting("long").unwrap_err())),
            Err(OpenError::Database(error)) => assert!(is_damage(&error)),
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn a_database_is_always_opened_safely() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        for _ in 0..2 {
            let store = Store::open(dir.path(), &keys).unwrap();
            let pragma = |name: &str| {
                store
                    .db
                    .pragma_query_value(None, name, |row| row.get::<_, rusqlite::types::Value>(0))
                    .unwrap()
            };
            assert_eq!(pragma("journal_mode"), "wal".to_string().into());
            assert_eq!(pragma("synchronous"), 2.into());
            assert_eq!(pragma("foreign_keys"), 1.into());
        }
    }

    #[test]
    fn an_upgrade_keeps_the_data_and_removes_its_copy() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        fs::write(dir.path().join(COPY), "left over").unwrap();
        let store = open(
            dir.path(),
            &keys,
            &[UPGRADES[0], "CREATE TABLE added (a)", "INSERT INTO added VALUES (1)"],
        )
        .unwrap();
        assert_eq!(count(&store, "added"), 1);
        assert_eq!(store.setting("mode").unwrap().as_deref(), Some("dark"));
        assert!(!dir.path().join(COPY).exists());
        drop(store);
        // Every step counted, so none runs again.
        let store = open(
            dir.path(),
            &keys,
            &[UPGRADES[0], "CREATE TABLE added (a)", "INSERT INTO added VALUES (1)"],
        )
        .unwrap();
        assert_eq!(count(&store, "added"), 1);
    }

    #[test]
    fn a_read_only_database_can_be_upgraded_once_it_is_writable() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        let (file, steps) = (dir.path().join(FILE), [UPGRADES[0], "CREATE TABLE added (a)"]);
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();
        assert!(open(dir.path(), &keys, &steps).is_err());
        fs::set_permissions(&file, writable).unwrap();
        assert_eq!(
            open(dir.path(), &keys, &steps)
                .unwrap()
                .setting("mode")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_upgrade_waits_for_a_moment_when_the_old_copy_is_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys).unwrap();
        fs::write(dir.path().join(COPY), "old").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.path().join(COPY))
            .unwrap();
        let release = std::thread::spawn(move || {
            sleep(PAUSE);
            drop(held);
        });
        open(dir.path(), &keys, &[UPGRADES[0], "CREATE TABLE added (a)"]).unwrap();
        release.join().unwrap();
    }

    #[test]
    fn an_upgrade_waits_for_other_programs_and_changes_nothing_if_they_stay() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys).unwrap();
        let reader = connect(&dir.path().join(FILE), &keys.get(KEY).unwrap().unwrap()).unwrap();
        reader.execute_batch("BEGIN; SELECT * FROM setting").unwrap();
        reader
            .query_row("SELECT count(*) FROM setting", [], |_| Ok(()))
            .unwrap();
        // Stored after the other program began to read, so its old view blocks the checkpoint.
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        let result = open(dir.path(), &keys, &[UPGRADES[0], "DELETE FROM setting"]);
        assert!(matches!(result, Err(OpenError::InUse)));
        drop(reader);
        assert_eq!(
            Store::open(dir.path(), &keys)
                .unwrap()
                .setting("mode")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
    }

    #[test]
    fn an_upgrade_that_fails_leaves_the_old_database() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        for bad in [
            "not SQL",
            "COMMIT; DELETE FROM setting",
            "ROLLBACK; DELETE FROM setting",
            "END",
            "SAVEPOINT a",
            "BEGIN",
        ] {
            let result = open(dir.path(), &keys, &[UPGRADES[0], "CREATE TABLE added (a)", bad]);
            assert!(matches!(result, Err(OpenError::Upgrade(_))));
            let store = Store::open(dir.path(), &keys).unwrap();
            assert_eq!(store.setting("mode").unwrap().as_deref(), Some("dark"));
            assert!(store.db.prepare("SELECT * FROM added").is_err());
        }
    }

    #[rustfmt::skip]
    const TABLES: [&str; 11] = [
        "account", "folder", "conversation", "message", "reference", "place", "label", "message_label", "part", "attachment", "history",
    ];

    /// One row in every table for each of two accounts.
    fn fill(store: &Store) {
        for id in [1, 2] {
            store
                .db
                .execute_batch(&format!(
                    "INSERT INTO account (id, position, name, address, kind, servers) VALUES ({id}, {id}, 'Studio', 'sam@example.com', 'imap', '{{}}');
                     INSERT INTO folder (id, account_id, path, role) VALUES ({id}, {id}, 'INBOX', 'inbox');
                     INSERT INTO conversation (id, account_id) VALUES ({id}, {id});
                     INSERT INTO message (id, account_id, conversation_id, received, sender_name, sender_address, subject, preview, size, headers)
                       VALUES ({id}, {id}, {id}, 0, 'Ana', 'ana@example.com', 'Lunch', '', 1, x'');
                     INSERT INTO reference VALUES ({id}, {id}, 'a@example.com');
                     INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered) VALUES ({id}, {id}, 5, {id}, 0, 0, 0, 0);
                     INSERT INTO label (id, account_id, name) VALUES ({id}, {id}, 'Trip');
                     INSERT INTO message_label VALUES ({id}, {id}, {id}, 0);
                     INSERT INTO part (id, message_id, position, headers, after) VALUES ({id}, {id}, 0, x'', x'');
                     INSERT INTO attachment (part_id, name, type, size) VALUES ({id}, 'a.pdf', 'application/pdf', 1);
                     INSERT INTO history (message_id, what, why) VALUES ({id}, 'sorted', 'test');"
                ))
                .unwrap();
        }
    }

    #[test]
    fn an_upgrade_can_rebuild_a_table_without_losing_mail() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        fill(&Store::open(dir.path(), &keys).unwrap());
        let rebuild =
            "CREATE TABLE new (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO new SELECT id, name FROM account;
            DROP TABLE account; ALTER TABLE new RENAME TO account;";
        let store = open(dir.path(), &keys, &[UPGRADES[0], rebuild]).unwrap();
        for table in TABLES {
            assert_eq!(count(&store, table), 2, "{table}");
        }
        // References work again after the upgrade, and an upgrade that leaves mail without its account is refused.
        store.db.execute("DELETE FROM account WHERE id = 1", []).unwrap();
        assert_eq!(count(&store, "message"), 1);
        drop(store);
        let result = open(dir.path(), &keys, &[UPGRADES[0], rebuild, "DELETE FROM account"]);
        assert!(matches!(result, Err(OpenError::Upgrade(_))));
        assert_eq!(
            count(&open(dir.path(), &keys, &[UPGRADES[0], rebuild]).unwrap(), "account"),
            1
        );
    }

    #[test]
    fn only_one_heron_at_a_time_uses_a_database() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::InUse)));
        drop(store);
        Store::open(dir.path(), &keys).unwrap();
    }

    #[test]
    fn a_leftover_copy_that_cannot_be_deleted_keeps_no_one_from_their_mail() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        // A folder cannot be deleted as a file.
        fs::create_dir_all(dir.path().join(COPY)).unwrap();
        Store::open(dir.path(), &keys).unwrap();
    }

    #[test]
    fn mail_can_be_in_a_folder_before_the_server_numbers_it() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        fill(&store);
        let add = |uid: Option<i64>| {
            let sql = "INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered) VALUES (1, 1, ?1, 1, 0, 0, 0, 0)";
            store.db.execute(sql, [uid])
        };
        assert!(add(None).is_ok() && add(None).is_ok() && add(Some(6)).is_ok());
        assert!(add(Some(6)).is_err());
    }

    #[test]
    fn removing_an_account_removes_its_mail_and_nothing_else() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        fill(&store);
        store.db.execute("DELETE FROM account WHERE id = 1", []).unwrap();
        for table in TABLES {
            assert_eq!(count(&store, table), 1, "{table}");
        }
    }

    #[test]
    fn two_accounts_cannot_be_mixed() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        fill(&store);
        for sql in [
            "UPDATE message SET conversation_id = 2 WHERE id = 1",
            "UPDATE message SET account_id = 2 WHERE id = 1",
            "UPDATE place SET folder_id = 2, server_uid = 6 WHERE message_id = 1",
            "UPDATE place SET message_id = 2 WHERE message_id = 1",
            "UPDATE message_label SET label_id = 2 WHERE message_id = 1",
            "UPDATE folder SET account_id = 2, path = 'other' WHERE id = 1",
        ] {
            let error = store.db.execute(sql, []).unwrap_err();
            assert!(error.to_string().contains("FOREIGN KEY"), "{sql}: {error}");
        }
    }

    #[test]
    fn deleting_one_thing_removes_only_what_depends_on_it() {
        for (table, also) in [
            ("folder", &["place"][..]),
            ("label", &["message_label"]),
            (
                "message",
                &["reference", "place", "message_label", "part", "attachment", "history"],
            ),
        ] {
            let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
            let store = Store::open(dir.path(), &keys).unwrap();
            fill(&store);
            assert!(store.db.execute("DELETE FROM conversation WHERE id = 1", []).is_err());
            store
                .db
                .execute(&format!("DELETE FROM {table} WHERE id = 1"), [])
                .unwrap();
            for other in TABLES {
                let left = if other == table || also.contains(&other) { 1 } else { 2 };
                assert_eq!(count(&store, other), left, "{other} after deleting a {table}");
            }
        }
    }
}
