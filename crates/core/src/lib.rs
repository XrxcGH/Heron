//! What Heron knows about messages and conversations. Nothing here uses the network, the database, or the window.

mod body;
mod clean;
mod conversation;
mod growth;
mod message;

pub use body::{body, Body};
pub use clean::{clean, clean_simply, text_to_html, Cleaned, Link, Picture, Pictures};
pub use conversation::{conversation_for, Lookup, Placement};
pub use message::{content, parse, rebuild, text, Attachment, Parsed, Part, Stored, Text};

/// Checks that the time of `work` grows with the length of what `make` gives, and not with its square. It compares two
/// lengths on the same computer, so a slow one is no reason to fail.
#[cfg(test)]
fn grows_evenly(name: &str, length: usize, make: impl Fn(usize) -> String, work: impl Fn(&str)) {
    let time = |length| {
        let text = make(length);
        let once = || {
            let start = std::time::Instant::now();
            work(&text);
            start.elapsed()
        };
        once().min(once())
    };
    let (short, long) = (time(length), time(8 * length));
    // Eight times the time is even, and 64 times is the square. The second is for a pause of the computer.
    assert!(
        long < short * 24 + std::time::Duration::from_secs(1),
        "{name}: {short:?}, then {long:?}"
    );
}
