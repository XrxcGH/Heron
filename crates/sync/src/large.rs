//! One sync of a large mailbox, with the real engine and the real, encrypted store. It takes minutes, so it runs only when
//! asked for: `gh workflow run build.yml -f large=true`, or with `HERON_LARGE` for another number of messages.

use crate::{
    tests::{Rig, TestHost},
    Event, ImapError, SyncError,
};
use heron_net::imap::made_up::{State as Made, ALL_MAIL};
use heron_store::{Folder, View};
use std::{
    env, fs,
    time::{Duration, Instant},
};
use tokio::time::sleep;

/// On GitHub on December 31, 2026: 180 s for the first copy, 118 s for the new numbers, 0.1 s without news, and 26 MB. So
/// only a real change for the worse fails.
const LONGEST_COPY: Duration = Duration::from_secs(15 * 60);
const LONGEST_LOOK: Duration = Duration::from_secs(10);
const MOST_MEMORY: u64 = 100 << 20;

/// A line of the kernel's numbers for this process, in bytes. Only Linux has them.
fn memory(name: &str) -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix(name))?;
    Some(
        line.trim_start_matches(':')
            .trim()
            .strip_suffix(" kB")?
            .parse::<u64>()
            .ok()?
            << 10,
    )
}

fn stored(host: &TestHost) -> usize {
    let store = host.store.borrow();
    let account = store.accounts().unwrap().remove(0).uid;
    store.count_messages(&account).unwrap()
}

/// How many conversations the inbox has, and the ids of the first thousand.
fn inbox(host: &TestHost) -> (usize, Vec<String>) {
    let view = View {
        account: None,
        folder: Folder::Inbox,
    };
    let found = host.store.borrow().list(&view, 0, 1000, &[]).unwrap();
    let mut ids: Vec<String> = found.rows.into_iter().map(|row| row.id).collect();
    ids.sort();
    (found.total, ids)
}

/// Prints how long `what` took and the most memory so far beyond that of the made-up server.
fn report(what: &str, start: Instant, limit: Duration, before: Option<u64>) {
    let took = start.elapsed();
    let most = memory("VmHWM")
        .zip(before)
        .map(|(most, before)| most.saturating_sub(before));
    let megabytes = most.map_or_else(|| "not measured".into(), |most| format!("{} MB", most >> 20));
    println!("LARGE {what}: {:.1} s, most memory {megabytes}", took.as_secs_f64());
    assert!(took < limit, "{what} took {took:?}");
    assert!(most.is_none_or(|most| most < MOST_MEMORY), "{what} used {megabytes}");
}

#[tokio::test]
#[ignore = "takes minutes"]
async fn a_large_mailbox_is_copied_and_followed() {
    let count: u32 = env::var("HERON_LARGE").map_or(50_000, |count| count.parse().unwrap());
    let all = count as usize;
    let mut rig = Rig::new(Made::gmail(count)).await;
    // Forgets the highest use until now.
    let _ = fs::write("/proc/self/clear_refs", "5");
    let before = memory("VmRSS");

    // The connection ends on the way, and then Heron does.
    let start = Instant::now();
    rig.server.state().cut = Some(all * 100);
    assert!(matches!(rig.sync().await, Err(SyncError::Imap(ImapError::Lost))));
    let first = stored(&rig.host);
    assert!(first > 0 && first < all, "{first} arrived before the cut");
    rig.host.events.take();
    let half = async {
        let arrived = |one: &Event| matches!(one, Event::Progress { done, total } if done * 2 >= *total);
        while !rig.host.events.borrow().iter().any(arrived) {
            sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::select! {
        done = rig.sync() => panic!("it ended before it was stopped: {done:?}"),
        () = half => {}
    }
    rig.host = rig.host.reopened();
    let second = stored(&rig.host);
    assert!(second > first && second < all, "{second} arrived before the stop");
    rig.sync().await.unwrap();
    assert_eq!(stored(&rig.host), all);
    report("first copy, with a cut and a stop", start, LONGEST_COPY, before);

    rig.loaded();
    rig.host.events.take();
    let start = Instant::now();
    rig.sync().await.unwrap();
    report("nothing new", start, LONGEST_LOOK, before);
    assert_eq!(rig.loaded(), [""; 0]);
    assert_eq!(rig.host.events.take(), []);

    let start = Instant::now();
    let copy = inbox(&rig.host);
    report("the first rows of the inbox", start, Duration::from_secs(5), before);
    let start = Instant::now();
    rig.server.renumber(ALL_MAIL);
    rig.sync().await.unwrap();
    report("every message under a new number", start, LONGEST_COPY, before);
    assert_eq!((stored(&rig.host), inbox(&rig.host)), (all, copy));

    // Every fifth message goes, each from another conversation or the whole of it.
    let gone: Vec<u32> = {
        let mut state = rig.server.state();
        state.folder(ALL_MAIL).mail.keys().copied().step_by(5).collect()
    };
    for &uid in &gone {
        rig.server.delete(ALL_MAIL, uid);
    }
    rig.loaded();
    let start = Instant::now();
    rig.sync().await.unwrap();
    report("every fifth message deleted", start, LONGEST_COPY, before);
    assert_eq!(rig.loaded(), [""; 0]);
    assert_eq!(stored(&rig.host), all - gone.len());
}
