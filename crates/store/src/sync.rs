//! What sync writes, and the messages that wait to be downloaded again. Every write fails for an account that is being
//! removed, and every number from the server is checked against the folder's UIDVALIDITY.

use crate::{
    files::{delete_message, intact, places},
    MailError, ServerPlace, Store,
};
use rusqlite::{params, Connection, OptionalExtension};

/// With more damaged messages than this waiting, the damage is wide.
const MOST_DAMAGED: i64 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerFolder {
    pub id: i64,
    pub uid: String,
    pub path: String,
    /// `inbox`, `all`, `drafts`, `sent`, `archive`, `spam`, or `trash`.
    pub role: Option<String>,
    /// Null before the first sync.
    pub uid_validity: Option<u32>,
    pub mod_seq: Option<u64>,
}

/// The state of a message in one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
}

/// A message that the server did not send when asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused {
    pub server_uid: u32,
    pub tries: u32,
    /// When it last failed, in seconds since 1970 in UTC.
    pub last: i64,
}

/// A message whose text cannot be read, and where the server should have it. Without a place, it cannot be downloaded
/// again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damaged {
    pub message: i64,
    pub places: Vec<ServerPlace>,
}

/// The kind of an account that sync can write to.
pub(crate) fn syncing(db: &Connection, account: i64) -> Result<String, MailError> {
    let sql = "SELECT kind, removing FROM account WHERE id = ?1";
    let found = db.query_row(sql, [account], |row| Ok((row.get(0)?, row.get::<_, bool>(1)?)));
    match found.optional()?.ok_or(MailError::Unknown)? {
        (_, true) => Err(MailError::Removing),
        (kind, false) => Ok(kind),
    }
}

/// The account of a folder that sync can write to, and its UIDVALIDITY.
fn folder_now(db: &Connection, folder: i64) -> Result<(i64, Option<u32>), MailError> {
    let sql = "SELECT account_id, uid_validity FROM folder WHERE id = ?1";
    let found = db.query_row(sql, [folder], |row| Ok((row.get(0)?, row.get(1)?)));
    let (account, uid_validity) = found.optional()?.ok_or(MailError::Unknown)?;
    syncing(db, account)?;
    Ok((account, uid_validity))
}

/// The account of a folder, if the caller's numbers still mean the same messages there.
pub(crate) fn numbered(db: &Connection, folder: i64, uid_validity: Option<u32>) -> Result<i64, MailError> {
    let (account, now) = folder_now(db, folder)?;
    if now != uid_validity {
        return Err(MailError::Renumbered);
    }
    Ok(account)
}

/// Makes `changes`, and then lists each conversation that they touched once, and not once for each row. Call it only
/// inside a transaction, so that an error or a stop leaves nothing waiting.
pub(crate) fn listed_once<T, E: From<rusqlite::Error>>(
    db: &Connection,
    changes: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    // Row 0 makes the trigger `relist` of rows.sql only note the conversations.
    db.execute("INSERT INTO later VALUES (0)", [])?;
    let done = changes()?;
    db.execute_batch(
        "DELETE FROM later WHERE conversation_id = 0;
         INSERT INTO relist SELECT conversation_id FROM later;
         DELETE FROM later;",
    )?;
    Ok(done)
}

/// Takes every number of a folder out of use. Its messages wait in `renumbered` until they are found again. Returns how
/// many places went.
fn forget_numbers(db: &Connection, folder: i64, uid_validity: Option<u32>) -> rusqlite::Result<usize> {
    db.execute(
        "INSERT OR IGNORE INTO renumbered (account_id, folder_id, message_id, seen, flagged)
         SELECT account_id, folder_id, message_id, seen, flagged FROM place
         WHERE folder_id = ?1 AND server_uid IS NOT NULL",
        [folder],
    )?;
    let old = db.execute(
        "DELETE FROM place WHERE folder_id = ?1 AND server_uid IS NOT NULL",
        [folder],
    )?;
    db.execute("DELETE FROM refused WHERE folder_id = ?1", [folder])?;
    db.execute(
        "UPDATE folder SET uid_validity = ?2, mod_seq = NULL, changed = unixepoch() WHERE id = ?1",
        params![folder, uid_validity],
    )?;
    Ok(old)
}

