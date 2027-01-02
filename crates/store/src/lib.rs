//! Heron's encrypted database. Nothing here uses the network or the window.

mod accounts;
mod files;
mod keys;
mod rows;
mod sync;

// SQLCipher calls this crate by name, so it only has to be in the program.
use aws_lc_sqlcipher as _;
use rusqlite::{
    config::DbConfig,
    ffi,
    hooks::{AuthAction, AuthContext, Authorization},
    Connection, ErrorCode, OpenFlags, OptionalExtension,
};
use std::{
    collections::HashMap,
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
};
use zeroize::Zeroizing;

pub use accounts::Account;
pub use files::{Arrived, MailError, OldAttachments, Place, ServerPlace};
#[cfg(windows)]
pub use keys::WindowsKeys;
pub use keys::{KeyError, KeyStore, MemoryKeys, Secret};
pub use rows::{AttachmentInfo, Conversation, Folder, Message, OtherFolder, Person, Row, Slice, View};
pub use sync::{Damaged, Flags, Refused, ServerFolder};

const FILE: &str = "heron.db";
/// A copy made before an upgrade, and used if the database is gone at the next start.
const COPY: &str = "heron.db.before-upgrade";
const LOCK: &str = "heron.lock";
const ASIDE: &str = "Damaged mail";
/// An empty file in a folder that does not hold all of its database yet.
const MOVING: &str = "heron.moving";
/// What that file is called when everything is there, until the person was told.
const UNTOLD: &str = "heron.untold";
/// An empty file beside a database that came back from its copy, until the person was told.
const OLDER: &str = "heron.older";
const KEY: &str = "Database key";
const TRIES: u32 = 10;
const PAUSE: Duration = Duration::from_millis(100);

/// Each entry upgrades the database by one version. An entry never changes once a release has it.
const UPGRADES: &[&str] = &[
    include_str!("schema.sql"),
    include_str!("sign-ins.sql"),
    include_str!("sync.sql"),
    include_str!("rows.sql"),
];

#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("another program is using the stored mail")]
    InUse,
    #[error("another program holds the stored mail, or Windows lets Heron only read it")]
    Held,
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

impl OpenError {
    /// Whether the disk failed to give what it holds, which can be a sign that it is failing.
    pub fn is_of_the_disk(&self) -> bool {
        use rusqlite::ffi::{SQLITE_IOERR_CORRUPTFS, SQLITE_IOERR_READ};
        // Windows calls these ERROR_CRC and ERROR_IO_DEVICE.
        const UNREADABLE: [i32; 2] = [23, 1117];
        match self {
            OpenError::Database(error) | OpenError::Upgrade(error) => error
                .sqlite_error()
                .is_some_and(|error| [SQLITE_IOERR_READ, SQLITE_IOERR_CORRUPTFS].contains(&error.extended_code.into())),
            OpenError::File(error) => error.raw_os_error().is_some_and(|code| UNREADABLE.contains(&code)),
            _ => false,
        }
    }
}

pub struct Store {
    db: Connection,
    /// The database.
    file: PathBuf,
    /// Holds a folder of encrypted attachments for each database.
    files: PathBuf,
    /// Every folder with a database that was set aside, until `aside_was_told`. The person may not know about them, because Heron can stop
    /// at any time.
    pub aside: Vec<PathBuf>,
    /// Copies from an upgrade in those folders that Heron can still read.
    pub copies: Vec<PathBuf>,
    /// The database was gone, and this is its copy from before an upgrade. Also until `aside_was_told`.
    pub older: bool,
    /// A commit failed, and it can still be in the log. Until the database is opened again, no file is a leftover.
    unsure: bool,
    /// Digests of the texts of messages that wait to be found again, by id. See `known`.
    texts: HashMap<i64, u64>,
    /// How many messages were read.
    #[cfg(test)]
    loads: std::cell::Cell<usize>,
    /// The files that say so at the next start.
    untold: Vec<PathBuf>,
    /// Held until the database is closed.
    _lock: File,
}

impl Store {
    /// Opens the database in `dir`, or makes one if there is none. A database that cannot be opened is left as it is.
    pub fn open(dir: &Path, keys: &dyn KeyStore) -> Result<Store, OpenError> {
        open(dir, keys, UPGRADES)
    }

    /// Closes the database and opens it again, which SQLCipher needs after it found a damaged page. The lock stays, so
    /// no other program gets in between. After an error, the store is of no use any more.
    pub fn reopen(&mut self, keys: &dyn KeyStore) -> Result<(), OpenError> {
        // Closed first. Nothing is ever stored in this stand-in.
        self.db = Connection::open_in_memory()?;
        let Some(key) = find_key(keys, true)? else {
            return Err(OpenError::KeyMissing);
        };
        self.db = connect(&self.file, &key)?;
        self.unsure = false;
        Ok(())
    }

    /// Whether this error, or an earlier one, means that a page is damaged. Call `reopen` then, because every later
    /// read fails. After `MailError::MessageDamaged`, call `mark_damaged` next. Any other damage is wide.
    pub fn is_damage(&self, error: &MailError) -> bool {
        let found = match error {
            MailError::MessageDamaged(_) => true,
            MailError::Database(error) => is_damage(error),
            _ => false,
        };
        found || files::intact(&self.db).is_err()
    }

