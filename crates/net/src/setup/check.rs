//! Signs in to both servers once, and changes nothing there.

use super::{Security, Server, Servers};
use crate::web;
use base64::{prelude::BASE64_STANDARD, Engine};
use rustls::{pki_types::ServerName, AlertDescription};
use serde::Serialize;
use std::{future::Future, io, pin::pin, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    select,
    time::{timeout, timeout_at, Instant},
};
use tokio_rustls::{client::TlsStream, TlsConnector};
use zeroize::Zeroizing;

const LONGEST: Duration = Duration::from_secs(30);
/// For an address of a server that has more of them, so that one that says nothing does not use up the whole time.
const LONGEST_ADDRESS: Duration = Duration::from_secs(3);
/// For the answer that can follow when a server says that it leaves.
const LONGEST_BYE: Duration = Duration::from_secs(2);
const LONGEST_LINE: u64 = 8 << 10;
const MOST_LINES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Reading,
    Sending,
}

/// Why a server did not accept the sign-in. These never hold what the server or the person wrote, because errors end up in logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckError {
    #[error("the server cannot be reached")]
    Unreachable,
    #[error("the certificate of the server is not valid for its name")]
    Certificate,
    #[error("the server offers no encryption")]
    NoEncryption,
    #[error("the server offers only encryption that is too old to be safe")]
    OldEncryption,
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
pub(crate) enum Kind {
    Imap,
    Smtp,
}

/// Signs in with a password, and with the name that each server expects. The error says which of the two servers it is
/// about, and it is the one for reading when both fail.
pub async fn check(
    servers: &Servers,
    reading: &str,
    sending: &str,
    password: &Zeroizing<String>,
) -> Result<(), (Side, CheckError)> {
    check_with(servers, reading, sending, password, &TlsConnector::from(web::tls())).await
}

async fn check_with(
    servers: &Servers,
    reading: &str,
    sending: &str,
    password: &str,
    tls: &TlsConnector,
) -> Result<(), (Side, CheckError)> {
    let mut reading = pin!(one(&servers.imap, Kind::Imap, reading, password, tls));
    let mut sending = pin!(one(&servers.smtp, Kind::Smtp, sending, password, tls));
    // A refusal for reading is told at once. One for sending waits for reading, so that the same side is named each time.
    select! {
        read = &mut reading => {
            read.map_err(|error| (Side::Reading, error))?;
            sending.await.map_err(|error| (Side::Sending, error))
        }
        sent = &mut sending => {
            reading.await.map_err(|error| (Side::Reading, error))?;
            sent.map_err(|error| (Side::Sending, error))
        }
    }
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

pub(crate) type Secure = Wire<TlsStream<TcpStream>>;

/// Connects with a verified certificate. No name and no password was sent when this returns.
pub(super) async fn connect(server: &Server, kind: Kind) -> Result<Secure, CheckError> {
    connect_with(server, kind, &TlsConnector::from(web::tls())).await
}

pub(crate) async fn connect_with(server: &Server, kind: Kind, tls: &TlsConnector) -> Result<Secure, CheckError> {
    let addresses = tokio::net::lookup_host((server.host.as_str(), server.port))
        .await
        .map_err(|_| CheckError::Unreachable)?;
    let stream = reach(addresses, TcpStream::connect)
        .await
        .ok_or(CheckError::Unreachable)?;
    let name = ServerName::try_from(server.host.clone()).map_err(|_| CheckError::Certificate)?;
    if server.security == Security::Tls {
        let mut wire = Wire::new(tls.connect(name, stream).await.map_err(why)?);
        wire.greeting(kind).await?;
        return Ok(wire);
    }
    let mut wire = Wire::new(stream);
    wire.greeting(kind).await?;
    match kind {
        Kind::Imap => match wire.imap("STARTTLS").await? {
            (Status::Ok, _) => {}
            (_, lines) if busy(&lines) => return Err(CheckError::Busy),
            _ => return Err(CheckError::NoEncryption),
        },
        Kind::Smtp => {
            if !wire
                .hello()
                .await?
                .iter()
                .any(|line| line.eq_ignore_ascii_case("STARTTLS"))
            {
                return Err(CheckError::NoEncryption);
            }
            match wire.smtp("STARTTLS").await?.0 {
                220 => {}
                400..=499 => return Err(CheckError::Busy),
                _ => return Err(CheckError::NoEncryption),
            }
        }
    }
    // What came before the encryption could be from someone in between, who wants it to count as part of the encrypted answers.
    if !wire.0.buffer().is_empty() {
        return Err(CheckError::Unexpected);
    }
    Ok(Wire::new(tls.connect(name, wire.0.into_inner()).await.map_err(why)?))
}

/// A connection to the first address that answers.
async fn reach<A, T, F: Future<Output = io::Result<T>>>(
    addresses: impl IntoIterator<Item = A>,
    connect: impl Fn(A) -> F,
) -> Option<T> {
    let mut addresses = addresses.into_iter().peekable();
    while let Some(address) = addresses.next() {
        let longest = if addresses.peek().is_some() {
            LONGEST_ADDRESS
        } else {
            LONGEST
        };
        if let Ok(Ok(stream)) = timeout(longest, connect(address)).await {
            return Some(stream);
        }
    }
    None
}

fn why(error: io::Error) -> CheckError {
    let tls = error
        .get_ref()
        .and_then(|inside| inside.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(_)) => CheckError::Certificate,
        Some(
            rustls::Error::PeerIncompatible(_)
            | rustls::Error::AlertReceived(AlertDescription::ProtocolVersion | AlertDescription::HandshakeFailure),
        ) => CheckError::OldEncryption,
        // Such as a server that talks without encryption on this port.
        Some(rustls::Error::InvalidMessage(_)) => CheckError::NoEncryption,
        Some(_) => CheckError::Unexpected,
        None => CheckError::Unreachable,
    }
}

