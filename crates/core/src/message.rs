//! Takes a message apart, and puts its original bytes together again.

use crate::clean::LOOKALIKES;
use mail_parser::{
    preview_html, Charset, DateTime, Header, HeaderName, Message, MessageParser, MessagePart, PartFlags,
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt::{self, Write},
    panic,
};
use url::Url;

/// What follows the last of these is kept, and not taken apart. Each attachment is a file, so a message could otherwise fill the disk.
const MOST_PARTS: usize = 500;
/// A long conversation names every message before it. The first and the latest ones are enough to find it.
const MOST_REFERENCES: usize = 100;
/// The longest line that mail allows. A longer id is an accident or an attack.
const LONGEST_ID: usize = 998;
const LONGEST_SUBJECT: usize = 1000;
const LONGEST_NAME: usize = 255;
/// How much of the end of a long file name or address is kept.
const NAME_END: usize = 50;
const LONGEST_PREVIEW: usize = 200;
/// The parser reads no longer encoded word.
const LONGEST_WORD: usize = 996;

/// What Heron reads from a message when it arrives.
#[derive(Clone, PartialEq, Eq)]
pub struct Parsed {
    /// Without the angle brackets.
    pub message_id: Option<String>,
    /// From the References and In-Reply-To headers, each once.
    pub references: Vec<String>,
    /// When the sender says it was sent, in seconds since 1970 in UTC.
    pub sent: Option<i64>,
    pub sender_name: String,
    pub sender_address: String,
    pub subject: String,
    pub preview: String,
    /// Whether the message has more parts than are read, so some of it is not shown. Its bytes are all kept.
    pub cut_off: bool,
    pub stored: Stored,
}

/// A message in pieces. Put one after the other, they are the original bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct Stored {
    pub headers: Vec<u8>,
    /// In the order of the message. The first one is the message itself, and its headers are above.
    pub parts: Vec<Part>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Part {
    /// The part this one is inside, by its place in the list.
    pub parent: Option<usize>,
    pub headers: Vec<u8>,
    /// As it was sent, so still in base64 for example. `None` for an attachment that is no longer kept.
    pub body: Option<Vec<u8>>,
    /// What follows, such as the line that ends the part.
    pub after: Vec<u8>,
    pub attachment: Option<Attachment>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Attachment {
    /// As the sender wrote it, for showing. It can be empty, and it is not safe as a file name.
    pub name: String,
    pub kind: String,
    /// What an image in the text of a message is called there, without the angle brackets.
    pub content_id: Option<String>,
    /// In bytes, once decoded.
    pub size: usize,
}

// These never print the message, because debug output ends up in logs.
impl fmt::Debug for Parsed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Parsed({:?})", self.stored)
    }
}
impl fmt::Debug for Stored {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Stored({} bytes of headers, {:?})", self.headers.len(), self.parts)
    }
}
impl fmt::Debug for Part {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (body, attachment) = (self.body.as_ref().map(Vec::len), self.attachment.is_some());
        write!(
            f,
            "Part({} bytes of headers, {body:?} of body, attachment: {attachment})",
            self.headers.len()
        )
    }
}
impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Attachment({} bytes)", self.size)
    }
}

/// The text of a part.
#[derive(Clone, PartialEq, Eq)]
pub enum Text {
    Plain(String),
    Html(String),
}

fn parser() -> MessageParser {
    // The usual limits would hide the subject of a message with many recipients.
    MessageParser::new()
        .max_parts(100_000)
        .max_header_size(64 << 20)
        .max_headers(2_000_000)
        .max_header_values(8_000_000)
}

/// Reads any bytes as a message, as well as possible. This never fails, because one broken message must not stop the rest.
pub fn parse(raw: &[u8]) -> Parsed {
    guarded(raw, read)
}

/// The parser should never panic. If it does, the message is kept as plain text.
fn guarded(raw: &[u8], read: fn(&[u8]) -> Option<Parsed>) -> Parsed {
    panic::catch_unwind(|| read(raw))
        .ok()
        .flatten()
        .unwrap_or_else(|| Parsed {
            message_id: None,
            references: vec![],
            sent: None,
            sender_name: String::new(),
            sender_address: String::new(),
            subject: String::new(),
            preview: preview(&String::from_utf8_lossy(&raw[..raw.len().min(4 * LONGEST_PREVIEW)])),
            cut_off: false,
            stored: in_one_part(raw, 0),
        })
}

/// The original bytes, or `None` if an attachment is no longer kept.
pub fn rebuild(message: &Stored) -> Option<Vec<u8>> {
    let mut raw = message.headers.clone();
    for part in &message.parts {
        raw.extend_from_slice(&part.headers);
        raw.extend_from_slice(part.body.as_ref()?);
        raw.extend_from_slice(&part.after);
    }
    Some(raw)
}

/// The body of a part without its transfer encoding, such as base64. For the first part, give the headers of the message.
pub fn content(headers: &[u8], body: &[u8]) -> Vec<u8> {
    let raw = [&*mended(headers), body].concat();
    match parser().parse_headers(&raw) {
        Some(message) => message.root().root_part().decoded().into_owned(),
        None => body.to_vec(),
    }
}

/// What a part says it is, in lowercase, such as `text/html`.
pub(crate) fn kind(headers: &[u8]) -> String {
    let message = parser().parse_headers(headers);
    let kind = message
        .as_ref()
        .and_then(|message| message.root().root_part().content_type());
    kind.map_or_else(String::new, |kind| {
        format!("{}/{}", kind.ctype(), kind.subtype().unwrap_or("")).to_lowercase()
    })
}

/// The text of a part, from its headers and its body as it was sent. For the first part, give the headers of the message.
pub fn text(headers: &[u8], body: &[u8]) -> Text {
    let raw = [&*mended(headers), body].concat();
    let Some(message) = parser().parse_headers(&raw) else {
        return Text::Plain(decode(body, None));
    };
    let part = message.root().root_part();
    let kind = part.content_type();
    let html = kind.is_some_and(|kind| {
        let name = kind.subtype().unwrap_or(kind.ctype());
        name.eq_ignore_ascii_case("html") || name.eq_ignore_ascii_case("x-amp-html")
    });
    let bytes = part.decoded();
    let named = kind.and_then(|kind| charset(kind.attribute("charset")?.as_bytes()));
    let text = decode(&bytes, named.or_else(|| html.then(|| charset_in(&bytes)).flatten()));
    if html {
        return Text::Html(text);
    }
    let is = |name: &str, value: &str| {
        kind.is_some_and(|kind| kind.attribute(name).is_some_and(|got| got.eq_ignore_ascii_case(value)))
    };
    Text::Plain(if is("format", "flowed") {
        flowed(&text, is("delsp", "yes"))
    } else {
        text
    })
}

/// The headers as the parser can read them: with a blank line after them, and a transfer encoding such as `base64;` or `"base64"`
/// without its extra signs. Only for reading, because the original bytes stay as they are.
fn mended(headers: &[u8]) -> Cow<'_, [u8]> {
    const ENCODING: &[u8] = b"content-transfer-encoding:";
    let mut mended = Cow::Borrowed(headers);
    let mut start = 0;
    for line in headers.split_inclusive(|&byte| byte == b'\n') {
        if line
            .get(..ENCODING.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(ENCODING))
        {
            let end = line.iter().position(|&byte| byte == b';').unwrap_or(line.len());
            for (at, &byte) in line.iter().enumerate().skip(ENCODING.len()) {
                if byte == b'"' || (at >= end && !b"\r\n".contains(&byte)) {
                    mended.to_mut()[start + at] = b' ';
                }
            }
        }
        start += line.len();
    }
    let ended = headers.strip_suffix(b"\n").is_some_and(|rest| {
        let last = rest.rsplit(|&byte| byte == b'\n').next().unwrap_or(rest);
        last.iter().all(|byte| b" \t\r\x0c".contains(byte))
    });
    if !ended {
        let more = mended.to_mut();
        if !more.is_empty() && !more.ends_with(b"\n") {
            more.extend_from_slice(b"\r\n");
        }
        more.extend_from_slice(b"\r\n");
    }
    mended
}

/// Text that the program of the sender wrapped (RFC 3676): a line that ends in a space goes on in the next one. Quotes stay as
/// they are.
fn flowed(text: &str, delsp: bool) -> String {
    let (mut joined, mut open) = (String::new(), false);
    for (at, line) in text.lines().enumerate() {
        let quote = line.starts_with('>');
        // The program puts a space before a line that starts with one, or with a sign that means something here.
        let line = line.strip_prefix(' ').unwrap_or(line);
        let signature = line == "-- ";
        if at > 0 && (!open || quote || signature) {
            joined.push('\n');
        }
        open = !quote && !signature && line.ends_with(' ');
        joined.push_str(if open && delsp { &line[..line.len() - 1] } else { line });
    }
    joined
}