    /// Moves a database that cannot be read, and its copy from an upgrade, into a folder of their own, so that the next `open` makes a
    /// new one. Returns that folder. Nothing is deleted, and the key stays. The database must be closed. After an error, everything is where
    /// it was, or the next `open` finishes the move. If the key is lost too, the next `open` needs `replace_lost_key` first.
    pub fn set_aside(dir: &Path) -> Result<PathBuf, OpenError> {
        let _lock = lock(dir)?;
        Ok(move_aside(dir, &rename)?)
    }

    /// Call this after the person was told about `aside`, `copies`, and `older`. After an error, the next start says it again.
    pub fn aside_was_told(&mut self) -> io::Result<()> {
        self.untold.iter().try_for_each(|file| patiently(|| remove(file)))?;
        self.untold.clear();
        self.aside.clear();
        self.copies.clear();
        self.older = false;
        Ok(())
    }

    /// Makes a new key if the old one is lost. Only for a person who chose to start again, because Heron can then no longer read mail that was
    /// set aside, even if the old key comes back. Refuses while a database is in place.
    pub fn replace_lost_key(dir: &Path, keys: &dyn KeyStore) -> Result<(), OpenError> {
        let _lock = lock(dir)?;
        finish_aside(dir, &rename)?;
        let mut in_place = false;
        for name in [FILE.to_string(), format!("{FILE}-wal"), COPY.to_string()] {
            in_place |= has_content(&dir.join(name))?;
        }
        match find_key(keys, true) {
            Err(OpenError::KeyMissing) if !in_place => Ok(keep_key(keys, &Secret::random()?)?),
            found => found.map(|_| ()),
        }
    }

    pub fn setting(&self, key: &str) -> rusqlite::Result<Option<String>> {
        let value = self
            .db
            .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| row.get(0))
            .optional()?;
        files::intact(&self.db)?;
        Ok(value)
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
    // Before anything looks at the database, which may be here without its log.
    finish_aside(dir, &rename)?;
    let file = dir.join(FILE);
    let mut exists = has_content(&file)?;
    if !exists && has_content(&dir.join(COPY))? {
        // Whatever is left of the lost database would change the copy. Its log can hold the newest mail.
        let log = format!("{FILE}-wal");
        if has_content(&dir.join(&log))? {
            let folder = new_folder(dir)?;
            // First, so that the person hears about the folder even if Heron stops here.
            mark(&folder.join(UNTOLD))?;
            rename(&dir.join(&log), &folder.join(&log))?;
        }
        remove(&dir.join(log))?;
        remove(&dir.join(format!("{FILE}-shm")))?;
        mark(&dir.join(OLDER))?;
        patiently(|| fs::rename(dir.join(COPY), &file))?;
        exists = true;
    }
    // The newest mail can be in the log alone, and a new database would destroy it. A first start never leaves this, because the database has
    // its first page before there is a log.
    if !exists && has_content(&dir.join(format!("{FILE}-wal")))? {
        return Err(OpenError::Unreadable);
    }
    let folders = aside_folders(dir)?;
    // Mail that was set aside needs the key too. A new one would replace it.
    let mut key = find_key(keys, exists || !folders.is_empty())?;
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
    if version == 0 {
        // The older one was set aside before anyone was told, and this one is new.
        remove(&dir.join(OLDER))?;
    }
    if version < upgrades.len() {
        if version > 0 {
            // A copy from an earlier try can be the only good one.
            check(&db)?;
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
    // The upgrade is one transaction, so a copy that is still here is needed only if the database is damaged.
    if has_content(&dir.join(COPY))? {
        check(&db)?;
    }
    // If something holds it, the next start tries again.
    let _ = fs::remove_file(dir.join(COPY));
    let (mut aside, mut copies, mut untold) = (vec![], vec![], vec![]);
    for folder in folders {
        if folder.join(UNTOLD).try_exists()? {
            untold.push(folder.join(UNTOLD));
            copies.extend(Some(folder.join(COPY)).filter(|copy| can_read(copy, &key)));
            aside.push(folder);
        }
    }
    let older = dir.join(OLDER).try_exists()?;
    if older {
        untold.push(dir.join(OLDER));
    }
    let store = Store {
        db,
        file,
        files: dir.join(files::FOLDER),
        aside,
        copies,
        older,
        unsure: false,
        texts: HashMap::new(),
        #[cfg(test)]
        loads: Default::default(),
        untold,
        _lock: lock,
    };
    // Windows can refuse for now. The next start tries again.
    let _ = store.find_strays().and_then(|()| store.forget_sign_ins(keys));
    Ok(store)
}

fn lock(dir: &Path) -> Result<File, OpenError> {
    let lock = File::create(dir.join(LOCK))?;
    lock.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => OpenError::InUse,
        TryLockError::Error(error) => error.into(),
    })?;
    Ok(lock)
}

type Rename<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    patiently(|| fs::rename(from, to))
}

/// Makes an empty file that is on the disk before anything else happens.
fn mark(file: &Path) -> io::Result<()> {
    patiently(|| File::create(file)?.sync_all())
}

