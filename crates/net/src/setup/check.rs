//! Signs in to both servers once, and changes nothing there.

use super::{Security, Server, Servers};
use crate::web;
use base64::{prelude::BASE64_STANDARD, Engine};
use rustls::pki_types::ServerName;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{client::TlsStream, TlsConnector};
use zeroize::Zeroizing;

const LONGEST: Duration = Duration::from_secs(30);
const LONGEST_LINE: u64 = 8 << 10;
const MOST_LINES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Reading,
    Sending,
}

/// Why a server did not accept the sign-in. These never hold what the server or the person wrote, because errors end up in logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CheckError {
    #[error("the server cannot be reached")]
    Unreachable,
    #[error("the certificate of the server is not valid for its name")]
    Certificate,
    #[error("the server offers no encryption")]
    NoEncryption,
    #[error("the server does not accept this name and password")]
    Refused,
    #[error("the server does not allow signing in with a password")]
    NoPasswords,
    #[error("the server is busy")]
    Busy,
    #[error("the server takes too long")]
    TooSlow,
    #[error("the name or the password holds a character that cannot be sent")]
    Characters,
    #[error("the server gave an answer that Heron does not understand")]
    Unexpected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Imap,
    Smtp,
}

/// Signs in with a password, and with the name that each server expects. The error says which of the two servers it is about.
pub async fn check(
    servers: &Servers,
    reading: &str,
    sending: &str,
    password: &Zeroizing<String>,
) -> Result<(), (Side, CheckError)> {
    let tls = TlsConnector::from(web::tls());
    let (reading, sending) = tokio::join!(
        one(&servers.imap, Kind::Imap, reading, password, &tls),
        one(&servers.smtp, Kind::Smtp, sending, password, &tls),
    );
    reading.map_err(|error| (Side::Reading, error))?;
    sending.map_err(|error| (Side::Sending, error))
}

async fn one(server: &Server, kind: Kind, name: &str, password: &str, tls: &TlsConnector) -> Result<(), CheckError> {
    if name.is_empty() || [name, password].iter().any(|text| text.contains(['\0', '\r', '\n'])) {
        return Err(CheckError::Characters);
    }
    let work = async {
        let mut wire = connect_with(server, kind, tls).await?;
        match kind {
            Kind::Imap => imap_sign_in(&mut wire, name, password).await,
            Kind::Smtp => smtp_sign_in(&mut wire, name, password).await,
        }
    };
    timeout(LONGEST, work).await.map_err(|_| CheckError::TooSlow)?
}

pub(super) type Secure = Wire<TlsStream<TcpStream>>;

/// Connects with a verified certificate. No name and no password was sent when this returns.
pub(super) async fn connect(server: &Server, kind: Kind) -> Result<Secure, CheckError> {
    connect_with(server, kind, &TlsConnector::from(web::tls())).await
}

async fn connect_with(server: &Server, kind: Kind, tls: &TlsConnector) -> Result<Secure, CheckError> {
    let stream = TcpStream::connect((server.host.as_str(), server.port))
        .await
        .map_err(|_| CheckError::Unreachable)?;
    let name = ServerName::try_from(server.host.clone()).map_err(|_| CheckError::Certificate)?;
    if server.security == Security::Tls {
        let mut wire = Wire::new(tls.connect(name, stream).await.map_err(why)?);
        wire.greeting(kind).await?;
        return Ok(wire);
    }
    let mut wire = Wire::new(stream);
    wire.greeting(kind).await?;
    match kind {
        Kind::Imap => {
            let (answer, _) = wire.imap("STARTTLS").await?;
            if answer != Status::Ok {
                return Err(CheckError::NoEncryption);
            }
        }
        Kind::Smtp => {
            if !wire
                .hello()
                .await?
                .iter()
                .any(|line| line.eq_ignore_ascii_case("STARTTLS"))
            {
                return Err(CheckError::NoEncryption);
            }
            if wire.smtp("STARTTLS").await?.0 != 220 {
                return Err(CheckError::NoEncryption);
            }
        }
    }
    // What came before the encryption could be from someone in between, who wants it to count as part of the encrypted answers.
    if !wire.0.buffer().is_empty() {
        return Err(CheckError::Unexpected);
    }
    Ok(Wire::new(tls.connect(name, wire.0.into_inner()).await.map_err(why)?))
}

