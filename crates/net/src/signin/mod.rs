//! Signs in to Google in the default browser.
//!
//! Google sends the answer to an address on this computer, which any program here can call. So only an answer with the right state
//! counts, and the code in it is worth nothing without the secret that Heron keeps (PKCE).

use crate::{
    imap::{Auth, Connector, Imap, ImapError},
    setup::{CheckError, Login, Security, Server},
    web,
};
use aws_lc_rs::{digest, rand};
use base64::{prelude::BASE64_URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use url::Url;
use zeroize::Zeroizing;

/// Reading and sending mail.
const SCOPE: &str = "https://mail.google.com/";
/// How long the person may take in the browser.
const LONGEST: Duration = Duration::from_secs(10 * 60);
const LONGEST_REQUEST: Duration = Duration::from_secs(5);
const LONGEST_ANSWER: Duration = Duration::from_secs(20);
const MOST_BYTES: usize = 16 << 10;

/// These never hold what Google or the person sent, because errors end up in logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SignInError {
    #[error("this is not a client file for a desktop app")]
    ClientFile,
    /// Google shows the secret only once, so a file that is downloaded later does not have it.
    #[error("the client file does not hold the client secret")]
    NoSecret,
    #[error("the sign-in was declined")]
    Declined,
    #[error("the permission to read and send mail was not given")]
    NoPermission,
    #[error("the sign-in took too long")]
    TooSlow,
    /// The person has to sign in again.
    #[error("Google withdrew the sign-in")]
    Withdrawn,
    #[error("Google does not accept this client file")]
    UnknownClient,
    #[error("the administrator of the account does not allow Heron")]
    NotAllowed,
    #[error("Google cannot be reached")]
    Unreachable,
    #[error("this computer does not allow the answer of Google to arrive")]
    NoReturn,
    #[error("Google gave an answer that Heron does not understand")]
    Unexpected,
    /// Signed in with another account than the address, or the account does not allow mail apps.
    #[error("Gmail does not accept the sign-in for this address")]
    OtherAccount,
}

/// The file that a person downloads from Google. Its addresses are ignored, so a changed file cannot send anything elsewhere.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct ClientFile {
    client_id: String,
    #[serde(default)]
    client_secret: Zeroizing<String>,
}

impl ClientFile {
    pub fn read(text: &str) -> Result<ClientFile, SignInError> {
        #[derive(Deserialize)]
        struct File {
            installed: ClientFile,
        }
        // Some editors put a mark at the start.
        let text = text.trim_start_matches('\u{feff}');
        let file: File = serde_json::from_str(text).map_err(|_| SignInError::ClientFile)?;
        if !file.installed.client_id.ends_with(".apps.googleusercontent.com") {
            return Err(SignInError::ClientFile);
        }
        if file.installed.client_secret.is_empty() {
            return Err(SignInError::NoSecret);
        }
        Ok(file.installed)
    }

    /// The same file again, with only what Heron uses.
    pub fn text(&self) -> Zeroizing<String> {
        let file = serde_json::json!({ "installed": { "client_id": self.client_id, "client_secret": self.client_secret.as_str() } });
        Zeroizing::new(file.to_string())
    }
}

pub struct Tokens {
    /// Goes to the mail servers.
    pub access: Zeroizing<String>,
    /// How long the access token can be used.
    pub lasts: Duration,
    /// Gets a new access token. Store it like a password.
    pub refresh: Zeroizing<String>,
}

struct Google {
    ask: Url,
    token: Url,
    longest: Duration,
}

impl Google {
    fn new() -> Google {
        let url = |text| Url::parse(text).expect("the addresses of Google are written here");
        Google {
            ask: url("https://accounts.google.com/o/oauth2/v2/auth"),
            token: url("https://oauth2.googleapis.com/token"),
            longest: LONGEST,
        }
    }
}

/// Opens Google in the browser, and waits for the answer. `address` only fills in the field on Google's page.
pub async fn google_sign_in(client: &ClientFile, address: &str, open: impl Fn(&Url)) -> Result<Tokens, SignInError> {
    sign_in(&Google::new(), client, address, open).await
}

