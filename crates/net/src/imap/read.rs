//! Reads the replies of a server, with limits on every size, and takes from them what Heron needs.

use super::{folders::utf7, ImapError};
use crate::setup::CheckError;
use std::{borrow::Cow, ops::RangeInclusive, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt},
    time::{timeout, Instant},
};

/// For each step that waits for the server.
pub(super) const PATIENCE: Duration = Duration::from_secs(60);
/// For each `STEP` of a reply. A large message on a slow line arrives as long as it grows, and a server cannot keep this
/// waiting with a few bytes at a time.
const LONGEST_STEP: Duration = Duration::from_secs(15 * 60);
const STEP: usize = 1 << 20;
/// The answer to a search is one line with all numbers.
const MOST_LINE: usize = 16 << 20;
/// Some servers say a smaller size than a message has, so this is above the largest message.
const MOST_LITERAL: usize = 2 * super::MOST_MESSAGE as usize;
const MOST_REPLY: usize = MOST_LITERAL + (1 << 20);
const MOST_ITEMS: usize = 10_000;
const MOST_DEPTH: u8 = 8;

pub(super) trait Source {
    /// The next reply, with the literals in it, and without the line break at its end.
    async fn response(&mut self) -> Result<Vec<u8>, ImapError>;
}

impl<S: AsyncBufRead + Unpin> Source for S {
    async fn response(&mut self) -> Result<Vec<u8>, ImapError> {
        let mut end = Instant::now() + LONGEST_STEP;
        let mut next = STEP;
        let mut all = vec![];
        // `Some` while a literal is read, with the bytes that are still to come.
        let mut literal: Option<usize> = None;
        let mut line = 0;
        loop {
            if Instant::now() > end {
                return Err(CheckError::TooSlow.into());
            }
            let bytes = timeout(PATIENCE, self.fill_buf())
                .await
                .map_err(|_| CheckError::TooSlow)?
                .map_err(|_| ImapError::Lost)?;
            if bytes.is_empty() {
                return Err(ImapError::Lost);
            }
            let (used, whole) = match literal {
                Some(left) => (left.min(bytes.len()), false),
                None => match bytes.iter().position(|b| *b == b'\n') {
                    Some(at) => (at + 1, true),
                    None => (bytes.len(), false),
                },
            };
            all.extend_from_slice(&bytes[..used]);
            self.consume(used);
            if all.len() >= next {
                (end, next) = (Instant::now() + LONGEST_STEP, all.len() + STEP);
            }
            if let Some(left) = &mut literal {
                *left -= used;
                if *left == 0 {
                    (literal, line) = (None, all.len());
                }
                continue;
            }
            if all.len() - line > MOST_LINE || all.len() > MOST_REPLY {
                return Err(CheckError::Unexpected.into());
            }
            if !whole {
                continue;
            }
            match literal_after(&all[line..]) {
                Some(size) if size > MOST_LITERAL || all.len() + size > MOST_REPLY => {
                    return Err(CheckError::Unexpected.into())
                }
                Some(0) => line = all.len(),
                Some(size) => literal = Some(size),
                None => {
                    all.pop();
                    if all.last() == Some(&b'\r') {
                        all.pop();
                    }
                    return Ok(all);
                }
            }
        }
    }
}

/// The size of the literal that follows a line that ends like `{12}`.
fn literal_after(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"}\r\n")?;
    let open = line.iter().rposition(|b| *b == b'{')?;
    number(&line[open + 1..])
}

fn number<T: std::str::FromStr>(text: &[u8]) -> Option<T> {
    text.first().filter(|b| b.is_ascii_digit())?;
    std::str::from_utf8(text).ok()?.parse().ok()
}

#[derive(Debug, PartialEq)]
pub(super) enum Value<'a> {
    /// A word, also `NIL`.
    Atom(&'a [u8]),
    /// A quoted text or a literal.
    Text(Cow<'a, [u8]>),
    List(Vec<Value<'a>>),
}

impl<'a> Value<'a> {
    pub(super) fn bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Atom(word) => Some(word),
            Value::Text(text) => Some(text),
            Value::List(_) => None,
        }
    }
}