async fn imap_sign_in(wire: &mut Secure, name: &str, password: &str) -> Result<(), CheckError> {
    let (status, lines) = imap_password(wire, name, password).await?;
    match status {
        Status::Ok => {
            let _ = wire.send("a LOGOUT").await;
            Ok(())
        }
        Status::No if busy(&lines) => Err(CheckError::Busy),
        Status::No => Err(CheckError::Refused),
        Status::GoOn | Status::Bad => Err(CheckError::Unexpected),
    }
}

/// Sends the password, and gives the answer of the server to it.
pub(crate) async fn imap_password(
    wire: &mut Secure,
    name: &str,
    password: &str,
) -> Result<(Status, Vec<String>), CheckError> {
    let (_, lines) = wire.imap("CAPABILITY").await?;
    let offered = |what: &str| {
        lines
            .iter()
            .flat_map(|line| line.split_whitespace())
            .any(|word| word.eq_ignore_ascii_case(what))
    };
    if offered("AUTH=PLAIN") {
        match wire.imap("AUTHENTICATE PLAIN").await? {
            (Status::GoOn, _) => {
                wire.send(&plain(name, password)).await?;
                wire.imap_answer().await
            }
            (_, lines) if busy(&lines) => Err(CheckError::Busy),
            _ => Err(CheckError::NoPasswords),
        }
    } else if offered("LOGINDISABLED") {
        Err(CheckError::NoPasswords)
    } else if name.is_ascii() && password.is_ascii() {
        // All the space at once, here and below, because a text that grows leaves copies of the password behind.
        let longest = "a LOGIN \"\" \"\"".len() + 2 * (name.len() + password.len());
        let mut command = Zeroizing::new(String::with_capacity(longest));
        command.push_str("a LOGIN");
        for text in [name, password] {
            command.push_str(" \"");
            for c in text.chars() {
                if matches!(c, '\\' | '"') {
                    command.push('\\');
                }
                command.push(c);
            }
            command.push('"');
        }
        wire.send(&command).await?;
        wire.imap_answer().await
    } else {
        Err(CheckError::Characters)
    }
}

/// Whether the last line says that another try can work later.
fn busy(lines: &[String]) -> bool {
    let last = lines.last().map(|line| line.to_uppercase()).unwrap_or_default();
    // Gmail says the last one without a code.
    [
        "[UNAVAILABLE]",
        "[INUSE]",
        "[LIMIT]",
        "TOO MANY SIMULTANEOUS CONNECTIONS",
    ]
    .iter()
    .any(|code| last.contains(code))
}

