//! Messages, and their attachments, which are encrypted files of their own.

use crate::{
    is_damage, patiently,
    sync::{listed_once, numbered, set_labels, syncing},
    KeyError, Secret, Store,
};
use aws_lc_rs::aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM, NONCE_LEN};
use heron_core::{content, conversation_for, rebuild, Attachment, Lookup, Parsed, Part, Placement, Stored};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(crate) const FOLDER: &str = "attachments";

/// These never hold what was stored, because errors end up in logs.
#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error("there is no such message or attachment")]
    Unknown,
    /// It was removed because it is old, or something else deleted the file.
    #[error("the attachment is not on this computer")]
    NotKept,
    #[error("the file of the attachment is damaged")]
    Damaged,
    /// A page with the text of this message is damaged. The number is the message's id.
    #[error("the stored message is damaged")]
    MessageDamaged(i64),
    #[error("the account is being removed")]
    Removing,
    /// The folder has another UIDVALIDITY than the caller's numbers.
    #[error("the server numbered the folder again")]
    Renumbered,
    #[error("there is already an account with this address")]
    Taken,
    #[error("a message from Gmail needs its conversation id")]
    NoGmailId,
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error(transparent)]
    File(#[from] io::Error),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
}

impl MailError {
    pub fn is_disk_full(&self) -> bool {
        match self {
            MailError::File(error) => error.kind() == io::ErrorKind::StorageFull,
            MailError::Database(error) => error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull),
            _ => false,
        }
    }
}

/// Where a message is, and its state there.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub folder: i64,
    /// Its number in the folder on the server, if the server has it.
    pub server_uid: Option<u32>,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
}

/// What the server says about a message, beside its text.
#[derive(Debug, Clone, Copy)]
pub struct Arrived {
    pub account: i64,
    /// In seconds since 1970 in UTC.
    pub received: i64,
    /// Gmail's ids for the message and its conversation.
    pub gmail: Option<(u64, u64)>,
    /// The folder's UIDVALIDITY, which the number in `place` belongs to.
    pub uid_validity: Option<u32>,
    pub place: Place,
}

/// A message whose attachments are old enough to be removed, and where the server should still have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldAttachments {
    pub message: i64,
    pub places: Vec<ServerPlace>,
}

/// A number that a message has on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerPlace {
    pub folder: i64,
    pub uid_validity: Option<u32>,
    pub server_uid: u32,
}

/// Old enough, and with a copy on a server. A message that also waits to be sent there, such as a draft, is not in it.
const REMOVABLE: &str = "account.kind != 'local'
    AND EXISTS (SELECT 1 FROM place WHERE place.message_id = message.id AND server_uid IS NOT NULL)
    AND NOT EXISTS (SELECT 1 FROM place WHERE place.message_id = message.id AND server_uid IS NULL)
    AND NOT EXISTS (SELECT 1 FROM damaged WHERE damaged.message_id = message.id)";

/// Starts from the attachments, because most messages have none.
const HAS_FILES: &str =
    "message.id IN (SELECT part.message_id FROM attachment JOIN part ON part.id = part_id WHERE file IS NOT NULL)";

/// The conversations of messages that have an id, or name it. One of each is enough, because they were joined when they arrived.
const BY_MESSAGE_ID: &str =
    "SELECT * FROM (SELECT conversation_id FROM message WHERE account_id = ?1 AND message_id = ?2 LIMIT 1)
    UNION SELECT * FROM (SELECT conversation_id FROM reference JOIN message ON message.id = reference.message_id
    WHERE reference.account_id = ?1 AND refers_to = ?2 LIMIT 1)";

const PLACES: &str = "SELECT folder_id, uid_validity, server_uid FROM place CROSS JOIN folder ON folder.id = folder_id
    WHERE message_id = ?1 AND server_uid IS NOT NULL ORDER BY place.id";

/// Messages that wait to be found after a renumbering, and have the Message-ID or none, sender, date, size, and subject
/// of this one. Without a Message-ID, also the time of arrival. The copy of a message from a mailing list has more
/// headers, and so another size. With a Gmail id (?8), it can be in any folder, as long as it has no other Gmail id. One
/// that waits in All Mail can arrive in any folder, because the account may have left Gmail.
const RENUMBERED: &str =
    "SELECT message.id, message.id IN (SELECT message_id FROM damaged) FROM message CROSS JOIN renumbered
    ON renumbered.message_id = message.id AND (?8 OR renumbered.folder_id = ?1
      OR EXISTS (SELECT 1 FROM folder WHERE folder.id = renumbered.folder_id AND role = 'all'))
    WHERE message.account_id = ?2 AND message.message_id IS ?3 AND sender_address = ?4 AND sent IS ?5
      AND size = ?6 AND subject = ?7 AND (?3 IS NOT NULL OR received = ?9) AND (NOT ?8 OR gmail_id IS NULL)
    ORDER BY received = ?9 DESC, message.id";

impl Store {
    /// Stores a message with its attachments, its place, and in Gmail its labels, and finds its conversation. Returns
    /// its id. A message with a number on the server, or with a Gmail id, is not stored again, so a sync that was
    /// stopped can start over. Without either, it is a new one each time, because nothing says that it is the same.
    /// One that is marked as damaged gets its text again, and keeps its id, conversation, and history.
    pub fn add_message(&mut self, message: &Parsed, arrived: Arrived, labels: &[String]) -> Result<i64, MailError> {
        let gmail = syncing(&self.db, arrived.account)? == "gmail";
        if gmail && arrived.gmail.is_none() {
            return Err(MailError::NoGmailId);
        }
        let place = arrived.place;
        if place.server_uid.is_some() && numbered(&self.db, place.folder, arrived.uid_validity)? != arrived.account {
            return Err(MailError::Unknown);
        }
        let known = self.known(message, arrived)?;
        let text_needed = match known {
            Some((id, _)) => self.marked(id)?,
            None => true,
        };
        let folder = self.folder()?;
        // The files come first. If Heron stops before the database has them, they are leftovers, and nothing is missing.
        let (mut files, mut committing) = (vec![], false);
        let written = match text_needed {
            true => write_all(&folder, &message.stored, &mut files),
            false => Ok(()),
        };
        let result = written.and_then(|()| {
            let work = self.db.transaction()?;
            let mut old = vec![];
            let id = match known {
                Some((id, _)) => id,
                None => insert(&work, message, arrived)?,
            };
            if text_needed {
                old = insert_text(&work, id, message, &files)?;
            }
            if !matches!(known, Some((_, true))) {
                insert_place(&work, id, arrived)?;
            }
            // One that was found without its Gmail id gets it now, and so does its conversation.
            if let (Some(_), Some((gmail_id, thread))) = (known, arrived.gmail) {
                work.execute(
                    "UPDATE message SET gmail_id = ?2 WHERE id = ?1 AND gmail_id IS NULL",
                    [id, gmail_id as i64],
                )?;
                work.execute(
                    "UPDATE OR IGNORE conversation SET gmail_id = ?2
                     WHERE id = (SELECT conversation_id FROM message WHERE id = ?1) AND gmail_id IS NULL",
                    [id, thread as i64],
                )?;
            }
            // All Mail, Spam, and Trash of Gmail say all about where a message is, so no old place counts any more.
            let everywhere = gmail && keeps_labels(&work, place.folder)?;
            work.execute(
                "DELETE FROM renumbered WHERE message_id = ?2 AND (folder_id = ?1 OR ?3)",
                params![place.folder, id, everywhere],
            )?;
            work.execute(
                "DELETE FROM refused WHERE folder_id = ?1 AND server_uid = ?2",
                params![place.folder, place.server_uid],
            )?;
            // Folders beside All Mail give no labels, so none from there takes away what All Mail said.
            if gmail && (!labels.is_empty() || keeps_labels(&work, place.folder)?) {
                set_labels(&work, arrived.account, id, labels)?;
            }
            intact(&work)?;
            committing = true;
            work.commit()?;
            Ok((id, old))
        });
        match result {
            Ok((id, old)) => {
                // It has a new text, or no longer waits.
                self.texts.remove(&id);
                self.delete_files(old)?;
                Ok(id)
            }
            Err(error) => {
                // A commit that fails can still be in the log, and come back at the next start. Then the message needs
                // its files, which `remove_leftovers` must not take before that.
                self.unsure |= committing;
                if !committing {
                    for (name, _) in files.iter().flatten() {
                        let _ = fs::remove_file(folder.join(name));
                    }
                }
                Err(error)
            }
        }
    }