/// For an account that reads from another server now. Nothing that the old one numbered counts there. Its labels stay:
/// Gmail gives them again, and until the new mail is there they say where the old mail shows.
pub(crate) fn forget_server(db: &Connection, account: i64) -> rusqlite::Result<()> {
    let folders: Vec<i64> = db
        .prepare("SELECT id FROM folder WHERE account_id = ?1")?
        .query_map([account], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    listed_once(db, || {
        for folder in folders {
            forget_numbers(db, folder, None)?;
        }
        Ok(())
    })
}

/// Gives a message these labels and no others. Returns whether they changed.
pub(crate) fn set_labels(db: &Connection, account: i64, message: i64, labels: &[String]) -> rusqlite::Result<bool> {
    let old: Vec<(i64, String)> = db
        .prepare_cached("SELECT id, name FROM message_label JOIN label ON label.id = label_id WHERE message_id = ?1")?
        .query_map([message], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let changed = labels.iter().any(|name| !old.iter().any(|(_, had)| had == name))
        || old.iter().any(|(_, had)| !labels.contains(had));
    for name in labels {
        db.prepare_cached(
            "INSERT INTO label (account_id, name) VALUES (?1, ?2) ON CONFLICT (account_id, name) DO NOTHING",
        )?
        .execute(params![account, name])?;
        db.prepare_cached(
            "INSERT OR IGNORE INTO message_label (account_id, label_id, message_id, received)
             SELECT ?1, label.id, message.id, received FROM label, message
             WHERE label.account_id = ?1 AND name = ?2 AND message.id = ?3",
        )?
        .execute(params![account, name, message])?;
    }
    for (label, name) in old {
        if !labels.contains(&name) {
            // The label itself stays, so that one that is used again keeps its uid, which the window knows it by.
            db.prepare_cached("DELETE FROM message_label WHERE label_id = ?1 AND message_id = ?2")?
                .execute([label, message])?;
        }
    }
    Ok(changed)
}

/// Deletes a message that is in no folder, and does not wait to be found again after a renumbering.
fn remove_if_nowhere(db: &Connection, message: i64, files: &mut Vec<String>) -> Result<(), MailError> {
    let sql = "SELECT NOT EXISTS (SELECT 1 FROM place WHERE message_id = ?1)
        AND NOT EXISTS (SELECT 1 FROM renumbered WHERE message_id = ?1)";
    if db.prepare_cached(sql)?.query_row([message], |row| row.get(0))? {
        delete_message(db, message, files)?;
    }
    Ok(())
}

impl Store {
    pub fn folders(&self, account: i64) -> Result<Vec<ServerFolder>, MailError> {
        let folders = self
            .db
            .prepare(
                "SELECT id, uid, path, role, uid_validity, mod_seq FROM folder WHERE account_id = ?1 ORDER BY path",
            )?
            .query_map([account], |row| {
                Ok(ServerFolder {
                    id: row.get(0)?,
                    uid: row.get(1)?,
                    path: row.get(2)?,
                    role: row.get(3)?,
                    uid_validity: row.get(4)?,
                    mod_seq: row.get::<_, Option<i64>>(5)?.map(|number| number as u64),
                })
            })?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        Ok(folders)
    }

    /// Takes the server's whole list of folders, each with its path and role. Messages that were only in a folder that
    /// is gone go too. A folder stays while a message waits there to be sent to the server.
    pub fn set_folders(&mut self, account: i64, folders: &[(&str, Option<&str>)]) -> Result<(), MailError> {
        let work = self.db.transaction()?;
        syncing(&work, account)?;
        for (path, role) in folders {
            work.execute(
                "INSERT INTO folder (account_id, path, role) VALUES (?1, ?2, ?3) ON CONFLICT (account_id, path)
                 DO UPDATE SET role = excluded.role, changed = unixepoch() WHERE role IS NOT excluded.role",
                params![account, path, role],
            )?;
        }
        let stored: Vec<(i64, String)> = work
            .prepare("SELECT id, path FROM folder WHERE account_id = ?1")?
            .query_map([account], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut files = vec![];
        listed_once(&work, || {
            for (folder, path) in stored {
                if folders.iter().any(|(listed, _)| *listed == path) {
                    continue;
                }
                let there: Vec<i64> = work
                    .prepare(
                        "SELECT message_id FROM place WHERE folder_id = ?1 AND server_uid IS NOT NULL
                         UNION SELECT message_id FROM renumbered WHERE folder_id = ?1",
                    )?
                    .query_map([folder], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                work.execute(
                    "DELETE FROM place WHERE folder_id = ?1 AND server_uid IS NOT NULL",
                    [folder],
                )?;
                work.execute("DELETE FROM renumbered WHERE folder_id = ?1", [folder])?;
                work.execute(
                    "DELETE FROM folder WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM place WHERE folder_id = ?1)",
                    [folder],
                )?;
                for message in there {
                    remove_if_nowhere(&work, message, &mut files)?;
                }
            }
            Ok::<_, MailError>(())
        })?;
        intact(&work)?;
        work.commit()?;
        self.delete_files(files)
    }

    /// Call this before anything else in a folder. If the server numbered the folder again, the old numbers go out of
    /// use in the same step, and this returns true. Then store every message of the folder with `add_message`, which
    /// finds the stored ones, and call `finish_renumbering` after that.
    pub fn set_uid_validity(&mut self, folder: i64, uid_validity: u32) -> Result<bool, MailError> {
        let work = self.db.transaction()?;
        if folder_now(&work, folder)?.1 == Some(uid_validity) {
            return Ok(false);
        }
        let old = listed_once(&work, || forget_numbers(&work, folder, Some(uid_validity)))?;
        intact(&work)?;
        work.commit()?;
        Ok(old > 0)
    }

    /// Removes up to `most` messages that were not found again after a renumbering. Returns how many it looked at,
    /// which is 0 when none are left. Call it only after the whole folder was downloaded, or mail that only moved is
    /// downloaded a second time.
    pub fn finish_renumbering(&mut self, folder: i64, most: usize) -> Result<usize, MailError> {
        let work = self.db.transaction()?;
        folder_now(&work, folder)?;
        let left: Vec<i64> = work
            .prepare("SELECT message_id FROM renumbered WHERE folder_id = ?1 LIMIT ?2")?
            .query_map(params![folder, most as i64], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut files = vec![];
        listed_once(&work, || {
            for &message in &left {
                work.execute(
                    "DELETE FROM renumbered WHERE folder_id = ?1 AND message_id = ?2",
                    [folder, message],
                )?;
                remove_if_nowhere(&work, message, &mut files)?;
            }
            Ok::<_, MailError>(())
        })?;
        intact(&work)?;
        work.commit()?;
        self.delete_files(files)?;
        Ok(left.len())
    }

    /// Every number that the store has in the folder, from the lowest, to compare with the server.
    pub fn known_numbers(&self, folder: i64, uid_validity: u32) -> Result<Vec<u32>, MailError> {
        numbered(&self.db, folder, Some(uid_validity))?;
        let numbers = self
            .db
            .prepare(
                "SELECT server_uid FROM place WHERE folder_id = ?1 AND server_uid IS NOT NULL ORDER BY server_uid",
            )?
            .query_map([folder], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        Ok(numbers)
    }

    /// Returns the numbers whose flags changed. Numbers that are not stored are left alone.
    pub fn set_flags(&mut self, folder: i64, uid_validity: u32, flags: &[(u32, Flags)]) -> Result<Vec<u32>, MailError> {
        let work = self.db.transaction()?;
        numbered(&work, folder, Some(uid_validity))?;
        let mut changed = vec![];
        listed_once(&work, || {
            let mut update = work.prepare(
                "UPDATE place SET seen = ?3, flagged = ?4, answered = ?5
                 WHERE folder_id = ?1 AND server_uid = ?2 AND (seen, flagged, answered) IS NOT (?3, ?4, ?5)",
            )?;
            for (number, now) in flags {
                if update.execute(params![folder, number, now.seen, now.flagged, now.answered])? > 0 {
                    changed.push(*number);
                }
            }
            Ok::<_, MailError>(())
        })?;
        intact(&work)?;
        work.commit()?;
        Ok(changed)
    }

    /// Gives each of these Gmail messages its labels on the server, and no others. Returns the numbers whose labels
    /// changed.
    pub fn set_labels(
        &mut self,
        folder: i64,
        uid_validity: u32,
        labels: &[(u32, Vec<String>)],
    ) -> Result<Vec<u32>, MailError> {
        let work = self.db.transaction()?;
        let account = numbered(&work, folder, Some(uid_validity))?;
        let mut changed = vec![];
        listed_once(&work, || {
            for (number, names) in labels {
                let sql = "SELECT message_id FROM place WHERE folder_id = ?1 AND server_uid = ?2";
                let message = work.query_row(sql, params![folder, number], |row| row.get(0));
                if let Some(message) = message.optional()? {
                    if set_labels(&work, account, message, names)? {
                        changed.push(*number);
                    }
                }
            }
            Ok::<_, MailError>(())
        })?;
        intact(&work)?;
        work.commit()?;
        Ok(changed)
    }

    /// The uids of the conversations with a message at one of these numbers, which the window knows them by.
    pub fn conversations_at(&self, folder: i64, uid_validity: u32, numbers: &[u32]) -> Result<Vec<String>, MailError> {
        numbered(&self.db, folder, Some(uid_validity))?;
        let mut find = self.db.prepare_cached(
            "SELECT conversation.uid FROM place CROSS JOIN message ON message.id = place.message_id
             JOIN conversation ON conversation.id = message.conversation_id
             WHERE place.folder_id = ?1 AND place.server_uid = ?2",
        )?;
        let mut found = vec![];
        for number in numbers {
            let uid = find.query_row(params![folder, number], |row| row.get(0));
            found.extend(uid.optional()?);
        }
        intact(&self.db)?;
        Ok(found)
    }

    /// The server no longer has these numbers. A message that is then in no folder is deleted with its files. One that
    /// waits to be sent somewhere stays. Returns how many places went.
    pub fn remove_numbers(&mut self, folder: i64, uid_validity: u32, numbers: &[u32]) -> Result<usize, MailError> {
        let work = self.db.transaction()?;
        numbered(&work, folder, Some(uid_validity))?;
        let (mut gone, mut files) = (0, vec![]);
        listed_once(&work, || {
            for number in numbers {
                work.execute(
                    "DELETE FROM refused WHERE folder_id = ?1 AND server_uid = ?2",
                    params![folder, number],
                )?;
                let sql = "DELETE FROM place WHERE folder_id = ?1 AND server_uid = ?2 RETURNING message_id";
                let message = work.query_row(sql, params![folder, number], |row| row.get(0));
                if let Some(message) = message.optional()? {
                    gone += 1;
                    remove_if_nowhere(&work, message, &mut files)?;
                }
            }
            Ok::<_, MailError>(())
        })?;
        intact(&work)?;
        work.commit()?;
        self.delete_files(files)?;
        Ok(gone)
    }

    /// Where the next sync of the folder can start. Call it only after everything up to this number is stored.
    pub fn set_mod_seq(&mut self, folder: i64, uid_validity: u32, mod_seq: u64) -> Result<(), MailError> {
        numbered(&self.db, folder, Some(uid_validity))?;
        let sql = "UPDATE folder SET mod_seq = ?2, changed = unixepoch() WHERE id = ?1";
        self.db.execute(sql, params![folder, mod_seq as i64])?;
        Ok(())
    }

    /// Remembers that the server did not send a message at `time`. `add_message` forgets it.
    pub fn add_refused(&mut self, folder: i64, uid_validity: u32, server_uid: u32, time: i64) -> Result<(), MailError> {
        let account = numbered(&self.db, folder, Some(uid_validity))?;
        self.db.execute(
            "INSERT INTO refused (account_id, folder_id, server_uid, tries, last) VALUES (?1, ?2, ?3, 1, ?4)
             ON CONFLICT (folder_id, server_uid) DO UPDATE
             SET tries = iif(last < 0 AND excluded.last >= 0, 1, tries + 1), last = excluded.last",
            params![account, folder, server_uid, time],
        )?;
        Ok(())
    }

    /// Remembers messages that had not arrived when the connection ended, with no tries yet. One of them may be why it
    /// ended. One that is remembered already stays as it is.
    pub fn add_lost(&mut self, folder: i64, uid_validity: u32, numbers: &[u32], time: i64) -> Result<(), MailError> {
        let work = self.db.transaction()?;
        let account = numbered(&work, folder, Some(uid_validity))?;
        for number in numbers {
            work.execute(
                "INSERT INTO refused (account_id, folder_id, server_uid, tries, last) VALUES (?1, ?2, ?3, 0, ?4)
                 ON CONFLICT (folder_id, server_uid) DO NOTHING",
                params![account, folder, number, time],
            )?;
        }
        intact(&work)?;
        work.commit()?;
        Ok(())
    }

    pub fn refused(&self, folder: i64, uid_validity: u32) -> Result<Vec<Refused>, MailError> {
        numbered(&self.db, folder, Some(uid_validity))?;
        let refused = self
            .db
            .prepare("SELECT server_uid, tries, last FROM refused WHERE folder_id = ?1 ORDER BY server_uid")?
            .query_map([folder], |row| {
                Ok(Refused {
                    server_uid: row.get(0)?,
                    tries: row.get(1)?,
                    last: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        Ok(refused)
    }

    /// The account synced at `time`, so it has no problem any more.
    pub fn set_synced(&mut self, account: i64, time: i64) -> Result<(), MailError> {
        syncing(&self.db, account)?;
        let sql = "UPDATE account SET last_sync = ?2, problem = NULL WHERE id = ?1";
        self.db.execute(sql, [account, time])?;
        Ok(())
    }

    /// `problem` is a short code of Heron's own, and never text from a server.
    pub fn set_problem(&mut self, account: i64, problem: Option<&'static str>) -> Result<(), MailError> {
        syncing(&self.db, account)?;
        let sql = "UPDATE account SET problem = ?2 WHERE id = ?1";
        self.db.execute(sql, params![account, problem])?;
        Ok(())
    }

    /// Remembers that the text of a message cannot be read, so that it is not read again before the server sent it
    /// again. Call this after `reopen`. Returns false when so many messages wait that the damage is wide. An error
    /// means the same.
    pub fn mark_damaged(&mut self, message: i64) -> Result<bool, MailError> {
        let sql = "INSERT OR IGNORE INTO damaged (message_id) VALUES (?1)";
        self.db.execute(sql, [message])?;
        let sql = "SELECT count(*) FROM damaged";
        let count: i64 = self.db.query_row(sql, [], |row| row.get(0))?;
        intact(&self.db)?;
        Ok(count <= MOST_DAMAGED)
    }

    /// The messages of an account to download again, with `add_message`.
    pub fn damaged(&self, account: i64) -> Result<Vec<Damaged>, MailError> {
        let messages: Vec<i64> = self
            .db
            .prepare(
                "SELECT message.id FROM damaged CROSS JOIN message ON message.id = damaged.message_id
                 WHERE account_id = ?1 ORDER BY message.id",
            )?
            .query_map([account], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let damaged = messages
            .into_iter()
            .map(|message| {
                Ok(Damaged {
                    message,
                    places: places(&self.db, message)?,
                })
            })
            .collect::<Result<_, MailError>>()?;
        intact(&self.db)?;
        Ok(damaged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arrived, MemoryKeys, OldAttachments, Place};
    use heron_core::parse;
    use std::{collections::BTreeSet, fs, path::Path};

    /// Account 1 has a server, and account 2 is Gmail. Each has one folder with the same id, numbered with UIDVALIDITY
    /// 7.
    fn store() -> (tempfile::TempDir, MemoryKeys, Store) {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let store = Store::open(dir.path(), &keys).unwrap();
        for (id, kind, role) in [(1, "imap", "inbox"), (2, "gmail", "all")] {
            store
                .db
                .execute_batch(&format!(
                    "INSERT INTO account (id, position, name, address, kind, servers)
                       VALUES ({id}, {id}, 'Studio', 'sam{id}@example.com', '{kind}', '{{}}');
                     INSERT INTO folder (id, account_id, path, role, uid_validity)
                       VALUES ({id}, {id}, 'INBOX', '{role}', 7);"
                ))
                .unwrap();
        }
        (dir, keys, store)
    }

    fn mail(id: &str, more: &str) -> Vec<u8> {
        format!("Message-ID: <{id}@example.com>\r\nFrom: ana@example.com\r\n{more}Subject: Note\r\n\r\nText of {id}")
            .into_bytes()
    }

    fn with_file(id: &str) -> Vec<u8> {
        format!("Message-ID: <{id}@example.com>\r\nContent-Type: application/pdf; name=a.pdf\r\n\r\nPDF").into_bytes()
    }

    fn arrived(account: i64, folder: i64, uid_validity: u32, number: u32) -> Arrived {
        Arrived {
            account,
            received: number.into(),
            gmail: (account == 2).then_some((number.into(), number.into())),
            uid_validity: Some(uid_validity),
            place: Place {
                folder,
                server_uid: Some(number),
                seen: false,
                flagged: false,
                answered: false,
            },
        }
    }

    /// In the only folder of account 1.
    fn add(store: &mut Store, raw: &[u8], uid_validity: u32, number: u32) -> i64 {
        store
            .add_message(&parse(raw), arrived(1, 1, uid_validity, number), &[])
            .unwrap()
    }

    /// A place that still has to be sent to the server.
    fn waits(store: &Store, folder: i64, message: i64) {
        let sql = "INSERT INTO place (account_id, folder_id, message_id, received, seen, flagged, answered)
            VALUES (?1, ?1, ?2, 0, 0, 0, 0)";
        store.db.execute(sql, [folder, message]).unwrap();
    }

    fn one<T: rusqlite::types::FromSql>(store: &Store, sql: &str) -> T {
        store.db.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn messages(store: &Store) -> Vec<i64> {
        let mut all = store.db.prepare("SELECT id FROM message ORDER BY id").unwrap();
        let ids = all.query_map([], |row| row.get(0)).unwrap();
        ids.map(Result::unwrap).collect()
    }

    fn files(store: &Store) -> usize {
        fs::read_dir(store.folder().unwrap()).map_or(0, Iterator::count)
    }

    fn labels(store: &Store) -> String {
        one(
            store,
            "SELECT coalesce(group_concat(name, ' ' ORDER BY name), '') FROM label
             WHERE id IN (SELECT label_id FROM message_label)",
        )
    }

    #[test]
    fn folders_follow_the_server() {
        let (_dir, _keys, mut store) = store();
        store
            .set_folders(1, &[("INBOX", Some("inbox")), ("Old", None)])
            .unwrap();
        let old = store.folders(1).unwrap()[1].id;
        assert!(!store.set_uid_validity(old, 3).unwrap());
        let kept = add(&mut store, &mail("a", ""), 7, 1);
        let gone = store
            .add_message(&parse(&with_file("b")), arrived(1, old, 3, 1), &[])
            .unwrap();
        let draft = store
            .add_message(&parse(&mail("c", "")), arrived(1, old, 3, 2), &[])
            .unwrap();
        let sql = "INSERT INTO place (account_id, folder_id, message_id, received, seen, flagged, answered)
            VALUES (1, ?1, ?2, 0, 0, 0, 0)";
        store.db.execute(sql, [old, draft]).unwrap();

        store.set_folders(1, &[("INBOX", Some("archive"))]).unwrap();
        let seen: Vec<_> = store.folders(1).unwrap();
        let seen: Vec<_> = seen
            .iter()
            .map(|one| (one.path.as_str(), one.role.as_deref(), one.uid_validity, one.mod_seq))
            .collect();
        // The draft that waits keeps its folder.
        assert_eq!(
            seen,
            [("INBOX", Some("archive"), Some(7), None), ("Old", None, Some(3), None)]
        );
        assert_eq!(messages(&store), [kept, draft]);
        assert!(!messages(&store).contains(&gone));
        assert_eq!(files(&store), 0);

        store
            .db
            .execute("DELETE FROM place WHERE server_uid IS NULL", [])
            .unwrap();
        store.set_folders(1, &[("INBOX", None)]).unwrap();
        assert_eq!(store.folders(1).unwrap().len(), 1);
    }

    #[test]
    fn sync_writes_what_changed_on_the_server() {
        let (_dir, _keys, mut store) = store();
        let ids = [1, 2, 3].map(|number| add(&mut store, &with_file(&number.to_string()), 7, number));
        assert_eq!(store.known_numbers(1, 7).unwrap(), [1, 2, 3]);
        let read = Flags {
            seen: true,
            flagged: false,
            answered: false,
        };
        assert_eq!(store.set_flags(1, 7, &[(2, read), (9, read)]).unwrap(), [2]);
        assert_eq!(store.set_flags(1, 7, &[(2, read)]).unwrap(), [0_u32; 0]);
        store.set_mod_seq(1, 7, 900).unwrap();
        assert_eq!(store.folders(1).unwrap()[0].mod_seq, Some(900));
        waits(&store, 1, ids[2]);

        assert_eq!(store.remove_numbers(1, 7, &[2, 3, 9]).unwrap(), 2);
        assert_eq!(store.known_numbers(1, 7).unwrap(), [1]);
        // The third one waits to be sent, so it stays.
        assert_eq!(messages(&store), [ids[0], ids[2]]);
        assert_eq!(files(&store), 2);
    }

    #[test]
    fn a_wrong_uidvalidity_changes_nothing() {
        let (_dir, _keys, mut store) = store();
        let id = add(&mut store, &with_file("a"), 7, 1);
        let read = Flags {
            seen: true,
            flagged: true,
            answered: true,
        };
        let wrong = [
            store.known_numbers(1, 8).map(drop),
            store.set_flags(1, 8, &[(1, read)]).map(drop),
            store.set_labels(1, 8, &[(1, vec!["Trip".into()])]).map(drop),
            store.remove_numbers(1, 8, &[1]).map(drop),
            store.set_mod_seq(1, 8, 5),
            store.add_refused(1, 8, 2, 0),
            store.refused(1, 8).map(drop),
            store
                .add_message(&parse(&mail("b", "")), arrived(1, 1, 8, 1), &[])
                .map(drop),
        ];
        for result in wrong {
            assert!(matches!(result, Err(MailError::Renumbered)), "{result:?}");
        }
        let old = OldAttachments {
            message: id,
            places: vec![ServerPlace {
                folder: 1,
                uid_validity: Some(8),
                server_uid: 1,
            }],
        };
        assert!(matches!(store.remove_attachments(&old), Err(MailError::Renumbered)));
        assert_eq!((messages(&store), files(&store)), (vec![id], 1));
        assert_eq!(store.folders(1).unwrap()[0].mod_seq, None);
    }

    #[test]
    fn a_renumbered_folder_keeps_the_messages_that_are_found_again() {
        let (dir, keys, mut store) = store();
        let first = mail("a", "Date: Tue, 1 Dec 2026 10:00:00 +0200\r\n");
        let reply = mail("b", "In-Reply-To: <a@example.com>\r\n");
        let a = add(&mut store, &first, 7, 1);
        let b = add(&mut store, &reply, 7, 2);
        let c = add(&mut store, &with_file("c"), 7, 3);
        let draft = add(&mut store, &with_file("d"), 7, 4);
        // Two copies that look the same, so neither is a clear match.
        let twins = [5, 6].map(|number| add(&mut store, &mail("e", ""), 7, number));
        waits(&store, 1, draft);
        let sql = "INSERT INTO history (message_id, what, why) VALUES (?1, 'sorted', 'test')";
        store.db.execute(sql, [a]).unwrap();
        let conversation = format!("SELECT conversation_id FROM message WHERE id = {a}");
        let before: i64 = one(&store, &conversation);

        assert!(store.set_uid_validity(1, 8).unwrap());
        assert!(!store.set_uid_validity(1, 8).unwrap());
        assert_eq!(store.known_numbers(1, 8).unwrap(), [0_u32; 0]);
        assert_eq!(messages(&store).len(), 6);
        // Without a server place, nothing is old enough to lose its files.
        assert_eq!(store.old_attachments(100).unwrap(), []);
        // Heron stops, and starts again.
        drop(store);
        let mut store = Store::open(dir.path(), &keys).unwrap();

        assert_eq!(add(&mut store, &first, 8, 11), a);
        assert_eq!(add(&mut store, &reply, 8, 12), b);
        // Two that are alike are taken one to one, so one is found and the other one goes.
        let twin = add(&mut store, &mail("e", ""), 8, 13);
        assert!(twins.contains(&twin));
        assert_eq!(one::<i64>(&store, &conversation), before);
        assert_eq!(one::<i64>(&store, "SELECT message_id FROM history"), a);

        assert_eq!(store.finish_renumbering(1, 1).unwrap(), 1);
        while store.finish_renumbering(1, 2).unwrap() > 0 {}
        assert_eq!(messages(&store), [a, b, draft, twin]);
        assert!(!messages(&store).contains(&c));
        // The file of the draft is its only copy.
        assert_eq!(files(&store), 1);
        assert!(store.original(draft).is_ok());
    }

    #[test]
    fn a_renumbered_message_is_not_taken_for_another_copy_of_it() {
        let (_dir, _keys, mut store) = store();
        let direct = mail("a", "Date: Tue, 1 Dec 2026 10:00:00 +0200\r\n");
        let listed = mail(
            "a",
            "Date: Tue, 1 Dec 2026 10:00:00 +0200\r\nList-Id: <list.example.com>\r\n",
        );
        let a = add(&mut store, &direct, 7, 1);
        store.set_uid_validity(1, 8).unwrap();
        // The copy from a mailing list came after the last sync, and the newest is asked for first.
        let b = add(&mut store, &listed, 8, 12);
        assert_ne!(b, a);
        assert_eq!(add(&mut store, &direct, 8, 11), a);
        assert_eq!(store.original(a).unwrap(), direct);
        assert_eq!(store.original(b).unwrap(), listed);

        // The same length, and everything but the subject.
        store.set_uid_validity(1, 9).unwrap();
        let other = String::from_utf8(direct.clone())
            .unwrap()
            .replace("Subject: Note", "Subject: Memo");
        let c = add(&mut store, other.as_bytes(), 9, 21);
        assert!(c != a && c != b);
        assert_eq!(store.original(c).unwrap(), other.as_bytes());
        assert_eq!(add(&mut store, &direct, 9, 22), a);
    }

    #[test]
    fn a_renumbered_message_without_an_id_is_found_again() {
        let (_dir, _keys, mut store) = store();
        let text = |end: &str| format!("Subject: Log\r\n\r\n{}{end}", "word ".repeat(6000)).into_bytes();
        let put = |store: &mut Store, raw: &[u8], uid_validity, number, received| {
            let mut arrived = arrived(1, 1, uid_validity, number);
            arrived.received = received;
            store.add_message(&parse(raw), arrived, &[]).unwrap()
        };
        let twins = [1, 2].map(|number| put(&mut store, &text("1"), 7, number, 50));
        store.set_uid_validity(1, 8).unwrap();
        // The same preview and length with other text, or another time of arrival, is another message.
        let other = put(&mut store, &text("2"), 8, 11, 50);
        let later = put(&mut store, &text("1"), 8, 12, 60);
        assert!(!twins.contains(&other) && !twins.contains(&later));
        let found = [13, 14].map(|number| put(&mut store, &text("1"), 8, number, 50));
        assert!(found[0] != found[1] && found.iter().all(|id| twins.contains(id)));
        assert!(!twins.contains(&put(&mut store, &text("1"), 8, 15, 50)));
    }

    /// Comparing every text with every other took 40 seconds, and this takes 3. Short texts would not show it.
    #[test]
    fn many_messages_that_are_alike_but_for_their_text_are_found_soon() {
        let (_dir, _keys, mut store) = store();
        let text = |number: u32| format!("Subject: Log\r\n\r\n{}{number:04}", "word ".repeat(6000)).into_bytes();
        let put = |store: &mut Store, number, uid_validity| {
            let mut arrived = arrived(1, 1, uid_validity, number);
            arrived.received = 50;
            store.add_message(&parse(&text(number)), arrived, &[]).unwrap()
        };
        let old: Vec<i64> = (1..=500).map(|number| put(&mut store, number, 7)).collect();
        store.set_uid_validity(1, 8).unwrap();
        let start = std::time::Instant::now();
        for number in (1..=500).rev() {
            assert_eq!(put(&mut store, number, 8), old[number as usize - 1]);
        }
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(20), "{took:?}");
        assert!(store.texts.is_empty());
    }

    #[test]
    fn mail_of_an_account_that_moved_to_gmail_is_not_stored_twice() {
        for (path, role) in [("INBOX", "inbox"), ("All Mail", "all")] {
            let (_dir, _keys, mut store) = store();
            let old = add(&mut store, &mail("a", ""), 7, 1);
            store
                .db
                .execute("UPDATE account SET kind = 'gmail' WHERE id = 1", [])
                .unwrap();
            forget_server(&store.db, 1).unwrap();
            store
                .set_folders(1, &[("INBOX", Some("inbox")), (path, Some(role))])
                .unwrap();
            let folders = store.folders(1).unwrap();
            let folder = folders.iter().find(|one| one.path == path).unwrap().id;
            store.set_uid_validity(folder, 3).unwrap();
            let mut again = arrived(1, folder, 3, 10);
            again.gmail = Some((5, 6));
            assert_eq!(store.add_message(&parse(&mail("a", "")), again, &[]).unwrap(), old);
            assert_eq!(messages(&store), [old]);
            assert_eq!(one::<i64>(&store, "SELECT gmail_id FROM message"), 5);
            assert_eq!(one::<i64>(&store, "SELECT gmail_id FROM conversation"), 6);
            assert_eq!(one::<i64>(&store, "SELECT count(*) FROM renumbered"), 0);
        }
    }

    #[test]
    fn a_renumbered_gmail_folder_is_matched_by_gmail_id() {
        let (_dir, _keys, mut store) = store();
        let old = store
            .add_message(&parse(&mail("a", "")), arrived(2, 2, 7, 1), &[])
            .unwrap();
        store.set_uid_validity(2, 8).unwrap();
        let mut again = arrived(2, 2, 8, 40);
        again.gmail = Some((1, 1));
        assert_eq!(store.add_message(&parse(&mail("a", "")), again, &[]).unwrap(), old);
        while store.finish_renumbering(2, 100).unwrap() > 0 {}
        assert_eq!(messages(&store), [old]);
        assert_eq!(store.known_numbers(2, 8).unwrap(), [40]);
    }

    #[test]
    fn labels_follow_gmail_and_empty_ones_go() {
        let (_dir, _keys, mut store) = store();
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let raw = parse(&mail("a", ""));
        let first = names(&["\\Inbox", "Trip"]);
        store.add_message(&raw, arrived(2, 2, 7, 1), &first).unwrap();
        assert_eq!(labels(&store), "Trip \\Inbox");
        store
            .set_labels(2, 7, &[(1, names(&["Trip", "Work"])), (9, names(&["Lost"]))])
            .unwrap();
        assert_eq!(labels(&store), "Trip Work");
        assert_eq!(one::<i64>(&store, "SELECT count(*) FROM message_label"), 2);
        // The message arrives again without labels.
        store.add_message(&raw, arrived(2, 2, 7, 1), &[]).unwrap();
        assert_eq!(labels(&store), "");
    }

    #[test]
    fn an_account_that_is_being_removed_takes_nothing_from_sync() {
        let (_dir, _keys, mut store) = store();
        let id = add(&mut store, &with_file("a"), 7, 1);
        store
            .db
            .execute("UPDATE account SET removing = 1 WHERE id = 1", [])
            .unwrap();
        let read = Flags {
            seen: true,
            flagged: false,
            answered: false,
        };
        let old = OldAttachments {
            message: id,
            places: places(&store.db, id).unwrap(),
        };
        let refused = [
            store
                .add_message(&parse(&mail("b", "")), arrived(1, 1, 7, 2), &[])
                .map(drop),
            store.set_folders(1, &[]),
            store.set_uid_validity(1, 8).map(drop),
            store.finish_renumbering(1, 10).map(drop),
            store.set_flags(1, 7, &[(1, read)]).map(drop),
            store.set_labels(1, 7, &[]).map(drop),
            store.remove_numbers(1, 7, &[1]).map(drop),
            store.set_mod_seq(1, 7, 5),
            store.add_refused(1, 7, 2, 0),
            store.add_lost(1, 7, &[2], 0),
            store.set_synced(1, 5),
            store.set_problem(1, Some("offline")),
            store.remove_attachments(&old).map(drop),
        ];
        for result in refused {
            assert!(matches!(result, Err(MailError::Removing)), "{result:?}");
        }
        assert_eq!((messages(&store), files(&store)), (vec![id], 1));
        assert_eq!(store.folders(1).unwrap().len(), 1);
    }

    #[test]
    fn a_refused_message_is_remembered_until_it_arrives() {
        let (_dir, _keys, mut store) = store();
        store.add_refused(1, 7, 3, 10).unwrap();
        store.add_refused(1, 7, 3, 20).unwrap();
        store.add_refused(1, 7, 4, 20).unwrap();
        let three = Refused {
            server_uid: 3,
            tries: 2,
            last: 20,
        };
        // A time below zero is a try that the server did not answer. Those do not count once it does.
        for (time, tries) in [(-20, 1), (-21, 2), (22, 1), (23, 2)] {
            store.add_refused(1, 7, 6, time).unwrap();
            let refused = store.refused(1, 7).unwrap();
            assert_eq!((refused[2].tries, refused[2].last), (tries, time));
        }
        store.remove_numbers(1, 7, &[6]).unwrap();
        // One that was lost with its connection has no tries yet, and changes nothing that is known.
        store.add_lost(1, 7, &[3, 5], 30).unwrap();
        let refused = store.refused(1, 7).unwrap();
        assert_eq!((refused[0], refused[2].server_uid, refused[2].tries), (three, 5, 0));
        store.remove_numbers(1, 7, &[5]).unwrap();
        add(&mut store, &mail("a", ""), 7, 3);
        store.remove_numbers(1, 7, &[4]).unwrap();
        assert_eq!(store.refused(1, 7).unwrap(), []);
    }

    #[test]
    fn an_account_keeps_its_last_sync_and_problem() {
        let (_dir, _keys, mut store) = store();
        let state = |store: &Store| {
            let account = store.accounts().unwrap().remove(0);
            (account.id, account.last_sync, account.problem)
        };
        store.set_synced(1, 50).unwrap();
        store.set_problem(1, Some("offline")).unwrap();
        assert_eq!(state(&store), (1, Some(50), Some("offline".into())));
        store.set_synced(1, 60).unwrap();
        assert_eq!(state(&store), (1, Some(60), None));
    }

    /// Long enough that most of each text is on pages of its own.
    fn long(number: u32) -> Vec<u8> {
        let text = format!("line {number} of a long text. ").repeat(400);
        format!("Message-ID: <{number}@example.com>\r\nSubject: Long\r\n\r\n{text}").into_bytes()
    }

    /// The pages that hold the rest of long parts.
    fn long_pages(store: &Store) -> BTreeSet<i64> {
        let sql = "SELECT pageno FROM dbstat WHERE name = 'part' AND pagetype = 'overflow'";
        let mut pages = store.db.prepare(sql).unwrap();
        let numbers = pages.query_map([], |row| row.get(0)).unwrap();
        numbers.map(Result::unwrap).collect()
    }

    /// Changes one byte in each of these pages of a database that is closed.
    fn damage(dir: &Path, pages: &BTreeSet<i64>) {
        let file = dir.join("heron.db");
        let mut bytes = fs::read(&file).unwrap();
        for &page in pages {
            bytes[(page as usize - 1) * 4096 + 2000] ^= 1;
        }
        fs::write(file, bytes).unwrap();
    }

    #[test]
    fn one_damaged_message_of_sixty_is_set_apart_and_comes_back() {
        let (dir, keys, mut store) = store();
        let (mut ids, mut pages) = (vec![], BTreeSet::new());
        for number in 1..=60 {
            let before = long_pages(&store);
            ids.push(add(&mut store, &long(number), 7, number));
            if number == 30 {
                pages = long_pages(&store).difference(&before).copied().collect();
            }
        }
        assert!(!pages.is_empty());
        let (victim, other) = (ids[29], ids[0]);
        let sql = "INSERT INTO history (message_id, what, why) VALUES (?1, 'sorted', 'test')";
        store.db.execute(sql, [victim]).unwrap();
        let conversation = format!("SELECT conversation_id FROM message WHERE id = {victim}");
        let before: i64 = one(&store, &conversation);
        drop(store);
        damage(dir.path(), &pages);

        let mut store = Store::open(dir.path(), &keys).unwrap();
        let error = store.message(victim).unwrap_err();
        assert!(
            matches!(error, MailError::MessageDamaged(id) if id == victim),
            "{error}"
        );
        assert!(store.is_damage(&error));
        // Nothing can be read until the database is opened again, and no other message is blamed for that.
        let next = store.message(other).unwrap_err();
        assert!(
            matches!(next, MailError::Database(_)) && store.is_damage(&next),
            "{next}"
        );
        store.reopen(&keys).unwrap();
        assert!(store.mark_damaged(victim).unwrap());
        for (number, &id) in (1..).zip(&ids) {
            if id == victim {
                assert!(matches!(store.message(id), Err(MailError::MessageDamaged(_))));
                assert!(matches!(store.original(id), Err(MailError::MessageDamaged(_))));
            } else {
                assert_eq!(store.original(id).unwrap(), long(number));
            }
        }

        // It is still known after a restart.
        drop(store);
        let mut store = Store::open(dir.path(), &keys).unwrap();
        let expected = Damaged {
            message: victim,
            places: vec![ServerPlace {
                folder: 1,
                uid_validity: Some(7),
                server_uid: 30,
            }],
        };
        assert_eq!(store.damaged(1).unwrap(), [expected]);
        assert_eq!(store.damaged(2).unwrap(), []);
        assert_eq!(add(&mut store, &long(30), 7, 30), victim);
        assert_eq!(store.damaged(1).unwrap(), []);
        assert_eq!(store.original(victim).unwrap(), long(30));
        assert_eq!(one::<i64>(&store, &conversation), before);
        assert_eq!(one::<i64>(&store, "SELECT message_id FROM history"), victim);
        // Removing it reads nothing of the damaged copy.
        assert_eq!(store.remove_numbers(1, 7, &[30]).unwrap(), 1);
        assert_eq!(messages(&store).len(), 59);
        assert_eq!(store.original(other).unwrap(), long(1));
    }

    #[test]
    fn a_marked_message_can_be_removed_without_reading_it() {
        let (dir, keys, mut store) = store();
        let id = add(&mut store, &long(1), 7, 1);
        let pages = long_pages(&store);
        drop(store);
        damage(dir.path(), &pages);
        let mut store = Store::open(dir.path(), &keys).unwrap();
        assert!(matches!(store.message(id), Err(MailError::MessageDamaged(_))));
        store.reopen(&keys).unwrap();
        assert!(store.mark_damaged(id).unwrap());
        assert_eq!(store.remove_numbers(1, 7, &[1]).unwrap(), 1);
        assert_eq!(messages(&store), [0_i64; 0]);
        assert_eq!(store.damaged(1).unwrap(), []);
    }

    #[test]
    fn damage_in_many_messages_is_wide() {
        let (dir, keys, mut store) = store();
        let ids: Vec<i64> = (1..=60)
            .map(|number| add(&mut store, &long(number), 7, number))
            .collect();
        let pages = long_pages(&store);
        drop(store);
        damage(dir.path(), &pages);
        let mut store = Store::open(dir.path(), &keys).unwrap();
        let mut narrow = 0;
        for id in ids {
            // A text never comes back changed without an error.
            let error = store.message(id).unwrap_err();
            assert!(
                matches!(error, MailError::MessageDamaged(found) if found == id),
                "{error}"
            );
            store.reopen(&keys).unwrap();
            if !store.mark_damaged(id).unwrap() {
                break;
            }
            narrow += 1;
        }
        assert_eq!(narrow, MOST_DAMAGED);
    }
}
