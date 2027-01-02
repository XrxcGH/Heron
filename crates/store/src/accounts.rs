//! The list of accounts. Their passwords and tokens are never in the database.

use crate::{
    files::{delete_message, intact},
    sync::{forget_server, listed_once},
    KeyStore, MailError, Secret, Store,
};
use rusqlite::{params, OptionalExtension};
use std::{
    fs::{self, File},
    io::{self, Write},
};

/// Beside the database, the names of all sign-ins that it or an earlier one stored. They are not secrets.
const NAMES: &str = "heron.sign-ins";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The row, which is what sync uses.
    pub id: i64,
    /// Never changes, and is never used again.
    pub uid: String,
    pub name: String,
    pub address: String,
    /// `gmail`, `imap`, or `local`.
    pub kind: String,
    /// JSON that only the app reads.
    pub servers: String,
    /// What Windows calls its password or token.
    pub sign_in: Option<String>,
    /// The person removed it, and some of its mail can be gone.
    pub removing: bool,
    /// When sync last succeeded, in seconds since 1970 in UTC.
    pub last_sync: Option<i64>,
    /// The code that `set_problem` got.
    pub problem: Option<String>,
}

/// The sign-in of an account is no longer in use.
const STRAY: &str = "INSERT INTO stray_sign_in SELECT sign_in FROM account WHERE uid = ?1 AND sign_in IS NOT NULL";

