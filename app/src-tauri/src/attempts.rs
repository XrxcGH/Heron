//! Work on a message that may take too long. Nothing can stop a thread, so only a few of them may work at once.

use std::{sync::Arc, time::Duration};
use tokio::{
    sync::{watch, Semaphore},
    task::{spawn_blocking, JoinError},
    time::timeout,
};

/// How many full attempts work at once, with those that are late.
const PLACES: usize = 4;

pub struct Attempts {
    places: Arc<Semaphore>,
    /// How many places are held by attempts that took too long and still go on.
    late: watch::Sender<usize>,
}

impl Default for Attempts {
    fn default() -> Attempts {
        Attempts {
            places: Arc::new(Semaphore::new(PLACES)),
            late: watch::Sender::new(0),
        }
    }
}

impl Attempts {
    /// What `work(false)` gives, or `work(true)`, the simple way, when that takes longer than `limit` or when late attempts
    /// hold all places. The wait for a place does not count, because each attempt ahead gives its place back or is late
    /// within the limit. The simple way needs no place.
    pub async fn run<T: Send + 'static>(
        &self,
        limit: Duration,
        work: impl Fn(bool) -> T + Clone + Send + 'static,
    ) -> Result<T, JoinError> {
        let mut late = self.late.subscribe();
        let all_late = async { late.wait_for(|late| *late >= PLACES).await.is_ok() };
        let place = tokio::select! {
            biased;
            place = self.places.clone().acquire_owned() => place.ok(),
            _ = all_late => None,
        };
        if let Some(place) = place {
            let full = work.clone();
            let mut attempt = spawn_blocking(move || full(false));
            if let Ok(ready) = timeout(limit, &mut attempt).await {
                return ready;
            }
            self.late.send_modify(|late| *late += 1);
            let late = self.late.clone();
            tokio::spawn(async move {
                // Also after a panic. What it gives is dropped.
                let _ = attempt.await;
                late.send_modify(|late| *late -= 1);
                drop(place);
            });
        }
        spawn_blocking(move || work(true)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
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
    fn waits(signal: &Signal, panics: bool) -> impl Fn(bool) -> &'static str + Clone + Send + 'static {
        let signal = signal.clone();
        move |simple| {
            if simple {
                return "simple";
            }
            drop(signal.lock().map(|signal| signal.recv()));
            assert!(!panics, "on purpose");
            "full"
        }
    }

    #[tokio::test]
    async fn late_attempts_hold_their_places_until_they_end() {
        let attempts = Attempts::default();
        let (held, signal) = signal();
        for at in 0..PLACES {
            assert_eq!(attempts.run(SHORT, waits(&signal, at == 0)).await.unwrap(), "simple");
            assert_eq!(*attempts.late.borrow(), at + 1);
        }
        // All places are held, so the next one does not even begin in full, and does not wait.
        let start = Instant::now();
        let next = |simple| if simple { "simple" } else { "full" };
        assert_eq!(attempts.run(LONG, next).await.unwrap(), "simple");
        assert!(start.elapsed() < LONG / 2);
        // Each place is free again, also the one of the attempt that panics.
        drop(held);
        let all = attempts.places.acquire_many(PLACES as u32);
        drop(timeout(LONG, all).await.unwrap().unwrap());
        assert_eq!(*attempts.late.borrow(), 0);
        assert_eq!(attempts.run(LONG, next).await.unwrap(), "full");
    }

    #[tokio::test]
    async fn one_that_waits_gets_the_simple_way_when_all_others_are_late() {
        let attempts = Attempts::default();
        let (held, signal) = signal();
        let run = || attempts.run(SHORT, waits(&signal, false));
        let all = async { tokio::join!(run(), run(), run(), run(), run(), run()) };
        let (a, b, c, d, e, f) = timeout(LONG, all).await.unwrap();
        for ready in [a, b, c, d, e, f] {
            assert_eq!(ready.unwrap(), "simple");
        }
        assert_eq!(*attempts.late.borrow(), PLACES);
        drop(held);
    }

    #[tokio::test]
    async fn waiting_for_each_other_makes_none_simple() {
        let attempts = Arc::new(Attempts::default());
        let (working, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let limit = Duration::from_secs(2);
        let start = Instant::now();
        let mut all = vec![];
        for _ in 0..15 * PLACES {
            let (attempts, working, most) = (attempts.clone(), working.clone(), most.clone());
            let work = move |simple| {
                most.fetch_max(working.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                sleep(Duration::from_millis(200));
                working.fetch_sub(1, Ordering::SeqCst);
                simple
            };
            all.push(tokio::spawn(async move { attempts.run(limit, work).await }));
        }
        for one in all {
            assert!(!one.await.unwrap().unwrap());
        }
        // The last ones waited longer than one may take.
        assert!(start.elapsed() > limit && most.load(Ordering::SeqCst) <= PLACES);
    }

    #[tokio::test]
    async fn a_panic_in_time_is_an_error_and_gives_its_place_back() {
        let attempts = Attempts::default();
        let (held, signal) = signal();
        drop(held);
        assert!(attempts.run(LONG, waits(&signal, true)).await.is_err());
        assert_eq!(attempts.places.available_permits(), PLACES);
    }
}
