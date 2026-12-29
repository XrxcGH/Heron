//! Makes the HTML of a message safe to show, and changes nothing else that can be kept.
//!
//! The frame that shows it blocks scripts and the network too. Neither one relies on the other.

use crate::message::tidy;
use ammonia::{Builder, UrlRelative};
use cssparser::{ParseError, Parser, ToCss, Token as Css};
use html5ever::{
    tendril::StrTendril,
    tokenizer::{states::Rawtext, BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    fmt::Write,
    mem,
    sync::{Arc, Mutex},
};
use url::Url;

const TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];
/// These go with everything in them. Other tags go alone, so their text stays.
const WITH_CONTENT: &[&str] = &[
    "applet", "audio", "canvas", "embed", "frameset", "iframe", "math", "noembed", "noframes", "object", "script",
    "select", "style", "svg", "template", "textarea", "title", "video", "xmp",
];
const ATTRIBUTES: &[&str] = &[
    "align",
    "alt",
    "aria-hidden",
    "aria-label",
    "background",
    "bgcolor",
    "border",
    "cellpadding",
    "cellspacing",
    "class",
    "color",
    "colspan",
    "dir",
    "face",
    "height",
    "hspace",
    "id",
    "lang",
    "nowrap",
    "role",
    "rowspan",
    "size",
    "span",
    "start",
    "style",
    "title",
    "type",
    "valign",
    "value",
    "vspace",
    "width",
];
const EMPTY: &[&str] = &["br", "col", "hr", "img", "wbr"];
/// Words that end like a site, and are files.
const FILES: &[&str] = &[
    "css", "csv", "doc", "docx", "exe", "gif", "htm", "html", "ics", "jpeg", "jpg", "js", "json", "msi", "pdf", "php",
    "png", "ppt", "pptx", "rar", "rtf", "svg", "txt", "webp", "xls", "xlsx", "xml",
];
/// Deeper brackets than this are an attack.
const DEEPEST: usize = 32;
/// Browsers show about 500 levels.
const DEEPEST_TAGS: usize = 500;
const MOST_REPEATED: usize = 500_000;
/// A longer address in plain text does not become a link.
const LONGEST_ADDRESS: usize = 2000;
/// How many bytes the library may read again while it writes the text. This takes about a second.
const MOST_REREAD: usize = 10_000_000_000;
/// The text of a tangled message is split into pieces of this length.
const PIECE: usize = 512;
const MOST_TEXT: usize = 1_000_000;
/// More pictures than this are not shown.
const MOST_PICTURES: usize = 1000;

