//! Makes the HTML of a message safe to show, and changes nothing else that can be kept.
//!
//! The frame that shows it blocks scripts and the network too. Neither one relies on the other.

use crate::{
    growth::too_much,
    message::{joiner, tidy},
};
use ammonia::{Builder, UrlRelative};
use cssparser::{ParseError, Parser, ToCss, Token as Css};
use html5ever::{
    tendril::StrTendril,
    tokenizer::{states::Rawtext, BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer},
};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt::Write,
    mem,
    sync::{Arc, LazyLock, Mutex},
};
use url::{Host, Url};

const TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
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
/// These do not separate the text before them from the text after them.
const INLINE: &[&str] = &[
    "a", "abbr", "b", "bdi", "big", "cite", "code", "del", "dfn", "em", "font", "i", "img", "ins", "kbd", "mark", "q",
    "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
];
const EMPTY: &[&str] = &["br", "col", "hr", "img", "wbr"];
/// Ends that people read as a site, also without `https://` or `www.` before the name. The ends of countries count too.
const SITES: &[&str] = &[
    "app",
    "bank",
    "biz",
    "blog",
    "cloud",
    "club",
    "com",
    "dev",
    "edu",
    "email",
    "google",
    "gov",
    "info",
    "insurance",
    "int",
    "jobs",
    "life",
    "link",
    "live",
    "mil",
    "mobi",
    "net",
    "online",
    "org",
    "page",
    "shop",
    "site",
    "store",
    "support",
    "tech",
    "travel",
    "website",
    "xyz",
];
/// The ends of countries, without those that are more often the end of a file: cc, md, ml, mm, ps, py, rs, sh, so, and tf.
const COUNTRIES: &str = "ac ad ae af ag ai al am ao aq ar as at au aw ax az ba bb bd be bf bg bh bi bj bm bn bo br bs bt bw by bz ca cd cf \
    cg ch ci ck cl cm cn co cr cu cv cw cx cy cz de dj dk dm do dz ec ee eg er es et eu fi fj fk fm fo fr ga gd ge gf gg gh gi gl gm gn \
    gp gq gr gs gt gu gw gy hk hm hn hr ht hu id ie il im in io iq ir is it je jm jo jp ke kg kh ki km kn kp kr kw ky kz la lb lc li lk \
    lr ls lt lu lv ly ma mc me mg mh mk mn mo mp mq mr ms mt mu mv mw mx my mz na nc ne nf ng ni nl no np nr nu nz om pa pe pf pg ph pk \
    pl pm pn pr pt pw qa re ro ru rw sa sb sc sd se sg si sk sl sm sn sr ss st su sv sx sy sz tc td tg th tj tk tl tm tn to tr tt tv tw \
    tz ua ug uk us uy uz va vc ve vg vi vn vu wf ws ye yt za zm zw";
/// These look like a site, and people write them about programs.
const NO_SITES: &[&str] = &[
    "ado.net",
    "asp.net",
    "configure.ac",
    "makefile.am",
    "makefile.in",
    "socket.io",
    "vb.net",
];
/// The name of a site is never longer.
const LONGEST_NAME: usize = 255;
/// How many ways to join the pieces of all links are tried.
const MOST_JOINS: usize = 20_000;
/// How many pieces one name can be made of, or hide.
const MOST_PIECES: usize = 10;
/// Dots of other scripts, and other characters that look like one.
const DOTS: &str = "\u{387}\u{660}\u{6f0}\u{701}\u{702}\u{2024}\u{2027}\u{2e33}\u{3002}\u{a4f8}\u{a78f}\u{fe52}\u{ff0e}\u{ff61}\u{10a50}\u{1d16d}";
/// The browser compares each attribute of a tag with all others.
const MOST_ATTRIBUTES: usize = 500;
/// Deeper brackets than this are an attack.
const DEEPEST: usize = 32;
/// Nothing but a border stands between two of these.
const CELLS: &[&str] = &["td", "th"];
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    numbers: HashMap<Picture, usize>,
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
        // By what it leads to, because the same picture can be written in many ways.
        let number = match self.numbers.get(&picture) {
            Some(number) => *number,
            None if next == MOST_PICTURES => return None,
            None => {
                self.numbers.insert(picture.clone(), next);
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

/// Cleans the texts of a message, each one alone, so that nothing in one can hide or change the next.
pub fn clean(texts: &[impl AsRef<str>], pictures: Pictures) -> Cleaned {
    let finder = Arc::new(Mutex::new(Finder {
        base: pictures.base.to_string(),
        remote: pictures.remote,
        found: vec![],
        numbers: HashMap::new(),
        waiting: false,
    }));
    let mut all = Cleaned::default();
    for (place, text) in texts.iter().enumerate() {
        let one = clean_one(text.as_ref(), &finder);
        if place > 0 {
            all.html.push_str("<hr>");
        }
        all.html.push_str(&one.html);
        add_css(&mut all.css, &one.css);
        if all.body.is_empty() {
            all.body = one.body;
        }
        all.links.extend(one.links);
    }
    let finder = &mut *finder.lock().unwrap();
    all.pictures = mem::take(&mut finder.found);
    all.waiting = finder.waiting;
    all
}

/// Adds the text of another style element. Neither one can go on in the other.
fn add_css(all: &mut String, css: &str) {
    if !all.is_empty() && !css.is_empty() {
        all.push('\n');
    }
    all.push_str(css);
}

fn clean_one(html: &str, finder: &Arc<Mutex<Finder>>) -> Cleaned {
    let html = &*fewer_attributes(html);
    let inside = finder.clone();
    let find = move |address: &str| inside.lock().unwrap().replace(address);
    let (mut css, mut body, mut dir) = (String::new(), String::new(), None);
    // The style element that is open: when it applies, and its text so far.
    let mut style: Option<(String, String)> = None;
    let tokens = read(html, true);
    let plain = tangled(html, &tokens).then(|| text_of(&tokens));
    let html = plain.as_deref().unwrap_or(html);
    for token in &tokens {
        if let Token::TagToken(tag) = token {
            if tag.kind == TagKind::StartTag && ["html", "body"].contains(&&*tag.name) {
                let named = attribute(tag, "dir").unwrap_or("").trim().to_ascii_lowercase();
                dir = ["ltr", "rtl", "auto"].into_iter().find(|dir| *dir == named).or(dir);
            }
        }
        match token {
            Token::TagToken(tag) if &*tag.name == "style" => {
                add_css(&mut css, &style_element(style.take(), &find));
                if tag.kind == TagKind::StartTag {
                    style = Some((attribute(tag, "media").unwrap_or("").to_string(), String::new()));
                }
            }
            Token::CharacterTokens(text) => {
                if let Some((_, all)) = &mut style {
                    all.push_str(text);
                }
            }
            Token::TagToken(tag) if &*tag.name == "body" && tag.kind == TagKind::StartTag && body.is_empty() => {
                for (name, property) in [("bgcolor", "background-color"), ("text", "color")] {
                    if let Some(color) = attribute(tag, name) {
                        // Browsers accept a color without its # here, and not in a style.
                        let hex = [3, 6].contains(&color.len()) && color.bytes().all(|b| b.is_ascii_hexdigit());
                        let _ = write!(body, "{property}:{}{color};", if hex { "#" } else { "" });
                    }
                }
                body = clean_css(&(body + attribute(tag, "style").unwrap_or("")), &find);
            }
            _ => {}
        }
    }
    add_css(&mut css, &style_element(style, &find));
    // Again for all of it, in case the parts say together what none of them says alone.
    let css = closed(&css);
    let safe = Builder::empty()
        .tags(TAGS.iter().copied().collect())
        // Browsers show nothing of `rp` either.
        .clean_content_tags(WITH_CONTENT.iter().copied().chain(["rp"]).collect())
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
    let (mut html, links) = finish(&safe, !css.is_empty());
    if let Some(dir) = dir {
        html = format!("<div dir=\"{dir}\">{html}</div>");
    }
    Cleaned {
        html,
        css,
        body,
        links,
        ..Cleaned::default()
    }
}

/// Whether nothing in the HTML would show.
pub(crate) fn shows_nothing(html: &str) -> bool {
    let mut hidden = false;
    !read(&fewer_attributes(html), true).iter().any(|token| match token {
        Token::TagToken(tag) if WITH_CONTENT.contains(&&*tag.name) => {
            hidden = hides(tag) && !tag.self_closing;
            false
        }
        Token::TagToken(tag) => ["img", "input", "hr"].contains(&&*tag.name) || attribute(tag, "background").is_some(),
        Token::CharacterTokens(text) => !hidden && !tidy(Some(text), 1).is_empty(),
        _ => false,
    })
}

/// Whether the text after this tag of `WITH_CONTENT` belongs to it. An `embed` has no end.
fn hides(tag: &Tag) -> bool {
    tag.kind == TagKind::StartTag && &*tag.name != "embed"
}

/// The HTML, with what follows in a tag that has too many attributes left out. Every place that could be the start of a tag is looked
/// at, because what is a tag depends on what is around it.
fn fewer_attributes(html: &str) -> Cow<'_, str> {
    let bytes = html.as_bytes();
    let (mut kept, mut from, mut at) = (String::new(), 0, 0);
    // Tags inside the values of tags inside values, and so on.
    let mut work = 0;
    while let Some(next) = html[at..].find('<').map(|next| at + next) {
        at = next + 1;
        if !bytes.get(at).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let tag = one_tag(bytes, at);
        work += tag.end - at;
        if work > bytes.len().saturating_mul(20) {
            return escape(html).into();
        }
        if let Some(cut) = tag.cut {
            kept.push_str(&html[from..cut]);
            // The end of a comment stays, in case this is in one.
            from = tag.end - if html[cut..tag.end].ends_with("--") { 2 } else { 0 };
            at = tag.end;
        }
    }
    if from == 0 {
        return html.into();
    }
    kept.push_str(&html[from..]);
    kept.into()
}

struct OneTag {
    /// Where the first attribute is that is too much.
    cut: Option<usize>,
    /// Where the `>` is, or the end of the text.
    end: usize,
}

/// Goes through a tag as a browser does. `at` is in its name.
fn one_tag(html: &[u8], mut at: usize) -> OneTag {
    let space = |byte: u8| byte.is_ascii_whitespace();
    let to = |at: &mut usize, stop: &dyn Fn(u8) -> bool| {
        while html.get(*at).is_some_and(|byte| !stop(*byte)) {
            *at += 1;
        }
    };
    let (mut count, mut cut) = (0, None);
    to(&mut at, &|byte| space(byte) || matches!(byte, b'/' | b'>'));
    loop {
        to(&mut at, &|byte| !space(byte) && byte != b'/');
        if html.get(at).is_none_or(|byte| *byte == b'>') {
            return OneTag { cut, end: at };
        }
        count += 1;
        if count > MOST_ATTRIBUTES && cut.is_none() {
            cut = Some(at);
        }
        // A name can start with an equals sign.
        at += 1;
        to(&mut at, &|byte| space(byte) || matches!(byte, b'/' | b'>' | b'='));
        to(&mut at, &|byte| !space(byte));
        if html.get(at) != Some(&b'=') {
            continue;
        }
        at += 1;
        to(&mut at, &|byte| !space(byte));
        match html.get(at) {
            Some(quote @ (b'"' | b'\'')) => {
                at += 1;
                to(&mut at, &|byte| byte == *quote);
                at = (at + 1).min(html.len());
            }
            _ => to(&mut at, &|byte| space(byte) || byte == b'>'),
        }
    }
}

fn link(address: &str) -> Option<Url> {
    let address = address.trim();
    match Url::parse(address) {
        Ok(url) if url.scheme() == "mailto" => as_browsers_write(&url),
        _ => as_browsers_write(&web(address)?),
    }
}

/// The address in the one form that both this library and the browser leave as it is, because Heron finds a link by its address.
fn as_browsers_write(url: &Url) -> Option<Url> {
    if let Some(Host::Domain(host)) = url.host() {
        if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) {
            return None;
        }
    }
    let text = url.as_str();
    let start = url
        .host_str()
        .and_then(|host| Some(text.find(host)? + host.len()))
        .unwrap_or(0);
    let mut written = text[..start].to_string();
    let mut query = false;
    for c in text[start..].chars() {
        query = (query || c == '?') && c != '#';
        if "|^`{}\\\"<> ".contains(c) || (query && c == '\'') {
            let _ = write!(written, "%{:02X}", c as u32);
        } else {
            written.push(c);
        }
    }
    Url::parse(&written).ok()
}