/// Without a charset, text that is not UTF-8 is most often from an old Windows program.
fn decode(bytes: &[u8], charset: Option<Charset>) -> String {
    let western = || Charset::from_label(b"windows-1252");
    let guess = || {
        if mostly_utf8(bytes) {
            None
        } else {
            western()
        }
    };
    charset.or_else(guess).unwrap_or_default().decode(bytes).into_owned()
}

/// Whether bytes are UTF-8, or UTF-8 with a few damaged ones and not another charset.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut good, mut bad) = (0, 0);
    for chunk in bytes.utf8_chunks() {
        good += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        bad += usize::from(!chunk.invalid().is_empty());
    }
    bad == 0 || good > bad
}

/// The charset of a label. Careless programs call every text ASCII, so that says nothing. The old Korean and Chinese charsets that
/// browsers refuse would turn all of a text into one sign.
fn charset(label: &[u8]) -> Option<Charset> {
    let label = label.trim_ascii();
    let ascii = ["us-ascii", "ascii", "ansi_x3.4-1968"];
    if ascii.iter().any(|name| label.eq_ignore_ascii_case(name.as_bytes())) {
        return None;
    }
    Charset::from_label(label).filter(|charset| *charset != Charset::Replacement)
}

/// The charset that HTML names in itself, near its start.
fn charset_in(html: &[u8]) -> Option<Charset> {
    let start = String::from_utf8_lossy(&html[..html.len().min(4096)]).to_lowercase();
    let mut tags = start
        .split("<meta")
        .skip(1)
        .map(|tag| tag.split('>').next().unwrap_or(tag));
    let after = tags.find_map(|tag| Some(tag.split_once("charset=")?.1.trim_start_matches(['"', '\'', ' '])))?;
    let end = after
        .find(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c))
        .unwrap_or(after.len());
    // The tag was just read as ASCII, so a charset in which it would not be, such as UTF-16, cannot be right.
    charset(&after.as_bytes()[..end]).filter(|charset| charset.decode(b"<meta") == "<meta")
}

/// The headers again, if they hold bytes that are not UTF-8, which the standard forbids and old programs send, or encoded words
/// that belong together. The parser reads those one at a time in a file name, which cuts the name or a character in two.
fn readable(headers: &[u8], charset: Option<Charset>) -> Option<Message<'static>> {
    let text = match std::str::from_utf8(headers) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => {
            let charset = charset.filter(|charset| *charset != Charset::default() && !mostly_utf8(headers));
            Cow::Owned(decode(headers, charset))
        }
    };
    let joined = rejoined(&text);
    if joined.is_none() && matches!(text, Cow::Borrowed(_)) {
        return None;
    }
    parser()
        .parse_headers(joined.as_deref().unwrap_or(&text))
        .map(Message::into_owned)
}

/// The headers with each run of encoded words written as one, or `None` if there is no such run.
fn rejoined(headers: &str) -> Option<String> {
    let (mut joined, mut from, mut at) = (String::new(), 0, 0);
    while let Some(start) = headers[at..].find("=?").map(|next| at + next) {
        let Some(mut end) = word_end(headers, start) else {
            at = start + 2;
            continue;
        };
        let mut alone = true;
        while let Some(next) = word_end(headers, end + fold(&headers.as_bytes()[end..])) {
            (end, alone) = (next, false);
        }
        if let Some(word) = (!alone).then(|| one_word(&headers[start..end])).flatten() {
            joined.push_str(&headers[from..start]);
            joined.push_str(&word);
            from = end;
        }
        at = end;
    }
    (from > 0).then(|| joined + &headers[from..])
}

/// Where the encoded word that starts here ends.
fn word_end(text: &str, start: usize) -> Option<usize> {
    // Neither part of a word can hold these, so no byte is looked at many times.
    let stop = |c: char| c == '?' || c.is_ascii_whitespace();
    let rest = text.get(start..)?.strip_prefix("=?")?;
    let charset = rest.find(stop).filter(|&length| length > 0)?;
    let rest = rest[charset..].strip_prefix('?')?;
    let rest = rest.strip_prefix(['q', 'Q', 'b', 'B'])?.strip_prefix('?')?;
    let length = rest.find(stop)?;
    rest[length..].starts_with("?=").then(|| start + charset + length + 7)
}

/// How many bytes of space are here, with the line breaks of a header that goes on in the next line.
fn fold(bytes: &[u8]) -> usize {
    let mut at = 0;
    loop {
        match &bytes[at..] {
            [b' ' | b'\t', ..] => at += 1,
            [b'\n', b' ' | b'\t', ..] => at += 2,
            [b'\r', b'\n', b' ' | b'\t', ..] => at += 3,
            _ => return at,
        }
    }
}

/// The text of encoded words, read as in a subject, where the parser joins them.
fn decoded(words: &str) -> Option<String> {
    let subject = format!("Subject: {}\r\n\r\n", words.trim());
    let message = MessageParser::new().parse(&subject)?;
    Some(message.subject()?.to_string())
}

/// A run of encoded words as one word in UTF-8.
fn one_word(run: &str) -> Option<String> {
    let mut word = String::from("=?utf-8?q?");
    let start = word.len();
    for byte in decoded(run)?.bytes() {
        match byte {
            b' ' => word.push('_'),
            byte if byte.is_ascii_alphanumeric() || b".-".contains(&byte) => word.push(byte.into()),
            byte => drop(write!(word, "={byte:02X}")),
        }
        // shortcut: a longer run stays as it was sent, so write base64 words, cut between characters, if long names come out wrong.
        if word.len() - start > LONGEST_WORD {
            return None;
        }
    }
    word.push_str("?=");
    Some(word)
}

/// A date in a form that the parser does not read: without seconds, with the whole name of the month, or as in `2026-12-01`. Only
/// with a zone that is known, because a guess could be hours wrong.
fn other_date(value: &[u8]) -> Option<DateTime> {
    const MONTHS: [&str; 11] = [
        "january",
        "february",
        "march",
        "april",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    const ZONES: [&str; 12] = [
        "GMT", "UTC", "UT", "Z", "EST", "EDT", "CST", "CDT", "MST", "MDT", "PST", "PDT",
    ];
    let value = String::from_utf8_lossy(value);
    let value = value.split('(').next()?;
    let mut words: Vec<String> = value.split_ascii_whitespace().take(8).map(str::to_string).collect();
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let year = words.first()?.split_once('-').map_or("", |(year, _)| year);
    if year.len() == 4 && digits(year) {
        let all = words.join(" ");
        let (date, rest) = (all.get(..10)?, all.get(10..)?.strip_prefix(['T', 't', ' '])?);
        let (time, zone) = rest.split_at(rest.find(|c: char| !c.is_ascii_digit() && !":.".contains(c))?);
        let seconds = if time.matches(':').count() == 1 { ":00" } else { "" };
        let zone = match zone.trim() {
            "Z" | "z" | "GMT" | "UTC" => "Z".to_string(),
            zone if zone.len() == 5 && zone.is_ascii() => format!("{}:{}", &zone[..3], &zone[3..]),
            zone => zone.to_string(),
        };
        return DateTime::parse_rfc3339(&format!("{date}T{time}{seconds}{zone}"));
    }
    // The time and the zone are the last two, so nothing such as `PM` is left unread.
    let [.., time, zone] = &words[..] else {
        return None;
    };
    let numeric = zone
        .strip_prefix(['+', '-'])
        .is_some_and(|zone| zone.len() == 4 && digits(zone));
    let (hour, rest) = time.split_once(':')?;
    let known = numeric || ZONES.contains(&zone.as_str());
    if !known || !digits(hour) || !rest.split(':').all(|part| part.len() == 2 && digits(part)) {
        return None;
    }
    let time_at = words.len() - 2;
    if !rest.contains(':') {
        words[time_at].push_str(":00");
    }
    for at in 1..time_at {
        if digits(&words[at - 1]) && MONTHS.contains(&words[at].to_ascii_lowercase().as_str()) {
            words[at].truncate(3);
        }
    }
    DateTime::parse_rfc822(&words.join(" "))
}

fn charset_of(part: &MessagePart) -> Option<Charset> {
    charset(part.content_type()?.attribute("charset")?.as_bytes())
}

fn read(raw: &[u8]) -> Option<Parsed> {
    let message = parser().parse(raw)?;
    let root = message.root().root_part();
    let charset = message.root().parts().find_map(|part| charset_of(&part));
    let again = readable(&raw[..root.offset_body() as usize], charset);
    let headers = again.as_ref().unwrap_or(&message).root().headers();
    let people = [
        HeaderName::From,
        HeaderName::Sender,
        HeaderName::ReplyTo,
        HeaderName::To,
        HeaderName::Cc,
    ];
    let people = people.into_iter().flat_map(|name| headers.all(name));
    let people: HashSet<String> = people
        .filter_map(|header| header.value().as_address())
        .flat_map(|list| list.mailboxes())
        .filter_map(|person| Some(person.address()?.trim().to_lowercase()))
        .collect();
    // With two of a header that must be there once, the first one counts. Most programs do the same.
    let message_id = headers.all(HeaderName::MessageId).next();
    let message_id = message_id.and_then(|header| header.value().as_text_list()?.iter().find_map(usable_id));
    // Some programs send an address as the id, which would join all mail from or to that person.
    let message_id = message_id.filter(|id| !people.contains(&id.to_lowercase()));
    let mut references: Vec<String> = vec![];
    let named = headers
        .all(HeaderName::References)
        .chain(headers.all(HeaderName::InReplyTo));
    for id in named.flat_map(|header| ids(&header, &people)) {
        if !references.contains(&id) && Some(&id) != message_id.as_ref() {
            references.push(id);
            if references.len() > MOST_REFERENCES {
                references.remove(1);
            }
        }
    }
    let (sender_name, sender_address) = sender(&headers.all(HeaderName::From).chain(headers.all(HeaderName::Sender)));
    let subject = headers.all(HeaderName::Subject).next();
    let stored = cut(raw, &message, charset).unwrap_or_else(|| in_one_part(raw, root.offset_body() as usize));
    let cut_off = message.root().parts().nth(MOST_PARTS).is_some();
    Some(Parsed {
        message_id,
        references,
        sent: headers
            .all(HeaderName::Date)
            .next()
            .and_then(|header| {
                let read = header.value().as_datetime();
                read.or_else(|| other_date(header.raw_value()))
            })
            .filter(|date| date.is_valid())
            .map(|date| date.to_timestamp()),
        sender_name,
        sender_address,
        subject: tidy(subject.and_then(|header| header.value().as_text()), LONGEST_SUBJECT),
        preview: preview_of(&stored),
        cut_off,
        stored,
    })
}

/// The first sender with an address. `Park, Zoe <zoe@example.com>` without quotes looks like two people, and is one.
fn sender<'a>(headers: &(impl Iterator<Item = Header<'a>> + Clone)) -> (String, String) {
    for list in headers.clone().filter_map(|header| header.value().as_address()) {
        let mut names = vec![];
        for person in list.mailboxes().take(10) {
            names.extend(person.name());
            if let Some(address) = person.address().filter(|address| address.contains('@')) {
                return (tidy(Some(&names.join(", ")), LONGEST_NAME), plain_address(address));
            }
        }
    }
    let first = headers.clone().find_map(|header| header.value().as_address()?.first());
    let (name, address) = first.map_or((None, None), |person| (person.name(), person.address()));
    (tidy(name, LONGEST_NAME), plain_address(address.unwrap_or("")))
}

