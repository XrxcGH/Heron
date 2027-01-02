//! Runs the sync engine, with one thread for each account: starting and stopping them, signing in, and saying what
//! went wrong.

use crate::{
    accounts::{self, Details},
    mail::{self, Problem, Trouble},
    storage::Storage,
};
use heron_net::{
    imap::{Connector, ImapError},
    setup::{CheckError, Login, Security, Server, Side},
    signin::{self, ClientFile, SignInError},
};
use heron_store::{Account as Stored, MailError, Store};
use heron_sync::{watch, Account, Credential, Event, Host, SyncError};
use std::{
    cell::{Cell, RefCell},
    collections::{hash_map::Entry, HashMap},
    future::Future,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use tauri::{async_runtime::spawn_blocking, AppHandle, Manager};
use tokio::{
    runtime, select,
    sync::Notify,
    time::{sleep_until, Instant},
};
use zeroize::Zeroizing;

/// A problem that passes by itself is shown only after it has lasted this long.
const SHORT: Duration = Duration::from_secs(2 * 60);
/// How long Heron waits for all tasks together when it quits.
const QUITTING: Duration = Duration::from_secs(2);
/// An access token is not used in its last minute.
const MARGIN: Duration = Duration::from_secs(60);
/// So that something else that waits for the database gets its turn.
const TURN: Duration = Duration::from_millis(1);
const LOOK: Duration = Duration::from_millis(10);

/// What a task needs from outside. The app is the real one.
pub trait World: Clone + Send + 'static {
    fn storage(&self) -> &Storage;
    fn connector(&self) -> Connector;
    /// A new access token of Google, and how long it can be used.
    fn refresh(
        &self,
        client: ClientFile,
        refresh: Zeroizing<String>,
    ) -> impl Future<Output = Result<(Zeroizing<String>, Duration), SignInError>>;
    fn progress(&self, uid: &str, done: usize, total: usize);
    /// The account no longer syncs.
    fn stopped(&self, uid: &str);
    fn changed(&self, lists: bool, conversations: Vec<String>);
}

impl World for AppHandle {
    fn storage(&self) -> &Storage {
        self.state::<Storage>().inner()
    }
    fn connector(&self) -> Connector {
        Connector::default()
    }
    async fn refresh(
        &self,
        client: ClientFile,
        refresh: Zeroizing<String>,
    ) -> Result<(Zeroizing<String>, Duration), SignInError> {
        signin::google_refresh(&client, &refresh).await
    }
    fn progress(&self, uid: &str, done: usize, total: usize) {
        mail::set_progress(self, uid, done, total);
    }
    fn stopped(&self, uid: &str) {
        mail::clear_progress(self, uid);
    }
    fn changed(&self, lists: bool, conversations: Vec<String>) {
        mail::changed(self, lists, conversations);
    }
}

/// The running tasks, by the uid of their account.
#[derive(Default)]
pub struct Tasks {
    quitting: AtomicBool,
    running: Mutex<Running>,
}

#[derive(Default)]
struct Running {
    tasks: HashMap<String, Task>,
    /// Files that no message uses were removed.
    cleaned: bool,
}

/// What a task was started with. The name of the account is not in it, so a new name restarts nothing.
#[derive(PartialEq)]
struct Config {
    id: i64,
    server: Server,
    name: String,
    /// What Windows calls the password or token, which is new after every change of the sign-in.
    sign_in: Option<String>,
}

struct Task {
    config: Config,
    check: Arc<Notify>,
    stop: Arc<Notify>,
    thread: JoinHandle<()>,
}

impl Task {
    fn start<W: World>(world: W, uid: String, config: Config) -> Option<Task> {
        let (check, stop) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let (checked, stopped) = (check.clone(), stop.clone());
        let account = Account {
            id: config.id,
            server: config.server.clone(),
            name: config.name.clone(),
        };
        let thread = thread::Builder::new().name("sync".into()).spawn(move || {
            let Ok(time) = runtime::Builder::new_current_thread().enable_all().build() else {
                return;
            };
            let connector = world.connector();
            let host = TaskHost::new(world, uid, account.id);
            time.block_on(async {
                select! {
                    biased;
                    () = stopped.notified() => {}
                    () = watch(&host, &connector, &account, &checked) => {}
                    () = host.overdue() => {}
                }
            });
            // Without waiting for a lookup of a server name that hangs.
            time.shutdown_background();
            host.world.stopped(&host.uid);
        });
        Some(Task {
            config,
            check,
            stop,
            thread: thread.ok()?,
        })
    }