/// Everything that is set aside, now and in `folder`. The order does not matter, because `open` finishes any part of it.
fn aside_files(dir: &Path, folder: &Path) -> [(PathBuf, PathBuf); 5] {
    [
        FILE.to_string(),
        format!("{FILE}-wal"),
        format!("{FILE}-shm"),
        COPY.to_string(),
        format!("{COPY}.part"),
    ]
    .map(|name| (dir.join(&name), folder.join(&name)))
}

/// Every folder with a database that was set aside, even if the person gave it a longer name.
fn aside_folders(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(ASIDE) && !entry.file_type()?.is_file() {
            folders.push(entry.path());
        }
    }
    folders.sort();
    Ok(folders)
}

/// Moves the files into the folder of an earlier try that is not finished, or into a new one.
fn move_aside(dir: &Path, rename: Rename) -> io::Result<PathBuf> {
    for folder in aside_folders(dir)? {
        if folder.join(MOVING).try_exists()? {
            return fill(dir, &folder, rename).map(|()| folder);
        }
    }
    let folder = new_folder(dir)?;
    // On the disk before anything moves, because `open` finishes only a folder that has it.
    mark(&folder.join(MOVING))?;
    fill(dir, &folder, rename).map(|()| folder)
}

/// Moves the files into the folder, and then marks it as finished. If a step fails, everything goes back.
fn fill(dir: &Path, folder: &Path, rename: Rename) -> io::Result<()> {
    let files = aside_files(dir, folder);
    let filled = left_to_move(&files).and_then(|left| {
        left.iter()
            .try_for_each(|(here, there)| rename(here, there))
            // Not a new name for the folder. Windows refuses that while another program has one of the files open.
            .and_then(|()| rename(&folder.join(MOVING), &folder.join(UNTOLD)))
            .inspect_err(|_| {
                // What cannot go back stays in the folder, and the next start moves the rest there too.
                for (here, there) in &files {
                    if there.exists() {
                        let _ = rename(there, here);
                    }
                }
            })
    });
    if filled.is_err() {
        let _ = remove_if_unused(dir, folder);
    }
    filled
}

fn left_to_move(files: &[(PathBuf, PathBuf)]) -> io::Result<Vec<&(PathBuf, PathBuf)>> {
    let mut left = Vec::new();
    for file in files {
        // A name that cannot be read is an error, and not a reason to leave the file.
        if file.0.try_exists()? {
            // Renaming would replace the other one.
            if file.1.try_exists()? {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            left.push(file);
        }
    }
    Ok(left)
}

/// Finishes what `set_aside` began before Heron stopped. If no file was moved yet, the database stays where it is.
fn finish_aside(dir: &Path, rename: Rename) -> io::Result<()> {
    for folder in aside_folders(dir)? {
        if folder.join(MOVING).try_exists()? && !remove_if_unused(dir, &folder)? {
            fill(dir, &folder, rename)?;
        }
    }
    Ok(())
}

/// Removes an unfinished folder, unless something was moved there. Returns whether it was unused.
fn remove_if_unused(dir: &Path, folder: &Path) -> io::Result<bool> {
    for (_, there) in aside_files(dir, folder) {
        if there.try_exists()? {
            return Ok(false);
        }
    }
    let _ = fs::remove_file(folder.join(MOVING));
    let _ = fs::remove_dir(folder);
    Ok(true)
}

/// The first free one of `Damaged mail 1`, `Damaged mail 2`, and so on. One without mail is free, because Heron can stop
/// just after it makes one, or fail to move anything there.
fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    for number in 1.. {
        let folder = dir.join(format!("{ASIDE} {number}"));
        match fs::create_dir(&folder) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let empty = |entry: io::Result<fs::DirEntry>| entry.is_ok_and(|entry| entry.file_name() == UNTOLD);
                if fs::read_dir(&folder).is_ok_and(|mut entries| entries.all(empty)) {
                    return Ok(folder);
                }
            }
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

/// SQLite opens a file that it cannot write for reading only, without a word, and then every change fails.
fn writable(file: &Path) -> Result<Connection, OpenError> {
    for tries_left in (0..=TRIES).rev() {
        let db = Connection::open(file)?;
        if !db.is_readonly("main")? {
            return Ok(db);
        }
        drop(db);
        if tries_left > 0 {
            sleep(PAUSE);
        }
    }
    Err(OpenError::Held)
}

fn connect(file: &Path, key: &Secret) -> Result<Connection, OpenError> {
    let db = writable(file)?;
    // With another key, closing would still move the log into the database, and delete the log.
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    unlock(&db, key)?;
    // The key is right, so closing may empty the log again.
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;")?;
    Ok(db)
}

fn unlock(db: &Connection, key: &Secret) -> Result<(), OpenError> {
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
        })
}

/// Reads the whole database. The error is damage when any of it is not as it was written.
fn check(db: &Connection) -> rusqlite::Result<()> {
    let found: String = db.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    files::intact(db)?;
    if found == "ok" {
        return Ok(());
    }
    let damaged = ffi::Error::new(ffi::SQLITE_CORRUPT);
    Err(rusqlite::Error::SqliteFailure(damaged, Some(found)))
}

/// Whether Heron can still read a copy that was set aside. Changes nothing, and makes no files beside it.
fn can_read(copy: &Path, key: &Secret) -> bool {
    let read = || -> Result<(), OpenError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let db = Connection::open_with_flags(unchanging(copy), flags)?;
        unlock(&db, key)?;
        Ok(check(&db)?)
    };
    has_content(copy).unwrap_or(false) && read().is_ok()
}