    /// The id of a message that is already stored, and whether it has this place.
    fn known(&mut self, message: &Parsed, arrived: Arrived) -> Result<Option<(i64, bool)>, MailError> {
        let place = arrived.place;
        let here = "SELECT message_id FROM place WHERE account_id = ?1 AND folder_id = ?2 AND server_uid = ?3";
        let here = self
            .db
            .query_row(here, params![arrived.account, place.folder, place.server_uid], |row| {
                row.get(0)
            });
        if let Some(id) = here.optional()? {
            return Ok(Some((id, true)));
        }
        if let Some((gmail_id, _)) = arrived.gmail {
            // Without a number, a folder holds a message once.
            let same = "SELECT id, ?3 IS NULL AND EXISTS (SELECT 1 FROM place
                WHERE message_id = message.id AND folder_id = ?4 AND server_uid IS NULL)
                FROM message WHERE account_id = ?1 AND gmail_id = ?2";
            let same = self.db.query_row(
                same,
                params![arrived.account, gmail_id as i64, place.server_uid, place.folder],
                |row| Ok((row.get(0)?, row.get(1)?)),
            );
            if let Some(found) = same.optional()? {
                return Ok(Some(found));
            }
        }
        if place.server_uid.is_none() {
            return Ok(None);
        }
        let waiting: Vec<(i64, bool)> = self
            .db
            .prepare_cached(RENUMBERED)?
            .query_map(
                params![
                    place.folder,
                    arrived.account,
                    message.message_id,
                    message.sender_address,
                    message.sent,
                    size(&message.stored) as i64,
                    message.subject,
                    arrived.gmail.is_some(),
                    arrived.received
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<Result<_, _>>()?;
        let new = digest(&message.stored);
        // Messages that are alike are taken one to one: one that is found no longer waits.
        for (id, damaged) in waiting {
            // The text of a damaged one cannot be compared, and this is how it comes back.
            if damaged {
                return Ok(Some((id, false)));
            }
            // Many can be alike in all but the text, so each text is read once, and not for every message that arrives.
            let old = match self.texts.get(&id) {
                Some(old) => *old,
                None => digest(&self.load(id, None)?),
            };
            self.texts.insert(id, old);
            if old == new && self.has_text(id, &message.stored)? {
                return Ok(Some((id, false)));
            }
        }
        Ok(None)
    }

    /// Whether the stored message is this one, byte for byte apart from what is in its attachments.
    // shortcut: attachments are compared by name, type, and size. Compare a digest of each when a server sends messages
    // that differ only inside one.
    fn has_text(&self, id: i64, new: &Stored) -> Result<bool, MailError> {
        let old = self.load(id, None)?;
        Ok(old.headers == new.headers
            && old.parts.len() == new.parts.len()
            && old.parts.iter().zip(&new.parts).all(|(old, new)| {
                (old.parent, &old.headers, &old.after) == (new.parent, &new.headers, &new.after)
                    && old.attachment == new.attachment
                    && (new.attachment.is_some() || old.body == new.body)
            }))
    }

    /// Whether the message waits for the server to send it again.
    fn marked(&self, id: i64) -> rusqlite::Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM damaged WHERE message_id = ?1)";
        self.db.query_row(sql, [id], |row| row.get(0))
    }

    /// Call this after the transaction that removed their rows. Their keys are gone, so nothing can read them any more.
    pub(crate) fn delete_files(&self, files: Vec<String>) -> Result<(), MailError> {
        if files.is_empty() {
            return Ok(());
        }
        let folder = self.folder()?;
        for file in files {
            // If another program holds one, it is a leftover.
            let _ = fs::remove_file(folder.join(file));
        }
        Ok(())
    }

    /// The folder with the attachments of this database. If a damaged database is set aside and a new one made, each keeps its own.
    pub(crate) fn folder(&self) -> Result<PathBuf, MailError> {
        let name = "SELECT value FROM setting WHERE key = 'attachment folder'";
        let name: String = self.db.query_row(name, [], |row| row.get(0))?;
        intact(&self.db)?;
        Ok(self.files.join(name))
    }

    /// The message in pieces, without the bytes of its attachments. Those come from `attachment`, so a file that is damaged or held
    /// by another program never hides the text.
    pub fn message(&self, id: i64) -> Result<Stored, MailError> {
        self.load(id, None)
    }

    /// The original bytes, or `NotKept` if they must come from the server.
    pub fn original(&self, id: i64) -> Result<Vec<u8>, MailError> {
        rebuild(&self.load(id, Some(&self.folder()?))?).ok_or(MailError::NotKept)
    }

    /// The decoded bytes of an attachment, which is the part at `position` in the message.
    pub fn attachment(&self, message: i64, position: usize) -> Result<Vec<u8>, MailError> {
        self.readable(message)?;
        blame(&self.db, message, self.decoded(message, position))
    }

    fn decoded(&self, message: i64, position: usize) -> Result<Vec<u8>, MailError> {
        let found = self
            .db
            .query_row(
                "SELECT CASE position WHEN 0 THEN head.headers ELSE part.headers END, file, key
                 FROM message JOIN head ON head.message_id = message.id
                 JOIN part ON part.message_id = message.id AND part.copy = head.copy
                 JOIN attachment ON part_id = part.id
                 WHERE message.id = ?1 AND position = ?2
                   AND head.copy = (SELECT max(copy) FROM head WHERE message_id = ?1)",
                params![message, position as i64],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        intact(&self.db)?;
        let (headers, file, key) = found.ok_or(MailError::Unknown)?;
        Ok(content(&headers, &read(&self.folder()?, file, key)?))
    }

    /// Messages received before `time` whose attachments can be removed, once the server confirms that it still has them.
    pub fn old_attachments(&self, time: i64) -> Result<Vec<OldAttachments>, MailError> {
        let mut messages = self.db.prepare(&format!(
            "SELECT message.id FROM message JOIN account ON account.id = message.account_id
             WHERE message.received < ?1 AND {REMOVABLE} AND {HAS_FILES} ORDER BY message.received, message.id"
        ))?;
        let ids = messages.query_map([time], |row| row.get(0))?;
        ids.map(|id| {
            let message = id?;
            Ok(OldAttachments {
                message,
                places: places(&self.db, message)?,
            })
        })
        .collect()
    }

    /// Call this only right after the server confirmed that it has the message in one of `old.places`. Nothing is removed if the
    /// message has moved since, or if this computer now has the only copy. Returns whether anything was removed.
    pub fn remove_attachments(&mut self, old: &OldAttachments) -> Result<bool, MailError> {
        let work = self.db.transaction()?;
        let account = work
            .query_row("SELECT account_id FROM message WHERE id = ?1", [old.message], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(account) = account else {
            return Ok(false);
        };
        syncing(&work, account)?;
        for place in &old.places {
            let sql = "SELECT uid_validity FROM folder WHERE id = ?1";
            let now = work.query_row(sql, [place.folder], |row| row.get::<_, Option<u32>>(0));
            if now.optional()?.is_some_and(|now| now != place.uid_validity) {
                return Err(MailError::Renumbered);
            }
        }
        let still: bool = work.query_row(
            &format!(
                "SELECT count(*) > 0 FROM message JOIN account ON account.id = message.account_id
                 WHERE message.id = ?1 AND {REMOVABLE}"
            ),
            [old.message],
            |row| row.get(0),
        )?;
        if !still || places(&work, old.message)? != old.places {
            return Ok(false);
        }
        let files: Vec<String> = work
            .prepare(
                "SELECT file FROM attachment JOIN part ON part_id = part.id WHERE message_id = ?1 AND file IS NOT NULL",
            )?
            .query_map([old.message], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        intact(&work)?;
        if files.is_empty() {
            return Ok(false);
        }
        work.execute(
            "UPDATE attachment SET file = NULL, key = NULL WHERE part_id IN (SELECT id FROM part WHERE message_id = ?1)",
            [old.message],
        )?;
        work.execute("UPDATE message SET changed = unixepoch() WHERE id = ?1", [old.message])?;
        work.commit()?;
        let folder = self.folder()?;
        // Nothing can read the files any more. If another program holds one, it is a leftover.
        for file in files {
            let _ = fs::remove_file(folder.join(file));
        }
        Ok(true)
    }

    /// Deletes the files of messages that are gone, and those of a message that was never finished. Returns how many.
    /// Does nothing after a commit that failed, until the database is opened again.
    pub fn remove_leftovers(&mut self) -> Result<usize, MailError> {
        if self.unsure {
            return Ok(0);
        }
        let entries = match fs::read_dir(self.folder()?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            entries => entries?,
        };
        let used: HashSet<String> = self
            .db
            .prepare("SELECT file FROM attachment WHERE file IS NOT NULL")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        // With a list that was cut short, files that messages need would be deleted.
        intact(&self.db)?;
        let mut removed = 0;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            // Only files with names that Heron makes.
            let ours = name.len() == 32 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            if ours && !used.contains(&name) && fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Fails before the text of a message is read, if it is known to be damaged, or if the database has to be opened
    /// again.
    fn readable(&self, id: i64) -> Result<(), MailError> {
        intact(&self.db)?;
        if self.marked(id)? {
            return Err(MailError::MessageDamaged(id));
        }
        Ok(())
    }

    pub(crate) fn headers(&self, id: i64) -> Result<Vec<u8>, MailError> {
        self.readable(id)?;
        let sql = "SELECT headers FROM head WHERE message_id = ?1 ORDER BY copy DESC LIMIT 1";
        let found = self
            .db
            .prepare_cached(sql)
            .and_then(|mut read| read.query_row([id], |row| row.get(0)).optional());
        let found = found.and_then(|headers: Option<Vec<u8>>| intact(&self.db).map(|()| headers));
        blame(&self.db, id, found.map_err(MailError::from))?.ok_or(MailError::Unknown)
    }

    fn load(&self, id: i64, files: Option<&Path>) -> Result<Stored, MailError> {
        #[cfg(test)]
        self.loads.set(self.loads.get() + 1);
        self.readable(id)?;
        blame(&self.db, id, self.pieces(id, files))
    }

    fn pieces(&self, id: i64, files: Option<&Path>) -> Result<Stored, MailError> {
        // Only the newest copy is read, because an older one can be damaged.
        let (copy, headers) = self
            .db
            .query_row(
                "SELECT copy, head.headers FROM message JOIN head ON head.message_id = message.id
                 WHERE message.id = ?1 ORDER BY copy DESC LIMIT 1",
                [id],
                |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(MailError::Unknown)?;
        let mut parts = self.db.prepare(
            "SELECT parent, headers, body, after, name, type, content_id, size, file, key
             FROM part LEFT JOIN attachment ON part_id = part.id WHERE message_id = ?1 AND copy = ?2 ORDER BY position",
        )?;
        let mut rows = parts.query([id, copy])?;
        let mut stored = Stored { headers, parts: vec![] };
        while let Some(row) = rows.next()? {
            let name: Option<String> = row.get(4)?;
            let body = match name {
                Some(_) => match files {
                    Some(folder) => Some(read(folder, row.get(8)?, row.get(9)?)?),
                    None => None,
                },
                None => row.get(2)?,
            };
            stored.parts.push(Part {
                parent: row.get::<_, Option<i64>>(0)?.map(|parent| parent as usize),
                headers: row.get(1)?,
                body,
                after: row.get(3)?,
                attachment: match name {
                    Some(name) => Some(Attachment {
                        name,
                        kind: row.get(5)?,
                        content_id: row.get(6)?,
                        size: row.get::<_, i64>(7)? as usize,
                    }),
                    None => None,
                },
            });
        }
        intact(&self.db)?;
        Ok(stored)
    }
}

/// SQLCipher blanks a damaged page, and SQLite can take that for the normal end of a long text. Call this after reading one.
pub(crate) fn intact(db: &Connection) -> rusqlite::Result<()> {
    let status: String = db.query_row("PRAGMA cipher_status", [], |row| row.get(0))?;
    if status == "1" {
        return Ok(());
    }
    let damaged = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
    Err(rusqlite::Error::SqliteFailure(damaged, None))
}

/// Names the message when reading or deleting its text found damage, so that it can be marked.
fn blame<T>(db: &Connection, message: i64, result: Result<T, MailError>) -> Result<T, MailError> {
    result.map_err(|error| match error {
        MailError::Database(ref cause) if is_damage(cause) => MailError::MessageDamaged(message),
        _ if intact(db).is_err() => MailError::MessageDamaged(message),
        error => error,
    })
}

/// Deletes a message, and adds the names of its files to `files`. The text of one that is marked as damaged is not
/// touched.
pub(crate) fn delete_message(work: &Connection, id: i64, files: &mut Vec<String>) -> Result<(), MailError> {
    intact(work)?;
    let done = delete_rows(work, id, files);
    blame(work, id, done)
}

fn delete_rows(work: &Connection, id: i64, files: &mut Vec<String>) -> Result<(), MailError> {
    files.extend(file_names(work, id)?);
    // Also those of damaged parts, which stay.
    work.prepare_cached(DELETE_ATTACHMENTS)?.execute([id])?;
    work.prepare_cached("DELETE FROM message WHERE id = ?1")?
        .execute([id])?;
    Ok(intact(work)?)
}

const DELETE_ATTACHMENTS: &str = "DELETE FROM attachment WHERE part_id IN (SELECT id FROM part WHERE message_id = ?1)";

/// The files of a message. The parts themselves are not read, only their index.
fn file_names(db: &Connection, id: i64) -> rusqlite::Result<Vec<String>> {
    db.prepare_cached(
        "SELECT file FROM attachment WHERE part_id IN (SELECT id FROM part WHERE message_id = ?1) AND file IS NOT NULL",
    )?
    .query_map([id], |row| row.get(0))?
    .collect()
}

/// The name of the file and its key, for each part that is an attachment.
type Files = Vec<Option<(String, Secret)>>;

fn write_all(folder: &Path, message: &Stored, files: &mut Files) -> Result<(), MailError> {
    for part in &message.parts {
        files.push(None);
        if let (Some(_), Some(body)) = (&part.attachment, &part.body) {
            let name: String = Secret::random()?.bytes()[..16]
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let key = Secret::random()?;
            // Listed before it is written, so that one written halfway is removed too.
            *files.last_mut().unwrap() = Some((name.clone(), key.clone()));
            write(folder, &name, &key, body)?;
        }
    }
    Ok(())
}

/// A random nonce, and then the encrypted bytes with their check. The name is part of the check, so files cannot be swapped.
fn write(folder: &Path, name: &str, key: &Secret, body: &[u8]) -> Result<(), MailError> {
    let cipher = RandomizedNonceKey::new(&AES_256_GCM, key.bytes()).map_err(|_| KeyError::Damaged)?;
    let mut bytes = body.to_vec();
    let nonce = cipher
        .seal_in_place_append_tag(Aad::from(name.as_bytes()), &mut bytes)
        .map_err(|_| KeyError::Random)?;
    fs::create_dir_all(folder)?;
    let mut file = patiently(|| File::create_new(folder.join(name)))?;
    file.write_all(nonce.as_ref())?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(())
}

fn read(folder: &Path, name: Option<String>, key: Option<Vec<u8>>) -> Result<Vec<u8>, MailError> {
    let (Some(name), Some(key)) = (name, key.map(Secret::new)) else {
        return Err(MailError::NotKept);
    };
    let path = folder.join(&name);
    let mut bytes = match fs::exists(&path)? {
        true => patiently(|| fs::read(&path))?,
        false => return Err(MailError::NotKept),
    };
    let cipher = RandomizedNonceKey::new(&AES_256_GCM, key.bytes()).map_err(|_| MailError::Damaged)?;
    let (nonce, sealed) = bytes.split_at_mut_checked(NONCE_LEN).ok_or(MailError::Damaged)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| MailError::Damaged)?;
    let body = cipher
        .open_in_place(nonce, Aad::from(name.as_bytes()), sealed)
        .map_err(|_| MailError::Damaged)?;
    Ok(body.to_vec())
}

fn insert(work: &Transaction, message: &Parsed, arrived: Arrived) -> Result<i64, MailError> {
    let gmail_id = arrived.gmail.map(|(_, conversation)| conversation);
    let account = Account {
        db: work,
        id: arrived.account,
    };
    let conversation = match conversation_for(message, gmail_id, &account)? {
        Placement::New => {
            work.execute(
                "INSERT INTO conversation (account_id, gmail_id) VALUES (?1, ?2)",
                params![arrived.account, gmail_id.map(|id| id as i64)],
            )?;
            work.last_insert_rowid()
        }
        Placement::Existing(id) => id,
        Placement::Join { keep, others } => {
            listed_once(work, || {
                for other in others {
                    work.execute(
                        "UPDATE message SET conversation_id = ?1, changed = unixepoch() WHERE conversation_id = ?2",
                        [keep, other],
                    )?;
                    work.execute("DELETE FROM conversation WHERE id = ?1", [other])?;
                }
                Ok::<_, MailError>(())
            })?;
            keep
        }
    };
    work.execute(
        "UPDATE conversation SET changed = unixepoch() WHERE id = ?1",
        [conversation],
    )?;
    work.execute(
        "INSERT INTO message (account_id, conversation_id, gmail_id, message_id, received, sent, sender_name, sender_address, subject, preview, size, cut_off, headers)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, x'')",
        params![
            arrived.account,
            conversation,
            arrived.gmail.map(|(id, _)| id as i64),
            message.message_id,
            arrived.received,
            message.sent,
            message.sender_name,
            message.sender_address,
            message.subject,
            message.preview,
            size(&message.stored) as i64,
            message.cut_off,
        ],
    )?;
    let id = work.last_insert_rowid();
    for refers_to in &message.references {
        work.execute(
            "INSERT INTO reference VALUES (?1, ?2, ?3)",
            params![arrived.account, id, refers_to],
        )?;
    }
    Ok(id)
}

/// Messages with other digests have other texts. Only for this run of Heron.
fn digest(message: &Stored) -> u64 {
    let mut digest = DefaultHasher::new();
    message.headers.hash(&mut digest);
    for part in message.parts.iter().filter(|part| part.attachment.is_none()) {
        part.body.hash(&mut digest);
    }
    digest.finish()
}

fn size(message: &Stored) -> usize {
    let parts = message.parts.iter();
    let parts = parts.map(|part| part.headers.len() + part.body.as_ref().map_or(0, Vec::len) + part.after.len());
    message.headers.len() + parts.sum::<usize>()
}

/// Stores the text of a new message, or of a damaged one again, beside the copy that cannot be read. Returns the files
/// that the old copy had.
fn insert_text(work: &Transaction, id: i64, message: &Parsed, files: &Files) -> Result<Vec<String>, MailError> {
    // From the index alone.
    let last = "SELECT max(copy) FROM head WHERE message_id = ?1";
    let last: Option<i64> = work.query_row(last, [id], |row| row.get(0))?;
    let copy = last.map_or(0, |last| last + 1);
    let mut old = vec![];
    if last.is_some() {
        old = file_names(work, id)?;
        work.execute(DELETE_ATTACHMENTS, [id])?;
        work.execute(
            "UPDATE message SET size = ?2, cut_off = ?3, changed = unixepoch() WHERE id = ?1",
            params![id, size(&message.stored) as i64, message.cut_off],
        )?;
        work.execute("DELETE FROM damaged WHERE message_id = ?1", [id])?;
    }
    work.execute(
        "INSERT INTO head VALUES (?1, ?2, ?3)",
        params![id, copy, message.stored.headers],
    )?;
    for (position, (part, file)) in message.stored.parts.iter().zip(files).enumerate() {
        let body = part.body.as_ref().filter(|_| part.attachment.is_none());
        work.execute(
            "INSERT INTO part (message_id, position, parent, headers, body, after, copy)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                position as i64,
                part.parent.map(|parent| parent as i64),
                part.headers,
                body,
                part.after,
                copy
            ],
        )?;
        if let Some(about) = &part.attachment {
            work.execute(
                "INSERT INTO attachment (part_id, name, type, content_id, size, file, key) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    work.last_insert_rowid(),
                    about.name,
                    about.kind,
                    about.content_id,
                    about.size as i64,
                    file.as_ref().map(|(name, _)| name),
                    file.as_ref().map(|(_, key)| key.bytes()),
                ],
            )?;
        }
    }
    Ok(old)
}

/// Whether a message from the folder comes with all its labels, as those of Gmail do that has All Mail.
fn keeps_labels(db: &Connection, folder: i64) -> rusqlite::Result<bool> {
    let sql = "SELECT coalesce(role, '') IN ('all', 'spam', 'trash') FROM folder WHERE id = ?1";
    db.query_row(sql, [folder], |row| row.get(0))
}

fn insert_place(db: &Connection, message: i64, arrived: Arrived) -> rusqlite::Result<()> {
    let place = arrived.place;
    db.execute(
        "INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            arrived.account,
            place.folder,
            place.server_uid,
            message,
            arrived.received,
            place.seen,
            place.flagged,
            place.answered
        ],
    )?;
    Ok(())
}