/// The values of a reply, or `None` when it cannot be read.
pub(super) fn values(mut input: &[u8]) -> Option<Vec<Value<'_>>> {
    let mut left = MOST_ITEMS;
    list(&mut input, 0, &mut left)
}

fn list<'a>(input: &mut &'a [u8], depth: u8, left: &mut usize) -> Option<Vec<Value<'a>>> {
    let mut all = vec![];
    loop {
        let rest: &'a [u8] = input;
        let Some(&first) = rest.first() else {
            return (depth == 0).then_some(all);
        };
        *input = &rest[1..];
        let value = match first {
            b' ' => continue,
            b')' => return (depth > 0).then_some(all),
            b'(' if depth < MOST_DEPTH => Value::List(list(input, depth + 1, left)?),
            b'(' => return None,
            b'"' => Value::Text(quoted(input)?),
            b'{' => {
                let close = rest.iter().position(|b| *b == b'}')?;
                let size: usize = number(&rest[1..close])?;
                let data = rest[close + 1..].strip_prefix(b"\r\n")?;
                let text = data.get(..size)?;
                *input = &data[size..];
                Value::Text(Cow::Borrowed(text))
            }
            _ => {
                // A part such as `BODY[HEADER.FIELDS (SUBJECT)]` is one word.
                // A flag or label can hold an open bracket of its own.
                let mut inside = false;
                let length = rest.iter().enumerate().position(|(at, b)| {
                    inside = match b {
                        b'[' => inside || rest[..at].eq_ignore_ascii_case(b"BODY"),
                        b']' => false,
                        _ => inside,
                    };
                    !inside && matches!(b, b' ' | b'(' | b')' | b'"')
                });
                let (word, after) = rest.split_at(length.unwrap_or(rest.len()));
                *input = after;
                Value::Atom(word)
            }
        };
        *left = left.checked_sub(1)?;
        all.push(value);
    }
}

fn quoted<'a>(input: &mut &'a [u8]) -> Option<Cow<'a, [u8]>> {
    let rest: &'a [u8] = input;
    let mut plain = vec![];
    let mut escaped = false;
    for (at, &b) in rest.iter().enumerate() {
        match b {
            _ if escaped => {
                plain.push(b);
                escaped = false;
            }
            b'\\' => escaped = true,
            b'"' => {
                *input = &rest[at + 1..];
                // Without escapes, the text is as it stands.
                return Some(match plain.len() == at {
                    true => Cow::Borrowed(&rest[..at]),
                    false => Cow::Owned(plain),
                });
            }
            _ => plain.push(b),
        }
    }
    None
}

/// What one FETCH reply says about a message.
#[derive(Debug, Default)]
pub(super) struct Fetch<'a> {
    pub uid: Option<u32>,
    pub flags: Option<Vec<String>>,
    pub labels: Option<Vec<String>>,
    pub id: Option<u64>,
    pub thread: Option<u64>,
    pub size: Option<u32>,
    pub date: Option<i64>,
    pub body: Option<Cow<'a, [u8]>>,
}

/// `None` for another reply, and `Some(None)` for a FETCH reply that cannot be read.
pub(super) fn fetch(reply: &[u8]) -> Option<Option<Fetch<'_>>> {
    let space = reply.iter().position(|b| *b == b' ')?;
    number::<u32>(&reply[..space])?;
    let rest = &reply[space + 1..];
    let word = rest.get(..6)?;
    word.eq_ignore_ascii_case(b"FETCH ").then(|| attributes(&rest[6..]))
}

