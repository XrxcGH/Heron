//! Makes the HTML of a message safe to show, and changes nothing else that can be kept.
//!
//! The frame that shows it blocks scripts and the network too. Neither one relies on the other.

use crate::{
    growth::{too_much, Growth},
    message::{content, hidden, joiner, tidy},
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
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write,
    mem,
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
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
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "fieldset",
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
    "legend",
    "li",
    "main",
    "mark",
    "menu",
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
    "summary",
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
    "applet", "canvas", "embed", "frameset", "iframe", "math", "noembed", "noframes", "noscript", "object", "script",
    "select", "style", "svg", "template", "textarea", "title", "xmp",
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
    "hidden",
    "hspace",
    "id",
    "lang",
    "nowrap",
    "reversed",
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
    "rt", "ruby", "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
];
const EMPTY: &[&str] = &["br", "col", "hr", "img", "wbr"];
/// Ends that people read as a site, also where two sentences meet without a space. The ends of countries count too.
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
/// Real ends that are more often the end of a file. They count only where nothing else than a site makes sense.
const FILES: &str = "cab cc dot fish java map md ml mm mov properties ps pub py rs sas sh so tf zip";
/// Real ends that people write about programs, as in `window.open`. They count when nothing else is in the link.
const CODE: &str =
    "box call cards case data date docs events global host menu name new next now open play post read run save search \
    select show style target zone";
/// These look like a site, and people write them about programs, companies, and degrees.
const NO_SITES: &[&str] = &[
    "ado.net",
    "asp.net",
    "b.sc",
    "co.kg",
    "configure.ac",
    "m.sc",
    "makefile.am",
    "makefile.in",
    "socket.io",
    "vb.net",
];
/// The name of a site is never longer.
const LONGEST_NAME: usize = 255;
/// How many ways to join the pieces of all links are tried.
const MOST_JOINS: usize = 20_000;
/// How many steps it may take to know whether the pieces of all links can make a name.
const MOST_STEPS: usize = 200_000;
/// How many ends are tried with pieces that a style can move. Each one is looked up in the long list of ends.
const MOST_ENDS: usize = 50_000;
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
/// No CSS property has a longer name.
const LONGEST_PROPERTY: usize = 64;
/// Up to here, their content is not HTML.
const RAW_ENDS: &[&str] = &[
    "-->",
    "--!>",
    "]]>",
    "</style",
    "</script",
    "</title",
    "</textarea",
    "</xmp",
    "</iframe",
    "</noembed",
    "</noframes",
    "</noscript",
];
/// The text of a tangled message is split into pieces of this length.
const PIECE: usize = 512;
const MOST_TEXT: usize = 1_000_000;
/// More pictures than this are not shown.
const MOST_PICTURES: usize = 1000;
/// The types of picture that can be written into the HTML itself. No SVG, which is a drawing that can hold much more.
const RASTER: &[&str] = &[
    "bmp",
    "gif",
    "jpeg",
    "jpg",
    "png",
    "vnd.microsoft.icon",
    "webp",
    "x-icon",
];
/// A text that is shown as plain text keeps this many blocks of code.
const MOST_BLOCKS: usize = 1000;
/// The class of the fold that Heron makes. A message cannot use it, so nothing in it looks like that fold.
const FOLD: &str = "heron-quoted";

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
    /// The bytes of a `data:` address. Whether they are a picture is checked before they are shown, as for any other.
    Data(Vec<u8>),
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
    /// The style of the message's own `html` and `body`.
    pub body: String,
    /// The classes of the message's own `html` and `body`.
    pub class: String,
    /// The id of the message's own `body`.
    pub id: String,
    /// By number.
    pub pictures: Vec<Picture>,
    /// Whether pictures from the network are left out.
    pub waiting: bool,
    /// In order, each one as often as it is there.
    pub links: Vec<Link>,
    /// The side that the message reads from, as in `dir`.
    pub dir: Option<&'static str>,
    /// Whether a text is without its design, because that is too large or takes too long.
    pub simple: bool,
}

/// One text of a message, before its links are prepared.
struct Part {
    safe: String,
    css: String,
    body: String,
    class: String,
    id: String,
    dir: Option<&'static str>,
    simple: bool,
}

/// What the message can do to the text of its links.
#[derive(Debug, Clone, Copy, Default)]
struct Ways {
    /// It has style elements, which can hide things or move them.
    styled: bool,
    /// It can show small letters as capital ones, and the other way around.
    letters: bool,
    /// It can show capital letters as small ones, so that no sentence seems to start.
    small: bool,
    /// It can put things from right to left.
    from_right: bool,
    /// A style element can show text apart from the text around it.
    apart: bool,
    /// A style can show things in another order than they are read.
    moves: bool,
}

impl Ways {
    fn of(parts: &[Part]) -> Ways {
        let mut ways = Ways::default();
        // Whether something finds its own side, and whether there are letters that go from right to left.
        let (mut auto, mut letters) = (false, false);
        for Part {
            safe, css, body, dir, ..
        } in parts
        {
            ways.styled |= !css.is_empty();
            ways.apart |= css.to_ascii_lowercase().contains("unicode-bidi");
            ways.from_right |= *dir == Some("rtl");
            auto |= *dir == Some("auto");
            // Only styles, because `Order: 5` in the text moves nothing.
            ways.moves |= [css, body].iter().any(|css| moves(&css.to_ascii_lowercase()));
            ways.moves |= read(safe, false).iter().any(|token| match token {
                Token::TagToken(tag) => attribute(tag, "style").is_some_and(|css| moves(&css.to_ascii_lowercase())),
                _ => false,
            });
            for text in [safe, css, body] {
                let text = text.to_ascii_lowercase();
                ways.letters |= text.contains("text-transform") || text.contains("-caps");
                ways.small |= text.contains("lowercase");
                auto |= text.contains("dir=\"auto") || text.contains("plaintext");
                letters |= text.contains(reads_from_right);
                ways.from_right |= text.contains("dir=\"rtl")
                    || (text.contains("direction") && text.contains("rtl"))
                    || text.contains(turns);
            }
        }
        ways.small &= ways.letters;
        // Without such letters, the browser chooses the left side.
        ways.from_right |= auto && letters;
        ways
    }
}

/// Whether a style in this text, which is in small letters, can move things: `float`, `order`, `row-reverse`, a grid, and more.
fn moves(text: &str) -> bool {
    let text = text.replace(GAP, "");
    text.split(['{', '}', ';', '"']).any(|declaration| {
        let Some((name, value)) = declaration.split_once(':') else {
            return false;
        };
        let name = name
            .trim()
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next();
        let name = name.unwrap_or("");
        let name = ["-webkit-", "-moz-", "-ms-", "-epub-"]
            .iter()
            .find_map(|maker| name.strip_prefix(maker))
            .unwrap_or(name);
        let negative = value.contains('-');
        value.contains("reverse")
            // A line with almost no height lies over the next one.
            || (name.ends_with("height") && !name.starts_with("min-") && flat(value))
            || (name.ends_with("block-size") && !name.starts_with("min-") && flat(value))
            || (name == "font" && value.split_once('/').is_some_and(|(_, line)| flat(line)))
            || [
                "float",
                "order",
                "flex-order",
                "box-ordinal-group",
                "transform",
                "translate",
                "rotate",
                "scale",
                "caption-side",
            ]
            .contains(&name)
            || name.starts_with("grid")
            || name.starts_with("offset")
            || (negative && (name.starts_with("margin") || name.ends_with("spacing") || name == "text-indent"))
            // Only with it do `left` and `top` move anything.
            || (name == "position" && value.contains("relative"))
            || (name == "display" && value.contains("table-"))
    })
}

/// Whether a height in small letters is much less than a line of text, or is calculated, so that nobody knows here.
fn flat(value: &str) -> bool {
    let value = value.trim_start();
    let end = value.find(|c: char| !c.is_ascii_digit() && !"+-.e".contains(c));
    let end = end.unwrap_or(value.len());
    // No height needs this many digits.
    if end > 32 {
        return true;
    }
    // The `e` of `1em` is not part of the number.
    let found = (1..=end)
        .rev()
        .find_map(|end| Some((value[..end].parse::<f64>().ok()?, &value[end..])));
    let Some((number, unit)) = found else {
        return value.contains('(');
    };
    let unit = unit.split(|c: char| !c.is_ascii_alphabetic() && c != '%').next();
    let line = match unit.unwrap_or("") {
        "px" | "pt" | "q" | "%" | "vh" | "vw" | "vmin" | "vmax" => 8.0,
        "mm" => 2.0,
        "cm" | "in" | "pc" => 0.2,
        _ => 0.5,
    };
    number < line
}

/// Marks that change the direction of the text around them.
fn turns(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Letters that are written from right to left.
fn reads_from_right(c: char) -> bool {
    matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}' | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
}

/// A browser shows nothing for them.
fn invisible(c: char) -> bool {
    hidden(c) || joiner(c) || (c.is_control() && !c.is_ascii_whitespace())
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
        let after = |scheme: &str| {
            let start = address.get(..scheme.len())?;
            start.eq_ignore_ascii_case(scheme).then(|| &address[scheme.len()..])
        };
        let picture = if let Some(id) = after("cid:") {
            Picture::Inside(percent(id))
        } else if let Some(data) = after("data:") {
            Picture::Data(embedded(data)?)
        } else {
            match web(address)? {
                url if self.remote => Picture::Remote(url),
                _ => {
                    self.waiting = true;
                    return None;
                }
            }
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

/// What follows `data:`, such as `image/png;base64,` and the picture.
fn embedded(data: &str) -> Option<Vec<u8>> {
    let (kind, data) = data.split_once(',')?;
    let mut words = kind.split(';').map(|word| word.trim().to_ascii_lowercase());
    let kind = words.next()?;
    if !RASTER.contains(&kind.strip_prefix("image/")?) || !words.any(|word| word == "base64") {
        return None;
    }
    let bytes = content(b"Content-Transfer-Encoding: base64\r\n", percent(data).as_bytes());
    Some(bytes).filter(|bytes| !bytes.is_empty())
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
    let mut growth = Growth::default();
    let texts = texts.iter().map(|text| clean_one(text.as_ref(), &finder, &mut growth));
    let parts: Vec<Part> = texts.collect();
    // A style in one text can change the links in another.
    let ways = Ways::of(&parts);
    let alone = parts.len() == 1;
    let mut tried = Tried::default();
    for (place, part) in parts.into_iter().enumerate() {
        if place > 0 {
            all.html.push_str("<hr>");
        }
        let (html, links) = finish(&part.safe, ways, &mut tried);
        match part.dir {
            Some(dir) => drop(write!(all.html, "<div dir=\"{dir}\">{html}</div>")),
            None => all.html.push_str(&html),
        }
        all.simple |= part.simple;
        add_css(&mut all.css, &part.css);
        if all.body.is_empty() {
            all.body = part.body;
        }
        if all.class.is_empty() {
            all.class = part.class;
        }
        if all.id.is_empty() {
            all.id = part.id;
        }
        if place == 0 {
            all.dir = part.dir.or_else(|| first_side(&part.safe).filter(|_| alone));
        }
        all.links.extend(links);
    }
    let finder = &mut *finder.lock().unwrap();
    all.pictures = mem::take(&mut finder.found);
    all.waiting = finder.waiting;
    all
}

/// The texts of a message without their design, for a message that takes too long to clean.
pub fn clean_simply(texts: &[impl AsRef<str>]) -> Cleaned {
    let texts = texts
        .iter()
        .map(|text| text_of(&read(&fewer_attributes(text.as_ref()), true)));
    Cleaned {
        html: texts.collect::<Vec<_>>().join("<hr>"),
        simple: true,
        ..Cleaned::default()
    }
}

/// The HTML with empty comments in its long texts. They are left out later, and until then the library writes each text in
/// pieces. It reads the rest of a text again at each sign that it writes in another way.
fn in_pieces(html: &str) -> Cow<'_, str> {
    const LONG: usize = 4096;
    /// Up to their end, the content of these is not HTML.
    const RAW: &[&str] = &[
        "iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "title", "xmp",
    ];
    let bytes = html.as_bytes();
    let (mut split, mut from, mut at) = (String::new(), 0, 0);
    while at < bytes.len() {
        let next = html[at..].find('<').map_or(bytes.len(), |next| at + next);
        if next - at > LONG {
            let mut start = at;
            for place in at..next {
                // Never inside of a character or of one that is written as `&amp;`.
                if place - start >= LONG && matches!(bytes[place], b'&' | b'>' | b'"' | 0xc2) {
                    split.push_str(&html[from..place]);
                    split.push_str("<!---->");
                    (from, start) = (place, place);
                }
            }
        }
        let rest = &html[next..];
        let end = bytes.get(next + 1) == Some(&b'/');
        let name = next + 1 + usize::from(end);
        at = if rest.starts_with("<!--") {
            let inside = &html[next + 2..];
            let closes = |end: &usize| inside[..*end].ends_with("--") || inside[..*end].ends_with("--!");
            let close = inside.match_indices('>').map(|(end, _)| end).find(closes);
            close.map_or(bytes.len(), |end| next + 3 + end)
        } else if rest.starts_with("<!") || rest.starts_with("<?") {
            rest.find('>').map_or(bytes.len(), |end| next + 1 + end)
        } else if bytes.get(name).is_some_and(u8::is_ascii_alphabetic) {
            let after = (one_tag(bytes, name).end + 1).min(bytes.len());
            let length = bytes[name..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric())
                .count();
            let name = &html[name..name + length];
            match !end && RAW.iter().any(|raw| name.eq_ignore_ascii_case(raw)) {
                true => {
                    let ends = |(place, _): &(usize, &str)| {
                        let found = html.get(after + place + 2..after + place + 2 + length);
                        found.is_some_and(|found| found.eq_ignore_ascii_case(name))
                    };
                    let close = html[after..].match_indices("</").find(ends);
                    close.map_or(bytes.len(), |(place, _)| after + place)
                }
                false => after,
            }
        } else {
            next + 1
        };
    }
    if from == 0 {
        return html.into();
    }
    split.push_str(&html[from..]);
    split.into()
}

/// How many bytes the style elements and the styles of tags have.
fn styles_in(tokens: &[Token]) -> usize {
    let mut open = false;
    let bytes = tokens.iter().map(|token| match token {
        Token::TagToken(tag) => {
            if &*tag.name == "style" {
                open = tag.kind == TagKind::StartTag;
            }
            attribute(tag, "style").map_or(0, str::len)
        }
        Token::CharacterTokens(text) if open => text.len(),
        _ => 0,
    });
    bytes.sum()
}

/// The side of a message that has one box around everything, as Gmail writes it. Boxes without a side can be around that one.
fn first_side(html: &str) -> Option<&'static str> {
    if !html.to_ascii_lowercase().contains("dir=\"rtl\"") {
        return None;
    }
    let tokens = read(html, false);
    // Where each open tag starts, and where each tag ends.
    let (mut open, mut ends) = (vec![], HashMap::new());
    for (place, token) in tokens.iter().enumerate() {
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::EndTag => {
                if let Some(start) = open.pop() {
                    ends.insert(start, place);
                }
            }
            Token::TagToken(tag) if !EMPTY.contains(&&*tag.name) => open.push(place),
            _ => {}
        }
    }
    let nothing = |token: &Token| match token {
        Token::TagToken(tag) if &*tag.name == "img" => is_away(tag) || is_dot(tag),
        Token::TagToken(tag) => &*tag.name == "br",
        Token::CharacterTokens(text) => tidy(Some(text), 1).is_empty(),
        _ => true,
    };
    let (mut first, mut last) = (0, tokens.len().checked_sub(1)?);
    loop {
        first += tokens.get(first..=last)?.iter().position(|token| !nothing(token))?;
        last = first + tokens[first..=last].iter().rposition(|token| !nothing(token))?;
        let Token::TagToken(tag) = &tokens[first] else {
            return None;
        };
        if &*tag.name != "div" || ends.get(&first) != Some(&last) {
            return None;
        }
        if let Some(dir) = attribute(tag, "dir") {
            return dir.trim().eq_ignore_ascii_case("rtl").then_some("rtl");
        }
        (first, last) = (first + 1, last - 1);
    }
}

/// Adds the text of another style element. Neither one can go on in the other.
fn add_css(all: &mut String, css: &str) {
    if !all.is_empty() && !css.is_empty() {
        all.push('\n');
    }
    all.push_str(css);
}

fn clean_one(html: &str, finder: &Arc<Mutex<Finder>>, growth: &mut Growth) -> Part {
    let html = &*fewer_attributes(html);
    let inside = finder.clone();
    let find = move |address: &str| inside.lock().unwrap().replace(address);
    let (mut css, mut body, mut dir) = (String::new(), String::new(), None);
    // The frame has its own `html`, so the style of the message's one goes to the body too, before that one, which wins.
    let mut root = String::new();
    let (mut root_class, mut body_class, mut id) = (String::new(), String::new(), String::new());
    // As in a browser, a second tag adds only what the first one does not have.
    let keep = |to: &mut String, from: Option<&str>| {
        if to.is_empty() {
            to.push_str(from.unwrap_or(""));
        }
    };
    // The style element that is open: when it applies, and its text so far.
    let mut style: Option<(String, String)> = None;
    let tokens = read(html, true);
    let html = &*in_pieces(html);
    let styled = growth.allows_styles(styles_in(&tokens));
    let plain = (!styled || too_much(html, growth)).then(|| text_of(&tokens));
    let mut simple = plain.is_some();
    let html = plain.as_deref().unwrap_or(html);
    for token in &tokens {
        if let Token::TagToken(tag) = token {
            if tag.kind == TagKind::StartTag && ["html", "body"].contains(&&*tag.name) {
                let named = attribute(tag, "dir").unwrap_or("").trim().to_ascii_lowercase();
                dir = ["ltr", "rtl", "auto"].into_iter().find(|dir| *dir == named).or(dir);
                let of_body = &*tag.name == "body";
                let class = if of_body { &mut body_class } else { &mut root_class };
                keep(class, attribute(tag, "class"));
                if of_body {
                    keep(&mut id, attribute(tag, "id"));
                } else if let Some(style) = attribute(tag, "style").filter(|_| styled && root.is_empty()) {
                    root = format!("{style};");
                }
            }
        }
        match token {
            _ if !styled => {}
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
                if let Some(address) = attribute(tag, "background").filter(|address| !address.is_empty()) {
                    // In `url()`, so that it goes the way of every other picture.
                    body.push_str("background-image:url(");
                    let _ = cssparser::serialize_string(address, &mut body);
                    body.push_str(");");
                }
                body.push_str(attribute(tag, "style").unwrap_or(""));
            }
            _ => {}
        }
    }
    add_css(&mut css, &style_element(style, &find));
    let body = clean_css(&(root + &body), &find);
    // Again for all of it, in case the parts say together what none of them says alone.
    let css = closed(&css);
    // A short value can become a long one, and the same tag can be there many times.
    let most = html.len() + growth.bytes;
    let length = Arc::new(AtomicUsize::new(0));
    let written = length.clone();
    let safe = builder()
        .generic_attributes(ATTRIBUTES.iter().copied().collect())
        .tag_attributes(HashMap::from([("a", ["href"].into()), ("img", ["src"].into())]))
        .link_rel(None)
        .attribute_filter(move |tag, name, value| {
            if written.load(Relaxed) > most {
                return None;
            }
            let value: Cow<str> = match (tag, name) {
                ("a", "href") => String::from(link(value)?).into(),
                ("img", "src") | (_, "background") => find(value)?.into(),
                // Without the marks that are left out of the text, because their place could join what is around them.
                (_, "style") => clean_css(&value.replace(turns, " "), &find).into(),
                (_, "class") => without_fold(value),
                _ => value.into(),
            };
            written.fetch_add(escaped_length(&value), Relaxed);
            Some(value)
        })
        .clean(html)
        .to_string();
    let grown = length.load(Relaxed).saturating_sub(html.len());
    let safe = if grown > growth.bytes {
        growth.bytes = 0;
        simple = true;
        text_of(&tokens)
    } else {
        growth.bytes -= grown;
        safe
    };
    let class = [root_class, body_class].join(" ");
    let class = without_fold(&class).trim().to_string();
    Part {
        safe,
        css,
        body,
        class,
        id,
        dir,
        simple,
    }
}

/// The classes without the one of Heron's fold.
fn without_fold(classes: &str) -> Cow<'_, str> {
    if !classes.to_ascii_lowercase().contains(FOLD) {
        return classes.into();
    }
    let kept = classes.split_ascii_whitespace();
    let kept: Vec<&str> = kept.filter(|class| !class.eq_ignore_ascii_case(FOLD)).collect();
    kept.join(" ").into()
}

/// What stays of any HTML. Browsers show nothing of `rp` either.
fn builder() -> Builder<'static> {
    let mut builder = Builder::empty();
    builder
        .tags(TAGS.iter().copied().collect())
        .clean_content_tags(WITH_CONTENT.iter().copied().chain(["rp"]).collect())
        // `data` is for pictures. A link with it is left out, as every address that is not on the web or for mail.
        .url_schemes(["http", "https", "mailto", "cid", "data"].into())
        // Decided when an address is read, where one without `https:` can get it.
        .url_relative(UrlRelative::PassThrough);
    builder
}