/// Hidden characters stay visible in an address. Without them it could look the same as a real one.
fn plain_address(address: &str) -> String {
    let odd = |c: char| hidden(c) || joiner(c) || blank(c) || c.is_control();
    let address: String = address
        .trim()
        .chars()
        .map(|c| if odd(c) { '\u{fffd}' } else { c })
        .collect();
    let shown = match address.rsplit_once('@') {
        Some((person, site)) if site.split('.').any(looks_like_another) => format!("{person}@{}", undisguised(site)),
        _ => address,
    };
    shortened(shown.chars().collect())
}

/// Not from the Latin alphabet, which has the umlauts of `m\u{fc}ller.de`.
fn foreign(c: char) -> bool {
    c.is_alphabetic() && !matches!(c, '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}')
}

/// Whether this part of a site has letters of another alphabet that can pass for Latin ones.
fn looks_like_another(label: &str) -> bool {
    let label = label.to_lowercase();
    let latin = label.contains(|c: char| c.is_alphabetic() && !foreign(c));
    let alike = |c: char| LOOKALIKES.iter().any(|row| row.contains(c));
    label.contains(foreign) && (latin || label.chars().filter(|&c| foreign(c)).all(alike))
}

/// The form that starts with `xn--`, as browsers show such a site. Where there is none, a mark takes the place of each such letter.
fn undisguised(site: &str) -> String {
    let url =
        (!site.contains(['/', '\\', '?', '#', ':', '%', '[', ']'])).then(|| Url::parse(&format!("http://{site}")));
    match url.as_ref().and_then(|url| url.as_ref().ok()?.host_str()) {
        Some(host) => host.into(),
        None => site.replace(foreign, "\u{fffd}"),
    }
}

/// The ids in a References or In-Reply-To header. Old programs write a sentence around the id, with the address of a person in it.
/// If that counted, unrelated replies to the same person would be joined.
fn ids(header: &Header, people: &HashSet<String>) -> Vec<String> {
    let mut value = String::from_utf8_lossy(header.raw_value());
    // Some programs encode a long id like the words of a subject.
    if value.contains("=?") {
        if let Some(text) = decoded(&value) {
            value = text.into();
        }
    }
    let one = header.name() == HeaderName::InReplyTo;
    let (mut found, mut words, mut sentence) = (vec![], vec![], false);
    let mut unclosed = [false; 2];
    let mut rest = &value[..];
    while let Some(c) = rest.chars().next() {
        let (kind, end) = match c {
            // Their end is looked for in vain only once, because a header can hold a million of them.
            '(' => (0, (!unclosed[0]).then(|| comment_end(rest)).flatten()),
            '"' => (
                1,
                (!unclosed[1]).then(|| rest[1..].find('"')).flatten().map(|end| end + 2),
            ),
            '<' => {
                // Without its end, it goes up to the next one.
                let end = rest[1..].find(['<', '>']).map_or(rest.len(), |end| end + 1);
                let (id, after) = rest.split_at(end);
                // A list of references holds no person, whatever stands between its ids.
                if !(one && names_a_person(&words)) {
                    found.extend(usable_id(&id[1..]));
                }
                words.clear();
                rest = after.strip_prefix('>').unwrap_or(after);
                continue;
            }
            c if c.is_whitespace() || ",;".contains(c) => {
                rest = &rest[c.len_utf8()..];
                continue;
            }
            _ => {
                let end = rest.find(|c: char| c.is_whitespace() || ",;<(\"".contains(c));
                let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
                words.push(word);
                sentence = true;
                rest = after;
                continue;
            }
        };
        match end {
            Some(end) => {
                if kind == 1 {
                    words.push(&rest[..end]);
                    sentence = true;
                }
                rest = &rest[end..];
            }
            None => {
                unclosed[kind] = true;
                rest = &rest[1..];
            }
        }
    }
    if found.is_empty() && !value.contains('<') {
        // Some programs leave the brackets out. Then every word has to be an id.
        found = words
            .iter()
            .map(|word| usable_id(word))
            .collect::<Option<_>>()
            .unwrap_or_default();
        sentence = false;
    }
    found.retain(|id| !people.contains(&id.to_lowercase()));
    // In a sentence, the id is at the end. A list of references is never a sentence.
    if sentence && found.len() > 1 && one {
        found.drain(..found.len() - 1);
    }
    found
}

