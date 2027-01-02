//! The lists and conversations that the window shows. Nothing here writes.

use crate::{files::intact, MailError, Store};
use heron_core::parse;
use rusqlite::{params, params_from_iter, OptionalExtension, ToSql};
use std::collections::HashMap;

/// How many of the page's conversations a list finds the place of.
const MOST_KEPT: usize = 4;
/// How many people a row names, and how many recipients of each kind a message does. More would not fit the window.
const MOST_PEOPLE: usize = 10;
const MOST_RECIPIENTS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    Inbox,
    Drafts,
    Sent,
    Archive,
    Spam,
    Trash,
    /// Another folder or a Gmail label, by its uid.
    Other(String),
}

const FIXED: [Folder; 6] = [
    Folder::Inbox,
    Folder::Drafts,
    Folder::Sent,
    Folder::Archive,
    Folder::Spam,
    Folder::Trash,
];

/// A folder of one account by its uid, or of all accounts together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub account: Option<String>,
    pub folder: Folder,
}

// Nothing below prints itself, because debug output ends up in logs.
#[derive(Clone, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub address: String,
}

/// A conversation in a list.
#[derive(Clone)]
pub struct Row {
    pub id: String,
    pub account: String,
    /// The other accounts that have a copy, in a combined view. Then the row is unread or starred if any copy is.
    pub also: Vec<String>,
    pub subject: String,
    /// The sender of the newest message in the view, or in sent and drafts the people it goes to.
    pub people: Vec<Person>,
    /// Of the newest message in the view, as is `date`.
    pub preview: String,
    /// In seconds since 1970 in UTC.
    pub date: i64,
    pub count: usize,
    pub unread: bool,
    pub starred: bool,
    pub attachment: bool,
}

#[derive(Clone)]
pub struct Slice {
    /// Of the whole view.
    pub total: usize,
    pub rows: Vec<Row>,
    /// Where each conversation to keep is now, with 0 for the newest. `None` if the view does not have it.
    pub kept: Vec<Option<usize>>,
}

/// A folder without a role, or a label that the person made.
#[derive(Clone)]
pub struct OtherFolder {
    pub id: String,
    pub name: String,
}

#[derive(Clone)]
pub struct Conversation {
    pub id: String,
    pub account: String,
    pub subject: String,
    pub starred: bool,
    /// A message here is in Spam, so pictures wait.
    pub spam: bool,
    /// Oldest first.
    pub messages: Vec<Message>,
}

/// A message without its text, which `Store::message` gives.
#[derive(Clone)]
pub struct Message {
    pub id: String,
    pub from: Person,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    /// When the server received it, in seconds since 1970 in UTC.
    pub date: i64,
    pub read: bool,
    pub starred: bool,
    pub preview: String,
    /// Its text cannot be read until the server sends it again. Then it also names no recipients.
    pub damaged: bool,
    /// It has more parts than Heron reads, so some of it does not show.
    pub cut_off: bool,
    pub attachments: Vec<AttachmentInfo>,
}

#[derive(Clone)]
pub struct AttachmentInfo {
    pub name: String,
    /// In bytes.
    pub size: usize,
    /// What `Store::attachment` takes.
    pub position: usize,
    /// Still on this computer.
    pub kept: bool,
}

/// An account that shows its mail.
struct Shown {
    id: i64,
    uid: String,
    /// Gmail with All Mail, where labels say what is in inbox, sent, drafts, and archive.
    all: bool,
    /// It has folders of its own. With `all`, that is while All Mail is hidden or shown again.
    folders: bool,
}

/// What a list and a conversation need of each message.
struct Member {
    id: i64,
    uid: String,
    from: Person,
    subject: String,
    preview: String,
    received: i64,
    unread: bool,
    starred: bool,
    /// A file, and not only a picture that the text shows.
    attachment: bool,
    spam: bool,
    damaged: bool,
    cut_off: bool,
}

/// The name of a folder in the table `listing`. See `boxed` in rows.sql.
fn box_of(folder: &Folder, all: bool) -> &str {
    match folder {
        Folder::Inbox if all => "\\Inbox",
        Folder::Inbox => "inbox",
        Folder::Drafts if all => "\\Draft",
        Folder::Drafts => "drafts",
        Folder::Sent if all => "\\Sent",
        Folder::Sent => "sent",
        Folder::Archive if all => "\\Archive",
        Folder::Archive => "archive",
        Folder::Spam => "spam",
        Folder::Trash => "trash",
        Folder::Other(uid) => uid,
    }
}

/// The role of the folder whose messages show only in its own view.
fn junk(folder: &Folder) -> &'static str {
    match folder {
        Folder::Spam => "spam",
        Folder::Trash => "trash",
        _ => "",
    }
}

/// The rows of account `at` that show in a view of `accounts`, as the end of a query whose parameter 3 + n is the box
/// of account n. A row that an earlier account has a copy of does not show.
fn shows(accounts: &[Shown], at: usize) -> String {
    let mut sql = format!(
        "FROM listing AS mine WHERE account_id = {} AND box = ?{}",
        accounts[at].id,
        at + 3
    );
    if at > 0 {
        let earlier: Vec<String> = accounts[..at]
            .iter()
            .enumerate()
            .map(|(n, one)| {
                format!(
                    "EXISTS (SELECT 1 FROM listing WHERE account_id = {} AND box = ?{} AND copy = mine.copy)",
                    one.id,
                    n + 3
                )
            })
            .collect();
        sql += &format!(" AND (copy IS NULL OR NOT ({}))", earlier.join(" OR "));
    }
    sql
}

/// Parameter 1 is how many rows, 2 how many to skip, and then the box of each account. SQLite merges the parts in
/// order, and reads no more than it must.
fn slice_sql(accounts: &[Shown]) -> String {
    let parts: Vec<String> = (0..accounts.len())
        .map(|at| {
            format!(
                "SELECT conversation_id, account_id, newest, message_id, unread, copy {}",
                shows(accounts, at)
            )
        })
        .collect();
    format!(
        "{} ORDER BY newest DESC, conversation_id DESC LIMIT ?1 OFFSET ?2",
        parts.join(" UNION ALL ")
    )
}

