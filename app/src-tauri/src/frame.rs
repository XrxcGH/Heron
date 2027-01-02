//! Shows a message in a frame that can reach nothing: not the app, not the network, and not another page.

use crate::{
    attempts::{Attempts, Way},
    mail,
    storage::Storage,
};
use heron_core::{body, clean, clean_simply, content, parse, Cleaned, Link, Picture, Pictures, Stored};
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::{
    async_runtime::spawn_blocking,
    http::{Response, StatusCode},
    AppHandle, Manager, State,
};
use url::Url;

#[cfg(windows)]
const MAIL: &str = "http://mail.localhost/";
#[cfg(windows)]
const PICTURES: &str = "http://pic.localhost/";
#[cfg(not(windows))]
const MAIL: &str = "mail://localhost/";
#[cfg(not(windows))]
const PICTURES: &str = "pic://localhost/";

/// The same colors and sizes as in the app.
const TOKENS: &str = include_str!("../../src/theme/tokens.css");
const STYLE: &str = include_str!("frame.css");
/// The only script that runs in the frame. It reports how tall the message is, which link is in use, and the keys
/// Escape, Ctrl+F, and zoom. When the page asks, it makes the message larger, and finds words in it.
const SCRIPT: &str = include_str!("frame.js");
/// The policy allows the script by this. A test prints the right one when the script changes.
const SCRIPT_HASH: &str = "sha256-OJyNdwQLx5NeGLYqqXB/HhVOa2s4sMxtxQ3Q6RiyW+A=";
/// The oldest one goes away when there are more, if the page forgot to say so.
const MOST: usize = 1000;
/// A message that takes longer than this to prepare shows without its design. That does not help when `body` is the slow part,
/// because it also cleans the texts, to see whether one shows anything, and both ways need it. `too_much` in heron-core limits that.
const LONGEST: Duration = Duration::from_secs(20);

type Answer = Response<Vec<u8>>;

/// How the app looks now. A message without colors of its own follows it.
#[derive(Debug, Clone, Deserialize)]
pub struct Look {
    dark: bool,
    /// The accent color for this mode, such as `#1c1c1c`.
    accent: String,
    /// How large text is. 1 is the ordinary size.
    scale: f32,
}

/// What the page needs to show a message.
#[derive(Debug, Clone, Serialize)]
pub struct Shown {
    id: u64,
    address: String,
    /// The only addresses that the frame may report.
    links: Vec<Url>,
    /// Whether pictures from the internet are left out.
    waiting: bool,
    /// It has no look of its own, so it follows the app.
    plain: bool,
    /// Its design is left out, because that is too large or takes too long.
    simple: bool,
    /// The parts that show as pictures in the text, which the list of attachments leaves out.
    inside: Vec<usize>,
}

/// A link that opens only after a question, or not at all yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    address: Url,
    /// The other site that its text names.
    names: Option<String>,
    /// It is not in any message that shows, so it never opens.
    unknown: bool,
}

/// A second click within this time does nothing, so nothing can open a hundred pages at once. This does not prove that a person clicked.
const BETWEEN_CLICKS: Duration = Duration::from_millis(300);

type Inside = Box<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

/// The messages that show, the oldest first.
#[derive(Default)]
struct Showing {
    last: u64,
    /// Those up to this number are gone, also if they were not ready yet.
    gone: u64,
    messages: VecDeque<Arc<Message>>,
}

struct Message {
    id: u64,
    document: String,
    pictures: Vec<Picture>,
    links: Vec<Link>,
    /// The bytes of a picture inside the message, by its content id.
    inside: Inside,
    downloads: heron_net::Batch,
}

pub struct Frames {
    messages: Mutex<Showing>,
    attempts: Attempts,
    web: heron_net::Pictures,
    clicked: Mutex<Option<Instant>>,
    /// Opens an address in the default browser.
    browser: Box<dyn Fn(&Url) + Send + Sync>,
}

impl Frames {
    pub fn new() -> Result<Frames, heron_net::Refused> {
        Frames::with(Box::new(open_in_browser))
    }

