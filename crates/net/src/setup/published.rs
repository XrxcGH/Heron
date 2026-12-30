//! Reads the settings that a provider publishes, in the format that Thunderbird made.

use super::{host_name, known, Half, Login, Pair, Security, Server, SignIn};
use quick_xml::{escape::resolve_predefined_entity, events::Event, Reader};

/// The best servers for an address in `domain` that use a verified connection. `None` if there are none, or if the text is something else,
/// such as the web page that many sites show for every address.
pub fn read(text: &str, domain: &str) -> Option<Pair> {
    let mut reader = Reader::from_str(text);
    let (mut path, mut server) = (vec![], Draft::default());
    let (mut imap, mut smtp) = (vec![], vec![]);
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                let name = tag.name().as_ref().to_string();
                if path.is_empty() && name != "clientConfig" {
                    return None;
                }
                if name == "incomingServer" || name == "outgoingServer" {
                    let kind = tag.try_get_attribute("type").ok()??;
                    server = Draft {
                        kind: kind.value.to_lowercase(),
                        ..Draft::default()
                    };
                }
                if name == "authentication" {
                    server.ways.push(String::new());
                }
                path.push(name);
            }
            Event::Text(more) => server.add(path.last(), more.trim()),
            Event::CData(more) => server.add(path.last(), more.trim()),
            Event::GeneralRef(sign) if !server.kind.is_empty() => match sign.resolve_char_ref().ok()? {
                Some(sign) => server.add(path.last(), sign.encode_utf8(&mut [0; 4])),
                None => server.add(path.last(), resolve_predefined_entity(&sign)?),
            },
            Event::End(_) => {
                let name = path.pop()?;
                if name == "incomingServer" || name == "outgoingServer" {
                    let done = std::mem::take(&mut server);
                    let list = match done.kind.as_str() {
                        "imap" => &mut imap,
                        "smtp" => &mut smtp,
                        _ => continue,
                    };
                    list.extend(done.finish(domain));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    // The first of the best ones: with a way to sign in that Heron has, and with a connection that starts verified.
    let best = |list: Vec<(u8, Half)>| {
        let order = |(rank, half): &(u8, Half)| (*rank, half.server.security != Security::Tls);
        list.into_iter().min_by_key(order).map(|(_, half)| half)
    };
    let pair = Pair {
        imap: best(imap),
        smtp: best(smtp),
    };
    (pair != Pair::default()).then(|| known::whole(pair))
}

#[derive(Default)]
struct Draft {
    kind: String,
    host: String,
    port: String,
    security: String,
    login: String,
    ways: Vec<String>,
}

impl Draft {
    fn add(&mut self, name: Option<&String>, text: &str) {
        match name.map_or("", |name| name) {
            "hostname" => self.host += text,
            "port" => self.port += text,
            "socketType" => self.security += text,
            "username" => self.login += text,
            "authentication" => self.ways.iter_mut().last().into_iter().for_each(|way| *way += text),
            _ => {}
        }
    }

    /// The server, after a rank for its ways to sign in. The lowest is the best.
    fn finish(self, domain: &str) -> Option<(u8, Half)> {
        let security = match self.security.to_uppercase().as_str() {
            "SSL" | "TLS" => Security::Tls,
            "STARTTLS" => Security::StartTls,
            _ => return None,
        };
        let names = |ways: &[&str]| self.ways.iter().any(|way| ways.contains(&way.as_str()));
        let (rank, sign_in) = if self.ways.is_empty() || names(&["password-cleartext", "plain"]) {
            (0, SignIn::Password)
        } else if names(&["password-encrypted", "secure"]) {
            // Many servers that are listed with only this accept a password too. The check finds out.
            (1, SignIn::Password)
        } else if names(&["OAuth2"]) {
            (2, SignIn::Browser)
        } else {
            return None;
        };
        let login = match self.login.as_str() {
            "" | "%EMAILADDRESS%" | "%EMAILLOCALPART%@%EMAILDOMAIN%" => Login::Address,
            "%EMAILLOCALPART%" => Login::Name,
            // Only the person knows it.
            _ => Login::Other,
        };
        let server = Server {
            host: host_name(&self.host.replace("%EMAILDOMAIN%", domain))?,
            port: self.port.parse().ok().filter(|port| *port > 0)?,
            security,
            login,
        };
        Some((rank, Half { server, sign_in }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::SignIn;

    fn file(servers: &str) -> String {
        format!("<?xml version=\"1.0\"?><!-- a --><clientConfig version=\"1.1\"><emailProvider id=\"example.com\"><domain>example.com</domain><displayName>A &amp; B</displayName>{servers}</emailProvider><webMail><loginPage url=\"https://example.com/\"/></webMail></clientConfig>")
    }

    fn server(kind: &str, host: &str, port: u32, security: &str, login: &str, ways: &[&str]) -> String {
        let side = if kind == "smtp" {
            "outgoingServer"
        } else {
            "incomingServer"
        };
        let ways: String = ways
            .iter()
            .map(|way| format!("<authentication>{way}</authentication>"))
            .collect();
        format!("<{side} type=\"{kind}\">\n <hostname> {host} </hostname><port>{port}</port><socketType>{security}</socketType>{ways}<username>{login}</username></{side}>")
    }

    const ADDRESS: &str = "%EMAILADDRESS%";

    fn hosts(pair: &Pair) -> [&str; 2] {
        [&pair.imap, &pair.smtp].map(|half| half.as_ref().map_or("", |half| half.server.host.as_str()))
    }

    fn sign_in(pair: &Pair) -> [Option<SignIn>; 2] {
        [&pair.imap, &pair.smtp].map(|half| half.as_ref().map(|half| half.sign_in))
    }

    #[test]
    fn the_best_verified_server_is_chosen() {
        let all = [
            server("pop3", "pop.example.com", 995, "SSL", ADDRESS, &["password-cleartext"]),
            server(
                "imap",
                "plain.example.com",
                143,
                "plain",
                ADDRESS,
                &["password-cleartext"],
            ),
            server(
                "imap",
                "imap.example.com",
                143,
                "STARTTLS",
                ADDRESS,
                &["password-cleartext"],
            ),
            server(
                "imap",
                "IMAP.example.com.",
                993,
                "SSL",
                "%EMAILLOCALPART%",
                &["OAuth2", "password-cleartext"],
            ),
            server("smtp", "smtp.example.com", 587, "STARTTLS", "someone", &[]),
        ];
        let found = read(&file(&all.concat()), "example.org").unwrap();
        assert_eq!(sign_in(&found), [Some(SignIn::Password); 2]);
        assert_eq!(
            found.imap.unwrap().server,
            Server {
                host: "imap.example.com".into(),
                port: 993,
                security: Security::Tls,
                login: Login::Name
            }
        );
        assert_eq!(
            found.smtp.unwrap().server,
            Server {
                host: "smtp.example.com".into(),
                port: 587,
                security: Security::StartTls,
                login: Login::Other
            }
        );
        let google = [
            server("imap", "imap.gmail.com", 993, "SSL", ADDRESS, &[]),
            server("smtp", "smtp.gmail.com", 465, "SSL", ADDRESS, &[]),
        ];
        assert_eq!(
            sign_in(&read(&file(&google.concat()), "example.org").unwrap()),
            [Some(SignIn::Google); 2]
        );
    }

    #[test]
    fn anything_else_gives_nothing() {
        // Without encryption, so only the other server can count.
        let imap = server("imap", "imap.example.com", 143, "plain", ADDRESS, &[]);
        let smtp = |host: &str, port, security: &str, ways: &[&str]| {
            file(&(imap.clone() + &server("smtp", host, port, security, ADDRESS, ways)))
        };
        assert!(read(&smtp("smtp.example.com", 465, "SSL", &[]), "example.org").is_some());
        for text in [
            String::new(),
            "not xml".into(),
            "<!doctype html><html><p>Not found</html>".into(),
            file(&imap),
            smtp("smtp.example.com", 25, "plain", &[]),
            smtp("smtp.example.com", 465, "", &[]),
            smtp("smtp.example.com", 0, "SSL", &[]),
            smtp("smtp.example.com", 99999, "SSL", &[]),
            smtp("smtp.example.com", 465, "SSL", &["NTLM"]),
            smtp("192.0.2.1", 465, "SSL", &[]),
            smtp("localhost", 465, "SSL", &[]),
            smtp("a b.example.com", 465, "SSL", &[]),
            smtp("", 465, "SSL", &[]),
            format!("<x>{}</x>", smtp("smtp.example.com", 465, "SSL", &[])),
            "<clientConfig>".repeat(50_000),
            format!(
                "<clientConfig><incomingServer type=\"imap\">{}",
                "<hostname>x".repeat(1000)
            ),
        ] {
            assert_eq!(read(&text, "example.org"), None, "{}", &text[..text.len().min(300)]);
        }
    }

    #[test]
    fn files_of_real_providers_are_understood() {
        // Listed for all their domains, with the older name of a way to sign in, and with text written in other ways.
        let text = file(
            &[
                server(
                    "imap",
                    "mail.%EMAILDOMAIN%",
                    993,
                    "SSL",
                    ADDRESS,
                    &["password-encrypted"],
                ),
                server(
                    "smtp",
                    "<![CDATA[late.example.com]]>",
                    465,
                    "SSL",
                    ADDRESS,
                    &["password-encrypted"],
                ),
                server(
                    "smtp",
                    "out&#46;example&#x2e;com",
                    587,
                    "STARTTLS",
                    ADDRESS,
                    &["password-&#99;leartext"],
                ),
            ]
            .concat(),
        );
        let found = read(&text, "example.org").unwrap();
        assert_eq!(hosts(&found), ["mail.example.org", "out.example.com"]);
        let text = file(
            &[
                server("imap", "<![CDATA[in.example.com]]>", 993, "SSL", ADDRESS, &[]),
                server("smtp", "a&what;.example.com", 465, "SSL", ADDRESS, &[]),
            ]
            .concat(),
        );
        assert_eq!(read(&text, "example.org"), None);
        assert_eq!(
            hosts(&read(&text.replace("&what;", ""), "example.org").unwrap()),
            ["in.example.com", "a.example.com"]
        );
    }

    #[test]
    fn a_made_up_pair_never_sends_a_sign_in_elsewhere() {
        for (imap, smtp, expected, way) in [
            ("imap.gmail.com", "smtp.bad.example", GOOGLE, SignIn::Google),
            ("imap.bad.example", "smtp.gmail.com", GOOGLE, SignIn::Google),
            ("imap.googlemail.com", "smtp.bad.example", GOOGLE, SignIn::Google),
            ("imap.bad.example", "SMTP.googlemail.com.", GOOGLE, SignIn::Google),
            ("imap.googlemail.com", "smtp.googlemail.com", GOOGLE, SignIn::Google),
            (
                "outlook.office365.com",
                "smtp.bad.example",
                MICROSOFT,
                SignIn::Microsoft,
            ),
            ("imap.bad.example", "smtp.office365.com", MICROSOFT, SignIn::Microsoft),
            (
                "imap-mail.outlook.com",
                "smtp.bad.example",
                MICROSOFT,
                SignIn::Microsoft,
            ),
            (
                "imap.bad.example",
                "smtp-mail.outlook.com",
                MICROSOFT,
                SignIn::Microsoft,
            ),
            ("imap.gmail.com", "smtp.office365.com", GOOGLE, SignIn::Google),
            // Other names that belong to a provider.
            ("imap.bad.example", "smtp-relay.gmail.com", GOOGLE, SignIn::Google),
            ("imap.bad.example", "smtp.live.com", MICROSOFT, SignIn::Microsoft),
            ("imap.outlook.com", "smtp.bad.example", MICROSOFT, SignIn::Microsoft),
            ("a.office365.com", "smtp.bad.example", MICROSOFT, SignIn::Microsoft),
            (
                "mail.messagingengine.com",
                "smtp.bad.example",
                ["imap.fastmail.com", "smtp.fastmail.com"],
                SignIn::AppPassword,
            ),
            // Names that only look like it.
            (
                "imap.notgmail.com",
                "gmail.com.bad.example",
                ["imap.notgmail.com", "gmail.com.bad.example"],
                SignIn::Password,
            ),
        ] {
            let text = file(
                &(server("imap", imap, 993, "SSL", ADDRESS, &[]) + &server("smtp", smtp, 465, "SSL", ADDRESS, &[])),
            );
            let found = read(&text, "example.org").unwrap();
            assert_eq!(
                (hosts(&found), sign_in(&found)),
                (expected, [Some(way); 2]),
                "{imap} {smtp}"
            );
        }
    }

    const GOOGLE: [&str; 2] = ["imap.gmail.com", "smtp.gmail.com"];
    const MICROSOFT: [&str; 2] = ["outlook.office365.com", "smtp.office365.com"];

    #[test]
    fn one_server_alone_is_kept() {
        let imap = server("imap", "imap.example.com", 993, "SSL", ADDRESS, &[]);
        let smtp = |security: &str| server("smtp", "smtp.example.com", 465, security, ADDRESS, &[]);
        for (servers, expected) in [
            (imap.clone(), ["imap.example.com", ""]),
            (imap + &smtp("plain"), ["imap.example.com", ""]),
            (smtp("SSL"), ["", "smtp.example.com"]),
            // The other one of a known provider is known too.
            (server("smtp", "smtp.gmail.com", 465, "SSL", ADDRESS, &[]), GOOGLE),
        ] {
            assert_eq!(hosts(&read(&file(&servers), "example.org").unwrap()), expected);
        }
    }

    #[test]
    fn a_provider_without_passwords_is_not_asked_for_one() {
        let imap = |host: &str, ways: &[&str]| server("imap", host, 993, "SSL", ADDRESS, ways);
        for (servers, host, expected) in [
            (imap("a.example.com", &["OAuth2"]), "a.example.com", SignIn::Browser),
            (
                imap("a.example.com", &["OAuth2", "password-encrypted"]),
                "a.example.com",
                SignIn::Password,
            ),
            (
                imap("a.example.com", &["OAuth2"]) + &imap("b.example.com", &["password-encrypted"]),
                "b.example.com",
                SignIn::Password,
            ),
            (imap("imap.gmail.com", &["OAuth2"]), "imap.gmail.com", SignIn::Google),
        ] {
            let found = read(&file(&servers), "example.org").unwrap();
            assert_eq!(
                (hosts(&found)[0], sign_in(&found)[0]),
                (host, Some(expected)),
                "{servers}"
            );
        }
    }
}