/// How the pictures of a message are shown.
#[derive(Debug, Clone, Copy)]
pub struct Pictures<'a> {
    /// The start of the address where Heron serves the pictures of this message. The number of the picture follows.
    pub base: &'a str,
    /// Whether pictures from the network are shown. Those inside the message always are.
    pub remote: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    Remote(Url),
    /// The content id of a part of the message.
    Inside(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub address: Url,
    /// Another site that the text of the link names.
    pub names: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cleaned {
    /// What belongs inside `body`.
    pub html: String,
    /// What belongs inside one `style` element before it.
    pub css: String,
    /// The style of the message's own `body`.
    pub body: String,
    /// By number.
    pub pictures: Vec<Picture>,
    /// Whether pictures from the network are left out.
    pub waiting: bool,
    /// In order, each one as often as it is there.
    pub links: Vec<Link>,
}

/// Collects the pictures while the message is cleaned.
struct Finder {
    base: String,
    remote: bool,
    found: Vec<Picture>,
    numbers: HashMap<String, usize>,
    waiting: bool,
}

impl Finder {
    /// The address that replaces the one in the message, or `None` if this picture is not shown.
    fn replace(&mut self, address: &str) -> Option<String> {
        let address = address.trim();
        let picture = match address.get(..4) {
            Some(start) if start.eq_ignore_ascii_case("cid:") => {
                let id = &address[4..];
                Picture::Inside(percent(id))
            }
            _ => match web(address)? {
                url if self.remote => Picture::Remote(url),
                _ => {
                    self.waiting = true;
                    return None;
                }
            },
        };
        let next = self.found.len();
        let number = match self.numbers.get(address) {
            Some(number) => *number,
            None if next == MOST_PICTURES => return None,
            None => {
                self.numbers.insert(address.to_string(), next);
                self.found.push(picture);
                next
            }
        };
        Some(format!("{}{number}", self.base))
    }
}

/// An address on the web. One without `https:` in front, as in `//example.com/a.png`, gets it.
fn web(address: &str) -> Option<Url> {
    let with_scheme = address.starts_with("//").then(|| format!("https:{address}"));
    let mut url = Url::parse(with_scheme.as_deref().unwrap_or(address)).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none_or(str::is_empty) {
        return None;
    }
    // A name before the site is only used to make an address look like another.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url)
}

fn percent(text: &str) -> String {
    let mut bytes = vec![];
    let mut rest = text.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        let hex = |at: usize| after.get(at).and_then(|c| (*c as char).to_digit(16));
        match (first, hex(0), hex(1)) {
            (b'%', Some(high), Some(low)) => {
                bytes.push((high * 16 + low) as u8);
                rest = &after[2..];
            }
            _ => {
                bytes.push(first);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Cleans the HTML of a message.
pub fn clean(html: &str, pictures: Pictures) -> Cleaned {
    let finder = Arc::new(Mutex::new(Finder {
        base: pictures.base.to_string(),
        remote: pictures.remote,
        found: vec![],
        numbers: HashMap::new(),
        waiting: false,
    }));
    let inside = finder.clone();
    let find = move |address: &str| inside.lock().unwrap().replace(address);
    let (mut css, mut body) = (String::new(), String::new());
    let mut in_style = false;
    let tokens = read(html, true);
    let plain = tangled(&tokens).then(|| text_of(&tokens));
    let html = plain.as_deref().unwrap_or(html);
    for token in tokens {
        match token {
            Token::TagToken(tag) if &*tag.name == "style" => in_style = tag.kind == TagKind::StartTag,
            Token::CharacterTokens(text) if in_style => css.push_str(&text),
            Token::TagToken(tag) if &*tag.name == "body" && tag.kind == TagKind::StartTag && body.is_empty() => {
                let color = attribute(&tag, "bgcolor").map(|color| format!("background-color:{color};"));
                body = clean_css(
                    &(color.unwrap_or_default() + attribute(&tag, "style").unwrap_or("")),
                    &find,
                );
            }
            _ => {}
        }
    }
    let css = clean_css(&css, &find);
    let safe = Builder::empty()
        .tags(TAGS.iter().copied().collect())
        .clean_content_tags(WITH_CONTENT.iter().copied().collect())
        .generic_attributes(ATTRIBUTES.iter().copied().collect())
        .tag_attributes(HashMap::from([("a", ["href"].into()), ("img", ["src"].into())]))
        .url_schemes(["http", "https", "mailto", "cid"].into())
        // Decided below, where an address without `https:` can get it.
        .url_relative(UrlRelative::PassThrough)
        .link_rel(None)
        .attribute_filter(move |tag, name, value| match (tag, name) {
            ("a", "href") => link(value).map(|url| String::from(url).into()),
            ("img", "src") | (_, "background") => find(value).map(Into::into),
            (_, "style") => Some(clean_css(value, &find).into()),
            _ => Some(value.into()),
        })
        .clean(html)
        .to_string();
    let (html, links) = finish(&safe);
    let finder = &mut *finder.lock().unwrap();
    Cleaned {
        html,
        css,
        body,
        pictures: mem::take(&mut finder.found),
        waiting: finder.waiting,
        links,
    }
}

fn link(address: &str) -> Option<Url> {
    let address = address.trim();
    match Url::parse(address) {
        Ok(url) if url.scheme() == "mailto" => Some(url),
        _ => web(address),
    }
}

/// Splits HTML into tags and text. `raw` is for HTML from a message, where the content of some tags is not HTML.
fn read(html: &str, raw: bool) -> Vec<Token> {
    struct Sink(RefCell<Vec<Token>>, bool);
    impl TokenSink for Sink {
        type Handle = ();
        fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
            let mut result = TokenSinkResult::Continue;
            if let Token::TagToken(tag) = &token {
                let hidden = [
                    "style", "script", "xmp", "iframe", "noembed", "noframes", "title", "textarea",
                ];
                if self.1 && tag.kind == TagKind::StartTag && hidden.contains(&&*tag.name) {
                    result = TokenSinkResult::RawData(Rawtext);
                }
            }
            let mut tokens = self.0.borrow_mut();
            match (token, tokens.last_mut()) {
                (Token::CharacterTokens(more), Some(Token::CharacterTokens(text))) => text.push_tendril(&more),
                (token @ (Token::TagToken(_) | Token::CharacterTokens(_)), _) => tokens.push(token),
                _ => {}
            }
            result
        }
    }
    let input = BufferQueue::default();
    let tokenizer = Tokenizer::new(Sink(RefCell::default(), raw), Default::default());
    input.push_back(StrTendril::from(html));
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

/// Whether the message would take minutes to clean. The time grows with the square of how deep its tags are, and of how long a text
/// with many special characters is.
fn tangled(tokens: &[Token]) -> bool {
    // A new one of these closes the one before it.
    const CLOSED: &[&str] = &[
        "body", "dd", "dt", "head", "html", "li", "option", "p", "tbody", "td", "tfoot", "th", "thead", "tr",
    ];
    // Each of these that is still open is made again inside every new paragraph.
    const REPEATED: &[&str] = &[
        "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
    ];
    let mut open: HashMap<&str, usize> = HashMap::new();
    let (mut depth, mut repeated, mut work) = (0, 0, 0);
    // The length and the special characters of the text so far, up to the next tag.
    let (mut text, mut reread) = ((0, 0), 0);
    let measure = |text: &str| {
        (
            text.len(),
            text.bytes()
                .filter(|b| matches!(b, b'&' | b'<' | b'>' | b'"' | 0xc2))
                .count(),
        )
    };
    for token in tokens {
        let tag = match token {
            Token::TagToken(tag) => tag,
            Token::CharacterTokens(more) => {
                let more = measure(more);
                text = (text.0 + more.0, text.1 + more.1);
                continue;
            }
            _ => continue,
        };
        reread += text.0 * text.1;
        text = (0, 0);
        reread += tag
            .attrs
            .iter()
            .map(|attribute| measure(&attribute.value))
            .map(|(long, special)| long * special)
            .sum::<usize>();
        let name = &*tag.name;
        if EMPTY.contains(&name) || CLOSED.contains(&name) {
            work += repeated;
            continue;
        }
        let count = open.entry(name).or_default();
        let again = usize::from(REPEATED.contains(&name));
        if tag.kind == TagKind::StartTag {
            (*count, depth, repeated) = (*count + 1, depth + 1, repeated + again);
        } else if *count > 0 {
            (*count, depth, repeated) = (*count - 1, depth - 1, repeated - again);
        }
        work += repeated;
        if depth > DEEPEST_TAGS || work > MOST_REPEATED {
            return true;
        }
    }
    work > MOST_REPEATED || reread + text.0 * text.1 > MOST_REREAD
}

/// Only the text, as HTML. The end of a very long one is left out.
fn text_of(tokens: &[Token]) -> String {
    let (mut html, mut hidden, mut length) = (String::new(), false, 0);
    for token in tokens {
        match token {
            Token::TagToken(tag) if WITH_CONTENT.contains(&&*tag.name) => hidden = tag.kind == TagKind::StartTag,
            Token::TagToken(_) if !html.ends_with(' ') => html.push(' '),
            Token::CharacterTokens(text) if !hidden => {
                for c in text.chars().take(MOST_TEXT - length) {
                    html.push_str(&escape(c.encode_utf8(&mut [0; 4])));
                    length += 1;
                    if length % PIECE == 0 {
                        html.push_str("<wbr>");
                    }
                }
            }
            _ => {}
        }
    }
    html
}

fn attribute<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attribute| &*attribute.name.local == name)
        .map(|attribute| &*attribute.value)
}

/// Writes the cleaned HTML again, with the links prepared and the quoted text folded.
fn finish(safe: &str) -> (String, Vec<Link>) {
    let tokens = read(safe, false);
    let quote = quoted(&tokens);
    let (mut html, mut links) = (String::with_capacity(safe.len()), vec![]);
    // The link that is open, and its text so far.
    let mut open: Option<(Url, String)> = None;
    for (place, token) in tokens.iter().enumerate() {
        if quote.is_some_and(|(start, _)| start == place) {
            html.push_str("<details class=\"heron-quoted\"><summary>Quoted text</summary>");
        }
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => {
                let _ = write!(html, "<{}", tag.name);
                for attribute in &tag.attrs {
                    let _ = write!(html, " {}=\"{}\"", attribute.name.local, escape(&attribute.value));
                }
                if &*tag.name == "a" {
                    close(&mut open, &mut links);
                    if let Some(url) = attribute(tag, "href").and_then(|address| Url::parse(address).ok()) {
                        open = Some((url, String::new()));
                        html.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                    }
                }
                html.push('>');
                // A picture with a site in its description is not text that names a site, but it can replace it.
                if let (Some((_, text)), Some(alt)) = (&mut open, attribute(tag, "alt")) {
                    let _ = write!(text, " {alt} ");
                }
            }
            Token::TagToken(tag) => {
                if &*tag.name == "a" {
                    close(&mut open, &mut links);
                }
                let _ = write!(html, "</{}>", tag.name);
            }
            Token::CharacterTokens(text) => {
                if let Some((_, all)) = &mut open {
                    all.push_str(text);
                }
                html.push_str(&escape(text));
            }
            _ => {}
        }
        if quote.is_some_and(|(_, end)| end == place) {
            html.push_str("</details>");
        }
    }
    close(&mut open, &mut links);
    (html, links)
}

fn close(open: &mut Option<(Url, String)>, links: &mut Vec<Link>) {
    if let Some((address, text)) = open.take() {
        let names = other_site(&address, &text);
        links.push(Link { address, names });
    }
}

fn escape(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            '"' => safe.push_str("&quot;"),
            '\u{a0}' => safe.push_str("&nbsp;"),
            c => safe.push(c),
        }
    }
    safe
}