/// Where a comment ends. Comments can hold others.
fn comment_end(text: &str) -> Option<usize> {
    let (mut depth, mut escaped) = (0, false);
    for (at, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' if depth == 1 => return Some(at + 1),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Whether what follows these words is an address, as in `message from Ana <ana@example.com>`, and not an id, as in
/// `Your message of "Tue, 1 Dec" <m1@example.com>`. Words in an unknown language are before an id.
fn names_a_person(words: &[&str]) -> bool {
    #[rustfmt::skip]
    const DAYS_AND_MONTHS: [&str; 37] = [
        "mon", "tue", "wed", "thu", "fri", "sat", "sun", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        "january", "february", "march", "april", "june", "july", "august", "september", "october", "november", "december",
    ];
    #[rustfmt::skip]
    const BEFORE_AN_ID: [&str; 12] = [
        "message", "message-id", "id", "mail", "email", "e-mail", "letter", "article", "post", "re", "wrote", "writes",
    ];
    // What is left of a damaged id is not a name.
    let words: Vec<&str> = words
        .iter()
        .filter(|word| !word.contains(['@', '>']))
        .flat_map(|word| word.split(|c: char| c.is_whitespace() || "\",.:;".contains(c)))
        .filter(|word| word.contains(char::is_alphanumeric))
        .collect();
    let small: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    if small.last().is_none_or(|last| BEFORE_AN_ID.contains(&last.as_str())) {
        return false;
    }
    let from = small.iter().rposition(|word| word == "from" || word == "by");
    let dated = small[from.map_or(0, |from| from + 1)..].iter().any(|word| {
        let year = word.len() == 4 && (word.starts_with("19") || word.starts_with("20"));
        year || DAYS_AND_MONTHS.contains(&word.as_str())
    });
    // Without `from`, only a few words that all look like names are one.
    let is_name = |word: &&str| word.starts_with(char::is_uppercase) && !word.contains(|c: char| c.is_numeric());
    !dated && (from.is_some() || (words.len() <= 4 && words.iter().all(is_name)))
}

/// Cuts where the parser found the parts. Each piece starts where the last one ends, so no byte is lost or repeated.
fn cut(raw: &[u8], message: &Message, charset: Option<Charset>) -> Option<Stored> {
    // A message inside this one is an attachment, so its parts are not listed.
    let mut parts: Vec<MessagePart> = message.root().parts().take(MOST_PARTS).collect();
    // Cut off from its parts, one that holds others would show what follows as it was sent.
    if message.root().parts().nth(MOST_PARTS).is_some() {
        while parts.len() > 1 && parts.last().is_some_and(|part| part.is_multipart()) {
            parts.pop();
        }
    }
    // Read once, because each part is compared with those before it, and one can be very long.
    let forms: Vec<Form> = parts
        .iter()
        .map(|part| (type_of(part), !part.raw_body().trim_ascii().is_empty()))
        .collect();
    let places: HashMap<_, _> = parts
        .iter()
        .enumerate()
        .map(|(place, part)| (part.id(), place))
        .collect();
    let bytes = |from: usize, to: usize| raw.get(from..to).map(<[u8]>::to_vec);
    let mut stored = Stored {
        headers: vec![],
        parts: vec![],
    };
    for (place, part) in parts.iter().enumerate() {
        let next = parts
            .get(place + 1)
            .map_or(raw.len(), |next| next.offset_header() as usize);
        let start = part.offset_header() as usize;
        let mut body = part.offset_body() as usize;
        // Without a blank line, the parser takes every line up to the end of the part for a header, and finds no text.
        if !part.is_multipart() && part.flags().contains(PartFlags::NO_BLANK_LINE) {
            body = start + header_lines(raw.get(start..body)?);
        }
        // For a part that holds others, this is what comes before the first of them.
        let end = if part.is_multipart() {
            next
        } else {
            part.offset_end() as usize
        };
        let mut headers = bytes(start, body)?;
        if place == 0 {
            stored.headers = bytes(0, body)?;
            headers.clear();
        }
        let kept = bytes(body, end)?;
        let mut attachment = attachment(
            part,
            is_the_text(place, &parts, &forms),
            is_extra(place, &parts, &forms),
            charset,
        );
        if let Some(about) = &mut attachment {
            let own = if place == 0 { &stored.headers } else { &headers };
            // The parser did not see what Heron reads here.
            if matches!(mended(own), Cow::Owned(_)) {
                about.size = content(own, &kept).len();
            }
        }
        stored.parts.push(Part {
            parent: part.parent().and_then(|parent| places.get(&parent.id()).copied()),
            headers,
            body: Some(kept),
            after: bytes(end, next)?,
            attachment,
        });
    }
    Some(stored)
}

/// How much of this is header lines. The first line that is not one starts the text.
fn header_lines(block: &[u8]) -> usize {
    let mut length = 0;
    for line in block.split_inclusive(|&byte| byte == b'\n') {
        let folded = length > 0 && matches!(line.first(), Some(b' ' | b'\t'));
        let named = line.iter().position(|&byte| byte == b':').is_some_and(|colon| {
            let name = line[..colon].trim_ascii_end();
            !name.is_empty() && name.iter().all(u8::is_ascii_graphic)
        });
        if !folded && !named {
            break;
        }
        length += line.len();
    }
    length
}

fn type_of(part: &MessagePart) -> (String, String) {
    let kind = part.content_type();
    let sub = kind.and_then(|kind| kind.subtype()).unwrap_or("plain");
    (
        kind.map_or("text", |kind| kind.ctype()).to_lowercase(),
        sub.to_lowercase(),
    )
}

/// The type of a part, and whether there is anything in it.
type Form = ((String, String), bool);

/// Whether an earlier form of the same alternative has the same type. Two of the same type are not two forms of one text, so the
/// later one is a file. An empty one counts for neither.
fn is_extra(place: usize, parts: &[MessagePart], forms: &[Form]) -> bool {
    let Some(parent) = parts[place].parent() else {
        return false;
    };
    let kind = parent.content_type().and_then(|kind| kind.subtype()).unwrap_or("");
    let (own, says) = &forms[place];
    kind.eq_ignore_ascii_case("alternative")
        && *says
        && parts[..place]
            .iter()
            .zip(forms)
            .any(|(part, (other, says))| part.parent().map(|p| p.id()) == Some(parent.id()) && other == own && *says)
}

/// Whether the place of a part says that it is the text of the message, whatever its name is.
fn is_the_text(place: usize, parts: &[MessagePart], forms: &[Form]) -> bool {
    let Some(parent) = parts[place].parent() else {
        return false;
    };
    let kind = parent.content_type().and_then(|kind| kind.subtype()).unwrap_or("");
    // The first part of a related one is the text, and the others are its pictures.
    (kind.eq_ignore_ascii_case("alternative") && !is_extra(place, parts, forms))
        || (kind.eq_ignore_ascii_case("related") && parts[place - 1].id() == parent.id())
}

/// All text of a message stays in the database, also when its type is unusual or damaged. Attachments can be removed later.
fn attachment(part: &MessagePart, is_the_text: bool, extra: bool, charset: Option<Charset>) -> Option<Attachment> {
    let again = readable(part.raw_headers(), charset);
    let named = again.as_ref().map_or(*part, |headers| headers.root().root_part());
    let name = named.attachment_name().unwrap_or("");
    let kind = part.content_type();
    let main = kind.map_or("text", |kind| kind.ctype()).to_lowercase();
    let sub = kind.and_then(|kind| kind.subtype()).unwrap_or("").to_lowercase();
    let asked = part.content_disposition().is_some_and(|how| how.is_attachment());
    let readable = match main.as_str() {
        _ if part.is_message() => false,
        "text" => [
            "",
            "plain",
            "html",
            "markdown",
            "enriched",
            "richtext",
            "x-amp-html",
            "watch-html",
        ]
        .contains(&sub.as_str()),
        // Its boundary is missing, so it is one piece of text.
        "multipart" => true,
        main => sub.is_empty() && ["html", "plain"].contains(&main),
    };
    let shown = part.is_text() && !asked && (part.in_text_body() || part.in_html_body());
    let only_text = part.parent().is_none() && (part.is_text() || readable);
    let is_body = shown || (!asked && (only_text || (readable && (is_the_text || name.trim().is_empty()))));
    if part.is_multipart() || (!extra && is_body) {
        return None;
    }
    let kind = match (part.is_message() && kind.is_none(), sub.is_empty()) {
        (true, _) => "message/rfc822".to_string(),
        (_, true) => tidy(Some(&main), LONGEST_NAME),
        _ => tidy(Some(&format!("{main}/{sub}")), LONGEST_NAME),
    };
    let mut name = file_name(name);
    if name.is_empty() {
        name = unnamed(&kind);
    }
    Some(Attachment {
        name,
        kind,
        content_id: part
            .content_id()
            .map(str::trim)
            .filter(|id| !id.is_empty() && id.len() <= LONGEST_ID)
            .map(str::to_string),
        size: part.decoded_len(),
    })
}

/// A name for an attachment that came without one. The sender chooses the type, so only harmless kinds get their ending:
/// with that of a web page or a program, a file without a name could do what it could not do before.
fn unnamed(kind: &str) -> String {
    let (name, ending) = match kind {
        "message/rfc822" | "message/global" => ("Message", "eml"),
        "application/pdf" => ("Attachment", "pdf"),
        "application/zip" => ("Attachment", "zip"),
        "text/plain" => ("Attachment", "txt"),
        "text/csv" => ("Attachment", "csv"),
        "text/calendar" => ("Attachment", "ics"),
        "text/vcard" => ("Attachment", "vcf"),
        "image/jpeg" => ("Attachment", "jpg"),
        "image/png" => ("Attachment", "png"),
        "image/gif" => ("Attachment", "gif"),
        "image/bmp" => ("Attachment", "bmp"),
        "image/tiff" => ("Attachment", "tif"),
        "image/webp" => ("Attachment", "webp"),
        "image/heic" => ("Attachment", "heic"),
        "image/avif" => ("Attachment", "avif"),
        "audio/mpeg" => ("Attachment", "mp3"),
        "audio/wav" | "audio/x-wav" => ("Attachment", "wav"),
        "audio/mp4" => ("Attachment", "m4a"),
        "audio/ogg" => ("Attachment", "ogg"),
        "video/mp4" => ("Attachment", "mp4"),
        "video/quicktime" => ("Attachment", "mov"),
        "video/webm" => ("Attachment", "webm"),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => ("Attachment", "docx"),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => ("Attachment", "xlsx"),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => ("Attachment", "pptx"),
        "application/vnd.oasis.opendocument.text" => ("Attachment", "odt"),
        "application/vnd.oasis.opendocument.spreadsheet" => ("Attachment", "ods"),
        "application/vnd.oasis.opendocument.presentation" => ("Attachment", "odp"),
        _ => return "Attachment".into(),
    };
    format!("{name}.{ending}")
}

fn file_name(name: &str) -> String {
    shortened(tidy(Some(name), usize::MAX).chars().collect())
}

/// Shortened in the middle, so that the kind of a file and the site of an address stay visible.
fn shortened(name: Vec<char>) -> String {
    if name.len() <= LONGEST_NAME {
        return name.into_iter().collect();
    }
    let (start, end) = (&name[..LONGEST_NAME - NAME_END - 1], &name[name.len() - NAME_END..]);
    start.iter().chain(&['…']).chain(end).collect()
}

/// From the first part with something to read. Newsletters often start with an empty one.
fn preview_of(message: &Stored) -> String {
    let parts = message.parts.iter().enumerate();
    let texts = parts.filter(|(place, part)| {
        let holds_others = message
            .parts
            .get(place + 1)
            .is_some_and(|next| next.parent == Some(*place));
        part.attachment.is_none() && !holds_others
    });
    let mut previews = texts.map(|(place, part)| {
        let headers = if place == 0 { &message.headers } else { &part.headers };
        match text(headers, part.body.as_deref().unwrap_or_default()) {
            Text::Html(html) => preview(&preview_html(&html, 20 * LONGEST_PREVIEW)),
            Text::Plain(text) => preview(&text[..text.floor_char_boundary(20 * LONGEST_PREVIEW)]),
        }
    });
    previews.find(|preview| !preview.is_empty()).unwrap_or_default()
}

/// Everything after the headers as one piece of text.
fn in_one_part(raw: &[u8], body: usize) -> Stored {
    let (headers, body) = raw.split_at(body.min(raw.len()));
    Stored {
        headers: headers.to_vec(),
        parts: vec![Part {
            parent: None,
            headers: vec![],
            body: Some(body.to_vec()),
            after: vec![],
            attachment: None,
        }],
    }
}

/// Some programs send `null` or a sentence instead of an id. If those counted, unrelated messages would be joined.
fn usable_id(id: &str) -> Option<String> {
    let id = id.trim();
    let two_sides = id
        .split_once('@')
        .is_some_and(|(before, after)| !before.is_empty() && !after.is_empty());
    let looks_random = id.len() >= 16 && id.contains(|c: char| c.is_ascii_digit());
    let one_word = !id.contains(|c: char| c.is_whitespace() || c.is_control());
    (one_word && id.len() <= LONGEST_ID && (two_sides || looks_random)).then(|| id.to_string())
}

/// Characters that nobody sees. Some change the order in which text is shown, so that a program looks like a picture.
pub(crate) fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// Characters that nobody sees, and that names in some languages need.
pub(crate) fn joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0080}'..='\u{e0fff}')
}