/// Google lets the person choose any of their accounts, so this asks Gmail whether the token is for `address`. A sign-in
/// there needs no further permission, and also accepts the other names that a mailbox can have.
pub async fn google_check_address(address: &str, access: &str) -> Result<(), SignInError> {
    let gmail = Server {
        host: "imap.gmail.com".into(),
        port: 993,
        security: Security::Tls,
        login: Login::Address,
    };
    check_address(&Connector::default(), &gmail, address, access).await
}

async fn check_address(connector: &Connector, server: &Server, address: &str, access: &str) -> Result<(), SignInError> {
    match Imap::connect(connector, server, address, Auth::Token(access)).await {
        // Dropped, which closes the connection.
        Ok(_) => Ok(()),
        Err(ImapError::Token) => Err(SignInError::OtherAccount),
        Err(ImapError::Server(CheckError::Unexpected | CheckError::Characters)) => Err(SignInError::Unexpected),
        Err(_) => Err(SignInError::Unreachable),
    }
}

/// A new access token, and how long it can be used.
pub async fn google_refresh(
    client: &ClientFile,
    refresh: &Zeroizing<String>,
) -> Result<(Zeroizing<String>, Duration), SignInError> {
    renew(&Google::new(), client, refresh).await
}

async fn sign_in(
    google: &Google,
    client: &ClientFile,
    address: &str,
    open: impl Fn(&Url),
) -> Result<Tokens, SignInError> {
    // Only this computer can reach it.
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|_| SignInError::NoReturn)?;
    let port = listener.local_addr().map_err(|_| SignInError::NoReturn)?.port();
    let back = format!("http://127.0.0.1:{port}/");
    let (state, secret) = (random()?, random()?);
    let challenge = BASE64_URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, secret.as_bytes()));
    let mut ask = google.ask.clone();
    ask.query_pairs_mut().extend_pairs([
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", &back),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("state", &state),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
        // Without these two, Google gives no refresh token the second time.
        ("access_type", "offline"),
        ("prompt", "consent"),
        ("login_hint", address),
    ]);
    open(&ask);
    let code = timeout(google.longest, answer(listener, state))
        .await
        .map_err(|_| SignInError::TooSlow)??;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &back),
        ("code_verifier", &secret),
    ];
    let given = tokens(google, client, &form).await?;
    // People can leave a permission out on Google's page.
    if !given.scope.split(' ').any(|scope| scope == SCOPE) {
        return Err(SignInError::NoPermission);
    }
    Ok(Tokens {
        access: given.access_token,
        lasts: Duration::from_secs(given.expires_in),
        refresh: given.refresh_token.ok_or(SignInError::Unexpected)?,
    })
}

async fn renew(
    google: &Google,
    client: &ClientFile,
    refresh: &str,
) -> Result<(Zeroizing<String>, Duration), SignInError> {
    let form = [("grant_type", "refresh_token"), ("refresh_token", refresh)];
    let given = tokens(google, client, &form).await?;
    Ok((given.access_token, Duration::from_secs(given.expires_in)))
}

fn random() -> Result<Zeroizing<String>, SignInError> {
    let mut bytes = Zeroizing::new([0; 32]);
    rand::fill(&mut *bytes).map_err(|_| SignInError::Unexpected)?;
    Ok(Zeroizing::new(BASE64_URL_SAFE_NO_PAD.encode(*bytes)))
}

/// Waits for the one request that has the right state. After it, the address is gone.
async fn answer(listener: TcpListener, state: Zeroizing<String>) -> Answer {
    let (send, mut receive) = mpsc::channel(1);
    loop {
        tokio::select! {
            // Browsers open connections that they do not use, so none of them may hold up the others.
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    // Such as a connection that ended before it was accepted. The next one can be the right one.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let (send, state) = (send.clone(), state.clone());
                tokio::spawn(timeout(LONGEST_REQUEST, one_request(stream, state, send)));
            }
            Some(found) = receive.recv() => return found,
        }
    }
}

type Answer = Result<Zeroizing<String>, SignInError>;