/// The site that a text names, if the address leads to another one.
fn other_site(address: &Url, text: &str) -> Option<String> {
    let bare = |host: &str| host.trim_end_matches('.').trim_start_matches("www.").to_lowercase();
    let goes_to: Vec<String> = match address.scheme() {
        "mailto" => address
            .path()
            .split(',')
            .filter_map(|to| Some(bare(to.rsplit_once('@')?.1)))
            .collect(),
        _ => vec![bare(address.host_str()?)],
    };
    let text = tidy(Some(text), usize::MAX);
    text.split(|c: char| c.is_whitespace() || "<>()[]{}\"'“”‘’,;|".contains(c))
        .find_map(|word| {
            let named = site_in(word)?;
            let site = bare(&named);
            let same =
                |to: &String| *to == site || to.ends_with(&format!(".{site}")) || site.ends_with(&format!(".{to}"));
            (!goes_to.iter().any(same)).then_some(named)
        })
}

/// `example.com` in `https://example.com/a`, `example.com`, and `ana@example.com`.
fn site_in(word: &str) -> Option<String> {
    let after = word.split_once("//").map(|(_, after)| after);
    let rest = after.unwrap_or(word).split(['/', '\\', '?', '#']).next()?;
    let host = rest.rsplit('@').next()?.trim_matches(|c: char| !c.is_alphanumeric());
    let host = host.split(':').next()?;
    let host = Url::parse(&format!("https://{host}")).ok()?.host_str()?.to_string();
    let last = host.rsplit_once('.')?.1;
    let is_name = last.len() > 1 && last.starts_with(|c: char| c.is_ascii_alphabetic());
    let is_file = after.is_none() && FILES.contains(&last);
    ((is_name && !is_file) || (after.is_some() && last.parse::<u8>().is_ok())).then_some(host)
}

