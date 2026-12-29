//! Reads the settings that a provider publishes, in the format that Thunderbird made.

use super::{host_name, known, Login, Security, Server, Servers};
use quick_xml::{events::Event, Reader};

/// The best servers that use a verified connection and a way to sign in that Heron has. `None` if there are none, or if the text is
/// something else, such as the web page that many sites show for every address.
pub fn read(text: &str) -> Option<Servers> {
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
                path.push(name);
            }
            Event::Text(more) if server.kind.is_empty() || path.len() < 2 => drop(more),
            Event::Text(more) => server.add(path.last()?, more.trim()),
            Event::End(_) => {
                let name = path.pop()?;
                if name == "incomingServer" || name == "outgoingServer" {
                    let done = std::mem::take(&mut server);
                    let list = match done.kind.as_str() {
                        "imap" => &mut imap,
                        "smtp" => &mut smtp,
                        _ => continue,
                    };
                    list.extend(done.finish());
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    // The first one that starts with a verified connection, or else the first one.
    let best = |mut list: Vec<Server>| {
        list.sort_by_key(|server| server.security != Security::Tls);
        list.into_iter().next()
    };
    let (imap, smtp) = (best(imap)?, best(smtp)?);
    let sign_in = known::sign_in(&imap.host);
    Some(Servers { imap, smtp, sign_in })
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
    fn add(&mut self, name: &str, text: &str) {
        match name {
            "hostname" => self.host += text,
            "port" => self.port += text,
            "socketType" => self.security += text,
            "username" => self.login += text,
            "authentication" => self.ways.push(text.to_string()),
            _ => {}
        }
    }

    fn finish(self) -> Option<Server> {
        let security = match self.security.to_uppercase().as_str() {
            "SSL" | "TLS" => Security::Tls,
            "STARTTLS" => Security::StartTls,
            _ => return None,
        };
        let usable = ["password-cleartext", "plain", "OAuth2"];
        if !self.ways.is_empty() && !self.ways.iter().any(|way| usable.contains(&way.as_str())) {
            return None;
        }
        let login = match self.login.as_str() {
            "" | "%EMAILADDRESS%" | "%EMAILLOCALPART%@%EMAILDOMAIN%" => Login::Address,
            "%EMAILLOCALPART%" => Login::Name,
            // Only the person knows it.
            _ => Login::Other,
        };
        Some(Server {
            host: host_name(&self.host)?,
            port: self.port.parse().ok().filter(|port| *port > 0)?,
            security,
            login,
        })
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
        let found = read(&file(&all.concat())).unwrap();
        assert_eq!(
            found.imap,
            Server {
                host: "imap.example.com".into(),
                port: 993,
                security: Security::Tls,
                login: Login::Name
            }
        );
        assert_eq!(
            found.smtp,
            Server {
                host: "smtp.example.com".into(),
                port: 587,
                security: Security::StartTls,
                login: Login::Other
            }
        );
        assert_eq!(found.sign_in, SignIn::Password);
        let google = [
            server("imap", "imap.gmail.com", 993, "SSL", ADDRESS, &[]),
            server("smtp", "smtp.gmail.com", 465, "SSL", ADDRESS, &[]),
        ];
        assert_eq!(read(&file(&google.concat())).unwrap().sign_in, SignIn::Google);
    }

    #[test]
    fn anything_else_gives_nothing() {
        let imap = server("imap", "imap.example.com", 993, "SSL", ADDRESS, &[]);
        let smtp = |host: &str, port, security: &str, ways: &[&str]| {
            file(&(imap.clone() + &server("smtp", host, port, security, ADDRESS, ways)))
        };
        assert!(read(&smtp("smtp.example.com", 465, "SSL", &[])).is_some());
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
            format!("<clientConfig><incomingServer>{}", "<hostname>x".repeat(1000)),
        ] {
            assert_eq!(read(&text), None, "{}", &text[..text.len().min(300)]);
        }
    }
}
