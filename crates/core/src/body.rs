//! Chooses which parts of a message are its text.

use crate::{
    clean::{shows_nothing, text_to_html},
    growth::Growth,
    message::{kind, text, Stored, Text},
};

/// The texts of a message as HTML that is not cleaned yet.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Body {
    pub texts: Vec<String>,
    /// It has no HTML of its own, so it can follow the look of the app.
    pub plain: bool,
}

pub fn body(message: &Stored) -> Body {
    let texts = if message.parts.is_empty() {
        vec![]
    } else {
        texts(message, 0, &mut Growth::default())
    };
    let plain = texts.iter().all(|part| matches!(part.text, Text::Plain(_)));
    let texts = texts.into_iter().map(|part| match part.text {
        Text::Html(html) => html,
        Text::Plain(text) => text_to_html(&text),
    });
    Body {
        texts: texts.collect(),
        plain,
    }
}

struct Part {
    text: Text,
    /// Nothing in it would show. It still counts when no other part has text, because this is not always known.
    empty: bool,
    /// Its tags show as they are, so any other form is better.
    enriched: bool,
}

/// The text in one part and in those inside it, in order.
fn texts(message: &Stored, place: usize, growth: &mut Growth) -> Vec<Part> {
    let part = &message.parts[place];
    let headers = if place == 0 { &message.headers } else { &part.headers };
    let kind = kind(headers);
    // A part comes after the one that holds it, so this always ends.
    let inside: Vec<usize> = (place + 1..message.parts.len())
        .filter(|&at| message.parts[at].parent == Some(place))
        .collect();
    if inside.is_empty() {
        // Versions for a watch, or for programs that run scripts in mail. The same text is there without them.
        let other_version = kind == "text/x-amp-html" || kind == "text/watch-html";
        return match &part.body {
            Some(body) if part.attachment.is_none() && !other_version => {
                let text = text(headers, body);
                let empty = match &text {
                    Text::Html(html) => shows_nothing(html, growth),
                    Text::Plain(text) => text.trim().is_empty(),
                };
                let enriched = kind == "text/enriched" || kind == "text/richtext";
                vec![Part { text, empty, enriched }]
            }
            _ => vec![],
        };
    }
    let each: Vec<Vec<Part>> = inside.into_iter().map(|at| texts(message, at, growth)).collect();
    let html = |parts: &[Part]| parts.iter().any(|part| matches!(part.text, Text::Html(_)));
    let shows = |parts: &[Part]| parts.iter().any(|part| !part.empty);
    let any = each.iter().any(|parts| shows(parts));
    let each = each
        .into_iter()
        .filter(|parts| if any { shows(parts) } else { html(parts) });
    if kind != "multipart/alternative" {
        return each.flatten().filter(|part| !any || !part.empty).collect();
    }
    // The same text in several ways, with the best one last.
    let rank = |parts: &[Part]| (html(parts), !parts.iter().any(|part| part.enriched));
    each.reduce(|best, next| if rank(&next) >= rank(&best) { next } else { best })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    fn shown(raw: &str) -> (String, bool) {
        let body = body(&parse(raw.as_bytes()).stored);
        (
            body.texts
                .join("<hr>")
                .replace("<div class=\"heron-text\">", "[")
                .replace("\n</div>", "]"),
            body.plain,
        )
    }

    fn parts(kind: &str, parts: &[&str]) -> String {
        // Another boundary for each level.
        let edge = format!("b{}", parts.concat().len());
        let parts: String = parts.iter().map(|part| format!("--{edge}\r\n{part}\r\n")).collect();
        format!("Content-Type: multipart/{kind}; boundary={edge}\r\n\r\n{parts}--{edge}--")
    }

    const PLAIN: &str = "Content-Type: text/plain\r\n\r\nplain";
    const HTML: &str = "Content-Type: text/html\r\n\r\n<p>html</p>";
    const PICTURE: &str = "Content-Type: image/png\r\nContent-ID: <a@x>\r\n\r\nx";

    const DOT: &str = "Content-Type: text/html\r\n\r\n<img src=//example.com/a width=1 height=\"1\"><img src=//example.com/b style='width: 1px; height:0'>";
    const HIDDEN: &str = "Content-Type: text/html\r\n\r\n<div style='display: none'>a<br><b>b</b></div><p hidden>c</p>";
    const VIDEO: &str =
        "Content-Type: text/html\r\n\r\n<video><source src=//example.com/a><img src=//example.com/b></video>";
    /// The browser ends the hidden box, so the heading shows.
    const OPEN: &str = "Content-Type: text/html\r\n\r\n<div style=\"display:none\"><p>Preview text</div><h1>News</h1>";
    /// A picture in the message itself.
    const BEHIND: &str = "Content-Type: text/html\r\n\r\n<table background=cid:a><tr><td></table>";
    const DRAWN: &str = "Content-Type: text/html\r\n\r\n<div class=\"a\"></div>";

    #[test]
    fn the_best_version_is_shown_once() {
        let amp = "Content-Type: text/x-amp-html\r\n\r\n<html amp>";
        let empty = "Content-Type: text/html\r\n\r\n<html><head><title>x</title><style>a{}</style></head><body><p>&nbsp;</p></body></html>";
        for (raw, html, plain) in [
            (PLAIN.to_string(), "[plain]", true),
            (HTML.to_string(), "<p>html</p>", false),
            (parts("alternative", &[PLAIN, HTML]), "<p>html</p>", false),
            (parts("alternative", &[HTML, PLAIN]), "<p>html</p>", false),
            (parts("alternative", &[PLAIN, amp, HTML]), "<p>html</p>", false),
            (parts("alternative", &[PLAIN, empty]), "[plain]", true),
            (
                parts(
                    "alternative",
                    &[PLAIN, "Content-Type: text/enriched\r\n\r\n<bold>x</bold>"],
                ),
                "[plain]",
                true,
            ),
            (
                parts("alternative", &[PLAIN, "Content-Type: text/plain\r\n\r\nmore"]),
                "[plain]",
                true,
            ),
            (
                parts("alternative", &[PLAIN, &parts("related", &[HTML, PICTURE])]),
                "<p>html</p>",
                false,
            ),
            (
                parts("related", &[&parts("alternative", &[PLAIN, HTML]), PICTURE]),
                "<p>html</p>",
                false,
            ),
            (parts("alternative", &[PLAIN, DOT]), "[plain]", true),
            (parts("alternative", &[PLAIN, HIDDEN]), "[plain]", true),
            // The picture is what shows where a video cannot play.
            (
                parts("alternative", &[PLAIN, VIDEO]),
                "<video><source src=//example.com/a><img src=//example.com/b></video>",
                false,
            ),
            (
                parts("alternative", &[PLAIN, OPEN]),
                "<div style=\"display:none\"><p>Preview text</div><h1>News</h1>",
                false,
            ),
            (
                parts("alternative", &[PLAIN, BEHIND]),
                "<table background=cid:a><tr><td></table>",
                false,
            ),
            // Nothing else has text, so it is shown, in case a style draws something.
            (DRAWN.to_string(), "<div class=\"a\"></div>", false),
            (parts("mixed", &[DRAWN, PICTURE]), "<div class=\"a\"></div>", false),
            (parts("mixed", &[DRAWN, PLAIN]), "[plain]", true),
            // Text around a picture, as phones send it, and a line that a mailing list adds.
            (parts("mixed", &[PLAIN, PICTURE, PLAIN]), "[plain]<hr>[plain]", true),
            (parts("mixed", &[HTML, PLAIN]), "<p>html</p><hr>[plain]", false),
            (
                parts(
                    "mixed",
                    &[
                        PLAIN,
                        "Content-Type: text/plain\r\nContent-Disposition: attachment\r\n\r\nfile",
                    ],
                ),
                "[plain]",
                true,
            ),
            ("Content-Type: application/pdf\r\n\r\nx".to_string(), "", true),
            (String::new(), "[]", true),
        ] {
            let (got, is_plain) = shown(&raw);
            assert_eq!(
                (got.replace("[</div>", "[]").as_str(), is_plain),
                (html, plain),
                "{raw}"
            );
        }
    }
}