/// Where the quoted text at the end starts and ends. Text after it, or nothing before it, keeps it open.
fn quoted(tokens: &[Token]) -> Option<(usize, usize)> {
    let blank = |token: &Token| match token {
        Token::CharacterTokens(text) => text.chars().all(|c| c.is_whitespace() || c == '\u{200b}'),
        Token::TagToken(tag) => &*tag.name != "img" && &*tag.name != "hr",
        _ => true,
    };
    let first_text = tokens.iter().position(|token| !blank(token))?;
    let last_text = tokens.iter().rposition(|token| !blank(token))?;
    // The outermost quote that is open, and how many tags are open inside it.
    let mut quote: Option<(usize, usize)> = None;
    let mut start = None;
    for (place, token) in tokens.iter().enumerate().skip(first_text) {
        let Token::TagToken(tag) = token else { continue };
        quote = match (quote, tag.kind == TagKind::StartTag) {
            (None, true) if is_quote(tag) => Some((place, 1)),
            (Some((from, depth)), true) if !EMPTY.contains(&&*tag.name) => Some((from, depth + 1)),
            (Some((from, 1)), false) => {
                if place > last_text {
                    start = Some((from, place));
                    break;
                }
                None
            }
            (Some((from, depth)), false) => Some((from, depth - 1)),
            (quote, _) => quote,
        };
    }
    let start = start?;
    // A forwarded message is what the sender wants to show.
    let text: String = tokens[start.0..=start.1]
        .iter()
        .filter_map(|token| match token {
            Token::CharacterTokens(text) => Some(&**text),
            _ => None,
        })
        .take(10)
        .collect();
    (!text.trim_start().starts_with("-----")).then_some(start)
}

fn is_quote(tag: &Tag) -> bool {
    let classes = attribute(tag, "class").unwrap_or("");
    let known = [
        "gmail_quote",
        "gmail_quote_container",
        "yahoo_quoted",
        "protonmail_quote",
        "moz-cite-prefix",
    ];
    classes.split_whitespace().any(|class| known.contains(&class))
        || (&*tag.name == "blockquote" && attribute(tag, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("cite")))
}

/// Changes the addresses of pictures, and removes what could load anything else.
fn clean_css(css: &str, find: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(css.len());
    copy(&mut Parser::new(css), &mut out, find, 0);
    // Nothing in it can end the `style` element or attribute.
    out.replace("</", "<\\/").replace("<!--", "")
}

