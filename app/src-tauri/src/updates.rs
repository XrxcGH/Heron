//! Keeps Heron up to date from its releases on GitHub. The window asks for each step, and cannot choose where an update comes from.

use heron_net::updates::{is_from_github, is_release, update_client};
use serde::{Deserialize, Serialize};
use std::{
    future::{poll_fn, Future},
    mem,
    pin::pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    task::Poll,
    thread,
    time::{Duration, SystemTime},
};
use tauri::{async_runtime::spawn, AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_updater::{Error, Update, UpdaterExt};
use tokio::{sync::Notify, time::sleep};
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
    /// Nothing was checked yet.
    #[default]
    Unknown,
    /// This build was not made for updates.
    Unable,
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
    /// Heron could not look for a newer version.
    Unchecked,
    /// The download broke off, or the signature is wrong.
    Broken {
        version: String,
    },
}

/// A newer version that is not here yet.
struct Found {
    update: Update,
    /// Whether the person asked for this version, so that it installs with every choice.
    asked: bool,
}

/// One that is here, with a signature that is right.
struct Ready {
    update: Update,
    installer: Vec<u8>,
    asked: bool,
}

#[derive(Default)]
pub struct Updates {
    choice: Mutex<Choice>,
    /// Wakes a download when the choice changes.
    changed: Notify,
    progress: Mutex<Progress>,
    found: Mutex<Option<Found>>,
    /// Stays until a newer one is here too.
    ready: Mutex<Option<Ready>>,
    /// When Heron last looked or downloaded, and whether that worked.
    last: Mutex<Option<(SystemTime, bool)>>,
    /// One check or download at a time.
    turn: tokio::sync::Mutex<()>,
    started: AtomicBool,
    quits: AtomicBool,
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
    /// `None` in a build that is not a release, such as one from a developer's own computer.
    fn of<R: Runtime>(app: &AppHandle<R>) -> Option<Source> {
        // Only the Build workflow sets this, on main.
        option_env!("HERON_UPDATES").filter(|on| *on == "on")?;
        Source::from_settings(app)
    }