fn why(error: io::Error) -> CheckError {
    let tls = error
        .get_ref()
        .and_then(|inside| inside.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(_)) => CheckError::Certificate,
        // Such as a server that talks without encryption on this port.
        Some(_) => CheckError::NoEncryption,
        None => CheckError::Unreachable,
    }
}

async fn imap_sign_in(wire: &mut Secure, name: &str, password: &str) -> Result<(), CheckError> {
    let (_, lines) = wire.imap("CAPABILITY").await?;
    let offered = |what: &str| {
        lines
            .iter()
            .flat_map(|line| line.split_whitespace())
            .any(|word| word.eq_ignore_ascii_case(what))
    };
    let (status, lines) = if offered("AUTH=PLAIN") {
        wire.send("a AUTHENTICATE PLAIN").await?;
        match wire.line().await? {
            line if line.starts_with('+') => {
                wire.send(&plain(name, password)).await?;
                wire.imap_answer().await?
            }
            _ => return Err(CheckError::NoPasswords),
        }
    } else if offered("LOGINDISABLED") {
        return Err(CheckError::NoPasswords);
    } else if name.is_ascii() && password.is_ascii() {
        let quoted = |text: &str| Zeroizing::new(text.replace('\\', "\\\\").replace('"', "\\\""));
        let command = format!("LOGIN \"{}\" \"{}\"", *quoted(name), *quoted(password));
        wire.imap(&Zeroizing::new(command)).await?
    } else {
        return Err(CheckError::Characters);
    };
    let last = lines.last().map(|line| line.to_uppercase()).unwrap_or_default();
    match status {
        Status::Ok => {
            let _ = wire.send("a LOGOUT").await;
            Ok(())
        }
        Status::No
            if ["[UNAVAILABLE]", "[INUSE]", "[LIMIT]"]
                .iter()
                .any(|code| last.contains(code)) =>
        {
            Err(CheckError::Busy)
        }
        Status::No => Err(CheckError::Refused),
        Status::Bad => Err(CheckError::Unexpected),
    }
}

async fn smtp_sign_in(wire: &mut Secure, name: &str, password: &str) -> Result<(), CheckError> {
    let offered = wire.hello().await?;
    let ways = offered
        .iter()
        .map(|line| line.to_uppercase())
        .find(|line| line.starts_with("AUTH ") || line.starts_with("AUTH="))
        .unwrap_or_default();
    let has = |way: &str| ways.split([' ', '=']).any(|word| word == way);
    let code = if has("PLAIN") {
        let command = Zeroizing::new(format!("AUTH PLAIN {}", *plain(name, password)));
        wire.smtp(&command).await?.0
    } else if has("LOGIN") {
        let mut code = wire.smtp("AUTH LOGIN").await?.0;
        for text in [name, password] {
            if code == 334 {
                code = wire.smtp(&Zeroizing::new(BASE64_STANDARD.encode(text))).await?.0;
            }
        }
        code
    } else {
        return Err(CheckError::NoPasswords);
    };
    let _ = wire.send("QUIT").await;
    match code {
        235 => Ok(()),
        400..=499 => Err(CheckError::Busy),
        500..=599 => Err(CheckError::Refused),
        _ => Err(CheckError::Unexpected),
    }
}