fn copy(css: &mut Parser, out: &mut String, find: &dyn Fn(&str) -> Option<String>, depth: usize) {
    // How much of `position:` was just read.
    let mut position = 0;
    loop {
        let start = css.position();
        let Ok(token) = css.next_including_whitespace_and_comments().cloned() else {
            return;
        };
        let before = position;
        position = match (&token, before) {
            (Css::WhiteSpace(_) | Css::Comment(_), _) => before,
            (Css::Ident(name), _) if name.eq_ignore_ascii_case("position") => 1,
            (Css::Colon, 1) => 2,
            _ => 0,
        };
        let picture = |address: &str| find(address).map_or("none".to_string(), |url| format!("url(\"{url}\")"));
        let close = match &token {
            Css::Comment(_) | Css::CDO | Css::CDC | Css::BadUrl(_) | Css::BadString(_) => continue,
            Css::AtKeyword(name)
                if ["import", "charset", "namespace", "font-face"]
                    .iter()
                    .any(|bad| name.eq_ignore_ascii_case(bad)) =>
            {
                // Up to the semicolon or the end of the block.
                while let Ok(token) = css.next() {
                    if matches!(token, Css::Semicolon | Css::CurlyBracketBlock) {
                        break;
                    }
                }
                continue;
            }
            // So that nothing lies on top of other text, or outside the message.
            Css::Ident(name)
                if before == 2
                    && ["absolute", "fixed", "sticky"]
                        .iter()
                        .any(|value| name.eq_ignore_ascii_case(value)) =>
            {
                out.push_str("static");
                continue;
            }
            // The frame is as tall as the message. A message as tall as its frame would grow forever.
            Css::Dimension { value, unit, .. } if of_the_window(unit) => {
                let _ = write!(out, "{}px", value * 8.0);
                continue;
            }
            Css::UnquotedUrl(address) => {
                out.push_str(&picture(address));
                continue;
            }
            Css::Function(name) => {
                let name = name.to_lowercase();
                if name == "url" || name == "src" {
                    let address = css.parse_nested_block(|css| {
                        Ok::<_, ParseError<()>>(css.expect_string().map(|text| text.to_string()).unwrap_or_default())
                    });
                    out.push_str(&picture(&address.unwrap_or_default()));
                    continue;
                }
                if [
                    "image",
                    "image-set",
                    "-webkit-image-set",
                    "attr",
                    "element",
                    "paint",
                    "expression",
                ]
                .contains(&name.as_str())
                {
                    out.push_str("none");
                    continue;
                }
                ')'
            }
            Css::ParenthesisBlock => ')',
            Css::SquareBracketBlock => ']',
            Css::CurlyBracketBlock => '}',
            _ => {
                // Written again, so that an unfinished text or escape at the end cannot swallow what follows.
                let _ = token.to_css(out);
                continue;
            }
        };
        out.push_str(css.slice_from(start));
        if depth < DEEPEST {
            let _ = css.parse_nested_block(|css| {
                copy(css, out, find, depth + 1);
                Ok::<_, ParseError<()>>(())
            });
        }
        out.push(close);
    }
}

/// Whether a length depends on how tall the window is. One percent of an ordinary window is 8 pixels.
fn of_the_window(unit: &str) -> bool {
    let unit = unit.to_ascii_lowercase();
    let unit = unit.strip_prefix(['s', 'l', 'd']).unwrap_or(&unit);
    ["vh", "vb", "vi", "vmin", "vmax"].contains(&unit)
}

/// Plain text as HTML, with its links and its quotes. Clean the result like any other HTML.
pub fn text_to_html(text: &str) -> String {
    let mut html = String::from("<div class=\"heron-text\">");
    let mut depth = 0;
    for line in text.replace("\r\n", "\n").trim_end().split('\n') {
        let mut line = line.trim_end_matches('\r');
        let mut now = 0;
        // More levels than this are drawn as one.
        while let Some(rest) = line.strip_prefix('>') {
            line = rest.strip_prefix(' ').unwrap_or(rest);
            now += 1;
        }
        let now = now.min(10);
        while depth < now {
            html.push_str("<blockquote type=\"cite\">");
            depth += 1;
        }
        while depth > now {
            html.push_str("</blockquote>");
            depth -= 1;
        }
        for word in line.split_inclusive(char::is_whitespace) {
            html.push_str(&with_link(word));
        }
        html.push('\n');
    }
    for _ in 0..depth {
        html.push_str("</blockquote>");
    }
    html + "</div>"
}

