//! Brings the window back when a process of WebView2 ends or hangs. Without this it stays blank, because Tauri and wry leave that to the app.

use crate::{startup, storage};
use std::{
    env,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    },
    ProcessFailedEventHandler,
};

/// A failure this soon after the last one is left alone, so that nothing loops.
const SOON: Duration = Duration::from_secs(60);
/// A page that has not answered for this long does not come back by itself.
const HUNG: Duration = Duration::from_secs(30);
/// Tells the Heron that this one starts why it was started.
const RESTARTED: &str = "HERON_RESTARTED";

#[derive(Debug, PartialEq, Eq)]
enum Recovery {
    Reload,
    Restart,
}

#[derive(Default)]
struct Failures {
    /// When Heron last did something about one.
    acted: Option<Instant>,
    given_up: bool,
    /// When it last loaded the page again because the process of a message ended.
    message: Option<Instant>,
    /// Since when the page has not answered, and when that was last said.
    silent: Option<(Instant, Instant)>,
}

impl Failures {
    fn answer(&mut self, kind: COREWEBVIEW2_PROCESS_FAILED_KIND, now: Instant) -> Option<Recovery> {
        let recovery = match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => Recovery::Restart,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => Recovery::Reload,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                // WebView2 says this again and again while it lasts.
                let since = match self.silent {
                    Some((since, last)) if now - last < SOON => since,
                    _ => now,
                };
                self.silent = Some((since, now));
                if now - since < HUNG {
                    return None;
                }
                Recovery::Reload
            }
            // The message is blank. Both processes can end together, so this one never counts against the page itself.
            // shortcut: this loads the whole page again, which must change before Heron can write mail, or it would lose unsent text.
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => {
                let soon = |at: Option<Instant>| at.is_some_and(|at| now - at < SOON);
                if self.given_up || soon(self.acted) || soon(self.message) {
                    return None;
                }
                self.message = Some(now);
                return Some(Recovery::Reload);
            }
            // The others leave the window as it is.
            _ => return None,
        };
        self.silent = None;
        self.given_up |= self.acted.is_some_and(|acted| now - acted < SOON);
        if self.given_up {
            return None;
        }
        self.acted = Some(now);
        Some(recovery)
    }
}

/// Only for the main window, once.
pub fn watch(window: &WebviewWindow) -> tauri::Result<()> {
    let mut failures = Failures::default();
    if env::var_os(RESTARTED).is_some() {
        env::remove_var(RESTARTED);
        failures.acted = Some(Instant::now());
    }
    let main = window.clone();
    window.as_ref().with_webview(move |webview| {
        let handler = ProcessFailedEventHandler::create(Box::new(move |page, failed| {
            let Some(failed) = failed else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            // SAFETY: WebView2 gives this object for the time of the call, and `kind` is there to be written.
            unsafe { failed.ProcessFailedKind(&mut kind)? };
            match failures.answer(kind, Instant::now()) {
                Some(Recovery::Reload) => {
                    if let Some(page) = page {
                        // SAFETY: a call on the thread of the page, which is where WebView2 calls this.
                        unsafe { page.Reload()? };
                    }
                }
                Some(Recovery::Restart) => restart(&main),
                None => {}
            }
            Ok(())
        }));
        let mut token = 0;
        // Without this, a failure leaves the window blank, and nothing else is lost.
        // SAFETY: `with_webview` runs this on the thread of the page, and WebView2 keeps the handler.
        let _ = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|page| page.add_ProcessFailed(&handler, &mut token))
        };
    })
}

/// The whole of WebView2 ended, and only a new Heron gets another one.
fn restart(window: &WebviewWindow) {
    let app = window.app_handle();
    storage::close(app);
    env::set_var(RESTARTED, "1");
    startup::restart_with_window(window.is_visible().unwrap_or(true));
    app.request_restart();
}

#[cfg(test)]
mod tests {
    use super::*;
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED;

    const BROWSER: COREWEBVIEW2_PROCESS_FAILED_KIND = COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
    const EXITED: COREWEBVIEW2_PROCESS_FAILED_KIND = COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED;
    const MESSAGE: COREWEBVIEW2_PROCESS_FAILED_KIND = COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED;
    const SILENT: COREWEBVIEW2_PROCESS_FAILED_KIND = COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE;

    #[test]
    fn a_process_that_ended_is_answered_once() {
        let start = Instant::now();
        let mut failures = Failures::default();
        assert_eq!(
            failures.answer(COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED, start),
            None
        );
        assert_eq!(failures.answer(EXITED, start), Some(Recovery::Reload));
        assert_eq!(failures.answer(BROWSER, start + SOON), Some(Recovery::Restart));
        // Again within a minute, and Heron stops trying for good.
        assert_eq!(failures.answer(EXITED, start + SOON + HUNG), None);
        assert_eq!(failures.answer(EXITED, start + 10 * SOON), None);
    }

    #[test]
    fn a_message_that_ended_does_not_count_against_the_page() {
        let start = Instant::now();
        let mut failures = Failures::default();
        assert_eq!(failures.answer(MESSAGE, start), Some(Recovery::Reload));
        assert_eq!(failures.answer(MESSAGE, start + HUNG), None);
        // The process of the page ends with it, before or after.
        assert_eq!(failures.answer(EXITED, start + HUNG), Some(Recovery::Reload));
        assert_eq!(failures.answer(MESSAGE, start + SOON), None);
        assert_eq!(failures.answer(EXITED, start + HUNG + SOON), Some(Recovery::Reload));
    }

    #[test]
    fn only_a_page_that_stays_silent_is_loaded_again() {
        let start = Instant::now();
        let mut failures = Failures::default();
        // Busy for a moment, and much later once more.
        assert_eq!(failures.answer(SILENT, start), None);
        assert_eq!(failures.answer(SILENT, start + 5 * SOON), None);
        assert_eq!(failures.answer(SILENT, start + 5 * SOON + HUNG / 2), None);
        assert_eq!(failures.answer(SILENT, start + 5 * SOON + HUNG), Some(Recovery::Reload));
    }
}
