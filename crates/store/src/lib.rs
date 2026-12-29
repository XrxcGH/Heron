//! Heron's encrypted database. Nothing here uses the network or the window.

mod keys;

// SQLCipher calls this crate by name, so it only has to be in the program.
use aws_lc_sqlcipher as _;
use rusqlite::{ffi, Connection, ErrorCode, OptionalExtension};
use std::{
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[cfg(windows)]
pub use keys::WindowsKeys;
pub use keys::{KeyError, KeyStore, MemoryKeys, Secret};

const FILE: &str = "heron.db";
/// A copy made before an upgrade.
const COPY: &str = "heron.db.before-upgrade";
const LOCK: &str = "heron.lock";
const KEY: &str = "Database key";

/// Each entry upgrades the database by one version. An entry never changes once a release has it.
const UPGRADES: &[&str] = &[include_str!("schema.sql")];

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("another copy of Heron is using the stored mail")]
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
    /// Held until the database is closed.
    _lock: File,
}

impl Store {
    /// Opens the database in `dir`, or makes one if there is none. A database that cannot be opened is left as it is.
    pub fn open(dir: &Path, keys: &dyn KeyStore) -> Result<Store, OpenError> {
        open(dir, keys, UPGRADES)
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
    let lock = File::create(dir.join(LOCK))?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => OpenError::InUse,
        TryLockError::Error(error) => error.into(),
    })?;
    let file = dir.join(FILE);
    // An empty file is what remains when Heron stops just after it makes one.
    let exists = match fs::metadata(&file) {
        Ok(about) => about.len() > 0,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    let key = match keys.get(KEY)? {
        Some(key) => key,
        None if exists => return Err(OpenError::KeyMissing),
        None => {
            // Stored before the database is made, so no database is ever without its key.
            let key = Secret::random()?;
            keys.set(KEY, &key)?;
            key
        }
    };

    let mut db = connect(&file, &key)?;
    let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? as usize;
    if version > upgrades.len() {
        return Err(OpenError::Newer);
    }
    if version < upgrades.len() {
        if version > 0 {
            db = copy(db, dir, &key)?;
        }
        if let Err(error) = upgrade(&mut db, version, upgrades) {
            drop(db);
            if version > 0 {
                put_back(dir)?;
            }
            return Err(OpenError::Upgrade(error));
        }
    }
    // The upgrade is one transaction, so a copy that is still here is no longer needed. If something holds it, the next start tries again.
    let _ = fs::remove_file(dir.join(COPY));
    Ok(Store { db, _lock: lock })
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

fn upgrade(db: &mut Connection, version: usize, upgrades: &[&str]) -> rusqlite::Result<()> {
    // Rebuilding a table drops the old one, which would delete every row that refers to it. This has no effect inside a transaction.
    db.execute_batch("PRAGMA foreign_keys = OFF")?;
    let change = db.transaction()?;
    for sql in &upgrades[version..] {
        change.execute_batch(sql)?;
    }
    change.pragma_update(None, "user_version", upgrades.len() as u32)?;
    let broken: i64 = change.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| row.get(0))?;
    if broken > 0 {
        let why = format!("{broken} rows refer to something that is gone");
        return Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some(why),
        ));
    }
    change.commit()?;
    db.execute_batch("PRAGMA foreign_keys = ON")
}

/// Copies the database beside itself. It is closed first, so everything is in the one file.
fn copy(db: Connection, dir: &Path, key: &Secret) -> Result<Connection, OpenError> {
    db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    db.close().map_err(|(_, error)| error)?;
    let part = dir.join(format!("{COPY}.part"));
    fs::copy(dir.join(FILE), &part)?;
    fs::OpenOptions::new().write(true).open(&part)?.sync_all()?;
    // Only a whole copy ever has this name.
    fs::rename(&part, dir.join(COPY))?;
    connect(&dir.join(FILE), key)
}

fn put_back(dir: &Path) -> io::Result<()> {
    // These belong to the failed upgrade, and would change the copy.
    for name in ["-wal", "-shm"].map(|end| PathBuf::from(format!("{FILE}{end}"))) {
        match fs::remove_file(dir.join(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    fs::rename(dir.join(COPY), dir.join(FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!(store.setting("made by").unwrap().as_deref(), Some("libtomcrypt"));
        let provider: String = store
            .db
            .query_row("PRAGMA cipher_provider", [], |row| row.get(0))
            .unwrap();
        assert_eq!(provider, "aws-lc");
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
    }

    #[test]
    fn an_upgrade_that_fails_leaves_the_old_database() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
        // The second step ends the transaction, so only the copy can bring the old database back.
        for bad in ["not SQL", "COMMIT; DELETE FROM setting; not SQL"] {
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
                     INSERT INTO reference VALUES ({id}, 'a@example.com');
                     INSERT INTO place (folder_id, server_uid, message_id, received, seen, flagged, answered) VALUES ({id}, 5, {id}, 0, 0, 0, 0);
                     INSERT INTO label (id, account_id, name) VALUES ({id}, {id}, 'Trip');
                     INSERT INTO message_label VALUES ({id}, {id}, 0);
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
            let sql = "INSERT INTO place (folder_id, server_uid, message_id, received, seen, flagged, answered) VALUES (1, ?1, 1, 0, 0, 0, 0)";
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
}