    /// `None` until the owner has made the key.
    fn from_settings<R: Runtime>(app: &AppHandle<R>) -> Option<Source> {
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

    /// Whether the person wants this version without another question.
    fn wants(&self, asked: bool) -> bool {
        asked || *self.choice.lock().unwrap() == Choice::Auto
    }

    /// Looks for a newer version, and downloads it if the person wants that.
    async fn check<R: Runtime>(&self, app: &AppHandle<R>, source: &Source) {
        // The one that runs already gives the answer.
        let Ok(_turn) = self.turn.try_lock() else { return };
        // One that was found stays until there is an answer.
        let had = self.found.lock().unwrap().is_some() || self.ready.lock().unwrap().is_some();
        if !had {
            self.say(app, Progress::Checking);
        }
        let result = source.look(app).await;
        self.note(result.is_ok());
        match result {
            Ok(Some(update)) => {
                let version = update.version.clone();
                let ready = matches!(&*self.ready.lock().unwrap(), Some(ready) if ready.update.version == version);
                let found = matches!(&*self.found.lock().unwrap(), Some(found) if found.update.version == version);
                if !ready && !found {
                    *self.found.lock().unwrap() = Some(Found { update, asked: false });
                    self.say(app, Progress::Offered { version });
                }
                self.fetch(app).await;
            }
            // Also when the owner took one back.
            Ok(None) => {
                self.found.lock().unwrap().take();
                self.ready.lock().unwrap().take();
                self.say(app, Progress::Newest);
            }
            Err(_) if had => {}
            Err(_) => self.say(app, Progress::Unchecked),
        }
    }

    fn note(&self, worked: bool) {
        *self.last.lock().unwrap() = Some((SystemTime::now(), worked));
    }

    /// The person asked for the version that was found.
    async fn download<R: Runtime>(&self, app: &AppHandle<R>) {
        if let Some(found) = &mut *self.found.lock().unwrap() {
            found.asked = true;
        }
        let _turn = self.turn.lock().await;
        self.fetch(app).await;
    }

    /// Downloads the version that was found and checks its signature, if the person wants it.
    async fn fetch<R: Runtime>(&self, app: &AppHandle<R>) {
        let (update, asked) = match &*self.found.lock().unwrap() {
            Some(found) => (found.update.clone(), found.asked),
            None => return,
        };
        if !self.wants(asked) {
            return;
        }
        let version = update.version.clone();
        self.say(
            app,
            Progress::Downloading {
                version: version.clone(),
            },
        );
        let mut download = pin!(update.download(|_, _| {}, || {}));
        let mut unwanted = pin!(self.unwanted(asked));
        let result = poll_fn(|cx| match download.as_mut().poll(cx) {
            Poll::Ready(result) => Poll::Ready(Some(result)),
            Poll::Pending => unwanted.as_mut().poll(cx).map(|()| None),
        })
        .await;
        match result {
            Some(Ok(installer)) => {
                self.found.lock().unwrap().take();
                *self.ready.lock().unwrap() = Some(Ready {
                    update: update.clone(),
                    installer,
                    asked,
                });
                self.say(app, Progress::Ready { version });
            }
            Some(Err(_)) => {
                self.note(false);
                self.say(app, Progress::Broken { version });
            }
            None => self.say(app, Progress::Offered { version }),
        }
    }

    /// Ends when the person no longer wants a version.
    async fn unwanted(&self, asked: bool) {
        loop {
            let changed = self.changed.notified();
            if !self.wants(asked) {
                return;
            }
            changed.await;
        }
    }

    /// Drops what nobody asked for and the person no longer wants.
    fn settle<R: Runtime>(&self, app: &AppHandle<R>) {
        let choice = *self.choice.lock().unwrap();
        if choice == Choice::Auto {
            return;
        }
        let dropped = self.ready.lock().unwrap().take_if(|ready| !ready.asked);
        let next = {
            let mut found = self.found.lock().unwrap();
            let lost = choice == Choice::Never && found.take_if(|found| !found.asked).is_some();
            if dropped.is_none() && !lost {
                return;
            }
            if let (Choice::Ask, None, Some(ready)) = (choice, &*found, dropped) {
                *found = Some(Found {
                    update: ready.update,
                    asked: false,
                });
            }
            found.as_ref().map(|found| Progress::Offered {
                version: found.update.version.clone(),
            })
        };
        if choice == Choice::Never {
            // So that a change back looks again at once.
            *self.last.lock().unwrap() = None;
        }
        let ready = self.ready.lock().unwrap().as_ref().map(|ready| Progress::Ready {
            version: ready.update.version.clone(),
        });
        self.say(app, next.or(ready).unwrap_or_default());
    }

    fn set_choice(&self, choice: Choice) -> bool {
        let before = mem::replace(&mut *self.choice.lock().unwrap(), choice);
        self.changed.notify_waiters();
        before != choice
    }

    /// Follows a new choice, once the check or download that runs now has ended. The choice itself counts at once.
    async fn follow_choice<R: Runtime>(&self, app: &AppHandle<R>) {
        let _turn = self.turn.lock().await;
        self.settle(app);
        self.fetch(app).await;
    }

    /// Looks for a newer version by itself, if the person wants that and it is time.
    async fn look_again<R: Runtime>(&self, app: &AppHandle<R>, source: &Source) {
        let due = is_due(*self.last.lock().unwrap(), SystemTime::now());
        if due && *self.choice.lock().unwrap() != Choice::Never {
            self.check(app, source).await;
        }
    }

    /// The version to install now. A choice that was just made counts already.
    fn take_ready(&self) -> Option<Ready> {
        let mut ready = self.ready.lock().unwrap();
        ready.take_if(|ready| self.wants(ready.asked))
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
    loop {
        app.state::<Updates>().look_again(&app, &source).await;
        sleep(TICK).await;
    }
}

/// Tells Heron what the person chose in Settings, when the window opens and after each change.
#[tauri::command]
pub fn choose_updates(app: AppHandle, updates: State<Updates>, choice: Choice) -> Progress {
    let Some(source) = Source::of(&app) else {
        return Progress::Unable;
    };
    if updates.set_choice(choice) {
        let app = app.clone();
        spawn(async move { app.state::<Updates>().follow_choice(&app).await });
    }
    if !updates.started.swap(true, Ordering::Relaxed) {
        spawn(keep_checking(app.clone(), source));
    }
    updates.progress.lock().unwrap().clone()
}

/// The person asked, so this works with every choice.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle, updates: State<'_, Updates>) -> Result<(), ()> {
    if let Some(source) = Source::of(&app) {
        updates.check(&app, &source).await;
    }
    Ok(())
}

#[tauri::command]
pub async fn download_update(app: AppHandle, updates: State<'_, Updates>) -> Result<(), ()> {
    updates.download(&app).await;
    Ok(())
}

/// Starts the installer, which starts the new version.
#[tauri::command(async)]
pub fn restart_to_update(app: AppHandle, updates: State<Updates>) {
    if let Some(ready) = updates.take_ready() {
        let _ = ready.update.restart_after_install(true).install(ready.installer);
        // Only when the installer did not start. The updater has hidden the window and the tray icon by then, so this Heron starts again.
        app.restart();
    }
}

/// Stops Heron, and lets an update that is ready install itself. When Windows shuts down, this does not run, so nothing is installed.
pub fn quit(app: &AppHandle) {
    let updates = app.state::<Updates>();
    // A second click must not stop Heron before the installer runs.
    if updates.quits.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(ready) = updates.take_ready() else {
        return app.exit(0);
    };
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    let app = app.clone();
    // Windows can look at the installer for a while before it starts.
    thread::spawn(move || {
        let _ = ready.update.restart_after_install(false).install(ready.installer);
        app.exit(0);
    });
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
        time::Instant,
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
                    if path == "/slow.exe" {
                        // Its own thread, so that others are answered.
                        thread::spawn(move || (thread::sleep(SLOW), stream));
                        continue;
                    }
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
    /// How long the server takes for `/slow.exe`.
    const SLOW: Duration = Duration::from_secs(20);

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
            block_on(updates.check(app.handle(), &source));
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
        block_on(updates.check(app.handle(), &source));
        let ready = Progress::Ready {
            version: "1.3.0".into(),
        };
        assert_eq!(progress(&updates), ready);
        // Once is enough.
        block_on(updates.check(app.handle(), &source));
        assert_eq!((progress(&updates), server.count("/a.exe")), (ready.clone(), 1));
        // A failed check does not take it away, and a newer one takes its place.
        server.give("/latest.json", "nothing");
        block_on(updates.check(app.handle(), &source));
        assert_eq!(progress(&updates), ready);
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        // Also when its first download breaks off.
        server.release(&keys, "1.5.0", Some("1.5.0"), server.at("/gone.exe"));
        block_on(updates.check(app.handle(), &source));
        assert!(matches!(progress(&updates), Progress::Broken { .. }));
        let ready = updates.take_ready().unwrap();
        assert_eq!(
            (ready.update.version.as_str(), &ready.installer[..]),
            ("1.4.0", INSTALLER)
        );
        assert!(updates.take_ready().is_none());
        // After "Tell me first", only on request.
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        let updates = with(Choice::Ask);
        block_on(updates.check(app.handle(), &source));
        assert!(updates.take_ready().is_none());
        block_on(updates.download(app.handle()));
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
        let broken = Progress::Broken {
            version: "1.3.0".into(),
        };
        let fails = |downloads: usize| {
            let updates = with(Choice::Auto);
            server.asked.lock().unwrap().clear();
            block_on(updates.check(app.handle(), &source));
            let expected = if downloads == 0 {
                Progress::Unchecked
            } else {
                broken.clone()
            };
            assert_eq!(progress(&updates), expected);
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
        block_on(updates.check(app.handle(), &source));
        assert!(updates.take_ready().is_some());
    }

    #[test]
    fn never_means_no_connection_by_itself() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        let asked = || server.asked.lock().unwrap().len();
        let updates = with(Choice::Never);
        block_on(updates.look_again(app.handle(), &source));
        assert_eq!(asked(), 0);
        *updates.choice.lock().unwrap() = Choice::Auto;
        for _ in 0..2 {
            block_on(updates.look_again(app.handle(), &source));
            assert_eq!(asked(), 1);
        }
    }

