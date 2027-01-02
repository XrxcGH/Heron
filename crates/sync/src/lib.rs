//! Brings the mail of one account from its server into the store, and keeps it up to date. Nothing on the server
//! changes.
//!
//! [`watch`] runs for as long as the account exists. Give it a thread of its own with a current-thread runtime, because
//! its future is not `Send` and its calls to the store block. It never holds the store across an `.await`, and its
//! future can be dropped at any one of them, which is how it is stopped. The next run continues where it was.
//!
//! One sync has three passes. The first opens each folder, compares numbers, and stores what changed about known
//! messages. The second downloads what is new or damaged. The third removes what is gone, and only then stores where
//! the next sync starts. So a message that moved in Gmail is stored in its new place before the old one goes, and keeps
//! its id.

mod engine;
#[cfg(test)]
mod large;
#[cfg(test)]
mod tests;

pub use engine::sync_once;

use heron_net::{
    imap::{Connector, ImapError},
    setup::Server,
};
use heron_store::{MailError, Store};
use std::time::Duration;
use tokio::{
    sync::Notify,
    time::{timeout, Instant},
};
use zeroize::Zeroizing;

/// For the folders that are not waited in.
const EVERY: Duration = Duration::from_secs(5 * 60);
/// The first wait after an error that can pass. Each one after it is twice as long, up to `LONGEST`.
const FIRST: Duration = Duration::from_secs(15);
const LONGEST: Duration = Duration::from_secs(15 * 60);
/// Gmail counts over a day, so asking soon is of no use.
const AFTER_LIMIT: Duration = Duration::from_secs(60 * 60);
const AFTER_STORAGE: Duration = Duration::from_secs(5 * 60);
/// The longest pause before a sync that a server asks for again and again.
const SLOWEST: Duration = Duration::from_secs(60);

/// What the app gives the engine.
// The engine's futures stay on their own thread.
#[allow(async_fn_in_trait)]
pub trait Host {
    /// Gives the store for a short time. `work` can run twice, for example after a repair of damage.
    fn with<T>(&self, work: impl FnMut(&mut Store) -> Result<T, MailError>) -> Result<T, SyncError>;

    /// How to sign in. With `fresh`, the server did not accept the last access token, so get a new one.
    async fn sign_in(&self, fresh: bool) -> Result<Credential, ImapError>;

    fn event(&self, event: Event);

    /// In seconds since 1970 in UTC. A test can move it.
    fn now(&self) -> i64 {
        engine::now()
    }
}

/// It has no `Debug`, so it cannot end up in a log.
pub enum Credential {
    Password(Zeroizing<String>),
    /// An access token of Google.
    Token(Zeroizing<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Messages of this sync that are dealt with.
    Progress { done: usize, total: usize },
    /// What to read again. Conversations are named by their uids.
    Changed { lists: bool, conversations: Vec<String> },
    /// `None` after a sync that worked, or `Held`.
    State(Option<Problem>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Server(ImapError),
    DiskFull,
    /// The stored mail cannot be read or written.
    Database,
    /// The sync worked, but the server keeps back a message or a folder. So nothing is removed, and mail that was deleted
    /// or moved elsewhere still shows.
    Held,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Imap(#[from] ImapError),
    #[error(transparent)]
    Mail(#[from] MailError),
}

impl SyncError {
    pub fn problem(&self) -> Problem {
        match self {
            SyncError::Imap(error) => Problem::Server(*error),
            SyncError::Mail(error) if error.is_disk_full() => Problem::DiskFull,
            SyncError::Mail(_) => Problem::Database,
        }
    }
}

/// An account as the engine needs it.
#[derive(Debug, Clone)]
pub struct Account {
    /// The row in the store.
    pub id: i64,
    /// The IMAP server.
    pub server: Server,
    /// What signs in there.
    pub name: String,
}

/// Syncs, waits for new mail, and syncs again, until the account is removed. `check.notify_one()` asks for a sync now,
/// also after an error that only the person can solve.
pub async fn watch<H: Host>(host: &H, connector: &Connector, account: &Account, check: &Notify) {
    let mut wait = FIRST;
    let mut memory = engine::Memory::default();
    loop {
        let Err(error) = session(host, connector, account, check, &mut memory, &mut wait).await;
        if matches!(error, SyncError::Mail(MailError::Removing)) {
            return;
        }
        host.event(Event::State(Some(error.problem())));
        let asked = match pause_after(&error, std::mem::take(&mut memory.progressed), &mut wait) {
            Some(pause) => timeout(pause, check.notified()).await.is_ok(),
            None => {
                check.notified().await;
                true
            }
        };
        if asked {
            memory.retry();
        }
    }
}

/// How long to wait after a failed sync, or `None` to wait until asked. With `progressed`, the sync got somewhere before
/// it failed, so the waits start again.
fn pause_after(error: &SyncError, progressed: bool, wait: &mut Duration) -> Option<Duration> {
    if progressed {
        *wait = FIRST;
    }
    match error {
        SyncError::Imap(ImapError::Limit) => Some(AFTER_LIMIT),
        SyncError::Imap(error) if !error.retries() => None,
        SyncError::Imap(_) => {
            let pause = spread(*wait);
            *wait = (*wait * 2).min(LONGEST);
            Some(pause)
        }
        SyncError::Mail(_) => Some(AFTER_STORAGE),
    }
}

/// Between half of `wait` and all of it, so that many computers do not come back at the same moment.
fn spread(wait: Duration) -> Duration {
    let mut random = [u8::MAX];
    // Without a random number, the whole wait.
    let _ = getrandom::fill(&mut random);
    wait / 2 + wait / 2 * u32::from(random[0]) / u32::from(u8::MAX)
}

enum Never {}

/// One connection, used until something fails.
async fn session<H: Host>(
    host: &H,
    connector: &Connector,
    account: &Account,
    check: &Notify,
    memory: &mut engine::Memory,
    wait: &mut Duration,
) -> Result<Never, SyncError> {
    let mut imap = engine::connect(host, connector, account).await?;
    let mut again = false;
    let mut pause = Duration::ZERO;
    loop {
        let seen = engine::sync(host, &mut imap, account, EVERY, memory).await?;
        host.event(Event::State(seen.held.then_some(Problem::Held)));
        (*wait, memory.progressed) = (FIRST, false);
        if seen.more {
            continue;
        }
        let open = imap.open(&seen.path, None).await?;
        // Mail that arrived while other folders were synced is not news any more. One more round at most, so that a
        // busy server cannot keep this going without a pause.
        again = !again && (Some(open.exists) != seen.exists || open.mod_seq != seen.mod_seq);
        if again {
            continue;
        }
        let began = Instant::now();
        let end = began + EVERY;
        let mut asked = false;
        while !asked && Instant::now() < end {
            let stop = async {
                check.notified().await;
                asked = true;
            };
            if imap.wait_until(stop).await? {
                // A server can say at every turn that there is news. What comes at once waits longer each time.
                if began.elapsed() < FIRST {
                    drop(timeout(pause, check.notified()).await);
                    pause = (pause * 2).clamp(Duration::from_secs(1), SLOWEST);
                } else {
                    pause = Duration::ZERO;
                }
                break;
            }
        }
        if asked {
            memory.retry();
        }
    }
}