/// Whether nothing in the HTML would show. A dot that counts readers does not, and neither does text that is hidden.
pub(crate) fn shows_nothing(html: &str, growth: &mut Growth) -> bool {
    let html = &*fewer_attributes(html);
    let html = &*in_pieces(html);
    if too_much(html, growth) {
        // Not known.
        return false;
    }
    // Afterward each tag has its end, so a missing one hides nothing.
    let clean = builder()
        .generic_attributes(["background", "height", "hidden", "style", "width"].into())
        .clean(html)
        .to_string();
    // How many tags are open since one that hides what is in it.
    let mut unseen = 0;
    !read(&clean, false).iter().any(|token| match token {
        Token::TagToken(tag) => {
            let start = tag.kind == TagKind::StartTag;
            let away = is_away(tag);
            if !EMPTY.contains(&&*tag.name) && (unseen > 0 || (start && away)) {
                unseen = if start { unseen + 1 } else { unseen - 1 };
            }
            unseen == 0
                && !away
                && match &*tag.name {
                    "img" => !is_dot(tag),
                    "hr" => true,
                    _ => attribute(tag, "background").is_some(),
                }
        }
        Token::CharacterTokens(text) => unseen == 0 && !tidy(Some(text), 1).is_empty(),
        _ => false,
    })
}

/// The style of a tag in small letters, without spaces.
fn style_of(tag: &Tag) -> String {
    let css: String = attribute(tag, "style").unwrap_or("").split_whitespace().collect();
    css.to_ascii_lowercase()
}

/// Whether a tag hides itself and what is in it.
fn is_away(tag: &Tag) -> bool {
    attribute(tag, "hidden").is_some() || style_of(tag).contains("display:none")
}

/// Whether a picture is too small to see, as those that count readers.
fn is_dot(tag: &Tag) -> bool {
    let css = format!(";{};", style_of(tag));
    let small = |side: &str| {
        attribute(tag, side).is_some_and(|size| matches!(size.trim().trim_end_matches("px"), "0" | "1"))
            || [0, 1]
                .iter()
                .any(|size| css.contains(&format!(";{side}:{size}px")) || css.contains(&format!(";{side}:{size};")))
    };
    small("width") && small("height")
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
    // Tags inside the values of tags inside values, and so on. And how often the end of something else was in a tag.
    let (mut work, mut ends) = (0, 0);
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
        if let Some(mut cut) = tag.cut {
            // The name of an end is a word of its own, and the end starts before it.
            if html[..cut].ends_with("</") && raw_end(&html[cut - 2..tag.end]) == Some(0) {
                cut -= 2;
            }
            kept.push_str(&html[from..cut]);
            // This may be in the value of another tag, and one of the quotes ends that. Together they are one more attribute.
            let quotes = |left_out: &str| left_out.matches(['"', '\'']).collect::<String>();
            // This may not be a tag, but text in a title or a style. Without its end, the rest of the message would be part of it.
            if let Some(end) = raw_end(&html[cut..tag.end]) {
                ends += 1;
                if ends > 10 {
                    return escape(html).into();
                }
                kept.push_str(&quotes(&html[cut..cut + end]));
                from = cut + end;
                // What follows counts as another tag.
                at = from;
                if bytes[at] == b'<' {
                    let more = one_tag(bytes, at + 2);
                    if let Some(cut) = more.cut {
                        kept.push_str(&html[from..cut]);
                        (from, at) = (more.end, more.end);
                    }
                }
                continue;
            }
            // The end of a comment stays, in case this is in one.
            let left_out = &html[cut..tag.end];
            let end = ["--!", "--", "]]"].iter().find(|end| left_out.ends_with(**end));
            from = tag.end - end.map_or(0, |end| end.len());
            kept.push_str(&quotes(left_out));
            at = tag.end;
        }
    }
    if from == 0 {
        return html.into();
    }
    kept.push_str(&html[from..]);
    kept.into()
}

/// Where the first of `RAW_ENDS` is.
fn raw_end(html: &str) -> Option<usize> {
    let html = html.to_ascii_lowercase();
    RAW_ENDS.iter().filter_map(|end| html.find(end)).min()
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
    if css.trim().is_empty() {
        return String::new();
    }
    // Always in a block, so that a rule without an end does not go on in the next style element.
    if media.trim().is_empty() {
        return format!("@media all{{{css}}}");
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
    // Whether a block of code is open, which keeps its lines, and how many there were.
    let (mut code, mut blocks) = (false, 0);
    for token in tokens {
        match token {
            Token::TagToken(tag) if WITH_CONTENT.contains(&&*tag.name) => hidden = hides(tag),
            Token::TagToken(tag) if &*tag.name == "pre" && !hidden => {
                if tag.kind == TagKind::StartTag && !code && blocks < MOST_BLOCKS {
                    (code, blocks) = (true, blocks + 1);
                    html.push_str("<pre>");
                } else if tag.kind == TagKind::EndTag && code {
                    code = false;
                    html.push_str("</pre>");
                } else if !html.ends_with(' ') {
                    html.push(' ');
                }
            }
            Token::TagToken(tag) if code && &*tag.name == "br" => html.push('\n'),
            Token::TagToken(tag) if code && INLINE.contains(&&*tag.name) => {}
            // Each box in it starts a line. A browser drops a new line directly after `pre`.
            Token::TagToken(_) if code => {
                if !html.ends_with('\n') && !html.ends_with("<pre>") {
                    html.push('\n');
                }
            }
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
    if code {
        html.push_str("</pre>");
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
fn finish(safe: &str, ways: Ways, tried: &mut Tried) -> (String, Vec<Link>) {
    let tokens = read(safe, false);
    let quote = quoted(&tokens);
    let empty = empty_links(&tokens);
    let (mut html, mut links) = (String::with_capacity(safe.len()), vec![]);
    // The link that is open, and its text so far.
    let mut open: Option<(Url, Said)> = None;
    // Where each link leads, and the word that is being read, which can go from one link to the next.
    let mut leads = vec![];
    let mut word = Word {
        tried: tried.ordered,
        ..Word::default()
    };
    let mut targets: HashMap<&str, Rc<Target>> = HashMap::new();
    // For each open tag, whether it shows its text apart from the text around it, which can change their order.
    let mut turned = vec![];
    // Inside a table, a link can hold another. Only the outer one is kept, so that all the text counts for it.
    let mut inner = 0;
    for (place, token) in tokens.iter().enumerate() {
        if quote.is_some_and(|(start, _)| start == place) {
            html.push_str("<details class=\"heron-quoted\"><summary>Quoted text</summary>");
        }
        match token {
            Token::TagToken(tag) if &*tag.name == "img" && attribute(tag, "alt").is_none_or(str::is_empty) => {}
            Token::TagToken(tag) if ["br", "hr", "img"].contains(&&*tag.name) => word.end(&mut leads),
            Token::TagToken(tag) if !INLINE.contains(&&*tag.name) => word.pass(tag, &mut leads),
            Token::CharacterTokens(text) => word.read(text, open.is_some().then_some(links.len()), &mut leads),
            _ => {}
        }
        if let Token::TagToken(tag) = token {
            let turns = match tag.kind {
                TagKind::EndTag => turned.pop().unwrap_or(false),
                TagKind::StartTag => {
                    let turns = &*tag.name == "bdi"
                        || attribute(tag, "dir").is_some()
                        || attribute(tag, "style")
                            .is_some_and(|style| style.to_ascii_lowercase().contains("unicode-bidi"))
                        || (ways.apart && INLINE.contains(&&*tag.name));
                    if !EMPTY.contains(&&*tag.name) {
                        turned.push(turns);
                    }
                    turns
                }
            };
            if turns && (open.is_none() || &*tag.name == "a") {
                word.turn();
            }
        }
        // In a link, only a whole block may have a side of its own. Smaller parts could stand in another order than they are read,
        // and so could the cells of tables inside tables.
        let side = !matches!((token, &open), (Token::TagToken(tag), Some((_, text))) if text.in_table || INLINE.contains(&&*tag.name));
        if let (Token::TagToken(tag), Some((_, text))) = (token, &mut open) {
            if &*tag.name == "a" && (tag.kind == TagKind::StartTag || inner > 0) {
                inner = if tag.kind == TagKind::StartTag {
                    inner + 1
                } else {
                    inner - 1
                };
                continue;
            }
            text.pass(tag, ways.styled || ways.moves);
            if &*tag.name == "bdi" {
                continue;
            }
        }
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => {
                let _ = write!(html, "<{}", tag.name);
                // Closed, it would hide text from the reader.
                if &*tag.name == "details" {
                    html.push_str(" open=\"\"");
                }
                // Nobody can see an empty link, and it could lie over other text.
                let link = !empty.contains(&place);
                for attribute in tag
                    .attrs
                    .iter()
                    .filter(|attribute| link || &*attribute.name.local != "href")
                    // The number of an item can be written in letters, and letters can name a site.
                    .filter(|attribute| {
                        open.is_none() || !["reversed", "start", "value"].contains(&&*attribute.name.local)
                    })
                    .filter(|attribute| side || &*attribute.name.local != "dir")
                {
                    let value = match &*attribute.name.local {
                        // It is checked already. Anything that is taken out now could join what is around it.
                        "style" => attribute
                            .value
                            .replace('&', "&amp;")
                            .replace('"', "&quot;")
                            .replace('<', "&lt;"),
                        _ => escape(&attribute.value),
                    };
                    let _ = write!(html, " {}=\"{value}\"", attribute.name.local);
                }
                if &*tag.name == "a" && link {
                    let address = attribute(tag, "href").unwrap_or("");
                    if let Ok(url) = Url::parse(address) {
                        leads.push(Lead {
                            to: shared(&mut targets, address, &url, ways),
                            names: None,
                        });
                        let mut said = Said::default();
                        said.label(tag);
                        open = Some((url, said));
                        html.push_str(" target=\"_blank\" rel=\"noopener noreferrer\"");
                    }
                }
                html.push('>');
            }
            Token::TagToken(tag) => {
                if &*tag.name == "a" {
                    close(&mut open, &mut links, &leads, ways, tried);
                }
                let _ = write!(html, "</{}>", tag.name);
            }
            Token::CharacterTokens(text) => {
                if let Some((_, all)) = &mut open {
                    all.add(text);
                    html.push_str(&escape(&text.replace(turns, "")));
                } else {
                    html.push_str(&escape(text));
                }
            }
            _ => {}
        }
        if quote.is_some_and(|(_, end)| end == place) {
            html.push_str("</details>");
        }
    }
    close(&mut open, &mut links, &leads, ways, tried);
    word.end(&mut leads);
    tried.ordered = word.tried;
    for (link, lead) in links.iter_mut().zip(leads) {
        link.names = link.names.take().or(lead.names);
    }
    (html, links)
}

/// Where an address leads. It is read once, because one address of a message can hold thousands of people.
fn shared<'a>(targets: &mut HashMap<&'a str, Rc<Target>>, address: &'a str, url: &Url, ways: Ways) -> Rc<Target> {
    let to = targets.entry(address).or_insert_with(|| Rc::new(Target::of(url, ways)));
    to.clone()
}

/// Where a link leads, and the site that the word around it names.
struct Lead {
    to: Rc<Target>,
    names: Option<String>,
}

/// A word that is still being read.
#[derive(Default)]
struct Word {
    parts: Vec<WordPart>,
    length: usize,
    /// Whether something ended here that can stand in another place than where it is read.
    turns: bool,
    /// How often text came after that.
    runs: usize,
    /// Whether a space or a new line came after it, and whether that was at the edge of a cell.
    ended: bool,
    cell: bool,
    /// Whether its parts stand in two cells.
    apart: bool,
    /// Whether a row ended here.
    row: bool,
    /// Whether the next part can stand on its left.
    left: bool,
    /// For each open table of the message, on which side it stands, if others can stand beside it.
    tables: Vec<Option<bool>>,
    /// How much text of the message was read in other orders.
    tried: usize,
    /// Whether its last letter goes from right to left, and how many runs start only because that changed.
    from_right: Option<bool>,
    mixed: usize,
}

struct WordPart {
    /// The number of the link that it is in.
    link: Option<usize>,
    run: usize,
    edge: Edge,
    text: String,
}

/// Where dots stand that can move to the other side of their run, as in `com.` in a line from right to left.
#[derive(Clone, Copy, PartialEq)]
enum Edge {
    None,
    Start,
    End,
}

/// More parts than this are not tried in every order.
const MOST_PARTS: usize = 8;
const MOST_RUNS: usize = 5;
/// How much text is read in other orders.
const MOST_ORDERED: usize = 500_000;

impl Word {
    fn turn(&mut self) {
        self.turns = self.length > 0;
    }

    /// A tag that starts something new. Only cells of one row, and tables with a side, can stand directly beside each other.
    fn pass(&mut self, tag: &Tag, leads: &mut [Lead]) {
        self.ended = true;
        let start = tag.kind == TagKind::StartTag;
        match (&*tag.name, start) {
            ("td" | "th", _) => (self.cell, self.row) = (true, false),
            ("tr", true) if self.row => self.end(leads),
            ("tr", false) => self.row = true,
            ("table", true) => {
                let side = attribute(tag, "align").unwrap_or("").to_ascii_lowercase();
                let right = side == "right";
                self.tables.push((right || side == "left").then_some(right));
                if !right && side != "left" && !self.cell {
                    self.end(leads);
                }
                self.row = false;
            }
            ("table", false) => match self.tables.pop().flatten() {
                Some(right) => self.left |= right,
                None => self.cell = false,
            },
            _ => {}
        }
    }

    /// Whether what comes after the edge of a cell looks like the same word, as `.com` after `bank`.
    /// Known limit: a name that is cut inside its end, as `paypal.c` and `om` in links in two cells, does not ask.
    fn goes_on(&self, next: &str, from_right: bool) -> bool {
        let word = next
            .split(|c: char| !c.is_alphanumeric())
            .find(|word| !word.is_empty())
            .unwrap_or("");
        if let Some(end) = next.strip_prefix('.') {
            // `.NET Developer`
            return word != "NET" || end.starts_with("NET/");
        }
        let after = next.strip_prefix(word).unwrap_or("");
        let first = self.parts.first().is_some_and(|part| part.text.starts_with('.'));
        let is_end = |word: &str| match after.starts_with('/') {
            true => often_an_end(&word.to_lowercase()),
            false => after.trim().is_empty() && OLDEST.contains(&word),
        };
        // `com.` in a line from right to left shows as `.com`, and what comes next stands before it.
        let turned = from_right && self.last() == Some('.') && {
            let said: String = self.parts.iter().map(|part| &*part.text).collect();
            let end = said.trim_end_matches('.');
            OLDEST.contains(&&*end.to_lowercase()) || (is_old_end(end) && next.starts_with(char::is_lowercase))
        };
        (self.last() == Some('.') && is_end(word)) || (from_right && first) || turned
    }

    fn read(&mut self, text: &str, link: Option<usize>, leads: &mut [Lead]) {
        for (at, c) in text.char_indices() {
            // A link is shown without them.
            if turns(c) {
                if link.is_none() {
                    self.turn();
                }
                continue;
            }
            if invisible(c) {
                continue;
            }
            let Some(c) = ordinary_dot(self.last(), c) else {
                continue;
            };
            if c.is_whitespace() {
                self.ended = true;
                continue;
            }
            if between_words(c) {
                self.end(leads);
                continue;
            }
            if mem::take(&mut self.ended) {
                let from_right = self.left || leads.last().is_some_and(|lead| lead.to.from_right);
                if mem::take(&mut self.cell) && self.goes_on(&text[at..], from_right) {
                    self.apart = true;
                    self.turns |= from_right;
                } else {
                    self.end(leads);
                }
            }
            if c.is_alphabetic() {
                // Letters of the two directions beside each other stand in another order than they are read.
                let from_right = Some(reads_from_right(c));
                let beside = link.is_none() || self.parts.last().is_some_and(|part| part.link != link);
                if self.from_right.is_some() && self.from_right != from_right && beside && !self.turns {
                    self.turn();
                    self.mixed += 1;
                }
                self.from_right = from_right;
            }
            self.length += 1;
            let turned = mem::take(&mut self.turns);
            self.runs += usize::from(turned);
            if self.length > 2 * LONGEST_NAME {
                continue;
            }
            if turned || self.parts.last().is_none_or(|part| part.link != link) {
                self.parts.push(WordPart {
                    link,
                    run: self.runs,
                    edge: Edge::None,
                    text: String::new(),
                });
            }
            if let Some(part) = self.parts.last_mut() {
                part.text.push(c);
            }
        }
    }

    fn last(&self) -> Option<char> {
        self.parts.last()?.text.chars().last()
    }

    /// Two links side by side look like one, and so do a link and the text beside it.
    fn end(&mut self, leads: &mut [Lead]) {
        // The start of a very long one is enough.
        let next = Word {
            tables: mem::take(&mut self.tables),
            tried: self.tried,
            ..Word::default()
        };
        let Word {
            parts,
            runs,
            apart,
            left,
            mixed,
            ..
        } = mem::replace(self, next);
        if parts.len() < 2 {
            return;
        }
        let mut links: Vec<usize> = parts.iter().filter_map(|part| part.link).collect();
        links.dedup();
        if links.is_empty() {
            return;
        }
        let whole: String = parts.iter().map(|part| &*part.text).collect();
        let turned = runs > 0 && (left || leads[links[0]].to.from_right) && {
            // Parts can only make a name together if two of them have letters that a site can stand beside.
            let mut letters = parts
                .iter()
                .filter(|part| part.text.contains(|c: char| c.is_alphanumeric() && !beside_a_site(c)));
            // Those that say where the links lead, each one alone, make no other name.
            let own = |part: &WordPart| {
                let named = sites_in(&part.text, Reading::default());
                let other = |number: &usize| leads[*number].to.other_of(&named, Reading::default()).is_some();
                !named.is_empty() && !links.iter().any(other)
            };
            letters.clone().count() > 1 && !letters.all(own)
        };
        // In which order the parts stand is not known, so the person decides.
        let ask = |leads: &mut [Lead]| {
            for number in &links {
                leads[*number].names = Some(whole.chars().take(100).collect());
            }
        };
        if turned && (runs >= MOST_RUNS || parts.len() > MOST_PARTS) && whole.contains('.') {
            ask(leads);
            return;
        }
        let reading = Reading {
            letters: leads[links[0]].to.letters,
            apart: apart || turned,
            ..Reading::default()
        };
        let orders = if turned && runs < MOST_RUNS {
            orders(runs + 1)
        } else {
            vec![vec![]]
        };
        let text = |parts: &[&WordPart]| parts.iter().map(|part| &*part.text).collect::<String>();
        let parts = if orders.len() > 1 { with_edges(parts) } else { parts };
        let mut edges: Vec<_> = parts.iter().map(|part| (part.run, part.edge)).collect();
        edges.retain(|(_, edge)| *edge != Edge::None);
        edges.dedup();
        // At most two for each run.
        let sides = 1_usize << edges.len();
        let more = (orders.len() * sides - 1) * whole.len();
        if more > 0 && self.tried + more > MOST_ORDERED && whole.contains('.') {
            ask(leads);
            return;
        }
        self.tried += more;
        // In the order of the text, letters of two directions are one word.
        let mut as_written = turned && !apart && mixed == runs;
        for (order, moved) in orders
            .iter()
            .flat_map(|order| (0..sides).map(move |moved| (order, moved)))
        {
            let reading = Reading {
                apart: reading.apart && !mem::take(&mut as_written),
                ..reading
            };
            let mut parts: Vec<&WordPart> = parts.iter().collect();
            parts.sort_by_key(|part| {
                let edge = edges.iter().position(|edge| *edge == (part.run, part.edge));
                let moved = edge.is_some_and(|edge| moved >> edge & 1 == 1);
                let place = match (part.edge, moved) {
                    (Edge::End, true) => 0,
                    (Edge::Start, false) => 1,
                    (Edge::None, _) => 2,
                    (Edge::End, false) => 3,
                    (Edge::Start, true) => 4,
                };
                (order.iter().position(|run| *run == part.run), place)
            });
            let named = sites_in(&text(&parts), reading);
            if named.is_empty() {
                continue;
            }
            for number in &links {
                let lead = &mut leads[*number];
                if lead.names.is_some() {
                    continue;
                }
                let Some(site) = lead.to.other_of(&named, reading) else {
                    continue;
                };
                // What the word says without this link is not said by the link.
                let mut rest = parts.split(|part| part.link == Some(*number));
                let named = |parts| {
                    lead.to
                        .other(&text(parts), Reading::default())
                        // Only with the same owner, because `l.com` beside `paypa` does not say `paypal.com`.
                        .is_some_and(|other| {
                            site.ends_with(&other) && psl::domain(site.as_bytes()) == psl::domain(other.as_bytes())
                        })
                };
                if !rest.any(named) {
                    lead.names = Some(site);
                }
            }
        }
    }
}

/// The same parts, with the dots at the edges of each run as parts of their own.
fn with_edges(parts: Vec<WordPart>) -> Vec<WordPart> {
    let mut all = vec![];
    for run in parts.chunk_by(|a, b| a.run == b.run) {
        let text: String = run.iter().map(|part| &*part.text).collect();
        let core = text.trim_matches(|c: char| !c.is_alphanumeric());
        let (mut start, mut end) = (0, text.len());
        if core.contains(|c| !beside_a_site(c)) {
            let first = text.find(core).unwrap_or(0);
            let last = first + core.len();
            start = if text[..first].contains('.') { first } else { 0 };
            end = if text[last..].contains('.') { last } else { end };
        }
        let mut at = 0;
        for part in run {
            let (from, to) = (at, at + part.text.len());
            for (edge, first, last) in [
                (Edge::Start, 0, start),
                (Edge::None, start, end),
                (Edge::End, end, text.len()),
            ] {
                let (first, last) = (first.max(from), last.min(to));
                if first < last {
                    all.push(WordPart {
                        edge,
                        text: text[first..last].to_string(),
                        ..*part
                    });
                }
            }
            at = to;
        }
    }
    all
}

/// Every order of so many things.
fn orders(count: usize) -> Vec<Vec<usize>> {
    (0..count).fold(vec![vec![]], |all, next| {
        let with_next = |order: Vec<usize>| {
            (0..=order.len()).map(move |place| {
                let mut order = order.clone();
                order.insert(place, next);
                order
            })
        };
        all.into_iter().flat_map(with_next).collect()
    })
}

/// The text of a link, in the ways in which a person could see it.
#[derive(Default)]
struct Said {
    /// With a space for each new line and box.
    spaced: String,
    /// The `aria-label` and `title` of the link and of what is in it.
    labels: Vec<String>,
    /// Between the tags that a style can hide or put beside another.
    pieces: Vec<Piece>,
    /// The open tags, and whether a style can hide them.
    open: Vec<(String, bool)>,
    /// How many of them a style can hide.
    hidden: usize,
    /// At the edge of a cell. Spaces and new lines here do not separate it from the cell beside it.
    edge: bool,
    /// For each open table, whether it has a row, and whether another one can stand beside it.
    rows: Vec<(bool, bool)>,
    /// Whether a cell goes on in the next rows, and whether such a row starts here.
    span: bool,
    beside: bool,
    /// Whether a table can stand on the other side of what comes before it.
    floats: bool,
    /// Where each open cell starts in the pieces.
    cells: Vec<usize>,
    /// How many edges of cells came before.
    cell: usize,
    /// Whether a table has started.
    in_table: bool,
    /// Whether something in it can show in another place than it is written, without any style.
    moved: bool,
}

/// Text without a tag in it that a style can hide or put beside another.
#[derive(Default)]
struct Piece {
    text: String,
    /// Whether a style can hide this text, and nothing around it.
    can_hide: bool,
    /// Whether it starts on a new line or in a new box, unless a style changes that.
    apart: bool,
    cell: usize,
}

impl Said {
    fn add(&mut self, text: &str) {
        self.spaced.push_str(text);
        let nothing = |c: char| c.is_ascii_whitespace() || invisible(c);
        let text = if self.edge {
            text.trim_start_matches(nothing)
        } else {
            text
        };
        if !text.is_empty() {
            self.edge = false;
            // `.com` in the next row can stand beside `bank` in a cell that goes on.
            if mem::take(&mut self.beside) && !text.starts_with('.') {
                self.piece().push(' ');
            }
            self.piece().push_str(text);
        }
    }

    /// Something that puts what follows on another line, unless it is at the edge of a cell.
    fn separate(&mut self) {
        if !self.edge {
            self.piece().push(' ');
        }
    }

    /// The end of a cell, without the space before it.
    fn end_cell(&mut self) {
        let start = self.cells.pop().unwrap_or(0);
        while self.pieces.len() > start {
            let Some(piece) = self.pieces.last_mut() else { break };
            piece
                .text
                .truncate(piece.text.trim_end_matches(|c: char| c.is_ascii_whitespace()).len());
            if !piece.text.is_empty() {
                break;
            }
            self.pieces.pop();
        }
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
            cell: self.cell,
        });
    }

    /// A screen reader says these, or the pointer shows them, so they can name a site as the text does.
    fn label(&mut self, tag: &Tag) {
        let labels = ["aria-label", "title"].iter().filter_map(|name| attribute(tag, name));
        self.labels.extend(labels.map(String::from));
    }

    fn pass(&mut self, tag: &Tag, styled: bool) {
        self.label(tag);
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
                    cell: self.cell,
                });
                self.edge = false;
                self.next_piece(true);
            }
            return;
        }
        let start = tag.kind == TagKind::StartTag;
        let edge = if !start {
            let start = self.open.iter().rposition(|(open, _)| open == name);
            let ended = start.map_or(0, |start| self.open.drain(start..).filter(|(_, edge)| *edge).count());
            self.hidden -= ended;
            ended > 0
        } else {
            // A browser shows these first or last, wherever they are written.
            let moved = ["summary", "legend", "caption", "thead", "tfoot"].contains(&name);
            self.moved |= moved;
            // The small text above a word is not part of it, and it can be empty.
            let edge = styled
                || moved
                || ["font", "rt", "ruby"].contains(&name)
                || attribute(tag, "style").is_some()
                || attribute(tag, "hidden").is_some();
            if !EMPTY.contains(&name) {
                self.open.push((name.to_string(), edge));
                self.hidden += usize::from(edge);
            }
            edge
        };
        let inline = INLINE.contains(&name);
        // The words around such a note can also be read as two.
        if !inline || ["ruby", "rt"].contains(&name) {
            self.spaced.push(' ');
        }
        if CELLS.contains(&name) {
            if !start {
                self.end_cell();
            }
            self.cell += 1;
            self.edge = true;
            self.next_piece(true);
            if start {
                self.cells.push(self.pieces.len() - 1);
                self.span |= attribute(tag, "rowspan").is_some();
            }
            return;
        }
        // Two of these can stand side by side.
        let floats = name == "table"
            && attribute(tag, "align")
                .is_some_and(|side| ["left", "right"].iter().any(|one| side.eq_ignore_ascii_case(one)));
        // Whether what follows is below, also at the edge of a cell.
        let mut below = false;
        match (name, start) {
            ("table", true) => {
                self.in_table = true;
                self.floats |= floats;
                self.rows.push((false, floats));
            }
            ("table", false) => below = self.rows.pop().is_some_and(|(_, floats)| !floats),
            ("tr", true) => below = self.rows.last_mut().is_some_and(|(row, _)| mem::replace(row, true)),
            _ => {}
        }
        if below && self.span {
            (below, self.beside) = (false, true);
        }
        if edge {
            self.next_piece(!inline);
        } else if below {
            self.edge = false;
            self.piece().push(' ');
        } else if !inline && !floats {
            self.separate();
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

fn close(open: &mut Option<(Url, Said)>, links: &mut Vec<Link>, leads: &[Lead], ways: Ways, tried: &mut Tried) {
    if let Some((address, said)) = open.take() {
        let names = other_site(&leads[links.len()].to, &said, ways, tried);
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

/// How long a value can be at most when it is written with `escape`.
fn escaped_length(value: &str) -> usize {
    let more = value.bytes().map(|byte| match byte {
        b'"' | 0xc2 => 5,
        b'&' => 4,
        b'<' | b'>' => 3,
        _ => 0,
    });
    value.len() + more.sum::<usize>()
}

/// The sites that a link leads to.
struct Target {
    /// Backward, so that all names under one name stand together.
    sites: BTreeSet<String>,
    letters: bool,
    small: bool,
    from_right: bool,
}

impl Target {
    fn of(address: &Url, ways: Ways) -> Target {
        let sites: BTreeSet<String> = match address.scheme() {
            "mailto" => {
                let more = address
                    .query_pairs()
                    .filter(|(name, _)| name.eq_ignore_ascii_case("to"));
                let people = more.map(|(_, to)| to.into_owned()).chain([percent(address.path())]);
                people
                    .flat_map(|people| {
                        let sites = people.split(',').filter_map(|to| {
                            let host = to.rsplit_once('@')?.1;
                            let url = Url::parse(&format!("https://{host}")).ok().filter(|_| !host.is_ascii());
                            Some(backward(&bare(url.as_ref().and_then(Url::host_str).unwrap_or(host))))
                        });
                        sites.collect::<Vec<_>>()
                    })
                    .collect()
            }
            _ => address
                .host_str()
                .map(|host| backward(&bare(host)))
                .into_iter()
                .collect(),
        };
        Target {
            sites,
            letters: ways.letters,
            small: ways.small,
            from_right: ways.from_right,
        }
    }

    /// The first site in a word that is another one. `example.com` is the same as `shop.example.com`, in both directions.
    fn other(&self, word: &str, reading: Reading) -> Option<String> {
        let letters = self.letters;
        self.other_of(&sites_in(word, Reading { letters, ..reading }), reading)
    }

    /// The same for names that are read already.
    fn other_of(&self, named: &[String], reading: Reading) -> Option<String> {
        let other = named.iter().find(|named| {
            let site = backward(&bare(named));
            let below = format!("{site}.");
            let next = self.sites.range(below.clone()..).next();
            let parent = || {
                site.match_indices('.')
                    .any(|(end, _)| self.sites.contains(&site[..end]))
            };
            // `Shop` beside `example.com` is not `shopexample.com`.
            let beside = || reading.apart && site.char_indices().any(|(end, _)| self.sites.contains(&site[..end]));
            !self.sites.contains(&site) && !beside() && !next.is_some_and(|next| next.starts_with(&below)) && !parent()
        });
        other.cloned()
    }
}

/// How a word is read.
#[derive(Clone, Copy, Default)]
struct Reading {
    /// Nothing else is in the link.
    whole: bool,
    /// Its parts may stand in two cells or on two lines.
    apart: bool,
    /// Two lines may meet in it, as in `soon.today`.
    seam: bool,
    /// A style can change capital and small letters.
    letters: bool,
    /// What looks like a letter of a language without spaces is part of the name.
    joined: bool,
}

fn backward(site: &str) -> String {
    site.chars().rev().collect()
}

/// The end of a name that is longer than any site has.
fn short(name: &str) -> &str {
    if name.len() <= LONGEST_NAME {
        return name;
    }
    let end = &name[name.ceil_char_boundary(name.len() - LONGEST_NAME)..];
    end.split_once('.').map_or(end, |(_, end)| end)
}

fn has_dot(word: &str) -> bool {
    word.trim_matches('.').contains('.')
}

fn bare(host: &str) -> String {
    let host = short(host.trim_end_matches('.')).to_lowercase();
    let short = host.strip_prefix("www.").filter(|short| short.contains('.'));
    short.map(String::from).unwrap_or(host)
}

/// An ordinary dot for each character that looks like one. After Chinese or Japanese text, a full stop ends a sentence.
fn ordinary_dot(before: Option<char>, c: char) -> Option<char> {
    let c = match c {
        // Nobody sees a space this narrow in a name. After a dot, it is as in `z. B.`
        '\u{2004}'..='\u{200a}' | '\u{202f}' | '\u{205f}' if before != Some('.') => return None,
        '\u{3002}' | '\u{ff61}' | '\u{ff0e}' if before.is_some_and(without_spaces) => ' ',
        c if DOTS.contains(c) => '.',
        c => c,
    };
    Some(c)
}

/// A site can stand directly beside them, because their language has no spaces, or puts short words directly before others.
fn beside_a_site(c: char) -> bool {
    without_spaces(c) || matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefe}')
}

/// Letters of languages that put no space between words.
fn without_spaces(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1100}'..='\u{11ff}' | '\u{1780}'..='\u{17ff}' | '\u{3005}'..='\u{3007}' | '\u{3040}'..='\u{318f}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7ff}' | '\u{f900}'..='\u{faff}' | '\u{ff66}'..='\u{ffdc}' | '\u{20000}'..='\u{3ffff}')
}