    fn with(browser: Box<dyn Fn(&Url) + Send + Sync>) -> Result<Frames, heron_net::Refused> {
        Ok(Frames {
            messages: Mutex::default(),
            attempts: Attempts::default(),
            clicked: Mutex::default(),
            web: heron_net::Pictures::new()?,
            browser,
        })
    }

    /// Gives what the page needs, and the message for `keep`, or nothing when it was given up.
    fn prepare(
        &self,
        message: &Stored,
        look: &Look,
        pictures: bool,
        way: &Way,
        inside: Inside,
    ) -> Option<(Shown, Message)> {
        let id = {
            let mut showing = self.messages.lock().unwrap();
            showing.last += 1;
            showing.last
        };
        let body = body(message);
        if way.given_up() {
            return None;
        }
        let base = format!("{PICTURES}{id}/");
        let pictures = Pictures {
            base: &base,
            remote: pictures,
        };
        let cleaned = match way.simple {
            true => clean_simply(&body.texts),
            false => clean(&body.texts, pictures),
        };
        if way.given_up() {
            return None;
        }
        let document = document(&cleaned, body.plain.then_some(look));
        // Only what can really be drawn, so nothing is left out of the list that does not show.
        // shortcut: a picture that the message's own styles hide counts as shown. Have frame.js report what is drawn if
        // people miss files.
        let drawn = |picture: &Picture| {
            let Picture::Inside(name) = picture else { return None };
            let part = mail::part_named(message, name)?;
            heron_net::Picture::from_bytes(inside(name)?).map(|_| part)
        };
        let in_text = cleaned.pictures.iter().filter_map(drawn).collect();
        let shown = Shown {
            id,
            address: format!("{MAIL}{id}"),
            links: cleaned.links.iter().map(|link| link.address.clone()).collect(),
            waiting: cleaned.waiting,
            plain: body.plain,
            simple: cleaned.simple,
            inside: in_text,
        };
        let message = Message {
            id,
            document,
            pictures: cleaned.pictures,
            links: cleaned.links,
            inside,
            downloads: heron_net::Batch::default(),
        };
        Some((shown, message))
    }

    fn keep(&self, message: Message) {
        let mut showing = self.messages.lock().unwrap();
        if message.id <= showing.gone {
            return;
        }
        let all = &mut showing.messages;
        all.push_back(Arc::new(message));
        if all.len() > MOST {
            if let Some(oldest) = all.pop_front() {
                oldest.downloads.close();
            }
        }
    }

    fn hide(&self, id: u64) {
        self.messages.lock().unwrap().messages.retain(|message| {
            if message.id == id {
                message.downloads.close();
            }
            message.id != id
        });
    }

    /// Lets go of every message, because the page that showed them is gone.
    pub fn clear(&self) {
        let mut showing = self.messages.lock().unwrap();
        showing.gone = showing.last;
        for message in showing.messages.drain(..) {
            message.downloads.close();
        }
    }

    fn find(&self, id: &str) -> Option<Arc<Message>> {
        let id: u64 = id.parse().ok()?;
        self.messages
            .lock()
            .unwrap()
            .messages
            .iter()
            .find(|message| message.id == id)
            .cloned()
    }

    /// The page of a message, at `/<id>`.
    pub fn document(&self, path: &str) -> Answer {
        let Some(message) = self.find(path.trim_start_matches('/')) else {
            return nothing();
        };
        let app = if tauri::is_dev() {
            "http://localhost:1430"
        } else {
            "http://tauri.localhost tauri://localhost"
        };
        let policy = format!(
            "default-src 'none'; img-src {PICTURES}; style-src 'unsafe-inline'; script-src '{SCRIPT_HASH}'; form-action 'none'; base-uri 'none'; webrtc 'block'; frame-ancestors {app}; sandbox allow-scripts allow-popups"
        );
        answer(
            "text/html; charset=utf-8",
            message.document.clone().into_bytes(),
            Some(policy),
        )
    }

