//! Work on a message that may take too long. Nothing can stop a thread, so only a few of them may work at once.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::watch,
    task::{spawn_blocking, JoinError},
    time::timeout,
};

/// How many full attempts work at once in the whole app, with those that are late.
const PLACES: usize = 2;

/// How an attempt does its work.
#[derive(Debug, Clone, Default)]
pub struct Way {
    /// Without the design, which is soon done.
    pub simple: bool,
    given_up: Arc<AtomicBool>,
}

impl Way {
    pub fn simple() -> Way {
        Way {
            simple: true,
            ..Way::default()
        }
    }

    /// Whether nobody waits for it any more. What it gives then is dropped, so it may stop.
    pub fn given_up(&self) -> bool {
        self.given_up.load(Ordering::Relaxed)
    }
}

struct Running {
    message: String,
    late: bool,
}

/// The full attempts that work now.
pub struct Attempts(watch::Sender<Vec<Running>>);

impl Default for Attempts {
    fn default() -> Attempts {
        Attempts(watch::Sender::new(vec![]))
    }
}

/// Is free again when this is dropped, also after a panic.
struct Place {
    running: watch::Sender<Vec<Running>>,
    message: String,
}

impl Drop for Place {
    fn drop(&mut self) {
        self.running
            .send_modify(|all| all.retain(|one| one.message != self.message));
    }
}