fn plain(name: &str, password: &str) -> Zeroizing<String> {
    let all = Zeroizing::new(format!("\0{name}\0{password}"));
    Zeroizing::new(BASE64_STANDARD.encode(all.as_bytes()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Ok,
    No,
    Bad,
}

/// A connection that talks in lines.
pub(super) struct Wire<S>(BufReader<S>);

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    fn new(stream: S) -> Self {
        Wire(BufReader::new(stream))
    }

    async fn send(&mut self, line: &str) -> Result<(), CheckError> {
        let all = Zeroizing::new(format!("{line}\r\n"));
        self.0
            .write_all(all.as_bytes())
            .await
            .map_err(|_| CheckError::Unreachable)?;
        self.0.flush().await.map_err(|_| CheckError::Unreachable)
    }

    async fn line(&mut self) -> Result<String, CheckError> {
        let mut bytes = vec![];
        let mut limited = (&mut self.0).take(LONGEST_LINE);
        limited.read_until(b'\n', &mut bytes).await.map_err(why)?;
        match bytes.last() {
            Some(b'\n') => Ok(String::from_utf8_lossy(&bytes).trim_end().to_string()),
            None => Err(CheckError::Unreachable),
            Some(_) => Err(CheckError::Unexpected),
        }
    }

    async fn greeting(&mut self, kind: Kind) -> Result<(), CheckError> {
        match kind {
            Kind::Imap => {
                let line = self.line().await?.to_uppercase();
                match line.starts_with("* OK") {
                    true => Ok(()),
                    false if line.starts_with("* BYE") => Err(CheckError::Busy),
                    false => Err(CheckError::Unexpected),
                }
            }
            Kind::Smtp => match self.smtp_answer().await?.0 {
                220 => Ok(()),
                400..=499 => Err(CheckError::Busy),
                _ => Err(CheckError::Unexpected),
            },
        }
    }

    async fn imap(&mut self, command: &str) -> Result<(Status, Vec<String>), CheckError> {
        self.send(&Zeroizing::new(format!("a {command}"))).await?;
        self.imap_answer().await
    }

    /// The status of a command, and every line up to it.
    async fn imap_answer(&mut self) -> Result<(Status, Vec<String>), CheckError> {
        let mut lines = vec![];
        while lines.len() < MOST_LINES {
            let line = self.line().await?;
            let status = line
                .strip_prefix("a ")
                .map(|rest| rest.split(' ').next().unwrap_or("").to_uppercase());
            lines.push(line);
            let status = match status.as_deref() {
                None => continue,
                Some("OK") => Status::Ok,
                Some("NO") => Status::No,
                Some("BAD") => Status::Bad,
                Some(_) => return Err(CheckError::Unexpected),
            };
            return Ok((status, lines));
        }
        Err(CheckError::Unexpected)
    }

    async fn smtp(&mut self, command: &str) -> Result<(u16, Vec<String>), CheckError> {
        self.send(command).await?;
        self.smtp_answer().await
    }

    /// The code of an answer, and the text of its lines.
    async fn smtp_answer(&mut self) -> Result<(u16, Vec<String>), CheckError> {
        let mut lines = vec![];
        while lines.len() < MOST_LINES {
            let line = self.line().await?;
            let code = line
                .get(..3)
                .and_then(|code| code.parse().ok())
                .ok_or(CheckError::Unexpected)?;
            lines.push(line.get(4..).unwrap_or("").to_string());
            if line.as_bytes().get(3) != Some(&b'-') {
                return Ok((code, lines));
            }
        }
        Err(CheckError::Unexpected)
    }

    /// What an SMTP server offers. The name says nothing about this computer.
    async fn hello(&mut self) -> Result<Vec<String>, CheckError> {
        let (code, lines) = self.smtp("EHLO [127.0.0.1]").await?;
        (code == 250).then_some(lines).ok_or(CheckError::Unexpected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::Login;
    use rustls::{pki_types::CertificateDer, ClientConfig, RootCertStore, ServerConfig};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    /// A certificate for `name`, and a client that trusts it.
    fn certificate(name: &str) -> (TlsAcceptor, TlsConnector) {
        let made = rcgen::generate_simple_self_signed(vec![name.to_string()]).unwrap();
        let der: CertificateDer = made.cert.der().clone();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let server = ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], made.signing_key.serialize_der().try_into().unwrap())
            .unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(der).unwrap();
        let client = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        (Arc::new(server).into(), Arc::new(client).into())
    }

    /// What a made-up server says first, and to each line that starts with some text.
    type Script = (&'static str, &'static [(&'static str, &'static str)]);
    type Log = Arc<Mutex<Vec<String>>>;

    async fn talk<S: AsyncRead + AsyncWrite + Unpin>(stream: S, script: Script, mark: &str, log: &Log) -> Option<S> {
        let mut wire = Wire::new(stream);
        wire.0.write_all(script.0.as_bytes()).await.ok()?;
        wire.0.flush().await.ok()?;
        while let Ok(line) = wire.line().await {
            log.lock().unwrap().push(format!("{mark} {line}"));
            let Some((_, answer)) = script.1.iter().find(|(start, _)| line.starts_with(start)) else {
                break;
            };
            wire.0.write_all(answer.as_bytes()).await.ok()?;
            wire.0.flush().await.ok()?;
            if line.ends_with("STARTTLS") {
                return Some(wire.0.into_inner());
            }
        }
        None
    }

    /// Starts a server, signs in once, and gives the result and every line that the server got.
    async fn sign_in(
        kind: Kind,
        open: Option<Script>,
        secure: Script,
        name: &str,
        password: &str,
    ) -> (Result<(), CheckError>, Vec<String>) {
        sign_in_to("localhost", kind, open, secure, name, password).await
    }

    async fn sign_in_to(
        certified: &str,
        kind: Kind,
        open: Option<Script>,
        secure: Script,
        name: &str,
        password: &str,
    ) -> (Result<(), CheckError>, Vec<String>) {
        let (acceptor, connector) = certificate(certified);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Log::default();
        let heard = log.clone();
        let served = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            if let Some(open) = open {
                stream = talk(stream, open, "open", &heard).await?;
            }
            talk(acceptor.accept(stream).await.ok()?, secure, "secure", &heard)
                .await
                .map(drop)
        });
        let server = Server {
            host: "localhost".into(),
            port,
            security: if open.is_some() {
                Security::StartTls
            } else {
                Security::Tls
            },
            login: Login::Address,
        };
        let result = one(&server, kind, name, password, &connector).await;
        let _ = timeout(Duration::from_secs(5), served).await;
        let lines = log.lock().unwrap().clone();
        (result, lines)
    }

    const NAME: &str = "ana@example.com";
    /// `\0ana@example.com\0p "\\x`
    const PLAIN: &str = "AGFuYUBleGFtcGxlLmNvbQBwICJceA==";
    const IMAP: Script = (
        "* OK ready\r\n",
        &[
            ("a CAPABILITY", "* CAPABILITY IMAP4rev1 AUTH=PLAIN\r\na OK done\r\n"),
            ("a AUTHENTICATE", "+ \r\n"),
            ("AGFu", "* CAPABILITY IMAP4rev1\r\na OK [CAPABILITY] in\r\n"),
        ],
    );
    const SMTP: Script = (
        "220-mail.example.com\r\n220 ready\r\n",
        &[
            (
                "EHLO",
                "250-mail.example.com\r\n250-SIZE 100\r\n250 AUTH LOGIN PLAIN\r\n",
            ),
            ("AUTH PLAIN AGFu", "235 in\r\n"),
        ],
    );

    #[tokio::test]
    async fn a_sign_in_works_and_changes_nothing() {
        let (result, lines) = sign_in(Kind::Imap, None, IMAP, NAME, "p \"\\x").await;
        assert_eq!(result, Ok(()));
        assert_eq!(
            lines,
            [
                "secure a CAPABILITY",
                "secure a AUTHENTICATE PLAIN",
                &format!("secure {PLAIN}"),
                "secure a LOGOUT"
            ]
        );
        let (result, lines) = sign_in(Kind::Smtp, None, SMTP, NAME, "p \"\\x").await;
        assert_eq!(result, Ok(()));
        assert_eq!(
            lines,
            [
                "secure EHLO [127.0.0.1]",
                &format!("secure AUTH PLAIN {PLAIN}"),
                "secure QUIT"
            ]
        );
        // Older ways, for servers that have only those.
        let old: Script = (
            "* OK\r\n",
            &[
                ("a CAPABILITY", "* CAPABILITY IMAP4rev1\r\na OK\r\n"),
                ("a LOGIN \"ana@example.com\" \"p \\\"\\\\x\"", "a OK\r\n"),
            ],
        );
        assert_eq!(sign_in(Kind::Imap, None, old, NAME, "p \"\\x").await.0, Ok(()));
        let old: Script = (
            "220 a\r\n",
            &[
                ("EHLO", "250 AUTH=LOGIN\r\n"),
                ("AUTH LOGIN", "334 VXNlcm5hbWU6\r\n"),
                ("YW5hQGV4YW1wbGUuY29t", "334 UGFzc3dvcmQ6\r\n"),
                ("eA==", "235 in\r\n"),
            ],
        );
        assert_eq!(sign_in(Kind::Smtp, None, old, NAME, "x").await.0, Ok(()));
    }

    #[tokio::test]
    async fn nothing_secret_is_sent_before_the_connection_is_verified() {
        let imap: Script = ("* OK ready\r\n", &[("a STARTTLS", "a OK go\r\n")]);
        // Without a greeting: the server said it before the encryption.
        let after: Script = ("", IMAP.1);
        let (result, lines) = sign_in(Kind::Imap, Some(imap), after, NAME, "x").await;
        assert_eq!(
            (result, &lines[..2]),
            (
                Ok(()),
                &["open a STARTTLS".to_string(), "secure a CAPABILITY".to_string()][..]
            )
        );
        let smtp: Script = (
            "220 ready\r\n",
            &[("EHLO", "250-a\r\n250 STARTTLS\r\n"), ("STARTTLS", "220 go\r\n")],
        );
        let (result, lines) = sign_in(Kind::Smtp, Some(smtp), ("", SMTP.1), NAME, "x").await;
        assert_eq!(
            (result, &lines[..3]),
            (
                Ok(()),
                &["open EHLO [127.0.0.1]", "open STARTTLS", "secure EHLO [127.0.0.1]"].map(String::from)[..]
            )
        );

        // Someone in between removes the offer, refuses it, or adds answers that should count as encrypted.
        for (kind, open, expected) in [
            (
                Kind::Smtp,
                ("220 ready\r\n", &[("EHLO", "250 AUTH PLAIN\r\n")][..]),
                CheckError::NoEncryption,
            ),
            (
                Kind::Smtp,
                (
                    "220 ready\r\n",
                    &[("EHLO", "250 STARTTLS\r\n"), ("STARTTLS", "454 no\r\n")][..],
                ),
                CheckError::NoEncryption,
            ),
            (
                Kind::Imap,
                ("* OK\r\n", &[("a STARTTLS", "a BAD no\r\n")][..]),
                CheckError::NoEncryption,
            ),
            (
                Kind::Imap,
                (
                    "* OK\r\n",
                    &[("a STARTTLS", "a OK go\r\n* CAPABILITY LOGINDISABLED\r\n")][..],
                ),
                CheckError::Unexpected,
            ),
            (Kind::Imap, ("* PREAUTH in\r\n", &[][..]), CheckError::Unexpected),
        ] {
            let (result, lines) = sign_in(kind, Some(open), IMAP, NAME, "secret").await;
            assert_eq!(result, Err(expected), "{open:?}");
            assert!(
                lines
                    .iter()
                    .all(|line| !line.contains("AUTH") && !line.contains("LOGIN") && !line.contains("ana")),
                "{lines:?}"
            );
        }
        // A certificate for another name.
        for (kind, open) in [(Kind::Imap, Some(imap)), (Kind::Imap, None), (Kind::Smtp, None)] {
            let (result, lines) = sign_in_to("mail.example.net", kind, open, IMAP, NAME, "secret").await;
            assert_eq!(result, Err(CheckError::Certificate));
            assert!(!lines.iter().any(|line| line.starts_with("secure")), "{lines:?}");
        }
    }

    #[tokio::test]
    async fn each_refusal_has_its_reason() {
        let imap = |answer: &'static str| -> &'static [(&'static str, &'static str)] {
            Box::leak(Box::new([
                ("a CAPABILITY", "* CAPABILITY AUTH=PLAIN\r\na OK\r\n"),
                ("a AUTH", "+\r\n"),
                ("AGFu", answer),
            ]))
        };
        for (answer, expected) in [
            ("a NO [AUTHENTICATIONFAILED] no\r\n", CheckError::Refused),
            ("a NO [UNAVAILABLE] later\r\n", CheckError::Busy),
            ("a BAD what\r\n", CheckError::Unexpected),
            ("a WHAT\r\n", CheckError::Unexpected),
        ] {
            assert_eq!(
                sign_in(Kind::Imap, None, ("* OK\r\n", imap(answer)), NAME, "x").await.0,
                Err(expected),
                "{answer}"
            );
        }
        let off: Script = (
            "* OK\r\n",
            &[("a CAPABILITY", "* CAPABILITY IMAP4rev1 LOGINDISABLED\r\na OK\r\n")],
        );
        assert_eq!(
            sign_in(Kind::Imap, None, off, NAME, "x").await.0,
            Err(CheckError::NoPasswords)
        );
        assert_eq!(
            sign_in(Kind::Imap, None, ("* BYE full\r\n", &[]), NAME, "x").await.0,
            Err(CheckError::Busy)
        );
        for (answers, expected) in [
            (
                &[("EHLO", "250 AUTH PLAIN\r\n"), ("AUTH", "535 no\r\n")][..],
                CheckError::Refused,
            ),
            (
                &[("EHLO", "250 AUTH PLAIN\r\n"), ("AUTH", "454 later\r\n")][..],
                CheckError::Busy,
            ),
            (&[("EHLO", "250 AUTH XOAUTH2\r\n")][..], CheckError::NoPasswords),
            (&[("EHLO", "what\r\n")][..], CheckError::Unexpected),
        ] {
            assert_eq!(
                sign_in(Kind::Smtp, None, ("220 a\r\n", answers), NAME, "x").await.0,
                Err(expected),
                "{answers:?}"
            );
        }
        // A name or password that could add a command of its own.
        for (name, password) in [("a\r\na DELETE", "x"), ("a", "x\ny"), ("a", "x\0"), ("", "x")] {
            let server = Server {
                host: "localhost".into(),
                port: 1,
                security: Security::Tls,
                login: Login::Other,
            };
            let result = one(&server, Kind::Imap, name, password, &certificate("localhost").1).await;
            assert_eq!(result, Err(CheckError::Characters));
        }
    }

    #[tokio::test]
    async fn a_hostile_server_cannot_fill_the_memory_and_plain_text_is_noticed() {
        let long: &'static str = Box::leak(format!("* {}", "x".repeat(100_000)).into_boxed_str());
        assert_eq!(
            sign_in(Kind::Imap, None, (long, &[]), NAME, "x").await.0,
            Err(CheckError::Unexpected)
        );
        let many: &'static str = Box::leak("* a\r\n".repeat(10_000).into_boxed_str());
        let answers: &'static [_] = Box::leak(Box::new([("a CAPABILITY", many)]));
        assert_eq!(
            sign_in(Kind::Imap, None, ("* OK\r\n", answers), NAME, "x").await.0,
            Err(CheckError::Unexpected)
        );
        // A server that does not encrypt, on a port that should.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.write_all(b"* OK ready\r\n").await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let server = Server {
            host: "localhost".into(),
            port,
            security: Security::Tls,
            login: Login::Address,
        };
        assert_eq!(
            one(&server, Kind::Imap, NAME, "x", &certificate("localhost").1).await,
            Err(CheckError::NoEncryption)
        );
    }
}
