//! Folders, their names, and what each one is for.

use super::read::{values, Value};
use base64::{prelude::BASE64_STANDARD_NO_PAD, Engine};

pub(super) const MOST_FOLDERS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Inbox,
    All,
    Drafts,
    Sent,
    Archive,
    Spam,
    Trash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// As the server writes it, and as [`Imap::open`](super::Imap::open) takes it.
    pub path: String,
    /// For people.
    pub name: String,
    pub separator: Option<char>,
    /// Some only hold other folders.
    pub opens: bool,
    pub role: Option<Role>,
}

const MARKS: [(&str, Role); 6] = [
    ("\\All", Role::All),
    ("\\Archive", Role::Archive),
    ("\\Drafts", Role::Drafts),
    ("\\Junk", Role::Spam),
    ("\\Sent", Role::Sent),
    ("\\Trash", Role::Trash),
];

/// Names that servers without marks commonly use, the most likely first.
const NAMES: [(Role, &[&str]); 5] = [
    (Role::Drafts, &["drafts", "draft"]),
    (Role::Sent, &["sent", "sent items", "sent messages", "sent mail"]),
    (Role::Archive, &["archive", "archives"]),
    (Role::Spam, &["spam", "junk", "junk e-mail", "junk email", "bulk mail"]),
    (
        Role::Trash,
        &["trash", "deleted items", "deleted messages", "deleted", "bin"],
    ),
];

/// The folder of a LIST reply, with the role that the server gives it.
pub(super) fn listed(reply: &[u8]) -> Option<Folder> {
    let all = values(reply.strip_prefix(b"LIST ")?)?;
    let [Value::List(marks), separator, path] = &all[..] else {
        return None;
    };
    let has = |mark: &str| {
        marks
            .iter()
            .any(|m| m.bytes().is_some_and(|m| m.eq_ignore_ascii_case(mark.as_bytes())))
    };
    let separator = match separator {
        Value::Text(text) => text.first().map(|b| char::from(*b)),
        _ => None,
    };
    // A name that is not UTF-8 or holds a line break could not be sent back.
    let path = std::str::from_utf8(path.bytes()?).ok()?;
    if path.contains(char::is_control) {
        return None;
    }
    let inbox = path.eq_ignore_ascii_case("INBOX");
    Some(Folder {
        path: path.to_string(),
        name: utf7(path),
        separator,
        opens: !has("\\Noselect") && !has("\\NonExistent"),
        role: match inbox {
            true => Some(Role::Inbox),
            false => MARKS.iter().find(|(mark, _)| has(mark)).map(|(_, role)| *role),
        },
    })
}

/// Gives each role to one folder at most. Gmail marks its folders itself, so a label of the person is never taken for
/// one.
pub(super) fn with_roles(mut folders: Vec<Folder>, gmail: bool) -> Vec<Folder> {
    let mut given = vec![];
    for folder in &mut folders {
        match folder.role {
            Some(role) if given.contains(&role) => folder.role = None,
            Some(role) => given.push(role),
            None => {}
        }
    }
    if gmail {
        return folders;
    }
    for (role, names) in NAMES {
        if given.contains(&role) {
            continue;
        }
        let found = names.iter().find_map(|name| {
            folders
                .iter()
                .position(|f| f.role.is_none() && f.opens && own_name(f).eq_ignore_ascii_case(name))
        });
        if let Some(at) = found {
            folders[at].role = Some(role);
        }
    }
    folders
}

/// The name of a folder at the top, or right below the inbox. A deeper one is the person's own.
fn own_name(folder: &Folder) -> &str {
    let Some((above, name)) = folder.separator.and_then(|s| folder.name.split_once(s)) else {
        return &folder.name;
    };
    match above.eq_ignore_ascii_case("INBOX") && !folder.separator.is_some_and(|s| name.contains(s)) {
        true => name,
        false => "",
    }
}

/// Decodes the modified UTF-7 of IMAP (RFC 3501, section 5.1.3). What is not in that form stays as it is.
pub(super) fn utf7(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let decoded = after.split_once('-').and_then(|(code, next)| {
            if code.is_empty() {
                return Some(("&".to_string(), next));
            }
            let bytes = BASE64_STANDARD_NO_PAD.decode(code.replace(',', "/")).ok()?;
            let (pairs, odd) = bytes.as_chunks::<2>();
            let units = pairs.iter().map(|pair| u16::from_be_bytes(*pair));
            let text = char::decode_utf16(units).collect::<Result<String, _>>().ok()?;
            odd.is_empty().then_some((text, next))
        });
        match decoded {
            Some((text, next)) => {
                out.push_str(&text);
                rest = next;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(lines: &[&str], gmail: bool) -> Vec<(String, Option<Role>)> {
        let all = lines.iter().filter_map(|line| listed(line.as_bytes())).collect();
        with_roles(all, gmail).into_iter().map(|f| (f.name, f.role)).collect()
    }

    #[test]
    fn names_are_decoded() {
        assert_eq!(utf7("Gr&APYA3w-e"), "Gr\u{f6}\u{df}e");
        assert_eq!(utf7("A &- B"), "A & B");
        assert_eq!(utf7("&ZeVnLIqe-"), "\u{65e5}\u{672c}\u{8a9e}");
        assert_eq!(utf7("R&D"), "R&D");
        assert_eq!(utf7("a & b - c"), "a & b - c");
    }

    #[test]
    fn a_role_is_never_guessed_twice() {
        let lines = [
            "LIST () \".\" inbox",
            "LIST () \".\" \"INBOX.Sent\"",
            "LIST () \".\" \"Sent Items\"",
            "LIST (\\Trash) \".\" \"Old\"",
            "LIST () \".\" \"Trash\"",
            "LIST () \".\" \"Projects.Drafts\"",
            "LIST (\\Noselect) \".\" \"Archive\"",
            "LIST () NIL \"Junk\"",
        ];
        let found = roles(&lines, false);
        let role = |name: &str| found.iter().find(|f| f.0 == name).unwrap().1;
        assert_eq!(role("inbox"), Some(Role::Inbox));
        assert_eq!(role("INBOX.Sent"), Some(Role::Sent));
        assert_eq!(role("Sent Items"), None);
        assert_eq!(role("Old"), Some(Role::Trash));
        assert_eq!(role("Trash"), None);
        assert_eq!(role("Projects.Drafts"), None);
        assert_eq!(role("Archive"), None);
        assert_eq!(role("Junk"), Some(Role::Spam));
        assert!(roles(&lines[1..3], true).iter().all(|f| f.1.is_none()));
    }
}