/// The address of a file for SQLite, with the promise that nothing changes it.
/// shortcut: a folder on a network share is not found, so its copy is not named. Add the server part when mail can be stored there.
fn unchanging(file: &Path) -> String {
    let path = file.to_string_lossy().replace('\\', "/");
    let mut address = String::from("file:///");
    for byte in path.trim_start_matches('/').bytes() {
        if byte.is_ascii_alphanumeric() || b"/:._-".contains(&byte) {
            address.push(byte.into());
        } else {
            address.push_str(&format!("%{byte:02X}"));
        }
    }
    address + "?immutable=1"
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
    // Not another Heron, which the lock keeps out.
    if blocked {
        return Err(OpenError::Held);
    }
    db.close().map_err(|(_, error)| error)?;
    let part = dir.join(format!("{COPY}.part"));
    // Not `fs::copy`, which would also copy that a file is read-only.
    let mut to = patiently(|| File::create(&part))?;
    let copied = File::open(dir.join(FILE))
        .and_then(|mut from| io::copy(&mut from, &mut to))
        .and_then(|_| to.sync_all());
    drop(to);
    // Only a whole copy ever has this name.
    copied
        .and_then(|()| patiently(|| fs::rename(&part, dir.join(COPY))))
        // Part of a copy is of no use, and takes room that the disk may not have.
        .inspect_err(|_| {
            let _ = fs::remove_file(&part);
        })?;
    connect(&dir.join(FILE), key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, panic, sync::Mutex};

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

    /// The upgrades of now, and then these.
    fn and(more: &[&'static str]) -> Vec<&'static str> {
        [UPGRADES, more].concat()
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
    fn another_key_leaves_a_log_as_it_is() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        // SQLite builds this index anew whenever it opens a log, so it is not part of what is stored.
        fs::remove_file(dir.path().join("heron.db-shm")).unwrap();
        let stored = || {
            let mut files = all_files(dir.path());
            files.retain(|(path, _)| !path.ends_with("heron.db-shm"));
            files
        };
        let before = stored();
        let other = MemoryKeys::default();
        other.set(KEY, &Secret::random().unwrap()).unwrap();
        assert!(matches!(Store::open(dir.path(), &other), Err(OpenError::Unreadable)));
        assert!(before == stored());
        assert_eq!(mode(dir.path(), &keys).as_deref(), Some("dark"));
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
            let folder = dir.path().join(format!("{ASIDE} 1"));
            // Said at every start until the person was told.
            for _ in 0..2 {
                let store = Store::open(dir.path(), &keys).unwrap();
                assert_eq!(store.setting("mode").unwrap().as_deref(), Some("dark"));
                assert!(store.older);
                assert_eq!((&store.aside, store.copies.len()), (&vec![folder.clone()], 0));
                assert_eq!(fs::read_to_string(folder.join("heron.db-wal")).unwrap(), "left over");
            }
            let mut store = Store::open(dir.path(), &keys).unwrap();
            store.aside_was_told().unwrap();
            assert!(!store.older && store.aside.is_empty());
            drop(store);
            let store = Store::open(dir.path(), &keys).unwrap();
            assert!(!store.older && store.aside.is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_log_that_is_held_gets_one_folder_however_often_heron_tries() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        drop(Store::open(dir.path(), &keys).unwrap());
        fs::rename(dir.path().join(FILE), dir.path().join(COPY)).unwrap();
        let log = dir.path().join("heron.db-wal");
        fs::write(&log, "left over").unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&log).unwrap();
        for _ in 0..2 {
            assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::File(_))));
        }
        drop(held);
        let folder = dir.path().join(format!("{ASIDE} 1"));
        let store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!((&store.aside, store.older), (&vec![folder.clone()], true));
        assert_eq!(aside_folders(dir.path()).unwrap(), [&*folder]);
        assert_eq!(fs::read_to_string(folder.join("heron.db-wal")).unwrap(), "left over");
    }

    #[test]
    fn a_new_database_is_not_called_older() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        drop(Store::open(dir.path(), &keys).unwrap());
        fs::rename(dir.path().join(FILE), dir.path().join(COPY)).unwrap();
        assert!(Store::open(dir.path(), &keys).unwrap().older);
        Store::set_aside(dir.path()).unwrap();
        for _ in 0..2 {
            assert!(!Store::open(dir.path(), &keys).unwrap().older);
        }
    }

    /// Changes one byte in the middle of every page but the first.
    fn damage(file: &Path) {
        let mut bytes = fs::read(file).unwrap();
        for place in (4096 + 2000..bytes.len()).step_by(4096) {
            bytes[place] ^= 1;
        }
        fs::write(file, bytes).unwrap();
    }

    #[test]
    fn a_good_copy_stays_while_the_database_is_damaged_and_is_named_when_it_is_set_aside() {
        // Before an upgrade, and after one.
        for steps in [&UPGRADES[..1], UPGRADES] {
            // With letters that an address cannot have as they are.
            let (outside, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
            let dir = outside.path().join("Ana's mail #1 100% é");
            let store = open(&dir, &keys, steps).unwrap();
            store.set_setting("long", &"x".repeat(100_000)).unwrap();
            drop(store);
            fs::copy(dir.join(FILE), dir.join(COPY)).unwrap();
            damage(&dir.join(FILE));
            let before = all_files(&dir);
            for _ in 0..2 {
                match Store::open(&dir, &keys) {
                    Err(OpenError::Database(error)) => assert!(is_damage(&error), "{error}"),
                    other => panic!("{:?}", other.err()),
                }
                for (path, bytes) in &before {
                    assert!(fs::read(path).unwrap() == *bytes, "{path:?}");
                }
            }
            let folder = Store::set_aside(&dir).unwrap();
            let names = all_files(&folder).len();
            let store = Store::open(&dir, &keys).unwrap();
            assert_eq!(
                (&store.aside, &store.copies),
                (&vec![folder.clone()], &vec![folder.join(COPY)])
            );
            assert_eq!(all_files(&folder).len(), names, "reading made a file");
            drop(store);
            damage(&folder.join(COPY));
            assert!(Store::open(&dir, &keys).unwrap().copies.is_empty());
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
            assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::Unreadable)));
            let others = [COPY, "heron.db.before-upgrade.part", "heron.db-wal", "heron.db-shm"];
            for more in others {
                fs::write(at(more), more).unwrap();
            }

            let aside = Store::set_aside(dir.path()).unwrap();
            assert_eq!(aside, at(&format!("{ASIDE} {number}")));
            assert!(fs::read(aside.join(FILE)).unwrap() == damaged);
            for more in others {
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

    /// A database whose newest change is only in its log, with everything else that can be beside it.
    fn with_a_log(keys: &MemoryKeys) -> tempfile::TempDir {
        let (from, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let store = Store::open(from.path(), keys).unwrap();
        store.set_setting("mode", "light").unwrap();
        store
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
        store.set_setting("mode", "dark").unwrap();
        // Copied while it is open, because closing it would empty the log.
        for (here, there) in aside_files(from.path(), dir.path()) {
            let name = here.file_name().unwrap();
            let bytes = fs::read(&here).unwrap_or(name.as_encoded_bytes().to_vec());
            fs::write(there, bytes).unwrap();
        }
        dir
    }

    fn mode(dir: &Path, keys: &dyn KeyStore) -> Option<String> {
        Store::open(dir, keys).unwrap().setting("mode").unwrap()
    }

    /// The first folder, as Heron leaves it when it stops before it moves the files.
    fn unfinished(dir: &Path) -> PathBuf {
        let folder = dir.join(format!("{ASIDE} 1"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join(MOVING), "").unwrap();
        folder
    }

    /// The same, when it stops after it moved the log.
    fn without_its_log(keys: &MemoryKeys) -> (tempfile::TempDir, PathBuf) {
        let dir = with_a_log(keys);
        let folder = unfinished(dir.path());
        fs::rename(dir.path().join("heron.db-wal"), folder.join("heron.db-wal")).unwrap();
        (dir, folder)
    }

    /// Makes a link to itself, which leads nowhere.
    fn link_to_itself(path: &Path) {
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .args([path, path])
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(path, path).unwrap();
        assert!(path.try_exists().is_err());
    }

    /// Starts Heron after a stop. The database and its log must be together, in place or set aside. Returns whether they were set aside.
    fn start_after_a_stop(dir: &Path, keys: &MemoryKeys, before: &[(PathBuf, Vec<u8>)], when: &str) -> bool {
        let store = Store::open(dir, keys).unwrap();
        let (found, told) = (store.setting("mode").unwrap(), store.aside.clone());
        drop(store);
        let aside = dir.join(format!("{ASIDE} 1"));
        assert!(!aside.join(MOVING).exists(), "{when}");
        assert!(!dir.join(format!("{ASIDE} 2")).exists(), "{when}");
        if !aside.exists() {
            assert_eq!(found.as_deref(), Some("dark"), "{when}");
            return false;
        }
        assert_eq!(found, None, "{when}");
        assert_eq!(told, [&*aside], "{when}");
        assert_eq!(all_files(&aside).len(), before.len() + 1, "{when}");
        for (path, bytes) in before {
            let name = path.file_name().unwrap();
            assert!(fs::read(aside.join(name)).unwrap() == *bytes, "{name:?} {when}");
        }
        assert_eq!(mode(&aside, keys).as_deref(), Some("dark"), "{when}");
        true
    }

    #[test]
    fn a_stop_at_any_step_keeps_the_database_and_its_log_together() {
        let keys = MemoryKeys::default();
        // Without a failure there are six steps. With one, there are up to five more that move everything back.
        for fails in [None, Some(0), Some(1), Some(2), Some(3), Some(4), Some(5)] {
            for stops in 0.. {
                let dir = with_a_log(&keys);
                let before = all_files(dir.path());
                let step = Cell::new(0);
                let rename = |from: &Path, to: &Path| {
                    let now = step.replace(step.get() + 1);
                    if now == stops {
                        // Stops here, and nothing after it runs.
                        panic::resume_unwind(Box::new("stopped"));
                    }
                    if Some(now) == fails {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    fs::rename(from, to)
                };
                let result = panic::catch_unwind(panic::AssertUnwindSafe(|| move_aside(dir.path(), &rename)));
                let when = format!("when step {fails:?} fails and Heron stops before step {stops}");
                let stopped = result.is_err();
                if let Ok(result) = result {
                    assert_eq!(result.is_err(), fails.is_some(), "{when}");
                    assert_eq!(stops, fails.map_or(6, |fails| 2 * fails + 1), "{when}");
                }
                let aside = start_after_a_stop(dir.path(), &keys, &before, &when);
                if !stopped {
                    assert_eq!(aside, fails.is_none(), "{when}");
                    break;
                }
            }
        }
    }

    #[test]
    fn a_start_finishes_every_part_of_a_database_that_was_being_set_aside() {
        let keys = MemoryKeys::default();
        for moved in 0..1 << 5 {
            let dir = with_a_log(&keys);
            let before = all_files(dir.path());
            let folder = unfinished(dir.path());
            for (number, (here, there)) in aside_files(dir.path(), &folder).iter().enumerate() {
                if moved & (1 << number) != 0 {
                    fs::rename(here, there).unwrap();
                }
            }
            let aside = start_after_a_stop(dir.path(), &keys, &before, &format!("with {moved:05b} moved"));
            assert_eq!(aside, moved != 0, "{moved:05b}");
        }
    }

    #[test]
    fn a_stop_before_anything_moves_changes_nothing() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        // Between making the folder and marking it, which is also how the way back can leave it.
        let folder = dir.path().join(format!("{ASIDE} 1"));
        fs::create_dir(&folder).unwrap();
        let store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!(store.setting("mode").unwrap().as_deref(), Some("dark"));
        assert!(store.aside.is_empty());
        drop(store);
        assert_eq!(Store::set_aside(dir.path()).unwrap(), folder);
    }

    #[test]
    fn a_start_says_where_a_database_is_until_the_person_was_told() {
        let keys = MemoryKeys::default();
        let (dir, folder) = without_its_log(&keys);
        let open = || Store::open(dir.path(), &keys);
        struct Broken;
        impl KeyStore for Broken {
            fn get(&self, _: &str) -> Result<Option<Secret>, KeyError> {
                Err(KeyError::Unavailable)
            }
            fn set(&self, _: &str, _: &Secret) -> Result<(), KeyError> {
                Err(KeyError::Unavailable)
            }
            fn delete(&self, _: &str) -> Result<(), KeyError> {
                Err(KeyError::Unavailable)
            }
        }
        // This start moves the rest, and then fails.
        assert!(matches!(Store::open(dir.path(), &Broken), Err(OpenError::Key(_))));
        assert!(folder.join(FILE).exists());
        assert_eq!(open().unwrap().aside, [&*folder]);
        // Set aside again before anyone was told about the first one.
        let second = Store::set_aside(dir.path()).unwrap();
        let mut store = open().unwrap();
        assert_eq!(store.aside, [folder, second]);
        store.aside_was_told().unwrap();
        drop(store);
        assert!(open().unwrap().aside.is_empty());
    }

    #[test]
    fn the_key_of_mail_that_was_set_aside_is_never_replaced() {
        for (finished, misses) in [(false, 1), (false, 3), (true, 1), (true, 3), (true, TRIES + 1)] {
            let keys = Forgetful::new(0, 0);
            let (dir, folder) = without_its_log(&keys.inside);
            if finished {
                Store::set_aside(dir.path()).unwrap();
            }
            let key = keys.inside.get(KEY).unwrap();
            *keys.misses.lock().unwrap() = misses;
            let result = Store::open(dir.path(), &keys);
            if misses > TRIES {
                assert!(matches!(result, Err(OpenError::KeyMissing)));
            } else {
                assert_eq!(result.unwrap().aside, [&*folder]);
            }
            assert!(keys.inside.get(KEY).unwrap() == key, "{finished} {misses}");
            assert_eq!(mode(&folder, &keys).as_deref(), Some("dark"));
        }
    }

    #[test]
    fn a_lost_key_is_replaced_only_when_asked_and_when_nothing_needs_it() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let key = keys.get(KEY).unwrap();
        Store::replace_lost_key(dir.path(), &keys).unwrap();
        assert!(keys.get(KEY).unwrap() == key, "it was not lost");

        keys.delete(KEY).unwrap();
        for only in [FILE, COPY] {
            let one = tempfile::tempdir().unwrap();
            fs::copy(dir.path().join(only), one.path().join(only)).unwrap();
            let result = Store::replace_lost_key(one.path(), &keys);
            assert!(matches!(result, Err(OpenError::KeyMissing)), "{only}");
        }
        Store::set_aside(dir.path()).unwrap();
        assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::KeyMissing)));
        assert_eq!(keys.get(KEY).unwrap(), None);
        Store::replace_lost_key(dir.path(), &keys).unwrap();
        assert_eq!(mode(dir.path(), &keys), None);

        // A database that is only partly set aside is not in place.
        let (dir, folder) = without_its_log(&keys);
        keys.delete(KEY).unwrap();
        Store::replace_lost_key(dir.path(), &keys).unwrap();
        assert!(folder.join(FILE).exists());
    }

    #[test]
    fn a_failed_try_to_set_a_database_aside_changes_nothing() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let before = all_files(dir.path());
        for fails in 0..6 {
            let step = Cell::new(0);
            let rename = |from: &Path, to: &Path| match step.replace(step.get() + 1) {
                now if now == fails => Err(io::ErrorKind::PermissionDenied.into()),
                _ => fs::rename(from, to),
            };
            let error = move_aside(dir.path(), &rename).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            // This also fails if a folder is left.
            assert!(before == all_files(dir.path()), "{fails}");
        }
        let aside = Store::set_aside(dir.path()).unwrap();
        assert_eq!(aside, dir.path().join(format!("{ASIDE} 1")));
        assert_eq!(all_files(&aside).len(), before.len() + 1);
    }

    #[test]
    fn a_failed_try_moves_back_everything_it_can() {
        let keys = MemoryKeys::default();
        // The log is there from an earlier try. Now nothing can be finished, and the database cannot go back.
        let (dir, folder) = without_its_log(&keys);
        let rename = |from: &Path, to: &Path| {
            if from == folder.join(MOVING) || from == folder.join(FILE) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            fs::rename(from, to)
        };
        move_aside(dir.path(), &rename).unwrap_err();
        for (here, there) in aside_files(dir.path(), &folder) {
            assert_eq!(here.exists(), !here.ends_with(FILE), "{here:?}");
            assert_eq!(there.exists(), here.ends_with(FILE), "{there:?}");
        }
        assert!(folder.join(MOVING).exists());
    }

    #[test]
    fn only_a_folder_that_can_be_made_or_is_empty_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let at = |number| dir.path().join(format!("{ASIDE} {number}"));
        assert_eq!(
            new_folder(&dir.path().join("gone")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        fs::create_dir(at(1)).unwrap();
        fs::write(at(1).join("mail"), "").unwrap();
        fs::write(at(2), "a file").unwrap();
        link_to_itself(&at(3));
        assert_eq!(new_folder(dir.path()).unwrap(), at(4));
        assert_eq!(aside_folders(dir.path()).unwrap(), [at(1), at(3), at(4)]);
    }

    #[test]
    fn a_second_try_uses_the_same_folder() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let before = all_files(dir.path());
        let step = Cell::new(0);
        // From the third step on, nothing can be moved, not even back.
        let rename = |from: &Path, to: &Path| match step.replace(step.get() + 1) {
            0..2 => fs::rename(from, to),
            _ => Err(io::ErrorKind::PermissionDenied.into()),
        };
        move_aside(dir.path(), &rename).unwrap_err();
        assert!(dir.path().join(format!("{ASIDE} 1")).join(MOVING).exists());
        Store::set_aside(dir.path()).unwrap();
        assert!(start_after_a_stop(dir.path(), &keys, &before, "after a second try"));
    }

    #[test]
    fn setting_aside_never_replaces_a_file() {
        let keys = MemoryKeys::default();
        for name in ["heron.db", "heron.db-wal", COPY] {
            let dir = with_a_log(&keys);
            let (before, folder) = (all_files(dir.path()), unfinished(dir.path()));
            fs::write(folder.join(name), "another").unwrap();
            for _ in 0..2 {
                assert!(matches!(Store::set_aside(dir.path()), Err(OpenError::File(_))));
                assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::File(_))));
            }
            assert_eq!(fs::read(folder.join(name)).unwrap(), b"another");
            assert_eq!(all_files(&folder).len(), 2);
            fs::remove_dir_all(&folder).unwrap();
            assert!(before == all_files(dir.path()), "{name}");
        }
    }

    #[test]
    fn a_start_finishes_nothing_while_another_heron_runs() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let _store = Store::open(dir.path(), &keys).unwrap();
        let folder = unfinished(dir.path());
        fs::write(folder.join(COPY), "copy").unwrap();
        assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::InUse)));
        assert!(matches!(
            Store::replace_lost_key(dir.path(), &keys),
            Err(OpenError::InUse)
        ));
        assert!(folder.join(MOVING).exists());
    }

    #[test]
    fn a_file_whose_name_cannot_be_read_is_not_left_behind() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let log = dir.path().join("heron.db-wal");
        fs::remove_file(&log).unwrap();
        link_to_itself(&log);
        assert!(matches!(Store::set_aside(dir.path()), Err(OpenError::File(_))));
        assert!(dir.path().join(FILE).exists());
        assert!(!dir.path().join(format!("{ASIDE} 1")).exists());
    }

    #[test]
    fn a_name_that_cannot_be_read_in_an_unfinished_folder_is_an_error() {
        let keys = MemoryKeys::default();
        for name in ["heron.db-wal", MOVING] {
            let (dir, folder) = without_its_log(&keys);
            // Alone in the folder, so nothing else says that it is in use.
            fs::remove_file(folder.join(name)).unwrap();
            link_to_itself(&folder.join(name));
            for _ in 0..2 {
                assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::File(_))));
                assert!(dir.path().join(FILE).exists());
                assert!(!dir.path().join("heron.db-wal").exists());
            }
        }
    }

    #[test]
    fn a_log_that_cannot_be_read_is_not_replaced() {
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let log = unfinished(dir.path()).join("heron.db-wal");
        link_to_itself(&log);
        let step = Cell::new(0);
        let rename = |from: &Path, to: &Path| {
            step.set(step.get() + 1);
            fs::rename(from, to)
        };
        move_aside(dir.path(), &rename).unwrap_err();
        assert_eq!(step.get(), 0);
        assert!(log.symlink_metadata().is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn a_program_that_shares_a_file_does_not_stop_setting_aside() {
        use std::os::windows::fs::OpenOptionsExt;
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let before = all_files(dir.path());
        // Read, write, and delete, as some backup programs do.
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(7)
            .open(dir.path().join(FILE))
            .unwrap();
        Store::set_aside(dir.path()).unwrap();
        assert!(start_after_a_stop(dir.path(), &keys, &before, "while a file is shared"));
    }

    #[cfg(windows)]
    #[test]
    fn setting_aside_waits_for_a_moment_when_a_file_is_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let keys = MemoryKeys::default();
        let dir = with_a_log(&keys);
        let before = all_files(dir.path());
        let hold = || {
            let mut how = fs::OpenOptions::new();
            how.read(true)
                .share_mode(0)
                .open(dir.path().join("heron.db-shm"))
                .unwrap()
        };
        let held = hold();
        assert!(matches!(Store::set_aside(dir.path()), Err(OpenError::File(_))));
        drop(held);
        assert!(before == all_files(dir.path()));
        let held = hold();
        let release = std::thread::spawn(move || {
            sleep(PAUSE);
            drop(held);
        });
        let aside = Store::set_aside(dir.path()).unwrap();
        release.join().unwrap();
        assert_eq!(aside, dir.path().join(format!("{ASIDE} 1")));
    }

    #[test]
    fn a_disk_that_cannot_be_read_is_told_apart() {
        let sqlite = |code| OpenError::Database(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None));
        let file = |code| OpenError::File(io::Error::from_raw_os_error(code));
        for (error, expected) in [
            (sqlite(266), true),
            (sqlite(8458), true),
            (sqlite(778), false),
            (sqlite(13), false),
            (file(23), true),
            (file(1117), true),
            (file(112), false),
            (OpenError::InUse, false),
        ] {
            assert_eq!(error.is_of_the_disk(), expected, "{error:?}");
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
        damage(&dir.path().join(FILE));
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
            &and(&["CREATE TABLE added (a)", "INSERT INTO added VALUES (1)"]),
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
            &and(&["CREATE TABLE added (a)", "INSERT INTO added VALUES (1)"]),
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
        let (file, steps) = (dir.path().join(FILE), and(&["CREATE TABLE added (a)"]));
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

    #[test]
    fn a_read_only_database_is_not_opened() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys).unwrap();
        let file = dir.path().join(FILE);
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();
        assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::Held)));
        fs::set_permissions(&file, writable).unwrap();
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_database_that_another_program_lets_heron_only_read_is_not_opened() {
        use std::os::windows::fs::OpenOptionsExt;
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys).unwrap();
        // Shares reading only.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.path().join(FILE))
            .unwrap();
        assert!(matches!(Store::open(dir.path(), &keys), Err(OpenError::Held)));
        drop(held);
        Store::open(dir.path(), &keys)
            .unwrap()
            .set_setting("mode", "dark")
            .unwrap();
    }

    #[test]
    fn a_log_without_its_database_is_not_replaced() {
        let keys = MemoryKeys::default();
        for empty in [false, true] {
            let dir = with_a_log(&keys);
            fs::remove_file(dir.path().join(FILE)).unwrap();
            fs::remove_file(dir.path().join(COPY)).unwrap();
            if empty {
                fs::write(dir.path().join(FILE), "").unwrap();
            }
            let before = all_files(dir.path());
            let none = MemoryKeys::default();
            for keys in [&keys, &none] {
                assert!(matches!(Store::open(dir.path(), keys), Err(OpenError::Unreadable)));
                assert!(before == all_files(dir.path()), "{empty}");
            }
            let result = Store::replace_lost_key(dir.path(), &none);
            assert!(matches!(result, Err(OpenError::KeyMissing)), "{empty}");
            assert_eq!(none.get(KEY).unwrap(), None);
        }
    }

    #[test]
    fn a_copy_that_cannot_be_finished_is_removed() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        Store::open(dir.path(), &keys).unwrap();
        // The finished copy cannot take the name of a folder.
        fs::create_dir(dir.path().join(COPY)).unwrap();
        let result = open(dir.path(), &keys, &and(&["CREATE TABLE added (a)"]));
        assert!(matches!(result, Err(OpenError::File(_))));
        assert!(!dir.path().join(format!("{COPY}.part")).exists());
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
        open(dir.path(), &keys, &and(&["CREATE TABLE added (a)"])).unwrap();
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
        let result = open(dir.path(), &keys, &and(&["DELETE FROM setting"]));
        assert!(matches!(result, Err(OpenError::Held)));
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
            let result = open(dir.path(), &keys, &and(&["CREATE TABLE added (a)", bad]));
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
        let store = open(dir.path(), &keys, &and(&[rebuild])).unwrap();
        for table in TABLES {
            assert_eq!(count(&store, table), 2, "{table}");
        }
        // References work again after the upgrade, and an upgrade that leaves mail without its account is refused.
        store.db.execute("DELETE FROM account WHERE id = 1", []).unwrap();
        assert_eq!(count(&store, "message"), 1);
        drop(store);
        let result = open(dir.path(), &keys, &and(&[rebuild, "DELETE FROM account"]));
        assert!(matches!(result, Err(OpenError::Upgrade(_))));
        assert_eq!(count(&open(dir.path(), &keys, &and(&[rebuild])).unwrap(), "account"), 1);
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