    fn end(self) {
        self.stop.notify_one();
        let _ = self.thread.join();
    }
}

/// `None` for an account that has no server to sync with.
fn config(account: &Stored) -> Option<Config> {
    let (server, name) = match serde_json::from_str(&account.servers).ok()? {
        Details::Password { servers, reading, .. } => (servers.imap, reading),
        Details::Google => {
            let server = Server {
                host: "imap.gmail.com".into(),
                port: 993,
                security: Security::Tls,
                login: Login::Address,
            };
            (server, account.address.clone())
        }
        Details::None => return None,
    };
    Some(Config {
        id: account.id,
        server,
        name,
        sign_in: account.sign_in.clone(),
    })
}

impl Tasks {
    fn running(&self) -> MutexGuard<'_, Running> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the tasks that are missing, and stops those whose account is gone or signs in differently. Does nothing
    /// while the database is not open.
    pub fn start<W: World>(&self, world: &W) {
        let mut running = self.running();
        let storage = world.storage();
        let Ok(accounts) = storage.with(|store, _| store.accounts()) else {
            return;
        };
        if !running.cleaned {
            storage.remove_leftovers();
            running.cleaned = true;
        }
        if self.quitting.load(Ordering::Relaxed) {
            return;
        }
        let wanted: HashMap<String, Config> = accounts
            .iter()
            .filter(|account| !account.removing)
            .filter_map(|account| Some((account.uid.clone(), config(account)?)))
            .collect();
        let old: Vec<String> = running
            .tasks
            .iter()
            .filter(|(uid, task)| task.thread.is_finished() || wanted.get(*uid) != Some(&task.config))
            .map(|(uid, _)| uid.clone())
            .collect();
        for uid in old {
            let Some(task) = running.tasks.remove(&uid) else {
                continue;
            };
            let id = task.config.id;
            let changed = wanted.get(&uid).is_some_and(|config| *config != task.config);
            task.end();
            // What was wrong with the old sign-in says nothing about the new one.
            if changed {
                let _ = storage.with(|store, _| store.set_problem(id, None));
                world.changed(false, vec![]);
            }
        }
        for (uid, config) in wanted {
            if let Entry::Vacant(free) = running.tasks.entry(uid) {
                if let Some(task) = Task::start(world.clone(), free.key().clone(), config) {
                    free.insert(task);
                }
            }
        }
    }

    /// Stops the task of this account and waits for it. No other one starts before `then` is done.
    pub fn remove_after(&self, uid: &str, then: impl FnOnce()) {
        let mut running = self.running();
        if let Some(task) = running.tasks.remove(uid) {
            task.end();
        }
        then();
    }

    /// Asks every task to sync now.
    fn check(&self) {
        for task in self.running().tasks.values() {
            task.check.notify_one();
        }
    }

    /// Tells every task to stop, for good. False when one still runs after `within`.
    fn stop_all(&self, within: Duration) -> bool {
        self.quitting.store(true, Ordering::Relaxed);
        let end = std::time::Instant::now() + within;
        let mut running = loop {
            match self.running.try_lock() {
                Ok(running) => break running,
                Err(TryLockError::Poisoned(error)) => break error.into_inner(),
                Err(TryLockError::WouldBlock) if std::time::Instant::now() < end => thread::sleep(LOOK),
                Err(TryLockError::WouldBlock) => return false,
            }
        };
        for task in running.tasks.values() {
            task.stop.notify_one();
        }
        loop {
            running.tasks.retain(|_, task| !task.thread.is_finished());
            if running.tasks.is_empty() {
                return true;
            }
            if std::time::Instant::now() >= end {
                return false;
            }
            thread::sleep(LOOK);
        }
    }
}