    #[test]
    fn a_new_choice_counts_at_once() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.give("/slow.exe", INSTALLER);
        let offered = |version: &str| Progress::Offered {
            version: version.into(),
        };
        // Nobody asked for the one that is ready.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        for (choice, then) in [(Choice::Never, Progress::Unknown), (Choice::Ask, offered("1.3.0"))] {
            let updates = with(Choice::Auto);
            block_on(updates.check(app.handle(), &source));
            assert!(updates.set_choice(choice));
            // Even before Heron has followed it.
            assert!(updates.take_ready().is_none());
            block_on(updates.follow_choice(app.handle()));
            assert_eq!(progress(&updates), then);
            // Changed back, so Heron gets it again soon.
            updates.set_choice(Choice::Auto);
            block_on(updates.follow_choice(app.handle()));
            block_on(updates.look_again(app.handle(), &source));
            assert!(updates.take_ready().is_some(), "{choice:?}");
        }
        // One that the person asked for stays, and a later one is only offered.
        let updates = with(Choice::Ask);
        block_on(updates.check(app.handle(), &source));
        block_on(updates.download(app.handle()));
        updates.set_choice(Choice::Never);
        block_on(updates.follow_choice(app.handle()));
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
        server.asked.lock().unwrap().clear();
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert_eq!((progress(&updates), server.count("/a.exe")), (offered("1.4.0"), 0));
        assert_eq!(updates.take_ready().unwrap().update.version, "1.3.0");
        // In the middle of a check that takes a moment.
        let updates = with(Choice::Auto);
        thread::scope(|scope| {
            let handle = app.handle().clone();
            let (updates, source) = (&updates, &source);
            scope.spawn(move || block_on(updates.check(&handle, source)));
            while !matches!(progress(updates), Progress::Checking) && updates.last.lock().unwrap().is_none() {
                thread::sleep(Duration::from_millis(1));
            }
            updates.set_choice(Choice::Never);
            block_on(updates.follow_choice(app.handle()));
        });
        assert_eq!(progress(&updates), Progress::Unknown);
        // In the middle of a download that would take a long time.
        server.release(&keys, "1.5.0", Some("1.5.0"), server.at("/slow.exe"));
        for (choice, then) in [(Choice::Never, Progress::Unknown), (Choice::Ask, offered("1.5.0"))] {
            let updates = with(Choice::Auto);
            let start = Instant::now();
            thread::scope(|scope| {
                let handle = app.handle().clone();
                let (updates, source) = (&updates, &source);
                scope.spawn(move || block_on(updates.check(&handle, source)));
                while !matches!(progress(updates), Progress::Downloading { .. }) {
                    assert!(start.elapsed() < SLOW);
                    thread::sleep(Duration::from_millis(5));
                }
                updates.set_choice(choice);
                block_on(updates.follow_choice(app.handle()));
            });
            assert!(start.elapsed() < SLOW);
            assert_eq!(progress(&updates), then);
        }
    }

    #[test]
    fn an_offer_stays_until_there_is_an_answer() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let updates = with(Choice::Ask);
        block_on(updates.check(app.handle(), &source));
        let offered = progress(&updates);
        let worked = || updates.last.lock().unwrap().unwrap().1;
        server.give("/latest.json", "nothing");
        block_on(updates.check(app.handle(), &source));
        assert_eq!((progress(&updates), worked()), (offered, false));
        // A download that fails is tried again soon, not a day later.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert!(worked());
        block_on(updates.download(app.handle()));
        assert!(matches!(progress(&updates), Progress::Broken { .. }) && !worked());
        server.give("/a.exe", INSTALLER);
        block_on(updates.check(app.handle(), &source));
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
        // The owner took it back.
        server.release(&keys, "1.2.0", Some("1.2.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert_eq!(progress(&updates), Progress::Newest);
        assert!(updates.take_ready().is_none());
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
            Source::from_settings(app().handle()).is_none(),
            updater["pubkey"].as_str().unwrap().is_empty()
        );
    }
}