    /// A picture of a message, at `/<id>/<number>`.
    pub async fn picture(&self, path: &str) -> Answer {
        let found = path.trim_start_matches('/').split_once('/').and_then(|(id, number)| {
            let message = self.find(id)?;
            let picture = message.pictures.get(number.parse::<usize>().ok()?)?.clone();
            Some((message, picture))
        });
        let picture = match found {
            Some((message, Picture::Remote(address))) => self.web.fetch(&address, &message.downloads).await.ok(),
            // Away from this thread, because the picture of a stored message comes from the database.
            Some((message, Picture::Inside(id))) => spawn_blocking(move || (message.inside)(&id))
                .await
                .ok()
                .flatten()
                .and_then(heron_net::Picture::from_bytes),
            Some((_, Picture::Data(bytes))) => heron_net::Picture::from_bytes(bytes),
            None => None,
        };
        picture.map_or_else(nothing, |picture| answer(picture.kind, picture.bytes, None))
    }

    /// The link that a message holds, if it still shows. Anything else never opens.
    fn link(&self, address: &Url) -> Option<Question> {
        let showing = self.messages.lock().unwrap();
        let mut same = showing
            .messages
            .iter()
            .flat_map(|message| &message.links)
            .filter(|link| link.address == *address)
            .peekable();
        same.peek()?;
        // If one of them misleads, all of them ask, because it is not known which one was used.
        Some(Question {
            address: address.clone(),
            names: same.find_map(|link| link.names.clone()),
            unknown: false,
        })
    }

    /// What to do after a click on a link.
    pub fn click(&self, address: &Url) -> Option<Question> {
        let now = Instant::now();
        let mut last = self.clicked.lock().unwrap();
        if last.is_some_and(|last| now - last < BETWEEN_CLICKS) {
            return None;
        }
        *last = Some(now);
        drop(last);
        self.follow(address)
    }

    /// Opens a link in the default browser, or returns what to ask or say.
    fn follow(&self, address: &Url) -> Option<Question> {
        let Some(question) = self.link(address) else {
            return Some(Question {
                address: address.clone(),
                names: None,
                unknown: true,
            });
        };
        if question.names.is_some() || !on_the_web(address) {
            return Some(question);
        }
        (self.browser)(address);
        None
    }

    /// Opens a link after the person was asked. The address must still be in a message that shows.
    fn open(&self, address: &Url) {
        if on_the_web(address) && self.link(address).is_some() {
            (self.browser)(address);
        }
    }
}

fn on_the_web(address: &Url) -> bool {
    matches!(address.scheme(), "http" | "https")
}

/// On a thread of its own, because Windows can take seconds to start a browser.
pub fn open_in_browser(address: &Url) {
    let address = address.clone();
    thread::spawn(move || {
        let _ = open::that_detached(address.as_str());
    });
}

fn answer(kind: &str, bytes: Vec<u8>, policy: Option<String>) -> Answer {
    let mut answer = Response::builder()
        .header("Content-Type", kind)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        // Otherwise WebView2 would keep mail on the disk, where it is not encrypted.
        .header("Cache-Control", "no-store");
    if let Some(policy) = policy {
        answer = answer.header("Content-Security-Policy", policy);
    }
    answer.body(bytes).unwrap_or_default()
}

fn nothing() -> Answer {
    let mut answer = answer("text/plain", vec![], None);
    *answer.status_mut() = StatusCode::NOT_FOUND;
    answer
}

/// The page has the height of the message, whatever the message says. In the elements themselves, at the end, nothing in a message can win over it.
const GUARD: &str = "display:block!important;height:auto!important;min-height:0!important;max-height:none!important;aspect-ratio:auto!important;margin:0!important;transition:none!important;overflow:visible!important";
/// The same for the box, which scrolls what is too wide. A transition would win over the height that frame.js sets, and never come to rest.
const BOX: &str = "display:block!important;height:auto!important;max-height:none!important;aspect-ratio:auto!important;margin:0!important;transition:none!important;overflow:auto hidden!important";