/// Letters that look like empty space.
fn blank(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{115f}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{ffa0}')
}

/// One line without hidden characters.
pub(crate) fn tidy(text: Option<&str>, longest: usize) -> String {
    let text = text.unwrap_or_default();
    // The flags of Scotland, Wales, and England are a black flag and hidden letters.
    let flag = text.contains('\u{1f3f4}');
    let keep = |c: &char| !hidden(*c) || (flag && *c > '\u{e0000}');
    let text: String = text.chars().filter(keep).collect();
    let words = text.split(|c: char| blank(c) || c.is_control());
    // Newsletters fill the preview with joiners that join nothing.
    let words = words.filter(|word| word.chars().any(|c| !matches!(c, '\u{200c}' | '\u{200d}')));
    words.collect::<Vec<_>>().join(" ").chars().take(longest).collect()
}

fn preview(text: &str) -> String {
    tidy(Some(text), LONGEST_PREVIEW)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIXED: &str = "Received: by example\r\nFrom: =?utf-8?q?Zo=C3=AB?= Park <zoe@example.com>\r\nSubject: The\r\n plan\r\nDate: Tue, 1 Dec 2026 10:00:00 +0200\r\nMessage-ID: <m1@example.com>\r\nIn-Reply-To: <m0@example.com>\r\nReferences: <r0@example.com>\r\n\t<m0@example.com>\r\nContent-Type: multipart/mixed; boundary=out\r\n\r\nFor old programs\r\n--out\r\nContent-Type: multipart/alternative; boundary=\"in\"\r\n\r\n--in\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nCaf=E9 at   noon,=20\r\nok?\r\n--in\r\nContent-Type: text/html\r\n\r\n<p>Caf&eacute;</p>\r\n--in--  \r\n\r\n--out\r\nContent-Type: Image/PNG; name=\"=?utf-8?q?caf=C3=A9.png?=\"\r\nContent-Transfer-Encoding: base64\r\nContent-ID: <pic@x>\r\nContent-Disposition: inline\r\n\r\niVBORw0K\r\nGgo=\r\n--out\r\nContent-Type: message/rfc822\r\n\r\nSubject: Inside\r\nContent-Type: multipart/mixed; boundary=deep\r\n\r\n--deep\r\n\r\nx\r\n--deep--\r\n--out--\r\nAfter the end";

    fn attached(message: &Parsed) -> Vec<(&str, &str, usize)> {
        let parts = message.stored.parts.iter().filter_map(|part| part.attachment.as_ref());
        parts.map(|a| (a.name.as_str(), a.kind.as_str(), a.size)).collect()
    }

    fn same(raw: &[u8]) -> Parsed {
        let message = parse(raw);
        assert!(
            rebuild(&message.stored).as_deref() == Some(raw),
            "{:?}",
            String::from_utf8_lossy(raw)
        );
        message
    }

    #[test]
    fn a_message_is_read_and_split() {
        let message = same(MIXED.as_bytes());
        assert_eq!(message.message_id.as_deref(), Some("m1@example.com"));
        assert_eq!(message.references, ["r0@example.com", "m0@example.com"]);
        assert_eq!(message.sent, Some(1_796_112_000));
        assert_eq!(
            (message.sender_name.as_str(), message.sender_address.as_str()),
            ("Zoë Park", "zoe@example.com")
        );
        assert_eq!(
            (message.subject.as_str(), message.preview.as_str()),
            ("The plan", "Café at noon, ok?")
        );
        let parents: Vec<_> = message.stored.parts.iter().map(|part| part.parent).collect();
        assert_eq!(parents, [None, Some(0), Some(1), Some(1), Some(0), Some(0)]);
        assert_eq!(
            attached(&message),
            [("café.png", "image/png", 8), ("Message.eml", "message/rfc822", 86)]
        );
        let image = &message.stored.parts[4];
        assert_eq!(image.attachment.as_ref().unwrap().content_id.as_deref(), Some("pic@x"));
        assert_eq!(
            content(&image.headers, image.body.as_ref().unwrap()),
            b"\x89PNG\r\n\x1a\n"
        );
        let text = &message.stored.parts[2];
        assert_eq!(
            content(&text.headers, text.body.as_ref().unwrap()),
            b"Caf\xe9 at   noon, \r\nok?"
        );
    }

    #[test]
    fn unusual_bytes_come_back_exactly() {
        let long = "x".repeat(100_000);
        let strange = [
            MIXED.replace("\r\n", "\n"),
            MIXED.replace("\r\n", "\r"),
            MIXED.replacen("\r\n", "\n", 12),
            MIXED.replace("iVBORw0K\r\nGgo=", "iV\r\nBORw0KG\r\n\r\ngo  =\r\n\r\n"),
            MIXED.replace("Caf=E9", &format!("{long}=e9=\r\n=zz=")),
            MIXED.replace("--out--", ""),
            MIXED.replace("--in", "--other"),
            MIXED.replace("boundary=out", "boundary=\"\""),
            MIXED.replace("quoted-printable", "x-unknown"),
            MIXED.replace(
                "Subject: The",
                &format!("X-Long: {long}\r\nno colon here\r\nSubject: The"),
            ),
            format!("\r\n{MIXED}"),
            format!("From someone Tue Dec  1 10:00:00 2026\n{MIXED}"),
        ];
        for raw in &strange {
            same(raw.as_bytes());
        }
        same(b"Subject: caf\xe9\r\nContent-Type: text/plain; charset=shift_jis\r\n\r\n\x83\x65\x83\x58\x83\x67\x00\xff\r\n.\r\n");
    }

    #[test]
    fn only_ids_count_as_references() {
        for (headers, expected) in [
            (
                "In-Reply-To: Your message of \"Tue, 1 Dec\" <a@x> (Ana)\r\nReferences: <b@x><c@x> <a@x>",
                vec!["b@x", "c@x", "a@x"],
            ),
            (
                "In-Reply-To: Message from Ana <ana@example.com> of \"Tue\" <m1@x>",
                vec!["m1@x"],
            ),
            (
                "In-Reply-To: <a@x> <b@x>\r\nReferences: <c@x>\r\nReferences: <d@x>",
                vec!["c@x", "d@x", "a@x", "b@x"],
            ),
            // The person can be in a comment, after a name, or in another header.
            (
                "In-Reply-To: <lunch@x> (message from Zoe <zoe@example.com> on Tue)",
                vec!["lunch@x"],
            ),
            ("In-Reply-To: <lunch@x> from Zoe <zoe@example.com>", vec!["lunch@x"]),
            ("In-Reply-To: Zoe Park <zoe@example.com>", vec![]),
            ("In-Reply-To: Message of Tue, 1 Dec 2026 from <ANA@example.com>", vec![]),
            ("In-Reply-To: \"Your message of Tue, 1 Dec\" <m1@x>", vec!["m1@x"]),
            ("In-Reply-To: Your message dated 1 Dec 2026 <m1@x>", vec!["m1@x"]),
            ("In-Reply-To: Your message on Tuesday <m1@x>", vec!["m1@x"]),
            ("In-Reply-To: Ihre Nachricht vom Dienstag <m1@x>", vec!["m1@x"]),
            ("In-Reply-To: Your message from Tuesday <m1@x>", vec!["m1@x"]),
            ("In-Reply-To: . <m1@x>", vec!["m1@x"]),
            ("In-Reply-To: =?utf-8?q?=3Cm1?=\r\n =?utf-8?q?=40x=3E?=", vec!["m1@x"]),
            (
                "References: <a@x><b@x>...<c@x> Zoe <d@x>",
                vec!["a@x", "b@x", "c@x", "d@x"],
            ),
            ("In-Reply-To: \"Park, Zoe\" <zoe@example.com>", vec![]),
            ("In-Reply-To: message from Zoe of 3 Tools <zoe@example.com>", vec![]),
            ("In-Reply-To: <zoe@example.com> wrote <m1@x>", vec!["m1@x"]),
            ("To: Zoe <Zoe@example.com>\r\nIn-Reply-To: <zoe@example.com>", vec![]),
            ("Reply-To: zoe@example.com\r\nReferences: zoe@example.com", vec![]),
            ("References: <a@x>; <b@x>", vec!["a@x", "b@x"]),
            ("References: <a@x> (one (two) <c@x>) <b@x", vec!["a@x", "b@x"]),
            ("References: <a@x> ( \" <b@x>", vec!["a@x", "b@x"]),
            ("References: a@x b@x", vec!["a@x", "b@x"]),
            ("In-Reply-To: a@x", vec!["a@x"]),
            ("In-Reply-To: <20261201.120000.77>", vec!["20261201.120000.77"]),
            (
                "In-Reply-To: null\r\nReferences: <undefined> <0> <-> <@> <@x> <a@> <no-id>",
                vec![],
            ),
            ("In-Reply-To: Your message of Tue, 1 Dec 2026 10:00:00", vec![]),
        ] {
            assert_eq!(
                parse(format!("{headers}\r\n\r\n").as_bytes()).references,
                expected,
                "{headers}"
            );
        }
        assert_eq!(parse(b"Message-ID: null\r\n\r\n").message_id, None);
    }

    /// How many parts are text, the attachments, and the preview.
    fn about(raw: &str) -> (usize, usize, String) {
        let message = same(raw.as_bytes());
        let files = attached(&message).len();
        (message.stored.parts.len() - files, files, message.preview)
    }

    #[test]
    fn the_text_of_a_message_is_never_an_attachment() {
        for kind in [
            "multipart/alternative",
            "multipart/mixed; boundary=none",
            "text",
            "text; charset=us-ascii",
            "text/markdown",
            "text/enriched",
            "text/plain charset=utf-8",
            "html",
            "TEXT/HTML",
            "text/plain; name=a.txt",
            "",
            "text/calendar",
        ] {
            assert_eq!(
                about(&format!("Content-Type: {kind}\r\n\r\nThe only text")),
                (1, 0, "The only text".into()),
                "{kind}"
            );
        }
        let two = |first: &str, second: &str| {
            format!("Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n{first}\r\n--b\r\n{second}\r\n--b--")
        };
        let image = "Content-Type: image/png\r\n\r\nx";
        assert_eq!(
            about(&two(image, "Content-Type: text/html\r\n\r\n<p>Hi</p>").replace("mixed", "related")),
            (2, 1, "Hi".into())
        );
        assert_eq!(
            about(&two(image, "\r\nSent from my phone")),
            (2, 1, "Sent from my phone".into())
        );
        assert_eq!(
            about(&two("\r\n \r\n", "Content-Type: text/html\r\n\r\n<p>Real</p>").replace("mixed", "alternative")),
            (3, 0, "Real".into())
        );
        for file in [
            "Content-Disposition: attachment\r\n\r\nx",
            "Content-Type: text/calendar\r\n\r\nx",
            "Content-Type: text/csv; name=a.csv\r\n\r\nx",
        ] {
            assert_eq!(about(&two("\r\nHi", file)), (2, 1, "Hi".into()), "{file}");
        }
        assert_eq!(about("Content-Type: application/pdf\r\n\r\nx"), (0, 1, "".into()));
        // Its place says that this is the text, whatever its name is.
        let named = "Content-Type: text/html; name=mail.html\r\nContent-Disposition: inline; filename=mail.html\r\n\r\n<p>Hi</p>";
        for (inside, files) in [("alternative", 1), ("related", 1), ("mixed", 1)] {
            assert_eq!(about(&two(named, named).replace("mixed", inside)).1, files, "{inside}");
        }
        let plain = "Content-Type: text/plain; name=mail.txt\r\n\r\nHi";
        assert_eq!(about(&two(plain, named).replace("mixed", "alternative")).1, 0);
        // A third one is not another form of the same text, and nobody would see it if it was not listed.
        let notes = "Content-Type: text/plain; name=notes.txt\r\n\r\nNotes";
        let three = two(plain, &format!("{named}\r\n--b\r\n{notes}")).replace("mixed", "alternative");
        assert_eq!(attached(&same(three.as_bytes())), [("notes.txt", "text/plain", 5)]);
        // The first part of a related one is its text, also in a type that the parser does not know.
        let known = "Content-Type: text/markdown; name=a.md\r\n\r\nHi";
        let related = two(known, image)
            .replace("mixed", "related")
            .replace("--b", "--c")
            .replace("=b", "=c");
        assert_eq!(
            attached(&same(two("\r\nHi", &related).as_bytes())),
            [("Attachment.png", "image/png", 1)]
        );
        let asked = named.replace("inline", "attachment");
        assert_eq!(
            about(&two("\r\nHi", &asked).replace("mixed", "alternative")),
            (2, 1, "Hi".into())
        );
        let digest =
            same(b"Content-Type: multipart/digest; boundary=b\r\n\r\n--b\r\n\r\nSubject: Inside\r\n\r\nx\r\n--b--");
        assert_eq!(attached(&digest), [("Message.eml", "message/rfc822", 20)]);
    }

    #[test]
    fn letters_of_another_alphabet_cannot_disguise_a_site() {
        for (site, shown) in [
            ("p\u{430}ypal.example", "xn--pypal-4ve.example"),
            ("\u{441}\u{43e}\u{440}\u{435}.example", "xn--e1argc.example"),
            ("shop.p\u{430}ypal.example", "shop.xn--pypal-4ve.example"),
            ("m\u{fc}ller.example", "m\u{fc}ller.example"),
            (
                "\u{43f}\u{43e}\u{447}\u{442}\u{430}.example",
                "\u{43f}\u{43e}\u{447}\u{442}\u{430}.example",
            ),
            ("\u{4f8b}\u{3048}.example", "\u{4f8b}\u{3048}.example"),
            ("p\u{430}ypal.example/x", "p\u{fffd}ypal.example/x"),
            ("p\u{430}y\u{200b}pal.example", "p\u{fffd}y\u{fffd}pal.example"),
        ] {
            let message = parse(format!("From: Ana <ana@{site}>\r\n\r\nHi").as_bytes());
            assert_eq!(message.sender_address, format!("ana@{shown}"));
        }
    }

    #[test]
    fn the_sender_is_found_and_cannot_be_disguised() {
        for (from, name, address) in [
            ("Park, Zoe <zoe@example.com>", "Park, Zoe", "zoe@example.com"),
            ("Acme, Inc. <news@example.com>", "Acme, Inc.", "news@example.com"),
            ("ana@example.com, Bo <bo@example.com>", "", "ana@example.com"),
            (
                "Ana <a@example.com>\r\nFrom: Eve <e@example.com>",
                "Ana",
                "a@example.com",
            ),
            ("<ceo@exam\u{200b}ple.com>", "", "ceo@exam\u{fffd}ple.com"),
            ("ceo@example.com\u{ad}", "", "ceo@example.com\u{fffd}"),
            ("<ceo@exam\u{200d}ple.com>", "", "ceo@exam\u{fffd}ple.com"),
            ("<ceo@example\u{fe0f}.com>", "", "ceo@example\u{fffd}.com"),
            ("<ceo@example\u{e0100}.com>", "", "ceo@example\u{fffd}.com"),
            ("Nobody", "Nobody", ""),
            ("", "", ""),
            ("\r\nSender: Li <li@example.com>", "Li", "li@example.com"),
        ] {
            let message = same(format!("From: {from}\r\n\r\nx").as_bytes());
            assert_eq!(
                (message.sender_name.as_str(), message.sender_address.as_str()),
                (name, address),
                "{from}"
            );
        }
        let long = format!("From: {}@example.com.evil.example.net\r\n\r\nx", "a".repeat(243));
        assert!(same(long.as_bytes())
            .sender_address
            .ends_with("@example.com.evil.example.net"));
        assert_eq!(
            same(b"Date: Tue, 1 Dec 2026 10:00:00 +0200\r\nDate: Tue, 1 Dec 2020 10:00:00 +0200\r\n\r\n").sent,
            Some(1_796_112_000)
        );
    }

    #[test]
    fn encoded_words_that_belong_together_are_read_as_one() {
        let name = |headers: &str| {
            attached(&same(format!("{headers}\r\n\r\nx").as_bytes()))[0]
                .0
                .to_string()
        };
        // Without quotes, over two lines, with a character cut in two.
        let two = "=?utf-8?q?Zo=C3?=\r\n =?utf-8?q?=AB_plan.pdf?=";
        for headers in [
            format!("Content-Type: application/pdf; name={two}"),
            format!("Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"{two}\""),
        ] {
            assert_eq!(name(&headers), "Zo\u{eb} plan.pdf", "{headers}");
        }
        // What is in a word stays part of the name.
        let signs = "Content-Type: application/pdf; name=\"=?utf-8?q?a=22=3B?= =?utf-8?q?_x=3D=3F=3D.pdf?=\"";
        assert_eq!(name(signs), "a\"; x=?=.pdf");
        let from = format!("From: \"{two}\" <z@example.com>\r\n\r\n");
        assert_eq!(same(from.as_bytes()).sender_name, "Zo\u{eb} plan.pdf");
        assert_eq!(rejoined("Subject: =?utf-8?q?a?= and =?utf-8?q?b?=\r\n=?x"), None);
    }

    #[test]
    fn an_address_is_not_an_id() {
        for headers in [
            "From: Ana <ana@example.com>\r\nMessage-ID: <Ana@example.com>",
            "To: bo@example.com\r\nMessage-ID: <bo@example.com>",
        ] {
            let message = parse(format!("{headers}\r\n\r\n").as_bytes());
            assert_eq!(message.message_id, None, "{headers}");
        }
    }

    #[test]
    fn dates_in_other_forms_are_read_only_when_they_are_clear() {
        let sent = |date: &str| parse(format!("Date: {date}\r\n\r\n").as_bytes()).sent;
        for date in [
            "Tue, 1 Dec 2026 08:00 GMT",
            "Tuesday, 1 December 2026 10:00:00 +0200",
            "1 December 2026 10:00 +0200 (CEST)",
            "2026-12-01T08:00:00Z",
            "2026-12-01 10:00 +0200",
            "2026-12-01T10:00:00.5+02:00",
        ] {
            assert_eq!(sent(date), Some(1_796_112_000), "{date}");
        }
        for date in [
            "1 December 2026 10:00",
            "1 December 2026 10:00 PM",
            "1 Dec 2026 10:00 CET",
            "2026-12-01T10:00:00",
            "2026-12-01",
            "2026-13-01T10:00:00Z",
        ] {
            assert_eq!(sent(date), None, "{date}");
        }
    }

    #[test]
    fn a_part_past_the_last_one_never_shows_as_it_was_sent() {
        let text = "--b\r\n\r\nx\r\n".repeat(MOST_PARTS - 2);
        let raw = format!("Content-Type: multipart/mixed; boundary=b\r\n\r\n{text}--b\r\nContent-Type: multipart/mixed; boundary=c\r\n\r\n--c\r\n\r\nlast\r\n--c--\r\n--b--");
        let message = same(raw.as_bytes());
        assert!(message.cut_off);
        assert_eq!(message.stored.parts.len(), MOST_PARTS - 1);
        assert!(!message
            .stored
            .parts
            .last()
            .unwrap()
            .headers
            .starts_with(b"Content-Type"));
        assert!(!parse(MIXED.as_bytes()).cut_off);
    }

    #[test]
    fn old_encodings_are_read_everywhere() {
        let message = same(b"From: Andr\xe9 <a@example.com>\r\nSubject: Caf\xe9\r\n\r\nD\xe9j\xe0 vu");
        assert_eq!(
            (
                message.sender_name.as_str(),
                message.subject.as_str(),
                message.preview.as_str()
            ),
            ("André", "Café", "Déjà vu")
        );
        let message =
            same(b"Subject: \xd6\xd0\xce\xc4\r\nContent-Type: text/plain; charset=gb2312\r\n\r\n\xd6\xd0\xce\xc4");
        assert_eq!((message.subject.as_str(), message.preview.as_str()), ("中文", "中文"));
        let message = same(b"Content-Type: text/html\r\n\r\n<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=gb2312\"></head>\xd6\xd0\xce\xc4");
        assert_eq!(message.preview, "中文");
        for start in [
            "<meta charset=utf-16>",
            "<META CONTENT='text/html; charset=unicode'>",
            "<meta name=a>Write charset=gb2312 there. ",
        ] {
            let message = same(format!("Content-Type: text/html\r\n\r\n{start}Café").as_bytes());
            assert!(message.preview.ends_with("Café"), "{start}: {}", message.preview);
        }
        let second = same(b"Content-Type: text/html\r\n\r\n<meta name=a><meta charset=gb2312>\xd6\xd0\xce\xc4");
        assert_eq!(second.preview, "中文");
        assert_eq!(
            attached(&same(b"Content-Type: application/pdf; name=\"caf\xe9.pdf\"\r\n\r\nx"))[0].0,
            "café.pdf"
        );
    }

    #[test]
    fn a_part_without_a_blank_line_is_still_shown() {
        let one = |part: &str| format!("Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n{part}\r\n--b--");
        for raw in [
            one("Hello Sam"),
            one("Content-Type: text/plain\r\nHello Sam"),
            "Subject: Hi\r\nHello Sam".to_string(),
        ] {
            assert_eq!(same(raw.as_bytes()).preview, "Hello Sam", "{raw}");
        }
        let file = one("Content-Type: application/pdf; name=a.pdf\r\nContent-Transfer-Encoding: base64\r\nJVBERg==");
        let message = same(file.as_bytes());
        assert_eq!(attached(&message), [("a.pdf", "application/pdf", 4)]);
        let part = &message.stored.parts[1];
        assert_eq!(content(&part.headers, part.body.as_ref().unwrap()), b"%PDF");
    }

    #[test]
    fn a_damaged_byte_or_a_poor_label_spoils_no_more_than_it_must() {
        let message = same(
            b"From: Zo\xc3\xab Park <zoe@example.com>\r\nSubject: Caf\xc3\xa9 \xff\r\n\r\nD\xc3\xa9j\xc3\xa0 \xff",
        );
        assert_eq!(
            (
                message.sender_name.as_str(),
                message.subject.as_str(),
                message.preview.as_str()
            ),
            ("Zoë Park", "Café \u{fffd}", "Déjà \u{fffd}")
        );
        let disguised = same(b"From: Zo\xc3\xab Ma\xc3\xb1as <ceo@exam\xffple.com>\r\n\r\n");
        assert_eq!(disguised.sender_address, "ceo@exam\u{fffd}ple.com");
        for label in ["us-ascii", "ASCII", "ANSI_X3.4-1968", "iso-2022-kr", "hz-gb-2312"] {
            let raw = format!("Content-Type: text/plain; charset={label}\r\n\r\nCafé");
            assert_eq!(same(raw.as_bytes()).preview, "Café", "{label}");
        }
    }

    #[test]
    fn a_second_text_of_the_same_type_is_listed() {
        let two = "Content-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nFirst\r\n--b\r\nContent-Type: text/plain\r\n\r\nSecond\r\n--b--";
        let message = same(two.as_bytes());
        assert_eq!(attached(&message), [("Attachment.txt", "text/plain", 6)]);
        assert_eq!(message.preview, "First");
    }

    #[test]
    fn a_transfer_encoding_with_extra_signs_is_read() {
        for label in ["base64;", "\"base64\"", "Base64 ; a=b"] {
            let raw = format!("Content-Type: application/pdf\r\nContent-Transfer-Encoding: {label}\r\n\r\nJVBERg==");
            let message = same(raw.as_bytes());
            assert_eq!(
                attached(&message),
                [("Attachment.pdf", "application/pdf", 4)],
                "{label}"
            );
            let body = message.stored.parts[0].body.as_ref().unwrap();
            assert_eq!(content(&message.stored.headers, body), b"%PDF", "{label}");
        }
        assert!(text(b"Content-Transfer-Encoding: base64;\r\n\r\n", b"SGk=") == Text::Plain("Hi".into()));
    }

    #[test]
    fn an_attachment_without_a_name_gets_one_from_its_type() {
        let named = |kind: &str| {
            let raw = format!("Content-Type: {kind}\r\nContent-Disposition: attachment\r\n\r\nx");
            attached(&same(raw.as_bytes()))[0].0.to_string()
        };
        assert_eq!(named("Application/PDF"), "Attachment.pdf");
        assert_eq!(named("message/rfc822"), "Message.eml");
        assert_eq!(named("application/pdf; name=\"\u{200b}\""), "Attachment.pdf");
        // No ending that could run or open something.
        for kind in [
            "text/html",
            "image/svg+xml",
            "application/x-msdownload",
            "application/octet-stream",
        ] {
            assert_eq!(named(kind), "Attachment", "{kind}");
        }
    }

    #[test]
    fn flowed_text_is_joined() {
        let body = b"https://example.com/a/ \r\nb \r\nc\r\n> quoted \r\nnext \r\n From here\r\n-- \r\nSam";
        for (more, expected) in [
            (
                "; delsp=yes",
                "https://example.com/a/bc\n> quoted \nnextFrom here\n-- \nSam",
            ),
            ("", "https://example.com/a/ b c\n> quoted \nnext From here\n-- \nSam"),
        ] {
            let headers = format!("Content-Type: text/plain; format=flowed{more}\r\n\r\n");
            assert!(text(headers.as_bytes(), body) == Text::Plain(expected.into()), "{more}");
        }
    }

    #[test]
    fn very_long_headers_hide_nothing() {
        let to = "Someone <someone@example.com>,\r\n ".repeat(60_000);
        let raw = format!(
            "To: {to}z@example.com\r\nSubject: Late\r\n{}",
            &MIXED[MIXED.find("Content-Type").unwrap()..]
        );
        let message = same(raw.as_bytes());
        assert_eq!((message.subject.as_str(), attached(&message).len()), ("Late", 2));
        // The parts of a forwarded message do not count.
        let inner = "--in\r\n\r\nx\r\n".repeat(2000);
        let raw = format!("Content-Type: multipart/mixed; boundary=out\r\n\r\n--out\r\nContent-Type: message/rfc822\r\n\r\nContent-Type: multipart/mixed; boundary=in\r\n\r\n{inner}--in--\r\n--out\r\nContent-Type: application/pdf; name=real.pdf\r\n\r\nx\r\n--out--");
        assert_eq!(attached(&same(raw.as_bytes()))[1].0, "real.pdf");
    }

    #[test]
    fn the_time_to_read_grows_with_the_length() {
        let read = |raw: &str| drop(parse(raw.as_bytes()));
        for header in [
            "Subject",
            "From",
            "To",
            "References",
            "In-Reply-To",
            "Message-ID",
            "Date",
            "Content-Type",
        ] {
            for one in [
                "a ",
                "a@example.com, ",
                "<a@example.com> ",
                "(",
                ")",
                "\"",
                "<",
                ">",
                "\\",
                ",",
                ":",
                ";",
                "=?",
                "=?utf-8?q?a?= ",
                "=?utf-8?b?YQ==?= ",
                "a\r\n ",
            ] {
                let make = |n: usize| format!("{header}: {}\r\n\r\nx", one.repeat(n / one.len() + 1));
                crate::grows_evenly(&format!("{header} {one}"), 20_000, make, read);
            }
        }
        // The names of attachments.
        for one in [
            "a ",
            "a.",
            "\"",
            "\\",
            "%41",
            "=?utf-8?q?a?= ",
            ";",
            "'",
            "; filename*1=a",
        ] {
            let make = |n: usize| {
                let name = one.repeat(n / one.len() + 1);
                format!("Content-Type: a/b; name={name}\r\nContent-Disposition: attachment; filename={name}\r\n\r\nx")
            };
            crate::grows_evenly(&format!("name {one}"), 20_000, make, read);
        }
        let parts = |n: usize| (0..n / 20).map(|at| format!("; filename*{at}*=a")).collect::<String>();
        let make = |n| format!("Content-Disposition: attachment{}\r\n\r\nx", parts(n));
        crate::grows_evenly("name in pieces", 20_000, make, read);
    }

    #[test]
    fn debug_output_shows_nothing() {
        let shown = format!("{:?}", parse(MIXED.as_bytes()));
        for text in ["plan", "zoe", "png", "Caf", "m1@"] {
            assert!(!shown.contains(text), "{shown}");
        }
    }

    #[test]
    fn a_removed_attachment_cannot_be_rebuilt() {
        let mut message = parse(MIXED.as_bytes()).stored;
        message.parts[4].body = None;
        assert_eq!(rebuild(&message), None);
    }

    #[test]
    fn hostile_messages_are_kept_and_readable() {
        let mut nested = String::new();
        for depth in 0..3000 {
            nested += &format!("Content-Type: multipart/mixed; boundary=b{depth}\r\n\r\n--b{depth}\r\n");
        }
        let many = format!(
            "Content-Type: multipart/mixed; boundary=b\r\n\r\n{}",
            "--b\r\nContent-Type: a/b\r\n\r\nx\r\n".repeat(20_000)
        );
        let forwarded = "Content-Type: message/rfc822\r\n\r\n".repeat(5000);
        let headers = "X: y\r\n".repeat(200_000);
        let references = format!(
            "References: {}\r\n\r\n",
            (0..50_000).map(|n| format!("<{n}@x> ")).collect::<String>()
        );
        for raw in [
            nested,
            many.clone(),
            forwarded,
            headers,
            references.clone(),
            "\r\n".repeat(100_000),
            "<".repeat(300_000),
            format!("References: {}\r\n\r\n", "(".repeat(300_000)),
            format!("References: {}\r\n\r\n", "\\\"( <a".repeat(100_000)),
            format!("In-Reply-To: {}<a@x>\r\n\r\n", "of ".repeat(300_000)),
        ] {
            same(raw.as_bytes());
        }
        // One file per attachment, so there is a limit.
        assert_eq!(parse(many.as_bytes()).stored.parts.len(), MOST_PARTS);
        let references = parse(references.as_bytes()).references;
        assert_eq!(
            (references.len(), references[0].as_str(), references[99].as_str()),
            (100, "0@x", "49999@x")
        );
        for raw in [
            "",
            "\r\n",
            "\0",
            "no headers at all",
            "Subject:",
            ":\r\n\r\n",
            "Date: Fri, 99 Foo 99999 99:99:99 +9999\r\n\r\n",
        ] {
            assert_eq!(same(raw.as_bytes()).sent, None);
        }
    }

    /// Changes sample messages at random places, always the same ones.
    #[test]
    fn damaged_messages_are_kept_exactly() {
        let mut state = 7_u64;
        let mut random = |below: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as usize % below
        };
        let pieces: [&[u8]; 12] = [
            b"\r\n",
            b"\n",
            b"\r",
            b"--out",
            b"--in--",
            b"--",
            b"\0",
            b"\xff\xfe",
            b"=",
            b"\r\n\r\n",
            b"boundary=",
            b"message/rfc822",
        ];
        for _ in 0..20_000 {
            let mut raw = MIXED.as_bytes().to_vec();
            for _ in 0..=random(6) {
                let from = random(raw.len());
                let to = (from + random(40)).min(raw.len());
                match random(3) {
                    0 => drop(raw.drain(from..to)),
                    1 => drop(raw.splice(from..from, pieces[random(pieces.len())].iter().copied())),
                    _ => raw.extend_from_within(from..to),
                }
            }
            let message = same(&raw);
            for (place, part) in message.stored.parts.iter().enumerate() {
                assert!(part.parent.map_or(place == 0, |parent| parent < place));
                let headers = if place == 0 {
                    &message.stored.headers
                } else {
                    &part.headers
                };
                let size = content(headers, part.body.as_ref().unwrap()).len();
                assert!(
                    part.attachment.as_ref().is_none_or(|a| a.size == size),
                    "{:?}",
                    String::from_utf8_lossy(&raw)
                );
            }
        }
    }

    #[test]
    fn a_panic_in_the_parser_costs_nothing() {
        let raw = b"Subject: Hi\r\n\r\nHello";
        let message = guarded(raw, |_| panic!("made up"));
        assert_eq!(rebuild(&message.stored).as_deref(), Some(&raw[..]));
        assert_eq!(message.preview, "Subject: Hi Hello");
    }

    #[test]
    fn hidden_characters_are_not_shown() {
        let raw = "Subject: a\u{202e}b\u{200b}c\r\nContent-Type: text/html\r\n\r\n<p>Hi &zwnj;&nbsp;&#847; &zwnj;&nbsp;&#847; there</p>\u{1f468}\u{200d}\u{1f469}";
        let message = parse(raw.as_bytes());
        assert_eq!(
            (message.subject.as_str(), message.preview.as_str()),
            ("abc", "Hi there \u{1f468}\u{200d}\u{1f469}")
        );
        let raw = "Content-Type: application/pdf; name=\"invoice\u{202e}fdp.exe\"\r\n\r\nx";
        assert_eq!(
            attached(&parse(raw.as_bytes())),
            [("invoicefdp.exe", "application/pdf", 1)]
        );
        let name = |name: &str| {
            attached(&parse(
                format!("Content-Type: application/pdf; name=\"{name}\"\r\n\r\nx").as_bytes(),
            ))[0]
                .0
                .to_string()
        };
        assert_eq!(name("i.pdf\u{3164}\u{2800}\u{180e}\u{e0020}.exe"), "i.pdf .exe");
        let long = name(&format!("{}.pdf.exe", "x".repeat(300)));
        assert!(
            long.chars().count() == LONGEST_NAME && long.ends_with("xx.pdf.exe"),
            "{long}"
        );
        let flag = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0073}\u{e0063}\u{e0074}\u{e007f}";
        assert_eq!(parse(format!("Subject: {flag}\r\n\r\n").as_bytes()).subject, flag);
    }
}