async fn one_request(mut stream: TcpStream, state: Zeroizing<String>, send: mpsc::Sender<Answer>) -> Option<()> {
    let found = read_request(&request_line(&mut stream).await?, &state);
    let (status, text) = match &found {
        Some(Ok(_)) => (
            "200 OK",
            "Heron has the answer from Google. You can close this tab and go back to Heron.",
        ),
        Some(Err(_)) => (
            "200 OK",
            "Heron was not signed in. You can close this tab and go back to Heron.",
        ),
        None => ("404 Not Found", "There is nothing here."),
    };
    let page = format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Heron</title><style>:root{{color-scheme:light dark}}body{{font:18px/1.5 'Segoe UI',sans-serif;margin:15vh auto;max-width:30em;padding:0 1em}}</style><p>{text}</p></html>");
    let answer = format!("HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{page}", page.len());
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
    if let Some(found) = found {
        let _ = send.send(found).await;
    }
    // A connection that closes with something unread breaks off, and the browser can lose the page.
    let mut rest = Zeroizing::new([0; 2048]);
    while stream.read(&mut *rest).await.ok()? > 0 {}
    Some(())
}

/// The first line of a request. The rest does not matter, such as the cookies of other programs on this computer.
async fn request_line(stream: &mut TcpStream) -> Option<Zeroizing<Vec<u8>>> {
    let mut line = Zeroizing::new(Vec::with_capacity(MOST_BYTES));
    let mut more = Zeroizing::new([0; 2048]);
    loop {
        let length = stream.read(&mut *more).await.ok()?;
        let end = more[..length].iter().position(|byte| *byte == b'\n');
        let part = &more[..end.unwrap_or(length)];
        if length == 0 || line.len() + part.len() > MOST_BYTES {
            return None;
        }
        line.extend_from_slice(part);
        if end.is_some() {
            return Some(line);
        }
    }
}

/// The code in the first line of a request, or why there is none. `None` if it is not the answer of Google.
fn read_request(line: &[u8], state: &str) -> Option<Answer> {
    let line = std::str::from_utf8(line).ok()?;
    let query = line.strip_prefix("GET /?")?.split(' ').next()?;
    let mut values: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let given = values.get("state")?;
    aws_lc_rs::constant_time::verify_slices_are_equal(given.as_bytes(), state.as_bytes()).ok()?;
    Some(
        match (values.remove("code"), values.get("error").map(|error| &**error)) {
            (Some(code), None) => Ok(Zeroizing::new(code.into_owned())),
            (_, Some("access_denied")) => Err(SignInError::Declined),
            (_, Some("admin_policy_enforced")) => Err(SignInError::NotAllowed),
            _ => Err(SignInError::Unexpected),
        },
    )
}

#[derive(Deserialize)]
struct Given {
    access_token: Zeroizing<String>,
    expires_in: u64,
    refresh_token: Option<Zeroizing<String>>,
    #[serde(default)]
    scope: String,
}

