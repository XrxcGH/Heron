//! The list of accounts. Their passwords and tokens are never in the database.

use crate::{files::intact, KeyError, MailError, Store};
use rusqlite::params;
use std::fs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Never changes, and is never used again.
    pub uid: String,
    pub name: String,
    pub address: String,
    /// `gmail`, `imap`, or `local`.
    pub kind: String,
    /// JSON that only the app reads.
    pub servers: String,
}

impl Store {
    /// In the order in which the person sees them.
    pub fn accounts(&self) -> Result<Vec<Account>, MailError> {
        let accounts = self
            .db
            .prepare("SELECT uid, name, address, kind, servers FROM account ORDER BY position, id")?
            .query_map([], |row| {
                Ok(Account {
                    uid: row.get(0)?,
                    name: row.get(1)?,
                    address: row.get(2)?,
                    kind: row.get(3)?,
                    servers: row.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        Ok(accounts)
    }

    /// Adds an account after the others. `keep` stores its sign-in under the uid. If that fails, there is no account.
    pub fn add_account(
        &mut self,
        name: &str,
        address: &str,
        kind: &str,
        servers: &str,
        keep: impl FnOnce(&str) -> Result<(), KeyError>,
    ) -> Result<(), MailError> {
        let work = self.db.transaction()?;
        let uid: String = work.query_row(
            "INSERT INTO account (position, name, address, kind, servers)
             SELECT coalesce(max(position), 0) + 1, ?1, ?2, ?3, ?4 FROM account RETURNING uid",
            [name, address, kind, servers],
            |row| row.get(0),
        )?;
        keep(&uid)?;
        Ok(work.commit()?)
    }

    pub fn rename_account(&mut self, uid: &str, name: &str) -> Result<(), MailError> {
        let sql = "UPDATE account SET name = ?2, changed = unixepoch() WHERE uid = ?1";
        found(self.db.execute(sql, [uid, name])?)
    }

    /// Changes how an account signs in. If `keep` fails, nothing changes.
    pub fn change_account(
        &mut self,
        uid: &str,
        name: &str,
        kind: &str,
        servers: &str,
        keep: impl FnOnce() -> Result<(), KeyError>,
    ) -> Result<(), MailError> {
        let work = self.db.transaction()?;
        let sql = "UPDATE account SET name = ?2, kind = ?3, servers = ?4, changed = unixepoch() WHERE uid = ?1";
        found(work.execute(sql, [uid, name, kind, servers])?)?;
        keep()?;
        Ok(work.commit()?)
    }

    pub fn count_messages(&self, uid: &str) -> Result<usize, MailError> {
        let sql = "SELECT count(*) FROM message WHERE account_id = (SELECT id FROM account WHERE uid = ?1)";
        let count: i64 = self.db.query_row(sql, [uid], |row| row.get(0))?;
        Ok(count as usize)
    }

    /// Deletes up to `most` messages of an account, with their attachments. Returns how many, which is 0 when none are left.
    pub fn remove_messages(&mut self, uid: &str, most: usize) -> Result<usize, MailError> {
        let work = self.db.transaction()?;
        let ids: Vec<i64> = work
            .prepare("SELECT id FROM message WHERE account_id = (SELECT id FROM account WHERE uid = ?1) LIMIT ?2")?
            .query_map(params![uid, most as i64], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut files: Vec<String> = vec![];
        {
            let mut listed = work.prepare(
                "SELECT file FROM part JOIN attachment ON part_id = part.id WHERE message_id = ?1 AND file IS NOT NULL",
            )?;
            let mut delete = work.prepare("DELETE FROM message WHERE id = ?1")?;
            for id in &ids {
                for file in listed.query_map([id], |row| row.get(0))? {
                    files.push(file?);
                }
                delete.execute([id])?;
            }
        }
        intact(&work)?;
        work.commit()?;
        let folder = self.folder()?;
        // Their keys are gone, so nothing can read them any more. If another program holds one, it is a leftover.
        for file in files {
            let _ = fs::remove_file(folder.join(file));
        }
        Ok(ids.len())
    }

    /// Deletes an account and everything that is left of it. Call `remove_messages` first until none are left, or their files stay.
    pub fn remove_account(&mut self, uid: &str) -> Result<(), MailError> {
        found(self.db.execute("DELETE FROM account WHERE uid = ?1", [uid])?)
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
    use crate::{Arrived, MemoryKeys, Place};
    use heron_core::parse;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemoryKeys::default()).unwrap();
        (dir, store)
    }

    fn add(store: &mut Store, name: &str) -> String {
        let mut uid = String::new();
        store
            .add_account(name, "ana@example.com", "imap", "{}", |new| {
                uid = new.into();
                Ok(())
            })
            .unwrap();
        uid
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
                place,
            };
            store.add_message(&parse(raw.as_bytes()), arrived).unwrap();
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
        store
            .change_account(&second, "House", "gmail", r#"{"a":1}"#, || Ok(()))
            .unwrap();
        let account = |uid: &str, name: &str, kind: &str, servers: &str| Account {
            uid: uid.into(),
            name: name.into(),
            address: "ana@example.com".into(),
            kind: kind.into(),
            servers: servers.into(),
        };
        let both = [
            account(&first, "Work", "imap", "{}"),
            account(&second, "House", "gmail", r#"{"a":1}"#),
        ];
        assert_eq!(store.accounts().unwrap(), both);
        assert!(matches!(store.rename_account("x", "Work"), Err(MailError::Unknown)));
        let gone = store.change_account("x", "Work", "imap", "{}", || panic!("there is nothing to keep"));
        assert!(matches!(gone, Err(MailError::Unknown)));
    }

    #[test]
    fn without_its_sign_in_nothing_is_stored() {
        let (_dir, mut store) = store();
        let added = store.add_account("Studio", "ana@example.com", "imap", "{}", |_| {
            Err(KeyError::Unavailable)
        });
        assert!(matches!(added, Err(MailError::Key(_))));
        assert_eq!(store.accounts().unwrap(), []);
        let uid = add(&mut store, "Studio");
        let before = store.accounts().unwrap();
        let changed = store.change_account(&uid, "Home", "gmail", "[]", || Err(KeyError::Unavailable));
        assert!(matches!(changed, Err(MailError::Key(_))));
        assert_eq!(store.accounts().unwrap(), before);
    }

    #[test]
    fn removing_an_account_takes_its_mail_and_files_and_nothing_else() {
        let (_dir, mut store) = store();
        let (gone, kept) = (add(&mut store, "Studio"), add(&mut store, "Home"));
        fill(&mut store, &gone);
        fill(&mut store, &kept);
        assert_eq!((files(&store), store.count_messages(&gone).unwrap()), (6, 3));
        assert_eq!(store.remove_messages(&gone, 2).unwrap(), 2);
        assert_eq!((files(&store), store.count_messages(&gone).unwrap()), (4, 1));
        assert_eq!(store.remove_messages(&gone, 2).unwrap(), 1);
        assert_eq!(store.remove_messages(&gone, 2).unwrap(), 0);
        store.remove_account(&gone).unwrap();
        assert_eq!(store.accounts().unwrap().len(), 1);
        assert_eq!((files(&store), store.count_messages(&kept).unwrap()), (3, 3));
        let left =
            ["folder", "conversation", "message", "place", "part", "attachment"].map(|table| rows(&store, table));
        assert_eq!(left, [1, 2, 3, 3, 3, 3]);
        assert!(matches!(store.remove_account(&gone), Err(MailError::Unknown)));
    }
}