impl Store {
    /// In the order in which the person sees them.
    pub fn accounts(&self) -> Result<Vec<Account>, MailError> {
        let accounts = self
            .db
            .prepare(
                "SELECT uid, name, address, kind, servers, sign_in, removing, id, last_sync, problem FROM account
                 ORDER BY position, id",
            )?
            .query_map([], |row| {
                Ok(Account {
                    uid: row.get(0)?,
                    name: row.get(1)?,
                    address: row.get(2)?,
                    kind: row.get(3)?,
                    servers: row.get(4)?,
                    sign_in: row.get(5)?,
                    removing: row.get(6)?,
                    id: row.get(7)?,
                    last_sync: row.get(8)?,
                    problem: row.get(9)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        Ok(accounts)
    }

    /// Adds an account after the others, with its sign-in in Windows. After an error there is no account.
    pub fn add_account(
        &mut self,
        name: &str,
        address: &str,
        kind: &str,
        servers: &str,
        keys: &dyn KeyStore,
        secret: &Secret,
    ) -> Result<(), MailError> {
        let same = "SELECT EXISTS (SELECT 1 FROM account WHERE address = ?1 COLLATE NOCASE)";
        if self.db.query_row(same, [address], |row| row.get(0))? {
            return Err(MailError::Taken);
        }
        let sign_in = self.keep_sign_in(keys, secret)?;
        let work = self.db.transaction()?;
        work.execute(
            "INSERT INTO account (position, name, address, kind, servers, sign_in)
             SELECT coalesce(max(position), 0) + 1, ?1, ?2, ?3, ?4, ?5 FROM account",
            params![name, address, kind, servers, sign_in],
        )?;
        work.execute("DELETE FROM stray_sign_in WHERE name = ?1", [&sign_in])?;
        Ok(work.commit()?)
    }

    pub fn rename_account(&mut self, uid: &str, name: &str) -> Result<(), MailError> {
        let sql = "UPDATE account SET name = ?2, changed = unixepoch() WHERE uid = ?1";
        found(self.db.execute(sql, [uid, name])?)
    }

    /// Changes how an account signs in. After an error, and also when Heron stops at any point, the account has either its old servers with
    /// its old sign-in, or the new ones with the new one. A mix would send a password to the wrong server.
    ///
    /// `moved` says that the mail is now read from another server, or under another name. Then, and when `kind` changes,
    /// no number or label of the old one counts, and the next sync finds the messages again as after a renumbering.
    #[allow(clippy::too_many_arguments)]
    pub fn change_account(
        &mut self,
        uid: &str,
        name: &str,
        kind: &str,
        servers: &str,
        moved: bool,
        keys: &dyn KeyStore,
        secret: &Secret,
    ) -> Result<(), MailError> {
        let sign_in = self.keep_sign_in(keys, secret)?;
        let work = self.db.transaction()?;
        let sql = "SELECT id, kind FROM account WHERE uid = ?1";
        let old = work.query_row(sql, [uid], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)));
        let (account, old_kind) = old.optional()?.ok_or(MailError::Unknown)?;
        work.execute(STRAY, [uid])?;
        let sql =
            "UPDATE account SET name = ?2, kind = ?3, servers = ?4, sign_in = ?5, problem = NULL, changed = unixepoch()
             WHERE uid = ?1";
        found(work.execute(sql, params![uid, name, kind, servers, sign_in])?)?;
        work.execute("DELETE FROM stray_sign_in WHERE name = ?1", [&sign_in])?;
        if moved || old_kind != kind {
            forget_server(&work, account)?;
        }
        intact(&work)?;
        work.commit()?;
        // The change is done. If Windows keeps the old one for now, the next start deletes it.
        let _ = self.forget_sign_ins(keys);
        Ok(())
    }

    /// Stores a secret in Windows under a new name. The database has the name first, so a secret that no account gets is found again.
    fn keep_sign_in(&self, keys: &dyn KeyStore, secret: &Secret) -> Result<String, MailError> {
        let sql = "INSERT INTO stray_sign_in VALUES ('Sign-in ' || lower(hex(randomblob(16)))) RETURNING name";
        // Not `query_row`, which does not see that the row could not be stored.
        let name: String = self.db.query_one(sql, [], |row| row.get(0))?;
        // Before Windows has it, so that no sign-in is ever missing from the list.
        let mut names = File::options()
            .create(true)
            .append(true)
            .open(self.file.with_file_name(NAMES))?;
        writeln!(names, "{name}")?;
        keys.set(&name, secret)?;
        Ok(name)
    }

    /// Marks the sign-ins that an earlier database stored and this one does not use, such as after the person started
    /// again. A database that was set aside is read without them, and one that is put back asks to sign in again.
    // shortcut: the list keeps every name ever stored, and each is deleted again at each start. Rewrite it when people
    // change their sign-ins often enough for that to show.
    pub(crate) fn find_strays(&self) -> Result<(), MailError> {
        let names = match fs::read_to_string(self.file.with_file_name(NAMES)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            names => names?,
        };
        // Only sign-ins, so that a changed list cannot name the database key or the Google client file.
        for name in names.lines().filter(|name| name.starts_with("Sign-in ")) {
            let sql = "INSERT OR IGNORE INTO stray_sign_in
                SELECT ?1 WHERE NOT EXISTS (SELECT 1 FROM account WHERE sign_in = ?1)";
            self.db.execute(sql, [name])?;
        }
        Ok(intact(&self.db)?)
    }

    /// Deletes the sign-ins that no account uses.
    pub(crate) fn forget_sign_ins(&self, keys: &dyn KeyStore) -> Result<(), MailError> {
        let names: Vec<String> = self
            .db
            .prepare("SELECT name FROM stray_sign_in")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for name in names {
            keys.delete(&name)?;
            self.db.execute("DELETE FROM stray_sign_in WHERE name = ?1", [name])?;
        }
        Ok(())
    }

    pub fn count_messages(&self, uid: &str) -> Result<usize, MailError> {
        let sql = "SELECT count(*) FROM message WHERE account_id = (SELECT id FROM account WHERE uid = ?1)";
        let count: i64 = self.db.query_row(sql, [uid], |row| row.get(0))?;
        Ok(count as usize)
    }

    /// Call this before `remove_messages`, so that a removal that stops halfway can be seen.
    pub fn begin_removing(&mut self, uid: &str) -> Result<(), MailError> {
        found(
            self.db
                .execute("UPDATE account SET removing = 1 WHERE uid = ?1", [uid])?,
        )
    }

    /// Deletes up to `most` messages of an account, with their attachments. Returns how many, which is 0 when none are left.
    pub fn remove_messages(&mut self, uid: &str, most: usize) -> Result<usize, MailError> {
        let work = self.db.transaction()?;
        let ids: Vec<i64> = work
            .prepare("SELECT id FROM message WHERE account_id = (SELECT id FROM account WHERE uid = ?1) LIMIT ?2")?
            .query_map(params![uid, most as i64], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut files: Vec<String> = vec![];
        listed_once(&work, || {
            ids.iter().try_for_each(|&id| delete_message(&work, id, &mut files))
        })?;
        intact(&work)?;
        work.commit()?;
        self.delete_files(files)?;
        Ok(ids.len())
    }

    /// Deletes an account and everything that is left of it. Call `remove_messages` first until none are left, or their files stay.
    pub fn remove_account(&mut self, uid: &str, keys: &dyn KeyStore) -> Result<(), MailError> {
        let work = self.db.transaction()?;
        work.execute(STRAY, [uid])?;
        found(work.execute("DELETE FROM account WHERE uid = ?1", [uid])?)?;
        work.commit()?;
        // The account is gone. If Windows keeps the sign-in for now, the next start deletes it.
        let _ = self.forget_sign_ins(keys);
        Ok(())
    }
}

fn found(rows: usize) -> Result<(), MailError> {
    if rows == 0 {
        return Err(MailError::Unknown);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arrived, KeyError, MemoryKeys, Place};
    use heron_core::parse;
    use std::{collections::BTreeMap, fs, sync::Mutex};

    /// Windows, which can refuse to store or to delete a sign-in.
    #[derive(Default)]
    struct Keys {
        kept: Mutex<BTreeMap<String, Secret>>,
        no_set: bool,
        no_delete: bool,
    }

    impl KeyStore for Keys {
        fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
            Ok(self.kept.lock().unwrap().get(name).cloned())
        }
        fn set(&self, name: &str, value: &Secret) -> Result<(), KeyError> {
            if self.no_set && name.starts_with("Sign-in ") {
                return Err(KeyError::Unavailable);
            }
            self.kept.lock().unwrap().insert(name.into(), value.clone());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), KeyError> {
            if self.no_delete {
                return Err(KeyError::Unavailable);
            }
            self.kept.lock().unwrap().remove(name);
            Ok(())
        }
    }

    impl Keys {
        /// Every sign-in that Windows has.
        fn sign_ins(&self) -> Vec<String> {
            let kept = self.kept.lock().unwrap();
            let sign_ins = kept.iter().filter(|(name, _)| name.starts_with("Sign-in "));
            sign_ins
                .map(|(_, secret)| String::from_utf8(secret.bytes().to_vec()).unwrap())
                .collect()
        }
    }

    fn secret(text: &str) -> Secret {
        Secret::new(text.into())
    }

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemoryKeys::default()).unwrap();
        (dir, store)
    }