async fn tokens(google: &Google, client: &ClientFile, form: &[(&str, &str)]) -> Result<Given, SignInError> {
    #[derive(Deserialize)]
    struct Fault {
        error: String,
    }
    let own = [
        ("client_id", client.client_id.as_str()),
        ("client_secret", &client.client_secret),
    ];
    let body = Zeroizing::new(
        url::form_urlencoded::Serializer::new(String::with_capacity(MOST_BYTES))
            .extend_pairs(form.iter().chain(&own))
            .finish(),
    );
    let ask = web::post(&google.token, body, MOST_BYTES);
    let (status, text) = timeout(LONGEST_ANSWER, ask)
        .await
        .ok()
        .flatten()
        .ok_or(SignInError::Unreachable)?;
    if status == 200 {
        return serde_json::from_str(&text).map_err(|_| SignInError::Unexpected);
    }
    let fault = serde_json::from_str(&text)
        .map(|fault: Fault| fault.error)
        .unwrap_or_default();
    Err(match fault.as_str() {
        "invalid_grant" => SignInError::Withdrawn,
        "invalid_client" | "unauthorized_client" | "deleted_client" | "disabled_client" => SignInError::UnknownClient,
        "admin_policy_enforced" => SignInError::NotAllowed,
        "rate_limit_exceeded" => SignInError::Unreachable,
        _ if status >= 500 || status == 408 || status == 429 => SignInError::Unreachable,
        _ => SignInError::Unexpected,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::Future,
        sync::{Arc, Mutex},
    };

    const FILE: &str = r#"{"installed":{"client_id":"1-a.apps.googleusercontent.com","project_id":"a","auth_uri":"https://bad.example/","token_uri":"https://bad.example/","client_secret":"made-up","redirect_uris":["http://localhost"]}}"#;
    const GIVEN: &str = r#"{"access_token":"one","expires_in":3599,"refresh_token":"two","scope":"https://mail.google.com/","token_type":"Bearer"}"#;

    /// Google's part that gives tokens, with one answer for everyone, and the forms that it got.
    async fn google(status: &'static str, answer: &'static str) -> (Google, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let forms = Arc::new(Mutex::new(vec![]));
        let log = forms.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut all = vec![];
                let mut more = [0; 4096];
                loop {
                    let length = stream.read(&mut more).await.unwrap();
                    all.extend_from_slice(&more[..length]);
                    let text = String::from_utf8_lossy(&all).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let long = head
                        .to_lowercase()
                        .split("content-length: ")
                        .nth(1)
                        .unwrap()
                        .lines()
                        .next()
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if body.len() == long {
                        log.lock().unwrap().push(body.to_string());
                        break;
                    }
                }
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                            answer.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
        let google = Google {
            ask: Url::parse("https://accounts.example/ask").unwrap(),
            token: Url::parse(&format!("http://127.0.0.1:{port}/token")).unwrap(),
            longest: Duration::from_secs(5),
        };
        (google, forms)
    }

    async fn visit(back: &Url, target: &str) -> String {
        let Ok(mut stream) = TcpStream::connect(("127.0.0.1", back.port().unwrap())).await else {
            return "closed".into();
        };
        stream
            .write_all(format!("{target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer).await;
        answer
    }

    /// Signs in, with `browser` in place of a person. It gets the return address and the state.
    async fn run<F: Future<Output = ()> + Send + 'static>(
        google: &Google,
        browser: impl Fn(Url, String) -> F,
    ) -> (Result<Tokens, SignInError>, HashMap<String, String>) {
        let asked = Mutex::new(HashMap::new());
        let client = ClientFile::read(FILE).unwrap();
        let result = sign_in(google, &client, "ana@example.com", |url| {
            let values: HashMap<String, String> = url.query_pairs().into_owned().collect();
            let back = Url::parse(&values["redirect_uri"]).unwrap();
            tokio::spawn(browser(back, values["state"].clone()));
            *asked.lock().unwrap() = values;
        })
        .await;
        (result, asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_sign_in_gives_tokens_and_keeps_its_secret() {
        let (made, forms) = google("200 OK", GIVEN).await;
        let (send, mut pages) = mpsc::channel(1);
        let (result, asked) = run(&made, |back, state| {
            let send = send.clone();
            async move {
                assert_eq!((back.host_str(), back.scheme()), (Some("127.0.0.1"), "http"));
                // A browser that opens a connection and does not use it.
                let _idle = TcpStream::connect(("127.0.0.1", back.port().unwrap())).await;
                // Other programs and pages can call the address too.
                for target in [
                    "GET /favicon.ico",
                    "GET /?code=bad",
                    "GET /?code=bad&state=wrong",
                    "GET /?code=bad&state=",
                    "POST /?code=bad",
                    "what",
                ] {
                    assert!(visit(&back, target).await.starts_with("HTTP/1.1 404"), "{target}");
                }
                assert!(visit(&back, &format!("GET /other?state={state}&code=bad"))
                    .await
                    .starts_with("HTTP/1.1 404"));
                let answer = visit(&back, &format!("GET /?state={state}&code=4%2Fgood&scope=x")).await;
                send.send(answer).await.unwrap();
            }
        })
        .await;
        // Checked here, because a panic in the browser would not count.
        let answer = pages.recv().await.unwrap();
        assert!(
            answer.starts_with("HTTP/1.1 200") && !answer.contains("good") && !answer.contains(&asked["state"]),
            "{answer}"
        );
        // The address of the page holds the code, so it is neither kept nor passed on.
        for header in ["Cache-Control: no-store", "Referrer-Policy: no-referrer"] {
            assert!(answer.contains(&format!("\r\n{header}\r\n")), "{answer}");
        }
        let tokens = result.ok().unwrap();
        assert_eq!(
            (tokens.access.as_str(), tokens.refresh.as_str(), tokens.lasts.as_secs()),
            ("one", "two", 3599)
        );
        let form: HashMap<String, String> = url::form_urlencoded::parse(forms.lock().unwrap()[0].as_bytes())
            .into_owned()
            .collect();
        assert_eq!(
            (
                form["code"].as_str(),
                form["redirect_uri"].as_str(),
                form["client_secret"].as_str()
            ),
            ("4/good", asked["redirect_uri"].as_str(), "made-up")
        );
        // Google can check that the two belong together, and nobody who saw the first one can make the second.
        let challenge =
            BASE64_URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, form["code_verifier"].as_bytes()));
        assert_eq!(
            (challenge.as_str(), asked["code_challenge_method"].as_str()),
            (asked["code_challenge"].as_str(), "S256")
        );
        assert!(
            form["code_verifier"].len() >= 43
                && asked["state"].len() >= 43
                && !asked.values().any(|value| *value == form["code_verifier"])
        );
        assert_eq!(forms.lock().unwrap().len(), 1);
        // The address answers once, and is gone.
        assert_eq!(
            visit(
                &Url::parse(&asked["redirect_uri"]).unwrap(),
                &format!("GET /?state={}&code=again", asked["state"])
            )
            .await,
            "closed"
        );
        let (_, again) = run(&made, |back, state| async move {
            drop(visit(&back, &format!("GET /?state={state}&code=x")).await)
        })
        .await;
        assert!(again["state"] != asked["state"] && again["code_challenge"] != asked["code_challenge"]);
    }

    #[tokio::test]
    async fn each_way_to_fail_has_its_reason() {
        let answer = |more: &'static str| {
            move |back: Url, state: String| async move { drop(visit(&back, &format!("GET /?state={state}&{more}")).await) }
        };
        let (made, forms) = google("200 OK", GIVEN).await;
        assert_eq!(
            run(&made, answer("error=access_denied")).await.0.err(),
            Some(SignInError::Declined)
        );
        assert_eq!(
            run(&made, answer("error=admin_policy_enforced")).await.0.err(),
            Some(SignInError::NotAllowed)
        );
        assert_eq!(
            run(&made, answer("error=what")).await.0.err(),
            Some(SignInError::Unexpected)
        );
        // A code does not count when an error comes with it.
        assert_eq!(
            run(&made, answer("code=x&error=access_denied")).await.0.err(),
            Some(SignInError::Declined)
        );
        assert_eq!(
            run(&made, answer("error=what&code=x")).await.0.err(),
            Some(SignInError::Unexpected)
        );
        let hasty = Google {
            longest: Duration::from_millis(200),
            ..made
        };
        assert_eq!(run(&hasty, |_, _| async {}).await.0.err(), Some(SignInError::TooSlow));
        assert_eq!(forms.lock().unwrap().len(), 0);
        for (status, text, expected) in [
            (
                "200 OK",
                r#"{"access_token":"one","expires_in":1,"refresh_token":"two","scope":"openid"}"#,
                SignInError::NoPermission,
            ),
            (
                "200 OK",
                r#"{"access_token":"one","expires_in":1,"scope":"https://mail.google.com/"}"#,
                SignInError::Unexpected,
            ),
            ("200 OK", "<html>", SignInError::Unexpected),
            (
                "401 Unauthorized",
                r#"{"error":"invalid_client"}"#,
                SignInError::UnknownClient,
            ),
            (
                "401 Unauthorized",
                r#"{"error":"disabled_client"}"#,
                SignInError::UnknownClient,
            ),
            ("503 Busy", "", SignInError::Unreachable),
            ("408 Request Timeout", "", SignInError::Unreachable),
            ("429 Too Many Requests", "", SignInError::Unreachable),
            (
                "403 Forbidden",
                r#"{"error":"rate_limit_exceeded"}"#,
                SignInError::Unreachable,
            ),
            // Never followed, because the form holds the secret.
            (
                "307 Moved\r\nLocation: https://bad.example/",
                "",
                SignInError::Unexpected,
            ),
        ] {
            let (made, _) = google(status, text).await;
            assert_eq!(
                run(&made, answer("code=x")).await.0.err(),
                Some(expected),
                "{status} {text}"
            );
        }
    }

    #[tokio::test]
    async fn a_token_counts_only_for_its_own_address() {
        use crate::imap::made_up::{MadeUp, State, NAME, TOKEN};
        let server = MadeUp::start(State::gmail(0)).await;
        let (connector, at) = (server.connector(), server.server());
        let check = |address| check_address(&connector, &at, address, TOKEN);
        assert_eq!(check(NAME).await, Ok(()));
        assert_eq!(check("ana@example.com").await, Err(SignInError::OtherAccount));
        // A busy server says nothing about the account.
        server.state().full = true;
        assert_eq!(check(NAME).await, Err(SignInError::Unreachable));
    }

    #[tokio::test]
    async fn a_withdrawn_sign_in_is_noticed() {
        let client = ClientFile::read(FILE).unwrap();
        let (made, forms) = google("200 OK", r#"{"access_token":"new","expires_in":10}"#).await;
        let (access, lasts) = renew(&made, &client, "two").await.ok().unwrap();
        assert_eq!((access.as_str(), lasts.as_secs()), ("new", 10));
        assert!(forms.lock().unwrap()[0].contains("grant_type=refresh_token&refresh_token=two&"));
        let (made, _) = google(
            "400 Bad Request",
            r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
        )
        .await;
        assert_eq!(renew(&made, &client, "two").await.err(), Some(SignInError::Withdrawn));
        let (made, _) = google("400 Bad Request", r#"{"error":"admin_policy_enforced"}"#).await;
        assert_eq!(renew(&made, &client, "two").await.err(), Some(SignInError::NotAllowed));
        let gone = Google {
            token: Url::parse("http://127.0.0.1:1/").unwrap(),
            ..made
        };
        assert_eq!(renew(&gone, &client, "two").await.err(), Some(SignInError::Unreachable));
    }

    #[test]
    fn only_the_file_of_a_desktop_app_is_accepted() {
        assert!(ClientFile::read(FILE).is_ok());
        for text in [
            "",
            "{}",
            &FILE.replace("installed", "web"),
            &FILE.replace(".apps.googleusercontent.com", ""),
            // Neither right nor whole.
            &FILE.replace("installed", "web").replace("made-up", ""),
        ] {
            assert_eq!(ClientFile::read(text).err(), Some(SignInError::ClientFile), "{text}");
        }
        assert!(ClientFile::read(&format!("\u{feff}{FILE}")).is_ok());
        let client = ClientFile::read(FILE).unwrap();
        assert!(ClientFile::read(&client.text()) == Ok(client));
        for text in [
            FILE.replace("made-up", ""),
            FILE.replace(r#""client_secret":"made-up","#, ""),
        ] {
            assert_eq!(ClientFile::read(&text).err(), Some(SignInError::NoSecret), "{text}");
        }
    }

    #[tokio::test]
    async fn google_is_asked_for_lasting_access_to_mail() {
        let real = Google::new();
        assert_eq!(real.ask.as_str(), "https://accounts.google.com/o/oauth2/v2/auth");
        assert_eq!(real.token.as_str(), "https://oauth2.googleapis.com/token");
        let (made, _) = google("200 OK", GIVEN).await;
        let (_, asked) = run(&made, |back, state| async move {
            drop(visit(&back, &format!("GET /?state={state}&code=x")).await)
        })
        .await;
        for (name, expected) in [
            ("scope", "https://mail.google.com/"),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("response_type", "code"),
            ("client_id", "1-a.apps.googleusercontent.com"),
            ("login_hint", "ana@example.com"),
        ] {
            assert_eq!(asked[name], expected, "{name}");
        }
    }

    #[tokio::test]
    async fn only_this_computer_can_bring_the_answer() {
        let (made, _) = google("200 OK", GIVEN).await;
        let (send, mut other) = mpsc::channel(1);
        let (result, _) = run(&made, move |back, state| {
            let send = send.clone();
            async move {
                // Another address of this computer stands for its address in the network.
                let far = TcpStream::connect(("127.0.0.2", back.port().unwrap())).await;
                send.send(far.is_ok()).await.unwrap();
                drop(visit(&back, &format!("GET /?state={state}&code=x")).await)
            }
        })
        .await;
        assert!(result.is_ok());
        assert_eq!(other.recv().await, Some(false));
    }

    #[tokio::test]
    async fn only_the_first_line_of_a_request_counts() {
        let (made, _) = google("200 OK", GIVEN).await;
        for head in [
            [b"Cookie: a=".to_vec(), vec![b'x'; 200_000]].concat(),
            b"Cookie: a=\xff\xfe".to_vec(),
        ] {
            let (send, mut pages) = mpsc::channel(1);
            let (result, _) = run(&made, move |back, state| {
                let (send, head) = (send.clone(), head.clone());
                async move {
                    let mut stream = TcpStream::connect(("127.0.0.1", back.port().unwrap())).await.unwrap();
                    let line = format!("GET /?state={state}&code=x HTTP/1.1\r\n");
                    stream.write_all(line.as_bytes()).await.unwrap();
                    // The rest arrives after the answer. A connection that breaks off then takes the page with it.
                    for rest in [&head[..], b"\r\n\r\n"] {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        let _ = stream.write_all(rest).await;
                    }
                    let mut page = String::new();
                    let read = stream.read_to_string(&mut page).await;
                    send.send((read.is_ok(), page)).await.unwrap();
                }
            })
            .await;
            assert_eq!(result.err(), None);
            let (whole, page) = pages.recv().await.unwrap();
            assert!(whole && page.ends_with("</html>"), "{page}");
            // On the whole page, so the background follows too.
            assert!(page.contains(":root{color-scheme:light dark}"), "{page}");
        }
    }

    #[tokio::test]
    async fn nothing_large_is_read() {
        let hasty = |made: Google| Google {
            longest: Duration::from_millis(500),
            ..made
        };
        for (length, expected) in [(15_000, None), (17_000, Some(SignInError::TooSlow))] {
            let (made, _) = google("200 OK", GIVEN).await;
            let (result, _) = run(&hasty(made), move |back, state| async move {
                let code = "x".repeat(length);
                drop(visit(&back, &format!("GET /?state={state}&code={code}")).await)
            })
            .await;
            assert_eq!(result.err(), expected, "{length}");
        }
        let client = ClientFile::read(FILE).unwrap();
        for (length, expected) in [(15_000, None), (17_000, Some(SignInError::Unreachable))] {
            let token = "x".repeat(length);
            let answer = format!(r#"{{"access_token":"{token}","expires_in":10}}"#);
            let (made, _) = google("200 OK", Box::leak(answer.into_boxed_str())).await;
            assert_eq!(renew(&made, &client, "two").await.err(), expected, "{length}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_waits_forever() {
        let start = tokio::time::Instant::now();
        let (result, _) = run(&Google::new(), |_, _| async {}).await;
        assert_eq!(result.err(), Some(SignInError::TooSlow));
        assert_eq!(start.elapsed().as_secs(), 10 * 60);

        // A program that opens a connection and says only half a line.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let back = listener.local_addr().unwrap();
        let waiting = tokio::spawn(answer(listener, random().unwrap()));
        let start = tokio::time::Instant::now();
        let mut stream = TcpStream::connect(back).await.unwrap();
        stream.write_all(b"GET /?").await.unwrap();
        let _ = stream.read(&mut [0; 10]).await;
        assert_eq!(start.elapsed().as_secs(), 5);
        waiting.abort();

        // Google, when it takes the form and says nothing.
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let google = Google {
            token: Url::parse(&format!("http://{}/", silent.local_addr().unwrap())).unwrap(),
            ..Google::new()
        };
        let start = tokio::time::Instant::now();
        let result = renew(&google, &ClientFile::read(FILE).unwrap(), "two").await;
        assert_eq!(result.err(), Some(SignInError::Unreachable));
        assert_eq!(start.elapsed().as_secs(), 20);
    }

    #[test]
    fn a_proxy_never_gets_the_form() {
        let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        proxy.set_nonblocking(true).unwrap();
        let address = format!("http://{}", proxy.local_addr().unwrap());
        // The variables count for a whole process, so another one runs the ordinary test.
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("a_withdrawn_sign_in")
            .envs(["HTTP_PROXY", "http_proxy", "ALL_PROXY"].map(|name| (name, &address)))
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success() && said.contains("1 passed"), "{said}");
        assert!(proxy.accept().is_err());
    }
}
