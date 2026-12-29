//! Keeps Heron up to date from its releases on GitHub. The window asks for each step, and cannot choose where an update comes from.

use heron_net::updates::{is_from_github, is_release, update_client};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, SystemTime},
};
use tauri::{async_runtime::spawn, AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_updater::{Error, Update, UpdaterExt};
use tokio::time::sleep;
use url::Url;

/// Lets the window open and mail load first.
const AFTER_START: Duration = Duration::from_secs(10);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);
/// How often Heron looks at the clock. A computer that slept for a day is asked soon after it wakes.
const TICK: Duration = Duration::from_secs(60);
const CHECK_TIME: Duration = Duration::from_secs(30);
const DOWNLOAD_TIME: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    #[default]
    Never,
    Ask,
    Auto,
}

/// What the window shows.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum Progress {
    /// This build was not made for updates, or nothing was checked yet.
    #[default]
    Unknown,
    Checking,
    Newest,
    Offered {
        version: String,
    },
    Downloading {
        version: String,
    },
    Ready {
        version: String,
    },
    Failed,
}

#[derive(Default)]
pub struct Updates {
    choice: Mutex<Choice>,
    progress: Mutex<Progress>,
    /// The newest one that was found, and its installer once that is here.
    found: Mutex<Option<(Update, Option<Vec<u8>>)>>,
    /// One check or download at a time.
    turn: tokio::sync::Mutex<()>,
    started: AtomicBool,
}

/// Where updates come from. Tests use their own.
#[derive(Clone)]
struct Source {
    key: String,
    list: Url,
    /// Whether the installer can start from an address.
    release: fn(&Url) -> bool,
    /// Whether a request can go to an address, also after a redirect.
    allowed: fn(&Url) -> bool,
}

impl Source {
    /// `None` in a build without the key, such as one from a developer's own computer.
    fn of<R: Runtime>(app: &AppHandle<R>) -> Option<Source> {
        let updater = app.config().plugins.0.get("updater")?;
        let key = updater.get("pubkey")?.as_str().filter(|key| !key.is_empty())?;
        Some(Source {
            key: key.to_string(),
            list: updater.get("endpoints")?.get(0)?.as_str()?.parse().ok()?,
            release: is_release,
            allowed: is_from_github,
        })
    }

    async fn look<R: Runtime>(&self, app: &AppHandle<R>) -> Result<Option<Update>, Error> {
        let allowed = self.allowed;
        let updater = app
            .updater_builder()
            .pubkey(&self.key)
            .endpoints(vec![self.list.clone()])?
            .timeout(CHECK_TIME)
            .configure_client(move |client| update_client(client, allowed))
            .build()?;
        let Some(mut update) = updater.check().await? else {
            return Ok(None);
        };
        if !(self.release)(&update.download_url) {
            return Err(Error::Network("the update is not in the releases of Heron".into()));
        }
        update.timeout = Some(DOWNLOAD_TIME);
        Ok(Some(update))
    }
}

impl Updates {
    fn say<R: Runtime>(&self, app: &AppHandle<R>, next: Progress) {
        *self.progress.lock().unwrap() = next.clone();
        let _ = app.emit_to("main", "update", next);
    }

    fn has(&self, version: &str) -> bool {
        let found = self.found.lock().unwrap();
        matches!(&*found, Some((update, Some(_))) if update.version == version)
    }

    /// Looks for a newer version, and downloads it if the person wants that. Returns whether it worked.
    async fn check<R: Runtime>(&self, app: &AppHandle<R>, source: &Source) -> bool {
        // The one that runs already gives the answer.
        let Ok(_turn) = self.turn.try_lock() else {
            return true;
        };
        let before = self.progress.lock().unwrap().clone();
        let ready = matches!(before, Progress::Ready { .. });
        // One that is ready stays ready until a newer one is.
        if !ready {
            self.say(app, Progress::Checking);
        }
        let update = match source.look(app).await {
            Ok(Some(update)) if !self.has(&update.version) => update,
            Ok(Some(_)) => return true,
            Ok(None) => {
                if !ready {
                    self.say(app, Progress::Newest);
                }
                return true;
            }
            Err(_) => {
                if !ready {
                    self.say(app, Progress::Failed);
                }
                return false;
            }
        };
        if ready || *self.choice.lock().unwrap() == Choice::Auto {
            return self.fetch(app, update).await;
        }
        let version = update.version.clone();
        *self.found.lock().unwrap() = Some((update, None));
        self.say(app, Progress::Offered { version });
        true
    }