    /// With an address made from the name.
    fn add(store: &mut Store, name: &str) -> String {
        let address = format!("{name}@example.com");
        store
            .add_account(name, &address, "imap", "{}", &MemoryKeys::default(), &secret("made-up"))
            .unwrap();
        store.accounts().unwrap().pop().unwrap().uid
    }

    /// Three messages with an attachment each, the last two in one conversation.
    fn fill(store: &mut Store, uid: &str) {
        let account = "SELECT id FROM account WHERE uid = ?1";
        let account: i64 = store.db.query_row(account, [uid], |row| row.get(0)).unwrap();
        let folder = "INSERT INTO folder (account_id, path) VALUES (?1, 'INBOX') RETURNING id";
        let folder = store.db.query_row(folder, [account], |row| row.get(0)).unwrap();
        for (server_uid, more) in [(1, ""), (2, ""), (3, "In-Reply-To: <2@x>\r\n")] {
            let raw =
                format!("Message-ID: <{server_uid}@x>\r\n{more}Content-Type: application/pdf; name=a.pdf\r\n\r\nPDF");
            let place = Place {
                folder,
                server_uid: Some(server_uid),
                seen: false,
                flagged: false,
                answered: false,
            };
            let arrived = Arrived {
                account,
                received: 0,
                gmail: None,
                uid_validity: None,
                place,
            };
            store.add_message(&parse(raw.as_bytes()), arrived, &[]).unwrap();
        }
    }