/// `look` is for a message without colors of its own. Any other one is shown on white, which is what its sender saw.
fn document(message: &Cleaned, look: Option<&Look>) -> String {
    let (theme, own) = look.and_then(own_look).unwrap_or(("light", String::new()));
    let Cleaned {
        html,
        css,
        body,
        class,
        id,
        dir,
        ..
    } = message;
    // The box scrolls to the side that the message reads to.
    let dir = dir.map_or(String::new(), |dir| format!(" dir=\"{dir}\""));
    let escape = |value: &str| value.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let named = |name: &str, value: &str| match value {
        "" => String::new(),
        _ => format!(" {name}=\"{}\"", escape(value)),
    };
    // The styles of the message can go by these. Those of Heron do not.
    let names = named("class", class) + &named("id", id);
    let body = escape(body);
    // The box holds what floats, and scrolls what is too wide. It has a name of its own, so that a style of the message for its own
    // boxes does not change it.
    format!(
        "<!doctype html><html data-theme=\"{theme}\" style=\"{own};{GUARD}\"><head><meta charset=\"utf-8\"><style>{TOKENS}{STYLE}</style><style>{css}</style></head><body{names} style=\"{body};{GUARD}\"><heron-box{dir} style=\"{BOX}\">{html}</heron-box><script>{SCRIPT}</script></body></html>"
    )
}

fn own_look(Look { dark, accent, scale }: &Look) -> Option<(&'static str, String)> {
    let color = accent.len() == 7 && accent.starts_with('#') && accent[1..].bytes().all(|b| b.is_ascii_hexdigit());
    let theme = if *dark { "dark" } else { "light" };
    (color && (0.5..=3.0).contains(scale)).then(|| (theme, format!("--accent:{accent};--text-scale:{scale}")))
}

/// Prepares a message for its frame: `raw` as it was sent, which sample mail has, or a stored one by the `id` that
/// the page has for it.
#[tauri::command]
pub async fn show_message(
    app: AppHandle,
    raw: Option<String>,
    id: Option<String>,
    look: Look,
    pictures: bool,
) -> Result<Shown, ()> {
    let frames = app.state::<Frames>();
    let to = app.clone();
    let name = id.clone().or(raw.clone()).unwrap_or_default();
    let work = move |way: Way| prepared(&to, raw.clone(), id.clone(), &look, pictures, &way);
    let (shown, message) = frames.attempts.run(&name, LONGEST, work).await.map_err(drop)??;
    frames.keep(message);
    Ok(shown)
}

fn prepared(
    app: &AppHandle,
    raw: Option<String>,
    id: Option<String>,
    look: &Look,
    pictures: bool,
    way: &Way,
) -> Result<(Shown, Message), ()> {
    let (message, find): (_, Inside) = match (raw, id) {
        (Some(raw), None) => {
            let message = parse(raw.as_bytes()).stored;
            let inside = message.clone();
            let find = move |id: &str| {
                let part = &inside.parts[mail::part_named(&inside, id)?];
                Some(content(&part.headers, part.body.as_deref()?))
            };
            (message, Box::new(find))
        }
        (None, Some(uid)) => {
            let (row, message) = mail::message(&app.state::<Storage>(), &uid)?;
            let (inside, app) = (message.clone(), app.clone());
            // Reads a picture only when the text names it.
            let find = move |id: &str| mail::picture(&app.state::<Storage>(), row, &inside, id);
            (message, Box::new(find))
        }
        _ => return Err(()),
    };
    if way.given_up() {
        return Err(());
    }
    let frames = app.state::<Frames>();
    frames.prepare(&message, look, pictures, way, find).ok_or(())
}

#[tauri::command]
pub fn hide_message(frames: State<Frames>, id: u64) {
    frames.hide(id);
}