/// What the engine of one account gets from the app.
struct TaskHost<W> {
    world: W,
    uid: String,
    /// The row of the account.
    id: i64,
    /// The access token of Google, and until when it is used.
    token: RefCell<Option<(Zeroizing<String>, Instant)>>,
    /// Why the last sign-in failed, which the engine cannot say.
    why: Cell<Option<Problem>>,
    /// Since when problems that pass have gone on, and the one that is not shown yet.
    held: Cell<Option<(Instant, Option<Problem>)>>,
    holds: Notify,
}

impl<W: World> TaskHost<W> {
    fn new(world: W, uid: String, id: i64) -> Self {
        TaskHost {
            world,
            uid,
            id,
            token: RefCell::default(),
            why: Cell::default(),
            held: Cell::default(),
            holds: Notify::new(),
        }
    }

    fn account(&self, store: &Store) -> Result<Option<Stored>, MailError> {
        let found = store.accounts()?.into_iter();
        Ok(found
            .filter(|account| !account.removing)
            .find(|account| account.id == self.id))
    }

    async fn credential(&self, fresh: bool) -> Result<Credential, (ImapError, Problem)> {
        let unreadable = (
            ImapError::Server(CheckError::Unexpected),
            Problem::Sync {
                error: Trouble::Database,
            },
        );
        let read = self.world.storage().try_with(|store, keys| {
            let account = self.account(store)?.ok_or(MailError::Removing)?;
            let secret = match &account.sign_in {
                Some(name) => keys.get(name)?,
                None => None,
            };
            let details = serde_json::from_str(&account.servers).ok();
            let client = match details {
                Some(Details::Google) => accounts::client(keys)?,
                _ => None,
            };
            Ok((details, secret, client))
        });
        let (details, secret, client) = read.map_err(|_| unreadable)?;
        let secret = secret.and_then(|secret| {
            let text = std::str::from_utf8(secret.bytes()).ok()?;
            Some(Zeroizing::new(text.to_string()))
        });
        match details {
            Some(Details::Password { .. }) => secret.map(Credential::Password).ok_or((
                ImapError::Server(CheckError::Refused),
                Problem::Check {
                    side: Side::Reading,
                    error: CheckError::Refused,
                },
            )),
            Some(Details::Google) => {
                if !fresh {
                    if let Some((token, until)) = &*self.token.borrow() {
                        if Instant::now() < *until {
                            return Ok(Credential::Token(token.clone()));
                        }
                    }
                }
                let client = client.ok_or_else(|| refused(SignInError::ClientFile))?;
                let refresh = secret.ok_or_else(|| refused(SignInError::Withdrawn))?;
                let (access, lasts) = self.world.refresh(client, refresh).await.map_err(refused)?;
                let lasts = lasts.saturating_sub(MARGIN).min(Duration::from_secs(24 * 60 * 60));
                *self.token.borrow_mut() = Some((access.clone(), Instant::now() + lasts));
                Ok(Credential::Token(access))
            }
            _ => Err(unreadable),
        }
    }

    /// Stores the problem, unless it is there already. With `patient`, an account that has mail keeps what it has,
    /// and this gives true. A first sync can take days, so it need not have ended.
    // shortcut: when even this cannot be written, for example on a full disk, the page does not hear of the problem.
    // Keep it in memory beside the progress if people miss it.
    fn record(&self, problem: Problem, patient: bool) -> bool {
        let code = problem.code();
        let done = self.world.storage().try_with(|store, _| {
            let Some(account) = self.account(store)? else {
                return Ok((false, false));
            };
            if patient && (account.last_sync.is_some() || store.count_messages(&self.uid)? > 0) {
                return Ok((true, false));
            }
            let new = account.problem.as_deref() != Some(code);
            if new {
                store.set_problem(self.id, Some(code))?;
            }
            Ok((false, new))
        });
        let (waits, new) = done.unwrap_or_default();
        if new {
            self.world.changed(false, vec![]);
        }
        waits
    }