fn attributes(input: &[u8]) -> Option<Fetch<'_>> {
    let mut all = values(input)?;
    let Some(Value::List(list)) = all.pop() else {
        return None;
    };
    let mut fetch = Fetch::default();
    let mut list = list.into_iter();
    while let (Some(name), Some(value)) = (list.next(), list.next()) {
        let Value::Atom(name) = name else {
            return None;
        };
        let word = value.bytes();
        match name.to_ascii_uppercase().as_slice() {
            b"UID" => fetch.uid = word.and_then(number),
            b"RFC822.SIZE" => fetch.size = word.and_then(number),
            b"X-GM-MSGID" => fetch.id = word.and_then(number),
            b"X-GM-THRID" => fetch.thread = word.and_then(number),
            b"INTERNALDATE" => fetch.date = word.and_then(date),
            b"FLAGS" => {
                fetch.flags = texts(&value).map(|mut flags| {
                    flags.retain(|flag| !flag.eq_ignore_ascii_case("\\Recent"));
                    flags
                })
            }
            b"X-GM-LABELS" => fetch.labels = texts(&value).map(|all| all.iter().map(|label| utf7(label)).collect()),
            b"BODY[]" => {
                fetch.body = match value {
                    Value::Text(text) => Some(text),
                    _ => None,
                }
            }
            _ => {}
        }
    }
    Some(fetch)
}

/// Every item of a list, or `None` when one is not a text.
fn texts(value: &Value) -> Option<Vec<String>> {
    let Value::List(list) = value else {
        return None;
    };
    let text = |item: &Value| item.bytes().map(|b| String::from_utf8_lossy(b).into_owned());
    list.iter().map(text).collect()
}