pub(crate) fn places(db: &Connection, message: i64) -> rusqlite::Result<Vec<ServerPlace>> {
    db.prepare_cached(PLACES)?
        .query_map([message], |row| {
            Ok(ServerPlace {
                folder: row.get(0)?,
                uid_validity: row.get(1)?,
                server_uid: row.get(2)?,
            })
        })?
        .collect()
}

/// The conversations of one account.
struct Account<'a> {
    db: &'a Connection,
    id: i64,
}

impl Lookup for Account<'_> {
    type Error = rusqlite::Error;

    fn by_gmail_id(&self, id: u64) -> rusqlite::Result<Option<i64>> {
        self.db
            .prepare_cached("SELECT id FROM conversation WHERE account_id = ?1 AND gmail_id = ?2")?
            .query_row([self.id, id as i64], |row| row.get(0))
            .optional()
    }

    fn by_message_ids(&self, ids: &[&str]) -> rusqlite::Result<Vec<i64>> {
        let mut find = self.db.prepare_cached(BY_MESSAGE_ID)?;
        let mut found = BTreeSet::new();
        for id in ids {
            for conversation in find.query_map(params![self.id, id], |row| row.get(0))? {
                found.insert(conversation?);
            }
        }
        Ok(found.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryKeys;
    use heron_core::parse;

    const DAY: i64 = 24 * 60 * 60;
    const PDF: &str = "JVBERi1tb25nb29zZQ==";

    /// Account 1 has a server, account 2 is Gmail, and account 3 is "On this computer". Each has one folder with the same id.
    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemoryKeys::default()).unwrap();
        for (id, kind) in [(1, "imap"), (2, "gmail"), (3, "local")] {
            store
                .db
                .execute_batch(&format!(
                    "INSERT INTO account (id, position, name, address, kind, servers) VALUES ({id}, {id}, 'Studio', 'sam@example.com', '{kind}', '{{}}');
                     INSERT INTO folder (id, account_id, path, role) VALUES ({id}, {id}, 'INBOX', 'inbox');"
                ))
                .unwrap();
        }
        (dir, store)
    }

    fn with_pdf(id: &str, more: &str) -> Vec<u8> {
        format!("Message-ID: <{id}@x>\r\n{more}Subject: Report\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\nSee below\r\n--b\r\nContent-Type: application/pdf; name=\"zanzibar.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{PDF}\r\n--b--\r\n").into_bytes()
    }

    /// In the only folder of the account, and not on the server.
    fn arrived(account: i64, received: i64) -> Arrived {
        let place = Place {
            folder: account,
            server_uid: None,
            seen: false,
            flagged: false,
            answered: false,
        };
        Arrived {
            account,
            received,
            gmail: (account == 2).then_some((received as u64, u64::MAX)),
            uid_validity: None,
            place,
        }
    }

    fn add(store: &mut Store, account: i64, raw: &[u8], received: i64) -> i64 {
        store.add_message(&parse(raw), arrived(account, received), &[]).unwrap()
    }

    /// The same, and on the server.
    fn add_at(store: &mut Store, account: i64, raw: &[u8], received: i64, server_uid: u32) -> i64 {
        let mut arrived = arrived(account, received);
        arrived.place.server_uid = Some(server_uid);
        store.add_message(&parse(raw), arrived, &[]).unwrap()
    }

    fn put(store: &Store, account: i64, message: i64, server_uid: Option<u32>) {
        let sql = "INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered) VALUES (?1, ?1, ?2, ?3, 0, 0, 0, 0)";
        store.db.execute(sql, params![account, server_uid, message]).unwrap();
    }

    fn at(folder: i64, server_uid: u32) -> ServerPlace {
        ServerPlace {
            folder,
            uid_validity: None,
            server_uid,
        }
    }

    fn conversation(store: &Store, message: i64) -> i64 {
        let sql = "SELECT conversation_id FROM message WHERE id = ?1";
        store.db.query_row(sql, [message], |row| row.get(0)).unwrap()
    }

    fn files(store: &Store) -> Vec<std::path::PathBuf> {
        fs::read_dir(store.folder().unwrap()).map_or(vec![], |all| all.map(|entry| entry.unwrap().path()).collect())
    }

    #[test]
    fn a_message_comes_back_exactly_and_its_attachment_is_unreadable_on_disk() {
        let (dir, mut store) = store();
        let raw = with_pdf("a", "");
        let id = add(&mut store, 1, &raw, 0);
        let mut without = parse(&raw).stored;
        without.parts[2].body = None;
        assert_eq!(store.message(id).unwrap(), without);
        assert_eq!(store.original(id).unwrap(), raw);
        assert_eq!(store.attachment(id, 2).unwrap(), b"%PDF-mongoose");
        assert!(matches!(store.attachment(id, 1), Err(MailError::Unknown)));
        let mut all = files(&store);
        assert_eq!(all.len(), 1);
        all.extend(["heron.db", "heron.db-wal"].map(|name| dir.path().join(name)));
        for path in all {
            let bytes = fs::read(&path).unwrap();
            for text in ["zanzibar", "%PDF", "mongoose", &PDF[..8], "See below"] {
                assert!(!path.to_string_lossy().contains(text));
                assert!(
                    !bytes.windows(text.len()).any(|window| window == text.as_bytes()),
                    "{text} is in {path:?}"
                );
            }
        }
    }

    #[test]
    fn a_message_that_is_only_an_attachment_can_be_opened() {
        let (_dir, mut store) = store();
        let raw = format!("Content-Type: application/pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n{PDF}");
        let id = add(&mut store, 1, raw.as_bytes(), 0);
        assert_eq!(store.attachment(id, 0).unwrap(), b"%PDF-mongoose");
        assert_eq!(store.original(id).unwrap(), raw.as_bytes());
    }

    #[test]
    fn a_damaged_missing_or_swapped_file_is_noticed() {
        let (_dir, mut store) = store();
        let first = add(&mut store, 1, &with_pdf("a", ""), 0);
        let path = files(&store).remove(0);
        let good = fs::read(&path).unwrap();
        let mut bad = good.clone();
        *bad.last_mut().unwrap() ^= 1;
        for bytes in [&bad[..], &good[..20], &good[..5], &[]] {
            fs::write(&path, bytes).unwrap();
            assert!(matches!(store.attachment(first, 2), Err(MailError::Damaged)));
            assert!(matches!(store.original(first), Err(MailError::Damaged)));
            assert_eq!(
                store.message(first).unwrap().parts[1].body.as_deref(),
                Some(&b"See below"[..])
            );
        }
        let second = add(&mut store, 1, &with_pdf("b", ""), 0);
        let other = files(&store).into_iter().find(|file| *file != path).unwrap();
        fs::copy(&other, &path).unwrap();
        assert!(matches!(store.attachment(first, 2), Err(MailError::Damaged)));
        assert!(store.attachment(second, 2).is_ok());
        fs::remove_file(&path).unwrap();
        assert!(matches!(store.original(first), Err(MailError::NotKept)));
    }

    #[test]
    fn conversations_join_and_never_cross_accounts() {
        let (_dir, mut store) = store();
        let first = add(&mut store, 1, &with_pdf("a", ""), 1);
        let second = add(&mut store, 1, &with_pdf("b", ""), 2);
        let elsewhere = add(&mut store, 3, &with_pdf("a", ""), 3);
        assert_ne!(conversation(&store, first), conversation(&store, second));
        let late = add(&mut store, 1, &with_pdf("c", "References: <a@x> <b@x>\r\n"), 4);
        let kept = conversation(&store, first);
        assert_eq!([second, late].map(|id| conversation(&store, id)), [kept, kept]);
        assert_ne!(conversation(&store, elsewhere), kept);
        // A reply in one account does not pull in what another account's reply refers to.
        let reply = add(&mut store, 3, &with_pdf("d", "References: <z@x>\r\n"), 4);
        let other = add(&mut store, 1, &with_pdf("e", "References: <z@x>\r\n"), 4);
        assert_ne!(conversation(&store, reply), conversation(&store, other));
        let count: i64 = store
            .db
            .query_row("SELECT count(*) FROM conversation", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 4);
        // Gmail's largest possible id, which is negative in the database.
        let one = add(&mut store, 2, &with_pdf("a", ""), 5);
        let two = add(&mut store, 2, &with_pdf("d", ""), 6);
        assert_eq!(conversation(&store, one), conversation(&store, two));
        let without_id = Arrived {
            gmail: None,
            ..arrived(2, 7)
        };
        assert!(matches!(
            store.add_message(&parse(b""), without_id, &[]),
            Err(MailError::NoGmailId)
        ));
    }

    #[test]
    fn old_attachments_go_only_when_the_server_has_the_message() {
        let (_dir, mut store) = store();
        let now = 1000 * DAY;
        let old = now - 91 * DAY;
        let raw = with_pdf("a", "");
        let on_server = add_at(&mut store, 1, &raw, old, 5);
        let recent = add_at(&mut store, 1, &raw, now - 89 * DAY, 6);
        // A draft that waits to be uploaded, mail kept on this computer, and a message that is in no folder.
        let draft = add(&mut store, 1, &raw, old);
        let local = add_at(&mut store, 3, &raw, old, 7);
        let nowhere = add(&mut store, 1, &raw, old);
        store
            .db
            .execute("DELETE FROM place WHERE message_id = ?1", [nowhere])
            .unwrap();
        // On the server, with a new place that is not sent there yet.
        let moving = add_at(&mut store, 1, &raw, old, 8);
        put(&store, 1, moving, None);

        let found = store.old_attachments(now - 90 * DAY).unwrap();
        let expected = OldAttachments {
            message: on_server,
            places: vec![at(1, 5)],
        };
        assert_eq!(found, std::slice::from_ref(&expected));
        // Even when asked, the only copy is never removed.
        for message in [draft, local, nowhere, moving] {
            let places = places(&store.db, message).unwrap();
            assert!(!store.remove_attachments(&OldAttachments { message, places }).unwrap());
        }
        // The server answered for a place where the message no longer is.
        store
            .db
            .execute("UPDATE place SET server_uid = 9 WHERE message_id = ?1", [on_server])
            .unwrap();
        assert!(!store.remove_attachments(&expected).unwrap());
        assert_eq!(files(&store).len(), 6);

        let confirmed = store.old_attachments(now - 90 * DAY).unwrap().remove(0);
        assert!(store.remove_attachments(&confirmed).unwrap());
        assert_eq!(files(&store).len(), 5);
        assert!(matches!(store.attachment(on_server, 2), Err(MailError::NotKept)));
        assert!(matches!(store.original(on_server), Err(MailError::NotKept)));
        let mut rest = parse(&raw).stored;
        rest.parts[2].body = None;
        assert_eq!(store.message(on_server).unwrap(), rest);
        assert_eq!(store.old_attachments(now - 90 * DAY).unwrap(), []);
        for message in [recent, draft, local, nowhere, moving] {
            assert_eq!(store.original(message).unwrap(), raw);
        }
    }

    #[test]
    fn a_message_that_cannot_be_stored_leaves_nothing() {
        let (_dir, mut store) = store();
        let message = parse(&with_pdf("a", ""));
        // The folder of another account.
        let mut wrong = arrived(1, 1);
        wrong.place.folder = 2;
        assert!(matches!(
            store.add_message(&message, wrong, &[]),
            Err(MailError::Database(_))
        ));
        let unknown = Arrived { account: 9, ..wrong };
        assert!(matches!(
            store.add_message(&message, unknown, &[]),
            Err(MailError::Unknown)
        ));
        let count = "SELECT (SELECT count(*) FROM message) + (SELECT count(*) FROM conversation)";
        let count: i64 = store.db.query_row(count, [], |row| row.get(0)).unwrap();
        assert_eq!((files(&store).len(), count), (0, 0));
    }

    #[test]
    fn a_commit_that_fails_keeps_the_files() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let mut store = Store::open(dir.path(), &keys).unwrap();
        store
            .db
            .execute_batch(
                "INSERT INTO account (id, position, name, address, kind, servers) VALUES (1, 1, 'Studio', 'sam@example.com', 'imap', '{}');
                 INSERT INTO folder (id, account_id, path, role) VALUES (1, 1, 'INBOX', 'inbox');",
            )
            .unwrap();
        // A check that SQLite makes only at the commit.
        store
            .db
            .execute_batch(
                "CREATE TEMP TABLE wanted (id INTEGER PRIMARY KEY);
                 CREATE TEMP TABLE missing (id REFERENCES wanted DEFERRABLE INITIALLY DEFERRED);
                 CREATE TEMP TRIGGER refuse AFTER INSERT ON place BEGIN INSERT INTO missing VALUES (1); END;",
            )
            .unwrap();
        let message = parse(&with_pdf("a", ""));
        assert!(matches!(
            store.add_message(&message, arrived(1, 1), &[]),
            Err(MailError::Database(_))
        ));
        assert_eq!(files(&store).len(), 1);
        // The log could still bring it back, so nothing is a leftover yet.
        assert_eq!(store.remove_leftovers().unwrap(), 0);
        assert_eq!(files(&store).len(), 1);
        // Opened again, and it did not come back.
        store.reopen(&keys).unwrap();
        assert_eq!(store.remove_leftovers().unwrap(), 1);
    }

    #[test]
    fn a_damaged_page_of_a_long_text_is_noticed() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let mut store = Store::open(dir.path(), &keys).unwrap();
        store
            .db
            .execute_batch(
                "INSERT INTO account (id, position, name, address, kind, servers) VALUES (1, 1, 'Studio', 'sam@example.com', 'imap', '{}');
                 INSERT INTO folder (id, account_id, path, role) VALUES (1, 1, 'INBOX', 'inbox');",
            )
            .unwrap();
        let raw = format!("Subject: Long\r\n\r\n{}", "x".repeat(9000));
        let id = add(&mut store, 1, raw.as_bytes(), 0);
        let last = "SELECT pageno FROM dbstat WHERE name = 'part' AND pagetype = 'overflow' ORDER BY path DESC LIMIT 1";
        let page: i64 = store.db.query_row(last, [], |row| row.get(0)).unwrap();
        drop(store);
        let file = dir.path().join("heron.db");
        let mut bytes = fs::read(&file).unwrap();
        bytes[(page as usize - 1) * 4096 + 2000] ^= 1;
        fs::write(&file, bytes).unwrap();
        let store = Store::open(dir.path(), &keys).unwrap();
        let result = store.original(id);
        assert!(
            matches!(result, Err(MailError::MessageDamaged(found)) if found == id),
            "{:?}",
            result.map(|bytes| bytes.len())
        );
    }

    #[test]
    fn a_message_that_arrives_again_is_not_stored_twice() {
        let (_dir, mut store) = store();
        store
            .db
            .execute("INSERT INTO folder (id, account_id, path) VALUES (4, 2, 'Trash')", [])
            .unwrap();
        let raw = with_pdf("a", "");
        let first = add_at(&mut store, 1, &raw, 1, 5);
        assert_eq!(add_at(&mut store, 1, &raw, 1, 5), first);
        // The same bytes under another number are another copy, as the server has two.
        assert_ne!(add_at(&mut store, 1, &raw, 1, 6), first);
        let gmail = add_at(&mut store, 2, &raw, 1, 5);
        let mut trash = arrived(2, 1);
        trash.place = Place {
            folder: 4,
            server_uid: Some(9),
            seen: true,
            ..trash.place
        };
        for _ in 0..2 {
            assert_eq!(store.add_message(&parse(&raw), trash, &[]).unwrap(), gmail);
        }
        assert_eq!(places(&store.db, gmail).unwrap(), [at(2, 5), at(4, 9)]);
        assert_eq!(files(&store).len(), 3);
    }

    #[test]
    fn a_message_without_a_number_has_one_place_in_a_folder_only_with_a_gmail_id() {
        let (_dir, mut store) = store();
        let raw = with_pdf("a", "");
        let gmail = add(&mut store, 2, &raw, 1);
        assert_eq!(add(&mut store, 2, &raw, 1), gmail);
        assert_ne!(add(&mut store, 1, &raw, 1), add(&mut store, 1, &raw, 1));
        let sql = "SELECT count(*) FROM place WHERE message_id = ?1";
        let count: i64 = store.db.query_row(sql, [gmail], |row| row.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn a_new_database_leaves_the_attachments_of_the_old_one() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let folder = Store::open(dir.path(), &keys).unwrap().folder().unwrap();
        let theirs = folder.join("0123456789abcdef0123456789abcdef");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&theirs, "x").unwrap();
        fs::rename(dir.path().join("heron.db"), dir.path().join("aside.db")).unwrap();
        assert_eq!(Store::open(dir.path(), &keys).unwrap().remove_leftovers().unwrap(), 0);
        assert!(theirs.exists());
    }

    /// In a first sync, the newest message arrives first, so the replies are here before the original.
    #[test]
    fn a_message_joins_every_reply_that_was_here_before_it() {
        let (_dir, mut store) = store();
        let reply = |id: &str| with_pdf(id, "In-Reply-To: <a@x>\r\n");
        let one = add(&mut store, 1, &reply("b"), 3);
        let two = add(&mut store, 1, &reply("c"), 2);
        assert_eq!(conversation(&store, one), conversation(&store, two));
        // Three that have nothing in common yet.
        let apart = ["d", "e", "f"].map(|id| add(&mut store, 1, &with_pdf(id, ""), 4));
        let newest = add(
            &mut store,
            1,
            &with_pdf("g", "References: <d@x> <e@x> <f@x> <b@x>\r\n"),
            5,
        );
        let kept = conversation(&store, newest);
        assert_eq!(apart.map(|id| conversation(&store, id)), [kept; 3]);
        assert_eq!([one, two].map(|id| conversation(&store, id)), [kept; 2]);
        let original = add(&mut store, 1, &with_pdf("a", ""), 1);
        assert_eq!(conversation(&store, original), kept);
        // Both kinds of numbers are never used again.
        let counted = "SELECT count(*) FROM sqlite_sequence WHERE name IN ('conversation', 'message')";
        assert_eq!(store.db.query_row(counted, [], |row| row.get::<_, i64>(0)).unwrap(), 2);
        let last: i64 = store
            .db
            .query_row(
                "SELECT max(seq) FROM sqlite_sequence WHERE name = 'conversation'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let new = add(&mut store, 1, &with_pdf("z", ""), 9);
        assert!(conversation(&store, new) > last);
    }

    #[test]
    fn everything_about_a_message_is_stored() {
        let (_dir, mut store) = store();
        let raw = String::from_utf8(with_pdf(
            "a",
            "From: Ana <ana@example.com>\r\nDate: Tue, 1 Dec 2026 10:00:00 +0200\r\n",
        ))
        .unwrap();
        let raw = raw.replace(
            "Content-Type: application/pdf",
            "Content-ID: <pic@x>\r\nContent-Type: application/pdf",
        );
        for (number, state) in [
            (1, [true, false, false]),
            (2, [false, true, false]),
            (3, [false, false, true]),
        ] {
            let mut about = arrived(1, 77);
            about.place = Place {
                folder: 1,
                server_uid: Some(number),
                seen: state[0],
                flagged: state[1],
                answered: state[2],
            };
            let id = store.add_message(&parse(raw.as_bytes()), about, &[]).unwrap();
            let found = store.db.query_row(
                "SELECT json_array(message.message_id, message.received, place.received, sent, sender_name, sender_address, subject, preview, size, seen, flagged, answered)
                 FROM message JOIN place ON place.message_id = message.id WHERE message.id = ?1",
                [id], |row| row.get::<_, String>(0)).unwrap();
            let [seen, flagged, answered] = state.map(u8::from);
            assert_eq!(found, format!("[\"a@x\",77,77,1796112000,\"Ana\",\"ana@example.com\",\"Report\",\"See below\",{},{seen},{flagged},{answered}]", raw.len()));
            let part: String = store.db.query_row(
                "SELECT json_array(name, type, content_id, size, body IS NULL) FROM attachment JOIN part ON part_id = part.id WHERE part.message_id = ?1",
                [id], |row| row.get(0)).unwrap();
            assert_eq!(part, "[\"zanzibar.pdf\",\"application/pdf\",\"pic@x\",13,1]");
        }
    }

    /// Without its index, each of these reads far more than it needs.
    #[test]
    fn every_lookup_uses_its_index() {
        let (_dir, store) = store();
        let removable = format!("SELECT message.id FROM message JOIN account ON account.id = message.account_id WHERE message.id = 1 AND {REMOVABLE}");
        for (sql, expected) in [
            (
                BY_MESSAGE_ID,
                &[
                    "message_by_message_id (account_id=? AND message_id=?)",
                    "reference_by_target (refers_to=? AND account_id=?)",
                ][..],
            ),
            // What deleting a message does with its references.
            (
                "DELETE FROM reference WHERE message_id = 1 AND account_id = 1",
                &["PRIMARY KEY (message_id=?)"],
            ),
            (PLACES, &["place_of_message (message_id=?)"]),
            (
                "SELECT message_id FROM place WHERE folder_id = 1 ORDER BY received DESC",
                &["place_newest (folder_id=?)"],
            ),
            (
                &removable,
                &["message USING INTEGER PRIMARY KEY (rowid=?)", "(message_id=?)"],
            ),
        ] {
            let mut plan = store
                .db
                .prepare(&format!(
                    "EXPLAIN QUERY PLAN {}",
                    sql.replace("?1", "1").replace("?2", "'a'")
                ))
                .unwrap();
            let steps: Vec<String> = plan
                .query_map([], |row| row.get(3))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            for part in expected {
                assert!(
                    steps.iter().any(|step| step.contains(part)),
                    "{part} is not in {steps:#?}"
                );
            }
            assert!(
                !steps.iter().any(|step| step.starts_with("SCAN")
                    && ["message", "place", "part", "attachment", "reference"]
                        .iter()
                        .any(|table| step.contains(&format!("SCAN {table}")))),
                "{steps:#?}"
            );
            assert!(
                !steps.iter().any(|step| step.contains("TEMP B-TREE FOR ORDER BY")) || !sql.ends_with("DESC"),
                "{steps:#?}"
            );
        }
    }

    /// Each of these once read every message of the account, which takes seconds with 100,000 of them.
    #[test]
    fn nothing_reads_every_message() {
        let (_dir, store) = store();
        let old =
            format!("SELECT message.id FROM message JOIN account ON account.id = message.account_id WHERE {REMOVABLE} AND {HAS_FILES}");
        for sql in ["DELETE FROM conversation WHERE id = 1", &old] {
            let mut plan = store.db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let steps = plan.query_map([], |row| row.get::<_, String>(3)).unwrap();
            for step in steps.map(Result::unwrap) {
                let all = step.starts_with("SCAN message") || step.contains("message_by_message_id");
                assert!(!all, "{step}");
            }
        }
    }

    #[test]
    fn leftover_files_are_deleted_and_nothing_else() {
        let (_dir, mut store) = store();
        assert_eq!(store.remove_leftovers().unwrap(), 0);
        let gone = add(&mut store, 1, &with_pdf("a", ""), 0);
        let kept = add(&mut store, 1, &with_pdf("b", ""), 0);
        store.db.execute("DELETE FROM message WHERE id = ?1", [gone]).unwrap();
        fs::write(store.folder().unwrap().join("0123456789abcdef0123456789abcdef"), "half").unwrap();
        fs::write(store.folder().unwrap().join("notes.txt"), "someone else's").unwrap();
        assert_eq!(store.remove_leftovers().unwrap(), 2);
        assert_eq!(files(&store).len(), 2);
        assert!(store.original(kept).is_ok());
    }
}