/// The cleaned text of a style element, which applies only when its `media` says so.
fn style_element(style: Option<(String, String)>, find: &dyn Fn(&str) -> Option<String>) -> String {
    let Some((media, css)) = style else {
        return String::new();
    };
    let css = clean_css(&css, find);
    if media.trim().is_empty() {
        return css;
    }
    let media = clean_css(&format!("@media {media}"), find);
    if media.contains(['{', '}', ';', '"']) {
        return String::new();
    }
    format!("{media}{{{css}}}")
}

/// Splits HTML into tags and text. `raw` is for HTML from a message, where the content of some tags is not HTML.
fn read(html: &str, raw: bool) -> Vec<Token> {
    /// Inside a drawing or a formula, which the number counts, no tag has such content.
    struct Sink(RefCell<Vec<Token>>, bool, Cell<usize>);
    impl TokenSink for Sink {
        type Handle = ();
        fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
            let mut result = TokenSinkResult::Continue;
            if let Token::TagToken(tag) = &token {
                let hidden = [
                    "style", "script", "xmp", "iframe", "noembed", "noframes", "title", "textarea",
                ];
                let foreign = self.2.get();
                if ["svg", "math"].contains(&&*tag.name) {
                    self.2.set(match tag.kind {
                        TagKind::StartTag if !tag.self_closing => foreign + 1,
                        TagKind::StartTag => foreign,
                        TagKind::EndTag => foreign.saturating_sub(1),
                    });
                }
                if self.1 && foreign == 0 && tag.kind == TagKind::StartTag && hidden.contains(&&*tag.name) {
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
    let tokenizer = Tokenizer::new(Sink(RefCell::default(), raw, Cell::default()), Default::default());
    input.push_back(StrTendril::from(html));
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

/// Whether the message would take minutes to clean. The time grows with the square of how long a text with many special characters is.
fn tangled(html: &str, tokens: &[Token]) -> bool {
    let measure = |text: &str| {
        (
            text.len(),
            text.bytes()
                .filter(|b| matches!(b, b'&' | b'<' | b'>' | b'"' | 0xc2))
                .count(),
        )
    };
    // The length and the special characters of the text so far, up to the next tag.
    let (mut text, mut reread) = ((0, 0), 0);
    for token in tokens {
        match token {
            Token::TagToken(tag) => {
                reread += text.0 * text.1;
                text = (0, 0);
                let values = tag.attrs.iter().map(|attribute| measure(&attribute.value));
                reread += values.map(|(long, special)| long * special).sum::<usize>();
            }
            Token::CharacterTokens(more) => {
                let more = measure(more);
                text = (text.0 + more.0, text.1 + more.1);
            }
            _ => {}
        }
    }
    reread + text.0 * text.1 > MOST_REREAD || too_much(html)
}

/// Only the text, as HTML. The end of a very long one is left out.
fn text_of(tokens: &[Token]) -> String {
    let (mut html, mut hidden, mut length) = (String::new(), false, 0);
    // Plain text keeps its lines.
    let lines = tokens
        .iter()
        .find_map(|token| match token {
            Token::TagToken(tag) => Some(attribute(tag, "class") == Some("heron-text")),
            _ => None,
        })
        .unwrap_or(false);
    if lines {
        html.push_str("<div class=\"heron-text\">");
    }
    for token in tokens {
        match token {
            Token::TagToken(tag) if WITH_CONTENT.contains(&&*tag.name) => hidden = hides(tag),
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
    if lines {
        html.push_str("</div>");
    }
    if length == MOST_TEXT {
        html.push_str("<p>The rest of this message is too long to show.</p>");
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
/// `styled` says that the message has style elements, which can hide things or move them.
fn finish(safe: &str, styled: bool) -> (String, Vec<Link>) {
    let tokens = read(safe, false);
    let quote = quoted(&tokens);
    let empty = empty_links(&tokens);
    let (mut html, mut links) = (String::with_capacity(safe.len()), vec![]);
    // The link that is open, and its text so far.
    let mut open: Option<(Url, Said)> = None;
    // Where each link leads, and the word that is being read, which can go from one link to the next.
    let (mut leads, mut word) = (vec![], Word::default());
    let mut tried = 0;
    // Inside a table, a link can hold another. Only the outer one is kept, so that all of the text counts for it.
    let mut inner = 0;
    for (place, token) in tokens.iter().enumerate() {
        if quote.is_some_and(|(start, _)| start == place) {
            html.push_str("<details class=\"heron-quoted\"><summary>Quoted text</summary>");
        }
        match token {
            Token::TagToken(tag) if &*tag.name == "img" && attribute(tag, "alt").is_none_or(str::is_empty) => {}
            Token::TagToken(tag) if !INLINE.contains(&&*tag.name) || &*tag.name == "img" => word.end(&mut leads),
            Token::CharacterTokens(text) => word.read(text, open.is_some().then_some(links.len()), &mut leads),
            _ => {}
        }
        if let (Token::TagToken(tag), Some((_, text))) = (token, &mut open) {
            if &*tag.name == "a" && (tag.kind == TagKind::StartTag || inner > 0) {
                inner = if tag.kind == TagKind::StartTag {
                    inner + 1
                } else {
                    inner - 1
                };
                continue;
            }
            text.pass(tag, styled);
        }
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => {
                let _ = write!(html, "<{}", tag.name);
                // Nobody can see an empty link, and it could lie over other text.
                let link = !empty.contains(&place);
                for attribute in tag
                    .attrs
                    .iter()
                    .filter(|attribute| link || &*attribute.name.local != "href")
                    // The number of an item can be written in letters, and letters can name a site.
                    .filter(|attribute| open.is_none() || !["start", "value"].contains(&&*attribute.name.local))
                {
                    let _ = write!(html, " {}=\"{}\"", attribute.name.local, escape(&attribute.value));
                }
                if &*tag.name == "a" && link {
                    if let Some(url) = attribute(tag, "href").and_then(|address| Url::parse(address).ok()) {
                        leads.push(Lead {
                            to: Target::of(&url),
                            names: None,
                        });
                        open = Some((url, Said::default()));
                        html.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                    }
                }
                html.push('>');
            }
            Token::TagToken(tag) => {
                if &*tag.name == "a" {
                    close(&mut open, &mut links, &leads, &mut tried);
                }
                let _ = write!(html, "</{}>", tag.name);
            }
            Token::CharacterTokens(text) => {
                if let Some((_, all)) = &mut open {
                    all.add(text);
                }
                html.push_str(&escape(text));
            }
            _ => {}
        }
        if quote.is_some_and(|(_, end)| end == place) {
            html.push_str("</details>");
        }
    }
    close(&mut open, &mut links, &leads, &mut tried);
    word.end(&mut leads);
    for (link, lead) in links.iter_mut().zip(leads) {
        link.names = link.names.take().or(lead.names);
    }
    (html, links)
}

/// Where a link leads, and the site that the word around it names.
struct Lead {
    to: Target,
    names: Option<String>,
}

/// A word that is still being read, in parts, each with the number of the link that it is in.
#[derive(Default)]
struct Word {
    parts: Vec<(Option<usize>, String)>,
    length: usize,
}

impl Word {
    fn read(&mut self, text: &str, link: Option<usize>, leads: &mut [Lead]) {
        for c in text.chars().filter(|c| !joiner(*c)) {
            if between_words(c) {
                self.end(leads);
                continue;
            }
            self.length += 1;
            if self.length > 2 * LONGEST_NAME {
                continue;
            }
            if self.parts.last().is_none_or(|(inside, _)| *inside != link) {
                self.parts.push((link, String::new()));
            }
            if let Some((_, part)) = self.parts.last_mut() {
                part.push(ordinary_dot(c));
            }
        }
    }

    /// Two links side by side look like one, and so do a link and the text beside it.
    fn end(&mut self, leads: &mut [Lead]) {
        // The start of a very long one is enough.
        let Word { parts, .. } = mem::take(self);
        if parts.len() < 2 {
            return;
        }
        let whole: String = parts.iter().map(|(_, part)| &**part).collect();
        for number in parts.iter().filter_map(|(link, _)| *link) {
            let lead = &mut leads[number];
            let Some(site) = lead.to.other(&whole) else { continue };
            // What the word says without this link is not said by the link.
            let mut rest = parts.split(|(link, _)| *link == Some(number));
            let without = |parts: &[(Option<usize>, String)]| parts.iter().map(|(_, part)| &**part).collect::<String>();
            let named = |parts| {
                lead.to
                    .other(&without(parts))
                    .is_some_and(|other| site.ends_with(&other))
            };
            if !rest.any(named) {
                lead.names = Some(site);
            }
        }
    }
}

/// The text of a link, in the ways in which a person could see it.
#[derive(Default)]
struct Said {
    /// With a space for each new line and box.
    spaced: String,
    /// Between the tags that a style can hide or put beside another.
    pieces: Vec<Piece>,
    /// The open tags, and whether a style can hide them.
    open: Vec<(String, bool)>,
    /// How many of them a style can hide.
    hidden: usize,
}

/// Text without a tag in it that a style can hide or put beside another.
#[derive(Default)]
struct Piece {
    text: String,
    /// Whether a style can hide this text, and nothing around it.
    can_hide: bool,
    /// Whether it starts on a new line or in a new box, unless a style changes that.
    apart: bool,
}

impl Said {
    fn add(&mut self, text: &str) {
        self.spaced.push_str(text);
        self.piece().push_str(text);
    }

    fn piece(&mut self) -> &mut String {
        if self.pieces.is_empty() {
            self.pieces.push(Piece::default());
        }
        &mut self.pieces.last_mut().unwrap().text
    }

    fn next_piece(&mut self, apart: bool) {
        self.pieces.push(Piece {
            text: String::new(),
            can_hide: self.hidden > 0,
            apart,
        });
    }

    fn pass(&mut self, tag: &Tag, styled: bool) {
        let name = &*tag.name;
        if name == "wbr" {
            return;
        }
        if name == "img" {
            // A picture with a site in its description is not text that names a site, but it can replace it.
            let alt = attribute(tag, "alt").unwrap_or("");
            if !alt.is_empty() {
                let _ = write!(self.spaced, " {alt} ");
                self.pieces.push(Piece {
                    text: alt.to_string(),
                    can_hide: true,
                    apart: true,
                });
                self.next_piece(true);
            }
            return;
        }
        let edge = if tag.kind == TagKind::EndTag {
            let start = self.open.iter().rposition(|(open, _)| open == name);
            let ended = start.map_or(0, |start| self.open.drain(start..).filter(|(_, edge)| *edge).count());
            self.hidden -= ended;
            ended > 0
        } else {
            let edge = styled || name == "font" || attribute(tag, "style").is_some();
            if !EMPTY.contains(&name) {
                self.open.push((name.to_string(), edge));
                self.hidden += usize::from(edge);
            }
            edge
        };
        let inline = INLINE.contains(&name);
        if !inline {
            self.spaced.push(' ');
        }
        if edge || CELLS.contains(&name) {
            self.next_piece(!inline);
        } else if !inline {
            self.piece().push(' ');
        }
    }
}

/// The links that hold neither text nor a picture, by where they start.
fn empty_links(tokens: &[Token]) -> HashSet<usize> {
    let mut empty = HashSet::new();
    // Where the open link starts, how many are open in it, and whether something shows.
    let mut open: Option<(usize, usize, bool)> = None;
    for (place, token) in tokens.iter().enumerate() {
        match (token, &mut open) {
            (Token::TagToken(tag), None) if &*tag.name == "a" && tag.kind == TagKind::StartTag => {
                open = Some((place, 0, false));
            }
            (Token::TagToken(tag), Some((start, inner, shows))) if &*tag.name == "a" => match (tag.kind, *inner) {
                (TagKind::StartTag, _) => *inner += 1,
                (TagKind::EndTag, 0) => {
                    if !*shows {
                        empty.insert(*start);
                    }
                    open = None;
                }
                (TagKind::EndTag, _) => *inner -= 1,
            },
            (Token::TagToken(tag), Some((_, _, shows))) => *shows |= &*tag.name == "img",
            (Token::CharacterTokens(text), Some((_, _, shows))) => *shows |= !tidy(Some(text), 1).is_empty(),
            _ => {}
        }
    }
    empty
}

fn close(open: &mut Option<(Url, Said)>, links: &mut Vec<Link>, leads: &[Lead], tried: &mut usize) {
    if let Some((address, said)) = open.take() {
        let names = other_site(&leads[links.len()].to, &said, tried);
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
            // They show text backward, so it could read as something else than it says.
            '\u{202d}' | '\u{202e}' => {}
            c => safe.push(c),
        }
    }
    safe
}

/// The sites that a link leads to.
struct Target {
    sites: HashSet<String>,
    /// With what comes after each dot in them.
    parents: HashSet<String>,
}

impl Target {
    fn of(address: &Url) -> Target {
        let sites: HashSet<String> = match address.scheme() {
            "mailto" => {
                let more = address
                    .query_pairs()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("to"));
                let people = more.map(|(_, to)| to.into_owned()).chain([percent(address.path())]);
                people
                    .flat_map(|people| {
                        let sites = people.split(',').filter_map(|to| Some(bare(to.rsplit_once('@')?.1)));
                        sites.filter(|site| site.len() <= LONGEST_NAME).collect::<Vec<_>>()
                    })
                    .collect()
            }
            _ => address.host_str().map(bare).into_iter().collect(),
        };
        let parents = sites
            .iter()
            .flat_map(|site| with_parents(site))
            .map(String::from)
            .collect();
        Target { sites, parents }
    }

    /// The first site in a word that is another one. `example.com` is the same as `shop.example.com`, in both directions.
    fn other(&self, word: &str) -> Option<String> {
        sites_in(word).into_iter().find(|named| {
            let site = bare(named);
            !self.parents.contains(&site) && !with_parents(&site).any(|parent| self.sites.contains(parent))
        })
    }
}

fn bare(host: &str) -> String {
    let host = host.trim_end_matches('.').to_lowercase();
    let short = host.strip_prefix("www.").filter(|short| short.contains('.'));
    short.map(String::from).unwrap_or(host)
}

fn ordinary_dot(c: char) -> char {
    if DOTS.contains(c) {
        '.'
    } else {
        c
    }
}

/// The site that the text of a link names, if the address leads to another one.
fn other_site(to: &Target, said: &Said, tried: &mut usize) -> Option<String> {
    // Without what nobody sees, and with an ordinary dot for each character that looks like one.
    let plain = |text: &str| {
        let text: String = text.chars().filter(|c| !joiner(*c)).map(ordinary_dot).collect();
        tidy(Some(&text), usize::MAX)
    };
    // `tidy` takes away the spaces at the ends, and they separate words.
    let space = |at: Option<char>| if at.is_some_and(char::is_whitespace) { " " } else { "" };
    let mut pieces: Vec<Piece> = vec![];
    let mut was_apart = false;
    for Piece { text, can_hide, apart } in &said.pieces {
        was_apart |= apart;
        let (first, last) = (space(text.chars().next()), space(text.chars().last()));
        let text = format!("{first}{}{last}", plain(text));
        if !text.is_empty() {
            pieces.push(Piece {
                text,
                can_hide: *can_hide,
                apart: mem::take(&mut was_apart),
            });
        }
    }
    plain(&said.spaced)
        .split(between_words)
        .find_map(|word| to.other(word))
        .or_else(|| join_pieces(&pieces, to, tried))
}

fn between_words(c: char) -> bool {
    c.is_whitespace() || "<>()[]{}\"'\u{201c}\u{201d}\u{2018}\u{2019},;|".contains(c)
}

/// The other site that the pieces name, if a style hides some of them.
fn join_pieces(pieces: &[Piece], to: &Target, tried: &mut usize) -> Option<String> {
    let has_dot = |word: &str| word.trim_matches('.').contains('.');
    // Nobody writes a link like this. What it shows is not known, so the person decides.
    let unknown = || {
        let all: String = could_name(pieces).then(|| pieces.iter().map(|piece| &*piece.text).collect())?;
        let word = all.split(between_words).find(|word| has_dot(word))?;
        Some(word.chars().take(100).collect())
    };
    // Whether a word can start with this piece: the one before it can be hidden, or its last word has ended.
    let mut can_start = true;
    for (start, piece) in pieces.iter().enumerate() {
        let last = piece.text.rsplit(between_words).next().unwrap_or("");
        let starts_a_word = can_start || last.len() < piece.text.len();
        can_start = piece.can_hide || last.is_empty();
        if last.is_empty() || !starts_a_word {
            continue;
        }
        let mut ways = vec![(
            start + 1,
            last[last.ceil_char_boundary(last.len().saturating_sub(LONGEST_NAME))..].to_string(),
            false,
        )];
        while let Some((next, word, apart)) = ways.pop() {
            *tried += 1;
            if *tried > MOST_JOINS {
                return unknown();
            }
            // Where the word ends, if this piece does not go on.
            let ended = match pieces.get(next) {
                None => word,
                Some(piece) => {
                    let first = piece.text.split(between_words).next().unwrap_or("");
                    let short = &first[..first.floor_char_boundary(LONGEST_NAME)];
                    let whole = short.len() == piece.text.len() && word.len() <= LONGEST_NAME;
                    let apart = apart || piece.apart;
                    if next > start + MOST_PIECES {
                        // The rest of the word can hold anything.
                        if whole {
                            return unknown();
                        }
                        word
                    } else {
                        if piece.can_hide {
                            ways.push((next + 1, word.clone(), apart));
                        }
                        if apart && new_sentence(&word, first) {
                            word
                        } else {
                            let word = word + short;
                            if whole {
                                ways.push((next + 1, word, apart));
                                continue;
                            }
                            word
                        }
                    }
                }
            };
            if let Some(site) = Some(ended)
                .filter(|word| has_dot(word))
                .and_then(|word| to.other(&word))
            {
                return Some(site);
            }
        }
    }
    None
}

/// `Meet Anna.` and `In stores now`, and not `Bank.` and `Com`.
fn new_sentence(before: &str, next: &str) -> bool {
    let word = next
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or("")
        .to_lowercase();
    before.ends_with('.')
        && next.starts_with(char::is_uppercase)
        && !["com", "net", "org", "edu", "gov"].contains(&&*word)
}

/// Whether the pieces of a word can make the end of a site after a dot, if any of them can be hidden.
fn could_name(pieces: &[Piece]) -> bool {
    /// More work than this is an attack.
    const MOST_STEPS: usize = 200_000;
    // Each start of an end that the pieces so far can say.
    let mut starts: HashSet<String> = HashSet::new();
    let mut steps = 0;
    for piece in pieces {
        for (number, word) in piece.text.split(between_words).enumerate() {
            if number > 0 {
                starts.clear();
            }
            if word.is_empty() {
                continue;
            }
            steps += starts.len() + 1;
            if steps > MOST_STEPS {
                return true;
            }
            let word = word.to_lowercase();
            let letters = word.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
            let mut next = if piece.can_hide { starts.clone() } else { HashSet::new() };
            for start in &starts {
                let end = format!("{start}{letters}");
                if !letters.is_empty() && is_an_end(&end) {
                    return true;
                }
                if letters.len() == word.len() && ENDS.iter().any(|known| known.starts_with(&end)) {
                    next.insert(end);
                }
            }
            if let Some((before, end)) = word.rsplit_once('.') {
                if !before.contains(char::is_alphanumeric) && is_an_end(end) {
                    return true;
                }
                if ENDS.iter().any(|known| known.starts_with(end)) {
                    next.insert(end.to_string());
                }
            }
            starts = next;
        }
    }
    false
}

static ENDS: LazyLock<Vec<&str>> = LazyLock::new(|| {
    let countries = COUNTRIES.split_ascii_whitespace();
    SITES.iter().copied().chain(countries).collect()
});

fn is_an_end(end: &str) -> bool {
    ENDS.contains(&end)
}

/// `a.b.c`, `b.c`, and `c`.
fn with_parents(site: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(site), |site| Some(site.split_once('.')?.1))
}

/// `example.com` in `https://example.com/a`, `example.com`, `Website:example.com`, and `ana@example.com`.
fn sites_in(word: &str) -> Vec<String> {
    let mut found = vec![];
    // Browsers read a backslash as a slash.
    let word = word.replace('\\', "/");
    let signs = ['/', '?', '#'];
    let mut scheme = false;
    for piece in word.split(':') {
        let (slashes, rest) = match piece.split_once("//") {
            Some((_, rest)) => (true, rest),
            None => (false, piece),
        };
        // Browsers accept any number of slashes here, also none.
        let whole = slashes || scheme;
        let rest = rest.trim_start_matches(signs);
        let host = rest.split(signs).next().unwrap_or("");
        let lower = piece.to_ascii_lowercase();
        scheme = lower.ends_with("http") || lower.ends_with("https");
        // What stands before the next piece, and whether it is the name in a mail address.
        let mut person = false;
        let parts = host.split_inclusive(|c| !in_a_name(c));
        let count = parts.clone().count();
        for (number, part) in parts.enumerate() {
            let name = part.trim_end_matches(|c| !in_a_name(c));
            let before = person;
            person = part.ends_with('@') && !name.is_empty() && number + 1 < count;
            if !person || whole {
                found.extend(site(name, whole || before));
            }
        }
        // What follows is the path of the address.
        if rest.contains(signs) {
            break;
        }
    }
    found
}

/// Whether the name of a site can hold it. Letters of other languages can be in one, and signs cannot.
fn in_a_name(c: char) -> bool {
    match c {
        '-' | '.' | '_' => true,
        '\u{80}'..='\u{bf}' | '\u{2000}'..='\u{2bff}' | '\u{3000}'..='\u{303f}' => false,
        c => c.is_alphanumeric() || !c.is_ascii(),
    }
}

/// The site that a name says. `sure` when what is around it says that it is a site.
fn site(name: &str, sure: bool) -> Option<String> {
    let name = name.trim_matches(|c: char| !c.is_alphanumeric());
    let written = name.rsplit_once('.')?.1;
    let sure = sure || name.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("www."));
    let host = Url::parse(&format!("https://{name}")).ok()?.host_str()?.to_string();
    let last = host.rsplit_once('.')?.1;
    if sure {
        let is_name = last.len() > 1 && last.starts_with(|c: char| c.is_ascii_alphabetic());
        return (is_name || last.parse::<u8>().is_ok()).then_some(host);
    }
    // `soon.It` is the end of a sentence, and `Bank.De` is not.
    let sentence = name.starts_with(char::is_lowercase)
        && written.starts_with(char::is_uppercase)
        && written.ends_with(char::is_lowercase);
    let known = last.starts_with("xn--") || (is_an_end(last) && !sentence);
    (known && !NO_SITES.contains(&&*host)).then_some(host)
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
    let inside = &tokens[start.0..=start.1];
    // All of it is the quote.
    let yahoo = matches!(&inside[0], Token::TagToken(tag) if attribute(tag, "class").is_some_and(|class| class.contains("yahoo_quoted")));
    let words = |token: &Token| match token {
        Token::CharacterTokens(text) => Some(tidy(Some(text), 200)).filter(|text| !text.is_empty()),
        _ => None,
    };
    // Gmail puts answers in the same box as the quotes: between them, and between the line that says who wrote and the quote.
    let (mut deep, mut closed, mut last) = (0, false, None);
    for token in inside.iter().filter(|_| !yahoo) {
        match token {
            Token::TagToken(tag) if &*tag.name == "blockquote" => match tag.kind {
                TagKind::StartTag => {
                    let who_wrote = |line: &String| line.ends_with([':', '\u{ff1a}']);
                    if deep == 0 && !closed && !last.as_ref().is_none_or(who_wrote) {
                        return None;
                    }
                    deep += 1;
                }
                TagKind::EndTag => (deep, closed) = (deep - 1, true),
            },
            token if closed && deep == 0 && !blank(token) => return None,
            token => last = words(token).or(last),
        }
    }
    // A forwarded message is what the sender wants to show. It starts with who sent it, when, and to whom, each with a name in front.
    // What comes after another quote starts belongs to an older message.
    let is_box = |token: &Token| matches!(token, Token::TagToken(tag) if &*tag.name == "blockquote" && tag.kind == TagKind::StartTag);
    let head = inside[1..].iter().position(is_box);
    let first: Vec<String> = inside[1..]
        .iter()
        .take(head.unwrap_or(usize::MAX))
        .filter_map(words)
        .take(20)
        .collect();
    let named = first
        .iter()
        .filter(|line| line.len() < 40 && line.ends_with([':', '\u{ff1a}']))
        .count();
    let before = tokens[..start.0]
        .iter()
        .rev()
        .find_map(words)
        .unwrap_or_default()
        .to_lowercase();
    // The line that says who wrote stands just before the quote. Yahoo has no quote after it, and it is more than a name such as "From:".
    let line = if yahoo { first.first() } else { head.and(first.last()) };
    let answered = line.is_some_and(|line| line.ends_with([':', '\u{ff1a}']) && (!yahoo || line.contains(' ')));
    let forwarded = (!answered && (named >= 3 || first.first().is_some_and(|line| line.starts_with("-----"))))
        || [&before, &first.first().cloned().unwrap_or_default().to_lowercase()]
            .iter()
            .any(|line| line.starts_with("begin forwarded message"));
    (!forwarded).then_some(start)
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
    copy(&mut Parser::new(css), &mut out, find, &Inside::default());
    closed(&out)
}

/// Nothing in it can end the `style` element or attribute. Nothing is taken out here, because that could join what is around it.
fn closed(css: &str) -> String {
    css.replace("</", "< /").replace("<!", "< !")
}

/// The only value that a property may have, because any other one would hide the message, squeeze it, or show it for a dark window.
fn only(property: &str) -> Option<&'static str> {
    Some(match property {
        "color-scheme" => "light",
        "contain" | "container" => "none",
        "container-type" => "normal",
        "content-visibility" => "visible",
        "writing-mode" | "-webkit-writing-mode" | "-epub-writing-mode" => "horizontal-tb",
        _ => return None,
    })
}

/// The values that a property may have, and the first of them for any other.
fn some(property: &str) -> Option<&'static [&'static str]> {
    match property {
        // So that nothing lies on top of other text, or outside the message.
        "position" => Some(&["static", "relative"]),
        // The others show text backward, so it could read as something else than it says.
        "unicode-bidi" => Some(&["isolate", "normal", "embed", "plaintext"]),
        _ => None,
    }
}

/// Where a piece of CSS is.
#[derive(Clone, Default)]
struct Inside {
    depth: usize,
    /// The property whose value this is, in small letters.
    property: String,
    /// In the condition of `@media`.
    media: bool,
}

/// Stands where something was left out, so that what is before it and after it are not read as one word.
const GAP: &str = "/**/";

fn copy(css: &mut Parser, out: &mut String, find: &dyn Fn(&str) -> Option<String>, inside: &Inside) {
    let Inside { depth, media, .. } = *inside;
    let mut property = inside.property.clone();
    // A word that is a property if a colon follows.
    let mut word = String::new();
    let mut condition = media;
    loop {
        let start = css.position();
        let Ok(token) = css.next_including_whitespace_and_comments().cloned() else {
            return;
        };
        let picture = |address: &str| find(address).map_or("none".to_string(), |url| format!("url(\"{url}\")"));
        let mut before = match &token {
            Css::WhiteSpace(_) => String::new(),
            _ => mem::take(&mut word),
        };
        let close = match &token {
            Css::Comment(_)
            | Css::CDO
            | Css::CDC
            | Css::BadUrl(_)
            | Css::BadString(_)
            | Css::CloseCurlyBracket
            | Css::CloseParenthesis
            | Css::CloseSquareBracket => {
                // The browser reads on as if nothing was there.
                word = mem::take(&mut before);
                out.push_str(GAP);
                continue;
            }
            Css::AtKeyword(name)
                if [
                    "import",
                    "charset",
                    "namespace",
                    "font-face",
                    "function",
                    "counter-style",
                    "property",
                ]
                .iter()
                .any(|bad| name.eq_ignore_ascii_case(bad)) =>
            {
                // Up to the semicolon or the end of the block.
                while let Ok(token) = css.next() {
                    if matches!(token, Css::Semicolon | Css::CurlyBracketBlock) {
                        break;
                    }
                }
                word = before;
                out.push_str(GAP);
                continue;
            }
            Css::AtKeyword(name) => {
                condition = name.eq_ignore_ascii_case("media");
                let _ = token.to_css(out);
                continue;
            }
            Css::Semicolon => {
                property.clear();
                condition = false;
                out.push(';');
                continue;
            }
            Css::Colon => {
                if property.is_empty() {
                    property = before;
                }
                out.push(':');
                continue;
            }
            // The frame is as tall as the message, so its own height cannot decide how the message looks. The screen can.
            // And it is always light, because the sender chose the other colors for white.
            Css::Ident(name)
                if media
                    && ["orientation", "prefers-color-scheme"]
                        .iter()
                        .any(|one| name.eq_ignore_ascii_case(one)) =>
            {
                let mut never = false;
                while let Ok(token) = css.next() {
                    never |= matches!(token, Css::Ident(value) if ["portrait", "dark"].iter().any(|one| value.eq_ignore_ascii_case(one)));
                }
                out.push_str(if never { "max-width:0" } else { "min-width:0" });
                return;
            }
            Css::Ident(name) if media => {
                let name = name.to_ascii_lowercase();
                let (side, feature) = ["min-", "max-"]
                    .iter()
                    .find_map(|side| Some((*side, name.strip_prefix(side)?)))
                    .unwrap_or(("", &name));
                if ["height", "aspect-ratio"].contains(&feature) {
                    let _ = write!(out, "{side}device-{feature}");
                } else {
                    let _ = token.to_css(out);
                }
                continue;
            }
            Css::Ident(name) if some(&property).is_some() => {
                let values = some(&property).unwrap_or_default();
                let fine = values.iter().chain(&["important"]);
                match fine.into_iter().any(|value| name.eq_ignore_ascii_case(value)) {
                    true => drop(token.to_css(out)),
                    false => out.push_str(values[0]),
                }
                continue;
            }
            Css::Ident(name) if only(&property).is_some() && !name.eq_ignore_ascii_case("important") => {
                out.push_str(only(&property).unwrap_or_default());
                continue;
            }
            Css::Ident(name) => {
                word = name.to_ascii_lowercase();
                let _ = token.to_css(out);
                continue;
            }
            // Text that only the style shows could name another site in a link.
            Css::QuotedString(text) if is_shown(&property) && text.contains(char::is_alphanumeric) => {
                out.push_str("\"\"");
                continue;
            }
            Css::QuotedString(_) => {
                // Nothing in a text can be read as the start or the end of something else.
                out.push_str(&token.to_css_string().replace('<', "\\3c ").replace('*', "\\2a "));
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
                if let Some(value) = only(&property).or(some(&property).map(|values| values[0])) {
                    out.push_str(value);
                    continue;
                }
                // Counters can count in letters, and letters can name a site.
                if is_shown(&property) && ["counter", "counters"].contains(&name.as_str()) {
                    let mut words = vec![];
                    let _ = css.parse_nested_block(|css| {
                        while let Ok(token) = css.next() {
                            if matches!(token, Css::Ident(_)) {
                                words.push(token.to_css_string());
                            }
                        }
                        Ok::<_, ParseError<()>>(())
                    });
                    match &words[..] {
                        [count] => drop(write!(out, "counter({count})")),
                        [count, way] if way.starts_with("decimal") => drop(write!(out, "counter({count},{way})")),
                        _ => out.push_str("\"\""),
                    }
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
                    // It can ask what the conditions above no longer say.
                    "if",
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
            Css::CurlyBracketBlock => {
                property.clear();
                condition = false;
                '}'
            }
            Css::Delim('<') => {
                // What comes next could make it the start of a tag.
                let next = css.try_parse(|css| match css.next_including_whitespace_and_comments() {
                    Ok(Css::Delim('=')) => Ok("<="),
                    Ok(Css::WhiteSpace(_)) => Ok("< "),
                    _ => Err(()),
                });
                out.push_str(next.unwrap_or("< "));
                continue;
            }
            _ => {
                // Written again, so that an unfinished text or escape at the end cannot swallow what follows.
                let _ = token.to_css(out);
                continue;
            }
        };
        out.push_str(css.slice_from(start));
        if depth < DEEPEST {
            let inside = Inside {
                depth: depth + 1,
                property: property.clone(),
                media: condition,
            };
            let _ = css.parse_nested_block(|css| {
                copy(css, out, find, &inside);
                Ok::<_, ParseError<()>>(())
            });
        }
        out.push(close);
    }
}

/// Whether text in the value of this property can show in the message.
fn is_shown(property: &str) -> bool {
    let property = ["-webkit-", "-moz-", "-ms-"]
        .iter()
        .find_map(|maker| property.strip_prefix(maker))
        .unwrap_or(property);
    property.starts_with("--")
        || property.contains("text-emphasis")
        || [
            "content",
            "quotes",
            "list-style",
            "list-style-type",
            "text-overflow",
            "hyphenate-character",
        ]
        .contains(&property)
}

/// Whether a length depends on how tall the window is. One percent of an ordinary window is 8 pixels.
fn of_the_window(unit: &str) -> bool {
    let unit = unit.to_ascii_lowercase();
    let unit = unit.strip_prefix(['s', 'l', 'd']).unwrap_or(&unit);
    ["vh", "vb", "vi", "vmin", "vmax", "cqh", "cqb", "cqi", "cqmin", "cqmax"].contains(&unit)
}

/// Plain text as HTML, with its links and its quotes. Clean the result like any other HTML.
pub fn text_to_html(text: &str) -> String {
    let mut html = String::from("<div class=\"heron-text\">");
    let (mut depth, mut run) = (0, 0);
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
            // A long text without any tag takes long to clean.
            run += word.len();
            if run > PIECE {
                html.push_str("<wbr>");
                run = word.len();
            }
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
            &[html],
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
    fn a_style_reads_the_same_when_it_is_cleaned_again() {
        for css in [
            "</**/* \"*/ {} #x{position:fixed;top:0} #x::after{content:'bank.com'} /*\"{}",
            "<!---* \"*/ {} #x{position:fixed} /*\"{}",
            "a:<;b:</**/* \"*/;position:fixed;color:red;c:/*\"",
            "@media (width <= 600px) and (300px<width) { a { color: red } }",
            "a { b: '/*' } c { position: fixed } d { b: '*/' }",
        ] {
            let once = clean_css(css, &|_| None);
            assert_eq!(clean_css(&once, &|_| None), once, "{css}");
        }
        let media = clean_css(
            "@media (width <= 600px) and (300px < width) { a { color: red } }",
            &|_| None,
        );
        assert_eq!(
            media,
            "@media (width <= 600px) and (300px < width) { a { color: red } }"
        );
        for html in [
            "<style></**/* \"*/ {} #x{position:fixed} /*\"{}</style>",
            "<p style='a:</**/* \"*/;position:fixed;b:/*\"'>x</p>",
            "<style>p{unicode-bidi:bidi-override;direction:rtl}</style>",
            "<style>p{unicode-bidi:var(--x)}</style>",
            "<style>p{-epub-writing-mode:vertical-rl}</style>",
            "<style>@function --f(){result:'bank.com'} a::after{content:--f()}</style>",
        ] {
            let result = cleaned(html);
            let all = result.css + &result.html;
            for bad in ["*/;position", "override", "var(", "vertical", "bank.com"] {
                assert!(!all.contains(bad), "{html}: {all}");
            }
            // A text may hold the start of a comment only in another form.
            assert!(!all.replace(GAP, "").contains("/*"), "{html}: {all}");
        }
    }

    #[test]
    fn a_tag_without_an_end_hides_nothing() {
        assert!(!shows_nothing("<p><embed src=a></p><p>Hello</p>"));
        let deep = "<div>".repeat(600);
        assert!(cleaned(&format!("{deep}<embed src=a><p>Hello")).html.contains("Hello"));
        let words: String = (0..600).map(|n| format!(" w{n}")).collect();
        let result = cleaned(&format!("<h1>Hi</h1><!-- note: x <b{words} --><p>Text</p>"));
        assert_eq!(result.html, "<h1>Hi</h1><p>Text</p>");
        // Browsers do not show this at all.
        assert_eq!(
            cleaned("<ruby>a<rp>(</rp><rt>b</rt></ruby>").html,
            "<ruby>a<rt>b</rt></ruby>"
        );
    }

    #[test]
    fn cleaning_never_takes_long() {
        let many = |start: &str, repeat: &str, count: usize, end: &str| format!("{start}{}{end}", repeat.repeat(count));
        let link = "<a href=https://bad.example/>";
        let letters = "a".repeat(1_000_000);
        for (name, html) in [
            ("items across boxes", many("", "<li><center>", 20_000, "")),
            ("terms across boxes", many("", "<dd><center>x", 20_000, "")),
            ("two kinds of items", many("", "<li><dt><span>", 20_000, "")),
            ("a list in each paragraph", many("", "<p><ul>", 20_000, "")),
            ("choices with boxes", many("", "<option><ul>", 20_000, "")),
            ("cells outside a table", many("", "<li><td><dir>", 20_000, "")),
            ("ends that do not reach", many("", "<div><table><td></div>", 20_000, "")),
            ("columns in a drawing", many("<svg>", "<col></a>", 20_000, "")),
            ("paragraphs across a marquee", many("", "<p><marquee>", 20_000, "")),
            (
                "a long name again and again",
                many(&format!("<p><b title='{}'>x", "A".repeat(100_000)), "<p>x", 2000, ""),
            ),
            (
                "a long word",
                many(&format!("<style>a{{}}</style>{link}{letters}"), "<b>b</b>", 40, "</a>"),
            ),
            (
                "many pieces",
                many(&format!("<style>a{{}}</style>{link}"), "<b>x</b>", 40_000, "</a>"),
            ),
            (
                "many pieces with dots",
                many(&format!("<style>a{{}}</style>{link}"), "<b>x.c</b>", 40_000, "</a>"),
            ),
            (
                "many links",
                many(
                    "<style>a{}</style>",
                    &format!("{link}{}<b>zz</b></a> ", "<b>b.</b>".repeat(9)),
                    2_000,
                    "",
                ),
            ),
            ("links without a space", many("", &format!("{link}b.</a>"), 20_000, "")),
        ] {
            let start = std::time::Instant::now();
            let result = cleaned(&html);
            // Slow, because this is not the finished app. It takes a tenth of this there.
            assert!(start.elapsed().as_secs() < 25, "{name}: {:?}", start.elapsed());
            assert!(result.html.len() < 60_000_000, "{name}: {}", result.html.len());
        }
        // A cell ends what is open in it.
        let rows = "<tr><td><font face=arial>Name</td><td><font face=arial>12</td></tr>".repeat(2000);
        assert!(cleaned(&format!("<h1>Report</h1><table>{rows}</table>"))
            .html
            .starts_with("<h1>"));
    }

    #[test]
    fn links_that_touch_are_read_as_one() {
        let names = |html: &str| {
            cleaned(html)
                .links
                .into_iter()
                .map(|link| link.names)
                .collect::<Vec<_>>()
        };
        let bank = || Some("bank.com".to_string());
        let link = |text: &str| format!("<a href=https://bad.example/>{text}</a>");
        assert_eq!(names(&(link("bank") + &link(".com/login"))), [bank(), bank()]);
        assert_eq!(
            names(&format!("https://www.bank{}", link(".com/login"))),
            [Some("www.bank.com".into())]
        );
        assert_eq!(names(&format!("{}.com now", link("bank"))), [bank()]);
        // What stands beside the link says it alone, or a space or a line is between them.
        for html in [
            format!("bank.com:{}", link("details")),
            format!("bank.com/{}", link("details")),
            format!("{} .com", link("bank")),
            format!("<p>{}</p><p>.com</p>", link("bank")),
            format!("See {}.", link("the page")),
            "<a href=https://bank.com/a>bank</a>.com".into(),
        ] {
            assert_eq!(names(&html), [None], "{html}");
        }
    }

    #[test]
    fn a_name_that_is_written_another_way_is_noticed() {
        let names = |text: &str| {
            let html = format!("<a href=https://bad.example/>{text}</a>");
            cleaned(&html).links[0].names.clone()
        };
        for text in [
            r"https:\\bank.com",
            "https:/bank.com/login",
            "https:////bank.com",
            "bank.com@",
            "<table><tr><td>bank</td><td>.com</td></tr></table>",
        ] {
            assert_eq!(names(text).as_deref(), Some("bank.com"), "{text}");
        }
        assert_eq!(names("paypal.shop").as_deref(), Some("paypal.shop"));
        // Text that would be drawn from right to left, and numbers that a list adds, are not kept.
        for text in ["<bdo dir=rtl>moc.knab</bdo>", "\u{202e}moc.knab\u{202c}"] {
            let html = cleaned(&format!("<a href=https://bad.example/>{text}</a>")).html;
            assert!(!html.contains("bdo") && !html.contains('\u{202e}'), "{html}");
        }
        let html = cleaned("<a href=https://bad.example/><ol start=24><li value=7>x</li></ol></a>").html;
        assert!(!html.contains("24") && !html.contains('7'), "{html}");
        // An address that is only `www.` and an ending has no other name.
        assert_eq!(cleaned("<a href=https://www.com/>www.com</a>").links[0].names, None);
    }

    #[test]
    fn ordinary_cards_do_not_ask() {
        let table = |cells: &str| {
            cells
                .split(' ')
                .map(|cell| format!("<td>{cell}</td>"))
                .collect::<String>()
        };
        for text in [
            "<h3>Meet Anna.</h3><p>In this issue we talk</p>",
            "<h3>Black Friday.</h3><p>It is here</p>",
            "Hello Sam.<br>My name is Jo",
            "<p>SALE ENDS SOON.</p><p>IN STORES</p>",
            "<div>Your order from J.Crew.</div><div>Is on its way</div>",
            "<img src=cid:x alt='Meet Sam.'>In stores now",
            &table("Size M Color Blue Qty 2 Price $19.99 Total $39.98 Status Shipped ETA Friday"),
            &table("BOARDING 10:20 GATE B12 SEAT 14A FROM LHR TO JFK FLIGHT BA117 CLASS Economy FARE $450.00"),
            "ASP.NET Core 9",
            "Bump socket.io from 4.7.1 to 4.7.2",
        ] {
            let html = format!("<style>.b{{color:red}}</style><a href=https://click.shop.example/x>{text}</a>");
            assert_eq!(cleaned(&html).links[0].names, None, "{html}");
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
    fn every_tag_and_attribute_of_old_mail_stays() {
        for html in [
            "<div align=\"center\" aria-hidden=\"true\" aria-label=\"a\" class=\"a\" dir=\"rtl\" id=\"a\" lang=\"ar\" role=\"presentation\" style=\"color:red\" title=\"a\">x</div>",
            "<table bgcolor=\"#eee\" border=\"0\" cellpadding=\"1\" cellspacing=\"2\" height=\"9\" width=\"9\"><caption>x</caption><colgroup span=\"1\"><col span=\"2\" width=\"9\"></colgroup><thead><tr valign=\"top\"><th colspan=\"2\" nowrap=\"\">x</th></tr></thead><tbody><tr bgcolor=\"#eee\"><td rowspan=\"2\" valign=\"middle\">x</td></tr></tbody><tfoot><tr><td>x</td></tr></tfoot></table>",
            "<center><font color=\"red\" face=\"Arial\" size=\"2\">x</font></center>",
            "<ol start=\"3\" type=\"a\"><li value=\"4\">x</li></ol><ul><li>x</li></ul><dl><dt>x</dt><dd>x</dd></dl>",
            "<img alt=\"a\" border=\"0\" height=\"1\" hspace=\"2\" vspace=\"3\" width=\"4\" align=\"left\">",
            "<p>a<br>b<wbr>c</p><hr><h1>x</h1><h2>x</h2><h3>x</h3><h4>x</h4><h5>x</h5><h6>x</h6><pre>x</pre><blockquote>x</blockquote><address>x</address>",
            "<b>x</b><i>x</i><u>x</u><s>x</s><strike>x</strike><big>x</big><small>x</small><tt>x</tt><sub>x</sub><sup>x</sup><strong>x</strong><em>x</em><code>x</code><span>x</span>",
            "<article>x</article><section>x</section><header>x</header><footer>x</footer><main>x</main><nav>x</nav><aside>x</aside><figure>x<figcaption>x</figcaption></figure>",
        ] {
            assert_eq!(cleaned(html).html, html);
        }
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
            &[html],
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
                &["<p>Hi</p>"],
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
            "<b>example</b>.com",
            "shop.<b>ex</b>ample.com",
            "<b style='color:red'>Shop</b> at <b style='color:red'>example.com</b> today",
            "https://www.example.com/path",
            "Visit EXAMPLE.com.",
            "shop.example.com",
            "report.pdf",
            "e.g. this",
            "version 1.2.3",
            "10.30",
            "Sam &lt;sam@example.com&gt;",
            "Sale ends soon.<br>Shop now",
            "<div>Shop</div><div>example.com</div>",
            "https://example.com/a:bank.example.net",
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
            "Website:bank.example.net",
            "https://https://bank.example.net",
            "https://bank.example.net:443/a",
            "ban&zwnj;k.example.net",
            "bank&#x2024;example&#x2024;net",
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
        // In a table, a link can hold another. The text after it belongs to the outer one.
        let nested = cleaned("<a href=https://bad.example/><table><tr><td><a href=https://ok.example/>x</a> bank.example.net</td></tr></table></a><a href=https://ok.example/>y</a>");
        assert_eq!(nested.html.matches("<a ").count(), 2);
        assert_eq!(
            nested
                .links
                .iter()
                .map(|link| link.names.as_deref())
                .collect::<Vec<_>>(),
            [Some("bank.example.net"), None]
        );
        // Text that only the style shows.
        for css in [
            "a::before{content:'bank.example.net'}",
            "a{--x:'bank.example.net'}",
            "a{list-style:inside 'bank.example.net'}",
            "@counter-style x{symbols:'bank.example.net'}",
            "a{content:counter(b, 'bank.example.net')}",
        ] {
            assert!(!cleaned(&format!("<style>{css}</style>")).css.contains("bank"), "{css}");
        }
        assert_eq!(
            cleaned("<style>a:hover[title='x y']{font-family:'Open Sans';content:'•'}</style>").css,
            "a:hover[title=\"x y\"]{font-family:\"Open Sans\";content:\"•\"}"
        );
        for address in [
            "mailto:ana@example.com",
            "mailto:ana%40example.com",
            "mailto:?to=ana@example.com",
        ] {
            assert_eq!(names(address, "ana@example.com"), None, "{address}");
        }
        assert_eq!(
            names("mailto:ana@bad.example.net", "ana@example.com").as_deref(),
            Some("example.com")
        );
    }

    #[test]
    fn a_message_stays_in_its_place_and_cannot_grow_with_its_frame() {
        let result = cleaned("<style>.fixed, .a { position : FIXED; height: 100vh; margin: -1.5dvh 2vw } @media print { b { position:/**/sticky!important } }</style><p style='position:absolute;top:0;min-height:50svh'>x</p><p style='position:relative'>x</p>");
        assert_eq!(result.css, ".fixed, .a { position : static; height: 800px; margin: -12px 2vw } @media print { b { position:/**/static!important } }");
        assert_eq!(
            result.html,
            "<p style=\"position:static;top:0;min-height:400px\">x</p><p style=\"position:relative\">x</p>"
        );
    }

    #[test]
    fn what_is_left_out_does_not_join_what_is_around_it() {
        let css = |css: &str| cleaned(&format!("<style>{css}</style>"));
        for from in [
            "a{b:u/**/rl(//bad.example)} @im/**/port '//bad.example';",
            "a{b:u<!--rl(//bad.example)}",
            "a{b:u-->rl(//bad.example)}",
            "a{b:u@import x;rl(//bad.example)}",
            "a{b:u)rl(//bad.example)}",
            "a{position:fix/**/ed}",
            "a{b:/@import x;*c*/}",
        ] {
            let once = css(from).css;
            let again = css(&once);
            assert_eq!((&again.css, again.pictures.len()), (&once, 0), "{from}");
            assert!(
                !once.contains("url(") && !once.contains("@import") && !once.contains("fixed"),
                "{once}"
            );
        }
    }

    #[test]
    fn nothing_depends_on_the_height_of_the_frame() {
        let css = |css: &str| cleaned(&format!("<style>{css}</style>")).css;
        for (from, to) in [
            (
                "@media (max-height:500px) and (min-width:9px){a{b:c}}",
                "@media (max-device-height:500px) and (min-width:9px){a{b:c}}",
            ),
            (
                "@media (4px < height) and (MIN-ASPECT-RATIO:1/1){}",
                "@media (4px < device-height) and (min-device-aspect-ratio:1/1){}",
            ),
            (
                "@media not ((orientation : landscape)){}",
                "@media not ((min-width:0)){}",
            ),
            (
                "@media (orientation:portrait){} a{height:1px}",
                "@media (max-width:0){} a{height:1px}",
            ),
            ("a{height:101cqh;width:10cqmin}", "a{height:808px;width:80px}"),
            (
                "a{position:var(--x,fixed)} b{position:-webkit-sticky}",
                "a{position:static} b{position:static}",
            ),
        ] {
            assert_eq!(css(from), to);
        }
    }

    #[test]
    fn old_and_split_styles_apply_as_they_did() {
        let result = cleaned("<style media='only screen and (max-width:480px)'>.c{d:e}</style><style>a{b:c</style><style media=print>f{g:h}</style><style media='x}y{'>i{}</style><body bgcolor=000 text='#ffffff'>x");
        assert_eq!(
            result.css,
            "@media only screen and (max-width:480px){.c{d:e}}\na{b:c}\n@media print{f{g:h}}"
        );
        assert_eq!(result.body, "background-color:#000;color:#ffffff;");
    }

    #[test]
    fn the_same_picture_has_one_number() {
        let result = cleaned("<img src=cid:ab@x><img src=cid:%61b@x><img src=cid:a%62%40x><img src=https://example.com/a><img src=//EXAMPLE.com/a>");
        assert_eq!(result.pictures.len(), 2);
    }

    #[test]
    fn long_plain_text_keeps_its_lines_and_links() {
        let text = "{\"name\": \"value\", \"other\": \"thing\"},\n".repeat(9000) + "https://example.com/";
        let result = cleaned(&text_to_html(&text));
        assert!(result.html.starts_with("<div class=\"heron-text\">") && result.html.matches('\n').count() >= 9000);
        assert_eq!(result.links.len(), 1);
        let endless = cleaned(&text_to_html(&"\"".repeat(1_200_000)));
        assert!(endless.html.ends_with("too long to show.</p>"));
    }

    #[test]
    fn quoted_text_at_the_end_is_folded() {
        let fold = "<details class=\"heron-quoted\"><summary>Quoted text</summary>";
        let quote = "<blockquote type=\"cite\">Old</blockquote>";
        assert_eq!(
            cleaned(&format!("<p>New</p>{quote}<br>")).html,
            format!("<p>New</p>{fold}{quote}</details><br>")
        );
        for class in [
            "gmail_quote",
            "gmail_quote_container",
            "yahoo_quoted",
            "protonmail_quote",
            "moz-cite-prefix",
        ] {
            let html = cleaned(&format!("New<div class=\"x {class}\">Old</div>")).html;
            assert!(html.contains("heron-quoted"), "{class}: {html}");
        }
        let gmail = "<div><div class=\"gmail_quote\"><div>On Monday, Ana wrote:</div><blockquote>Old<br><hr></blockquote></div></div>";
        assert_eq!(
            cleaned(&format!("New{gmail}")).html,
            format!("New<div>{fold}{}</details></div>", &gmail[5..gmail.len() - 6])
        );
        let inline = "Below<div class=\"gmail_quote\"><div>Ana wrote:</div><blockquote>One?</blockquote><div>Yes</div><blockquote>Two?</blockquote></div>";
        assert_eq!(cleaned(inline).html, inline);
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
            format!("<svg>{}{}", "<td>".repeat(100_000), "</x>".repeat(100_000)),
            format!("<svg><title>{}{}", "<div>".repeat(100_000), "</x>".repeat(100_000)),
            format!("<math>{}{}", "<g>".repeat(100_000), "</x>".repeat(100_000)),
            format!("<p title='{}'>x", "&".repeat(1_000_000)),
            "x".repeat(2_000_000),
            "<span><div></span></div>".repeat(100_000),
            "<b><p></b></p>".repeat(100_000),
            format!(
                "<p {}>x",
                (0..200_000).fold(String::new(), |all, n| all + &format!("a{n} "))
            ),
            format!(
                "<p {}>x",
                (0..200_000).fold(String::new(), |all, n| all + &format!("a{n}=\"<\" "))
            ),
            "<a ".repeat(200_000),
            "<a b=\"".repeat(100_000),
            format!(
                "<a href='mailto:{}'>{}</a>",
                "ana@example.com,".repeat(50_000),
                "bank.example.net ".repeat(50_000)
            ),
        ] {
            let one = std::time::Instant::now();
            cleaned(&html);
            let start: String = html.chars().take(30).collect();
            assert!(one.elapsed().as_secs() < 20, "{start}: {:?}", one.elapsed());
        }
        text_to_html(&">".repeat(500_000));
        text_to_html(&"www.".repeat(100_000));
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn style_elements_do_not_join() {
        for html in [
            "<style>a{}<</style><style>/style><img src=x onerror=bad()></style>",
            "<style>a{}<</style><style>!--</style>",
            "<style>@im</style><style>port '//bad.example';</style>",
            "<style>a{b:u</style><style>rl(//bad.example)}</style>",
            "<style>a{}/</style><style>* x</style><style>b{}</style>",
        ] {
            for texts in [
                vec![html.to_string()],
                html.split_inclusive("</style>").map(String::from).collect(),
            ] {
                let css = clean(
                    &texts,
                    Pictures {
                        base: BASE,
                        remote: true,
                    },
                )
                .css;
                for bad in ["</", "<!", "@import", "url("] {
                    assert!(!css.contains(bad), "{html}: {css}");
                }
            }
        }
    }

    #[test]
    fn a_property_is_remembered_past_what_is_left_out() {
        for between in ["<!--", "-->", ")", "]", "/**/", "@import x;", " <!-- ) "] {
            let css = cleaned(&format!(
                "<style>a{{content {between} : 'https://bank.example/login'}}</style>"
            ))
            .css;
            assert!(!css.contains("bank"), "{between}: {css}");
            let css = cleaned(&format!("<style>a{{position {between} : fixed}}</style>")).css;
            assert!(!css.contains("fixed"), "{between}: {css}");
        }
    }

    #[test]
    fn each_text_is_cleaned_alone() {
        let all = |texts: &[&str]| {
            clean(
                texts,
                Pictures {
                    base: BASE,
                    remote: true,
                },
            )
        };
        for first in [
            "One<!--",
            "One<style>",
            "One<title>",
            "One<a href=\"",
            "One<textarea>",
            "One<svg><style>",
        ] {
            let html = all(&[first, "<p>Two</p><a href=https://example.com/>x</a>"]);
            assert!(
                html.html.starts_with("One") && html.html.contains("<hr><p>Two</p>"),
                "{first}: {}",
                html.html
            );
            assert_eq!(html.links.len(), 1, "{first}");
        }
        let two = all(&["<img src=cid:a>", "<img src=cid:b><img src=cid:a>"]);
        assert_eq!(two.pictures.len(), 2);
    }

    /// The app has a test that a browser gives back the same addresses.
    #[test]
    fn addresses_are_written_as_browsers_write_them() {
        let written: Vec<&str> = include_str!("../../../app/src/reading/addresses.txt").lines().collect();
        let mut made = vec![];
        for c in (' '..='~').chain(['\u{e9}', '\u{4e2d}', '\u{1f600}']) {
            let c = match c {
                '&' => "&amp;".to_string(),
                '"' => "&quot;".to_string(),
                c => c.to_string(),
            };
            for start in [
                "https://example.com/a",
                "https://example.com/?a",
                "https://example.com/#a",
                "mailto:ana@example.com?subject=a",
                "mailto:a",
                "https://a",
            ] {
                let end = match start {
                    "mailto:a" | "https://a" => "b.example.com",
                    _ => "b",
                };
                let links = cleaned(&format!("<a href=\"{start}{c}{end}\">x</a>")).links;
                made.extend(links.iter().map(|link| link.address.to_string()));
            }
        }
        made.dedup();
        if made != written {
            std::fs::write(std::env::temp_dir().join("addresses.txt"), made.join("\n") + "\n").unwrap();
            panic!("The addresses are not those in the file. The new ones are in addresses.txt, in the folder for temporary files.");
        }
    }

    #[test]
    fn a_name_cannot_be_hidden_in_a_link() {
        let named = |html: &str| cleaned(html).links.iter().any(|link| link.names.is_some());
        for text in [
            "bank.exam<br style='display:none'>ple.net",
            "bank<i style='display:none'>x</i>.example.net",
            "bank.example.n<i style='font-size:0'> y </i>et",
            "<b style=''>bank</b><b style=''>.exa</b><i style='font-size:0'>zz.</i><b style=''>mple</b><b style=''>.net</b>",
            "bank.exam<div style='display:inline'>ple.net</div>",
            "bank.exam<img>ple.net",
            "bank.exam<img src=cid:x width=0>ple.net",
            "xyz<span></span>bank.example.net",
            "<font size=1>x</font>bank.example.net",
            "<b>b</b><b>a</b><b>n</b><b>k</b><b>.</b><b>n</b><b>e</b><b>t</b>",
            "bank<b style=''>.</b><i style='font-size:0'>1</i><i style=''>2</i><i style=''>3</i>n<i style=''>1</i><i style=''>2</i><i style=''>3</i>e<i style=''>1</i><i style=''>2</i><i style=''>3</i><i style=''>4</i>t",
            "bank.exam<div style='display:inline'>ple.n</div>et",
            "bank.example.net%20login",
            "bank.example.net&#xa0;login",
            "bank.example.net!login",
            "bank.example.net~login",
            "https://bank.example.net\\@example.com",
            "https://example.com@bank.example.net",
            "bank&#xa4f8;example&#xa4f8;net",
            "bank&#x3002;example&#xff0e;net",
        ] {
            assert!(named(&format!("<a href=https://example.com/>{text}</a>")), "{text}");
        }
        for (css, text) in [
            ("i{display:none}", "bank.exam<i>x</i>ple.net"),
            ("br{display:none}", "bank.exam<br>ple.net"),
            ("div{display:inline}", "<div>bank.exam</div><div>ple.net</div>"),
        ] {
            assert!(
                named(&format!("<style>{css}</style><a href=https://example.com/>{text}</a>")),
                "{text}"
            );
        }
        // An empty link could lie over other text.
        let empty = cleaned("<a href=https://bad.example/ style='margin:-20px'> <span></span>&nbsp;</a><a href=https://example.com/><img src=cid:x></a>");
        assert_eq!(
            (empty.links.len(), empty.html.matches("href").count()),
            (1, 1),
            "{}",
            empty.html
        );
        for css in [
            "a{-webkit-hyphenate-character:'bank.example.net'}",
            "a{content:counter(b,lower-alpha)}",
            "a{content:counters(b,'x',upper-roman)}",
            "a{content:counter(b) counter(c,bank)}",
        ] {
            let css = cleaned(&format!("<style>{css}</style>")).css;
            assert!(
                !css.contains("bank") && !css.contains("alpha") && !css.contains("roman"),
                "{css}"
            );
        }
        assert_eq!(
            cleaned("<style>a{content:counter( b )}</style>").css,
            "a{content:counter(b)}"
        );
    }

    #[test]
    fn honest_links_do_not_ask() {
        for text in [
            "README.md",
            "build.rs",
            "window.open",
            "john.smith",
            "photos.zip",
            "St.Moritz",
            "Dr.Smith",
            "archive.tar.gz",
            "main.py",
            "run.sh",
            "report.docx",
            "Node.js",
            "It ends soon.It starts now",
            "3.5",
            "v1.2",
            "a.m.",
            "U.S.A.",
            "e.g.",
            "object.property.name",
            "<span>The sale ends soon.</span><span>Shop now</span>",
            "<div>soon.</div><div>Shop</div>",
            "$9.99",
            "https://example.com/README.md?x=window.open",
        ] {
            let links = cleaned(&format!("<a href=https://example.com/>{text}</a>")).links;
            assert_eq!(links[0].names, None, "{text}");
        }
        for text in [
            "https://files.zip",
            "ana@<b>build</b>.rs",
            "www.readme.md",
            "example.co.uk",
            "bank.de",
            "Bank.De",
        ] {
            let links = cleaned(&format!("<a href=https://example.com/>{text}</a>")).links;
            assert!(links[0].names.is_some(), "{text}");
        }
    }

    #[test]
    fn mail_is_always_on_white_and_reads_from_its_own_side() {
        let css = |css: &str| cleaned(&format!("<style>{css}</style>")).css;
        assert_eq!(
            css("@media (prefers-color-scheme:dark){a{color:#fff}}"),
            "@media (max-width:0){a{color:#fff}}"
        );
        assert_eq!(css("@media (prefers-color-scheme: light){}"), "@media (min-width:0){}");
        assert_eq!(css(":root{color-scheme:light dark}"), ":root{color-scheme:light light}");
        assert_eq!(
            css("a{writing-mode:vertical-rl;contain:size}"),
            "a{writing-mode:horizontal-tb;contain:none}"
        );
        assert_eq!(
            cleaned("<body style='writing-mode:vertical-lr'>x").body,
            "writing-mode:horizontal-tb"
        );
        assert_eq!(cleaned("<html dir=RTL><body>x").html, "<div dir=\"rtl\">x</div>");
        assert_eq!(cleaned("<body dir='x\"y'>x").html, "x");
    }

    #[test]
    fn forwarded_text_and_new_text_are_not_folded() {
        let apple = "<div>FYI</div><br><blockquote type=cite><div>Begin forwarded message:</div><br><div><b>From: </b>Ana</div><div><b>Subject: </b>Plan</div><div><b>Date: </b>May 1</div><div><b>To: </b>Ben</div><div>Text</div></blockquote>";
        assert!(!cleaned(apple).html.contains("heron-quoted"));
        let phone = apple.replace(
            "<blockquote type=cite><div>Begin forwarded message:</div>",
            "<div>Begin forwarded message:</div><blockquote type=cite>",
        );
        assert!(!cleaned(&phone).html.contains("heron-quoted"));
        let other_language = apple.replace("Begin forwarded message:", "Weitergeleitet");
        assert!(!cleaned(&other_language).html.contains("heron-quoted"));
        let new = "Hi<div class=gmail_quote><div>On Monday, Ana wrote:</div><div>See my answer here</div><blockquote>Old</blockquote></div>";
        assert!(!cleaned(new).html.contains("heron-quoted"));
        let reply = "Hi<div class=gmail_quote><div>On Monday, Ana &lt;<a href=mailto:ana@example.com>ana@example.com</a>&gt; wrote:<br></div><blockquote>Old</blockquote></div>";
        assert!(cleaned(reply).html.contains("heron-quoted"));
        // Below the line that starts a reply, the old message may look like a forwarded one.
        let outlook = "<div><b>From:</b> Ana</div><div><b>Sent:</b> May 1</div><div><b>To:</b> Ben</div><div><b>Subject:</b> Plan</div><div>Old</div>";
        for reply in [
            format!("Hi<div class=gmail_quote><div>On Monday, Ana wrote:</div><blockquote>{outlook}</blockquote></div>"),
            format!("Hi<div class=protonmail_quote>On Monday, Ana wrote:<br><blockquote type=cite>{outlook}</blockquote></div>"),
            format!("Hi<div class=yahoo_quoted><div>On Monday, Ana wrote:</div><div>{outlook}</div></div>"),
        ] {
            assert!(cleaned(&reply).html.contains("heron-quoted"), "{reply}");
        }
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
            // What is left out must not join what is around it.
            "a{b:'<<!--/style><script>bad()</script>'}",
        ] {
            let result = clean(
                &[format!(
                    "<style>{css}</style><p style=\"{}\">x",
                    css.replace('"', "&quot;")
                )],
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