    async fn download<R: Runtime>(&self, app: &AppHandle<R>) -> bool {
        let Ok(_turn) = self.turn.try_lock() else {
            return true;
        };
        let offered = match &*self.found.lock().unwrap() {
            Some((update, None)) => update.clone(),
            _ => return true,
        };
        self.fetch(app, offered).await
    }

    /// Downloads an update and checks its signature.
    async fn fetch<R: Runtime>(&self, app: &AppHandle<R>, update: Update) -> bool {
        let version = update.version.clone();
        let ready = matches!(*self.progress.lock().unwrap(), Progress::Ready { .. });
        if !ready {
            self.say(
                app,
                Progress::Downloading {
                    version: version.clone(),
                },
            );
        }
        match update.download(|_, _| {}, || {}).await {
            Ok(installer) => {
                *self.found.lock().unwrap() = Some((update, Some(installer)));
                self.say(app, Progress::Ready { version });
                true
            }
            Err(_) => {
                if !ready {
                    self.say(app, Progress::Failed);
                }
                false
            }
        }
    }

    /// Looks for a newer version by itself, if the person wants that and it is time.
    async fn look_again<R: Runtime>(&self, app: &AppHandle<R>, source: &Source, last: &mut Option<(SystemTime, bool)>) {
        let now = SystemTime::now();
        if *self.choice.lock().unwrap() != Choice::Never && is_due(*last, now) {
            *last = Some((now, self.check(app, source).await));
        }
    }

    fn take_ready(&self) -> Option<(Update, Vec<u8>)> {
        let mut found = self.found.lock().unwrap();
        match found.take() {
            Some((update, Some(installer))) => Some((update, installer)),
            other => {
                *found = other;
                None
            }
        }
    }
}

/// Whether it is time to look again. A clock that was set back counts too.
fn is_due(last: Option<(SystemTime, bool)>, now: SystemTime) -> bool {
    let Some((last, worked)) = last else {
        return true;
    };
    let wait = if worked { DAY } else { HOUR };
    now.duration_since(last).map_or(true, |passed| passed >= wait)
}

async fn keep_checking(app: AppHandle, source: Source) {
    sleep(AFTER_START).await;
    let mut last = None;
    loop {
        app.state::<Updates>().look_again(&app, &source, &mut last).await;
        sleep(TICK).await;
    }
}

/// Tells Heron what the person chose in Settings, when the window opens and after each change.
#[tauri::command]
pub fn choose_updates(app: AppHandle, updates: State<Updates>, choice: Choice) -> Progress {
    *updates.choice.lock().unwrap() = choice;
    if let Some(source) = Source::of(&app) {
        if !updates.started.swap(true, Ordering::Relaxed) {
            spawn(keep_checking(app.clone(), source));
        }
    }
    // One that was offered before "Install automatically" was chosen. Does nothing without one.
    if choice == Choice::Auto {
        let app = app.clone();
        spawn(async move { app.state::<Updates>().download(&app).await });
    }
    updates.progress.lock().unwrap().clone()
}

/// The person asked, so this works with every choice. Returns `false` if this build cannot update itself.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle, updates: State<'_, Updates>) -> Result<bool, ()> {
    let Some(source) = Source::of(&app) else {
        return Ok(false);
    };
    updates.check(&app, &source).await;
    Ok(true)
}

#[tauri::command]
pub async fn download_update(app: AppHandle, updates: State<'_, Updates>) -> Result<(), ()> {
    updates.download(&app).await;
    Ok(())
}

/// Starts the installer, which starts the new version. It returns only if that did not work.
#[tauri::command(async)]
pub fn restart_to_update(app: AppHandle, updates: State<Updates>) {
    if let Some((update, installer)) = updates.take_ready() {
        let _ = update.restart_after_install(true).install(installer);
        updates.say(&app, Progress::Failed);
    }
}