#[tauri::command]
pub fn open_link(frames: State<Frames>, address: Url) {
    frames.open(&address);
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{prelude::BASE64_STANDARD, Engine};
    use sha2::{Digest, Sha256};
    use std::mem;
    use tauri::async_runtime::block_on;

    fn look() -> Look {
        Look {
            dark: true,
            accent: "#ffcc00".into(),
            scale: 1.25,
        }
    }

    fn show(frames: &Frames, raw: &str, pictures: bool) -> Shown {
        let gif = |id: &str| (id == "a@x").then(|| b"GIF89a\x01\0\x01\0\0\0\0;".to_vec());
        let message = parse(raw.as_bytes()).stored;
        let ready = frames.prepare(&message, &look(), pictures, &Way::default(), Box::new(gif));
        let (shown, message) = ready.unwrap();
        frames.keep(message);
        shown
    }

    fn html(body: &str) -> String {
        format!("Content-Type: text/html\r\n\r\n{body}")
    }

    fn page(frames: &Frames, shown: &Shown) -> String {
        String::from_utf8(frames.document(&format!("/{}", shown.id)).into_body()).unwrap()
    }

    #[test]
    fn the_policy_allows_only_our_script() {
        let hash = format!("sha256-{}", BASE64_STANDARD.encode(Sha256::digest(SCRIPT)));
        assert_eq!(SCRIPT_HASH, hash);
        let frames = Frames::new().unwrap();
        let shown = show(&frames, &html("<script>bad()</script>Hi"), true);
        let answer = frames.document(&format!("/{}", shown.id));
        let app = if tauri::is_dev() {
            "http://localhost:1430"
        } else {
            "http://tauri.localhost tauri://localhost"
        };
        let policy = answer.headers()["Content-Security-Policy"].to_str().unwrap();
        // All of it, so that nothing can be added or left out unnoticed. The app test cannot see it, because more than one thing stops
        // a message there.
        assert_eq!(policy, format!("default-src 'none'; img-src {PICTURES}; style-src 'unsafe-inline'; script-src '{hash}'; form-action 'none'; base-uri 'none'; webrtc 'block'; frame-ancestors {app}; sandbox allow-scripts allow-popups"));
        assert_eq!(answer.headers()["Cache-Control"], "no-store");
        assert!(!page(&frames, &shown).contains("bad()"));
    }

    #[test]
    fn a_message_is_gone_after_it_is_hidden() {
        let frames = Frames::new().unwrap();
        let shown = show(&frames, &html("<a href=https://example.com/a>x</a>"), true);
        let address: Url = "https://example.com/a".parse().unwrap();
        assert!(frames.link(&address).is_some());
        frames.hide(shown.id);
        assert!(frames.link(&address).is_none());
        for path in [
            format!("/{}", shown.id),
            "/".into(),
            "/x".into(),
            "/99".into(),
            "/../1".into(),
        ] {
            assert_eq!(frames.document(&path).status(), 404, "{path}");
        }
        for _ in 0..MOST + 5 {
            show(&frames, "x", true);
        }
        assert_eq!(frames.messages.lock().unwrap().messages.len(), MOST);
    }

    #[test]
    fn a_message_that_is_ready_too_late_is_not_kept() {
        let frames = Arc::new(Frames::new().unwrap());
        let other = frames.clone();
        let raw = html(&"<p>x</p>".repeat(100_000));
        let slow = thread::spawn(move || show(&other, &raw, true).id);
        while frames.messages.lock().unwrap().last == 0 {
            thread::yield_now();
        }
        frames.clear();
        let id = slow.join().unwrap();
        assert!(frames.find(&id.to_string()).is_none());
        let next = show(&frames, "x", true);
        assert!(frames.find(&next.id.to_string()).is_some());
    }

    #[test]
    fn a_message_scrolls_to_the_side_that_it_reads_to() {
        let frames = Frames::new().unwrap();
        for (body, dir) in [("<div dir=rtl>x</div>", " dir=\"rtl\""), ("x", "")] {
            let shown = show(&frames, &html(body), true);
            assert!(
                page(&frames, &shown).contains(&format!("<heron-box{dir} style=")),
                "{body}"
            );
        }
    }

    #[test]
    fn the_body_keeps_its_names_and_its_end_can_be_reached() {
        let frames = Frames::new().unwrap();
        let raw = html("<body class=dark id='a\"><script>' style='overflow:hidden!important'>Hi");
        let shown = show(&frames, &raw, true);
        let page = page(&frames, &shown);
        assert!(
            page.contains(&format!(
                "<body class=\"dark\" id=\"a&quot;>&lt;script>\" style=\"overflow:hidden!important;{GUARD}\">"
            )),
            "{page}"
        );
        assert!(page.contains(&format!(";{GUARD}\"><head>")), "{page}");
    }

    #[test]
    fn only_the_pictures_of_a_message_are_served() {
        let frames = Frames::new().unwrap();
        let raw = html("<img src=cid:a@x><img src=cid:gone><img src=http://127.0.0.1/a.png>");
        let shown = show(&frames, &raw, true);
        assert!(!shown.waiting);
        let get = |number: &str| block_on(frames.picture(&format!("/{}/{number}", shown.id)));
        assert_eq!(
            (get("0").status().as_u16(), &get("0").headers()["Content-Type"]),
            (200, &"image/gif".parse().unwrap())
        );
        for number in ["1", "2", "3", "-1", "", "0/0"] {
            assert_eq!(get(number).status(), 404, "{number}");
        }
        assert!(show(&frames, &raw, false).waiting);
    }

    #[test]
    fn a_message_that_takes_too_long_shows_without_its_design() {
        let frames = Frames::new().unwrap();
        let raw = html("<style>b{color:red}</style><b>Hi</b><img src=https://bad.example/a.png>");
        assert!(!show(&frames, &raw, true).simple);
        let message = parse(raw.as_bytes()).stored;
        let ready = frames.prepare(&message, &look(), true, &Way::simple(), Box::new(|_| None));
        let (shown, message) = ready.unwrap();
        assert!(shown.simple && frames.find(&shown.id.to_string()).is_none());
        frames.keep(message);
        let page = page(&frames, &shown);
        assert!(
            page.contains("Hi")
                && !page.contains("<b>Hi")
                && !page.contains("color:red}")
                && !page.contains("bad.example")
        );
    }

    #[test]
    fn only_a_picture_that_the_text_shows_is_left_out_of_the_files() {
        let frames = Frames::new().unwrap();
        let part = |id: &str| format!("--b\r\nContent-Type: image/gif\r\nContent-ID: <{id}>\r\n\r\nx\r\n");
        // The second is named, but its bytes are not a picture. The third is not named.
        let raw = format!(
            "Content-Type: multipart/related; boundary=b\r\n\r\n--b\r\n{}\r\n{}{}{}--b--\r\n",
            html("<img src=cid:a@x><img src=cid:b@x>"),
            part("a@x"),
            part("b@x"),
            part("c@x")
        );
        let first = mail::part_named(&parse(raw.as_bytes()).stored, "a@x").unwrap();
        assert_eq!(show(&frames, &raw, false).inside, [first]);
    }

    #[test]
    fn a_link_asks_when_its_text_names_another_site() {
        let opened = Arc::new(Mutex::new(vec![]));
        let log = opened.clone();
        let frames = Frames::with(Box::new(move |url| log.lock().unwrap().push(url.to_string()))).unwrap();
        let at = |address: &str| address.parse::<Url>().unwrap();
        let shown = show(
            &frames,
            &html("<a href=https://bad.example/>bank.example.net</a><a href=mailto:ana@example.com>Ana</a>"),
            true,
        );
        assert_eq!(shown.links.len(), 2);
        let question = |address: &str, names: Option<&str>| Question {
            address: at(address),
            names: names.map(str::to_string),
            unknown: false,
        };
        assert_eq!(
            frames.follow(&at("https://bad.example/")),
            Some(question("https://bad.example/", Some("bank.example.net")))
        );
        assert_eq!(
            frames.follow(&at("mailto:ana@example.com")),
            Some(question("mailto:ana@example.com", None))
        );
        // An address that no message holds never opens, and the person hears why.
        for other in ["https://bad.example/x", "file:///c:/windows", "http://mail.localhost/1"] {
            assert!(
                frames.link(&at(other)).is_none() && frames.follow(&at(other)).unwrap().unknown,
                "{other}"
            );
        }
        assert_eq!(opened.lock().unwrap()[..], [""; 0]);
        // After the answer. A mail address, and one that no message holds, never open.
        for address in [
            "https://bad.example/",
            "mailto:ana@example.com",
            "https://bad.example/x",
        ] {
            frames.open(&at(address));
        }
        assert_eq!(mem::take(&mut *opened.lock().unwrap()), ["https://bad.example/"]);
        // An ordinary link opens at once, and only once.
        let plain = show(&frames, &html("<a href=https://example.com/a>Read more</a>"), true);
        assert_eq!(frames.follow(&at("https://example.com/a")), None);
        assert_eq!(mem::take(&mut *opened.lock().unwrap()), ["https://example.com/a"]);
        frames.hide(plain.id);
        frames.open(&at("https://example.com/a"));
        assert_eq!(opened.lock().unwrap()[..], [""; 0]);
        // The same address without a misleading text, in another message.
        show(&frames, &html("<a href=https://bad.example/>Read more</a>"), true);
        assert!(frames.follow(&at("https://bad.example/")).unwrap().names.is_some());
    }

    #[test]
    fn a_misleading_link_asks_wherever_it_is_in_the_message() {
        let frames = Frames::new().unwrap();
        let all = "<a href=https://a.example/>Fine</a><a href=https://b.example/>x</a><a href=https://b.example/>bank.example.net</a>";
        show(&frames, &html(all), true);
        let names = |address: &str| frames.link(&address.parse().unwrap()).unwrap().names;
        assert_eq!(names("https://a.example/"), None);
        assert_eq!(names("https://b.example/").as_deref(), Some("bank.example.net"));
    }

    #[test]
    fn a_second_click_at_once_does_nothing() {
        let opened = Arc::new(Mutex::new(0));
        let count = opened.clone();
        let frames = Frames::with(Box::new(move |_| *count.lock().unwrap() += 1)).unwrap();
        show(&frames, &html("<a href=https://example.com/a>Read more</a>"), true);
        let address = "https://example.com/a".parse().unwrap();
        for _ in 0..50 {
            assert_eq!(frames.click(&address), None);
        }
        assert_eq!(*opened.lock().unwrap(), 1);
        // A click that did nothing does not make the next one wait longer.
        thread::sleep(BETWEEN_CLICKS / 2);
        frames.click(&address);
        thread::sleep(BETWEEN_CLICKS / 2);
        frames.click(&address);
        assert_eq!(*opened.lock().unwrap(), 2);
    }

    #[test]
    fn downloads_stop_when_a_message_goes() {
        let frames = Frames::new().unwrap();
        let picture = html("<img src=https://example.com/a.png>");
        let ways: [&dyn Fn(u64); 3] = [&|id| frames.hide(id), &|_| frames.clear(), &|_| {
            (0..MOST).for_each(|_| drop(show(&frames, "x", true)))
        }];
        for (number, way) in ways.iter().enumerate() {
            let shown = show(&frames, &picture, true);
            let message = frames.find(&shown.id.to_string()).unwrap();
            way(shown.id);
            assert!(frames.find(&shown.id.to_string()).is_none(), "{number}");
            let Picture::Remote(address) = &message.pictures[0] else {
                panic!("the picture is not from the web");
            };
            // It says so before it uses the network.
            let result = block_on(frames.web.fetch(address, &message.downloads));
            assert_eq!(result, Err(heron_net::Refused::Closed), "{number}");
        }
    }

    #[test]
    fn plain_text_follows_the_look_of_the_app_and_html_does_not() {
        let frames = Frames::new().unwrap();
        let plain = show(&frames, "Content-Type: text/plain\r\n\r\nHi", true);
        assert!(page(&frames, &plain).contains("<html data-theme=\"dark\" style=\"--accent:#ffcc00;--text-scale:1.25;"));
        let own = show(&frames, &html("<body style='color:red\"><script>'>Hi"), true);
        assert!(
            page(&frames, &own).contains(&format!("<html data-theme=\"light\" style=\";{GUARD}\">"))
                && page(&frames, &own).contains("<body style=\"color:red&quot;")
                && !page(&frames, &own).contains("\"><script>'")
        );
        assert!(plain.plain && !own.plain);
        let mut bad = look();
        bad.accent = "#fff\"><b".into();
        assert_eq!(own_look(&bad), None);
    }
}