    fn failed(&self, problem: heron_sync::Problem, now: Instant) {
        let shown = self.why.take().unwrap_or_else(|| problem_of(problem));
        // The daily limit takes hours, so it is said at once.
        let passes =
            matches!(problem, heron_sync::Problem::Server(error) if error.retries() && error != ImapError::Limit);
        if passes {
            let since = self.held.get().map_or(now, |(since, _)| since);
            let waits = self.record(shown, now < since + SHORT);
            self.held.set(Some((since, waits.then_some(shown))));
            self.holds.notify_one();
        } else {
            self.held.set(None);
            self.record(shown, false);
        }
    }

    /// Messages arrive, so what was wrong before is over. A sync can take minutes, so its end is too late to say that.
    /// Only its end tells whether the server still keeps something back.
    fn arriving(&self) {
        // One that is held back is not shown any more. The next break still counts from its start.
        if let Some((since, _)) = self.held.get() {
            self.held.set(Some((since, None)));
        }
        let cleared = self.world.storage().try_with(|store, _| {
            let stored = self
                .account(store)?
                .is_some_and(|account| account.problem.is_some_and(|code| code != mail::HELD));
            if stored {
                store.set_problem(self.id, None)?;
            }
            Ok(stored)
        });
        if cleared.unwrap_or_default() {
            self.world.changed(false, vec![]);
        }
    }

    /// Shows a problem that is held back once it has lasted long enough, also while the engine waits. Never returns.
    async fn overdue(&self) {
        loop {
            let Some((since, Some(problem))) = self.held.get() else {
                self.holds.notified().await;
                continue;
            };
            select! {
                () = sleep_until(since + SHORT) => {
                    // A sync can have worked in the meantime.
                    if self.held.get() == Some((since, Some(problem))) {
                        self.record(problem, false);
                        self.held.set(Some((since, None)));
                    }
                }
                () = self.holds.notified() => {}
            }
        }
    }
}

impl<W: World> Host for TaskHost<W> {
    fn with<T>(&self, mut work: impl FnMut(&mut Store) -> Result<T, MailError>) -> Result<T, SyncError> {
        let done = self.world.storage().try_with(|store, _| work(store));
        thread::sleep(TURN);
        // Any error makes the engine wait before it tries again, also while the database is not open.
        done.map_err(|error| error.unwrap_or(MailError::Unknown).into())
    }

    async fn sign_in(&self, fresh: bool) -> Result<Credential, ImapError> {
        self.why.set(None);
        self.credential(fresh).await.map_err(|(error, why)| {
            self.why.set(Some(why));
            error
        })
    }

    fn event(&self, event: Event) {
        match event {
            Event::Progress { done, total } => {
                // The first one comes before anything arrived.
                if done > 0 {
                    self.arriving();
                }
                self.world.progress(&self.uid, done, total);
            }
            Event::Changed { lists, conversations } => self.world.changed(lists, conversations),
            Event::State(None) => {
                self.why.set(None);
                self.held.set(None);
                self.world.stopped(&self.uid);
                // The time of the last sync is new.
                self.world.changed(false, vec![]);
            }
            Event::State(Some(problem)) => {
                // Stored first, so that the page does not hear that all is well in between.
                self.failed(problem, Instant::now());
                self.world.stopped(&self.uid);
            }
        }
    }
}

/// What the engine does after a failed sign-in with Google, and what the person reads.
fn refused(error: SignInError) -> (ImapError, Problem) {
    let engine = match error {
        SignInError::Unreachable => ImapError::Server(CheckError::Unreachable),
        SignInError::TooSlow => ImapError::Server(CheckError::TooSlow),
        SignInError::Unexpected | SignInError::NoReturn => ImapError::Server(CheckError::Unexpected),
        SignInError::Withdrawn => ImapError::Token,
        // Only the person can solve the rest, so the engine waits for them.
        _ => ImapError::Server(CheckError::Refused),
    };
    (engine, Problem::SignIn { error })
}