/// Whether the server says that it ends the connection.
fn leaves(line: &str) -> bool {
    line.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("* BYE"))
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
        let secret = plain(name, password);
        let mut command = Zeroizing::new(String::with_capacity("AUTH PLAIN ".len() + secret.len()));
        command.push_str("AUTH PLAIN ");
        command.push_str(&secret);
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
        // The way to sign in is not allowed, whatever the password is.
        504 | 530 => Err(CheckError::NoPasswords),
        500..=599 => Err(CheckError::Refused),
        _ => Err(CheckError::Unexpected),
    }
}

fn plain(name: &str, password: &str) -> Zeroizing<String> {
    let mut all = Zeroizing::new(String::with_capacity(name.len() + password.len() + 2));
    for text in [name, password] {
        all.push('\0');
        all.push_str(text);
    }
    let mut encoded = Zeroizing::new(String::with_capacity(all.len().div_ceil(3) * 4));
    BASE64_STANDARD.encode_string(all.as_bytes(), &mut encoded);
    encoded
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    /// The server waits for more.
    GoOn,
    Ok,
    No,
    Bad,
}

/// A connection that talks in lines.
pub(crate) struct Wire<S>(BufReader<S>);

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    fn new(stream: S) -> Self {
        Wire(BufReader::new(stream))
    }

    /// The stream, with what was already read from it.
    pub(crate) fn into_stream(self) -> BufReader<S> {
        self.0
    }

    pub(crate) async fn send(&mut self, line: &str) -> Result<(), CheckError> {
        let mut all = Zeroizing::new(String::with_capacity(line.len() + 2));
        all.push_str(line);
        all.push_str("\r\n");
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
                let line = self.line().await?;
                match line.to_uppercase().starts_with("* OK") {
                    true => Ok(()),
                    false if leaves(&line) => Err(CheckError::Busy),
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

    /// For what comes before the password. A server that leaves then says nothing about the password.
    pub(crate) async fn imap(&mut self, command: &str) -> Result<(Status, Vec<String>), CheckError> {
        self.send(&format!("a {command}")).await?;
        let (status, lines) = self.imap_answer().await?;
        match lines.iter().any(|line| leaves(line)) {
            true => Err(CheckError::Busy),
            false => Ok((status, lines)),
        }
    }

    /// The status of a command, and every line up to it.
    pub(crate) async fn imap_answer(&mut self) -> Result<(Status, Vec<String>), CheckError> {
        let mut lines: Vec<String> = vec![];
        let mut end = None;
        while lines.len() < MOST_LINES {
            let line = match end {
                None => self.line().await?,
                // Some servers still say why. Others say nothing more, and can keep the connection open.
                Some(end) => match timeout_at(end, self.line()).await {
                    Ok(Ok(line)) => line,
                    _ => return Err(CheckError::Busy),
                },
            };
            let mut words = line.split(' ');
            let (tag, word) = (words.next().unwrap_or(""), words.next().unwrap_or("").to_uppercase());
            let status = match (tag, word.as_str()) {
                ("a", "OK") => Status::Ok,
                ("a", "NO") => Status::No,
                ("a", "BAD") => Status::Bad,
                ("a", _) => return Err(CheckError::Unexpected),
                _ if tag.starts_with('+') => Status::GoOn,
                _ => {
                    if leaves(&line) {
                        end.get_or_insert(Instant::now() + LONGEST_BYE);
                    }
                    lines.push(line);
                    continue;
                }
            };
            lines.push(line);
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
        match self.smtp("EHLO [127.0.0.1]").await? {
            (250, lines) => Ok(lines),
            (400..=499, _) => Err(CheckError::Busy),
            _ => Err(CheckError::Unexpected),
        }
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

    #[tokio::test(start_paused = true)]
    async fn a_silent_address_does_not_use_up_the_time() {
        let start = Instant::now();
        let found = reach([1u8, 2], |address: u8| async move {
            if address == 1 {
                std::future::pending::<()>().await;
            }
            Ok(address)
        })
        .await;
        assert_eq!(found, Some(2));
        assert!(start.elapsed() < LONGEST_ADDRESS * 2);
        // A server with one address can be slow.
        let slow = |address: u8| async move {
            tokio::time::sleep(LONGEST_ADDRESS * 2).await;
            Ok(address)
        };
        assert_eq!(reach([1], slow).await, Some(1));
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
                    &[("EHLO", "250 STARTTLS\r\n"), ("STARTTLS", "502 no\r\n")][..],
                ),
                CheckError::NoEncryption,
            ),
            (
                Kind::Smtp,
                (
                    "220 ready\r\n",
                    &[("EHLO", "250 STARTTLS\r\n"), ("STARTTLS", "454 later\r\n")][..],
                ),
                CheckError::Busy,
            ),
            (
                Kind::Imap,
                ("* OK\r\n", &[("a STARTTLS", "a BAD no\r\n")][..]),
                CheckError::NoEncryption,
            ),
            (
                Kind::Imap,
                ("* OK\r\n", &[("a STARTTLS", "a NO [UNAVAILABLE] later\r\n")][..]),
                CheckError::Busy,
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
            (
                "a NO [ALERT] Too many simultaneous connections. (Failure)\r\n",
                CheckError::Busy,
            ),
            ("a BAD what\r\n", CheckError::Unexpected),
            ("+ more\r\n", CheckError::Unexpected),
            // It says so, and keeps the connection open.
            ("* BYE full\r\n", CheckError::Busy),
            ("* BYE full\r\n* 1 EXISTS\r\n", CheckError::Busy),
            // It leaves because of the password.
            (
                "* BYE too many tries\r\na NO [AUTHENTICATIONFAILED] wrong\r\n",
                CheckError::Refused,
            ),
            ("* BYE later\r\na NO [UNAVAILABLE] later\r\n", CheckError::Busy),
            ("a WHAT\r\n", CheckError::Unexpected),
        ] {
            assert_eq!(
                sign_in(Kind::Imap, None, ("* OK\r\n", imap(answer)), NAME, "x").await.0,
                Err(expected),
                "{answer}"
            );
        }
        // Before the password.
        for (answer, expected) in [
            ("a NO [UNAVAILABLE] later\r\n", CheckError::Busy),
            ("* 1 EXISTS\r\na NO [LIMIT] later\r\n", CheckError::Busy),
            ("* BYE full\r\n", CheckError::Busy),
            ("* BYE full\r\na NO full\r\n", CheckError::Busy),
            ("a NO not this way\r\n", CheckError::NoPasswords),
            ("a BAD what\r\n", CheckError::NoPasswords),
            ("a OK in\r\n", CheckError::NoPasswords),
        ] {
            let answers: &'static [_] = Box::leak(Box::new([
                ("a CAPABILITY", "* CAPABILITY AUTH=PLAIN\r\na OK\r\n"),
                ("a AUTH", answer),
            ]));
            let (result, lines) = sign_in(Kind::Imap, None, ("* OK\r\n", answers), NAME, "x").await;
            assert_eq!((result, lines.len()), (Err(expected), 2), "{answer}");
        }
        // The older way gives the same reasons.
        let older: Script = (
            "* OK\r\n",
            &[
                ("a CAPABILITY", "* CAPABILITY IMAP4rev1\r\na OK\r\n"),
                ("a LOGIN", "* BYE too many tries\r\na NO wrong\r\n"),
            ],
        );
        assert_eq!(
            sign_in(Kind::Imap, None, older, NAME, "x").await.0,
            Err(CheckError::Refused)
        );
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
            (&[("EHLO", "421 later\r\n")][..], CheckError::Busy),
            (&[("EHLO", "451 later\r\n")][..], CheckError::Busy),
            (
                &[("EHLO", "250 AUTH PLAIN\r\n"), ("AUTH", "504 not this way\r\n")][..],
                CheckError::NoPasswords,
            ),
            (
                &[("EHLO", "250 AUTH PLAIN\r\n"), ("AUTH", "530 not here\r\n")][..],
                CheckError::NoPasswords,
            ),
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
    async fn a_line_before_the_turn_of_the_password_does_not_matter() {
        let script: Script = (
            "* OK\r\n",
            &[
                ("a CAPABILITY", "* CAPABILITY AUTH=PLAIN\r\na OK\r\n"),
                ("a AUTH", "* OK still here\r\n* 1 EXISTS\r\n+ \r\n"),
                ("AGFu", "a OK in\r\n"),
            ],
        );
        assert_eq!(sign_in(Kind::Imap, None, script, NAME, "x").await.0, Ok(()));
    }

    #[tokio::test]
    async fn the_older_way_sends_only_plain_letters() {
        let script: Script = (
            "* OK\r\n",
            &[
                ("a CAPABILITY", "* CAPABILITY IMAP4rev1\r\na OK\r\n"),
                ("a LOGIN", "a OK\r\n"),
            ],
        );
        for (name, password) in [(NAME, "b\u{fc}cher"), ("b\u{fc}cher@example.com", "x")] {
            let (result, lines) = sign_in(Kind::Imap, None, script, name, password).await;
            assert_eq!(result, Err(CheckError::Characters));
            assert_eq!(lines, ["secure a CAPABILITY"]);
        }
        // The newer way sends any letter.
        assert_eq!(sign_in(Kind::Imap, None, IMAP, NAME, "b\u{fc}cher").await.0, Ok(()));
    }

    /// A server that says one thing without encryption, and then nothing more.
    async fn one_answer(answer: Vec<u8>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.write_all(&answer).await;
            // Until the other side leaves.
            while stream.read(&mut [0; 4096]).await.is_ok_and(|length| length > 0) {}
        });
        Server {
            host: "localhost".into(),
            port,
            security: Security::Tls,
            login: Login::Address,
        }
    }

    #[tokio::test]
    async fn old_encryption_is_not_called_none() {
        // A server that has only TLS 1.0 chooses that, or says that the version or every way to encrypt is wrong.
        let hello = [&[0x16, 3, 1, 0, 42, 2, 0, 0, 38, 3, 1][..], &[7; 32], &[0, 0, 0x2f, 0]].concat();
        let alert = |what| vec![0x15, 3, 1, 0, 2, 2, what];
        for (answer, expected) in [
            (hello, CheckError::OldEncryption),
            (alert(70), CheckError::OldEncryption),
            (alert(40), CheckError::OldEncryption),
            (b"* OK ready\r\n".to_vec(), CheckError::NoEncryption),
            (b"220 ready\r\n".to_vec(), CheckError::NoEncryption),
        ] {
            let server = one_answer(answer.clone()).await;
            let result = one(&server, Kind::Imap, NAME, "x", &certificate("localhost").1).await;
            assert_eq!(result, Err(expected), "{answer:?}");
        }
    }

    #[tokio::test]
    async fn a_refusal_for_reading_does_not_wait_for_sending() {
        let (acceptor, connector) = certificate("localhost");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let imap = Server {
            host: "localhost".into(),
            port: listener.local_addr().unwrap().port(),
            security: Security::Tls,
            login: Login::Address,
        };
        tokio::spawn(async move {
            let script: Script = (
                "* OK\r\n",
                &[
                    ("a CAPABILITY", "* CAPABILITY AUTH=PLAIN\r\na OK\r\n"),
                    ("a AUTH", "+\r\n"),
                    ("AGFu", "a NO wrong\r\n"),
                ],
            );
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let stream = acceptor.accept(stream).await.unwrap();
                talk(stream, script, "secure", &Log::default()).await;
            }
        });
        // It says nothing, so only its time limit of 30 seconds would end it.
        let servers = Servers {
            imap: imap.clone(),
            smtp: one_answer(vec![]).await,
        };
        let checked = check_with(&servers, NAME, NAME, "x", &connector);
        let result = timeout(Duration::from_secs(20), checked).await;
        assert_eq!(result, Ok(Err((Side::Reading, CheckError::Refused))));
        // Both fail, and the one for sending at once.
        let servers = Servers {
            imap,
            smtp: Server {
                port: 1,
                ..servers.smtp
            },
        };
        let result = check_with(&servers, NAME, NAME, "x", &connector).await;
        assert_eq!(result, Err((Side::Reading, CheckError::Refused)));
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_is_given_up() {
        let server = one_answer(vec![]).await;
        let start = tokio::time::Instant::now();
        let result = one(&server, Kind::Imap, NAME, "x", &certificate("localhost").1).await;
        assert_eq!((result, start.elapsed().as_secs()), (Err(CheckError::TooSlow), 30));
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