/// Digits and marks of the languages in `beside_a_site`. They make no word alone, and some look like a letter `o` or like nothing.
fn is_sign(c: char) -> bool {
    matches!(c, '\u{591}'..='\u{5bd}' | '\u{5bf}' | '\u{5c1}'..='\u{5c2}' | '\u{5c4}'..='\u{5c5}' | '\u{5c7}' | '\u{610}'..='\u{61a}' | '\u{64b}'..='\u{669}' | '\u{670}' | '\u{6d6}'..='\u{6dc}' | '\u{6df}'..='\u{6e4}' | '\u{6e7}'..='\u{6e8}' | '\u{6ea}'..='\u{6ed}' | '\u{6f0}'..='\u{6f9}' | '\u{711}' | '\u{730}'..='\u{74a}' | '\u{7a6}'..='\u{7b0}' | '\u{7c0}'..='\u{7c9}' | '\u{7eb}'..='\u{7f3}' | '\u{7fd}' | '\u{816}'..='\u{819}' | '\u{81b}'..='\u{823}' | '\u{825}'..='\u{827}' | '\u{829}'..='\u{82d}' | '\u{859}'..='\u{85b}' | '\u{897}'..='\u{89f}' | '\u{8ca}'..='\u{8ff}')
        || matches!(c, '\u{e31}' | '\u{e34}'..='\u{e3a}' | '\u{e47}'..='\u{e4e}' | '\u{e50}'..='\u{e59}' | '\u{eb1}' | '\u{eb4}'..='\u{ebc}' | '\u{ec8}'..='\u{ece}' | '\u{ed0}'..='\u{ed9}')
        || matches!(c, '\u{102b}'..='\u{103e}' | '\u{1040}'..='\u{1049}' | '\u{1056}'..='\u{1059}' | '\u{105e}'..='\u{1060}' | '\u{1062}'..='\u{1064}' | '\u{1067}'..='\u{106d}' | '\u{1071}'..='\u{1074}' | '\u{1082}'..='\u{108d}' | '\u{108f}'..='\u{109d}')
        || matches!(c, '\u{17b4}'..='\u{17d3}' | '\u{17dd}' | '\u{17e0}'..='\u{17e9}' | '\u{17f0}'..='\u{17f9}' | '\u{3007}' | '\u{3099}'..='\u{309a}' | '\u{fb1e}')
}

/// A piece of a link as a person sees it. The words at its ends are ready, because they are read again and again.
struct Bit {
    text: String,
    can_hide: bool,
    apart: bool,
    cell: usize,
    /// The start of its first word, and the end of its last one.
    first: String,
    last: String,
    /// Whether a word ends or starts in it.
    ends: bool,
}

impl Bit {
    fn new(text: String, piece: &Piece, apart: bool) -> Bit {
        Bit::with(text, piece.can_hide, piece.cell, apart)
    }

    fn with(text: String, can_hide: bool, cell: usize, apart: bool) -> Bit {
        let (first, last) = (
            text.split(between_words).next().unwrap_or(""),
            text.rsplit(between_words).next().unwrap_or(""),
        );
        Bit {
            first: first[..first.floor_char_boundary(LONGEST_NAME)].to_string(),
            last: last[last.ceil_char_boundary(last.len().saturating_sub(LONGEST_NAME))..].to_string(),
            ends: last.len() < text.len(),
            can_hide,
            cell,
            apart,
            text,
        }
    }
}

/// The pieces of one cell as a line from right to left shows them: the dots at each edge stand on the other side.
fn from_right(cell: &[&Bit]) -> Vec<Bit> {
    let mut texts: Vec<String> = cell.iter().map(|bit| bit.text.clone()).collect();
    let dots = |text: &str| text.chars().filter(|c| *c == '.').count();
    let (mut before, mut after) = (0, 0);
    for text in &mut texts {
        let rest = text.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
        after += dots(&text[..text.len() - rest.len()]);
        *text = rest.to_string();
        if !text.is_empty() {
            break;
        }
    }
    for text in texts.iter_mut().rev() {
        let rest = text.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
        before += dots(&text[rest.len()..]);
        *text = rest.to_string();
        if !text.is_empty() {
            break;
        }
    }
    let all: String = texts.concat();
    let word = all.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
    // `Shop now.` is a sentence, and its dot does not make an end of `Shop`.
    let sentence = word.starts_with(char::is_uppercase)
        && word.contains(char::is_lowercase)
        && !OLDEST.contains(&&*word.to_lowercase());
    if let (false, Some(first)) = (sentence, texts.first_mut()) {
        first.insert_str(0, &".".repeat(before.min(1)));
    }
    if let Some(last) = texts.last_mut() {
        last.push_str(&".".repeat(after.min(1)));
    }
    let bits = cell.iter().zip(texts);
    bits.map(|(bit, text)| Bit::with(text, bit.can_hide, bit.cell, bit.apart))
        .collect()
}

/// The site that the text of a link names, if the address leads to another one.
fn other_site(to: &Target, said: &Said, ways: Ways, tried: &mut Tried) -> Option<String> {
    // Without what nobody sees.
    let plain = |text: &str| {
        let mut before = None;
        let text = text.chars().filter(|c| !invisible(*c)).filter_map(|c| {
            let c = ordinary_dot(before, c)?;
            before = Some(c);
            Some(c)
        });
        tidy(Some(&text.collect::<String>()), usize::MAX)
    };
    // `tidy` takes away the spaces at the ends, and they separate words.
    let space = |at: Option<char>| if at.is_some_and(char::is_whitespace) { " " } else { "" };
    let mut pieces: Vec<Bit> = vec![];
    let mut was_apart = false;
    for piece in &said.pieces {
        was_apart |= piece.apart;
        let (first, last) = (space(piece.text.chars().next()), space(piece.text.chars().last()));
        let text = format!("{first}{}{last}", plain(&piece.text));
        if !text.is_empty() {
            pieces.push(Bit::new(text, piece, mem::take(&mut was_apart)));
        }
    }
    // Each text is read alone, so that a label cannot change how the words of the link are read.
    let named_in = |text: &str| {
        let words = || {
            text.split(between_words)
                .filter(|word| word.contains(char::is_alphanumeric))
        };
        let reading = Reading {
            whole: words().nth(1).is_none(),
            ..Reading::default()
        };
        words().find_map(|word| to.other(word, reading))
    };
    let named = named_in(&plain(&said.spaced));
    let pieces: Vec<&Bit> = pieces.iter().collect();
    named
        .or_else(|| join_pieces(&pieces, to, tried))
        .or_else(|| {
            // The first cell of a row stands on the right.
            let backward: Vec<&Bit> = pieces
                .chunk_by(|a, b| a.cell == b.cell)
                .rev()
                .flatten()
                .copied()
                .collect();
            if said.cell == 0 || !(ways.from_right || said.floats) {
                return None;
            }
            join_pieces(&backward, to, tried).or_else(|| {
                let cells = backward.chunk_by(|a, b| a.cell == b.cell);
                let turned: Vec<Bit> = cells.flat_map(from_right).collect();
                let dots = ways.from_right && turned.iter().zip(&backward).any(|(a, b)| a.text != b.text);
                dots.then(|| join_pieces(&turned.iter().collect::<Vec<_>>(), to, tried))?
            })
        })
        .or_else(|| {
            let moves = ways.moves || ways.from_right || said.floats || said.moved;
            moves.then(|| moved_name(&pieces, to, tried))?
        })
        .or_else(|| said.labels.iter().find_map(|label| named_in(&plain(label))))
        .or_else(|| {
            // Nobody sees the narrowest space, also after a dot. This reading is one more, so that `bank.com. Log in`
            // still asks.
            let narrowest = '\u{200a}';
            let without = || named_in(&plain(&said.spaced.replace(narrowest, "")));
            said.spaced.contains(narrowest).then(without)?
        })
}

fn between_words(c: char) -> bool {
    c.is_whitespace() || "<>()[]{}\"'\u{201c}\u{201d}\u{2018}\u{2019},;|".contains(c)
}

/// How much was tried for all links of a message.
#[derive(Default)]
struct Tried {
    joins: usize,
    steps: usize,
    /// How much text was read in other orders.
    ordered: usize,
    /// How many ends were tried with pieces that a style can move.
    moved: usize,
}