    fn files(store: &Store) -> usize {
        fs::read_dir(store.folder().unwrap()).unwrap().count()
    }

    fn rows(store: &Store, table: &str) -> i64 {
        let sql = format!("SELECT count(*) FROM {table}");
        store.db.query_row(&sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn accounts_keep_their_order_and_change_alone() {
        let (_dir, mut store) = store();
        let (first, second) = (add(&mut store, "Studio"), add(&mut store, "Home"));
        assert_ne!(first, second);
        store.rename_account(&first, "Work").unwrap();
        let keys = MemoryKeys::default();
        store
            .change_account(&second, "House", "gmail", r#"{"a":1}"#, false, &keys, &secret("newer"))
            .unwrap();
        let accounts = store.accounts().unwrap();
        let seen: Vec<_> = accounts
            .iter()
            .map(|one| [&one.uid, &one.name, &one.address, &one.kind, &one.servers].map(String::as_str))
            .collect();
        let both = [
            [first.as_str(), "Work", "Studio@example.com", "imap", "{}"],
            [second.as_str(), "House", "Home@example.com", "gmail", r#"{"a":1}"#],
        ];
        assert_eq!(seen, both);
        assert!(matches!(store.rename_account("x", "Work"), Err(MailError::Unknown)));
        let gone = store.change_account("x", "Work", "imap", "{}", false, &keys, &secret("newer"));
        assert!(matches!(gone, Err(MailError::Unknown)));
    }

    #[test]
    fn an_address_has_one_account() {
        let (_dir, mut store) = store();
        add(&mut store, "Studio");
        let keys = Keys::default();
        let again = store.add_account("Again", "STUDIO@example.com", "imap", "{}", &keys, &secret("made-up"));
        assert!(matches!(again, Err(MailError::Taken)));
        assert_eq!((store.accounts().unwrap().len(), keys.sign_ins().len()), (1, 0));
    }

    /// Heron can end after each step, which here is an error, or a store that is dropped and opened again.
    #[test]
    fn servers_and_sign_in_change_together_wherever_heron_stops() {
        let dir = tempfile::tempdir().unwrap();
        let mut keys = Keys::default();
        let old = secret("old");
        let mut store = Store::open(dir.path(), &keys).unwrap();
        store
            .add_account("Studio", "ana@example.com", "imap", "[1]", &keys, &old)
            .unwrap();
        let uid = store.accounts().unwrap().remove(0).uid;
        let pair = |store: &Store, keys: &Keys| {
            let account = store.accounts().unwrap().remove(0);
            let secret = keys.get(&account.sign_in.unwrap()).unwrap().unwrap();
            (account.servers, String::from_utf8(secret.bytes().to_vec()).unwrap())
        };
        let before = ("[1]".to_string(), "old".to_string());

        // After the name is in the database.
        keys.no_set = true;
        let changed = store.change_account(&uid, "Studio", "imap", "[2]", false, &keys, &secret("new"));
        assert!(matches!(changed, Err(MailError::Key(_))));
        assert_eq!(
            (pair(&store, &keys), rows(&store, "stray_sign_in")),
            (before.clone(), 1)
        );
        keys.no_set = false;

        // After Windows has the new sign-in.
        store.keep_sign_in(&keys, &secret("new")).unwrap();
        assert_eq!((pair(&store, &keys), keys.sign_ins().len()), (before.clone(), 2));
        drop(store);
        let mut store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!(
            (pair(&store, &keys), keys.sign_ins()),
            (before.clone(), vec!["old".into()])
        );
        assert_eq!(rows(&store, "stray_sign_in"), 0);

        // The change itself fails.
        let changed = store.change_account(&uid, "Studio", "no such kind", "[2]", false, &keys, &secret("new"));
        assert!(matches!(changed, Err(MailError::Database(_))));
        assert_eq!(pair(&store, &keys), before);

        // After the change, before Windows deletes the old sign-in.
        keys.no_delete = true;
        store
            .change_account(&uid, "Studio", "imap", "[2]", false, &keys, &secret("new"))
            .unwrap();
        let after = ("[2]".to_string(), "new".to_string());
        assert_eq!((pair(&store, &keys), keys.sign_ins().len()), (after.clone(), 3));
        drop(store);
        keys.no_delete = false;
        let mut store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!((pair(&store, &keys), keys.sign_ins()), (after, vec!["new".into()]));

        // The same for an account that goes.
        keys.no_delete = true;
        store.remove_account(&uid, &keys).unwrap();
        assert_eq!((store.accounts().unwrap().len(), keys.sign_ins().len()), (0, 1));
        drop(store);
        keys.no_delete = false;
        Store::open(dir.path(), &keys).unwrap();
        assert_eq!(keys.sign_ins().len(), 0);
    }

    #[test]
    fn a_moved_account_keeps_its_mail_and_none_of_its_numbers() {
        let (_dir, mut store) = store();
        let uid = add(&mut store, "Studio");
        fill(&mut store, &uid);
        let number = |store: &Store| store.db.execute("UPDATE folder SET uid_validity = 7, mod_seq = 9", []);
        number(&store).unwrap();
        let keys = MemoryKeys::default();
        let places = "SELECT count(*) FROM place";
        let count = |store: &Store, sql: &str| store.db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
        // A new password alone changes nothing about the mail.
        store
            .change_account(&uid, "Studio", "imap", "{}", false, &keys, &secret("newer"))
            .unwrap();
        assert_eq!((count(&store, places), rows(&store, "renumbered")), (3, 0));
        for (kind, moved) in [("imap", true), ("gmail", false)] {
            number(&store).unwrap();
            store
                .change_account(&uid, "Studio", kind, "{}", moved, &keys, &secret("newer"))
                .unwrap();
            assert_eq!((count(&store, places), rows(&store, "renumbered")), (0, 3), "{kind}");
            let left = "SELECT count(*) FROM folder WHERE uid_validity IS NOT NULL OR mod_seq IS NOT NULL";
            assert_eq!((count(&store, left), store.count_messages(&uid).unwrap()), (0, 3));
        }
    }

    /// `set_aside` and a new key both end in a new database in the same folder.
    #[test]
    fn a_new_database_deletes_the_sign_ins_of_the_old_one_and_nothing_else() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), Keys::default());
        let mut store = Store::open(dir.path(), &keys).unwrap();
        store
            .add_account("Studio", "ana@example.com", "imap", "{}", &keys, &secret("made-up"))
            .unwrap();
        keys.set("Google client", &secret("client")).unwrap();
        drop(store);
        // Still in use.
        drop(Store::open(dir.path(), &keys).unwrap());
        assert_eq!(keys.sign_ins(), ["made-up"]);
        Store::set_aside(dir.path()).unwrap();
        Store::open(dir.path(), &keys).unwrap();
        assert_eq!(keys.sign_ins().len(), 0);
        assert!(keys.get("Google client").unwrap().is_some());
        assert!(keys.get("Database key").unwrap().is_some());
    }

    #[test]
    fn an_account_that_is_not_stored_leaves_no_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let mut keys = Keys::default();
        let mut store = Store::open(dir.path(), &keys).unwrap();
        keys.no_set = true;
        let added = store.add_account("Studio", "ana@example.com", "imap", "{}", &keys, &secret("made-up"));
        assert!(matches!(added, Err(MailError::Key(_))));
        keys.no_set = false;
        let added = store.add_account(
            "Studio",
            "ana@example.com",
            "no such kind",
            "{}",
            &keys,
            &secret("made-up"),
        );
        assert!(matches!(added, Err(MailError::Database(_))));
        assert_eq!((store.accounts().unwrap().len(), keys.sign_ins().len()), (0, 1));
        drop(store);
        let store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!((rows(&store, "stray_sign_in"), keys.sign_ins().len()), (0, 0));
    }