impl Store {
    /// The conversations of a view from `from`, at most `count`, newest first, and the places of those to `keep`.
    pub fn list(&self, view: &View, from: usize, count: usize, keep: &[String]) -> Result<Slice, MailError> {
        // One transaction, so the places, the rows, and the total are of the same moment. It changes nothing.
        let _read = self.db.unchecked_transaction()?;
        let accounts = self.shown(view.account.as_deref())?;
        let keep = &keep[..keep.len().min(MOST_KEPT)];
        let mut slice = Slice {
            total: 0,
            rows: vec![],
            kept: vec![None; keep.len()],
        };
        if accounts.is_empty() {
            return Ok(slice);
        }
        let (most, skip) = (
            i64::try_from(count).unwrap_or(i64::MAX),
            i64::try_from(from).unwrap_or(i64::MAX),
        );
        let boxes: Vec<&str> = accounts.iter().map(|one| box_of(&view.folder, one.all)).collect();
        let mut values: Vec<&dyn ToSql> = vec![&most, &skip];
        values.extend(boxes.iter().map(|name| name as &dyn ToSql));
        // One pass over the view counts it and, for each conversation to keep, what comes before it.
        let mut sql = "SELECT count(*)".to_string();
        let mut counted = vec![];
        for (at, id) in keep.iter().enumerate() {
            if let Some((newest, conversation)) = self.order_of(&accounts, &values, id)? {
                sql += &format!(", count(*) FILTER (WHERE (newest, conversation_id) > ({newest}, {conversation}))");
                counted.push(at);
            }
        }
        let parts: Vec<String> = (0..accounts.len())
            .map(|at| format!("SELECT newest, conversation_id {}", shows(&accounts, at)))
            .collect();
        sql += &format!(" FROM ({})", parts.join(" UNION ALL "));
        self.db.prepare(&sql)?.query_row(params_from_iter(&values), |row| {
            slice.total = row.get::<_, i64>(0)? as usize;
            for (column, &at) in counted.iter().enumerate() {
                slice.kept[at] = Some(row.get::<_, i64>(column + 1)? as usize);
            }
            Ok(())
        })?;
        type Found = (i64, i64, i64, i64, bool, Option<String>);
        let found: Vec<Found> = self
            .db
            .prepare(&slice_sql(&accounts))?
            .query_map(params_from_iter(&values), |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        for (conversation, account, date, newest, mut unread, copy) in found {
            let Some(account) = accounts.iter().find(|one| one.id == account) else {
                continue;
            };
            let id = self
                .db
                .prepare_cached("SELECT uid FROM conversation WHERE id = ?1")?
                .query_row([conversation], |row| row.get(0))?;
            let members = self.members(conversation, junk(&view.folder))?;
            let newest = members.iter().find(|one| one.id == newest);
            let people = match (&view.folder, newest) {
                (Folder::Sent | Folder::Drafts, Some(newest)) if !newest.damaged => self.recipients(newest.id)?,
                (_, newest) => newest.map(|one| one.from.clone()).into_iter().collect(),
            };
            let mut starred = members.iter().any(|one| one.starred);
            let mut also = vec![];
            if let Some(copy) = copy {
                let mut twin = self.db.prepare_cached(
                    "SELECT conversation_id, unread FROM listing WHERE account_id = ?1 AND box = ?2 AND copy = ?3",
                )?;
                for other in accounts.iter().filter(|other| other.id != account.id) {
                    let values = params![other.id, box_of(&view.folder, other.all), copy];
                    let found: Option<(i64, bool)> = twin
                        .query_row(values, |row| Ok((row.get(0)?, row.get(1)?)))
                        .optional()?;
                    if let Some((conversation, theirs)) = found {
                        also.push(other.uid.clone());
                        unread |= theirs;
                        let theirs = self.members(conversation, junk(&view.folder))?;
                        starred |= theirs.iter().any(|one| one.starred);
                    }
                }
            }
            slice.rows.push(Row {
                id,
                account: account.uid.clone(),
                also,
                subject: members.first().map_or_else(String::new, |one| one.subject.clone()),
                people,
                preview: newest.map_or_else(String::new, |one| one.preview.clone()),
                date,
                count: members.len(),
                unread,
                starred,
                attachment: members.iter().any(|one| one.attachment),
            });
        }
        intact(&self.db)?;
        Ok(slice)
    }

    /// How many conversations have unread messages, in each folder that has any. The six folders also count for all
    /// accounts.
    pub fn unread_counts(&self) -> Result<Vec<(View, usize)>, MailError> {
        let sql = "SELECT account_id, box, count(*) FROM listing INDEXED BY listing_unread WHERE unread
             GROUP BY account_id, box";
        let found: HashMap<(i64, String), i64> = self
            .db
            .prepare(sql)?
            .query_map([], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let accounts = self.shown(None)?;
        let count = |account: &Shown, folder: &Folder| {
            let name = box_of(folder, account.all).to_string();
            found.get(&(account.id, name)).map_or(0, |&count| count as usize)
        };
        let view = |account: Option<&Shown>, folder: &Folder| View {
            account: account.map(|one| one.uid.clone()),
            folder: folder.clone(),
        };
        let mut counts = vec![];
        for folder in &FIXED {
            let mut all = 0;
            let mut earlier = vec![];
            for account in &accounts {
                let unread = count(account, folder);
                if unread > 0 {
                    all += unread - self.counted_before(&earlier, account, folder)?;
                    earlier.push(account);
                    counts.push((view(Some(account), folder), unread));
                }
            }
            if all > 0 {
                counts.push((view(None, folder), all));
            }
        }
        for account in &accounts {
            for other in self.other_folders(&account.uid)? {
                let folder = Folder::Other(other.id);
                let unread = count(account, &folder);
                if unread > 0 {
                    counts.push((view(Some(account), &folder), unread));
                }
            }
        }
        intact(&self.db)?;
        Ok(counts)
    }

    /// The folders without a role of an account, or its own labels for Gmail, in the order of their names.
    pub fn other_folders(&self, account: &str) -> Result<Vec<OtherFolder>, MailError> {
        let Some(account) = self.shown(Some(account))?.pop() else {
            return Ok(vec![]);
        };
        // Only the labels that show something.
        let labels = "SELECT uid, name FROM label WHERE account_id = ?1 AND name NOT LIKE '\\%'
             AND EXISTS (SELECT 1 FROM listing WHERE account_id = ?1 AND box = label.uid)";
        let folders = "SELECT uid, path FROM folder WHERE account_id = ?1 AND role IS NULL";
        let sql = match (account.all, account.folders) {
            (true, false) => labels.to_string(),
            (true, true) => format!("{labels} UNION ALL {folders}"),
            (false, _) => folders.to_string(),
        };
        let mut others: Vec<OtherFolder> = self
            .db
            .prepare(&sql)?
            .query_map([account.id], |row| {
                Ok(OtherFolder {
                    id: row.get(0)?,
                    name: row.get(1)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        others.sort_by_cached_key(|one| (one.name.to_lowercase(), one.name.clone()));
        Ok(others)
    }

    /// A conversation by its uid, as seen from `folder`: messages that are only in Spam or Trash show only there.
    /// `None` if nothing of it shows.
    pub fn conversation(&self, id: &str, folder: &Folder) -> Result<Option<Conversation>, MailError> {
        let sql = "SELECT conversation.id, account.uid FROM conversation JOIN account ON account.id = account_id
             WHERE conversation.uid = ?1 AND NOT removing";
        let found: Option<(i64, String)> = self
            .db
            .query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((conversation, account)) = found else {
            intact(&self.db)?;
            return Ok(None);
        };
        let members = self.members(conversation, junk(folder))?;
        let subject = members.first().map(|one| one.subject.clone());
        let starred = members.iter().any(|one| one.starred);
        let spam = members.iter().any(|one| one.spam);
        let mut files = self.db.prepare(
            "SELECT name, size, position, file IS NOT NULL FROM part JOIN attachment ON part_id = part.id
             WHERE message_id = ?1 ORDER BY position",
        )?;
        let mut messages = vec![];
        for member in members {
            let headers = match member.damaged {
                true => vec![],
                false => self.headers(member.id)?,
            };
            let attachments = files
                .query_map([member.id], |row| {
                    Ok(AttachmentInfo {
                        name: row.get(0)?,
                        size: row.get::<_, i64>(1)? as usize,
                        position: row.get::<_, i64>(2)? as usize,
                        kept: row.get(3)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            messages.push(Message {
                id: member.uid,
                from: member.from,
                to: addresses(&headers, "to", MOST_RECIPIENTS),
                cc: addresses(&headers, "cc", MOST_RECIPIENTS),
                date: member.received,
                read: !member.unread,
                starred: member.starred,
                preview: member.preview,
                damaged: member.damaged,
                cut_off: member.cut_off,
                attachments,
            });
        }
        intact(&self.db)?;
        Ok(subject.map(|subject| Conversation {
            id: id.to_string(),
            account,
            subject,
            starred,
            spam,
            messages,
        }))
    }

    /// The id that `message` and `attachment` take, from the uid that the window has.
    pub fn message_id(&self, uid: &str) -> Result<i64, MailError> {
        let sql = "SELECT message.id FROM message JOIN account ON account.id = account_id
             WHERE message.uid = ?1 AND NOT removing";
        let id = self.db.query_row(sql, [uid], |row| row.get(0)).optional()?;
        intact(&self.db)?;
        id.ok_or(MailError::Unknown)
    }

    /// The accounts of a view, without those that are being removed.
    fn shown(&self, only: Option<&str>) -> Result<Vec<Shown>, MailError> {
        // An account that left Gmail goes by its labels while mail of All Mail waits to be found at the new server. The
        // view `boxed` puts the folders of all these with the labels.
        let sql = "SELECT id, uid,
               EXISTS (SELECT 1 FROM folder WHERE account_id = account.id AND role = 'all') AND (kind = 'gmail'
                 OR EXISTS (SELECT 1 FROM label WHERE account_id = account.id)
                   AND EXISTS (SELECT 1 FROM folder JOIN renumbered ON folder_id = folder.id
                     WHERE folder.account_id = account.id AND role = 'all')),
               EXISTS (SELECT 1 FROM folder WHERE account_id = account.id AND role = 'inbox')
             FROM account WHERE NOT removing AND (?1 IS NULL OR uid = ?1) ORDER BY position, id";
        let accounts = self
            .db
            .prepare_cached(sql)?
            .query_map([only], |row| {
                Ok(Shown {
                    id: row.get(0)?,
                    uid: row.get(1)?,
                    all: row.get(2)?,
                    folders: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        intact(&self.db)?;
        Ok(accounts)
    }

    /// The messages of a conversation that show, oldest first.
    fn members(&self, conversation: i64, junk: &str) -> Result<Vec<Member>, MailError> {
        let sql = "SELECT id, uid, sender_name, sender_address, subject, preview, received,
               EXISTS (SELECT 1 FROM held WHERE message_id = message.id AND seen = 0),
               EXISTS (SELECT 1 FROM held WHERE message_id = message.id AND flagged = 1),
               EXISTS (SELECT 1 FROM part JOIN attachment ON part_id = part.id WHERE part.message_id = message.id
                 AND (content_id IS NULL OR type NOT LIKE 'image/%')),
               EXISTS (SELECT 1 FROM held JOIN folder ON folder.id = folder_id
                 WHERE message_id = message.id AND role = 'spam'),
               EXISTS (SELECT 1 FROM damaged WHERE damaged.message_id = message.id), cut_off
             FROM message WHERE conversation_id = ?1
               AND EXISTS (SELECT 1 FROM held JOIN folder ON folder.id = folder_id WHERE message_id = message.id
                 AND (coalesce(role, '') NOT IN ('spam', 'trash') OR role = ?2))
             ORDER BY received, sent, id";
        // shortcut: a picture with a Content-ID that the text does not show counts as no file. Save at arrival what the
        // text shows when people miss the sign.
        let members = self
            .db
            .prepare_cached(sql)?
            .query_map(params![conversation, junk], |row| {
                Ok(Member {
                    id: row.get(0)?,
                    uid: row.get(1)?,
                    from: Person {
                        name: row.get(2)?,
                        address: row.get(3)?,
                    },
                    subject: row.get(4)?,
                    preview: row.get(5)?,
                    received: row.get(6)?,
                    unread: row.get(7)?,
                    starred: row.get(8)?,
                    attachment: row.get(9)?,
                    spam: row.get(10)?,
                    damaged: row.get(11)?,
                    cut_off: row.get(12)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(members)
    }

    /// To whom a message goes.
    fn recipients(&self, message: i64) -> Result<Vec<Person>, MailError> {
        let headers = self.headers(message)?;
        let mut people = addresses(&headers, "to", MOST_PEOPLE);
        people.extend(addresses(&headers, "cc", MOST_PEOPLE - people.len()));
        Ok(people)
    }

    /// What orders the row of a conversation in the view. `None` if the view does not show it. `values` are those of
    /// `slice_sql`.
    fn order_of(&self, accounts: &[Shown], values: &[&dyn ToSql], id: &str) -> Result<Option<(i64, i64)>, MailError> {
        let found: Option<(i64, i64)> = self
            .db
            .prepare_cached("SELECT id, account_id FROM conversation WHERE uid = ?1")?
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((conversation, owner)) = found else {
            return Ok(None);
        };
        let Some(at) = accounts.iter().position(|one| one.id == owner) else {
            return Ok(None);
        };
        let sql = format!(
            "SELECT newest {} AND conversation_id = {conversation}",
            shows(accounts, at)
        );
        let newest: Option<i64> = self
            .db
            .prepare(&sql)?
            .query_row(params_from_iter(&values[..at + 3]), |row| row.get(0))
            .optional()?;
        Ok(newest.map(|newest| (newest, conversation)))
    }

    /// How many unread conversations of `account` have an unread copy in one of the `earlier` accounts, which the count
    /// of all accounts already has.
    fn counted_before(&self, earlier: &[&Shown], account: &Shown, folder: &Folder) -> Result<usize, MailError> {
        if earlier.is_empty() {
            return Ok(0);
        }
        let copies: Vec<String> = earlier
            .iter()
            .enumerate()
            .map(|(at, one)| {
                format!(
                    "EXISTS (SELECT 1 FROM listing
                     WHERE account_id = {} AND box = ?{} AND copy = mine.copy AND unread)",
                    one.id,
                    at + 2
                )
            })
            .collect();
        let sql = format!(
            "SELECT count(*) FROM listing AS mine INDEXED BY listing_unread
             WHERE unread AND account_id = {} AND box = ?1 AND copy IS NOT NULL AND ({})",
            account.id,
            copies.join(" OR ")
        );
        let mut boxes = vec![box_of(folder, account.all)];
        boxes.extend(earlier.iter().map(|one| box_of(folder, one.all)));
        let count: i64 = self
            .db
            .prepare(&sql)?
            .query_row(params_from_iter(boxes), |row| row.get(0))?;
        Ok(count as usize)
    }
}

/// The people in the headers of one name, such as `to`.
fn addresses(headers: &[u8], field: &str, most: usize) -> Vec<Person> {
    let mut values: Vec<Vec<u8>> = vec![];
    let mut wanted = false;
    for line in headers.split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            break;
        }
        if matches!(line[0], b' ' | b'\t') {
            if let Some(value) = values.last_mut().filter(|_| wanted) {
                value.extend_from_slice(line);
            }
            continue;
        }
        let colon = line.iter().position(|&byte| byte == b':');
        wanted = colon.is_some_and(|colon| line[..colon].trim_ascii_end().eq_ignore_ascii_case(field.as_bytes()));
        if let Some(colon) = colon.filter(|_| wanted) {
            values.push(line[colon + 1..].to_vec());
        }
    }
    let mut people = vec![];
    for value in values {
        let (mut start, mut comment) = (0, 0);
        let (mut quoted, mut angle, mut escaped) = (false, false, false);
        for at in 0..=value.len() {
            if people.len() == most {
                return people;
            }
            let end = at == value.len();
            let byte = if end { b',' } else { value[at] };
            let plain = !quoted && !angle && comment == 0;
            match byte {
                _ if escaped => escaped = false,
                b'\\' if quoted || comment > 0 => escaped = true,
                b'"' if comment == 0 => quoted = !quoted,
                b'(' if !quoted => comment += 1,
                b')' if !quoted && comment > 0 => comment -= 1,
                b'<' | b'>' if !quoted && comment == 0 => angle = byte == b'<',
                // What stands before it names a group.
                b':' if plain => start = at + 1,
                _ => {}
            }
            // A piece without an address is the first half of a name such as `Park, Zoe` without quotes.
            if end || (matches!(byte, b',' | b';') && plain) {
                let piece = value[start.min(at)..at].trim_ascii();
                if piece.contains(&b'@') {
                    // Read as a sender, so names and addresses are decoded and made safe in the same way.
                    let read = parse(&[b"From: ", piece, b"\r\n\r\n"].concat());
                    if !read.sender_address.is_empty() {
                        people.push(Person {
                            name: read.sender_name,
                            address: read.sender_address,
                        });
                    }
                    start = at + 1;
                }
            }
        }
    }
    people
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arrived, Flags, MemoryKeys, Place, UPGRADES};
    use std::time::{Duration, Instant};

    /// `work` has a server with folders, `home` is Gmail with All Mail, and `hidden` is Gmail without it.
    const SETUP: &str = r"
        INSERT INTO account (id, uid, position, name, address, kind, servers) VALUES
          (1, 'work', 1, 'Work', 'sam@example.com', 'imap', '{}'),
          (2, 'home', 2, 'Home', 'sam@example.net', 'gmail', '{}'),
          (3, 'hidden', 3, 'Hidden', 'sam@example.org', 'gmail', '{}');
        INSERT INTO folder (id, uid, account_id, path, role) VALUES
          (1, 'f1', 1, 'INBOX', 'inbox'), (2, 'f2', 1, 'Sent', 'sent'), (3, 'f3', 1, 'Junk', 'spam'),
          (4, 'f4', 1, 'Trash', 'trash'), (5, 'projects', 1, 'Projects', NULL), (6, 'zoo', 1, 'Zoo', NULL),
          (7, 'apple', 1, 'apple', NULL),
          (11, 'f11', 2, 'All Mail', 'all'), (12, 'f12', 2, 'Spam', 'spam'), (13, 'f13', 2, 'Trash', 'trash'),
          (21, 'f21', 3, 'INBOX', 'inbox'), (22, 'own', 3, 'Own', NULL);
        INSERT INTO label (id, uid, account_id, name) VALUES
          (1, 'l1', 2, '\Inbox'), (2, 'l2', 2, '\Sent'), (3, 'l3', 2, '\Draft'), (4, 'travel', 2, 'Travel');";

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path(), &MemoryKeys::default()).unwrap();
        store.db.execute_batch(SETUP).unwrap();
        (dir, store)
    }

    /// `thread` is Gmail's conversation, which other servers do not have.
    fn add(store: &mut Store, folder: i64, thread: u64, raw: &str, received: i64, seen: bool) -> i64 {
        let account = match folder {
            ..10 => 1,
            10..20 => 2,
            _ => 3,
        };
        let next: u32 = store
            .db
            .query_row("SELECT count(*) + 1 FROM place", [], |row| row.get(0))
            .unwrap();
        let place = Place {
            folder,
            server_uid: Some(next),
            seen,
            flagged: false,
            answered: false,
        };
        let arrived = Arrived {
            account,
            received,
            gmail: (account > 1).then_some((u64::from(next), thread)),
            uid_validity: None,
            place,
        };
        store.add_message(&parse(raw.as_bytes()), arrived, &[]).unwrap()
    }

    /// A message with the id `<id@example.com>`, whose text is `Hello id`.
    fn raw(id: &str, headers: &str) -> String {
        format!("Message-ID: <{id}@example.com>\r\n{headers}\r\nHello {id}")
    }

    fn label(store: &Store, message: i64, label: i64) {
        let sql = "INSERT INTO message_label SELECT account_id, ?2, id, received FROM message WHERE id = ?1";
        store.db.execute(sql, [message, label]).unwrap();
    }

    fn view(account: Option<&str>, folder: Folder) -> View {
        View {
            account: account.map(String::from),
            folder,
        }
    }

    fn rows(store: &Store, account: Option<&str>, folder: Folder) -> Vec<Row> {
        store.list(&view(account, folder), 0, 100, &[]).unwrap().rows
    }

    fn subjects(store: &Store, account: Option<&str>, folder: Folder) -> Vec<String> {
        rows(store, account, folder)
            .into_iter()
            .map(|row| row.subject)
            .collect()
    }

    fn names(people: &[Person]) -> Vec<&str> {
        people.iter().map(|person| person.name.as_str()).collect()
    }

    #[test]
    fn a_list_has_each_conversation_once_newest_first() {
        let (_dir, mut store) = store();
        let first = raw("a", "From: Ana <ana@example.com>\r\nSubject: Plan\r\n");
        add(&mut store, 1, 0, &first, 10, true);
        let reply = raw("b", "From: Ben <ben@example.com>\r\nIn-Reply-To: <a@example.com>\r\n");
        add(&mut store, 1, 0, &reply, 30, false);
        add(&mut store, 1, 0, &raw("c", "Subject: Earlier\r\n"), 20, true);
        add(&mut store, 1, 0, &raw("d", "Subject: Later\r\n"), 20, true);
        let answer = "From: Sam <sam@example.com>\r\nTo: Ben <ben@example.com>\r\nIn-Reply-To: <b@example.com>\r\n";
        add(&mut store, 2, 0, &raw("s", answer), 40, true);

        let inbox = view(Some("work"), Folder::Inbox);
        let slice = store.list(&inbox, 0, 100, &[]).unwrap();
        assert_eq!(slice.total, 3);
        let seen: Vec<_> = slice.rows.iter().map(|row| row.subject.as_str()).collect();
        assert_eq!(seen, ["Plan", "Later", "Earlier"]);
        let plan = &slice.rows[0];
        assert_eq!((plan.preview.as_str(), plan.date, plan.count), ("Hello b", 30, 3));
        assert_eq!((plan.unread, plan.starred, plan.attachment), (true, false, false));
        assert_eq!(names(&plan.people), ["Ben"]);
        assert_eq!(plan.account, "work");

        let one = store.list(&inbox, 1, 1, &[]).unwrap();
        assert_eq!(
            (one.total, one.rows.len(), one.rows[0].subject.as_str()),
            (3, 1, "Later")
        );
        let past = store.list(&inbox, 5, usize::MAX, &[]).unwrap();
        assert_eq!((past.total, past.rows.len()), (3, 0));

        let keep = [slice.rows[2].id.clone(), "no such".into(), slice.rows[0].id.clone()];
        for account in [Some("work"), None] {
            let found = store.list(&view(account, Folder::Inbox), 1, 1, &keep).unwrap();
            assert_eq!(found.kept, [Some(2), None, Some(0)]);
        }
        let drafts = store.list(&view(Some("work"), Folder::Drafts), 0, 100, &keep).unwrap();
        assert_eq!(drafts.kept, [None, None, None]);

        let sent = rows(&store, Some("work"), Folder::Sent);
        assert_eq!((sent.len(), sent[0].preview.as_str(), sent[0].date), (1, "Hello s", 40));
        assert_eq!(names(&sent[0].people), ["Ben"]);
        assert_eq!(subjects(&store, None, Folder::Inbox), ["Plan", "Later", "Earlier"]);
    }

    #[test]
    fn spam_and_trash_show_only_in_their_own_views() {
        let (_dir, mut store) = store();
        add(&mut store, 1, 0, &raw("a", "Subject: Kept\r\n"), 10, true);
        add(
            &mut store,
            3,
            0,
            &raw("b", "In-Reply-To: <a@example.com>\r\n"),
            50,
            false,
        );
        add(&mut store, 4, 0, &raw("c", "Subject: Gone\r\n"), 20, true);

        let inbox = rows(&store, Some("work"), Folder::Inbox);
        assert_eq!(
            (inbox.len(), inbox[0].count, inbox[0].date, inbox[0].unread),
            (1, 1, 10, false)
        );
        let spam = rows(&store, Some("work"), Folder::Spam);
        assert_eq!(
            (spam.len(), spam[0].count, spam[0].date, spam[0].unread),
            (1, 2, 50, true)
        );
        let trash = rows(&store, Some("work"), Folder::Trash);
        assert_eq!((trash.len(), trash[0].subject.as_str()), (1, "Gone"));

        let shown = |id: &str, folder: Folder| {
            let found = store.conversation(id, &folder).unwrap();
            found.map_or(0, |conversation| conversation.messages.len())
        };
        assert_eq!(
            (shown(&inbox[0].id, Folder::Inbox), shown(&inbox[0].id, Folder::Spam)),
            (1, 2)
        );
        assert_eq!(
            (shown(&trash[0].id, Folder::Inbox), shown(&trash[0].id, Folder::Trash)),
            (0, 1)
        );
        assert_eq!(shown("no such", Folder::Inbox), 0);
        let spam = |folder: Folder| store.conversation(&inbox[0].id, &folder).unwrap().unwrap().spam;
        assert_eq!((spam(Folder::Inbox), spam(Folder::Spam)), (false, true));
    }

    #[test]
    fn gmail_uses_labels_only_when_it_has_all_mail() {
        let (_dir, mut store) = store();
        let mail = |store: &mut Store, folder, thread: u64, received| {
            let text = raw(&format!("g{received}"), &format!("Subject: T{thread}\r\n"));
            add(store, folder, thread, &text, received, true)
        };
        let inbox = mail(&mut store, 11, 1, 10);
        label(&store, inbox, 1);
        let sent = mail(&mut store, 11, 1, 20);
        label(&store, sent, 2);
        mail(&mut store, 11, 2, 30);
        let draft = mail(&mut store, 11, 3, 40);
        label(&store, draft, 3);
        let travel = mail(&mut store, 11, 4, 50);
        label(&store, travel, 4);
        let spam = mail(&mut store, 12, 5, 60);
        label(&store, spam, 1);
        mail(&mut store, 21, 6, 70);
        mail(&mut store, 22, 7, 80);

        let home = |folder| subjects(&store, Some("home"), folder);
        assert_eq!(home(Folder::Inbox), ["T1"]);
        assert_eq!(home(Folder::Sent), ["T1"]);
        assert_eq!(home(Folder::Drafts), ["T3"]);
        assert_eq!(home(Folder::Archive), ["T4", "T2"]);
        assert_eq!(home(Folder::Other("travel".into())), ["T4"]);
        assert_eq!(home(Folder::Spam), ["T5"]);
        assert_eq!(subjects(&store, Some("hidden"), Folder::Inbox), ["T6"]);
        assert_eq!(subjects(&store, Some("hidden"), Folder::Other("own".into())), ["T7"]);
        assert_eq!(subjects(&store, None, Folder::Inbox), ["T6", "T1"]);

        let others = |account| {
            let others = store.other_folders(account).unwrap();
            others.into_iter().map(|one| one.name).collect::<Vec<_>>()
        };
        assert_eq!(others("work"), ["apple", "Projects", "Zoo"]);
        assert_eq!(others("home"), ["Travel"]);
        assert_eq!(others("hidden"), ["Own"]);
    }

    #[test]
    fn unread_conversations_are_counted_and_a_removed_account_shows_nothing() {
        let (_dir, mut store) = store();
        add(&mut store, 1, 0, &raw("a", ""), 10, false);
        add(
            &mut store,
            1,
            0,
            &raw("b", "In-Reply-To: <a@example.com>\r\n"),
            20,
            false,
        );
        add(&mut store, 5, 0, &raw("c", ""), 30, false);
        let gmail = add(&mut store, 11, 1, &raw("g", ""), 40, false);
        label(&store, gmail, 1);
        label(&store, gmail, 4);

        let (projects, travel) = (Folder::Other("projects".into()), Folder::Other("travel".into()));
        let counts = [
            (view(Some("work"), Folder::Inbox), 1),
            (view(Some("home"), Folder::Inbox), 1),
            (view(None, Folder::Inbox), 2),
            (view(Some("work"), projects), 1),
            (view(Some("home"), travel), 1),
        ];
        assert_eq!(store.unread_counts().unwrap(), counts);

        let row = rows(&store, Some("work"), Folder::Inbox).remove(0);
        let shown = store.conversation(&row.id, &Folder::Inbox).unwrap().unwrap();
        let message = shown.messages[0].id.clone();
        assert!(store.message_id(&message).is_ok());
        store.begin_removing("work").unwrap();
        let inbox = store.list(&view(Some("work"), Folder::Inbox), 0, 100, &[]).unwrap();
        assert_eq!((inbox.total, inbox.rows.len()), (0, 0));
        assert_eq!(rows(&store, None, Folder::Inbox).len(), 1);
        assert!(store.other_folders("work").unwrap().is_empty());
        assert!(store.conversation(&row.id, &Folder::Inbox).unwrap().is_none());
        assert!(matches!(store.message_id(&message), Err(MailError::Unknown)));
        assert_eq!(store.unread_counts().unwrap().len(), 3);
    }

    #[test]
    fn a_conversation_says_which_message_is_cut_off() {
        let (_dir, mut store) = store();
        let many = "--b\r\n\r\nx\r\n".repeat(600);
        let many =
            format!("Message-ID: <a@example.com>\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n{many}--b--");
        add(&mut store, 1, 0, &many, 10, true);
        add(
            &mut store,
            1,
            0,
            &raw("b", "In-Reply-To: <a@example.com>\r\n"),
            20,
            true,
        );
        let id = rows(&store, None, Folder::Inbox)[0].id.clone();
        let found = store.conversation(&id, &Folder::Inbox).unwrap().unwrap();
        let cut_off: Vec<bool> = found.messages.iter().map(|one| one.cut_off).collect();
        assert_eq!(cut_off, [true, false]);
    }

    #[test]
    fn a_conversation_has_its_people_and_files() {
        let (_dir, mut store) = store();
        let head = "From: Ana <ana@example.com>\r\nTo: =?utf-8?q?Zo=C3=AB?= <zoe@example.com>,\r\n\
                    \x20Park, Lee <lee@example.net>\r\n\
                    Cc: team: bo@example.org;\r\nSubject: Report\r\nContent-Type: multipart/mixed; boundary=b\r\n";
        let parts = "--b\r\n\r\nSee below\r\n--b\r\nContent-Type: application/pdf; name=a.pdf\r\n\r\nPDF\r\n--b--\r\n";
        let id = add(&mut store, 1, 0, &format!("{head}\r\n{parts}"), 10, true);
        // The same message in a second folder.
        let sql = "INSERT INTO place (account_id, folder_id, message_id, received, seen, flagged, answered)
             VALUES (1, 5, ?1, 10, 1, 1, 0)";
        store.db.execute(sql, [id]).unwrap();
        let picture = "Content-Type: multipart/related; boundary=b\r\n\r\n--b\r\nContent-Type: text/html\r\n\r\n\
                       <img src=cid:p@x>\r\n--b\r\nContent-Type: image/png\r\nContent-ID: <p@x>\r\n\r\nx\r\n--b--\r\n";
        add(&mut store, 1, 0, &format!("Subject: Picture\r\n{picture}"), 5, true);

        let list = rows(&store, Some("work"), Folder::Inbox);
        assert_eq!(list.iter().map(|row| row.attachment).collect::<Vec<_>>(), [true, false]);
        assert!(list[0].starred);
        let found = store.conversation(&list[0].id, &Folder::Inbox).unwrap().unwrap();
        assert_eq!(
            (found.subject.as_str(), found.account.as_str(), found.starred),
            ("Report", "work", true)
        );
        assert_eq!(found.messages.len(), 1);
        let message = &found.messages[0];
        assert_eq!(
            (message.from.name.as_str(), message.date, message.read),
            ("Ana", 10, true)
        );
        assert_eq!(names(&message.to), ["Zo\u{eb}", "Park, Lee"]);
        assert_eq!(message.cc[0].address, "bo@example.org");
        let file = &message.attachments[0];
        assert_eq!((file.name.as_str(), file.size, file.kept), ("a.pdf", 3, true));
        assert_eq!(store.message_id(&message.id).unwrap(), id);
        assert_eq!(store.attachment(id, file.position).unwrap(), b"PDF");
        assert!(!message.damaged);

        // A message whose text cannot be read still shows in its place.
        assert!(store.mark_damaged(id).unwrap());
        let found = store.conversation(&list[0].id, &Folder::Inbox).unwrap().unwrap();
        let message = &found.messages[0];
        assert_eq!(
            (message.damaged, message.to.len(), message.attachments.len()),
            (true, 0, 1)
        );
        assert_eq!(rows(&store, Some("work"), Folder::Inbox).len(), 2);
    }

    #[test]
    fn recipients_are_split_where_one_ends() {
        let headers = b"Subject: x\r\nto: \"a, b@x\" <a@example.com>, c@example.com (x, y);\r\n\
            TO: undisclosed-recipients:;\r\n\r\nTo: not@example.com\r\n";
        let found: Vec<_> = addresses(headers, "to", 10)
            .into_iter()
            .map(|one| one.address)
            .collect();
        assert_eq!(found, ["a@example.com", "c@example.com"]);
        assert_eq!(addresses(headers, "to", 1).len(), 1);
        assert!(addresses(headers, "cc", 10).is_empty());
    }

    /// That what the triggers kept is what is there when all is listed again. Returns how many rows.
    fn check(store: &Store) -> usize {
        let read = |sql: &str| -> Vec<String> {
            let mut found = store.db.prepare(sql).unwrap();
            let rows = found.query_map([], |row| row.get(0)).unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        let kept = read(
            "SELECT concat_ws(' ', account_id, box, conversation_id, newest, message_id, unread, copy) FROM listing
             ORDER BY 1",
        );
        let fresh = read(
            "WITH one AS (SELECT conversation_id, account_id, box, message_id, max(received) AS received,
               max(sent) AS sent, max(unread) AS unread FROM boxed GROUP BY conversation_id, box, message_id),
             keyed AS (SELECT *, (SELECT copy FROM copy_key WHERE copy_key.message_id = one.message_id) AS key,
               row_number() OVER (PARTITION BY conversation_id, box
                 ORDER BY received DESC, sent DESC, message_id DESC) AS n FROM one)
             SELECT concat_ws(' ', account_id, box, conversation_id, max(received),
               max(iif(n = 1, message_id, NULL)), max(unread),
               iif(count(*) <= 20 AND count(key) = count(*), group_concat(key, '' ORDER BY key), NULL))
             FROM keyed GROUP BY conversation_id, box ORDER BY 1",
        );
        assert_eq!(kept, fresh);
        assert_eq!(read("SELECT CAST(conversation_id AS TEXT) FROM later"), [""; 0]);
        kept.len()
    }

    #[test]
    fn the_lists_follow_every_change() {
        let (_dir, mut store) = store();
        let a = add(&mut store, 1, 0, &raw("a", ""), 10, false);
        add(&mut store, 1, 0, &raw("b", ""), 20, true);
        assert_eq!(check(&store), 2);
        // It links the two conversations, which become one.
        let late = raw("c", "References: <a@example.com> <b@example.com>\r\n");
        add(&mut store, 1, 0, &late, 30, true);
        assert_eq!(check(&store), 1);
        let gmail = add(&mut store, 11, 1, &raw("g", ""), 40, false);
        assert_eq!(check(&store), 3);
        label(&store, gmail, 1);
        assert_eq!(check(&store), 3);
        for sql in [
            "UPDATE place SET seen = 1",
            "UPDATE place SET folder_id = 5 WHERE folder_id = 1",
            "UPDATE folder SET role = 'archive' WHERE id = 5",
            "DELETE FROM message_label",
            "DELETE FROM folder WHERE id = 11",
        ] {
            store.db.execute(sql, []).unwrap();
            check(&store);
        }
        store.db.execute("DELETE FROM message WHERE id = ?1", [a]).unwrap();
        assert_eq!(check(&store), 1);
        store.remove_messages("work", 10).unwrap();
        assert_eq!(check(&store), 0);

        // Rows know their message in whichever account it comes first, while it is the only one like it there.
        let copied = |store: &Store| -> (i64, i64) {
            check(store);
            let sql = "SELECT count(copy), count(DISTINCT copy) FROM listing";
            store
                .db
                .query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
        };
        let text = raw(
            "x",
            "From: Ana <ana@example.com>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\n",
        );
        let first = add(&mut store, 1, 0, &text, 50, false);
        assert_eq!(copied(&store), (1, 1));
        add(&mut store, 21, 1, &text, 60, true);
        assert_eq!(copied(&store), (2, 1));
        let second = add(&mut store, 5, 0, &text, 70, true);
        assert_eq!(copied(&store), (1, 1));
        store.db.execute("DELETE FROM message WHERE id = ?1", [second]).unwrap();
        assert_eq!(copied(&store), (2, 1));
        let sql = "UPDATE place SET folder_id = 5 WHERE message_id = ?1";
        store.db.execute(sql, [first]).unwrap();
        assert_eq!(copied(&store), (2, 1));
        store.db.execute("DELETE FROM message WHERE id = ?1", [first]).unwrap();
        assert_eq!(copied(&store), (1, 1));
    }

    #[test]
    fn a_message_in_two_accounts_shows_once_in_the_combined_views() {
        let (_dir, mut store) = store();
        let mail = |id: &str, subject: &str, day: u8| {
            let head = "From: Ana <ana@example.com>\r\nDate: ";
            raw(
                id,
                &format!("{head}{day} Jan 2026 10:00:00 +0000\r\nSubject: {subject}\r\n"),
            )
        };
        // It arrives in Home first, which changes nothing about which row stays.
        let theirs = add(&mut store, 11, 1, &mail("a", "Both", 5), 30, false);
        label(&store, theirs, 1);
        let ours = add(&mut store, 1, 0, &mail("a", "Both", 5), 10, false);
        add(&mut store, 1, 0, &mail("b", "Work only", 5), 20, true);
        let only = add(&mut store, 11, 2, &mail("c", "Home only", 5), 40, false);
        label(&store, only, 1);

        let all = view(None, Folder::Inbox);
        // Subject, account, the other accounts, and whether it is unread.
        let seen = |store: &Store| -> Vec<(String, String, Vec<String>, bool)> {
            let rows = rows(store, None, Folder::Inbox);
            rows.into_iter()
                .map(|row| (row.subject, row.account, row.also, row.unread))
                .collect()
        };
        let row = |subject: &str, account: &str, also: &[&str], unread| {
            let also: Vec<String> = also.iter().map(|one| one.to_string()).collect();
            (subject.to_string(), account.to_string(), also, unread)
        };
        let unread = |store: &Store| {
            let counts = store.unread_counts().unwrap();
            counts
                .iter()
                .find(|(found, _)| *found == all)
                .map_or(0, |(_, count)| *count)
        };
        let merged = [
            row("Home only", "home", &[], true),
            row("Work only", "work", &[], false),
            row("Both", "work", &["home"], true),
        ];
        assert_eq!(seen(&store), merged);
        // Both copies and Home only are unread, and that is two rows.
        assert_eq!(unread(&store), 2);

        let both = rows(&store, Some("work"), Folder::Inbox).remove(1).id;
        let home = rows(&store, Some("home"), Folder::Inbox);
        assert_eq!(
            home.iter().map(|row| row.subject.as_str()).collect::<Vec<_>>(),
            ["Home only", "Both"]
        );
        assert!(home[1].also.is_empty());
        let keep = [both.clone(), home[1].id.clone(), home[0].id.clone()];
        let slice = store.list(&all, 2, 5, &keep).unwrap();
        assert_eq!((slice.total, slice.rows.len(), slice.rows[0].id == both), (3, 1, true));
        assert_eq!(slice.kept, [Some(2), None, Some(0)]);
        assert_eq!(store.list(&all, 1, 1, &[]).unwrap().rows[0].subject, "Work only");

        // Unread or starred in either account counts for the row.
        let seen_here = "UPDATE place SET seen = 1 WHERE message_id = ?1";
        store.db.execute(seen_here, [ours]).unwrap();
        let sql = "UPDATE place SET flagged = 1 WHERE message_id = ?1";
        store.db.execute(sql, [theirs]).unwrap();
        assert_eq!(seen(&store), merged);
        assert!(rows(&store, None, Folder::Inbox)[2].starred);
        assert!(!rows(&store, Some("work"), Folder::Inbox)[1].starred);
        assert_eq!(unread(&store), 2);
        store.db.execute(seen_here, [theirs]).unwrap();
        assert_eq!(unread(&store), 1);

        // A third account with the same message, and the order that the person gives the accounts.
        add(&mut store, 21, 3, &mail("a", "Both", 5), 50, true);
        assert_eq!(rows(&store, None, Folder::Inbox)[2].also, ["home", "hidden"]);
        assert_eq!(store.list(&all, 0, 10, &[]).unwrap().total, 3);
        let first = "UPDATE account SET position = 0 WHERE uid = 'home'";
        store.db.execute(first, []).unwrap();
        let now = seen(&store);
        assert_eq!(now[1], row("Both", "home", &["work", "hidden"], false));
        let back = "UPDATE account SET position = 2 WHERE uid = 'home'";
        store.db.execute(back, []).unwrap();

        // Two like it in one account are no clear match, and neither is one with another date or without one.
        let second = add(&mut store, 5, 0, &mail("a", "Both", 5), 60, true);
        let count = |store: &Store| store.list(&all, 0, 10, &[]).unwrap().total;
        // Home and Hidden still match each other.
        assert_eq!(count(&store), 4);
        store.db.execute("DELETE FROM message WHERE id = ?1", [second]).unwrap();
        assert_eq!(count(&store), 3);
        add(&mut store, 1, 0, &mail("d", "Changed", 5), 1, true);
        let changed = add(&mut store, 11, 4, &mail("d", "Changed", 6), 2, true);
        label(&store, changed, 1);
        add(&mut store, 1, 0, &raw("e", "From: Ana <ana@example.com>\r\n"), 3, true);
        let undated = add(&mut store, 11, 5, &raw("e", "From: Ana <ana@example.com>\r\n"), 4, true);
        label(&store, undated, 1);
        assert_eq!(count(&store), 7);

        // An account that is being removed counts nowhere, so the other copy shows at once.
        store.begin_removing("work").unwrap();
        let left = seen(&store);
        assert_eq!(left.len(), 4);
        assert_eq!(left[1], row("Both", "home", &["hidden"], false));
    }

    /// With a sender and a date, so that it can be the same as a message in another account.
    fn dated(id: &str, subject: &str, more: &str) -> String {
        let head = "From: Ana <ana@example.com>\r\nDate: Mon, 5 Jan 2026 10:00:00 +0000\r\n";
        raw(id, &format!("{head}Subject: {subject}\r\n{more}"))
    }

    #[test]
    fn two_conversations_are_one_row_only_when_nothing_is_hidden() {
        let (_dir, mut store) = store();
        let total = |store: &Store| {
            check(store);
            rows(store, None, Folder::Inbox).len()
        };
        let reply = |id: &str| dated(id, "Plan", "In-Reply-To: <x@example.com>\r\n");
        // Only the other account has X. Both have Y, the newest.
        add(&mut store, 1, 0, &reply("y"), 20, true);
        let x = add(&mut store, 21, 1, &dated("x", "Plan", ""), 10, false);
        add(&mut store, 21, 1, &reply("y"), 20, true);
        assert_eq!(total(&store), 2);
        // Now both have both, in whatever order they came.
        add(&mut store, 1, 0, &dated("x", "Plan", ""), 10, true);
        assert_eq!(total(&store), 1);
        assert!(rows(&store, None, Folder::Inbox)[0].unread);

        // A change to an older message counts too: a second one like it, and that one going again.
        let double = add(&mut store, 5, 0, &dated("x", "Plan", ""), 10, true);
        assert_eq!(total(&store), 2);
        store.db.execute("DELETE FROM message WHERE id = ?1", [double]).unwrap();
        assert_eq!(total(&store), 1);
        store.db.execute("DELETE FROM message WHERE id = ?1", [x]).unwrap();
        assert_eq!(total(&store), 2);
        add(&mut store, 21, 1, &dated("x", "Plan", ""), 10, false);
        assert_eq!(total(&store), 1);

        // Up to 20 messages are compared, and no more.
        for n in 3..=21 {
            add(&mut store, 1, 0, &reply(&format!("n{n}")), 20 + n, true);
            add(&mut store, 21, 1, &reply(&format!("n{n}")), 20 + n, true);
            assert_eq!(total(&store), if n <= 20 { 1 } else { 2 }, "{n}");
        }
    }

    #[test]
    fn messages_with_another_subject_are_not_one() {
        let (_dir, mut store) = store();
        add(&mut store, 1, 0, &dated("a", "Invoice for Studio", ""), 10, true);
        add(&mut store, 21, 1, &dated("a", "Invoice for Home", ""), 10, true);
        assert_eq!(rows(&store, None, Folder::Inbox).len(), 2);
    }

    #[test]
    fn messages_of_one_second_are_in_the_order_they_were_sent() {
        let (_dir, mut store) = store();
        let mail = |id: &str, second: u8| {
            let date = format!("Date: Mon, 5 Jan 2026 10:00:0{second} +0000\r\n");
            raw(id, &format!("{date}In-Reply-To: <first@example.com>\r\n"))
        };
        add(&mut store, 1, 0, &mail("late", 2), 10, true);
        add(&mut store, 1, 0, &mail("early", 1), 10, true);
        let row = rows(&store, None, Folder::Inbox).remove(0);
        assert_eq!(row.preview, "Hello late");
        let shown = store.conversation(&row.id, &Folder::Inbox).unwrap().unwrap();
        let previews: Vec<&str> = shown.messages.iter().map(|one| one.preview.as_str()).collect();
        assert_eq!(previews, ["Hello early", "Hello late"]);
        check(&store);
    }

    #[test]
    fn mail_of_a_renumbered_folder_shows_until_it_is_found_or_removed() {
        let (_dir, mut store) = store();
        let reply = raw("b", "In-Reply-To: <a@example.com>\r\n");
        add(&mut store, 1, 0, &raw("a", "Subject: Kept\r\n"), 10, false);
        add(&mut store, 1, 0, &reply, 20, true);
        add(&mut store, 5, 0, &raw("c", "Subject: Filed\r\n"), 30, false);
        let gmail = add(&mut store, 11, 1, &raw("g", "Subject: Gmail\r\n"), 40, false);
        label(&store, gmail, 1);
        label(&store, gmail, 4);
        store
            .db
            .execute("UPDATE place SET flagged = 1 WHERE message_id = 1", [])
            .unwrap();
        let seen = |store: &Store| {
            check(store);
            let found = rows(store, None, Folder::Inbox);
            let found = found
                .into_iter()
                .map(|row| (row.subject, row.count, row.unread, row.starred));
            (found.collect::<Vec<_>>(), store.unread_counts().unwrap())
        };
        let before = seen(&store);
        assert_eq!(before.0.len(), 2);

        for folder in [1, 5, 11] {
            assert!(store.set_uid_validity(folder, 5).unwrap());
        }
        assert_eq!(seen(&store), before);
        assert_eq!(
            subjects(&store, Some("home"), Folder::Other("travel".into())),
            ["Gmail"]
        );
        // Another server for the Gmail account keeps the labels too, until Gmail gives them again.
        crate::sync::forget_server(&store.db, 2).unwrap();
        assert_eq!(seen(&store), before);

        // Found again under a new number, it is not there twice.
        let arrived = Arrived {
            account: 1,
            received: 10,
            gmail: None,
            uid_validity: Some(5),
            place: Place {
                folder: 1,
                server_uid: Some(100),
                seen: false,
                flagged: true,
                answered: false,
            },
        };
        let again = parse(raw("a", "Subject: Kept\r\n").as_bytes());
        assert_eq!(store.add_message(&again, arrived, &[]).unwrap(), 1);
        assert_eq!(seen(&store), before);

        // The rest of the folder was not found, and a folder that is gone takes its mail along.
        while store.finish_renumbering(1, 10).unwrap() > 0 {}
        check(&store);
        assert_eq!(rows(&store, Some("work"), Folder::Inbox)[0].count, 1);
        store.set_folders(1, &[("INBOX", Some("inbox"))]).unwrap();
        check(&store);
        assert!(rows(&store, Some("work"), Folder::Other("projects".into())).is_empty());

        for account in ["work", "home"] {
            store.begin_removing(account).unwrap();
            while store.remove_messages(account, 10).unwrap() > 0 {}
            store.remove_account(account, &MemoryKeys::default()).unwrap();
        }
        assert_eq!(check(&store), 0);
        let left = "SELECT count(*) FROM renumbered";
        assert_eq!(store.db.query_row(left, [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn gmail_keeps_its_labels_while_all_mail_is_hidden_or_shown_again() {
        let (_dir, mut store) = store();
        let mail = raw("a", "Subject: Both\r\n");
        let id = add(&mut store, 11, 1, &mail, 10, true);
        label(&store, id, 1);

        // All Mail is hidden now, so there is an inbox too, and the message comes from there without labels.
        let sql = "INSERT INTO folder (id, uid, account_id, path, role) VALUES (30, 'in', 2, 'INBOX', 'inbox')";
        store.db.execute(sql, []).unwrap();
        let arrived = Arrived {
            account: 2,
            received: 10,
            gmail: Some((1, 1)),
            uid_validity: None,
            place: Place {
                folder: 30,
                server_uid: Some(1),
                seen: true,
                flagged: false,
                answered: false,
            },
        };
        assert_eq!(store.add_message(&parse(mail.as_bytes()), arrived, &[]).unwrap(), id);
        assert_eq!(subjects(&store, Some("home"), Folder::Inbox), ["Both"]);
        assert!(subjects(&store, Some("home"), Folder::Archive).is_empty());

        // The other way around. A message in either shows once.
        let sql = "UPDATE folder SET id = 10 WHERE id = 30";
        store
            .db
            .execute_batch("DELETE FROM place WHERE folder_id = 30")
            .unwrap();
        store.db.execute(sql, []).unwrap();
        add(&mut store, 10, 2, &raw("b", "Subject: Folder\r\n"), 20, true);
        assert_eq!(subjects(&store, Some("home"), Folder::Inbox), ["Folder", "Both"]);
        check(&store);
    }

    /// Adds the folders that Gmail has when All Mail is hidden, beside those of `home`.
    fn hide_all_mail(store: &mut Store) -> [i64; 3] {
        let all: [(&str, Option<&str>); 3] = [
            ("All Mail", Some("all")),
            ("Spam", Some("spam")),
            ("Trash", Some("trash")),
        ];
        let more = [("INBOX", Some("inbox")), ("Sent", Some("sent")), ("Own", None)];
        store.set_folders(2, &[all, more].concat()).unwrap();
        let folders = store.folders(2).unwrap();
        ["INBOX", "Sent", "Own"].map(|path| folders.iter().find(|one| one.path == path).unwrap().id)
    }

    /// Stores a message of `home` that came from a folder with this id, which `add` cannot tell.
    fn add_home(store: &mut Store, folder: i64, id: u64, text: &str, labels: &[&str]) -> i64 {
        let labels: Vec<String> = labels.iter().map(|name| name.to_string()).collect();
        let sql = "SELECT count(*) + 100 FROM message";
        let number: u32 = store.db.query_row(sql, [], |row| row.get(0)).unwrap();
        let place = Place {
            folder,
            server_uid: Some(number),
            seen: false,
            flagged: false,
            answered: false,
        };
        let arrived = Arrived {
            account: 2,
            received: id as i64,
            gmail: Some((id, id)),
            uid_validity: None,
            place,
        };
        store.add_message(&parse(text.as_bytes()), arrived, &labels).unwrap()
    }

    #[test]
    fn new_mail_shows_while_there_is_an_inbox_and_all_mail() {
        let (_dir, mut store) = store();
        let old = add_home(&mut store, 11, 1, &raw("a", "Subject: Old\r\n"), &["\\Inbox"]);
        let [inbox, sent, own] = hide_all_mail(&mut store);
        add_home(&mut store, inbox, 2, &raw("b", "Subject: New\r\n"), &[]);
        add_home(&mut store, sent, 3, &raw("c", "Subject: Answer\r\n"), &[]);
        add_home(&mut store, own, 4, &raw("d", "Subject: Filed\r\n"), &[]);
        // Also there with its label, and once.
        assert_eq!(add_home(&mut store, inbox, 1, &raw("a", "Subject: Old\r\n"), &[]), old);
        check(&store);
        assert_eq!(subjects(&store, Some("home"), Folder::Inbox), ["New", "Old"]);
        assert_eq!(subjects(&store, Some("home"), Folder::Sent), ["Answer"]);
        let others = store.other_folders("home").unwrap();
        assert_eq!(others.iter().map(|one| one.name.as_str()).collect::<Vec<_>>(), ["Own"]);
        let unread = store.unread_counts().unwrap();
        assert!(unread.contains(&(view(Some("home"), Folder::Inbox), 2)));
    }

    #[test]
    fn old_mail_shows_while_an_account_moves_to_or_from_gmail() {
        let (_dir, mut store) = store();
        let first = add_home(&mut store, 11, 1, &raw("a", "Subject: In\r\n"), &["\\Inbox"]);
        add_home(&mut store, 11, 2, &raw("b", "Subject: Filed\r\n"), &[]);
        add(&mut store, 1, 0, &raw("w", "Subject: Work\r\n"), 10, false);
        let kind = |store: &Store, account: i64, kind: &str| {
            let sql = "UPDATE account SET kind = ?2 WHERE id = ?1";
            store.db.execute(sql, params![account, kind]).unwrap();
            crate::sync::forget_server(&store.db, account).unwrap();
        };
        kind(&store, 2, "imap");
        check(&store);
        assert_eq!(subjects(&store, Some("home"), Folder::Inbox), ["In"]);
        assert_eq!(subjects(&store, Some("home"), Folder::Archive), ["Filed"]);
        // The same message at the new server, in its inbox.
        let [inbox, ..] = hide_all_mail(&mut store);
        let arrived = Arrived {
            account: 2,
            received: 1,
            gmail: None,
            uid_validity: None,
            place: Place {
                folder: inbox,
                server_uid: Some(9),
                seen: false,
                flagged: false,
                answered: false,
            },
        };
        let again = store.add_message(&parse(raw("a", "Subject: In\r\n").as_bytes()), arrived, &[]);
        assert_eq!(again.unwrap(), first);
        check(&store);
        assert_eq!(subjects(&store, Some("home"), Folder::Inbox), ["In"]);

        // The other way around: All Mail of Gmail is listed beside the old inbox.
        kind(&store, 1, "gmail");
        store
            .set_folders(1, &[("INBOX", Some("inbox")), ("All Mail", Some("all"))])
            .unwrap();
        check(&store);
        assert_eq!(subjects(&store, Some("work"), Folder::Inbox), ["Work"]);
    }

    #[test]
    fn copies_with_other_text_are_two_rows() {
        let (_dir, mut store) = store();
        let mail = dated("a", "Code", "");
        add(&mut store, 1, 0, &mail, 10, true);
        add(&mut store, 21, 1, &mail.replace("Hello a", "Hello b"), 10, true);
        assert_eq!(rows(&store, None, Folder::Inbox).len(), 2);
        check(&store);
    }

    /// Lists the conversation once for each message would be as many writes as it has messages.
    #[test]
    fn a_renumbered_folder_lists_a_conversation_once() {
        let (_dir, mut store) = store();
        for number in 1..=50 {
            let reply = raw(&format!("n{number}"), "In-Reply-To: <x@example.com>\r\n");
            add(&mut store, 1, 0, &reply, number, true);
        }
        store
            .db
            .execute_batch(
                "CREATE TEMP TABLE written (n);
                 CREATE TEMP TRIGGER counted AFTER INSERT ON listing BEGIN INSERT INTO written VALUES (1); END;",
            )
            .unwrap();
        assert!(store.set_uid_validity(1, 5).unwrap());
        let sql = "SELECT count(*) FROM written";
        assert_eq!(store.db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap(), 1);
        check(&store);
    }

    /// Each message that is somewhere outside Spam and Trash shows in a list of its account, in the Inbox when a place
    /// or label says so, and the unread count of the Inbox is that of its rows.
    fn nothing_is_missing(store: &Store, step: usize) {
        for (account, uid) in [(1, "work"), (2, "home")] {
            let ids = |folder: Folder| -> Vec<String> {
                rows(store, Some(uid), folder).into_iter().map(|row| row.id).collect()
            };
            let inbox = ids(Folder::Inbox);
            let mut listed = inbox.clone();
            for folder in [Folder::Sent, Folder::Drafts, Folder::Archive] {
                listed.extend(ids(folder));
            }
            for other in store.other_folders(uid).unwrap() {
                listed.extend(ids(Folder::Other(other.id)));
            }
            let mut once = inbox.clone();
            once.sort();
            once.dedup();
            assert_eq!(once.len(), inbox.len(), "twice, step {step}");

            let sql = "SELECT conversation.uid, max(coalesce(folder.role, '') = 'inbox'
                   OR (EXISTS (SELECT 1 FROM folder AS every WHERE every.account_id = ?1 AND every.role = 'all')
                     AND EXISTS (SELECT 1 FROM message_label JOIN label ON label.id = label_id
                       WHERE message_id = message.id AND name = '\\Inbox')))
                 FROM message JOIN conversation ON conversation.id = conversation_id
                   JOIN held ON held.message_id = message.id JOIN folder ON folder.id = held.folder_id
                 WHERE message.account_id = ?1 AND coalesce(folder.role, '') NOT IN ('spam', 'trash')
                 GROUP BY conversation.uid";
            let mut read = store.db.prepare(sql).unwrap();
            let held = read.query_map([account], |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)));
            for (conversation, in_inbox) in held.unwrap().map(Result::unwrap) {
                assert!(listed.contains(&conversation), "missing, step {step}");
                assert!(
                    !in_inbox || inbox.contains(&conversation),
                    "not in the inbox, step {step}"
                );
            }

            let unread = rows(store, Some(uid), Folder::Inbox)
                .iter()
                .filter(|row| row.unread)
                .count();
            let counts = store.unread_counts().unwrap();
            let wanted = view(Some(uid), Folder::Inbox);
            let counted = counts.iter().find(|(found, _)| *found == wanted).map_or(0, |one| one.1);
            assert_eq!(counted, unread, "unread, step {step}");
        }
    }

    #[test]
    fn random_changes_keep_the_lists_right_after_every_step() {
        let (_dir, mut store) = store();
        // The same steps each time.
        let mut seed = 1_u64;
        let mut random = move |most: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % most
        };
        let pure = [
            ("All Mail", Some("all")),
            ("Spam", Some("spam")),
            ("Trash", Some("trash")),
        ];
        let folders_too = [("INBOX", Some("inbox")), ("Sent", Some("sent")), ("Own", None)];
        let sets = [
            pure.to_vec(),
            [pure, folders_too].concat(),
            [&pure[1..], &folders_too[..]].concat(),
        ];
        for step in 0..600 {
            let account = 1 + random(2) as i64;
            let folders = store.folders(account).unwrap();
            let folder = folders[random(folders.len())].clone();
            let uid_validity = folder.uid_validity.unwrap_or(1);
            store.set_uid_validity(folder.id, uid_validity).unwrap();
            let numbers = store.known_numbers(folder.id, uid_validity).unwrap();
            let some = numbers.get(random(numbers.len().max(1))).copied();
            let labels: Vec<String> = ["\\Inbox", "\\Sent", "Travel"]
                .iter()
                .filter(|_| random(2) == 0)
                .map(|name| name.to_string())
                .collect();
            match random(8) {
                0..=2 => {
                    let id = random(8) as u64 + 1;
                    let head = match id {
                        1 => String::new(),
                        _ => format!("Message-ID: <{id}@example.com>\r\n"),
                    };
                    let text = format!("{head}Subject: S{id}\r\n\r\nText {id}");
                    let arrived = Arrived {
                        account,
                        received: id as i64,
                        gmail: (account == 2).then_some((id, id % 3 + 1)),
                        uid_validity: Some(uid_validity),
                        place: Place {
                            folder: folder.id,
                            // Gmail has a message in a folder once, so its number there goes with it.
                            server_uid: Some(if account == 2 { id as u32 } else { 1000 + step as u32 }),
                            seen: random(2) == 0,
                            flagged: false,
                            answered: false,
                        },
                    };
                    let all = folder.role.as_deref() == Some("all");
                    let labels = if all { &labels[..] } else { &[] };
                    store.add_message(&parse(text.as_bytes()), arrived, labels).unwrap();
                }
                3 => {
                    let flags = Flags {
                        seen: random(2) == 0,
                        flagged: false,
                        answered: false,
                    };
                    let flags: Vec<(u32, Flags)> = some.map(|number| (number, flags)).into_iter().collect();
                    store.set_flags(folder.id, uid_validity, &flags).unwrap();
                }
                4 if folder.role.as_deref() == Some("all") => {
                    let labels: Vec<(u32, Vec<String>)> = some.map(|number| (number, labels)).into_iter().collect();
                    store.set_labels(folder.id, uid_validity, &labels).unwrap();
                }
                4 | 5 => {
                    let gone: Vec<u32> = some.into_iter().collect();
                    store.remove_numbers(folder.id, uid_validity, &gone).unwrap();
                }
                // A renumbering alone changes nothing that shows.
                6 if random(2) == 0 => {
                    let seen = |store: &Store| {
                        let lists = [Folder::Inbox, Folder::Archive].map(|one| subjects(store, None, one));
                        (lists, store.unread_counts().unwrap())
                    };
                    let before = seen(&store);
                    store.set_uid_validity(folder.id, uid_validity + 1).unwrap();
                    assert!(seen(&store) == before, "renumbered, step {step}");
                }
                6 => {
                    store.finish_renumbering(folder.id, 1 + random(3)).unwrap();
                }
                _ => store.set_folders(2, &sets[random(sets.len())]).unwrap(),
            }
            check(&store);
            nothing_is_missing(&store, step);
        }
    }

    #[test]
    fn a_label_that_is_used_again_is_the_same_folder() {
        let (_dir, mut store) = store();
        let id = add(&mut store, 11, 1, &raw("a", "Subject: Trip\r\n"), 10, true);
        let set = |store: &Store, names: &[&str]| {
            let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
            crate::sync::set_labels(&store.db, 2, id, &names).unwrap();
        };
        let travel = Folder::Other("travel".into());
        set(&store, &["Travel"]);
        assert_eq!(subjects(&store, Some("home"), travel.clone()), ["Trip"]);
        set(&store, &[]);
        assert!(store.other_folders("home").unwrap().is_empty());
        set(&store, &["Travel"]);
        assert_eq!(store.other_folders("home").unwrap()[0].id, "travel");
        assert_eq!(subjects(&store, Some("home"), travel), ["Trip"]);
    }

    /// Far above what a slow computer needs, and far below what listing a message once for each one like it takes.
    const LIMIT_3000: Duration = Duration::from_secs(600);

    /// Stores the same message again and again, as a mail loop does, and then removes all, each within `limit`.
    fn same_message_many_times(count: u32, limit: Duration) {
        let (_dir, mut store) = store();
        // Without waiting for the disk, which would be most of the time on a slow computer.
        store.db.execute_batch("PRAGMA synchronous = OFF").unwrap();
        store.set_uid_validity(1, 5).unwrap();
        let mail = parse(dated("a", "Again", "").as_bytes());
        let start = Instant::now();
        for number in 1..=count {
            let arrived = Arrived {
                account: 1,
                received: 10,
                gmail: None,
                uid_validity: Some(5),
                place: Place {
                    folder: 1,
                    server_uid: Some(number),
                    seen: false,
                    flagged: false,
                    answered: false,
                },
            };
            store.add_message(&mail, arrived, &[]).unwrap();
            assert!(start.elapsed() < limit, "{number} arrived in {:?}", start.elapsed());
        }
        assert_eq!(rows(&store, None, Folder::Inbox)[0].count, count as usize);
        check(&store);
        let numbers: Vec<u32> = (1..=count).collect();
        let start = Instant::now();
        assert_eq!(store.remove_numbers(1, 5, &numbers).unwrap(), numbers.len());
        assert!(start.elapsed() < limit, "removed in {:?}", start.elapsed());
        assert_eq!(check(&store), 0);
    }

    #[test]
    fn many_identical_messages_do_not_freeze_the_store() {
        same_message_many_times(300, Duration::from_secs(15));
    }

    #[test]
    fn thousands_of_identical_messages_arrive_and_go() {
        same_message_many_times(3000, LIMIT_3000);
    }

    /// Lists the conversation once for each change would take minutes.
    #[test]
    fn a_long_conversation_is_marked_read_fast() {
        let (_dir, mut store) = store();
        store.set_uid_validity(1, 5).unwrap();
        let work = store.db.unchecked_transaction().unwrap();
        // Listed once at the end, which fills the database much faster.
        crate::sync::listed_once(&work, || {
            work.execute_batch(
                "CREATE TEMP TABLE n AS
                   WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) SELECT i FROM n;
                 INSERT INTO conversation (id, account_id) VALUES (1, 1);
                 INSERT INTO message (id, account_id, conversation_id, received, sender_name, sender_address, subject,
                   preview, size, headers) SELECT i, 1, 1, i, 'Ana', 'ana@example.com', 's', 'p', 1, x'' FROM n;
                 INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered)
                   SELECT 1, 1, i, i, i, 0, 0, 0 FROM n;",
            )
        })
        .unwrap();
        work.commit().unwrap();
        assert!(rows(&store, None, Folder::Inbox)[0].unread);
        let read = Flags {
            seen: true,
            flagged: false,
            answered: false,
        };
        let flags: Vec<(u32, Flags)> = (1..=2000).map(|number| (number, read)).collect();
        let start = Instant::now();
        assert_eq!(store.set_flags(1, 5, &flags).unwrap().len(), 2000);
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        assert!(!rows(&store, None, Folder::Inbox)[0].unread);
        check(&store);
    }

    #[test]
    fn mail_from_before_the_lists_is_listed() {
        let (dir, keys) = (tempfile::tempdir().unwrap(), MemoryKeys::default());
        let mut store = crate::open(dir.path(), &keys, &UPGRADES[..UPGRADES.len() - 1]).unwrap();
        store.db.execute_batch(SETUP).unwrap();
        add(&mut store, 1, 0, &raw("a", "Subject: Old\r\n"), 10, true);
        drop(store);
        let store = Store::open(dir.path(), &keys).unwrap();
        assert_eq!(subjects(&store, Some("work"), Folder::Inbox), ["Old"]);
    }

    /// The limits are far above what a fast computer needs, and far below what reading every message for each row would
    /// take.
    #[test]
    fn a_large_inbox_is_listed_fast() {
        let (_dir, store) = store();
        // Listed in one step at the end, which fills the database much faster.
        store
            .db
            .execute_batch(
                "BEGIN;
                 DROP TRIGGER place_listed;
                 CREATE TEMP TABLE n AS
                   WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000) SELECT i FROM n;
                 INSERT INTO conversation (id, account_id) SELECT i, 1 FROM n;
                 INSERT INTO message (id, account_id, conversation_id, received, sender_name, sender_address, subject,
                   preview, size, headers) SELECT i, 1, i, i, 'Ana', 'ana@example.com', 's' || i, 'p', 1, x'' FROM n;
                 INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered)
                   SELECT 1, 1, i, i, i, i % 10 != 0, 0, 0 FROM n;
                 INSERT INTO listing
                   SELECT account_id, box, conversation_id, max(received), message_id, sum(unread) > 0, NULL
                   FROM boxed GROUP BY conversation_id, box;
                 COMMIT;",
            )
            .unwrap();

        for account in [Some("work"), None] {
            let accounts = store.shown(account).unwrap();
            let explain = format!("EXPLAIN QUERY PLAN {}", slice_sql(&accounts));
            let mut values: Vec<&dyn ToSql> = vec![&200, &0];
            values.extend(accounts.iter().map(|_| &"inbox" as &dyn ToSql));
            let plan: Vec<String> = store
                .db
                .prepare(&explain)
                .unwrap()
                .query_map(params_from_iter(values), |row| row.get(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let plan = plan.join("\n");
            assert!(
                plan.contains("listing_newest") && !plan.contains("TEMP B-TREE"),
                "{plan}"
            );

            let inbox = view(account, Folder::Inbox);
            let oldest: Vec<String> = store
                .db
                .prepare("SELECT uid FROM conversation WHERE id <= 4 ORDER BY id")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            let start = Instant::now();
            let slice = store.list(&inbox, 0, 1, &oldest).unwrap();
            assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
            assert_eq!(slice.kept, [Some(99_999), Some(99_998), Some(99_997), Some(99_996)]);
            for from in [0, 99_800] {
                let start = Instant::now();
                let slice = store.list(&inbox, from, 200, &[]).unwrap();
                assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
                assert_eq!((slice.total, slice.rows.len()), (100_000, 200));
                assert_eq!(slice.rows[0].subject, format!("s{}", 100_000 - from));
            }
        }
        let start = Instant::now();
        let counts = store.unread_counts().unwrap();
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        assert_eq!(counts[0], (view(Some("work"), Folder::Inbox), 10_000));
    }

    /// The same for two accounts where each message of one is a copy of one in the other, which is the most work to
    /// leave out. The limits leave room for SQLite without optimizations, as the tests build it.
    #[test]
    fn a_large_inbox_of_copies_is_listed_fast() {
        let (_dir, store) = store();
        store
            .db
            .execute_batch(
                "BEGIN;
                 DROP TRIGGER place_listed;
                 CREATE TEMP TABLE n AS
                   WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000)
                   SELECT i, account, i + iif(account = 1, 0, 100000) AS id, iif(account = 1, 1, 21) AS folder
                   FROM n, (SELECT 1 AS account UNION ALL SELECT 3);
                 INSERT INTO conversation (id, account_id) SELECT id, account FROM n;
                 INSERT INTO message (id, account_id, conversation_id, message_id, received, sent, sender_name,
                   sender_address, subject, preview, size, headers) SELECT id, account, id, i || '@example.com', i, i,
                   'Ana', 'ana@example.com', 's' || i, 'p', 1, x'' FROM n;
                 INSERT INTO place (account_id, folder_id, server_uid, message_id, received, seen, flagged, answered)
                   SELECT account, folder, i, id, i, i % 10 != 0, 0, 0 FROM n;
                 INSERT INTO listing SELECT account_id, box, conversation_id, newest, message_id, unread,
                   (SELECT copy FROM copy_key WHERE copy_key.message_id = found.message_id)
                   FROM (SELECT account_id, box, conversation_id, max(received) AS newest, message_id,
                     sum(unread) > 0 AS unread FROM boxed GROUP BY conversation_id, box) AS found;
                 COMMIT;",
            )
            .unwrap();

        let accounts = store.shown(None).unwrap();
        let explain = format!("EXPLAIN QUERY PLAN {}", slice_sql(&accounts));
        let values = params![200, 0, "inbox", "\\Inbox", "inbox"];
        let plan: Vec<String> = store
            .db
            .prepare(&explain)
            .unwrap()
            .query_map(values, |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let plan = plan.join("\n");
        assert!(plan.contains("listing_copy") && !plan.contains("TEMP B-TREE"), "{plan}");

        let keep: Vec<String> = store
            .db
            .prepare("SELECT uid FROM conversation WHERE id IN (1, 2, 3, 100001) ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let all = view(None, Folder::Inbox);
        let start = Instant::now();
        let slice = store.list(&all, 0, 1, &keep).unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        assert_eq!(slice.kept, [Some(99_999), Some(99_998), Some(99_997), None]);
        for from in [0, 99_800] {
            let start = Instant::now();
            let slice = store.list(&all, from, 200, &[]).unwrap();
            assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
            assert_eq!((slice.total, slice.rows.len()), (100_000, 200));
            assert_eq!(slice.rows[0].subject, format!("s{}", 100_000 - from));
            let copied = |row: &Row| row.account == "work" && row.also == ["hidden"];
            assert!(slice.rows.iter().all(copied));
        }
        let start = Instant::now();
        let counts = store.unread_counts().unwrap();
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        assert!(counts.contains(&(view(None, Folder::Inbox), 10_000)));
    }
}