/// The other site that the pieces name, if a style hides some of them.
fn join_pieces(pieces: &[&Bit], to: &Target, tried: &mut Tried) -> Option<String> {
    // Nobody writes a link like this. What it shows is not known, so the person decides.
    let unknown = |steps: &mut usize, over: bool| {
        let named = could_name(pieces, steps, over);
        let all: String = named.then(|| pieces.iter().map(|piece| &*piece.text).collect())?;
        let word = all.split(between_words).find(|word| has_dot(word))?;
        Some(word.chars().take(100).collect())
    };
    // Whether a word can start with this piece: the one before it can be hidden, or its last word has ended.
    let mut can_start = true;
    for (start, piece) in pieces.iter().enumerate() {
        let starts_a_word = can_start || piece.ends;
        can_start = piece.can_hide || piece.last.is_empty();
        if piece.last.is_empty() || !starts_a_word {
            continue;
        }
        // The next piece, the word so far, whether something puts them on two lines, and whether two sentences may meet in it.
        let mut ways = vec![(start + 1, piece.last.clone(), false, false)];
        while let Some((next, word, apart, seam)) = ways.pop() {
            tried.joins += 1;
            if tried.joins > MOST_JOINS {
                return unknown(&mut tried.steps, true);
            }
            // Where the word ends, if this piece does not go on.
            let (ended, apart, seam) = match pieces.get(next) {
                None => (word, apart, seam),
                Some(piece) => {
                    let whole = !piece.ends && piece.first.len() == piece.text.len() && word.len() <= LONGEST_NAME;
                    let apart = apart || piece.apart;
                    if next > start + MOST_PIECES {
                        // The rest of the word can hold anything.
                        if whole {
                            return unknown(&mut tried.steps, false);
                        }
                        (word, apart, seam)
                    } else {
                        if piece.can_hide {
                            ways.push((next + 1, word.clone(), apart, seam));
                        }
                        if apart && !to.small && new_sentence(&word, &piece.first) {
                            (word, apart, seam)
                        } else {
                            let seam = seam || (apart && word.ends_with('.') && !piece.first.starts_with('.'));
                            let word = word + &piece.first;
                            if whole {
                                ways.push((next + 1, word, apart, seam));
                                continue;
                            }
                            (word, apart, seam)
                        }
                    }
                }
            };
            let reading = Reading {
                apart,
                seam,
                ..Reading::default()
            };
            if let Some(site) = Some(ended)
                .filter(|word| has_dot(word))
                .and_then(|word| to.other(&word, reading))
            {
                return Some(site);
            }
        }
    }
    None
}