    #[test]
    fn windows_gets_no_sign_in_when_its_name_was_not_stored() {
        let (_dir, mut store) = store();
        let refuse = "CREATE TABLE refusal (a REFERENCES account (id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER refuse AFTER INSERT ON stray_sign_in BEGIN INSERT INTO refusal VALUES (7); END;";
        store.db.execute_batch(refuse).unwrap();
        let keys = Keys::default();
        let added = store.add_account("Studio", "ana@example.com", "imap", "{}", &keys, &secret("made-up"));
        assert!(matches!(added, Err(MailError::Database(_))));
        assert_eq!((rows(&store, "stray_sign_in"), keys.sign_ins().len()), (0, 0));
    }

    #[test]
    fn mail_from_before_sign_ins_had_names_is_kept() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = crate::open(dir.path(), &keys, &crate::UPGRADES[..1]).unwrap();
        let sql = "INSERT INTO account (uid, position, name, address, kind, servers) VALUES ('old', 1, 'Old', 'sam@example.com', 'imap', '[1]')";
        store.db.execute(sql, []).unwrap();
        // As version 1 stored a message, with its headers in the row.
        let raw = "Subject: Old\r\n\r\nText";
        let message = parse(raw.as_bytes()).stored;
        let sql = "INSERT INTO conversation (id, account_id) SELECT 1, id FROM account";
        store.db.execute(sql, []).unwrap();
        let sql = "INSERT INTO message
            (id, account_id, conversation_id, received, sender_name, sender_address, subject, preview, size, headers)
            SELECT 1, id, 1, 0, '', '', 'Old', 'Text', 1, ?1 FROM account";
        store.db.execute(sql, [&message.headers]).unwrap();
        let part = &message.parts[0];
        let sql = "INSERT INTO part (message_id, position, headers, body, after) VALUES (1, 0, ?1, ?2, ?3)";
        store
            .db
            .execute(sql, params![part.headers, part.body, part.after])
            .unwrap();
        drop(store);
        let mut store = Store::open(dir.path(), &keys).unwrap();
        let old = Account {
            id: store.accounts().unwrap()[0].id,
            uid: "old".into(),
            name: "Old".into(),
            address: "sam@example.com".into(),
            kind: "imap".into(),
            servers: "[1]".into(),
            sign_in: None,
            removing: false,
            last_sync: None,
            problem: None,
        };
        assert_eq!(store.accounts().unwrap(), [old]);
        assert_eq!(store.original(1).unwrap(), raw.as_bytes());
        assert_eq!(store.count_messages("old").unwrap(), 1);
        store
            .change_account("old", "Old", "imap", "[2]", false, &keys, &secret("made-up"))
            .unwrap();
        assert!(store.accounts().unwrap()[0].sign_in.is_some());
        add(&mut store, "Studio");
    }

    #[test]
    fn removing_an_account_takes_its_mail_and_files_and_nothing_else() {
        let (_dir, mut store) = store();
        let (gone, kept) = (add(&mut store, "Studio"), add(&mut store, "Home"));
        fill(&mut store, &gone);
        fill(&mut store, &kept);
        assert_eq!((files(&store), store.count_messages(&gone).unwrap()), (6, 3));
        store.begin_removing(&gone).unwrap();
        assert_eq!(store.remove_messages(&gone, 2).unwrap(), 2);
        assert_eq!(
            store
                .accounts()
                .unwrap()
                .iter()
                .map(|one| one.removing)
                .collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!((files(&store), store.count_messages(&gone).unwrap()), (4, 1));
        assert_eq!(store.remove_messages(&gone, 2).unwrap(), 1);
        assert_eq!(store.remove_messages(&gone, 2).unwrap(), 0);
        let keys = MemoryKeys::default();
        store.remove_account(&gone, &keys).unwrap();
        assert_eq!(store.accounts().unwrap().len(), 1);
        assert_eq!((files(&store), store.count_messages(&kept).unwrap()), (3, 3));
        let left =
            ["folder", "conversation", "message", "place", "part", "attachment"].map(|table| rows(&store, table));
        assert_eq!(left, [1, 2, 3, 3, 3, 3]);
        assert!(matches!(store.remove_account(&gone, &keys), Err(MailError::Unknown)));
    }
}