/// Stops Heron, and lets an update that is ready install itself. When Windows shuts down, this does not run, so nothing is installed.
pub fn quit(app: &AppHandle) {
    if let Some((update, installer)) = app.state::<Updates>().take_ready() {
        let _ = update.restart_after_install(false).install(installer);
    }
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{prelude::BASE64_STANDARD, Engine};
    use minisign::KeyPair;
    use serde_json::{json, Value};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::Arc,
        thread,
    };
    use tauri::{
        async_runtime::block_on,
        test::{mock_builder, mock_context, noop_assets, MockRuntime},
        App,
    };

    type Pages = Arc<Mutex<Vec<(&'static str, Vec<u8>)>>>;

    /// A server on this computer, and the paths and program names that it was asked with.
    struct Server {
        port: u16,
        pages: Pages,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Server {
        fn new() -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let (pages, asked) = (Pages::default(), Arc::<Mutex<Vec<String>>>::default());
            let (answers, log) = (pages.clone(), asked.clone());
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let mut request = vec![0; 4096];
                    let length = stream.read(&mut request).unwrap_or(0);
                    let request = String::from_utf8_lossy(&request[..length]).to_lowercase();
                    let path = request.split(' ').nth(1).unwrap_or("").to_string();
                    let answer = answers.lock().unwrap().iter().find(|(at, _)| *at == path).cloned();
                    log.lock().unwrap().push(request);
                    let head = match &answer {
                        Some((_, body)) => match body.strip_prefix(b"to:") {
                            Some(to) => format!("302 Found\r\nLocation: {}", String::from_utf8_lossy(to)),
                            None => "200 OK".into(),
                        },
                        None => "404 Not Found".into(),
                    };
                    let body = answer.map(|(_, body)| body).unwrap_or_default();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {head}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                }
            });
            Server { port, pages, asked }
        }

        fn at(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        fn give(&self, path: &'static str, body: impl Into<Vec<u8>>) {
            let mut pages = self.pages.lock().unwrap();
            pages.retain(|(at, _)| *at != path);
            pages.push((path, body.into()));
        }

        /// Announces a version with an installer that is signed for `signed`.
        fn release(&self, keys: &KeyPair, version: &str, signed: Option<&str>, address: String) {
            let comment = signed.map(|version| format!("timestamp:1\tfile:Heron.exe\tversion:{version}"));
            let signature = minisign::sign(None, &keys.sk, INSTALLER, comment.as_deref(), None).unwrap();
            let one = json!({ "signature": BASE64_STANDARD.encode(signature.to_string()), "url": address });
            let list = json!({ "version": version, "platforms": { "windows-x86_64": one, "windows-aarch64": one } });
            self.give("/latest.json", list.to_string());
        }

        fn count(&self, path: &str) -> usize {
            let asked = self.asked.lock().unwrap();
            asked.iter().filter(|one| one.contains(&format!("get {path} "))).count()
        }
    }

    const INSTALLER: &[u8] = b"MZ made up";

    fn app() -> App<MockRuntime> {
        let mut context = mock_context(noop_assets());
        let real: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = real["plugins"]["updater"].clone();
        context.config_mut().plugins.0.insert("updater".into(), updater);
        context.package_info_mut().version = "1.2.0".parse().unwrap();
        mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap()
    }

    fn source(server: &Server, keys: &KeyPair) -> Source {
        Source {
            key: BASE64_STANDARD.encode(keys.pk.to_box().unwrap().to_string()),
            list: server.at("/latest.json").parse().unwrap(),
            release: |address| address.host_str() == Some("127.0.0.1") && !address.path().starts_with("/other"),
            allowed: |address| address.host_str() == Some("127.0.0.1"),
        }
    }

    fn with(choice: Choice) -> Updates {
        Updates {
            choice: Mutex::new(choice),
            ..Updates::default()
        }
    }

    fn progress(updates: &Updates) -> Progress {
        updates.progress.lock().unwrap().clone()
    }

    #[test]
    fn only_a_newer_version_is_offered() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        for (version, newer) in [
            ("1.2.0", false),
            ("1.1.9", false),
            ("1.2.0-beta.1", false),
            ("1.2.1", true),
            ("2.0.0", true),
        ] {
            let updates = with(Choice::Ask);
            server.release(&keys, version, Some(version), server.at("/a.exe"));
            assert!(block_on(updates.check(app.handle(), &source)));
            let expected = if newer {
                Progress::Offered {
                    version: version.into(),
                }
            } else {
                Progress::Newest
            };
            assert_eq!(progress(&updates), expected, "{version}");
        }
        // "Tell me first" downloads nothing.
        assert_eq!(server.count("/a.exe"), 0);
        for request in server.asked.lock().unwrap().iter() {
            assert!(request.contains("user-agent: heron\r\n"), "{request}");
            assert!(!request.contains("1.2.0"), "{request}");
        }
    }

    #[test]
    fn an_update_is_ready_once_it_is_verified() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let updates = with(Choice::Auto);
        assert!(block_on(updates.check(app.handle(), &source)));
        let ready = Progress::Ready {
            version: "1.3.0".into(),
        };
        assert_eq!(progress(&updates), ready);
        // Once is enough.
        assert!(block_on(updates.check(app.handle(), &source)));
        assert_eq!((progress(&updates), server.count("/a.exe")), (ready.clone(), 1));
        // A failed check does not take it away, and a newer one takes its place.
        server.give("/latest.json", "nothing");
        assert!(!block_on(updates.check(app.handle(), &source)));
        assert_eq!(progress(&updates), ready);
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        assert!(block_on(updates.check(app.handle(), &source)));
        let (update, installer) = updates.take_ready().unwrap();
        assert_eq!((update.version.as_str(), &installer[..]), ("1.4.0", INSTALLER));
        assert!(updates.take_ready().is_none());
        // After "Tell me first", only on request.
        let updates = with(Choice::Ask);
        block_on(updates.check(app.handle(), &source));
        assert!(updates.take_ready().is_none());
        assert!(block_on(updates.download(app.handle())));
        assert!(updates.take_ready().is_some());
    }

    #[test]
    fn a_wrong_update_is_refused() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        let other = KeyPair::generate_unencrypted_keypair().unwrap();
        server.give("/a.exe", INSTALLER);
        server.give("/changed.exe", &b"MZ made up."[..]);
        server.give("/other.exe", INSTALLER);
        server.give("/moved.exe", format!("to:http://localhost:{}/a.exe", server.port));
        server.give("/moves.exe", format!("to:{}", server.at("/a.exe")));
        let fails = |downloads: usize| {
            let updates = with(Choice::Auto);
            server.asked.lock().unwrap().clear();
            assert!(!block_on(updates.check(app.handle(), &source)));
            assert_eq!(progress(&updates), Progress::Failed);
            assert!(updates.take_ready().is_none());
            assert_eq!(server.asked.lock().unwrap().len(), 1 + downloads);
        };
        // Another key, a changed file, an old installer under a new number, and one that does not say its number.
        server.release(&other, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        fails(1);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/changed.exe"));
        fails(1);
        server.release(&keys, "1.3.0", Some("1.1.0"), server.at("/a.exe"));
        fails(1);
        server.release(&keys, "1.3.0", None, server.at("/a.exe"));
        fails(1);
        // Outside the releases, and passed on to another host.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/other.exe"));
        fails(0);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/moved.exe"));
        fails(1);
        // Passed on to an allowed one.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/moves.exe"));
        let updates = with(Choice::Auto);
        assert!(block_on(updates.check(app.handle(), &source)));
        assert!(updates.take_ready().is_some());
    }

    #[test]
    fn never_means_no_connection() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        let asked = || server.asked.lock().unwrap().len();
        let (updates, mut last) = (with(Choice::Never), None);
        block_on(updates.look_again(app.handle(), &source, &mut last));
        assert_eq!((asked(), last), (0, None));
        *updates.choice.lock().unwrap() = Choice::Auto;
        for _ in 0..2 {
            block_on(updates.look_again(app.handle(), &source, &mut last));
            assert_eq!(asked(), 1);
        }
    }

    #[test]
    fn heron_looks_once_a_day() {
        let now = SystemTime::now();
        let ago = |time| Some(now - time);
        assert!(is_due(None, now));
        assert!(!is_due(ago(DAY - TICK).map(|at| (at, true)), now));
        assert!(is_due(ago(DAY).map(|at| (at, true)), now));
        assert!(!is_due(ago(HOUR - TICK).map(|at| (at, false)), now));
        assert!(is_due(ago(HOUR).map(|at| (at, false)), now));
        assert!(is_due(Some((now + HOUR, true)), now));
    }

    #[test]
    fn the_settings_of_the_updater_are_strict() {
        let real: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &real["plugins"]["updater"];
        assert_eq!(updater["requireSignedVersion"], true);
        let list: Url = updater["endpoints"][0].as_str().unwrap().parse().unwrap();
        assert!(is_release(&list) && updater["endpoints"].as_array().unwrap().len() == 1);
        assert!(!updater.to_string().contains("dangerous") && updater["allowDowngrades"].is_null());
        // Until the owner makes the key, no build looks for updates.
        assert_eq!(
            Source::of(app().handle()).is_none(),
            updater["pubkey"].as_str().unwrap().is_empty()
        );
    }
}