/// A word, as a link if it is an address on the web. What stands around the address is not part of it.
fn with_link(word: &str) -> String {
    let lower = word.to_ascii_lowercase();
    let Some(start) = ["https://", "http://", "www."]
        .iter()
        .filter_map(|start| lower.find(start))
        .min()
    else {
        return escape(word);
    };
    let (before, rest) = word.split_at(start);
    let mut end = rest
        .find(|c: char| c.is_whitespace() || "<>\"".contains(c))
        .unwrap_or(rest.len());
    if end > LONGEST_ADDRESS {
        return escape(word);
    }
    while let Some(last) = rest[..end].chars().next_back() {
        let unmatched = last == ')' && rest[..end].matches(')').count() > rest[..end].matches('(').count();
        if !".,;:!?'*_".contains(last) && !unmatched {
            break;
        }
        end -= last.len_utf8();
    }
    let (address, after) = rest.split_at(end);
    let scheme = if lower[start..].starts_with("www.") {
        "https://"
    } else {
        ""
    };
    let (address, safe) = (escape(address), escape(&format!("{scheme}{address}")));
    format!("{}<a href=\"{safe}\">{address}</a>{}", escape(before), escape(after))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://pic.localhost/m/";

    fn cleaned(html: &str) -> Cleaned {
        clean(
            html,
            Pictures {
                base: BASE,
                remote: true,
            },
        )
    }

    #[test]
    fn nothing_that_can_act_or_load_is_left() {
        let bad = [
            "<script>bad()</script>", "<SCRIPT src=//bad.example/x></SCRIPT>", "<svg><script>bad()</script><image href=//bad.example/a /></svg>",
            "<iframe src=//bad.example></iframe>", "<object data=//bad.example></object>", "<embed src=//bad.example>",
            "<form action=//bad.example><input name=a autofocus onfocus=bad()><button formaction=//bad.example></button></form>",
            "<meta http-equiv=refresh content='1;url=//bad.example'>", "<link rel=stylesheet href=//bad.example>", "<link rel=preconnect href=//bad.example>",
            "<base href=//bad.example>", "<video src=//bad.example poster=//bad.example autoplay></video>", "<audio src=//bad.example></audio>",
            "<img srcset='//bad.example 2x'>", "<img src=x onerror=bad()>", "<body onload=bad()>", "<div style='x' onclick=bad() ping=//bad.example>",
            "<a href='javascript:bad()'>", "<a href=' java\nscript:bad()'>", "<a href='data:text/html,bad()'>", "<a href='file:///c:/bad'>", "<a href='vbscript:bad()'>", "<a href='ms-word:bad'>", "<a href='/bad'>", "<a href='#bad'>",
            "<style>@import url(//bad.example); @import '//bad.example'; @font-face { font-family: bad; src: url(//bad.example) } a { b: image-set('//bad.example' 1x) }</style>",
            "<noscript><p title='</noscript><img src=x onerror=bad()>'></noscript>", "<math><mtext><table><mglyph><style><img src=x onerror=bad()></style>", "<svg></p><style><a id='</style><img src=x onerror=bad()>'>",
            "<template><img src=x onerror=bad()></template>", "<!-- <img src=x onerror=bad()> -->", "<!--[if mso]><img src=//bad.example onerror=bad()><![endif]-->", "<img alt='`><script>bad()</script>' src=x>",
            "<title><img src=x onerror=bad()></title>", "<textarea><img src=x onerror=bad()></textarea>", "<area href=//bad.example>", "<img usemap=#bad ismap longdesc=//bad.example lowsrc=//bad.example dynsrc=//bad.example>",
        ];
        for html in bad {
            let all = format!("<p>before</p>{html}<p>after</p>");
            let result = cleaned(&all);
            assert_eq!((&result.pictures[..], &result.links[..]), (&[][..], &[][..]), "{html}");
            // Text and descriptions may hold anything, as long as it is escaped.
            for token in read(&result.html, true) {
                if let Token::TagToken(tag) = token {
                    assert!(
                        TAGS.contains(&&*tag.name) || ["details", "summary"].contains(&&*tag.name),
                        "{html}: {}",
                        result.html
                    );
                    for attribute in &tag.attrs {
                        assert!(ATTRIBUTES.contains(&&*attribute.name.local), "{html}: {}", result.html);
                    }
                }
            }
            assert!(
                !result.css.contains("bad.example") && !result.css.contains('@'),
                "{html}: {}",
                result.css
            );
            assert!(result.html.starts_with("<p>before</p>"), "{html}: {}", result.html);
        }
    }

    #[test]
    fn ordinary_mail_keeps_its_look() {
        let html = "<html><head><title>x</title><style>.a > b { color: red } @media (max-width: 600px) { .a { width: 100% !important } }</style></head><body bgcolor=\"#eeeeee\" style=\"margin:0\"><table width=600 align=center cellpadding=0><tr><td class=a style=\"font: 12px/1.5 'Open Sans', serif; padding: 1px\">Hi&nbsp;&amp; bye</td></tr></table></body></html>";
        let result = cleaned(html);
        assert_eq!(result.html, "<table width=\"600\" align=\"center\" cellpadding=\"0\"><tbody><tr><td class=\"a\" style=\"font: 12px/1.5 &quot;Open Sans&quot;, serif; padding: 1px\">Hi&nbsp;&amp; bye</td></tr></tbody></table>");
        assert_eq!(
            result.css,
            ".a > b { color: red } @media (max-width: 600px) { .a { width: 100% !important } }"
        );
        assert_eq!(result.body, "background-color:#eeeeee;margin:0");
    }

    #[test]
    fn pictures_go_through_heron() {
        let html = "<img src=\"https://example.com/a.png?b=1&amp;c\"><img src='//example.com/b.png' srcset='c 2x'><img src=cid:pic%40x><td background=https://example.com/a.png?b=1&amp;c><img src='data:image/png;base64,AAAA' alt=chart><p style=\"background: url( 'https://example.com/c.png' ) no-repeat, u\\72l(https://example.com/d.png)\">";
        let result = cleaned(html);
        let remote = |path: &str| Picture::Remote(Url::parse(&format!("https://example.com/{path}")).unwrap());
        assert_eq!(
            result.pictures,
            [
                remote("a.png?b=1&c"),
                remote("b.png"),
                Picture::Inside("pic@x".into()),
                remote("c.png"),
                remote("d.png")
            ]
        );
        assert!(!result.html.contains("example.com") && !result.waiting);
        assert!(result.html.contains("<img alt=\"chart\">"));
        assert!(result.html.contains("background: url(&quot;http://pic.localhost/m/3&quot;) no-repeat, url(&quot;http://pic.localhost/m/4&quot;)"), "{}", result.html);
        // Not before the person says so.
        let result = clean(
            html,
            Pictures {
                base: BASE,
                remote: false,
            },
        );
        assert_eq!(
            (result.pictures, result.waiting),
            (vec![Picture::Inside("pic@x".into())], true)
        );
        assert!(!result.html.contains("example.com"));
        assert!(
            !clean(
                "<p>Hi</p>",
                Pictures {
                    base: BASE,
                    remote: false
                }
            )
            .waiting
        );
        let many: String = (0..2000)
            .map(|n| format!("<img src=https://example.com/{n}>"))
            .collect();
        assert_eq!(cleaned(&many).pictures.len(), MOST_PICTURES);
    }

    #[test]
    fn links_ask_for_a_new_window_and_say_where_they_lead() {
        let result = cleaned("<a href=' https://example.com/a?b&amp;c ' target=_top rel=opener>Go</a><a href=mailto:ana@example.com?subject=Hi>Ana</a><a name=x>no</a>");
        let addresses: Vec<_> = result.links.iter().map(|link| link.address.as_str()).collect();
        assert_eq!(
            addresses,
            ["https://example.com/a?b&c", "mailto:ana@example.com?subject=Hi"]
        );
        assert!(
            result.html.starts_with(
                "<a href=\"https://example.com/a?b&amp;c\" target=\"_blank\" rel=\"noopener noreferrer\">Go</a>"
            ),
            "{}",
            result.html
        );
        assert!(result.html.ends_with("<a>no</a>"));
        assert_eq!(
            cleaned("<a href='https://bank.example.net@bad.example.net/'>x</a>").links[0]
                .address
                .as_str(),
            "https://bad.example.net/"
        );
    }

    #[test]
    fn a_link_that_names_another_site_is_noticed() {
        let names = |address: &str, text: &str| {
            cleaned(&format!("<a href=\"{address}\">{text}</a>")).links[0]
                .names
                .clone()
        };
        for text in [
            "Read more",
            "example.com",
            "https://www.example.com/path",
            "Visit EXAMPLE.com.",
            "shop.example.com",
            "report.pdf",
            "e.g. this",
            "version 1.2.3",
            "10.30",
            "Sam &lt;sam@example.com&gt;",
        ] {
            assert_eq!(names("https://www.example.com/x", text), None, "{text}");
        }
        assert_eq!(names("https://links.example.com/x", "example.com"), None);
        for text in [
            "bank.example.net",
            "https://bank.example.net/login",
            "Go to <b>bank</b>.example.net now",
            "(www.bank.example.net)",
            "ban\u{200b}k.example.net",
            "<img alt='bank.example.net'>",
            "help@bank.example.net",
            "example.com and bank.example.net",
        ] {
            assert_eq!(
                names("https://example.com/", text).unwrap().trim_start_matches("www."),
                "bank.example.net",
                "{text}"
            );
        }
        assert_eq!(
            names("https://evil-example.com/", "example.com").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            names("https://example.com.bad.example/", "example.com").as_deref(),
            Some("example.com")
        );
        assert_eq!(
            names("https://example.com/", "https://192.0.2.1/").as_deref(),
            Some("192.0.2.1")
        );
        // The first letter is Cyrillic.
        assert_eq!(
            names("https://example.com/", "\u{435}xample.com").as_deref(),
            Some("xn--xample-2of.com")
        );
        assert_eq!(names("mailto:ana@example.com", "ana@example.com"), None);
        assert_eq!(
            names("mailto:ana@bad.example.net", "ana@example.com").as_deref(),
            Some("example.com")
        );
    }

    #[test]
    fn a_message_stays_in_its_place_and_cannot_grow_with_its_frame() {
        let result = cleaned("<style>.fixed, .a { position : FIXED; height: 100vh; margin: -1.5dvh 2vw } @media print { b { position:/**/sticky!important } }</style><p style='position:absolute;top:0;min-height:50svh'>x</p><p style='position:relative'>x</p>");
        assert_eq!(result.css, ".fixed, .a { position : static; height: 800px; margin: -12px 2vw } @media print { b { position:static!important } }");
        assert_eq!(
            result.html,
            "<p style=\"position:static;top:0;min-height:400px\">x</p><p style=\"position:relative\">x</p>"
        );
    }

    #[test]
    fn quoted_text_at_the_end_is_folded() {
        let fold = "<details class=\"heron-quoted\"><summary>Quoted text</summary>";
        let quote = "<blockquote type=\"cite\">Old</blockquote>";
        assert_eq!(
            cleaned(&format!("<p>New</p>{quote}<br>")).html,
            format!("<p>New</p>{fold}{quote}</details><br>")
        );
        let gmail = "<div><div class=\"gmail_quote\"><div>On Monday, Ana wrote:</div><blockquote>Old<br><hr></blockquote></div></div>";
        assert_eq!(
            cleaned(&format!("New{gmail}")).html,
            format!("New<div>{fold}{}</details></div>", &gmail[5..gmail.len() - 6])
        );
        // Answers between or after the quotes, nothing new, a forwarded message, and a quote that is part of the text.
        for open in [
            format!("<p>New</p>{quote}<p>Answer</p>"),
            quote.to_string(),
            "FYI<div class=\"gmail_quote\">---------- Forwarded message<br>Old</div>".to_string(),
            "<p>They said</p><blockquote>Old</blockquote>".to_string(),
        ] {
            assert_eq!(cleaned(&open).html, open);
        }
        let answers = format!("<p>One</p>{quote}<p>Two</p>{quote}");
        assert_eq!(
            cleaned(&answers).html,
            format!("<p>One</p>{quote}<p>Two</p>{fold}{quote}</details>")
        );
    }

    #[test]
    fn plain_text_gets_links_and_quotes() {
        let text =
            "Hi <b> & all,\r\nsee (https://example.com/a_(b)?x=1&y=2), www.example.com.\r\n\r\n> Old\r\n> > Older\r\n";
        let html = text_to_html(text);
        assert_eq!(html, "<div class=\"heron-text\">Hi &lt;b&gt; &amp; all,\nsee (<a href=\"https://example.com/a_(b)?x=1&amp;y=2\">https://example.com/a_(b)?x=1&amp;y=2</a>), <a href=\"https://www.example.com\">www.example.com</a>.\n\n<blockquote type=\"cite\">Old\n<blockquote type=\"cite\">Older\n</blockquote></blockquote></div>");
        let result = cleaned(&html);
        assert_eq!(result.links.len(), 2);
        assert!(
            result.html.contains("<details class=\"heron-quoted\">"),
            "{}",
            result.html
        );
        assert_eq!(
            cleaned(&text_to_html("<script>bad()</script>")).html,
            "<div class=\"heron-text\">&lt;script&gt;bad()&lt;/script&gt;\n</div>"
        );
    }

    #[test]
    fn huge_and_broken_input_ends_soon() {
        let start = std::time::Instant::now();
        for html in [
            "<div>".repeat(100_000),
            "<a href=https://shop.example.com>".repeat(50_000),
            "<blockquote type=cite>x".repeat(20_000),
            format!("<p style='{}'>", "(".repeat(300_000)),
            format!("<style>{}", "a{b:url(".repeat(50_000)),
            "<".repeat(80_000),
            "&".repeat(120_000),
            "<style>".repeat(100_000),
            format!("<p title='{}'>x", "&".repeat(1_000_000)),
            "x".repeat(2_000_000),
        ] {
            cleaned(&html);
        }
        text_to_html(&">".repeat(500_000));
        text_to_html(&"www.".repeat(100_000));
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn styles_cannot_end_their_element_or_hide_an_address() {
        for css in [
            "a{b:'</style><script>bad()</script>'}",
            "a{b:\"\\",
            "a{b:url(//bad.example",
            "a{b:URL('//bad.example')}",
            "a{b:u\\52 l(//bad.example)}",
            "@\\69mport '//bad.example';",
            "a{b:'x\n url(//bad.example)}",
            "/*",
            "<!-- a{} -->",
            "a{--x:url(//bad.example)}",
        ] {
            let result = clean(
                &format!("<style>{css}</style><p style=\"{}\">x", css.replace('"', "&quot;")),
                Pictures {
                    base: BASE,
                    remote: false,
                },
            );
            for text in [&result.css, &result.html] {
                assert!(
                    !text.contains("bad.example")
                        && !text.contains("</style")
                        && !text.contains("<script")
                        && !text.contains("<!--"),
                    "{css}: {text}"
                );
            }
        }
    }
}
