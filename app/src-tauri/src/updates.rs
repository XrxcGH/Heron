//! Keeps Heron up to date from its releases on GitHub. The window asks for each step, and cannot choose where an update comes from.

use crate::{startup, storage, tray};
use heron_net::updates::{is_from_github, is_release, list, update_client};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env,
    fs::{self, File},
    future::{poll_fn, Future},
    io::Write,
    mem,
    path::{Path, PathBuf},
    pin::pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Mutex, OnceLock,
    },
    task::Poll,
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};
use tauri::{async_runtime::spawn, AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_updater::{Error, Update, Updater, UpdaterExt};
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
/// The most bytes of an installer, which stays in memory until it runs. A real one has a small part of this.
#[cfg(not(test))]
const MOST: u64 = 300 * 1024 * 1024;
#[cfg(test)]
const MOST: u64 = 1024 * 1024;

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
    /// The download broke off.
    Broken {
        version: String,
    },
    /// The signature is wrong, or the installer is far too large.
    Refused {
        version: String,
    },
    /// The installer did not start, so for a day Heron leaves this version alone.
    Unstarted {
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

impl Ready {
    /// Starts the installer, which ends Heron. This comes back only when it did not start.
    fn install(self, restart: bool) {
        let _ = self.update.restart_after_install(restart).install(self.installer);
    }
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
    /// When Heron last looked or downloaded, and how long it waits after that.
    last: Mutex<Option<(SystemTime, Duration)>>,
    /// Whether the last look worked.
    looked: AtomicBool,
    /// How often Heron has looked.
    looks: AtomicUsize,
    /// One check or download at a time.
    turn: tokio::sync::Mutex<()>,
    started: AtomicBool,
    /// Whether Heron is stopping already.
    quits: AtomicBool,
    /// The folder where a download waits for the next start. Without one, it stays in memory only.
    kept: OnceLock<PathBuf>,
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

    fn updater<R: Runtime>(&self, app: &AppHandle<R>) -> Result<Updater, Error> {
        let allowed = self.allowed;
        app.updater_builder()
            .pubkey(&self.key)
            .installer_arg(startup::SHOWN)
            .configure_client(move |client| update_client(client, allowed))
            .build()
    }

    async fn look<R: Runtime>(&self, app: &AppHandle<R>) -> Result<Option<Update>, Error> {
        let allowed = self.allowed;
        let updater = self.updater(app)?;
        // The updater would read a list of any size.
        let list = list(&self.list, allowed, CHECK_TIME)
            .await
            .ok_or(Error::ReleaseNotFound)?;
        let Some(mut update) = updater.restore_update(list)? else {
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
    pub fn keep_in(&self, folder: PathBuf) {
        let _ = self.kept.set(folder);
    }

    /// Deletes the download that was kept for the next start.
    fn forget(&self) {
        if let Some(folder) = self.kept.get() {
            let _ = fs::remove_file(folder.join(KEPT));
        }
    }

    /// Finds the download that an earlier run kept. It asks nobody, so this works with every choice and without a connection. Known limit: a
    /// version that was taken back still installs, if the person restarts or quits before Heron reads the list again.
    async fn restore<R: Runtime>(&self, app: &AppHandle<R>, source: &Source) {
        let Some(folder) = self.kept.get() else { return };
        let _turn = self.turn.lock().await;
        let _ = fs::remove_file(folder.join(PART));
        // A check that ran first knows more.
        if self.found.lock().unwrap().is_some() || self.ready.lock().unwrap().is_some() {
            return;
        }
        let Some((update, asked, installer)) = read_kept(app, source, folder) else {
            return self.forget();
        };
        let version = update.version.clone();
        if did_not_start(folder, &version) {
            *self.found.lock().unwrap() = Some(Found { update, asked: false });
            self.say(app, Progress::Unstarted { version });
        } else if self.wants(asked) {
            *self.ready.lock().unwrap() = Some(Ready {
                update,
                installer,
                asked,
            });
            self.say(app, Progress::Ready { version });
        } else {
            self.forget();
        }
    }

    fn say<R: Runtime>(&self, app: &AppHandle<R>, next: Progress) {
        *self.progress.lock().unwrap() = next.clone();
        let _ = app.emit_to("main", "update", next);
    }

    /// Whether the person wants this version without another question.
    fn wants(&self, asked: bool) -> bool {
        asked || *self.choice.lock().unwrap() == Choice::Auto
    }

    /// Looks for a newer version, and downloads it if the person wants that. Says whether Heron could look.
    async fn check<R: Runtime>(&self, app: &AppHandle<R>, source: &Source) -> bool {
        let looks = self.looks.load(Ordering::Relaxed);
        let _turn = self.turn.lock().await;
        // A look that ended in the meantime gives the answer. A download does not.
        if self.looks.load(Ordering::Relaxed) != looks {
            return self.looked.load(Ordering::Relaxed);
        }
        self.check_now(app, source).await
    }

    /// The same, for a caller whose turn it is.
    async fn check_now<R: Runtime>(&self, app: &AppHandle<R>, source: &Source) -> bool {
        // One that was found stays until there is an answer.
        let had = self.found.lock().unwrap().is_some() || self.ready.lock().unwrap().is_some();
        if !had {
            self.say(app, Progress::Checking);
        }
        let result = source.look(app).await;
        let looked = result.is_ok();
        self.looked.store(looked, Ordering::Relaxed);
        self.looks.fetch_add(1, Ordering::Relaxed);
        self.note(if looked { DAY } else { HOUR });
        match result {
            Ok(Some(update)) => {
                let version = update.version.clone();
                if self.is_new(update) {
                    self.fetch(app).await;
                } else {
                    self.say(app, Progress::Ready { version });
                }
            }
            // Also when the owner took one back.
            Ok(None) => {
                self.found.lock().unwrap().take();
                self.ready.lock().unwrap().take();
                self.forget();
                self.say(app, Progress::Newest);
            }
            Err(_) if had => {}
            Err(_) => self.say(app, Progress::Unchecked),
        }
        looked
    }

    /// Whether the listed version is not here yet. The list always counts, so one that the owner took back or corrected is dropped.
    fn is_new(&self, update: Update) -> bool {
        let (mut ready, mut found) = (self.ready.lock().unwrap(), self.found.lock().unwrap());
        let same = |other: &Update| other.version == update.version;
        if matches!(&*ready, Some(ready) if same(&ready.update) && ready.update.signature == update.signature) {
            *found = None;
            return false;
        }
        let asked = matches!(&*ready, Some(ready) if ready.asked && same(&ready.update))
            || matches!(&*found, Some(found) if found.asked && same(&found.update));
        let back = |other: &Update| Version::parse(&other.version).ok() >= Version::parse(&update.version).ok();
        // The kept download goes too when the list went back, or its entry was corrected.
        let dropped = ready.take_if(|ready| back(&ready.update)).is_some();
        let other = |found: &Found| back(&found.update) && found.update.signature != update.signature;
        if dropped || found.as_ref().is_some_and(other) {
            self.forget();
        }
        *found = Some(Found { update, asked });
        true
    }

    fn note(&self, wait: Duration) {
        *self.last.lock().unwrap() = Some((SystemTime::now(), wait));
    }

    /// The person asked for the version that was found.
    async fn download<R: Runtime>(&self, app: &AppHandle<R>) {
        if let Some(found) = &mut *self.found.lock().unwrap() {
            found.asked = true;
        }
        // The person wants it now, also when its installer did not start a moment ago.
        if let Some(folder) = self.kept.get() {
            let _ = fs::remove_file(folder.join(FAILED));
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
        let version = update.version.clone();
        if !asked && self.kept.get().is_some_and(|folder| did_not_start(folder, &version)) {
            return self.say(app, Progress::Unstarted { version });
        }
        if !self.wants(asked) {
            return self.say(app, Progress::Offered { version });
        }
        self.say(
            app,
            Progress::Downloading {
                version: version.clone(),
            },
        );
        let (mut size, large) = (0, AtomicBool::new(false));
        let count = |more: usize, stated: Option<u64>| {
            size += more as u64;
            if size.max(stated.unwrap_or(0)) > MOST {
                large.store(true, Ordering::Relaxed);
            }
        };
        let mut download = pin!(update.download(count, || {}));
        let mut unwanted = pin!(self.unwanted(asked));
        let result = poll_fn(|cx| {
            let result = download.as_mut().poll(cx);
            if large.load(Ordering::Relaxed) {
                return Poll::Ready(Some(Err(Error::InvalidUpdaterFormat)));
            }
            match result {
                Poll::Ready(result) => Poll::Ready(Some(result)),
                Poll::Pending => unwanted.as_mut().poll(cx).map(|()| None),
            }
        })
        .await;
        match result {
            Some(Ok(installer)) => {
                if let Some(folder) = self.kept.get() {
                    keep(folder, &update, asked, &installer);
                }
                self.found.lock().unwrap().take();
                *self.ready.lock().unwrap() = Some(Ready {
                    update: update.clone(),
                    installer,
                    asked,
                });
                self.say(app, Progress::Ready { version });
            }
            Some(Err(Error::Reqwest(_) | Error::Network(_))) => {
                self.note(HOUR);
                self.say(app, Progress::Broken { version });
            }
            // Another try soon would bring the same.
            Some(Err(_)) => {
                self.note(DAY);
                self.say(app, Progress::Refused { version });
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
        if dropped.is_some() {
            self.forget();
        }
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
        let wanted = || {
            let due = is_due(*self.last.lock().unwrap(), SystemTime::now());
            due && *self.choice.lock().unwrap() != Choice::Never
        };
        if !wanted() {
            return;
        }
        let _turn = self.turn.lock().await;
        // The choice can be another one after the wait, and a look can have ended in the meantime.
        if wanted() {
            self.check_now(app, source).await;
        }
    }

    /// The version to install now. A choice that was just made counts already.
    fn take_ready(&self) -> Option<Ready> {
        let mut ready = self.ready.lock().unwrap();
        ready.take_if(|ready| self.wants(ready.asked))
    }

    /// Starts to stop Heron, and gives the version to install first. `None` when Heron is stopping already, because a second click must not
    /// end it before the installer runs.
    fn stop(&self) -> Option<Option<Ready>> {
        let first = !self.quits.swap(true, Ordering::Relaxed);
        first.then(|| self.take_ready())
    }

    /// The same, but Heron keeps running when there is nothing to install.
    fn stop_to_update(&self) -> Option<Ready> {
        let ready = self.stop()?;
        if ready.is_none() {
            self.quits.store(false, Ordering::Relaxed);
        }
        ready
    }

    /// Installs the version that is ready. `install` comes back only when the installer did not start, and `again` starts this Heron again.
    fn restart(&self, install: impl FnOnce(Ready, bool), again: impl FnOnce()) {
        if let Some(ready) = self.stop_to_update() {
            let version = ready.update.version.clone();
            install(ready, true);
            note_failure(self.kept.get(), &version);
            again();
        }
    }

    /// Stops Heron with `exit`, and installs the version that is ready first. Gives the thread that does this.
    fn quit(
        &self,
        hide: impl FnOnce(),
        install: impl FnOnce(Ready, bool) + Send + 'static,
        exit: impl FnOnce() + Send + 'static,
    ) -> Option<JoinHandle<()>> {
        let Some(ready) = self.stop()? else {
            exit();
            return None;
        };
        hide();
        let (folder, version) = (self.kept.get().cloned(), ready.update.version.clone());
        // Windows can look at the installer for a while before it starts.
        Some(thread::spawn(move || {
            install(ready, false);
            note_failure(folder.as_ref(), &version);
            exit();
        }))
    }
}

/// Whether it is time to look again. A clock that was set back counts too.
fn is_due(last: Option<(SystemTime, Duration)>, now: SystemTime) -> bool {
    let Some((last, wait)) = last else {
        return true;
    };
    now.duration_since(last).map_or(true, |passed| passed >= wait)
}

/// Deletes the installers that earlier updates left, each in a folder of its own that the updater named. One that still runs stays.
fn delete_old_installers(temp: &Path, app: &str) {
    for folder in fs::read_dir(temp).into_iter().flatten().flatten() {
        let name = folder.file_name();
        let Some((version, end)) = name
            .to_str()
            .and_then(|name| name.strip_prefix(app)?.strip_prefix('-')?.rsplit_once("-updater-"))
        else {
            continue;
        };
        let made_up = end.len() == 6 && end.chars().all(|c| c.is_ascii_alphanumeric());
        if made_up && Version::parse(version).is_ok() && folder.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = fs::remove_file(folder.path().join(format!("{app}-{version}-installer.exe")));
            // Works only when nothing else is in it.
            let _ = fs::remove_dir(folder.path());
        }
    }
}

/// The files in the folder of `Updates::kept`: a download, one that is still being written, and the version whose installer did not start.
const KEPT: &str = "update";
const PART: &str = "update.part";
const FAILED: &str = "failed";

/// Keeps a download for the next start: one line about it, and then the installer. Without room for it, it stays in memory only.
fn keep(folder: &Path, update: &Update, asked: bool, installer: &[u8]) {
    let (part, file) = (folder.join(PART), folder.join(KEPT));
    let about = json!({ "list": update.raw_json, "asked": asked }).to_string();
    let written = fs::create_dir_all(folder)
        .and_then(|()| File::create(&part))
        .and_then(|mut out| {
            out.write_all(about.as_bytes())?;
            out.write_all(b"\n")?;
            out.write_all(installer)?;
            out.sync_all()
        })
        .and_then(|()| fs::rename(&part, &file));
    if written.is_err() {
        let _ = fs::remove_file(part);
        let _ = fs::remove_file(file);
    }
}

/// The download that was kept, if it is still a newer version with a right signature. Nothing on disk is trusted: the same key and rules
/// count as for a download, and they check the very bytes that install later.
fn read_kept<R: Runtime>(app: &AppHandle<R>, source: &Source, folder: &Path) -> Option<(Update, bool, Vec<u8>)> {
    let file = folder.join(KEPT);
    // The installer, and a list that is never this long.
    if fs::metadata(&file).ok()?.len() > MOST + 128 * 1024 {
        return None;
    }
    let mut installer = fs::read(file).ok()?;
    let end = installer.iter().position(|&byte| byte == b'\n')?;
    let about: Value = serde_json::from_slice(&installer[..end]).ok()?;
    installer.drain(..=end);
    let mut update = source.updater(app).ok()?.restore_update(about["list"].clone()).ok()??;
    update.timeout = Some(DOWNLOAD_TIME);
    let right = (source.release)(&update.download_url) && update.verify(&installer).is_ok();
    right.then(|| (update, about["asked"] == true, installer))
}

/// Remembers, also for the next start, that the installer of this version did not start.
fn note_failure(folder: Option<&PathBuf>, version: &str) {
    if let Some(folder) = folder {
        let _ = fs::create_dir_all(folder).and_then(|()| fs::write(folder.join(FAILED), version));
    }
}

/// Whether the installer of this version did not start, less than a day ago.
fn did_not_start(folder: &Path, version: &str) -> bool {
    let file = folder.join(FAILED);
    fs::read_to_string(&file).is_ok_and(|failed| failed == version)
        && fs::metadata(file)
            .and_then(|about| about.modified())
            .is_ok_and(|at| !is_due(Some((at, DAY)), SystemTime::now()))
}

async fn keep_checking<R: Runtime>(app: AppHandle<R>, source: Source) {
    app.state::<Updates>().restore(&app, &source).await;
    sleep(AFTER_START).await;
    delete_old_installers(&env::temp_dir(), &app.package_info().name);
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

/// The person asked, so this works with every choice. Says whether Heron could look, because an offer stays when it could not.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle, updates: State<'_, Updates>) -> Result<bool, ()> {
    Ok(match Source::of(&app) {
        Some(source) => updates.check(&app, &source).await,
        None => true,
    })
}

#[tauri::command]
pub async fn download_update(app: AppHandle, updates: State<'_, Updates>) -> Result<(), ()> {
    updates.download(&app).await;
    Ok(())
}

/// Starts the installer, which starts the new version.
#[tauri::command(async)]
pub fn restart_to_update(app: AppHandle, updates: State<Updates>) {
    // The updater has hidden the window and the tray icon by the time that an installer fails.
    let install = |ready: Ready, restart: bool| {
        // The installer ends Heron at once. The window is kept on the main thread, and this one waits for it.
        let (tell, told) = mpsc::channel();
        let handle = app.clone();
        let kept = app.run_on_main_thread(move || {
            tray::keep_window(&handle);
            let _ = tell.send(());
        });
        if kept.is_ok() {
            let _ = told.recv();
        }
        storage::close(&app);
        ready.install(restart);
    };
    updates.restart(install, || {
        startup::restart_with_window(true);
        app.restart()
    });
}

/// Stops Heron, and lets an update that is ready install itself. When Windows shuts down, this does not run, so nothing is installed.
pub fn quit(app: &AppHandle) {
    let hide = || {
        tray::hide(app);
    };
    let (handle, closing) = (app.clone(), app.clone());
    let install = move |ready: Ready, restart: bool| {
        storage::close(&closing);
        ready.install(restart);
    };
    app.state::<Updates>().quit(hide, install, move || handle.exit(0));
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
        path::PathBuf,
        sync::Arc,
        time::Instant,
    };
    use tauri::{
        async_runtime::block_on,
        test::{mock_builder, mock_context, noop_assets, MockRuntime},
        App, Listener,
    };
    use tokio::{runtime, time::Instant as TestInstant};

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
                    if path == "/endless.exe" {
                        // It never says how long it is.
                        let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                        while stream.write_all(&[0; 1 << 16]).is_ok() {}
                        continue;
                    }
                    let head = match &answer {
                        Some(_) if path == "/error.json" => "500 Internal Server Error".into(),
                        Some((_, body)) => match body.strip_prefix(b"to:") {
                            Some(to) => format!("302 Found\r\nLocation: {}", String::from_utf8_lossy(to)),
                            None => "200 OK".into(),
                        },
                        None => "404 Not Found".into(),
                    };
                    let body = answer.map(|(_, body)| body).unwrap_or_default();
                    // This one says far too much, and then breaks off.
                    let length = if path == "/huge.exe" {
                        MOST as usize + 1
                    } else {
                        body.len()
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {head}\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n"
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
        app_named("Heron")
    }

    fn app_named(name: &str) -> App<MockRuntime> {
        let mut context = mock_context(noop_assets());
        let real: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = real["plugins"]["updater"].clone();
        context.config_mut().plugins.0.insert("updater".into(), updater);
        context.package_info_mut().version = "1.2.0".parse().unwrap();
        context.package_info_mut().name = name.into();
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

    /// A Heron that keeps its downloads in `folder`, as each start of one does.
    fn keeping(choice: Choice, folder: &Path) -> Updates {
        Updates {
            kept: folder.to_path_buf().into(),
            ..with(choice)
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
        let refused = Progress::Refused {
            version: "1.3.0".into(),
        };
        // A wrong one is not asked for again within the hour.
        let fails = |expected: &Progress, downloads: usize, wait: Duration| {
            let updates = with(Choice::Auto);
            server.asked.lock().unwrap().clear();
            block_on(updates.check(app.handle(), &source));
            assert_eq!(progress(&updates), *expected);
            assert_eq!(updates.last.lock().unwrap().unwrap().1, wait);
            assert!(updates.take_ready().is_none());
            assert_eq!(server.asked.lock().unwrap().len(), 1 + downloads);
        };
        // Another key, a changed file, an old installer under a new number, and one that does not say its number.
        server.release(&other, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        fails(&refused, 1, DAY);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/changed.exe"));
        fails(&refused, 1, DAY);
        server.release(&keys, "1.3.0", Some("1.1.0"), server.at("/a.exe"));
        fails(&refused, 1, DAY);
        server.release(&keys, "1.3.0", None, server.at("/a.exe"));
        fails(&refused, 1, DAY);
        // Far too large, by what the server says and by what it sends.
        server.give("/huge.exe", INSTALLER);
        for path in ["/huge.exe", "/endless.exe"] {
            server.release(&keys, "1.3.0", Some("1.3.0"), server.at(path));
            fails(&refused, 1, DAY);
        }
        // Outside the releases, and passed on to another host.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/other.exe"));
        fails(&Progress::Unchecked, 0, HOUR);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/moved.exe"));
        fails(&broken, 1, HOUR);
        // Passed on without an end.
        server.give("/round.exe", format!("to:{}", server.at("/round.exe")));
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/round.exe"));
        fails(&broken, 6, HOUR);
        // Passed on to an allowed one.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/moves.exe"));
        let updates = with(Choice::Auto);
        block_on(updates.check(app.handle(), &source));
        assert!(updates.take_ready().is_some());
        // The next place does not learn where the request came from.
        let asked = server.asked.lock().unwrap();
        assert!(asked.iter().all(|request| !request.contains("referer:")), "{asked:?}");
    }

    #[test]
    fn a_list_that_is_far_too_long_or_an_error_is_refused() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let mut source = source(&server, &keys);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let list = server.pages.lock().unwrap()[0].1.clone();
        for (spaces, then) in [
            (
                0,
                Progress::Offered {
                    version: "1.3.0".into(),
                },
            ),
            (64 * 1024, Progress::Unchecked),
        ] {
            server.give("/latest.json", [list.clone(), vec![b' '; spaces]].concat());
            let updates = with(Choice::Ask);
            block_on(updates.check(app.handle(), &source));
            assert_eq!(progress(&updates), then);
        }
        server.give("/error.json", list);
        source.list = server.at("/error.json").parse().unwrap();
        assert!(block_on(source.look(app.handle())).is_err());
    }

    #[test]
    fn a_silent_server_is_given_up_on() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let mut source = source(&server, &keys);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/slow.exe"));
        let update = block_on(source.look(app.handle())).unwrap().unwrap();
        assert_eq!(update.timeout, Some(DOWNLOAD_TIME));
        source.list = server.at("/slow.exe").parse().unwrap();
        // This clock jumps ahead whenever everything waits.
        let mut clock = runtime::Builder::new_current_thread();
        clock.enable_all().start_paused(true).build().unwrap().block_on(async {
            let start = TestInstant::now();
            assert!(list(&source.list, source.allowed, TICK / 6).await.is_none());
            assert!(start.elapsed() < CHECK_TIME);
            assert!(source.look(app.handle()).await.is_err());
            assert!(update.download(|_, _| {}, || {}).await.is_err());
            assert!(start.elapsed() < 3 * CHECK_TIME, "{:?}", start.elapsed());
        });
    }

    #[test]
    fn a_version_that_was_taken_back_is_never_installed() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        let offered = Progress::Offered {
            version: "1.3.0".into(),
        };
        let broken = Progress::Broken {
            version: "1.3.0".into(),
        };
        for (choice, path, then) in [(Choice::Auto, "/gone.exe", broken), (Choice::Ask, "/a.exe", offered)] {
            // Ten is more than three.
            server.release(&keys, "1.10.0", Some("1.10.0"), server.at("/a.exe"));
            let updates = with(choice);
            block_on(updates.check(app.handle(), &source));
            block_on(updates.download(app.handle()));
            assert!(matches!(progress(&updates), Progress::Ready { .. }));
            // The list is back at one that is still newer than this Heron.
            server.release(&keys, "1.3.0", Some("1.3.0"), server.at(path));
            block_on(updates.check(app.handle(), &source));
            assert_eq!(progress(&updates), then);
            assert!(updates.take_ready().is_none(), "{choice:?}");
        }
        // One that was only offered goes too, and the older one that is here is ready again.
        let updates = with(Choice::Ask);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        block_on(updates.download(app.handle()));
        let list = server.pages.lock().unwrap().last().unwrap().1.clone();
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert!(matches!(progress(&updates), Progress::Offered { .. }));
        server.give("/latest.json", list);
        block_on(updates.check(app.handle(), &source));
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
        assert!(updates.found.lock().unwrap().is_none());
        assert_eq!(updates.take_ready().unwrap().update.version, "1.3.0");
    }

    #[test]
    fn a_corrected_entry_counts_at_once() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        // One that the person asked for still installs without another question.
        for choice in [Choice::Auto, Choice::Ask] {
            let updates = with(choice);
            server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/gone.exe"));
            block_on(updates.check(app.handle(), &source));
            block_on(updates.download(app.handle()));
            assert!(matches!(progress(&updates), Progress::Broken { .. }));
            server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
            block_on(updates.check(app.handle(), &source));
            assert!(matches!(progress(&updates), Progress::Ready { .. }), "{choice:?}");
            // Also when the wrong one is here already.
            server.release(&keys, "1.3.0", Some("1.3.0+2"), server.at("/a.exe"));
            block_on(updates.check(app.handle(), &source));
            assert!(matches!(progress(&updates), Progress::Refused { .. }), "{choice:?}");
            assert!(updates.take_ready().is_none());
        }
    }

    #[test]
    fn a_failed_look_says_so_although_an_offer_stays() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let updates = with(Choice::Ask);
        assert!(block_on(updates.check(app.handle(), &source)));
        // The person asks while Heron looks by itself, and both get the one answer.
        let list = server.pages.lock().unwrap()[0].1.clone();
        server.asked.lock().unwrap().clear();
        server.give("/latest.json", "nothing");
        let (first, second) = block_on(async {
            tokio::join!(
                updates.check(app.handle(), &source),
                updates.check(app.handle(), &source)
            )
        });
        assert!(!first && !second);
        assert_eq!(server.count("/latest.json"), 1);
        assert!(matches!(progress(&updates), Progress::Offered { .. }));
        // A download that runs is no answer, so Heron looks after it.
        server.give("/a.exe", INSTALLER);
        server.give("/latest.json", list);
        let ((), looked) =
            block_on(async { tokio::join!(updates.download(app.handle()), updates.check(app.handle(), &source)) });
        assert!(looked);
        assert_eq!((server.count("/latest.json"), server.count("/a.exe")), (2, 1));
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
    }

    #[test]
    fn an_automatic_update_is_not_offered_first() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let said = Arc::<Mutex<Vec<String>>>::default();
        let log = said.clone();
        app.listen_any("update", move |event| {
            let progress: Value = serde_json::from_str(event.payload()).unwrap();
            log.lock().unwrap().push(progress["is"].as_str().unwrap().into());
        });
        block_on(with(Choice::Auto).check(app.handle(), &source));
        assert_eq!(*said.lock().unwrap(), ["checking", "downloading", "ready"]);
    }

    #[test]
    fn heron_stops_only_once() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let ready = || {
            let updates = with(Choice::Auto);
            block_on(updates.check(app.handle(), &source));
            updates
        };
        // A second click on Quit, also after Restart to update, does not end Heron before the installer runs.
        let updates = ready();
        assert!(updates.stop().unwrap().is_some());
        assert!(updates.stop().is_none() && updates.stop_to_update().is_none());
        let updates = ready();
        let taken = updates.stop_to_update().unwrap();
        assert!(updates.stop().is_none());
        // An installer that does not start comes back, so that Heron can start again or end.
        for restart in [true, false] {
            Ready {
                update: taken.update.clone(),
                installer: b"changed".to_vec(),
                asked: false,
            }
            .install(restart);
        }
        // The new version starts only after Restart to update. When the installer comes back, Heron starts again or ends.
        let said = Arc::<Mutex<Vec<String>>>::default();
        let installs = || {
            let said = said.clone();
            move |ready: Ready, restart| said.lock().unwrap().push(format!("{} {restart}", ready.update.version))
        };
        let says = |words: &'static str| {
            let said = said.clone();
            move || said.lock().unwrap().push(words.into())
        };
        let all = || mem::take(&mut *said.lock().unwrap());
        let updates = ready();
        updates.restart(
            |ready, restart| {
                // Quit in the meantime does nothing.
                assert!(updates.quit(says("hide"), installs(), says("exit")).is_none());
                installs()(ready, restart);
            },
            says("again"),
        );
        assert_eq!(all(), ["1.3.0 true", "again"]);
        let quit = ready().quit(says("hide"), installs(), says("exit"));
        quit.unwrap().join().unwrap();
        assert_eq!(all(), ["hide", "1.3.0 false", "exit"]);
        let updates = with(Choice::Auto);
        updates.restart(installs(), says("again"));
        assert!(all().is_empty());
        assert!(updates.quit(says("hide"), installs(), says("exit")).is_none());
        assert_eq!(all(), ["exit"]);
        // With nothing to install, Restart to update does nothing, and Quit ends Heron.
        let updates = with(Choice::Auto);
        assert!(updates.stop_to_update().is_none());
        assert!(updates.stop().unwrap().is_none());
    }

    /// A folder that a test made, which goes when the test ends.
    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn heron_cleans_up_and_looks_soon_after_it_starts() {
        let (server, keys) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap());
        let source = source(&server, &keys);
        // A name that nobody has, because this looks in the real temporary folder.
        let name = format!("heron-test-{}-{}", std::process::id(), server.port);
        let app = app_named(&name);
        app.manage(with(Choice::Auto));
        let old = Folder(env::temp_dir().join(format!("{name}-1.3.0-updater-a1B2c3")));
        fs::create_dir(&old.0).unwrap();
        fs::write(old.0.join(format!("{name}-1.3.0-installer.exe")), "x").unwrap();
        let mut clock = runtime::Builder::new_current_thread();
        clock.enable_all().start_paused(true).build().unwrap().block_on(async {
            let _ = tokio::time::timeout(5 * TICK, keep_checking(app.handle().clone(), source)).await;
        });
        assert!(!old.0.exists());
        assert!(app.state::<Updates>().last.lock().unwrap().is_some());
    }

    #[test]
    fn only_the_installers_of_heron_are_deleted() {
        let port = Server::new().port;
        let temp = Folder(env::temp_dir().join(format!("heron-test-{}-{port}", std::process::id())));
        let make = |folder: &str, file: &str| {
            fs::create_dir_all(temp.0.join(folder)).unwrap();
            fs::write(temp.0.join(folder).join(file), "x").unwrap();
        };
        let old = [
            ("Heron-1.3.0-updater-a1B2c3", "Heron-1.3.0-installer.exe"),
            (
                "Heron-0.1.0-alpha.2-updater-a1B2c3",
                "Heron-0.1.0-alpha.2-installer.exe",
            ),
        ];
        let others = [
            ("Heron-1.3.0-updater-a1B2c", "Heron-1.3.0-installer.exe"),
            ("Heron-1.3.0-updater-a1B2.3", "Heron-1.3.0-installer.exe"),
            ("Heron-new-updater-a1B2c3", "Heron-new-installer.exe"),
            ("Heron-1.3.0-a1B2c3", "Heron-1.3.0-installer.exe"),
            ("Heronry-1.3.0-updater-a1B2c3", "Heronry-1.3.0-installer.exe"),
            ("Other-1.3.0-updater-a1B2c3", "Other-1.3.0-installer.exe"),
            ("Heron-1.4.0-updater-a1B2c3", "notes.txt"),
        ];
        for (folder, file) in old.iter().chain(&others) {
            make(folder, file);
        }
        let empty = temp.0.join("Other-1.4.0-updater-a1B2c3");
        fs::create_dir(&empty).unwrap();
        delete_old_installers(&temp.0, "Heron");
        assert!(empty.exists());
        for (folder, _) in old {
            assert!(!temp.0.join(folder).exists(), "{folder}");
        }
        for (folder, file) in others {
            assert!(temp.0.join(folder).join(file).exists(), "{folder}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_cleanup_does_not_follow_a_junction() {
        let port = Server::new().port;
        let temp = Folder(env::temp_dir().join(format!("heron-test-{}-{port}", std::process::id())));
        let (link, file) = ("Heron-1.3.0-updater-a1B2c3", "Heron-1.3.0-installer.exe");
        fs::create_dir_all(temp.0.join("elsewhere")).unwrap();
        fs::write(temp.0.join("elsewhere").join(file), "x").unwrap();
        // Names without a path, so nothing in them needs quotes.
        let made = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J", link, "elsewhere"])
            .current_dir(&temp.0)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let link = temp.0.join(link);
        assert!(fs::read_link(&link).is_ok() && link.join(file).exists());
        delete_old_installers(&temp.0, "Heron");
        assert!(temp.0.join("elsewhere").join(file).exists());
        assert!(fs::read_link(&link).is_ok());
        // Only the junction itself, before the folder goes.
        fs::remove_dir(&link).unwrap();
    }

    /// Whether Heron can read a public key. A signature by another key must fail because of the key, and not before.
    fn can_read(key: &str) -> bool {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let mut source = source(&server, &keys);
        source.key = key.into();
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let update = block_on(source.look(app.handle())).unwrap().unwrap();
        format!("{:?}", update.verify(INSTALLER)).contains("UnexpectedKeyId")
    }

    #[test]
    fn heron_can_read_its_own_key() {
        let keys = KeyPair::generate_unencrypted_keypair().unwrap();
        let key = BASE64_STANDARD.encode(keys.pk.to_box().unwrap().to_string());
        assert!(can_read(&key));
        for wrong in [format!("{key}\n"), format!(" {key}"), key[1..].into(), String::new()] {
            assert!(!can_read(&wrong), "{wrong:?}");
        }
        let real: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let real = real["plugins"]["updater"]["pubkey"].as_str().unwrap();
        assert!(real.is_empty() || can_read(real));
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
    fn a_check_that_waits_follows_the_choice() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        for (choice, by_itself) in [(Choice::Never, 0), (Choice::Ask, 1), (Choice::Auto, 1)] {
            for (person, expected) in [(false, by_itself), (true, 1)] {
                let updates = with(Choice::Auto);
                server.asked.lock().unwrap().clear();
                block_on(async {
                    // Stands for a download that runs.
                    let turn = updates.turn.lock().await;
                    let check = async {
                        if person {
                            assert!(updates.check(app.handle(), &source).await);
                        } else {
                            updates.look_again(app.handle(), &source).await;
                        }
                    };
                    // The check is polled first, so it waits already when the choice changes.
                    tokio::join!(biased; check, async {
                        updates.set_choice(choice);
                        drop(turn);
                    });
                });
                assert_eq!(server.count("/latest.json"), expected, "{choice:?} {person}");
            }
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
        // Changed there and back before Heron followed, so nothing is lost.
        let updates = with(Choice::Auto);
        block_on(updates.check(app.handle(), &source));
        let downloads = server.count("/a.exe");
        block_on(updates.follow_choice(app.handle()));
        assert!(updates.take_ready().is_some() && server.count("/a.exe") == downloads);
        // One that the person asked for is downloaded with every choice, also when the first try broke off.
        let updates = with(Choice::Ask);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/late.exe"));
        block_on(updates.check(app.handle(), &source));
        block_on(updates.download(app.handle()));
        server.give("/late.exe", INSTALLER);
        updates.set_choice(Choice::Never);
        block_on(updates.follow_choice(app.handle()));
        assert!(updates.take_ready().is_some());
        // One that the person asked for stays, and a later one is only offered.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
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
        // Also when the one that the person asked for never arrived.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/gone.exe"));
        let updates = with(Choice::Ask);
        block_on(updates.check(app.handle(), &source));
        block_on(updates.download(app.handle()));
        assert!(matches!(progress(&updates), Progress::Broken { .. }));
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert_eq!((progress(&updates), server.count("/a.exe")), (offered("1.4.0"), 0));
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
        let wait = || updates.last.lock().unwrap().unwrap().1;
        server.give("/latest.json", "nothing");
        block_on(updates.check(app.handle(), &source));
        assert_eq!((progress(&updates), wait()), (offered, HOUR));
        // A download that fails is tried again soon, not a day later.
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert_eq!(wait(), DAY);
        block_on(updates.download(app.handle()));
        assert!(matches!(progress(&updates), Progress::Broken { .. }) && wait() == HOUR);
        // A wrong one is not, also after a wait that was short.
        server.give("/a.exe", &b"MZ changed"[..]);
        block_on(updates.download(app.handle()));
        assert!(matches!(progress(&updates), Progress::Refused { .. }) && wait() == DAY);
        server.give("/a.exe", INSTALLER);
        block_on(updates.check(app.handle(), &source));
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
        // The owner took it back.
        server.release(&keys, "1.2.0", Some("1.2.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        assert_eq!(progress(&updates), Progress::Newest);
        assert!(updates.take_ready().is_none());
        // Also one that was only offered.
        let updates = with(Choice::Ask);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        server.release(&keys, "1.2.0", Some("1.2.0"), server.at("/a.exe"));
        block_on(updates.check(app.handle(), &source));
        block_on(updates.download(app.handle()));
        assert_eq!(progress(&updates), Progress::Newest);
    }

    #[test]
    fn a_download_waits_for_the_next_start() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let folder = tempfile::tempdir().unwrap();
        let start = |choice| {
            let updates = keeping(choice, folder.path());
            block_on(updates.restore(app.handle(), &source));
            updates
        };
        // Windows shuts down, so nothing installs it.
        block_on(start(Choice::Auto).check(app.handle(), &source));
        server.asked.lock().unwrap().clear();
        let updates = start(Choice::Auto);
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
        assert!(server.asked.lock().unwrap().is_empty());
        block_on(updates.check(app.handle(), &source));
        assert_eq!((server.count("/latest.json"), server.count("/a.exe")), (1, 0));
        assert_eq!(&updates.take_ready().unwrap().installer[..], INSTALLER);
        // One that the person asked for still installs with every choice.
        let updates = keeping(Choice::Ask, folder.path());
        block_on(updates.check(app.handle(), &source));
        block_on(updates.download(app.handle()));
        assert!(start(Choice::Never).take_ready().is_some());
        // One that nobody asked for goes, when the choice does not want it.
        for choice in [Choice::Never, Choice::Ask] {
            block_on(keeping(Choice::Auto, folder.path()).check(app.handle(), &source));
            assert!(start(choice).take_ready().is_none(), "{choice:?}");
            assert!(!folder.path().join(KEPT).exists(), "{choice:?}");
        }
    }

    #[test]
    fn what_was_kept_is_checked_again() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(KEPT);
        let keep = || {
            block_on(keeping(Choice::Auto, folder.path()).check(app.handle(), &source));
            fs::read_to_string(&file).unwrap()
        };
        let refused = |source: &Source| {
            let updates = keeping(Choice::Auto, folder.path());
            block_on(updates.restore(app.handle(), source));
            updates.take_ready().is_none() && !file.exists()
        };
        let kept = keep();
        assert!(!refused(&source));
        // Changed, cut short, and not newer than this Heron.
        for wrong in [format!("{kept}."), kept[..10].into(), kept.replace("1.3.0", "1.2.0")] {
            fs::write(&file, &wrong).unwrap();
            assert!(refused(&source), "{wrong}");
        }
        // Signed with another key, and from outside the releases.
        let other = KeyPair::generate_unencrypted_keypair().unwrap();
        keep();
        assert!(refused(&Source {
            key: BASE64_STANDARD.encode(other.pk.to_box().unwrap().to_string()),
            ..source.clone()
        }));
        keep();
        assert!(refused(&Source {
            release: |_| false,
            ..source.clone()
        }));
        fs::write(folder.path().join(PART), "MZ half").unwrap();
        assert!(refused(&source));
        assert!(!folder.path().join(PART).exists());
        // Where nothing can be written, the download stays in memory.
        let full = folder.path().join("a file");
        fs::write(&full, "x").unwrap();
        let updates = keeping(Choice::Auto, &full);
        block_on(updates.check(app.handle(), &source));
        assert!(matches!(progress(&updates), Progress::Ready { .. }) && updates.take_ready().is_some());
    }

    #[test]
    fn a_kept_download_goes_when_it_is_not_wanted_any_more() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(KEPT);
        let next_start = || {
            server.release(&keys, "1.10.0", Some("1.10.0"), server.at("/a.exe"));
            block_on(keeping(Choice::Auto, folder.path()).check(app.handle(), &source));
            assert!(file.exists());
            let updates = keeping(Choice::Auto, folder.path());
            block_on(updates.restore(app.handle(), &source));
            updates
        };
        // Taken back altogether, and back to an older one.
        for version in ["1.2.0", "1.3.0"] {
            let updates = next_start();
            server.release(&keys, version, Some(version), server.at("/gone.exe"));
            block_on(updates.check(app.handle(), &source));
            assert!(updates.take_ready().is_none() && !file.exists(), "{version}");
        }
        let updates = next_start();
        updates.set_choice(Choice::Ask);
        block_on(updates.follow_choice(app.handle()));
        assert!(!file.exists());
    }

    #[test]
    fn an_installer_that_does_not_start_is_left_alone_for_a_day() {
        let (server, keys, app) = (Server::new(), KeyPair::generate_unencrypted_keypair().unwrap(), app());
        let source = source(&server, &keys);
        server.give("/a.exe", INSTALLER);
        server.release(&keys, "1.3.0", Some("1.3.0"), server.at("/a.exe"));
        let folder = tempfile::tempdir().unwrap();
        let start = |choice| {
            let updates = keeping(choice, folder.path());
            block_on(updates.restore(app.handle(), &source));
            updates
        };
        let unstarted = Progress::Unstarted {
            version: "1.3.0".into(),
        };
        let updates = start(Choice::Auto);
        block_on(updates.check(app.handle(), &source));
        // The installer comes back, so Heron starts again.
        updates.restart(|_, _| {}, || {});
        let updates = start(Choice::Auto);
        assert_eq!(progress(&updates), unstarted);
        block_on(updates.check(app.handle(), &source));
        assert_eq!(progress(&updates), unstarted);
        assert!(updates.take_ready().is_none());
        assert_eq!(server.count("/a.exe"), 1);
        // The person gets it at once, also with "Never check".
        let updates = start(Choice::Never);
        block_on(updates.download(app.handle()));
        assert!(matches!(progress(&updates), Progress::Ready { .. }));
        assert_eq!(server.count("/a.exe"), 2);
        // The same when it does not start while Heron quits.
        updates.quit(|| {}, |_, _| {}, || {}).unwrap().join().unwrap();
        assert_eq!(progress(&start(Choice::Auto)), unstarted);
        // A day later Heron tries again by itself.
        let failed = File::options().write(true).open(folder.path().join(FAILED)).unwrap();
        failed.set_modified(SystemTime::now() - DAY).unwrap();
        assert!(start(Choice::Auto).take_ready().is_some());
        // A newer version does not wait.
        start(Choice::Auto).restart(|_, _| {}, || {});
        server.release(&keys, "1.4.0", Some("1.4.0"), server.at("/a.exe"));
        let updates = start(Choice::Auto);
        assert_eq!(progress(&updates), unstarted);
        block_on(updates.check(app.handle(), &source));
        assert_eq!(updates.take_ready().unwrap().update.version, "1.4.0");
    }

    #[test]
    fn heron_looks_once_a_day() {
        let now = SystemTime::now();
        let ago = |time| Some(now - time);
        assert!(is_due(None, now));
        for wait in [DAY, HOUR] {
            assert!(!is_due(ago(wait - TICK).map(|at| (at, wait)), now));
            assert!(is_due(ago(wait).map(|at| (at, wait)), now));
        }
        assert!(is_due(Some((now + HOUR, DAY)), now));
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
