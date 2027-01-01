//! Brings the window back when a process of WebView2 ends or hangs. Without this it stays blank, because Tauri and wry leave that to the app.
//! Also takes from WebView2 what belongs to a browser and not to Heron.

use crate::{startup, storage};
use std::{
    env,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewWindow};
use webview2_com::{
    take_pwstr, ContextMenuRequestedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2ContextMenuItem, ICoreWebView2Settings3, ICoreWebView2_11,
        COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND, COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    },
    ProcessFailedEventHandler,
};
use windows_core::Interface;

/// What stays in the menu of the right button, by the names of WebView2. The rest reloads, prints, saves, or leaves the
/// page, and a name that a later WebView2 adds stays out too. `spellCheck` is every spelling suggestion.
const STAYS: [&str; 11] = [
    "undo",
    "redo",
    "cut",
    "copy",
    "paste",
    "pasteAndMatchStyle",
    "selectAll",
    "spellCheck",
    "copyLinkLocation",
    "copyImage",
    "copyImageLocation",
];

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

/// Which entries of a menu to take out, the last one first, so that the others keep their places. `None` is a line. A
/// line stays only between two entries that stay.
fn taken_out(names: &[Option<String>]) -> Vec<usize> {
    let (mut out, mut line, mut above) = (Vec::new(), None, false);
    for (at, name) in names.iter().enumerate() {
        match name {
            None if above && line.is_none() => line = Some(at),
            Some(name) if STAYS.contains(&name.as_str()) => (line, above) = (None, true),
            _ => out.push(at),
        }
    }
    out.extend(line);
    out.sort_unstable_by(|a, b| b.cmp(a));
    out
}

/// The name of an entry in a menu, or `None` for a line.
///
/// # Safety
///
/// Only on the thread of the page.
unsafe fn entry(item: &ICoreWebView2ContextMenuItem) -> windows_core::Result<Option<String>> {
    let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
    item.Kind(&mut kind)?;
    if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR {
        return Ok(None);
    }
    let mut name = Default::default();
    item.Name(&mut name)?;
    Ok(Some(take_pwstr(name)))
}

/// Turns off the keys of a browser, such as F5 and Ctrl+P, and shortens the menu of the right button. The page still gets
/// the keys, so its own shortcuts work, and the keys that edit text stay with WebView2.
///
/// # Safety
///
/// Only on the thread of the page.
unsafe fn keep_to_heron(page: &ICoreWebView2) -> windows_core::Result<()> {
    page.Settings()?
        .cast::<ICoreWebView2Settings3>()?
        .SetAreBrowserAcceleratorKeysEnabled(false)?;
    let handler = ContextMenuRequestedEventHandler::create(Box::new(|_, asked| {
        let Some(asked) = asked else { return Ok(()) };
        // SAFETY: WebView2 gives these objects on the thread of the page, and `count` is there to be written.
        unsafe {
            let items = asked.MenuItems()?;
            let mut count = 0;
            items.Count(&mut count)?;
            let names = (0..count)
                .map(|at| entry(&items.GetValueAtIndex(at)?))
                .collect::<windows_core::Result<Vec<_>>>()?;
            for at in taken_out(&names) {
                items.RemoveValueAtIndex(at as u32)?;
            }
        }
        Ok(())
    }));
    let mut token = 0;
    page.cast::<ICoreWebView2_11>()?
        .add_ContextMenuRequested(&handler, &mut token)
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
        // Development needs F5 and the whole menu.
        if !tauri::is_dev() {
            // Without this, the keys and the menu of a browser stay.
            // SAFETY: as above, on the thread of the page.
            let _ = unsafe {
                webview
                    .controller()
                    .CoreWebView2()
                    .and_then(|page| keep_to_heron(&page))
            };
        }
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
    fn the_menu_keeps_what_edits_text_and_no_line_at_an_end() {
        let menu = |names: &str| {
            let mut names: Vec<_> = names
                .split(' ')
                .map(|name| (name != "-").then(|| name.to_string()))
                .collect();
            for at in taken_out(&names) {
                names.remove(at);
            }
            names
                .into_iter()
                .map(|name| name.unwrap_or("-".into()))
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(menu("back forward reload - saveAs print - createQrCode"), "");
        assert_eq!(
            menu("spellCheck spellCheck - emoji - undo redo - cut copy paste selectAll - print"),
            "spellCheck spellCheck - undo redo - cut copy paste selectAll"
        );
        assert_eq!(
            menu("- openLinkInNewWindow saveLinkAs copyLinkLocation - share"),
            "copyLinkLocation"
        );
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
