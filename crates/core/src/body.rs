//! Chooses which parts of a message are its text.

use crate::{
    clean::{shows_nothing, text_to_html},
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
        texts(message, 0)
    };
    let plain = texts.iter().all(|text| matches!(text, Text::Plain(_)));
    let texts = texts.into_iter().map(|text| match text {
        Text::Html(html) => html,
        Text::Plain(text) => text_to_html(&text),
    });
    Body {
        texts: texts.collect(),
        plain,
    }
}

/// The text in one part and in those inside it, in order.
fn texts(message: &Stored, place: usize) -> Vec<Text> {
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
            Some(body) if part.attachment.is_none() && !other_version => match text(headers, body) {
                Text::Html(html) if shows_nothing(&html) => vec![],
                text => vec![text],
            },
            _ => vec![],
        };
    }
    let mut each = inside
        .into_iter()
        .map(|at| texts(message, at))
        .filter(|texts| !texts.iter().all(is_empty));
    if kind != "multipart/alternative" {
        return each.flatten().filter(|text| !is_empty(text)).collect();
    }
    // The same text in several ways, with the best one last.
    let first = each.next().unwrap_or_default();
    each.fold(first, |best, next| {
        let html = |texts: &[Text]| texts.iter().any(|text| matches!(text, Text::Html(_)));
        if html(&best) && !html(&next) {
            best
        } else {
            next
        }
    })
}

fn is_empty(text: &Text) -> bool {
    let (Text::Html(text) | Text::Plain(text)) = text;
    text.trim().is_empty()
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
                parts("alternative", &[PLAIN, &parts("related", &[HTML, PICTURE])]),
                "<p>html</p>",
                false,
            ),
            (
                parts("related", &[&parts("alternative", &[PLAIN, HTML]), PICTURE]),
                "<p>html</p>",
                false,
            ),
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