/// The other site that the pieces could name in another order, which a style can give them. Which order shows is not known, so
/// it is enough that a piece holds an end of a site after a dot, or a dot that other pieces could complete to one.
/// Known limit: only the pieces of one link are looked at, not a link and what stands beside it.
fn moved_name(pieces: &[&Bit], to: &Target, tried: &mut Tried) -> Option<String> {
    let named = |bit: &&&Bit| bit.text.contains(|c: char| c.is_alphanumeric() || c == '.');
    pieces.iter().filter(named).nth(1)?;
    let letters = |word: &str| {
        let start = word.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
        start.to_lowercase()
    };
    let digits = |word: &str| word.chars().all(char::is_numeric);
    // The first and last word of each piece without the spaces around it, and whether it has more than one.
    let words: Vec<(&str, &str, bool)> = pieces
        .iter()
        .map(|piece| {
            let text = piece.text.trim();
            let first = text.split(between_words).next().unwrap_or("");
            let last = text.rsplit(between_words).next().unwrap_or("");
            let cut = |at: usize| first.floor_char_boundary(at);
            let last = &last[last.ceil_char_boundary(last.len().saturating_sub(LONGEST_NAME))..];
            (&first[..cut(LONGEST_NAME)], last, first.len() < text.len())
        })
        .collect();
    // Each first word once, with its piece if only one piece starts with it, because a piece does not complete itself.
    let mut nexts: BTreeMap<(&str, bool), Option<usize>> = BTreeMap::new();
    for (place, &(first, _, more)) in words.iter().enumerate() {
        if !first.is_empty() {
            nexts
                .entry((first, more))
                .and_modify(|only| *only = None)
                .or_insert(Some(place));
        }
    }
    // An end can be spelled in several short pieces, as `n` and `et`.
    let parts: BTreeSet<String> = words
        .iter()
        .filter(|(first, _, more)| !more && first.chars().count() <= 4 && first.chars().all(char::is_alphanumeric))
        .filter(|(first, ..)| !digits(first))
        .map(|(first, ..)| first.to_lowercase())
        .collect();
    let end_place = words.iter().rposition(|(first, ..)| !first.is_empty());
    let one_word_each = words.iter().all(|&(_, _, more)| !more);
    for (place, &(first, last, more)) in words.iter().enumerate() {
        for (word, at_end) in [(first, false), (last, true)] {
            let Some((before, end)) = word.rsplit_once('.') else {
                continue;
            };
            let named = before.contains(char::is_alphanumeric);
            let start = letters(end);
            // The address of the link itself can be in a piece.
            let reading = Reading::default();
            let found = !sites_in(word, reading).is_empty();
            if found && to.other(word, reading).is_none() {
                continue;
            }
            // `ASP.NET` is a whole word, which is no site. `bank.c` can still go on.
            if !found && named && is_an_end(&start) {
                continue;
            }
            let shown = || Some(word.chars().take(100).collect());
            if often_an_end(&start) || (is_an_end(&start) && (end.contains('/') || !in_list(CODE, &start))) {
                return shown();
            }
            // Only a dot at the end of a piece can go on in another one.
            if !at_end || start.len() != end.len() {
                continue;
            }
            // After a sentence, `by` and `in` are words. After `bank.` alone, they are ends, and also beside a dot that is a
            // piece of its own. Known limit: not if that dot comes last, as in "<b>Contact</b> <b>us</b>."
            let alone = !more && (named || (one_word_each && end_place != Some(place)));
            let is_word = |part: &str| !alone && in_list(WORDS, part);
            for (&(next, goes_on), &only) in &nexts {
                if only == Some(place) {
                    continue;
                }
                tried.moved += 1;
                if tried.moved > MOST_ENDS {
                    return shown();
                }
                let part = letters(next);
                // `App` after `bank.` alone can be its end. After a sentence, or if it is longer, it starts the next one.
                let short = alone && !goes_on && part.chars().count() <= 3;
                let sentence = !short
                    && !to.small
                    && new_sentence(word, next)
                    && (more || goes_on || next.contains(char::is_lowercase));
                // `kim_92` is one name.
                let joined = next
                    .to_lowercase()
                    .strip_prefix(&part)
                    .is_some_and(|rest| rest.starts_with('_'));
                if part.is_empty() || digits(&part) || is_word(&part) || sentence || joined {
                    continue;
                }
                let end = format!("{start}{part}");
                if often_an_end(&end) || (next.contains('/') && is_an_end(&end)) {
                    return shown();
                }
            }
            // After a sentence, short pieces are things to choose from, such as sizes or days.
            if more {
                continue;
            }
            // Two short pieces, or three if the first two are very short.
            let mut so_far = vec![(start, 0)];
            while let Some((joined, count)) = so_far.pop() {
                for part in parts.iter().filter(|part| !is_word(part)) {
                    tried.moved += 1;
                    if tried.moved > MOST_ENDS {
                        return shown();
                    }
                    let end = format!("{joined}{part}");
                    if count > 0 && often_an_end(&end) {
                        return shown();
                    }
                    if count == 0 || (count == 1 && end.len() <= 3) {
                        so_far.push((end, count + 1));
                    }
                }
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
    before.ends_with('.') && next.starts_with(char::is_uppercase) && !OLDEST.contains(&&*word)
}

/// Ordinary words that are also ends of sites.
const WORDS: &str = "am as at be by do in is it me my no of so to us we you";

/// These are the ends of sites, however they are written.
const OLDEST: &[&str] = &["com", "net", "org", "edu", "gov"];

/// Whether the pieces of a word can make the end of a site after a dot, if any of them can be hidden. When the tries are over, nothing
/// else looks at what is around it.
fn could_name(pieces: &[&Bit], steps: &mut usize, over: bool) -> bool {
    /// No end is longer.
    const LONGEST_END: usize = 24;
    const FREE_STEPS: usize = 8;
    let sure = over
        && pieces
            .iter()
            .any(|piece| ["//", "www.", "@"].iter().any(|sign| piece.text.contains(sign)));
    // `run` is the end of a site in `bank.run/login`, and not in `Now.run`.
    let is_end = |end: &str, after: &str| {
        !end.is_empty() && (often_an_end(end) || (over && (sure || after.starts_with('/')) && is_an_end(end)))
    };
    // Each start of an end that the pieces so far can say.
    let mut starts: HashSet<String> = HashSet::new();
    for piece in pieces {
        for (number, word) in piece.text.split(between_words).enumerate() {
            if number > 0 {
                starts.clear();
            }
            if word.is_empty() {
                continue;
            }
            // The first few cost nothing, so that an ordinary long message does not use up the steps.
            *steps += starts.len().saturating_sub(FREE_STEPS);
            if *steps > MOST_STEPS {
                return true;
            }
            let word = word.to_lowercase();
            let letters = word.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
            let mut next = if piece.can_hide { starts.clone() } else { HashSet::new() };
            for start in &starts {
                let end = format!("{start}{letters}");
                if !letters.is_empty() && is_end(&end, &word[letters.len()..]) {
                    return true;
                }
                if letters.len() == word.len() && end.len() <= LONGEST_END {
                    next.insert(end);
                }
            }
            if let Some((before, end)) = word.rsplit_once('.') {
                let letters = end.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                if !before.contains(char::is_alphanumeric) && is_end(letters, &end[letters.len()..]) {
                    return true;
                }
                if end.len() <= LONGEST_END {
                    next.insert(end.to_string());
                }
            }
            starts = next;
        }
    }
    false
}

/// Whether sites end with it. It is in small letters, and in the form that starts with `xn--` if it has other ones.
fn is_an_end(end: &str) -> bool {
    in_list(COUNTRIES, end) || psl::suffix(end.as_bytes()).is_some_and(|end| end.is_known())
}

/// Also when nothing around it says that this is a site.
fn often_an_end(end: &str) -> bool {
    is_old_end(end) || (is_an_end(end) && !in_list(FILES, end) && !in_list(CODE, end))
}

fn is_old_end(end: &str) -> bool {
    SITES.contains(&end) || in_list(COUNTRIES, end)
}

fn in_list(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|one| one == word)
}

/// `example.com` in `https://example.com/a`, `example.com`, `Website:example.com`, and `ana@example.com`.
fn sites_in(word: &str, reading: Reading) -> Vec<String> {
    let mut found = sites_as_written(word, reading);
    // These also stand between words where nobody writes spaces, so they are read in both ways.
    if word.contains(|c| narrow(c) != c) {
        // A circle at an end of a word, or after a sign such as a colon, is a bullet. In an address, it is a letter.
        let circles = ['\u{25cb}', '\u{25ef}'];
        let mut read = String::new();
        for c in word.trim_end_matches(circles).chars() {
            let before = read.chars().last().unwrap_or(' ');
            if !circles.contains(&c) || in_a_name(before) || "/@".contains(before) {
                read.push(narrow(c));
            }
        }
        let more = sites_as_written(&read, reading);
        // `9.99` after such an `@` is a price, and not the short form of a number of a computer.
        let number = |site: &String| site.parse::<std::net::Ipv4Addr>().is_ok() && !read.contains(&**site);
        found.extend(more.into_iter().filter(|site| !number(site)));
    }
    found
}

/// The ordinary form of a wide or small sign, as in Chinese and Japanese text, and of a circle.
fn narrow(c: char) -> char {
    match c {
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        '\u{fe55}' => ':',
        '\u{fe56}' => '?',
        '\u{fe5f}' => '#',
        '\u{fe6b}' => '@',
        // Circles, which look like the letter.
        '\u{25cb}' | '\u{25ef}' => 'o',
        _ => c,
    }
}

fn sites_as_written(word: &str, reading: Reading) -> Vec<String> {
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
        let path = rest[host.len()..].strip_prefix('/');
        // `build.sh/deploy.sh` is about two files.
        let file = |name: &str| {
            name.rsplit_once('.')
                .is_some_and(|(_, end)| end == "txt" || in_list(FILES, end))
        };
        let files = path.is_some_and(|path| file(host) && file(path));
        for (number, part) in parts.enumerate() {
            let name = part.trim_end_matches(|c| !in_a_name(c));
            let before = person;
            person = part.ends_with('@') && !name.is_empty() && number + 1 < count;
            if !person || whole {
                let sure = if whole || before {
                    Sure::Yes
                } else if path.is_some() && !files && number + 1 == count {
                    Sure::Real
                } else {
                    Sure::No
                };
                found.extend(sites_of(name, sure, reading));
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
        // Some letters among these signs look like ordinary ones, and browsers read them so.
        '\u{80}'..='\u{bf}' | '\u{2000}'..='\u{2bff}' | '\u{3000}'..='\u{303f}' => c.is_alphabetic(),
        c => c.is_alphanumeric() || !c.is_ascii(),
    }
}

/// What is around a name says about it.
#[derive(Clone, Copy, PartialEq)]
enum Sure {
    /// It is a site.
    Yes,
    /// It is one if it has a real end.
    Real,
    No,
}

/// The sites that a name says. The words directly around a site are not part of it.
fn sites_of(name: &str, sure: Sure, reading: Reading) -> Vec<String> {
    if !name.contains(beside_a_site) {
        return site(name, sure, reading).into_iter().collect();
    }
    let name = name.trim_matches(|c: char| !c.is_alphanumeric());
    let whole = without_words_after(name).map(|name| name.rfind("www.").map_or(name, |start| &name[start..]));
    let parts = name.split(beside_a_site).filter(|part| !part.starts_with('.'));
    let mut alone = vec![];
    let mut covered = whole.is_none();
    for part in parts {
        if let Some(site) = site(part, sure, reading) {
            covered |=
                whole.is_some_and(|whole| whole.ends_with(part.trim_end_matches(|c: char| !c.is_alphanumeric())));
            alone.push(site);
        }
    }
    if !covered {
        alone.extend(whole.and_then(|whole| site(whole, sure, reading)));
    }
    let joined = Reading {
        joined: true,
        ..reading
    };
    let is_site = |part: &str| site(part, sure, reading).is_some();
    alone.extend(
        joined_parts(name, is_site)
            .iter()
            .filter_map(|part| site(part, sure, joined)),
    );
    alone
}

/// The parts of a name in which a digit, a mark, or one letter of a language without spaces stands inside another word, where it only
/// looks like one of its letters or like nothing.
fn joined_parts(name: &str, is_site: impl Fn(&str) -> bool) -> Vec<&str> {
    let other_letter = |c: char| c.is_alphabetic() && !beside_a_site(c);
    let (mut parts, mut start, mut at, mut joined) = (vec![], 0, 0, false);
    while let Some(next) = name[at..].find(beside_a_site) {
        let from = at + next;
        at = name[from..]
            .find(|c| !beside_a_site(c))
            .map_or(name.len(), |length| from + length);
        let (before, after) = (&name[start..from], &name[at..]);
        // No name is longer. Without this, a long one is read again for each letter.
        let near = &before[before.ceil_char_boundary(before.len().saturating_sub(LONGEST_NAME))..];
        let mut letters = name[from..at].chars().filter(|c| !is_sign(*c));
        let inside = match (letters.next(), letters.next()) {
            (None, _) => !before.is_empty(),
            // Between two words, as in `example.com` and `example.org` with a short word between them, it is a word.
            (Some(letter), None) => {
                letter.is_alphabetic()
                    && before.ends_with(other_letter)
                    && after.starts_with(other_letter)
                    && could_be_inside(near, after)
                    && !is_site(near)
            }
            _ => false,
        };
        if !inside {
            if joined {
                parts.push(before);
            }
            start = at;
        }
        joined = inside;
    }
    if joined {
        parts.push(&name[start..]);
    }
    parts
}

/// Whether one letter between these can be meant to complete a name. After the last dot, it must make an ordinary end: `c` and `m` can
/// be `com`, and `js` and `npm` are two words.
fn could_be_inside(before: &str, after: &str) -> bool {
    let rest = after.find(|c: char| !c.is_alphanumeric() || beside_a_site(c));
    let (after, more) = after.split_at(rest.unwrap_or(after.len()));
    let Some((_, before)) = before.rsplit_once('.').filter(|_| !more.starts_with('.')) else {
        return true;
    };
    let (before, after) = (before.to_lowercase(), after.to_lowercase());
    is_old_end(&format!("{before}{after}")) || ('a'..='z').any(|c| is_old_end(&format!("{before}{c}{after}")))
}

/// Ends of sites as people write them in Russian and Greek letters. Those that are real ones are not here.
const SPELLED_ENDS: &str = "\u{43d}\u{435}\u{442} \u{434}\u{435} \u{438}\u{43d}\u{444}\u{43e} \u{3b3}\u{3c1} \u{3b4}\u{3b5} \u{3ba}\u{3bf}\u{3bc} \u{3bf}\u{3c1}\u{3b3}";

/// Letters that look like the first one of their row.
pub(crate) const LOOKALIKES: &[&str] = &[
    "a\u{e0}\u{e1}\u{e2}\u{e3}\u{e4}\u{e5}\u{101}\u{103}\u{105}\u{3b1}\u{3ac}\u{430}",
    "b\u{3b2}\u{432}\u{44c}",
    "c\u{e7}\u{107}\u{109}\u{10b}\u{10d}\u{3c2}\u{441}",
    "d\u{f0}\u{10f}\u{111}",
    "e\u{e8}\u{e9}\u{ea}\u{eb}\u{113}\u{115}\u{117}\u{119}\u{11b}\u{3b5}\u{3ad}\u{435}\u{450}\u{451}\u{454}",
    "g\u{11d}\u{11f}\u{121}\u{123}",
    "h\u{125}\u{127}\u{43d}\u{452}\u{45b}",
    "i\u{ec}\u{ed}\u{ee}\u{ef}\u{129}\u{12b}\u{12d}\u{12f}\u{131}\u{3b9}\u{3af}\u{3ca}\u{390}\u{456}\u{457}",
    "j\u{135}\u{3f3}\u{458}",
    "k\u{137}\u{138}\u{3ba}\u{43a}\u{45c}",
    "l\u{13a}\u{13c}\u{13e}\u{140}\u{142}",
    // In italics, the last one looks like it.
    "m\u{3bc}\u{43c}\u{442}",
    "n\u{f1}\u{144}\u{146}\u{148}\u{14b}\u{3b7}\u{3ae}\u{43f}",
    "o\u{f0}\u{f2}\u{f3}\u{f4}\u{f5}\u{f6}\u{f8}\u{14d}\u{14f}\u{151}\u{3bf}\u{3cc}\u{3c3}\u{43e}",
    "p\u{fe}\u{3c1}\u{440}",
    "r\u{155}\u{157}\u{159}\u{433}\u{453}\u{491}",
    "s\u{15b}\u{15d}\u{15f}\u{161}\u{455}",
    "t\u{163}\u{165}\u{167}\u{3c4}\u{442}",
    "u\u{f9}\u{fa}\u{fb}\u{fc}\u{169}\u{16b}\u{16d}\u{16f}\u{171}\u{173}\u{3c5}\u{3cd}\u{3cb}\u{3b0}\u{438}\u{439}",
    "v\u{3bd}",
    "w\u{175}\u{3c9}\u{3ce}\u{448}",
    "x\u{3c7}\u{445}",
    "y\u{fd}\u{ff}\u{177}\u{3b3}\u{443}\u{45e}",
    "z\u{17a}\u{17c}\u{17e}\u{3b6}",
    // Capital letters that look like another one than the small letters do.
    "H\u{3b7}\u{3ae}",
    "N\u{3bd}",
    "Y\u{3c5}\u{3cd}\u{3cb}\u{3b0}",
];

/// A short form and a word beside a dot in one script, as `St.P\u{f6}lten` and the Russian and Greek ones. The end is not a real one,
/// and nothing after the first dot looks like a real one either.
fn only_words(name: &str, end: &str, host: &str) -> bool {
    /// Short forms have no more letters. With more, it can be a name that people know.
    const SHORT: usize = 3;
    /// Few short forms stand before a word that starts with these and an umlaut. `fr` is not here because of `fr\u{fc}h`.
    const COMMON: [&str; 5] = ["at", "ch", "de", "eu", "nl"];
    let script = |c: char| match c.to_lowercase().next().unwrap_or(c) {
        'a'..='z' | '\u{df}'..='\u{17f}' => Some('a'),
        '\u{390}' | '\u{3ac}'..='\u{3ce}' => Some('\u{3b1}'),
        '\u{430}'..='\u{45f}' | '\u{491}' => Some('\u{430}'),
        _ => None,
    };
    // An accent can be a character of its own.
    let accent = |c: &char| matches!(c, '\u{300}'..='\u{36f}');
    let mut letters = name
        .chars()
        .filter(|c| !accent(c) && !c.is_ascii_digit() && !".-_".contains(*c));
    let Some(first) = letters.next().and_then(script) else {
        return false;
    };
    if !letters.all(|c| script(c) == Some(first)) {
        return false;
    }
    let before = name.strip_suffix(end).unwrap_or("").trim_end_matches('.');
    let digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    if end.starts_with(|c: char| c.is_ascii_digit()) {
        // The short form of a year or of money after a number.
        let unit = end.trim_start_matches(|c: char| c.is_ascii_digit());
        let short = unit.chars().count() <= SHORT && unit.chars().all(char::is_alphabetic);
        return first != 'a' && short && before.split('.').all(digits);
    }
    if host.rsplit('.').next().is_some_and(is_an_end) {
        // The short form of a city, before the one that has an end of its own.
        return before == "\u{433}" && end == "\u{41c}\u{43e}\u{441}\u{43a}\u{432}\u{430}";
    }
    let is_short = |label: &str| label.chars().filter(|c| !accent(c)).count() <= SHORT;
    if !before.split('.').all(is_short) || end.contains(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let looks_like = |text: &str, capital: bool| {
        let letter = |c: char| {
            let rows = LOOKALIKES.iter().filter(|row| row.contains(c));
            let mut rows = rows.filter_map(|row| row.chars().next());
            let small = rows.next();
            let look = if capital { rows.next().or(small) } else { small };
            look.map_or(c, |c| c.to_ascii_lowercase())
        };
        let letters = text.chars().filter(|c| !accent(c));
        letters.map(letter).collect::<String>()
    };
    let is_old = |text: &str| OLDEST.iter().any(|end| text.starts_with(end));
    let is_real = |text: &str| is_an_end(text) || is_old(text) || in_list(SPELLED_ENDS, text);
    // `com.` can be the end of what is before it.
    let mut first = before.split('.').map(str::to_lowercase);
    if first.any(|label| {
        is_old(&label)
            || [false, true]
                .iter()
                .any(|capital| is_old(&looks_like(&label, *capital)))
    }) {
        return false;
    }
    // `com` and more letters, also in the middle. The first word can be `St`, which is the end of a country.
    let lower = name.to_lowercase();
    let mut after = lower.split('.').skip(1).flat_map(|label| label.split(['-', '_']));
    let plain = |text: &str| text.chars().filter(char::is_ascii_alphabetic).collect::<String>();
    // `dhl.de` and a word directly after it that starts with an umlaut, which can be two characters.
    let joined = |label: &str| {
        let more = COMMON.iter().find_map(|end| label.strip_prefix(end)).unwrap_or("");
        let mut more = more.chars().flat_map(char::to_lowercase);
        matches!(
            (more.next(), more.next()),
            (Some('\u{e4}' | '\u{f6}' | '\u{fc}'), _) | (Some('a' | 'o' | 'u'), Some('\u{308}'))
        )
    };
    if name.split('.').skip(1).any(joined) {
        return false;
    }
    !after.any(|text| {
        is_real(text)
            || is_real(&plain(text))
            || [false, true].iter().any(|capital| is_real(&looks_like(text, *capital)))
    })
}

/// The name up to the end of a site, as in `example.com` and a word directly after it.
fn without_words_after(name: &str) -> Option<&str> {
    /// No such end has more letters.
    const LONGEST_END: usize = 12;
    /// Nobody writes more dots after a site.
    const MOST_DOTS: usize = 8;
    let is_end = |end: &str| {
        let host = Url::parse(&format!("https://a.{end}")).ok();
        host.is_some_and(|url| url.host_str().is_some_and(|host| is_an_end(&host[2..])))
    };
    let last = name.rsplit('.').next().unwrap_or("");
    if !last.contains(beside_a_site) && last.parse::<u8>().is_err() {
        return Some(name);
    }
    // A label that starts with a letter is the end of this name, even if it is not a real one.
    let mut over = false;
    name.rmatch_indices('.').take(MOST_DOTS).find_map(|(dot, _)| {
        let end = name[dot + 1..].split('.').next().unwrap_or("");
        let latin = end.split(|c| c == '-' || beside_a_site(c)).next().unwrap_or("");
        if over {
            return None;
        }
        if !latin.is_empty() {
            over = latin.starts_with(char::is_alphabetic);
            return is_end(latin).then(|| &name[..dot + 1 + latin.len()]);
        }
        let places = end.char_indices().map(|(at, c)| at + c.len_utf8()).take(LONGEST_END);
        let length = places.filter(|length| is_end(&end[..*length])).last()?;
        Some(&name[..dot + 1 + length])
    })
}

/// The site that a name says.
fn site(name: &str, sure: Sure, reading: Reading) -> Option<String> {
    let mut name = short(name.trim_matches(|c: char| !c.is_alphanumeric()));
    let mut written = name.rsplit_once('.')?.1;
    // `example.com-login`
    if let Some((end, more)) = written
        .split_once('-')
        .filter(|(end, _)| end.eq_ignore_ascii_case("com"))
    {
        name = &name[..name.len() - more.len() - 1];
        written = end;
    }
    let sure = match name.get(..4) {
        Some(start) if start.eq_ignore_ascii_case("www.") => Sure::Yes,
        _ => sure,
    };
    let host = match Url::parse(&format!("https://{name}")) {
        Ok(url) => url.host_str()?.to_string(),
        // No browser opens it, and a person can still read it as another name.
        Err(_) if reading.joined => name.to_lowercase(),
        Err(_) => return None,
    };
    let last = host.rsplit_once('.')?.1;
    if reading.joined && !written.contains(|c: char| c.is_alphabetic() && !beside_a_site(c)) {
        return None;
    }
    // Words that need no space can stand after any dot.
    let words = !reading.joined && written.contains(beside_a_site);
    let foreign = last.starts_with("xn--") || !last.is_ascii();
    let real = is_an_end(last) || (foreign && !words);
    if sure == Sure::Yes {
        let is_name = last.len() > 1 && last.starts_with(|c: char| c.is_ascii_alphabetic());
        let number = last.parse::<u8>().is_ok();
        return (number || (is_name && (real || !words))).then_some(host);
    }
    // `2.` and a word, as in a list.
    let before = name[..name.len() - written.len() - 1].rsplit('.').next().unwrap_or("");
    let number = before.contains(|c: char| c.is_ascii_digit()) || before.chars().nth(1).is_none();
    if written.contains(|c| without_spaces(c) && !(reading.joined && is_sign(c))) && number {
        return None;
    }
    if sure == Sure::No && !reading.joined && !written.is_ascii() && only_words(name, written, &host) {
        return None;
    }
    if sure == Sure::Real && name.split('.').count() == 4 && host.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some(host);
    }
    // `soon.It` is the end of a sentence, and `Bank.De` is not. Neither is `Friday.Deals`, because few sites have such an end. Alone in a link, or with a style for capital letters, it can be a site.
    let sentence = !reading.whole
        && !reading.letters
        && (name.starts_with(char::is_lowercase) || !is_old_end(last))
        && written.starts_with(char::is_uppercase)
        && written.ends_with(char::is_lowercase)
        && !OLDEST.contains(&last);
    let known = match sure {
        Sure::Real => real,
        _ if reading.whole => real && !in_list(FILES, last),
        _ if reading.seam => is_old_end(last) || foreign,
        _ => real && (foreign || often_an_end(last)),
    };
    (known && (!sentence || sure == Sure::Real) && !NO_SITES.contains(&&*host)).then_some(host)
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
    // Where the first quote starts of those with nothing between them, and where the last of them ends.
    let mut row: Option<(usize, usize)> = None;
    for (place, token) in tokens.iter().enumerate().skip(first_text) {
        let Token::TagToken(tag) = token else { continue };
        quote = match (quote, tag.kind == TagKind::StartTag) {
            (None, true) if is_quote(tag) => {
                let goes_on = row.filter(|(_, end)| tokens[*end..place].iter().all(blank));
                row = Some((goes_on.map_or(place, |(first, _)| first), place));
                Some((place, 1))
            }
            (Some((from, depth)), true) if !EMPTY.contains(&&*tag.name) => Some((from, depth + 1)),
            (Some((from, 1)), false) => {
                if place > last_text {
                    start = Some((from, place));
                    break;
                }
                row = row.map(|(first, _)| (first, place));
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
    let dashes = |text: &str| {
        text.chars()
            .take(5)
            .filter(|c| "-\u{2010}\u{2011}\u{2013}\u{2014}".contains(*c))
            .count()
            == 5
    };
    // Gmail puts answers in the same box as the quotes: between them, and between the line that says who wrote and the quote.
    let (mut deep, mut closed, mut last) = (0, false, None);
    // Whether a line has started since the last text, and how many lines there are before the quote.
    let (mut new_line, mut lines) = (true, 0);
    for token in inside.iter().filter(|_| !yahoo) {
        match token {
            Token::TagToken(tag) if &*tag.name == "blockquote" => match tag.kind {
                TagKind::StartTag => {
                    let who_wrote = |line: &String| line.ends_with([':', '\u{ff1a}']);
                    if deep == 0 && !closed && (!last.as_ref().is_none_or(who_wrote) || lines > 1) {
                        return None;
                    }
                    deep += 1;
                }
                TagKind::EndTag => (deep, closed) = (deep - 1, true),
            },
            token if closed && deep == 0 && !blank(token) => return None,
            // A picture before the quote is part of the answer.
            Token::TagToken(tag) if deep == 0 && !closed && &*tag.name == "img" => return None,
            Token::TagToken(tag) => new_line |= !INLINE.contains(&&*tag.name),
            token => {
                if let Some(text) = words(token) {
                    // Some programs put a line of dashes above it.
                    lines += usize::from(mem::take(&mut new_line) && !dashes(&text));
                    last = Some(text);
                }
            }
        }
    }
    // A forwarded message is what the sender wants to show. It starts with who sent it, when, and to whom, each with a name in front.
    // What comes after another quote starts belongs to an older message.
    let is_box = |token: &Token| matches!(token, Token::TagToken(tag) if &*tag.name == "blockquote" && tag.kind == TagKind::StartTag);
    let head = inside[1..].iter().position(is_box);
    let start_of = |inside: &[Token]| -> Vec<String> {
        let head = inside.iter().position(is_box).unwrap_or(inside.len());
        inside[..head].iter().filter_map(words).take(20).collect()
    };
    let names = |lines: &[String]| {
        lines
            .iter()
            .filter(|line| line.len() < 40 && line.ends_with([':', '\u{ff1a}']))
            .count()
    };
    let first = start_of(&inside[1..]);
    let named = names(&first);
    // The iPhone puts who sent a message in one quote, and its text in the next one.
    let group = row.map_or(start.0, |(first, _)| first);
    let announced = tokens[..group]
        .iter()
        .rev()
        .find_map(|token| match token {
            Token::CharacterTokens(text) => Some(tidy(Some(text), usize::MAX)).filter(|text| !text.is_empty()),
            _ => None,
        })
        .is_some_and(|text| {
            let text = text.to_lowercase();
            text.trim_end_matches([':', '\u{ff1a}', ' '])
                .ends_with("begin forwarded message")
        })
        || (group < start.0 && {
            let lines = start_of(&tokens[group + 1..start.0]);
            let named = |line: &&String| {
                line.split_once(": ")
                    .is_some_and(|(name, _)| !name.trim().contains(' '))
            };
            names(&lines) + lines.iter().filter(named).count() >= 3
        });
    // The line that says who wrote stands just before the quote. Yahoo has no quote after it, and it is more than a name such as "From:".
    let line = if yahoo { first.first() } else { head.and(first.last()) };
    let answered = line.is_some_and(|line| line.ends_with([':', '\u{ff1a}']) && (!yahoo || line.contains(' ')));
    let starts = |start: &str| first.first().is_some_and(|line| line.to_lowercase().starts_with(start));
    // Proton puts such a line above each answer too, and the names only above what it forwards.
    let proton = matches!(&inside[0], Token::TagToken(tag) if attribute(tag, "class").is_some_and(|class| class.contains("protonmail_quote")));
    let dashed = first.first().is_some_and(|line| dashes(line)) && !(proton && answered && named < 3);
    let forwarded = (!answered && named >= 3) || dashed || starts("begin forwarded message") || announced;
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
    property: Rc<str>,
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
                property = "".into();
                condition = false;
                out.push(';');
                continue;
            }
            Css::Colon => {
                if property.is_empty() {
                    property = before.into();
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
                word = name
                    .chars()
                    .take(LONGEST_PROPERTY)
                    .collect::<String>()
                    .to_ascii_lowercase();
                let _ = token.to_css(out);
                continue;
            }
            // Text that only the style shows could name another site in a link.
            Css::QuotedString(text) if is_shown(&property) && text.contains(part_of_an_address) => {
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
                property = "".into();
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
        // Not from the message itself: what was left out just before would be copied too.
        let _ = token.to_css(out);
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

/// Whether this can complete the name of a site, or change how the text beside it reads.
fn part_of_an_address(c: char) -> bool {
    c.is_alphanumeric()
        || hidden(c)
        || DOTS.contains(c)
        || "./:\\@%\u{2044}\u{2215}\u{29f8}\u{ff0f}\u{ff1a}\u{2236}\u{ff20}".contains(c)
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
    let opened = rest[..end].matches('(').count();
    let mut closed = rest[..end].matches(')').count();
    while let Some(last) = rest[..end].chars().next_back() {
        let unmatched = last == ')' && closed > opened;
        if !".,;:!?'*_".contains(last) && !unmatched {
            break;
        }
        end -= last.len_utf8();
        closed -= usize::from(unmatched);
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

    /// The text of the only style element.
    fn css_of(html: &str) -> String {
        let css = cleaned(html).css;
        let inside = css.strip_prefix("@media all{").and_then(|css| css.strip_suffix('}'));
        inside.unwrap_or(&css).to_string()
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
            "<title><img src=x onerror=bad()></title>", "<video><source src=//bad.example><track src=//bad.example></video>", "<details ontoggle=bad() name=x><summary>x</summary></details>", "<fieldset disabled form=f><legend accesskey=s>x</legend></fieldset>", "<menu onclick=bad()></menu>", "<img src='data:image/svg+xml;base64,PHN2Zz4='>", "<img src='data:text/html;base64,AAAA'>", "<img src='data:image/png,AAAA'>", "<a href='data:image/png;base64,AAAA'>x</a>", "<textarea><img src=x onerror=bad()></textarea>", "<area href=//bad.example>", "<img usemap=#bad ismap longdesc=//bad.example lowsrc=//bad.example dynsrc=//bad.example>",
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
                        // Heron adds `open`.
                        let name = &*attribute.name.local;
                        assert!(ATTRIBUTES.contains(&name) || name == "open", "{html}: {}", result.html);
                    }
                }
            }
            assert!(
                !result.css.contains("bad.example") && !result.css.replace("@media all", "").contains('@'),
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
        assert!(!shows_nothing(
            "<p><embed src=a></p><p>Hello</p>",
            &mut Growth::default()
        ));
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
            ("letters inside a name", many(link, "a\u{e01}", 100_000, ".com</a>")),
            ("letters and dots", many(link, "a\u{e01}a.", 50_000, "com</a>")),
        ] {
            let start = std::time::Instant::now();
            let result = cleaned(&html);
            // Slow, because this is not the finished app. It takes a tenth of this there.
            assert!(start.elapsed().as_secs() < 20, "{name}: {:?}", start.elapsed());
            assert!(result.html.len() < 60_000_000, "{name}: {}", result.html.len());
        }
        // All texts of a message share what may be tried.
        let pieces = |part: usize| {
            let link = |n: usize| {
                let rest: String = (0..90)
                    .map(|n| format!("<b>{}</b>", ["x", "zq", "q", "jj", "k", "vw"][n % 6]))
                    .collect();
                format!("{link}q<b>.q{}x</b>{rest}</a> ", part * 1000 + n)
            };
            format!("<style>a{{}}</style>{}", (0..8).map(link).collect::<String>())
        };
        let texts: Vec<String> = (0..60).map(pieces).collect();
        let start = std::time::Instant::now();
        let pictures = Pictures {
            base: BASE,
            remote: false,
        };
        clean(&texts, pictures);
        assert!(start.elapsed().as_secs() < 10, "many texts: {:?}", start.elapsed());
        // A cell ends what is open in it.
        let rows = "<tr><td><font face=arial>Name</td><td><font face=arial>12</td></tr>".repeat(2000);
        assert!(cleaned(&format!("<h1>Report</h1><table>{rows}</table>"))
            .html
            .starts_with("<h1>"));
    }

    #[test]
    fn a_number_with_too_many_digits_counts_as_flat() {
        assert!(!flat("20px") && !flat("33.333333333333336px") && flat("1px"));
        assert!(flat(&format!("{}20px", "0".repeat(40))));
    }

    #[test]
    fn the_time_to_clean_grows_with_the_length() {
        let run = |one: &str, length: usize| one.repeat(length / one.len() + 1);
        let value = |length| format!("height:{}{}", run("1", length / 2), run("-", length / 2));
        let clean = |html: &str| drop(cleaned(html));
        crate::grows_evenly(
            "style",
            160_000,
            |n| format!("<style>p{{font-family:\"{}\"}}</style><p>x", value(n)),
            clean,
        );
        crate::grows_evenly(
            "attribute",
            160_000,
            |n| format!("<p style='font-family:\"{}\"'>x", value(n)),
            clean,
        );
        for one in [
            "height:1px;",
            "a:",
            "a{",
            "(",
            "[",
            "}",
            ";",
            "\\",
            "/*",
            "*/",
            "url(",
            "@media ",
            "@import ",
            "!important",
            "1e",
            "-",
            ".",
            "<",
            "counter(",
            "\\31 ",
        ] {
            crate::grows_evenly(one, 40_000, |n| format!("<style>p{{{}</style><p>x", run(one, n)), clean);
            crate::grows_evenly(one, 40_000, |n| format!("<p style=\"{}\">x", run(one, n)), clean);
        }
        crate::grows_evenly(
            "title",
            40_000,
            |n| format!("<p title=\"{}\">x", run("&amp;", n)),
            clean,
        );
        for one in [
            "\u{a0}",
            "a>",
            "a ",
            "a.",
            "&amp;",
            "&#9;",
            "\n> ",
            "http://",
            "a@example.com ",
            "<br>",
            "<b title=x>",
            "<!--",
            "</p>",
            "=\"",
        ] {
            crate::grows_evenly(one, 40_000, |n| run(one, n), clean);
            crate::grows_evenly(one, 40_000, |n| run(one, n), |text| drop(cleaned(&text_to_html(text))));
        }
    }

    #[test]
    fn a_long_text_stays_as_it_is() {
        let long = "Ana &amp; Zoe&nbsp;\u{e9} &gt; ".repeat(2000);
        let (start, end) = ("<p title=\"a &gt; b\">", "</p>");
        for html in [
            format!("{start}{long}{end}"),
            format!("{start}<b>{long}</b>{long}{end}"),
            format!("<pre>{long}</pre>"),
        ] {
            assert!(in_pieces(&html).len() > html.len());
            let clean = cleaned(&html);
            assert!(!clean.simple && clean.html == html, "{}", &clean.html[..200]);
        }
        // What does not show still does not.
        for hidden in [
            format!("<!-- {long} -->"),
            format!("<!-- <b> > {long} --!>"),
            format!("<!doctype {}>", "&".repeat(9000)),
            format!("<style>/* {long} */</style>"),
            format!("<TITLE>{long}</b></Title>"),
            format!("<textarea><!-- {long}</textarea>"),
        ] {
            assert_eq!(in_pieces(&hidden), hidden);
            assert_eq!(
                cleaned(&format!("<p>a</p>{hidden}<p>b</p>")).html,
                "<p>a</p><p>b</p>",
                "{}",
                &hidden[..20]
            );
        }
        let title = format!("<p title=\"{}\">x</p>", "a &amp; b ".repeat(1000));
        assert_eq!(cleaned(&title).html, title);
    }

    #[test]
    fn a_message_with_too_many_styles_is_plain_text() {
        let many = |bytes| {
            format!(
                "<style>p{{color:red}}{}</style><body bgcolor=red><p style=color:red>Hi <b>Ana</b>",
                " ".repeat(bytes)
            )
        };
        let small = cleaned(&many(1000));
        assert!(!small.simple && small.html.contains("<b>") && small.css.contains("red"));
        let large = cleaned(&many(2_000_000));
        assert!(large.simple && large.css.is_empty() && large.body.is_empty());
        assert!(
            large.html.contains("Hi") && large.html.contains("Ana") && !large.html.contains("<b>"),
            "{}",
            large.html
        );
        // The same without cleaning.
        let simple = clean_simply(&["<script>bad()</script><p onclick=bad()>Hi &lt;b&gt;<img src=//bad.example>"]);
        assert!(
            simple.simple && simple.html.contains("Hi &lt;b&gt;") && !simple.html.contains("bad"),
            "{}",
            simple.html
        );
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
            "@media all{.a > b { color: red } @media (max-width: 600px) { .a { width: 100% !important } }}"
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
        let html = "<img src=\"https://example.com/a.png?b=1&amp;c\"><img src='//example.com/b.png' srcset='c 2x'><img src=cid:pic%40x><td background=https://example.com/a.png?b=1&amp;c><img src='DATA:image/PNG;base64,iVBORw0K\r\nGgo=' alt=chart><p style=\"background: url( 'https://example.com/c.png' ) no-repeat, u\\72l(https://example.com/d.png)\">";
        let result = cleaned(html);
        let remote = |path: &str| Picture::Remote(Url::parse(&format!("https://example.com/{path}")).unwrap());
        assert_eq!(
            result.pictures,
            [
                remote("a.png?b=1&c"),
                remote("b.png"),
                Picture::Inside("pic@x".into()),
                Picture::Data(b"\x89PNG\r\n\x1a\n".to_vec()),
                remote("c.png"),
                remote("d.png")
            ]
        );
        assert!(!result.html.contains("example.com") && !result.waiting);
        assert!(result
            .html
            .contains("<img src=\"http://pic.localhost/m/3\" alt=\"chart\">"));
        assert!(result.html.contains("background: url(&quot;http://pic.localhost/m/4&quot;) no-repeat, url(&quot;http://pic.localhost/m/5&quot;)"), "{}", result.html);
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
            (
                vec![
                    Picture::Inside("pic@x".into()),
                    Picture::Data(b"\x89PNG\r\n\x1a\n".to_vec())
                ],
                true
            )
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
            assert!(!css_of(&format!("<style>{css}</style>")).contains("bank"), "{css}");
        }
        assert_eq!(
            css_of("<style>a:hover[title='x y']{font-family:'Open Sans';content:'•'}</style>"),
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
        assert_eq!(result.css, "@media all{.fixed, .a { position : static; height: 800px; margin: -12px 2vw } @media print { b { position:/**/static!important } }}");
        assert_eq!(
            result.html,
            "<p style=\"position:static;top:0;min-height:400px\">x</p><p style=\"position:relative\">x</p>"
        );
    }

    #[test]
    fn what_is_left_out_does_not_join_what_is_around_it() {
        for from in [
            "a{b:u/**/rl(//bad.example)} @im/**/port '//bad.example';",
            "a{b:u<!--rl(//bad.example)}",
            "a{b:u-->rl(//bad.example)}",
            "a{b:u@import x;rl(//bad.example)}",
            "a{b:u)rl(//bad.example)}",
            "a{position:fix/**/ed}",
            "a{b:/@import x;*c*/}",
        ] {
            let style = |css: &str| format!("<style>{css}</style>");
            let once = css_of(&style(from));
            assert_eq!(css_of(&style(&once)), once, "{from}");
            assert_eq!(cleaned(&style(&once)).pictures.len(), 0, "{from}");
            assert!(
                !once.contains("url(") && !once.contains("@import") && !once.contains("fixed"),
                "{once}"
            );
        }
    }

    #[test]
    fn nothing_depends_on_the_height_of_the_frame() {
        let css = |css: &str| css_of(&format!("<style>{css}</style>"));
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
            "@media only screen and (max-width:480px){.c{d:e}}\n@media all{a{b:c}}\n@media print{f{g:h}}"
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
            assert!(one.elapsed().as_secs() < 12, "{start}: {:?}", one.elapsed());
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
            let css = css_of(&format!("<style>{css}</style>"));
            assert!(
                !css.contains("bank") && !css.contains("alpha") && !css.contains("roman"),
                "{css}"
            );
        }
        assert_eq!(
            css_of("<style>a{content:counter( b )}</style>"),
            "a{content:counter(b)}"
        );
    }

    #[test]
    fn honest_links_do_not_ask() {
        for text in [
            "README.md",
            "build.rs",
            "Call window.open here",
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
            "Read object.property.name first",
            "<span>The sale ends soon.</span><span>Shop now</span>",
            "<div>soon.</div><div>Shop</div>",
            "$9.99",
            "https://example.com/README.md?x=window.open",
            // Languages without a space around a name.
            "Example.comでのご注文",
            "請訪問example.com查看",
            "example.com에서",
            "Node.js入門",
            "届きました。次の注文。中国",
            // The end of one cell and the start of the next.
            "<table><tr><td>Shop</td> <td>example.com</td> <td>Now</td></tr></table>",
            "<table><tr><td>Ends soon.</td><td>Shop</td></tr><tr><td>v2.</td></tr><tr><td>in stock</td></tr></table>",
            "<table><tr><td>Paid.</td></tr></table><table><tr><td>in full</td></tr></table>",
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
            "bank.Com",
            "bank.It",
            "Go to bank.Com now",
            "bank.pro",
            "bank.news",
            "bank.today",
            "bank.studio",
            "Go to bank.vip now",
            "bank.vip/login",
            "bank.sh/login",
            "ana@<b>bank</b>.cc",
            "window.open",
            "bank.example.netでのご注文",
            "bank日本.com",
            "example.com日本.net",
        ] {
            let links = cleaned(&format!("<a href=https://example.com/>{text}</a>")).links;
            assert!(links[0].names.is_some(), "{text}");
        }
    }

    #[test]
    fn mail_is_always_on_white_and_reads_from_its_own_side() {
        let css = |css: &str| css_of(&format!("<style>{css}</style>"));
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

    fn asks(html: &str) -> bool {
        cleaned(html).links.iter().any(|link| link.names.is_some())
    }

    #[test]
    fn a_name_in_cells_or_beside_an_empty_note_is_noticed() {
        for text in [
            "<table><tr><td>bank</td><td>.example.net</td></tr></table>",
            "<table><tr>\n<td>\n bank\n</td>\n<td> .example.net</td></tr></table>",
            "<table><tr><td><p>bank</p></td><td><div>.example.net</div></td></tr></table>",
            "<table><tr><td><table><tr><td>bank</td></tr></table> </td><td>.example.net</td></tr></table>",
            "<table align=left><tr><td>bank</td></tr></table> <table align=left><tr><td>.example.net</td></tr></table>",
            "<table><tr><td>One</td></tr><tr><td>bank</td><td>.vip</td></tr></table>",
            "<ruby>bank<rt></rt>.example.net</ruby>",
            "<ruby>bank<rt>x</rt>.example.net</ruby>",
            "<table dir=rtl><tr><td>.example.net</td><td>bank</td></tr></table>",
        ] {
            assert!(asks(&format!("<a href=https://example.com/>{text}</a>")), "{text}");
        }
        let around = "<div dir=rtl><a href=https://example.com/><table><tr><td>.example.net</td><td>bank</td></tr></table></a></div>";
        assert!(asks(around));
    }

    #[test]
    fn nothing_in_a_link_stands_in_another_order_than_it_is_read() {
        for text in [
            "\u{2067}\u{2068}net\u{2069}.\u{2068}bank\u{2069}\u{2069}",
            "net&rlm;.&rlm;bank",
            "<bdi>net</bdi>.<bdi>bank</bdi>",
            "<span dir=ltr>net</span>.<span dir=ltr>bank</span>",
        ] {
            let html = cleaned(&format!("<div dir=rtl><a href=https://example.com/>{text}</a></div>")).html;
            let link = &html[html.find("<a").unwrap()..];
            assert!(
                !link.contains(turns) && !link.contains("bdi") && !link.contains("dir="),
                "{link}"
            );
        }
        // A block keeps its side, and the text around a link keeps its marks.
        let html = cleaned("<p>&rlm;x</p><a dir=rtl href=https://example.com/><div dir=rtl>y</div></a>").html;
        assert!(
            html.contains('\u{200f}') && html.matches("dir=\"rtl\"").count() == 2,
            "{html}"
        );
        // Links beside each other.
        let link = |text: &str| format!("<a href=https://bad.example/>{text}</a>");
        for (before, after) in [
            ("<bdi>", "</bdi>"),
            ("\u{2068}", "\u{2069}"),
            ("&rlm;", "&rlm;"),
            ("<span dir=ltr>", "</span>"),
        ] {
            let html = format!(
                "<div dir=rtl>{before}{}{after}.{before}{}{after}</div>",
                link("net"),
                link("bank")
            );
            assert!(asks(&html), "{html}");
        }
        for honest in ["<bdi>Ana</bdi>: ", "<span dir=ltr>1.5</span> "] {
            assert!(
                !asks(&format!("<div dir=rtl>{honest}{}.</div>", link("bad.example"))),
                "{honest}"
            );
        }
    }

    #[test]
    fn pieces_that_a_style_can_move_do_not_hide_a_name() {
        let link = |text: &str| link_to("example.com", text);
        let two = |style: &str| link(&format!("<span style='{style}'>.net</span><span>bank</span>"));
        for html in [
            "<a href=https://example.com/ style='display:flex;flex-direction:row-reverse'><b>.net</b>\n<b>bank</b></a>"
                .to_string(),
            two("float:right"),
            two("order:2"),
            two("-webkit-box-ordinal-group:2"),
            two("grid-column:2"),
            two("position:relative;left:3em"),
            two("margin-left:-4em"),
            two("fl\\6f at/**/:right"),
            format!(
                "<style>.a{{float:right}}</style>{}",
                link("<span class=a>.net</span><span class=a>bank</span>")
            ),
            link("<details><span>.net</span><summary style=float:left>bank</summary></details>"),
            link("<details>.net<summary>bank</summary></details>"),
            link("<table><tfoot><tr><td>.net</td></tr></tfoot><tbody><tr><td>bank</td></tr></tbody></table>"),
            link("<div style=float:right>net</div><div style=float:right>bank.</div>"),
            link("<div style=float:right>et</div><div style=float:right>n</div><div style=float:right>bank.</div>"),
            link("<div style=float:right>om</div><div style=float:right>bank.c</div>"),
            link("<div style=float:right>.</div><div style=float:right>net</div><div style=float:right>bank</div>"),
            format!(
                "<div dir=rtl>{}</div>",
                link("<span style=display:inline-block>.net</span><span>bank</span>")
            ),
        ] {
            assert!(asks(&html), "{html}");
        }
        let newsletter = |text: &str| {
            let style = "<style>td{float:left}a{position:relative}</style>";
            format!("{style}<div style=margin-top:-2px>{}</div>", link(text))
        };
        for html in [
            newsletter("<span>Shop</span> <span>now</span>"),
            newsletter("<div>Fresh bread.</div><div>Order today</div><div>$9.99</div>"),
            newsletter("<img src=a.png alt=Logo><div>Up to half off.</div><div>Shop</div>"),
            newsletter("<b>Visit</b> <b>www.example.com</b>"),
            newsletter("<div>Read more</div><div>v2.0</div>"),
            // Without a style that moves, the order is the one that is read.
            link("<div>Fresh bread</div><div>.net</div>"),
        ] {
            assert!(!asks(&html), "{html}");
        }
    }

    #[test]
    fn a_style_counts_for_every_text() {
        let texts = |css: &str| {
            let link = "<a href=https://example.com/>bank.example.n<i> y </i>et soon.It</a>";
            let all = clean(
                &[link, css],
                Pictures {
                    base: BASE,
                    remote: true,
                },
            );
            all.links[0].names.clone()
        };
        assert_eq!(texts("<p>x"), None);
        assert_eq!(
            texts("<style>i{display:none}</style>").as_deref(),
            Some("bank.example.net")
        );
        assert_eq!(
            texts("<p style='text-transform:lowercase'>").as_deref(),
            Some("soon.it")
        );
    }

    #[test]
    fn taking_marks_out_joins_nothing() {
        for css in [
            "posi&#x202e;tion:fixed",
            "posi\\202e tion:fixed",
            "a:u&#x202d;rl(http://bad.example/)",
            "a:u\\202d rl(http://bad.example/)",
        ] {
            let html = cleaned(&format!("<p style=\"{css}\">x")).html;
            assert!(!html.contains("position:fixed") && !html.contains("url("), "{html}");
        }
    }

    #[test]
    fn a_rule_ends_with_its_style_element() {
        let css = cleaned("<style>@media screen</style><style>and (max-height:400px){p{height:1px}}</style><style>a{};</style><style>b{c:d}</style>").css;
        let parts: Vec<&str> = css.lines().collect();
        assert_eq!(parts[0], "@media all{@media screen}");
        assert!(
            parts.len() == 4
                && parts
                    .iter()
                    .all(|part| part.starts_with("@media all{") && part.ends_with('}')),
            "{css}"
        );
    }

    #[test]
    fn signs_from_a_style_do_not_complete_an_address() {
        for sign in [".", "/", "://", "\\2e ", "\\202e ", "\u{ff0e}"] {
            for rule in ["content", "quotes", "list-style"] {
                assert_eq!(
                    css_of(&format!("<style>a{{{rule}:'{sign}'}}</style>")),
                    format!("a{{{rule}:\"\"}}"),
                    "{sign}"
                );
            }
        }
    }

    #[test]
    fn a_long_tag_does_not_hide_the_rest() {
        let words: String = (0..600).fold(String::new(), |all, n| all + &format!("a{n} "));
        for (start, end) in [
            ("<title>", "</title>"),
            ("<style>", "</STYLE>"),
            ("<!--", "-->"),
            ("<textarea>", "</textarea>"),
            ("<noscript>", "</noscript>"),
        ] {
            let html = cleaned(&format!("{start}x <b {words}{end}<p>Text</p>")).html;
            assert!(html.contains("<p>Text</p>"), "{start}: {html}");
            let html = cleaned(&format!("{start}x <b c='{words}{end}<p>Text</p>")).html;
            assert!(html.contains("<p>Text</p>"), "{start}: {html}");
        }
        // The end is exactly the first word that is too much.
        for count in MOST_ATTRIBUTES - 3..MOST_ATTRIBUTES + 3 {
            let words = "w ".repeat(count);
            for (start, end) in [
                ("<script>", "</script>"),
                ("<style>", "</style>"),
                ("<title>", "</title>"),
            ] {
                for space in ["", " "] {
                    let html = format!("{start}a <b {}{space}{end}<p>Text</p>", words.trim_end());
                    assert!(cleaned(&html).html.contains("<p>Text</p>"), "{start} {count}");
                }
            }
        }
        assert!(cleaned(&format!("<p {}>Text", format!("</title {words}").repeat(50)))
            .html
            .contains("Text"));
    }

    #[test]
    fn a_drawing_has_no_text_that_hides_tags() {
        // In a drawing, a title can hold tags. A cleaner that reads it as text would miss them.
        let tokens = read("<svg><title><a href=x></title></svg><title><b></title>", true);
        let tags: Vec<&str> = tokens
            .iter()
            .filter_map(|token| match token {
                Token::TagToken(tag) if tag.kind == TagKind::StartTag => Some(&*tag.name),
                _ => None,
            })
            .collect();
        assert_eq!(tags, ["svg", "title", "a", "title"]);
    }

    #[test]
    fn closed_text_cannot_end_its_element() {
        assert_eq!(closed("a</style><!--"), "a< /style>< !--");
    }

    #[test]
    fn small_messages_stay_small() {
        let dots = "a.".repeat(40_000);
        let long = format!("{}()", "p".repeat(1_000_000));
        let run = format!(
            "<bdi><a href=https://example.com/>{}</a><a href=https://example.com/>{}</a></bdi>",
            "a.a+".repeat(15),
            "a:b.c:".repeat(10)
        );
        for html in [
            format!("<div dir=rtl>{}", format!("{} ", run.repeat(4)).repeat(700)),
            format!("{} ", "<a href=//example.com>a.b+</a>".repeat(127)).repeat(250),
            format!("<a href='mailto:x@{dots}com'>x</a>"),
            format!("<a href='https://{dots}com/'>x</a>"),
            format!("<a href=https://example.com/>{}com</a>", dots.repeat(10)),
            format!("<style>a{{{long}:{}}}</style>", "()".repeat(500_000)),
            "& </x>".repeat(150_000),
            "<table>& ".to_string() + &"& </x>".repeat(150_000),
            format!(
                "<a href=https://example.com/>{}<b style=''>{}</b></a>",
                "<b style=''>a.</b>".repeat(30),
                "x".repeat(1_000_000)
            ),
            text_to_html(&format!("https://example.com/{} ", ")".repeat(1900)).repeat(1500)),
        ] {
            let start = std::time::Instant::now();
            cleaned(&html);
            let name: String = html.chars().take(40).collect();
            assert!(start.elapsed().as_secs() < 20, "{name}: {:?}", start.elapsed());
        }
        let address = Url::parse(&format!("mailto:x@{dots}com")).unwrap();
        let sites = Target::of(&address, Ways::default()).sites;
        assert!(sites.iter().all(|site| site.len() <= LONGEST_NAME));
    }

    #[test]
    fn forwards_in_every_form_stay_open() {
        let who = "<div>On Monday, Ana wrote:</div>";
        for open in [
            // Of a conversation, with an older message in it.
            format!("FYI<div class=gmail_quote>---------- Forwarded message ---------<br>From: Ana<br>Subject: Plan<br>{who}<blockquote>Old</blockquote></div>"),
            "FYI<div>Begin forwarded message:</div><br><blockquote type=cite><b>From:</b> Ana<br><b>To:</b> Ben</blockquote><br><blockquote type=cite><div>Text</div></blockquote>".to_string(),
            text_to_html("A note\n\nBegin forwarded message:\n\n> From: Ana\n> Text\n"),
            // From an iPhone in another language.
            "<div>Zur Info</div><div dir=ltr><br>Anfang der weitergeleiteten Nachricht:<br><br></div><blockquote type=cite><b>Von:</b> Ana<br><b>An:</b> Ben<br><b>Betreff:</b> Plan</blockquote><blockquote type=cite>Text</blockquote>".to_string(),
            "<div>Zur Info</div><blockquote type=cite>Von: Ana<br>An: Ben<br>Betreff: Plan</blockquote><blockquote type=cite>Text</blockquote>".to_string(),
            "FYI<div class=protonmail_quote>------- Forwarded Message -------<br>From: Ana<br><b>To:</b> Ben<blockquote class=protonmail_quote>Text</blockquote></div>".to_string(),
            // New text, or a picture, between who wrote and the quote.
            format!("Hi<div class=gmail_quote>{who}<div>My answer is this:</div><blockquote>Old</blockquote></div>"),
            format!("Hi<div class=gmail_quote>{who}<img src=cid:a><blockquote>Old</blockquote></div>"),
        ] {
            assert!(!cleaned(&open).html.contains("heron-quoted"), "{open}");
        }
        for reply in [
            "Hi<div class=gmail_quote><div>On Monday, Ana<br></div><blockquote>Old</blockquote></div>".replace("Ana<br>", "Ana wrote:<br><br>"),
            format!("Hi<div class=protonmail_quote>-------- Original Message --------<br>{who}<blockquote>Old</blockquote></div>"),
            format!("Hi<div class=protonmail_quote>{} Original Message<br>{who}<blockquote>Old</blockquote></div>", "\u{2010}".repeat(7)),
        ] {
            assert!(cleaned(&reply).html.contains("heron-quoted"), "{reply}");
        }
    }

    #[test]
    fn the_side_of_the_whole_message_is_known() {
        for (html, dir) in [
            ("<html dir=RTL><body>x", Some("rtl")),
            ("<div dir=rtl>x</div>", Some("rtl")),
            ("<p>x</p><div dir=rtl>x</div>", None),
            ("x", None),
            // Gmail puts more after it, and other programs put it inside another box.
            ("<div dir=rtl>x</div><br><div>Newsletter</div>", None),
            ("<div dir=rtl>x</div><img src=cid:a>", None),
            ("<div dir=rtl>x</div><br>&nbsp;", Some("rtl")),
            ("<br><div dir=rtl>x</div>", Some("rtl")),
            // A picture that counts readers.
            (
                "<div dir=rtl>x</div><img src=https://t.example/o width=1 height=1>",
                Some("rtl"),
            ),
            (
                "<div dir=rtl>x</div><img src=https://t.example/o style='display:none'>",
                Some("rtl"),
            ),
            (
                "<div>\n<div><br><div dir=RTL><div>x</div><p>y</p></div></div></div>",
                Some("rtl"),
            ),
            ("<div dir=ltr><div dir=rtl>x</div></div>", None),
            ("<div><p>x</p><div dir=rtl>x</div></div>", None),
            // Only a box holds a message.
            ("<p dir=rtl>x</p>", None),
            ("<table dir=rtl><tr><td>x</table>", None),
            ("<div></div>", None),
        ] {
            assert_eq!(cleaned(html).dir, dir, "{html}");
        }
        let pictures = Pictures {
            base: BASE,
            remote: true,
        };
        assert_eq!(
            clean(&["<div dir=rtl>x</div>", "<p>Newsletter</p>"], pictures).dir,
            None
        );
    }

    #[test]
    fn everyday_links_do_not_ask_and_moved_names_do() {
        let row = "<a href=https://example.com/ style=display:flex;flex-direction:row-reverse>";
        let end =
            "<a href=https://example.com/ style=display:flex;flex-direction:row-reverse;justify-content:flex-end>";
        let narrow = "<a href=https://example.com/ style=display:inline-block;width:300px>";
        let plain = "<a href=https://example.com/>";
        let placed = "<a href=https://example.com/ style=position:relative>";
        let spans = |open: &str, parts: &[&str]| format!("{open}<span>{}</span></a>", parts.join("</span><span>"));
        let mut tricks: Vec<String> = [
            &["DE", "DEUTSCHE-BANK."][..],
            &["T", "NE", "BANK."],
            &[".NET", "BANK"],
            &["ices", "serv", "bank."],
            &["/login", "app", "bank."],
            &["App", "bank."],
            &["&#8228;net", "bank"],
            &[".n", "et", "bank"],
            &[".photo", "graphy", "bank"],
            &["graphy", ".photo", "bank"],
            &[".zip", "bank"],
            &[".net", "example.com-bank"],
            &[".example.org", "bank"],
            &["it", ".", "bank"],
            &["us", ".", "bank"],
        ]
        .iter()
        .map(|parts| spans(row, parts))
        .collect();
        tricks.extend(
            [
                &[" .net ", "bank"][..],
                &["net ", "bank. "],
                &[" .net", "bank"],
                &[".net ", "bank"],
                &["DE", "DEUTSCHE-BANK."],
            ]
            .iter()
            .map(|parts| spans(end, parts)),
        );
        tricks.extend(
            [
                "<div style=height:0;padding-left:40px>.net</div><div>bank</div></a>",
                "<div style=line-height:0;padding-left:40px>.net</div><div style=line-height:0>bank</div></a>",
                "<div style=\"max-height:0;padding-left:40px\">.net</div><div>bank</div></a>",
                "<div style=height:0;padding-left:40px>net</div><div>bank.</div></a>",
                "<div style=height:0;margin-left:40px>.net</div>bank</a>",
                "<span style=float:right>\u{3002}net</span><span>bank</span></a>",
                "<div style=\"height:calc(0px);padding-left:40px\">.net</div><div>bank</div></a>",
                "<div style=\"height:min(0px, 1em);padding-left:40px\">.net</div><div>bank</div></a>",
                "<div style=height:1px;padding-left:40px>.net</div><div>bank</div></a>",
                "<div style=height:1e-3em;padding-left:40px>.net</div><div>bank</div></a>",
                "<div style=height:.1em;padding-left:40px>.net</div><div>bank</div></a>",
                "<div style=\"max-height:2px!important;padding-left:40px\">.net</div><div>bank</div></a>",
                "<div style=line-height:.1;padding-left:40px>.net</div><div style=line-height:.1>bank</div></a>",
                "<div style=\"font:16px/.1 arial;padding-left:40px\">.net</div><div>bank</div></a>",
            ]
            .map(|text| format!("{narrow}{text}")),
        );
        tricks.extend(
            [
                "<a href=https://example.com/ style=display:inline-block;width:72px><div style=height:0;text-align:right>.net</div><div>bank</div></a>",
                "<a href=https://example.com/ style=display:inline-block;width:69px;font-family:arial;font-size:16px><div style=height:0;text-align:right>.net</div><div>bank</div></a>",
                "<a href=https://example.com/ style=display:inline-block;width:300px;font-family:arial;font-size:16px><div style=height:0;padding-left:36px>.net</div><div>bank</div></a>",
                "<a href=https://example.com/><fieldset><div>.net</div><legend>bank</legend></fieldset></a>",
                "<a href=https://example.com/ style=position:relative><fieldset><div>.net</div><legend>bank</legend></fieldset></a>",
                "<a href=https://example.com/><details><div>.net</div><summary>bank</summary></details></a>",
                "<a href=https://example.com/ style=display:flex;flex-wrap:wrap-reverse><span>.net</span><span>bank</span></a>",
                "<style>span:nth-child(1){float:right}</style><a href=https://example.com/><span>.net</span><span>bank</span></a>",
                "<style>a:first-line{float:right}</style><a href=https://example.com/ style=\"--x:relative;position:var(--x)\"><span>.net</span><span>bank</span></a>",
                "<a href=https://example.com/><div style=float:right> .net </div><div style=float:right>bank</div></a>",
                "<a href=https://example.com/><table dir=rtl align=left cellpadding=0 cellspacing=0><tr><td>.net</td><td>bank</td></tr></table></a>",
                "<a href=https://example.com/><table align=right cellpadding=0 cellspacing=0><tr><td>.net</td></tr></table><table align=right cellpadding=0 cellspacing=0><tr><td>bank</td></tr></table></a>",
            ]
            .map(String::from),
        );

        let float = "<div style=float:left></div>";
        let mut everyday: Vec<String> = [
            "<style>td{float:left}</style><a href=https://example.com/><strong>Anna</strong> and <strong>Ben</strong> commented on your post.</a>",
            "<style>td{float:left}</style><a href=https://example.com/>You have <b>3</b> new messages.</a>",
            "<style>.b{letter-spacing:-0.5px}</style><a href=https://example.com/><div>Save <b>20</b> today.</div></a>",
            "<p>Order: 123456</p><a href=https://example.com/>You have <b>3</b> new messages.</a>",
            "<div dir=rtl><a href=https://example.com/><b>\u{5e9}\u{5dc}\u{5d5}\u{5dd}</b> <span>\u{5dc}\u{5da}</span> <span style=color:red>\u{5d9}\u{5e9} \u{5d4}\u{5d5}\u{5d3}\u{5e2}\u{5d4}.</span></a></div>",
            "<div dir=rtl><a href=https://example.com/><b style=color:red>\u{5e9}\u{5dc}\u{5d5}\u{5dd}</b> <span style=color:red>\u{5dc}\u{5da}</span> <span style=color:red>\u{5d9}\u{5e9} \u{5d4}\u{5d5}\u{5d3}\u{5e2}\u{5d4}.</span></a></div>",
            "<div dir=rtl><a href=https://example.com/><b style=color:red>20</b> <span style=color:red>\u{5d4}\u{5d5}\u{5d3}\u{5e2}\u{5d5}\u{5ea} \u{5d7}\u{5d3}\u{5e9}\u{5d5}\u{5ea}.</span></a></div>",
            "<style>p{letter-spacing:-0.2px}</style><a href=https://example.com/a/b/pull/1><b>#12</b> Fix the build. <i>by</i> sam</a>",
            "<p>order: 5</p><a href=https://example.com/>Terms <b>of</b> Service.</a>",
            "<style>.btn{margin:-1px}</style><a href=https://example.com/><p>Hello.</p><p>See it at 9.</p></a>",
            "<style>img{float:left}</style><a href=https://shop.example.com/><span>Nike Inc.</span><span>Air 90</span><span>$99</span></a>",
            "<style>@media screen and (max-width:600px){.c{display:table-cell}}</style><a href=https://example.com/>Get <strong>50%</strong> off <strong>all</strong> shoes.</a>",
            "<a href=https://example.com/>You have <b>3</b> new messages.</a>",
            // Controls of the tricks: one piece, two links, and pieces that stay in the order they are read.
            "<style>.a{float:right}</style><a class=a href=https://example.com/>.net</a><a class=a href=https://example.com/>bank</a>",
            "<a href=https://example.com/ style=\"display:grid\"><span>.net</span><span>bank</span></a>",
            "<a href=https://example.com/><table><tr><td valign=bottom>.net</td></tr></table></a>",
            "<a href=https://com.example/ style=display:flex;flex-direction:row-reverse><span>bank.com.example</span></a>",
        ]
        .map(String::from)
        .into();
        everyday.extend(
            [
                "<div>New</div><div>for you</div><div>Fresh bread.</div>",
                "<div>Fresh bread.</div><div>new</div>",
            ]
            .map(|text| format!("{placed}{text}</a>")),
        );
        everyday.extend(
            [
                "<b>ASP.NET</b> <span>tutorial</span></a>",
                "<b>Telefonica S.A</b> <span>report</span></a>",
                "<b>News from the U.K</b> <span>and more</span></a>",
                "<b>Read it.</b> <span>now</span></a>",
                "<img src=https://example.com/a.png alt=\"Logo\"><b>24</b><span>Hours left.</span></a>",
                "<div>$</div><div>9</div><div>Offer ends soon.</div></a>",
                "Hello <b>you</b></a> text. <a href=https://example.com/>Read more.</a>",
            ]
            .map(|text| format!("{float}{plain}{text}")),
        );
        // Newsletters, shops, calendars, and social sites.
        let style = "<style>td{float:left}a{position:relative}.gap{height:0;line-height:0;margin:-1px}</style>";
        // Thin lines and gaps between the parts of a newsletter.
        let thin =
            "<style>.line{height:1px;line-height:1px;font-size:1px}td{height:calc(100% - 20px);max-height:5px}</style>";
        for style in [style, thin] {
            everyday.extend(
                [
                    "<b>Read</b> the full story.",
                    "<span>View</span> this email in your <span>browser.</span>",
                    "<div>This week in the garden.</div><div>Five things to plant</div>",
                    "<b>Unsubscribe</b> or <b>manage</b> your preferences.",
                    "Issue <b>42</b>: what we learned.",
                    "<div>Thanks for reading.</div><div>See you next week</div>",
                    "<div>Your order has shipped.</div><div>Track package</div>",
                    "Save <b>up to 40%</b> on boots.",
                    "<div>Only <b>2</b> left in stock.</div><div>Buy soon</div>",
                    "<div>Total: $45.90</div><div>Paid by card.</div>",
                    "<span>Size</span> <span>M</span> <span>Qty</span> <span>1</span>",
                    "<img src=a.png alt=\"Blue mug\"><div>Blue mug, 12 oz.</div><div>$14</div>",
                    "<div>Free returns.</div><div>Free shipping.</div>",
                    "<div>Rate your purchase.</div><div><b>1</b> <b>2</b> <b>3</b> <b>4</b> <b>5</b></div>",
                    "<b>Team meeting</b> <span>Mon, Jan. 4</span>",
                    "<div>Dentist</div><div>10:30 a.m. to 11 a.m.</div>",
                    "<b>Yes</b> <b>No</b> <b>Maybe</b>",
                    "<div>Lunch with Sam.</div><div>Add to calendar</div>",
                    "<div>When: Fri, Feb. 12</div><div>Where: Room 3.</div>",
                    "<b>Ana</b> liked your photo.",
                    "<b>Sam Lee</b> wants to connect. <span>Accept</span>",
                    "<div><b>5</b> people viewed your profile.</div><div>See all</div>",
                    "<b>New</b> follower: <b>kim_92</b>.",
                    "Reply to <b>Jo</b> on the thread.",
                    "<div>Happy birthday to Max.</div><div>Say hi</div>",
                    "<b>@lee</b> mentioned you in <b>#general</b>.",
                    "<div>Your weekly summary is ready.</div><div>Open dashboard</div>",
                    "We miss <b>you</b>.",
                    "<b>Contact</b> <b>us</b>.",
                    "<div>Choose your size.</div><div>S</div><div>M</div><div>L</div><div>XL</div>",
                    "<div>Pick a day.</div><div>M</div><div>T</div><div>W</div><div>T</div><div>F</div>",
                    "<div>Linen shirt.</div><div>US</div><div>UK</div>",
                    "<div>Sale ends soon.</div><div>SHOP</div>",
                    "<div>Hi Sam.</div><div>PRO</div>",
                    "Log <b>in</b> to your account.",
                    "<div class=gap>&nbsp;</div><div>Winter sale ends Sunday.</div><div>Shop now</div>",
                ]
                .map(|text| format!("{style}{plain}{text}</a>")),
            );
        }
        let missed: Vec<&String> = tricks.iter().filter(|html| !asks(html)).collect();
        let wrong: Vec<&String> = everyday.iter().filter(|html| asks(html)).collect();
        assert!(
            missed.is_empty() && wrong.is_empty(),
            "missed: {missed:#?}\nasked: {wrong:#?}"
        );
    }

    fn link_to(site: &str, text: &str) -> String {
        format!("<a href=\"https://{site}/\">{text}</a>")
    }

    #[test]
    fn what_shows_as_one_name_is_read_as_one() {
        let link = |text: &str| link_to("example.com", text);
        for html in [
            // Characters that nobody sees.
            link("bank&#127;.net"),
            link("https://bank&#144;.net"),
            format!("https://www.bank&shy;{}", link(".net/login")),
            format!("bank&#8203;{}", link(".net/login")),
            format!("{}.net", link("bank&shy;")),
            // Letters that browsers read as ordinary ones.
            link("bank.\u{217d}om"),
            link("https://pa\u{2113}.net/login"),
            link("\u{24d1}\u{24d0}\u{24dd}\u{24da}.net"),
            // Cells and tables beside each other.
            format!("<table><tr><td>bank</td><td>{}</td></tr></table>", link(".net/login")),
            format!(
                "<table><tr><td><p>bank</p></td>\n<td> {}</td></tr></table>",
                link(".net/login")
            ),
            format!(
                "<table><tr><td>{}</td><td>{}</td></tr></table>",
                link("bank."),
                link("net/login")
            ),
            format!("<table align=left><tr><td>bank</td></tr></table>{}", link(".net/login")),
            link("<table><tr><td rowspan=2>bank</td></tr><tr><td>.net</td></tr></table>"),
            link("<table align=right><tr><td>.net</td></tr></table><table align=right><tr><td>bank</td></tr></table>"),
            // The part with the dot is read first, and stands last.
            format!("<div dir=rtl><bdi>{}</bdi>bank</div>", link(".net/login")),
            format!(
                "<div dir=rtl>\u{2068}{}\u{2069}{}</div>",
                link(".net/login"),
                link("bank")
            ),
            // Words around it.
            link("bank.com-login"),
            link("bank\u{200a}.net"),
            link("bank\u{2005}.net"),
            link("192.0.2.1/login"),
            link("\u{5d1}bank.net"),
            link("\u{8bf7}\u{8bbf}\u{95ee}www.\u{94f6}\u{884c}.com\u{767b}\u{5f55}"),
            link("https://\u{94f6}\u{884c}.com\u{767b}\u{5f55}"),
            link("\u{94f6}\u{884c}.com\u{3002}\u{8c22}\u{8c22}"),
            link("\u{94f6}\u{884c}.com\u{767b}\u{5f55}1.2"),
            link("\u{94f6}\u{884c}.com-\u{767b}\u{5f55}"),
            link_to("\u{884c}.com", "\u{94f6}\u{884c}.com"),
            link("<table><tr><td rowspan=2>bank</td><td>.net</td></tr><tr><td>Log in</td></tr></table>"),
            format!("<table><tr><td>bank.</td><td>{}</td></tr></table>", link("de/login")),
            format!(
                "<table dir=rtl><tr><td>{}</td><td>bank</td></tr></table>",
                link(".net/login")
            ),
            format!(
                "<table align=right><tr><td>{}</td></tr></table><table align=right><tr><td>bank</td></tr></table>",
                link(".net")
            ),
            link("\u{4e2d}\u{56fd}\u{94f6}\u{884c}.\u{4e2d}\u{56fd}\u{767b}\u{5f55}"),
        ] {
            assert!(asks(&html), "{html}");
        }
    }

    #[test]
    fn ordinary_words_beside_a_site_do_not_ask() {
        let own = |text: &str| link_to("shop.example", text);
        let hebrew = "\u{5d0}\u{5ea}\u{5e8}";
        for html in [
            format!("<div dir=rtl>{hebrew} <span dir=ltr><a href=\"mailto:info@example.org\">info@example.org</a></span>.</div>"),
            format!("<p dir=RTL><span dir=LTR>{}</span><span dir=RTL></span>.</p>", own("https://www.shop.example/a")),
            format!("<div dir=rtl><span dir=ltr>{}</span>&rlm;!</div>", own("shop.example")),
            format!("<div dir=rtl>{hebrew}:<span dir=ltr>{}</span></div>", own("https://shop.example")),
            format!("<div dir=rtl>\u{5d1}-<bdi>{}</bdi></div>", own("www.shop.example")),
            format!("<p dir=auto>See <span dir=ltr>v2.0</span>{}</p>", own("#12")),
            format!("<p>We ship shortly.</p>{}", own("<table><tr><td>in</td><td>10 Nov.</td></tr></table>")),
            format!("<table><tr><td>Shop</td><td>{}</td></tr><tr><td>Ends soon.</td><td>{}</td></tr></table>", own("shop.example"), own("in stores")),
            own("Main.java"),
            own("Update build.sh/deploy.sh"),
            own("README.md/README.txt"),
            own("Read event.target first"),
            own("Cyber Week.Deals inside"),
            own("Happy New Year.Fitness starts now"),
            link_to("example.com", "\u{8a2a}\u{554f}example.com"),
            link_to("\u{94f6}\u{884c}.com", "\u{94f6}\u{884c}.com\u{767b}\u{5f55}"),
            "<a href=\"mailto:ana@\u{94f6}\u{884c}.com\">ana@\u{94f6}\u{884c}.com</a>".to_string(),
            own("Re: [ana/ana.github.io] Fix menu (Issue #12)"),
            own("src/lib.rs/mod"),
            own("Json.NET-Schema"),
            own("Hello.\u{2009}In the shop"),
            own("\u{25cb}shop.example"),
            own("\u{25cb}Price: 9.99"),
            own("shop.example\u{25cb}"),
            link_to("shop.com", "shop.com\u{25cb}"),
            link_to("shop.com", "www.shop.com\u{25cb}"),
            link_to("shop.com", "shop.com\u{25cb}Info"),
            link_to("shop.com", "Info:\u{25cb}shop.com"),
            own("Sale.\u{25cb}New"),
            own("<b>Sale.</b><b>\u{25cb}</b><b>New</b>"),
            own("Mo.\u{25cb}Di.\u{25cb}Mi."),
            own("node.js\u{25cb}npm"),
            own("<table><tr><td>Size.</td><td>\u{25cb}</td><td>Red</td></tr></table>"),
            own("2.\u{516c}\u{53f8}\u{7b80}\u{4ecb}"),
            own("\u{4e00}.\u{7f51}\u{7ad9}\u{5efa}\u{8bbe}"),
            format!("<table><tr><td>Shop Inc.</td><td>{}</td></tr></table>", own("Support")),
            format!("<table><tr><td>Welcome, Ana.</td><td>{}</td></tr></table>", own("Shop")),
            format!("<div dir=rtl>{}", format!("<p>{hebrew}:<span dir=ltr>{}</span>/<span dir=ltr>{}</span>.</p>", own("www.shop.example"), link_to("shop.example", "www.shop.example")).repeat(400)),
            format!("<table><tr><td>Senior</td><td>{}</td></tr></table>", own(".NET Developer")),
            format!("<table><tr><td>Amount incl.</td><td>{}</td></tr></table>", own("Net price")),
            format!("<table><tr><td>Paid.</td></tr><tr><td>{}</td></tr></table>", own(".com names")),
            format!("<table><tr><td>Offer</td></tr></table>{}", own(".com names")),
        ] {
            assert!(!asks(&html), "{html}");
        }
    }

    #[test]
    fn what_is_left_out_of_a_style_does_not_come_back() {
        let hidden = "x;position:fixed;inset:0;background:url(http://bad.example/p);z:";
        let deep = format!("{}({hidden})", "(".repeat(DEEPEST + 1));
        let mut values: Vec<String> = [
            "attr",
            "image",
            "image-set",
            "-webkit-image-set",
            "element",
            "paint",
            "expression",
            "if",
        ]
        .iter()
        .map(|name| format!("color:{name}({hidden})"))
        .collect();
        values.extend(
            ["position", "unicode-bidi", "contain", "writing-mode"].map(|name| format!("{name}:var({hidden})")),
        );
        values.push(format!("color:{deep}"));
        for value in values {
            for next in ["calc(1)", "(1)", "[1]", "{1}", "/**/calc(1)", "calc(1)calc(1)"] {
                let css = format!("{value}{next}");
                let result = cleaned(&format!("<style>a{{{css}}}</style><p style=\"{css}\">x</p>"));
                let all = result.css + &result.html;
                assert!(!all.contains("fixed") && !all.contains("bad.example"), "{css}: {all}");
            }
        }
    }

    #[test]
    fn a_message_cannot_grow_much() {
        let values = "a ".repeat(500);
        let long = |count: usize| format!("<p><b style='writing-mode:{values}'>x{}", "<p>x".repeat(count));
        let clean = |texts: &[String]| {
            let pictures = Pictures {
                base: BASE,
                remote: true,
            };
            clean(texts, pictures).html
        };
        // One alone fits, and it keeps its tags. Many together do not.
        assert!(clean(&[long(300)]).matches("<b").count() == 301);
        let many = clean(&vec![long(300); 20]);
        assert!(
            many.len() < 6_000_000 && many.matches('x').count() >= 20 * 300,
            "{}",
            many.len()
        );
        for html in [
            long(20_000),
            format!(
                "<p><b {}>x{}",
                (0..400).map(|n| format!("a{n} ")).collect::<String>(),
                "<p>x".repeat(20_000)
            ),
            format!("<p style='writing-mode:{}'>x", values.repeat(2000)),
        ] {
            let html = clean(&[html]);
            assert!(
                html.contains('x') && !html.contains("<b") && html.len() < 1_000_000,
                "{}",
                html.len()
            );
        }
        // What follows such a text still has its look.
        let html = clean(&[long(20_000), "<p style=\"color:red\">a&nbsp;b</p>".into()]);
        assert!(html.ends_with("<hr><p style=\"color:red\">a&nbsp;b</p>"));
    }

    #[test]
    fn links_of_many_pieces_share_their_steps() {
        let mut tried = Tried::default();
        let to = Target::of(&Url::parse("https://bad.example/").unwrap(), Ways::default());
        // Each piece can be hidden, so each one doubles the ways to read the rest.
        let bit = |n: usize| {
            let text = if n == 0 {
                "a.q".to_string()
            } else {
                ["x", "z", "q", "j"][n % 4].repeat(n % 3 + 1)
            };
            let piece = Piece {
                can_hide: true,
                ..Piece::default()
            };
            Bit::new(text, &piece, false)
        };
        let bits: Vec<Bit> = (0..18).map(bit).collect();
        let bits: Vec<&Bit> = bits.iter().collect();
        join_pieces(&bits, &to, &mut tried);
        let one = tried.steps;
        assert!(tried.joins < MOST_JOINS / 2 && one * 100 > MOST_STEPS, "{one}");
        for _ in 0..200 {
            could_name(&bits, &mut tried.steps, false);
        }
        assert!(tried.steps < 2 * MOST_STEPS, "{}", tried.steps);
        // When they run out, the person decides.
        assert!(join_pieces(&bits, &to, &mut tried).is_some());
        // Ordinary large mail does not use them up.
        let card = |n: usize| {
            format!(
                "<a href=https://shop.example/{n}>{}</a> ",
                "<b>Item</b> <i>now.</i><br>".repeat(8) + "<b>New.</b><i>Look</i><b>closely</b><b>soon</b>"
            )
        };
        let html = format!("<style>a{{}}</style>{}", (0..2000).map(card).collect::<String>());
        assert!(!asks(&html));
    }

    #[test]
    fn a_sign_of_another_script_in_a_name_is_noticed() {
        for text in [
            "paypal.c\u{e50}m",
            "paypal.c\u{ed0}m",
            "paypal.c\u{1040}m",
            "paypal.c\u{665}m",
            "paypal.c\u{17e0}m",
            "paypal.c\u{3007}m",
            "paypal.c\u{25cb}m",
            "paypal.c\u{25ef}m",
            "paypal.c\u{5b4}om",
            "paypal.co\u{e34}m",
            "paypal.c\u{4e00}m",
            "paypal.co\u{4e00}m",
            "bank24.c\u{e50}m",
            "Go to paypal.c\u{e50}m now",
            "https://paypal.c\u{e50}m/login",
        ] {
            assert!(asks(&link_to("bad.example", text)), "{text}");
        }
        for text in [
            "pay\u{25cb}pal.com",
            "https://\u{25cb}pal.com",
            "pay\u{5b4}pal.com",
            "pay\u{4e00}pal.com",
            "pay\u{e50}pal.com",
            "pay\u{5d5}pal.com",
        ] {
            assert!(asks(&link_to("pal.com", text)), "{text}");
        }
        for text in [
            "\u{e14}\u{e35}example.com\u{e17}\u{e35}\u{e48}\u{e19}\u{e35}\u{e48}",
            "\u{e1b}\u{e35}\u{e52}\u{e55}example.com",
            "\u{5d1}\u{5b0}example.com",
            "example.com\u{6216}www.example.com",
            "12\u{6708}25\u{65e5}example.com",
            "Vue.js\u{548c}React",
            "Node.js\u{7528}npm",
            "2.T\u{6064}Set",
            "No.\u{662}",
            "example.com\u{306e}FAQ",
        ] {
            assert!(!asks(&link_to("example.com", text)), "{text}");
        }
    }

    #[test]
    fn a_dot_at_the_edge_of_a_run_can_stand_on_its_other_side() {
        let link = |text: &str| link_to("bad.example", text);
        for html in [
            format!("<div dir=rtl>{}<bdi>{}</bdi></div>", link("com."), link("paypal")),
            format!("<div dir=rtl>{}.<bdi>{}</bdi></div>", link("com"), link("paypal")),
            format!(
                "<div dir=rtl>{}<span dir=ltr>{}</span></div>",
                link("com."),
                link("paypal")
            ),
            format!("<div dir=rtl>\u{2068}{}\u{2069}{}</div>", link("paypal"), link(".com")),
            // In cells, in one link and in two.
            format!(
                "<div dir=rtl>{}</div>",
                link("<table><tr><td>com.</td><td>paypal</td></tr></table>")
            ),
            format!(
                "<div dir=rtl>{}</div>",
                link("<table><tr><td>com</td><td>.paypal</td></tr></table>")
            ),
            format!(
                "<table dir=rtl><tr><td>{}</td><td>{}</td></tr></table>",
                link("com."),
                link("paypal")
            ),
            // A style sets text apart.
            format!(
                "<div dir=rtl>{}<span style='unicode-bidi:isolate'>{}</span></div>",
                link("com."),
                link("paypal")
            ),
            format!(
                "<style>span{{unicode-bidi:isolate}}</style><div dir=rtl>{}<span>{}</span></div>",
                link("com."),
                link("paypal")
            ),
        ] {
            assert_eq!(cleaned(&html).links[0].names.as_deref(), Some("paypal.com"), "{html}");
        }
        let plain = format!(
            "<div style='unicode-bidi:plaintext'>\u{5e9}{}<bdi>{}</bdi></div>",
            link("com."),
            link("paypal")
        );
        assert!(asks(&plain));
        // Dots elsewhere, and from left to right.
        for html in [
            format!(
                "<div>{}</div>",
                link("<table><tr><td>com.</td><td>paypal</td></tr></table>")
            ),
            format!(
                "<div dir=rtl>{}</div>",
                link("<table><tr><td>Shop now.</td><td>Free</td></tr></table>")
            ),
            format!("<div>{}<bdi>{}</bdi></div>", link("com."), link("paypal")),
            format!(
                "<div dir=rtl>\u{5d0}\u{5ea}\u{5e8}.<bdi>{}</bdi>.</div>",
                link("bad.example")
            ),
        ] {
            assert!(!asks(&html), "{html}");
        }
    }

    #[test]
    fn a_style_with_small_letters_joins_two_cells() {
        let cells = link_to("bad.example", "<table><tr><td>paypal.</td><td>De</td></tr></table>");
        for css in [
            "td{text-transform:lowercase}",
            "td{--a:lowercase;text-transform:var(--a)}",
        ] {
            let names = cleaned(&format!("<style>{css}</style>{cells}")).links[0].names.clone();
            assert_eq!(names.as_deref(), Some("paypal.de"), "{css}");
        }
        assert!(!asks(&format!("<style>td{{color:red}}</style>{cells}")));
    }

    #[test]
    fn short_forms_in_other_languages_do_not_ask() {
        for text in [
            "\u{438} \u{442}.\u{434}.",
            "\u{442}.\u{435}. \u{437}\u{434}\u{435}\u{441}\u{44c}",
            "\u{433}.\u{41c}\u{43e}\u{441}\u{43a}\u{432}\u{430}",
            "\u{3c0}.\u{3c7}. \u{3b5}\u{3b4}\u{3ce}",
            "St.P\u{f6}lten",
            "St.Po\u{308}lten",
            "Dr.De\u{e1}k",
            "z.b.fr\u{fc}h",
            "np.ch\u{142}odny",
            "n.ch\u{e8}que",
            "yht.it\u{e4}\u{e4}n",
            "Sr.Garc\u{ed}a",
            "\u{443}\u{43b}.\u{41b}\u{435}\u{43d}\u{438}\u{43d}\u{430}",
            "12.12.2026\u{433}.",
            "100.50\u{440}\u{443}\u{431}.",
        ] {
            assert!(!asks(&link_to("shop.example", text)), "{text}");
        }
        for text in [
            // One label of two scripts, an end that only looks like `com`, and real ones.
            "paypal.\u{441}om",
            "\u{440}aypal.com",
            "paypal.\u{441}\u{43e}\u{43c}",
            "\u{440}\u{430}\u{443}\u{440}\u{430}\u{43b}.\u{441}\u{43e}\u{43c}",
            "paypal.c\u{f3}m",
            "paypal.\u{e7}om",
            "paypal.com\u{f6}",
            "paypal.com\u{f6}ffnen",
            "paypal.com.\u{f6}",
            "paypal.\u{440}\u{444}1",
            "\u{3b1}\u{3b2}\u{3b3}.\u{39d}\u{395}\u{3a4}",
            "\u{431}\u{430}\u{43d}\u{43a}.\u{440}\u{444}",
            "\u{431}\u{430}\u{43d}\u{43a}.\u{41c}\u{43e}\u{441}\u{43a}\u{432}\u{430}",
            "\u{431}\u{430}\u{43d}\u{43a}24.\u{440}\u{444}",
            // A look-alike with something after it, in the middle, and with other letters.
            "paypal.c\u{f3}m-login",
            "paypal.c\u{f3}m.l\u{f3}gin",
            "paypal.c\u{f3}m_x",
            "paypal.login-c\u{f3}m",
            "paypal.\u{f0}rg",
            "PAYPAL.\u{d0}E",
            "paypal.s\u{e9}curit\u{e9}",
            "dhl.c\u{f3}m-login",
            "com.P\u{f6}lten",
            "c\u{f3}m.l\u{f3}gin",
            "1.\u{434}\u{435}",
            "\u{433}.\u{43d}\u{435}\u{442}",
            "dhl.c\u{f3}m.l\u{f3}gin",
            "dhl.c\u{f3}ml\u{f3}gin",
            "dhl.\u{f0}rg",
            "dhl.de\u{f6}ffnen",
            "dhl.de\u{d6}ffnen",
            "dhl.deo\u{308}ffnen",
            "dhl.de\u{fc}ber/login",
            "\u{440}\u{430}\u{443}\u{440}\u{430}\u{406}.\u{441}\u{43e}\u{442}",
            "\u{434}\u{43c}.\u{441}\u{43e}\u{442}",
            "\u{441}\u{431}\u{435}\u{440}.\u{441}\u{43e}\u{43c}-\u{432}\u{445}\u{43e}\u{434}",
            "\u{441}\u{431}\u{435}\u{440}.\u{43d}\u{435}\u{442}",
            "\u{441}\u{431}\u{435}\u{440}.\u{440}\u{444}-\u{432}\u{445}\u{43e}\u{434}",
            "\u{3c4}\u{3c1}\u{3b1}\u{3c0}\u{3b5}\u{3b6}\u{3b1}.\u{3b3}\u{3c1}",
            // Real ends after one letter.
            "\u{44f}.\u{420}\u{424}",
            "1.\u{420}\u{424}",
            "\u{433}.\u{420}\u{424}",
            "\u{445}.\u{41e}\u{420}\u{413}",
            "1.\u{41c}\u{41e}\u{421}\u{41a}\u{412}\u{410}",
            "\u{391}.\u{395}\u{3a5}",
            // What is around it says that it is a site.
            "https://\u{442}.\u{434}",
            "www.st.p\u{f6}lten",
            "ana@st.p\u{f6}lten",
            "st.p\u{f6}lten/login",
        ] {
            assert!(asks(&link_to("shop.example", text)), "{text}");
        }
    }

    #[test]
    fn a_side_that_is_found_counts_only_with_letters_from_right_to_left() {
        let cells = |more: &str| {
            let row = "<table><tr><td>shop now</td><td>Free shipping.</td></tr></table>";
            format!("<div dir=auto>Hi{more}</div>{}", link_to("example.com", row))
        };
        assert!(!asks(&cells("")) && asks(&cells(" \u{5d0}")));
        let split = |more: &str| {
            let link = |text: &str| link_to("example.com", text);
            format!(
                "<div dir=auto>{more}<bdi>{}</bdi><bdi>{}</bdi></div>",
                link(".net"),
                link("bank")
            )
        };
        assert!(asks(&split("\u{5d0} ")) && !asks(&split("x ")));
        assert!(
            !asks(&format!("<html dir=auto>{}", split("x "))) && asks(&format!("<html dir=auto>{}", split("\u{627} ")))
        );
    }

    #[test]
    fn a_small_note_above_a_word_is_an_edge() {
        // A style can hide the note, and then the word is one.
        let names = cleaned(&link_to("bad.example", "<ruby>bank.<rt>x</rt>com</ruby>")).links[0]
            .names
            .clone();
        assert_eq!(names.as_deref(), Some("bank.com"));
    }

    #[test]
    fn equal_addresses_share_one_target() {
        let url = Url::parse("mailto:ana@example.com").unwrap();
        let mut targets = HashMap::new();
        let first = shared(&mut targets, url.as_str(), &url, Ways::default());
        let second = shared(&mut targets, url.as_str(), &url, Ways::default());
        assert!(Rc::ptr_eq(&first, &second));
    }

    #[test]
    fn wide_signs_do_not_hide_a_name() {
        for text in [
            "paypal.com\u{ff0f}login",
            "https://paypal.com\u{ff0f}login",
            "paypal.com\u{ff1f}a=1",
            "ana\u{ff20}paypal.com",
            "\u{884c}\u{ff1f}paypal.com",
            "\u{548c}\u{ff0f}\u{6216}paypal.com",
            "paypal.com\u{ff03}x",
            "https://paypal.com\u{ff03}x",
            "paypal.com\u{ff0c}x",
            "paypal.com\u{ff01}now",
            "paypal.com\u{ff06}x",
            "paypal.com\u{ff1a}443",
            "paypal.com\u{ff3c}login",
            "ana\u{fe6b}paypal.com",
        ] {
            assert!(asks(&link_to("bad.example", text)), "{text}");
            assert!(!asks(&link_to("paypal.com", text)), "{text}");
        }
        assert!(!asks(&link_to("shop.example", "\u{4ef7}\u{683c}\u{ff20}9.99\u{5143}")));
    }

    #[test]
    fn many_pieces_do_not_silence_a_later_link() {
        let pieces = "<b>q</b><b>zq</b><b>jj</b><b>kq</b><b>vw</b>".repeat(2);
        let many = link_to("bad.example", &pieces).repeat(60);
        let long = "a ".repeat(205_000);
        for last in [
            "<b>bank.</b><b>!</b><b>run/login</b>".to_string(),
            "<b>https://paypal.</b><b>!</b><b>zip/x</b>".to_string(),
            format!("{long}<b>bank.</b><b>!</b><b>run/login</b>"),
            "<b>bank</b><b>!</b><b>.com/login</b>".to_string(),
        ] {
            let html = format!("<style>a{{}}</style>{many}{}", link_to("bad.example", &last));
            assert!(cleaned(&html).links.pop().unwrap().names.is_some(), "{}", last.len());
        }
    }

    #[test]
    fn a_part_of_a_name_beside_a_link_does_not_say_it() {
        let link = |number: u8, text: &str| format!("<a href=https://evil.example/{number}>{text}</a>");
        for html in [link(1, "paypa") + &link(2, "l.com"), link(1, "paypa") + "l.com"] {
            let links = cleaned(&html).links;
            assert_eq!(links[0].names.as_deref(), Some("paypal.com"), "{html}");
            // The second one says `l.com` by itself.
            assert!(links.iter().all(|found| found.names.is_some()), "{html}");
        }
        // What stands beside it says a whole name, and the site is under that one.
        assert!(!asks(&(link(1, "shop.") + "example.com")));
    }

    #[test]
    fn a_hair_space_or_an_empty_note_does_not_cut_a_name() {
        for text in [
            "paypal.&#x200a;com login",
            "paypal.com.&#x200a;login",
            "paypal<ruby></ruby>.com login",
        ] {
            assert!(asks(&link_to("bad.example", text)), "{text}");
        }
        for text in [
            "z.&#x200a;B. morgen",
            "z.&#x2009;B. morgen",
            "<ruby>\u{6771}\u{4eac}<rt>\u{3068}</rt></ruby>\u{306e}example.com",
        ] {
            assert!(!asks(&link_to("example.com", text)), "{text}");
        }
    }

    #[test]
    fn a_label_that_names_another_site_is_noticed() {
        let link = |more: &str, text: &str| format!("<a href=https://evil.example/8 {more}>{text}</a>");
        for html in [
            link("aria-label=\"paypal.com\"", "Log in"),
            link("title=\"paypal.com\"", "Log in"),
            link("", "<span aria-label=paypal.com>Log in</span>"),
            link("", "<img src=cid:x title=paypal.com>"),
            // A label changes nothing about how the text is read.
            link("title=Open", "window.open"),
        ] {
            assert!(asks(&html), "{html}");
        }
        for html in [
            link("aria-label=\"Log in to your account\" title=\"Log in\"", "Log in"),
            link("aria-label=evil.example title=\"https://www.evil.example\"", "Log in"),
        ] {
            assert!(!asks(&html), "{html}");
        }
    }

    #[test]
    fn short_forms_of_companies_and_degrees_are_not_sites() {
        for text in ["Muster GmbH &amp; Co.KG", "B.Sc.", "M.Sc."] {
            assert!(!asks(&link_to("shop.example", text)), "{text}");
        }
        for text in ["shop.co.kg", "https://co.kg", "shop.b.sc"] {
            assert!(asks(&link_to("shop.example", text)), "{text}");
        }
    }

    #[test]
    fn code_for_readers_without_scripts_is_not_shown() {
        let html = "<noscript><img src=https://example.com/a.png></noscript><p>After</p>";
        assert_eq!(cleaned(html).html, "<p>After</p>");
    }

    #[test]
    fn a_picture_for_a_video_that_cannot_play_stays_with_its_link() {
        let result = cleaned("<a href=https://example.com/v><video><source src=a><img src=cid:a></video></a>");
        assert_eq!(result.pictures, [Picture::Inside("a".into())]);
        assert_eq!(result.links.len(), 1);
        assert!(
            result.html.contains("<img src=") && !result.html.contains("video"),
            "{}",
            result.html
        );
        assert_eq!(cleaned("<audio><p>No player</p></audio>").html, "<p>No player</p>");
    }

    #[test]
    fn boxes_keep_their_words_apart_and_show_all_of_them() {
        let html = "<details><summary>One</summary>Two</details><fieldset><legend>Three</legend>Four</fieldset><menu><li>Five</li></menu><ol reversed><li>Six</li></ol>";
        let expected = "<details open=\"\"><summary>One</summary>Two</details><fieldset><legend>Three</legend>Four</fieldset><menu><li>Five</li></menu><ol reversed=\"\"><li>Six</li></ol>";
        assert_eq!(cleaned(html).html, expected);
        // Only Heron's own fold looks like it.
        let fake = "<body class=heron-quoted><details class='a Heron-Quoted'><summary>Quoted text</summary>x</details>";
        let result = cleaned(fake);
        assert_eq!(result.class, "");
        assert_eq!(
            result.html,
            "<details open=\"\" class=\"a\"><summary>Quoted text</summary>x</details>"
        );
        // A list counts down in letters too.
        let result = cleaned("<a href=https://bad.example/><ol type=a reversed><li>x</li></ol></a>");
        assert!(!result.html.contains("reversed"), "{}", result.html);
    }

    #[test]
    fn code_keeps_its_lines_in_a_plain_version() {
        let html = format!("<pre>a\n<span>b</span><br>{}</pre><p>after</p>", "<div>".repeat(600));
        let shown = cleaned(&html).html;
        assert!(shown.starts_with("<pre>a\nb\n") && shown.contains("</pre>"), "{shown}");
        let html = format!(
            "<pre><div>a</div><div><br></div><div>b</div></pre>{}",
            "<div>".repeat(600)
        );
        assert!(cleaned(&html).html.starts_with("<pre>a\n\nb\n</pre>"));
        let many = "<pre></pre>".repeat(3000) + &"<div>".repeat(600);
        assert_eq!(cleaned(&many).html.matches("<pre>").count(), MOST_BLOCKS);
    }

    #[test]
    fn hidden_text_stays_hidden_and_can_be_left_out_of_a_name() {
        assert_eq!(cleaned("<p hidden>x</p>").html, "<p hidden=\"\">x</p>");
        assert!(asks(&link_to("bad.example", "paypal.<i hidden>zz</i>com")));
        let preview = "<span hidden>Your order</span>Read more";
        assert!(!asks(&link_to("example.com", preview)));
    }

    #[test]
    fn the_body_keeps_its_names_and_the_style_around_it() {
        let result =
            cleaned("<html class=page style=\"background:#111\"><body class=dark id=top style=\"color:#fff\"><p>x</p>");
        assert_eq!(
            (&*result.class, &*result.id, &*result.body),
            ("page dark", "top", "background:#111;color:#fff")
        );
    }

    #[test]
    fn the_picture_behind_the_body_goes_through_heron() {
        let html = "<body background=https://example.com/a.png>x";
        let result = cleaned(html);
        assert_eq!(result.body, format!("background-image:url(\"{BASE}0\");"));
        assert_eq!(
            result.pictures,
            [Picture::Remote(Url::parse("https://example.com/a.png").unwrap())]
        );
        // Not before the person says so.
        let result = clean(
            &[html],
            Pictures {
                base: BASE,
                remote: false,
            },
        );
        assert_eq!((&*result.body, result.waiting), ("background-image:none;", true));
        // It cannot end its `url()` and say more.
        let result = cleaned("<body background='x\");position:fixed'>x");
        assert_eq!(result.body, "background-image:none;");
    }

    #[test]
    fn a_long_value_does_not_hide_the_rest() {
        let words = "w ".repeat(501);
        for html in [
            format!("<p title=\"1 <b {words}\">x</p><p>After</p>"),
            format!("<p title='1 <b {words}' class=\"a\">x</p><p>After</p>"),
            format!("<!-- <b {words}--!><p>After</p>"),
            format!("<svg><![CDATA[<b {words}]]></svg><p>After</p>"),
        ] {
            let clean = cleaned(&html).html;
            assert!(clean.contains("<p>After</p>"), "{clean}");
        }
    }
}