fn problem_of(problem: heron_sync::Problem) -> Problem {
    use heron_sync::Problem as Engine;
    let reading = |error| Problem::Check {
        side: Side::Reading,
        error,
    };
    let sync = |error| Problem::Sync { error };
    match problem {
        Engine::Server(ImapError::Server(error)) => reading(error),
        Engine::Server(ImapError::Lost | ImapError::Unreadable) => reading(CheckError::Unreachable),
        Engine::Server(ImapError::Rejected) => reading(CheckError::Unexpected),
        Engine::Server(ImapError::Token) => Problem::SignIn {
            error: SignInError::Withdrawn,
        },
        Engine::Server(ImapError::Limit) => sync(Trouble::Limit),
        Engine::DiskFull => sync(Trouble::DiskFull),
        Engine::Database => sync(Trouble::Database),
        Engine::Held => sync(Trouble::Held),
    }
}

/// Starts and stops what has to be, on a thread of its own, because that can take a while.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    thread::spawn(move || app.state::<Tasks>().start(&app));
}

/// Before Heron ends. Waits for the tasks a short time, so that the database can close properly.
pub fn stop(app: &AppHandle) {
    if let Some(tasks) = app.try_state::<Tasks>() {
        tasks.stop_all(QUITTING);
    }
}

#[tauri::command]
pub async fn check_mail(app: AppHandle) {
    let _ = spawn_blocking(move || app.state::<Tasks>().check()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{
        tests::{storage, Keys},
        Stored as Opened,
    };
    use heron_net::{
        imap::made_up::{MadeUp, State as Made, NAME, PASSWORD},
        setup::Servers,
    };
    use heron_store::Secret;
    use std::{collections::VecDeque, sync::atomic::AtomicUsize, thread::ThreadId};
    use tokio::time::{sleep, timeout};

    const CLIENT: &str = r#"{"installed":{"client_id":"1-a.apps.googleusercontent.com","client_secret":"made-up"}}"#;

    struct Fake {
        storage: Storage,
        connector: Option<Connector>,
        /// What Google answers, in order.
        google: Mutex<VecDeque<Result<&'static str, SignInError>>>,
        /// The refresh tokens that Google got.
        asked: Mutex<Vec<String>>,
        changes: AtomicUsize,
        /// The problem that was stored when the page last heard that a sync stopped.
        told: Mutex<Option<String>>,
        _dir: tempfile::TempDir,
    }

    impl World for Arc<Fake> {
        fn storage(&self) -> &Storage {
            &self.storage
        }
        fn connector(&self) -> Connector {
            self.connector.clone().unwrap_or_default()
        }
        async fn refresh(
            &self,
            _: ClientFile,
            refresh: Zeroizing<String>,
        ) -> Result<(Zeroizing<String>, Duration), SignInError> {
            self.asked.lock().unwrap().push(refresh.to_string());
            let answer = self.google.lock().unwrap().pop_front().expect("one answer for each");
            answer.map(|token| (Zeroizing::new(token.to_string()), Duration::from_secs(3600)))
        }
        fn progress(&self, _: &str, _: usize, _: usize) {}
        fn stopped(&self, _: &str) {
            *self.told.lock().unwrap() = account(self).problem;
        }
        fn changed(&self, _: bool, _: Vec<String>) {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn fake(connector: Option<Connector>) -> Arc<Fake> {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage(dir.path(), &Keys::default());
        assert_eq!(storage.open(), Opened::Ready);
        Arc::new(Fake {
            storage,
            connector,
            google: Mutex::default(),
            asked: Mutex::default(),
            changes: AtomicUsize::new(0),
            told: Mutex::default(),
            _dir: dir,
        })
    }

    fn password(server: Server) -> String {
        let details = Details::Password {
            servers: Servers {
                imap: server.clone(),
                smtp: server,
            },
            reading: NAME.into(),
            sending: NAME.into(),
            app_password: false,
        };
        serde_json::to_string(&details).unwrap()
    }

    fn nowhere() -> Server {
        Server {
            host: "imap.example.com".into(),
            port: 993,
            security: Security::Tls,
            login: Login::Address,
        }
    }

    fn add(fake: &Fake, details: &str, secret: &str) -> Stored {
        let secret = Secret::new(secret.into());
        fake.storage
            .with(|store, keys| {
                store.add_account("Studio", NAME, "imap", details, keys, &secret)?;
                Ok(store.accounts()?.pop().unwrap())
            })
            .unwrap()
    }

    fn account(fake: &Fake) -> Stored {
        fake.storage.with(|store, _| store.accounts()).unwrap().remove(0)
    }

    /// A server that answers, with its account.
    async fn served() -> (MadeUp, Arc<Fake>, Stored) {
        let server = MadeUp::start(Made::plain(3)).await;
        let fake = fake(Some(server.connector().with_round(Duration::from_millis(100))));
        let account = add(&fake, &password(server.server()), PASSWORD);
        (server, fake, account)
    }

    async fn until(done: impl Fn() -> bool) {
        let wait = async {
            while !done() {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_secs(60), wait).await.unwrap();
    }

    fn sent(server: &MadeUp, start: &str) -> usize {
        let state = server.state();
        state.commands.iter().filter(|one| one.starts_with(start)).count()
    }

    fn thread_of(tasks: &Tasks, uid: &str) -> Option<ThreadId> {
        tasks.running().tasks.get(uid).map(|task| task.thread.thread().id())
    }

    #[tokio::test]
    async fn mail_arrives_from_one_task_which_checks_when_asked_and_stops_soon() {
        let (server, fake, added) = served().await;
        let tasks = Tasks::default();
        thread::scope(|scope| {
            scope.spawn(|| tasks.start(&fake));
            tasks.start(&fake);
        });
        assert_eq!(tasks.running().tasks.len(), 1);
        until(|| account(&fake).last_sync.is_some()).await;
        let count = fake.storage.with(|store, _| store.count_messages(&added.uid));
        assert_eq!(count, Ok(3));
        assert_eq!(account(&fake).problem, None);
        assert!(fake.changes.load(Ordering::Relaxed) > 0);
        assert_eq!(sent(&server, "AUTHENTICATE"), 1);
        let listed = sent(&server, "LIST ");
        tasks.check();
        until(|| sent(&server, "LIST ") > listed).await;
        // It waits for new mail for minutes, and still stops at once.
        assert!(tasks.stop_all(Duration::from_secs(30)));
        tasks.start(&fake);
        assert_eq!(tasks.running().tasks.len(), 0);
    }

    #[tokio::test]
    async fn only_a_new_sign_in_restarts_a_task_and_a_removed_account_has_none() {
        let (server, fake, added) = served().await;
        let (tasks, uid) = (Tasks::default(), added.uid.as_str());
        tasks.start(&fake);
        let first = thread_of(&tasks, uid);
        assert!(first.is_some());
        fake.storage.with(|store, _| store.rename_account(uid, "Work")).unwrap();
        tasks.start(&fake);
        assert_eq!(thread_of(&tasks, uid), first);
        let details = password(server.server());
        fake.storage
            .with(|store, keys| {
                let secret = Secret::new(PASSWORD.into());
                store.change_account(uid, "Work", "imap", &details, false, keys, &secret)
            })
            .unwrap();
        tasks.start(&fake);
        let second = thread_of(&tasks, uid);
        assert!(second.is_some() && second != first);
        tasks.remove_after(uid, || {
            fake.storage.with(|store, _| store.begin_removing(uid)).unwrap();
        });
        tasks.start(&fake);
        assert_eq!(thread_of(&tasks, uid), None);
        assert!(tasks.stop_all(Duration::from_secs(30)));
    }

    /// The secret of a credential, and whether it is a token.
    fn given(credential: Result<Credential, ImapError>) -> Result<(bool, String), ImapError> {
        credential.map(|credential| match credential {
            Credential::Password(password) => (false, password.to_string()),
            Credential::Token(token) => (true, token.to_string()),
        })
    }

    #[tokio::test]
    async fn the_password_comes_from_windows() {
        let fake = fake(None);
        let added = add(&fake, &password(nowhere()), PASSWORD);
        let host = TaskHost::new(fake.clone(), added.uid.clone(), added.id);
        assert_eq!(given(host.sign_in(false).await), Ok((false, PASSWORD.into())));
        fake.storage
            .with(|_, keys| Ok(keys.delete(added.sign_in.as_deref().unwrap())?))
            .unwrap();
        let refused = ImapError::Server(CheckError::Refused);
        assert_eq!(given(host.sign_in(false).await), Err(refused));
        assert_eq!(host.why.get().map(Problem::code), Some("reading.refused"));
    }

    #[tokio::test]
    async fn a_token_of_google_is_kept_while_it_is_good() {
        let fake = fake(None);
        let added = add(&fake, r#"{"signIn":"google"}"#, "made-up refresh");
        let host = TaskHost::new(fake.clone(), added.uid, added.id);
        assert_eq!(
            given(host.sign_in(false).await),
            Err(ImapError::Server(CheckError::Refused))
        );
        assert_eq!(host.why.get().map(Problem::code), Some("signIn.clientFile"));
        fake.storage
            .with(|_, keys| Ok(keys.set("Google client", &Secret::new(CLIENT.into()))?))
            .unwrap();
        let answers = [Ok("one"), Ok("two"), Err(SignInError::Withdrawn)];
        fake.google.lock().unwrap().extend(answers);
        for (fresh, token) in [(false, "one"), (false, "one"), (true, "two"), (false, "two")] {
            assert_eq!(given(host.sign_in(fresh).await), Ok((true, token.into())));
        }
        assert_eq!(host.why.get(), None);
        assert_eq!(given(host.sign_in(true).await), Err(ImapError::Token));
        assert_eq!(host.why.get().map(Problem::code), Some("signIn.withdrawn"));
        assert_eq!(*fake.asked.lock().unwrap(), ["made-up refresh"; 3]);
    }

    #[test]
    fn every_error_says_its_own_reason() {
        use heron_sync::Problem as Engine;
        for (error, code) in [
            (
                Engine::Server(ImapError::Server(CheckError::Certificate)),
                "reading.certificate",
            ),
            (Engine::Server(ImapError::Lost), "reading.unreachable"),
            (Engine::Server(ImapError::Unreadable), "reading.unreachable"),
            (Engine::Server(ImapError::Rejected), "reading.unexpected"),
            (Engine::Server(ImapError::Token), "signIn.withdrawn"),
            (Engine::Server(ImapError::Limit), "sync.limit"),
            (Engine::DiskFull, "sync.diskFull"),
            (Engine::Database, "sync.database"),
            (Engine::Held, "sync.held"),
        ] {
            assert_eq!(problem_of(error).code(), code);
        }
        for (error, code, retries) in [
            (SignInError::Unreachable, "signIn.unreachable", true),
            (SignInError::Withdrawn, "signIn.withdrawn", false),
            (SignInError::UnknownClient, "signIn.unknownClient", false),
            (SignInError::NotAllowed, "signIn.notAllowed", false),
        ] {
            let (engine, problem) = refused(error);
            assert_eq!((problem.code(), engine.retries()), (code, retries));
        }
    }

    #[test]
    fn a_short_break_is_not_shown() {
        use heron_sync::Problem as Engine;
        let fake = fake(None);
        let added = add(&fake, &password(nowhere()), PASSWORD);
        let host = TaskHost::new(fake.clone(), added.uid, added.id);
        let (lost, start) = (Engine::Server(ImapError::Lost), Instant::now());
        let shown = || account(&fake).problem;
        let works = || {
            fake.storage.with(|store, _| store.set_synced(added.id, 50)).unwrap();
            host.event(Event::State(None));
        };
        // An account that never synced says at once what is wrong.
        host.failed(lost, start);
        assert_eq!(shown().as_deref(), Some("reading.unreachable"));
        works();
        host.failed(lost, start);
        host.failed(lost, start + SHORT / 2);
        assert_eq!(shown(), None);
        let changes = fake.changes.load(Ordering::Relaxed);
        host.failed(lost, start + SHORT);
        host.failed(lost, start + SHORT * 2);
        assert_eq!(shown().as_deref(), Some("reading.unreachable"));
        assert_eq!(fake.changes.load(Ordering::Relaxed), changes + 1);
        works();
        assert_eq!(shown(), None);
        // The next break starts its own two minutes.
        host.failed(lost, start + SHORT * 3);
        assert_eq!(shown(), None);
        host.failed(Engine::Server(ImapError::Limit), start + SHORT * 3);
        assert_eq!(shown().as_deref(), Some("sync.limit"));
        host.failed(
            Engine::Server(ImapError::Server(CheckError::Refused)),
            start + SHORT * 3,
        );
        assert_eq!(shown().as_deref(), Some("reading.refused"));
    }

    #[test]
    fn a_problem_goes_as_soon_as_messages_arrive_again() {
        use heron_sync::Problem as Engine;
        let fake = fake(None);
        let added = add(&fake, &password(nowhere()), PASSWORD);
        let host = TaskHost::new(fake.clone(), added.uid, added.id);
        host.failed(Engine::Server(ImapError::Server(CheckError::Refused)), Instant::now());
        assert_eq!(account(&fake).problem.as_deref(), Some("reading.refused"));
        let changes = fake.changes.load(Ordering::Relaxed);
        // Nothing arrived yet, and the next failure would bring it back.
        host.event(Event::Progress { done: 0, total: 3 });
        assert_eq!(account(&fake).problem.as_deref(), Some("reading.refused"));
        host.event(Event::Progress { done: 1, total: 3 });
        assert_eq!(account(&fake).problem, None);
        assert_eq!(fake.changes.load(Ordering::Relaxed), changes + 1);
        host.event(Event::Progress { done: 2, total: 3 });
        assert_eq!(fake.changes.load(Ordering::Relaxed), changes + 1);
        // Said at the end of a sync, and only the end of another one takes it back.
        host.event(Event::State(Some(Engine::Held)));
        assert_eq!(fake.told.lock().unwrap().as_deref(), Some("sync.held"));
        host.event(Event::Progress { done: 1, total: 3 });
        assert_eq!(account(&fake).problem.as_deref(), Some("sync.held"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_break_that_ended_is_not_shown_later() {
        let fake = fake(None);
        let added = add(&fake, &password(nowhere()), PASSWORD);
        fake.storage.with(|store, _| store.set_synced(added.id, 50)).unwrap();
        let host = TaskHost::new(fake.clone(), added.uid, added.id);
        host.failed(heron_sync::Problem::Server(ImapError::Lost), Instant::now());
        host.event(Event::Progress { done: 1, total: 3 });
        select! {
            () = host.overdue() => {}
            () = sleep(SHORT + Duration::from_secs(1)) => {}
        }
        assert_eq!(account(&fake).problem, None);
    }

    #[test]
    fn a_short_break_of_the_first_sync_is_shown_only_without_any_mail() {
        let fake = fake(None);
        let added = add(&fake, &password(nowhere()), PASSWORD);
        let lost = heron_sync::Problem::Server(ImapError::Lost);
        let host = || TaskHost::new(fake.clone(), added.uid.clone(), added.id);
        host().failed(lost, Instant::now());
        assert_eq!(account(&fake).problem.as_deref(), Some("reading.unreachable"));

        let folder = fake.storage.with(|store, _| {
            store.set_problem(added.id, None)?;
            store.set_folders(added.id, &[("INBOX", Some("inbox"))])?;
            let folder = store.folders(added.id)?.remove(0).id;
            store.set_uid_validity(folder, 7)?;
            Ok(folder)
        });
        crate::storage::tests::add(&fake.storage, added.id, folder.unwrap(), 1, "Subject: Hi\r\n\r\nHello");
        host().failed(lost, Instant::now());
        assert_eq!(account(&fake).problem, None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_break_that_lasts_is_shown_without_another_try() {
        let fake = fake(None);
        let added = add(&fake, &password(nowhere()), PASSWORD);
        fake.storage.with(|store, _| store.set_synced(added.id, 50)).unwrap();
        let host = TaskHost::new(fake.clone(), added.uid, added.id);
        host.failed(heron_sync::Problem::Server(ImapError::Lost), Instant::now());
        assert_eq!(account(&fake).problem, None);
        select! {
            () = host.overdue() => {}
            () = sleep(SHORT + Duration::from_secs(1)) => {}
        }
        assert_eq!(account(&fake).problem.as_deref(), Some("reading.unreachable"));
    }
}