/// A date such as `17-Jul-1996 02:44:25 -0700`, in seconds since 1970.
fn date(text: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?;
    let mut parts = text.trim_start().split([' ', '-', ':']);
    let mut next = || parts.next();
    let day: i64 = next()?.parse().ok()?;
    let month = next()?;
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = 1 + months.iter().position(|m| m.eq_ignore_ascii_case(month))? as i64;
    let mut small = || next()?.parse::<i64>().ok().filter(|n| (0..10_000).contains(n));
    let (year, hour, minute, second) = (small()?, small()?, small()?, small()?);
    // The sign of the zone was also a place to split, when it is a minus.
    let zone = text.get(text.len().checked_sub(5)?..)?;
    let offset: i64 = zone.get(1..)?.parse().ok().filter(|n| (0..10_000).contains(n))?;
    let offset = (offset / 100 * 60 + offset % 100) * 60;
    let offset = if zone.starts_with('-') { -offset } else { offset };
    if !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970, counted in years that start in March, so that the leap day comes last.
    let year = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + of_year - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// The number in a code such as `OK [UIDVALIDITY 7]`.
pub(super) fn code(reply: &[u8], name: &str) -> Option<u64> {
    let rest = reply.strip_prefix(b"OK [")?.strip_prefix(name.as_bytes())?;
    let rest = rest.strip_prefix(b" ")?;
    number(&rest[..rest.iter().position(|b| *b == b']')?])
}

/// For `OK [MESSAGELIMIT 1000 23221]`, the lowest number that the command got to (RFC 9738). `None` for another end,
/// and `Some(None)` for a number that cannot be read.
pub(super) fn limited(end: &[u8]) -> Option<Option<u32>> {
    let rest = end.strip_prefix(b"OK [MESSAGELIMIT ")?;
    let code = rest.split(|b| *b == b']').next()?;
    Some(code.split(|b| *b == b' ').nth(1).and_then(number))
}

/// The count of `12 EXISTS`.
pub(super) fn exists(reply: &[u8]) -> Option<u32> {
    number(reply.strip_suffix(b" EXISTS")?)
}

/// Whether a reply says that mail arrived or left.
pub(super) fn mentions(reply: &[u8]) -> bool {
    exists(reply).is_some()
        || reply.ends_with(b" EXPUNGE")
        || (reply.starts_with(b"VANISHED ") && !reply.starts_with(b"VANISHED (EARLIER)"))
}

/// `None` for another reply, and `Some(None)` for numbers that cannot be read.
pub(super) fn search(reply: &[u8]) -> Option<Option<Vec<u32>>> {
    let rest = reply.strip_prefix(b"SEARCH")?;
    // A server with CONDSTORE can add the highest of the changes in parentheses.
    let rest = rest.split(|b| *b == b'(').next()?;
    let words = rest.split(|b| *b == b' ').filter(|word| !word.is_empty());
    Some(words.map(number).collect())
}

/// `None` for another reply, and `Some(None)` for a set that cannot be read.
pub(super) fn vanished(reply: &[u8]) -> Option<Option<Vec<RangeInclusive<u32>>>> {
    let rest = reply.strip_prefix(b"VANISHED ")?;
    let rest = rest.strip_prefix(b"(EARLIER) ").unwrap_or(rest);
    let range = |part: &[u8]| {
        let mut ends = part.split(|b| *b == b':').map(number::<u32>);
        let first = ends.next()??;
        let last = match ends.next() {
            Some(end) => end?,
            None => first,
        };
        Some(first.min(last)..=first.max(last))
    };
    Some(rest.split(|b| *b == b',').map(range).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{duplex, AsyncWriteExt, BufReader},
        time::sleep,
    };

    #[tokio::test(start_paused = true)]
    async fn a_reply_on_a_slow_line_arrives_as_long_as_it_grows() {
        const SIZE: usize = 3 * STEP;
        // Each half minute. The first takes 24 minutes for all of it, and the second hours for one step.
        for (piece, arrives) in [(64 << 10, true), (1 << 10, false)] {
            let (mut server, client) = duplex(STEP);
            let write = async {
                let start = format!("* 1 FETCH (X {{{SIZE}}}\r\n");
                server.write_all(start.as_bytes()).await.unwrap();
                for _ in 0..SIZE / piece {
                    sleep(Duration::from_secs(30)).await;
                    server.write_all(&vec![b'a'; piece]).await.unwrap();
                }
                server.write_all(b")\r\n").await.unwrap();
                std::future::pending::<()>().await;
            };
            let mut client = BufReader::new(client);
            let reply = tokio::select! {
                reply = client.response() => reply,
                () = write => unreachable!(),
            };
            match arrives {
                true => assert!(reply.unwrap().len() > SIZE),
                false => assert_eq!(reply, Err(CheckError::TooSlow.into())),
            }
        }
    }

    #[test]
    fn dates_count_from_1970() {
        assert_eq!(date(b"01-Jan-1970 00:00:00 +0000"), Some(0));
        assert_eq!(date(b" 1-Jan-1970 01:30:00 +0130"), Some(0));
        assert_eq!(date(b"17-Jul-1996 02:44:25 -0700"), Some(837_596_665));
        assert_eq!(date(b"29-Feb-2024 00:00:00 +0000"), Some(1_709_164_800));
        for bad in ["", "yesterday", "1-Foo-2000 00:00:00 +0000", "1-Jan-2000"] {
            assert_eq!(date(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn values_can_be_quoted_escaped_or_literal() {
        let all = values(b"(a \"b \\\"c\\\\\" {3}\r\n) ( BODY[HEADER.FIELDS (SUBJECT)] NIL)").unwrap();
        let [Value::List(list)] = &all[..] else {
            panic!("{all:?}")
        };
        let texts: Vec<_> = list.iter().filter_map(Value::bytes).collect();
        let open = values(b"(a[ [b) c").unwrap();
        assert!(matches!(&open[..], [Value::List(two), _] if two.len() == 2), "{open:?}");
        let expected: [&[u8]; 5] = [b"a", b"b \"c\\", b") (", b"BODY[HEADER.FIELDS (SUBJECT)]", b"NIL"];
        assert_eq!(texts, expected);
        for bad in ["(a", "a)", "\"a", "{9}\r\nab", &"(".repeat(100)] {
            assert_eq!(values(bad.as_bytes()), None, "{bad}");
        }
    }
}