impl Attempts {
    /// What `work` gives in full, or in the simple way when that takes longer than `limit`, or when late attempts hold all
    /// places or work on the same message. The wait for a place does not count, because each attempt ahead ends or is
    /// late within the limit. The simple way needs no place.
    pub async fn run<T: Send + 'static>(
        &self,
        message: &str,
        limit: Duration,
        work: impl Fn(Way) -> T + Clone + Send + 'static,
    ) -> Result<T, JoinError> {
        if let Some(place) = self.place(message).await {
            let (way, full) = (Way::default(), work.clone());
            let given_up = way.given_up.clone();
            let attempt = spawn_blocking(move || {
                let _place = place;
                full(way)
            });
            if let Ok(ready) = timeout(limit, attempt).await {
                return ready;
            }
            given_up.store(true, Ordering::Relaxed);
            self.0.send_modify(|all| {
                let this = all.iter_mut().find(|one| one.message == message);
                this.into_iter().for_each(|one| one.late = true);
            });
        }
        spawn_blocking(move || work(Way::simple())).await
    }

    /// Waits while others work, but not for late ones.
    async fn place(&self, message: &str) -> Option<Place> {
        let mut changes = self.0.subscribe();
        loop {
            let mut place = None;
            let mut hopeless = false;
            self.0.send_if_modified(|all| {
                let same = all.iter().find(|one| one.message == message);
                hopeless = same.is_some_and(|one| one.late) || all.iter().filter(|one| one.late).count() >= PLACES;
                let free = same.is_none() && all.len() < PLACES;
                if free {
                    all.push(Running {
                        message: message.into(),
                        late: false,
                    });
                    place = Some(Place {
                        running: self.0.clone(),
                        message: message.into(),
                    });
                }
                free
            });
            if place.is_some() || hopeless || changes.changed().await.is_err() {
                return place;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::AtomicUsize,
            mpsc::{channel, Receiver, Sender},
            Mutex,
        },
        thread::sleep,
        time::Instant,
    };

    const SHORT: Duration = Duration::from_millis(200);
    const LONG: Duration = Duration::from_secs(60);

    type Signal = Arc<Mutex<Receiver<()>>>;

    /// The signal is that the first one is dropped.
    fn signal() -> (Sender<()>, Signal) {
        let (held, signal) = channel();
        (held, Arc::new(Mutex::new(signal)))
    }

    /// Work that ends only after the signal, and then gives "full" or panics. The simple way is ready at once.
    fn waits(signal: &Signal, panics: bool) -> impl Fn(Way) -> &'static str + Clone + Send + 'static {
        let signal = signal.clone();
        move |way| {
            if way.simple {
                return "simple";
            }
            drop(signal.lock().map(|signal| signal.recv()));
            assert!(!panics, "on purpose");
            "full"
        }
    }

    fn quick(way: Way) -> &'static str {
        if way.simple {
            "simple"
        } else {
            "full"
        }
    }

    async fn all_end(attempts: &Attempts) {
        let mut changes = attempts.0.subscribe();
        let empty = changes.wait_for(Vec::is_empty);
        assert!(timeout(LONG, empty).await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn late_attempts_hold_their_places_until_they_end() {
        let attempts = Attempts::default();
        let (held, signal) = signal();
        let start = Instant::now();
        assert_eq!(attempts.run("a", SHORT, waits(&signal, true)).await.unwrap(), "simple");
        // One place is free, but not for the same message.
        assert_eq!(attempts.run("a", LONG, quick).await.unwrap(), "simple");
        assert_eq!(attempts.run("b", LONG, quick).await.unwrap(), "full");
        assert_eq!(attempts.run("b", SHORT, waits(&signal, false)).await.unwrap(), "simple");
        // Now both are held, so the next one does not even begin in full, and does not wait.
        assert_eq!(attempts.run("c", LONG, quick).await.unwrap(), "simple");
        assert!(start.elapsed() < LONG / 2);
        // Each place is free again, also the one of the attempt that panics.
        drop(held);
        all_end(&attempts).await;
        for message in ["a", "b", "c"] {
            assert_eq!(attempts.run(message, LONG, quick).await.unwrap(), "full");
        }
    }

    #[tokio::test]
    async fn those_that_wait_get_the_simple_way_when_all_others_are_late() {
        let attempts = Attempts::default();
        let (held, signal) = signal();
        let run = |message| attempts.run(message, SHORT, waits(&signal, false));
        let all = async { tokio::join!(run("a"), run("a"), run("b"), run("c"), run("d")) };
        let (a, b, c, d, e) = timeout(LONG, all).await.unwrap();
        for ready in [a, b, c, d, e] {
            assert_eq!(ready.unwrap(), "simple");
        }
        assert_eq!(attempts.0.borrow().len(), PLACES);
        drop(held);
    }

    #[tokio::test]
    async fn waiting_for_each_other_makes_none_simple() {
        let attempts = Arc::new(Attempts::default());
        // All of them, and those of one message.
        let working = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
        let limit = Duration::from_secs(2);
        let start = Instant::now();
        let mut all = vec![];
        for at in 0..30 {
            let (attempts, working) = (attempts.clone(), working.clone());
            let message = if at % 3 == 0 { "same".into() } else { at.to_string() };
            let counts = if at % 3 == 0 { 2 } else { 1 };
            let work = move |way: Way| {
                let most = [PLACES, 1];
                for (count, most) in working.iter().zip(most).take(counts) {
                    assert!(count.fetch_add(1, Ordering::SeqCst) < most);
                }
                sleep(Duration::from_millis(200));
                for count in working.iter().take(counts) {
                    count.fetch_sub(1, Ordering::SeqCst);
                }
                way.simple
            };
            all.push(tokio::spawn(async move { attempts.run(&message, limit, work).await }));
        }
        for one in all {
            assert!(!one.await.unwrap().unwrap());
        }
        // The last ones waited longer than one may take.
        assert!(start.elapsed() > limit);
    }

    #[tokio::test]
    async fn a_late_attempt_hears_that_it_may_stop() {
        let attempts = Attempts::default();
        let work = |way: Way| {
            while !way.simple && !way.given_up() {
                sleep(Duration::from_millis(5));
            }
            way.simple
        };
        assert!(attempts.run("a", SHORT, work).await.unwrap());
        all_end(&attempts).await;
    }

    #[tokio::test]
    async fn a_panic_in_time_is_an_error_and_gives_its_place_back() {
        let attempts = Attempts::default();
        let (held, signal) = signal();
        drop(held);
        assert!(attempts.run("a", LONG, waits(&signal, true)).await.is_err());
        assert!(attempts.0.borrow().is_empty());
    }
}
