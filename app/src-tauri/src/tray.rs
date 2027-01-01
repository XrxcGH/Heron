//! Keeps Heron in the tray after its window closes.

use crate::updates;
use std::{
    future::Future,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::Duration,
};
use tauri::{
    async_runtime::spawn,
    image::Image,
    menu::{Menu, MenuEvent, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Runtime, State, WebviewWindow, Window, WindowEvent,
};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};
use tokio::{sync::oneshot, time::sleep};

const ICON: Image<'static> = tauri::include_image!("icons/32x32.png");
const ID: &str = "tray";
/// Where the window is. The plugin saves only this by itself, because a minimized window no longer says that it was
/// maximized, and Heron would come back small, in the corner.
pub const PLACE: StateFlags = StateFlags::SIZE.union(StateFlags::POSITION);
/// What is kept of the window between two runs.
pub const KEPT: StateFlags = PLACE.union(StateFlags::MAXIMIZED);

/// Digits of 4 by 7 dots, and the plus sign. Each number is one row, and its highest bit is on the left.
const DIGITS: [[u8; 7]; 11] = [
    [6, 9, 9, 9, 9, 9, 6],
    [2, 6, 2, 2, 2, 2, 7],
    [6, 9, 1, 2, 4, 8, 15],
    [14, 1, 1, 6, 1, 1, 14],
    [2, 6, 10, 10, 15, 2, 2],
    [15, 8, 14, 1, 1, 9, 6],
    [6, 8, 14, 9, 9, 9, 6],
    [15, 1, 1, 2, 2, 4, 4],
    [6, 9, 9, 6, 9, 9, 6],
    [6, 9, 9, 7, 1, 1, 6],
    [0, 0, 4, 14, 4, 0, 0],
];
const PLUS: usize = 10;
/// Windows shows the icon at half its size on most screens, so each dot is two pixels wide.
const DOT: usize = 2;
/// How long the page has to show its words about the tray. After that the window closes without them.
const ANSWER_TIME: Duration = Duration::from_secs(2);
/// How long to wait before the count is drawn again, for example while Windows starts its taskbar.
const AGAIN: Duration = Duration::from_secs(5);
/// How often to look for the icon after a hidden start, before the window shows instead.
const TRIES: u32 = 12;

#[derive(Default)]
pub struct Tray {
    /// The last count, also when the icon could not show it.
    count: AtomicU32,
    /// Whether the count is waiting to be drawn again.
    waits: AtomicBool,
    /// Whether the page wants to tell the person about the tray before the window closes.
    explains: AtomicBool,
    /// The number of the question whether it does that, until the page answers. 0 if there is none.
    asked: AtomicU32,
    /// How many times the page was asked.
    questions: AtomicU32,
    /// Whether the page was told that nobody sees it.
    asleep: AtomicBool,
    /// Whether the window was maximized when it last was not minimized.
    maximized: AtomicBool,
}

/// What the close button does.
#[derive(Debug, PartialEq, Eq)]
enum Close {
    Quit,
    /// With the number of the question.
    Explain(u32),
    Hide,
}

impl Tray {
    fn close(&self, has_icon: bool) -> Close {
        // Without a tray icon, nobody could bring the window back.
        if !has_icon {
            return Close::Quit;
        }
        // Only once, so that a second click always closes the window.
        let explains = self.explains.swap(false, Ordering::Relaxed);
        if !explains {
            self.asked.store(0, Ordering::Relaxed);
            return Close::Hide;
        }
        let question = self.questions.fetch_add(1, Ordering::Relaxed) + 1;
        self.asked.store(question, Ordering::Relaxed);
        Close::Explain(question)
    }

    /// Draws the count. Says whether to try again later, which one caller does for all.
    fn draw(&self, draw: impl Fn(u32) -> bool) -> bool {
        let count = self.count.load(Ordering::Relaxed);
        // The count can change while an older one is drawn.
        let drawn = draw(count) && self.count.load(Ordering::Relaxed) == count;
        !drawn && !self.waits.swap(true, Ordering::Relaxed)
    }

    async fn draw_later(&self, draw: impl Fn(u32) -> bool) {
        loop {
            sleep(AGAIN).await;
            self.waits.store(false, Ordering::Relaxed);
            if !self.draw(&draw) {
                return;
            }
        }
    }

    /// Opens the window from wherever it is. The page draws first, so that the window does not show an old picture.
    fn open(&self, window: &impl Screen) {
        self.wake(window);
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.focus();
    }

    /// The page stops drawing after the window is gone, and hears events as before.
    fn hide(&self, window: &impl Screen) -> tauri::Result<()> {
        window.hide()?;
        self.sleep(window);
        Ok(())
    }

    fn wake(&self, window: &impl Screen) -> bool {
        let slept = self.asleep.swap(false, Ordering::Relaxed);
        if slept {
            let _ = window.draw_page(true);
        }
        slept
    }

    fn sleep(&self, window: &impl Screen) {
        if !self.asleep.swap(true, Ordering::Relaxed) {
            let _ = window.draw_page(false);
        }
    }

    /// Whether the window is maximized now and was not before, or the other way around.
    fn maximized_changed(&self, minimized: bool, maximized: bool) -> bool {
        !minimized && self.maximized.swap(maximized, Ordering::Relaxed) != maximized
    }

    /// Nobody sees a minimized window either.
    fn resized(&self, window: &impl Screen, minimized: bool) {
        if minimized {
            self.sleep(window);
        } else if window.is_visible() && self.wake(window) {
            // Windows gave the window focus while the page could not take it.
            let _ = window.focus_page();
        }
    }
}

/// The main window. Tests use their own.
trait Screen {
    /// Whether WebView2 draws the page. This hides or shows the part of the window that holds the page too.
    fn draw_page(&self, draws: bool) -> tauri::Result<()>;
    fn focus_page(&self) -> tauri::Result<()>;
    fn is_visible(&self) -> bool;
    fn show(&self) -> tauri::Result<()>;
    fn hide(&self) -> tauri::Result<()>;
    fn unminimize(&self) -> tauri::Result<()>;
    fn focus(&self) -> tauri::Result<()>;
}

impl<R: Runtime> Screen for WebviewWindow<R> {
    fn draw_page(&self, draws: bool) -> tauri::Result<()> {
        let page = self.as_ref();
        if draws {
            page.show()
        } else {
            page.hide()
        }
    }
    fn focus_page(&self) -> tauri::Result<()> {
        self.as_ref().set_focus()
    }
    fn is_visible(&self) -> bool {
        self.is_visible().unwrap_or(true)
    }
    fn show(&self) -> tauri::Result<()> {
        self.show()
    }
    fn hide(&self) -> tauri::Result<()> {
        self.hide()
    }
    fn unminimize(&self) -> tauri::Result<()> {
        self.unminimize()
    }
    fn focus(&self) -> tauri::Result<()> {
        self.set_focus()
    }
}

pub fn add(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id(ID)
        .icon(ICON)
        .tooltip("Heron")
        .menu(&menu(app)?)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if opens(&event) {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn menu<R: Runtime>(app: &impl Manager<R>) -> tauri::Result<Menu<R>> {
    let open = MenuItem::with_id(app, "open", "Open Heron", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    Menu::with_items(app, &[&open, &quit])
}

/// For the whole app, because an icon that is made again would add it once more.
pub fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    choose(event.id().as_ref(), || show(app), || updates::quit(app));
}

fn choose(item: &str, open: impl FnOnce(), quit: impl FnOnce()) {
    match item {
        "open" => open(),
        "quit" => quit(),
        _ => {}
    }
}

/// The right button opens the menu.
fn opens(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

/// Brings the window back, wherever it is.
pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        app.state::<Tray>().open(&window);
    }
}

/// Hides the window and says whether that worked.
pub fn hide(app: &AppHandle) -> bool {
    // Windows can end Heron in the tray without a word, and so can an installer.
    keep_window(app);
    let window = app.get_webview_window("main");
    window.is_some_and(|window| app.state::<Tray>().hide(&window).is_ok())
}

/// Writes the size and place of the window to disk. Only for the main thread, as the plugin's own events are.
pub fn keep_window(app: &AppHandle) {
    let window = app.get_webview_window("main");
    let minimized = window.is_some_and(|window| window.is_minimized().unwrap_or(false));
    let _ = app.save_window_state(saved(minimized));
}

/// What a save takes from the window. The rest stays as it was saved last.
fn saved(minimized: bool) -> StateFlags {
    if minimized {
        PLACE
    } else {
        KEPT
    }
}

/// Leaves a window that was made hidden as a closed one is. It shows when nothing could bring it back.
pub fn start_hidden(app: &AppHandle) {
    if !hide(app) {
        return show(app);
    }
    if has_icon(app) {
        return;
    }
    let app = app.clone();
    spawn(async move {
        let has_icon = || async {
            let (tell, told) = oneshot::channel();
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let _ = tell.send(has_icon(&handle));
            });
            told.await.unwrap_or(false)
        };
        if appears(has_icon).await {
            return;
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let window = handle.get_webview_window("main");
            // Not when the person opened it in the meantime.
            if window.is_some_and(|window| !window.is_visible().unwrap_or(false)) {
                show(&handle);
            }
        });
    });
}

/// Whether the icon comes in time. At sign-in, Heron can start before the taskbar.
async fn appears<F: Future<Output = bool>>(has_icon: impl Fn() -> F) -> bool {
    for _ in 0..TRIES {
        sleep(AGAIN).await;
        if has_icon().await {
            return true;
        }
    }
    false
}

/// Whether the icon is really there. Makes it again if not, because the library says nothing when Windows refuses it, and adds it again
/// only when the taskbar starts anew. Only for the main thread.
fn has_icon(app: &AppHandle) -> bool {
    let count = app.state::<Tray>().count.load(Ordering::Relaxed);
    if draw_icon(app, count) {
        return true;
    }
    drop(app.remove_tray_by_id(ID));
    add(app).is_ok() && draw_icon(app, count)
}

/// Fails while Windows has no taskbar, and for an icon that it refused.
fn draw_icon(app: &AppHandle, count: u32) -> bool {
    app.tray_by_id(ID).is_some_and(|tray| {
        let drawn = tray.set_icon(Some(icon(count)));
        drawn.and_then(|()| tray.set_tooltip(Some(tooltip(count)))).is_ok()
    })
}

/// Closing the window only hides it, so mail keeps arriving.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let app = window.app_handle();
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            close(app);
        }
        WindowEvent::Resized(_) => {
            if let Some(main) = app.get_webview_window("main") {
                let minimized = window.is_minimized().unwrap_or(false);
                let tray = app.state::<Tray>();
                tray.resized(&main, minimized);
                if tray.maximized_changed(minimized, window.is_maximized().unwrap_or(false)) {
                    keep_soon(app.clone());
                }
            }
        }
        _ => {}
    }
}

/// Saves after this event, because the plugin can be in the middle of restoring the window, and would wait for itself.
fn keep_soon(app: AppHandle) {
    spawn(async move {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || keep_window(&handle));
    });
}

fn close(app: &AppHandle) {
    match app.state::<Tray>().close(has_icon(app)) {
        Close::Quit => updates::quit(app),
        Close::Explain(question) => explain(app.clone(), question),
        Close::Hide => {
            if !hide(app) {
                updates::quit(app);
            }
        }
    }
}

/// Asks the page to tell the person about the tray, and closes the window if the page does not answer.
fn explain(app: AppHandle, question: u32) {
    // The taskbar can close a minimized window, and nobody would see the words there.
    let window = app.get_webview_window("main");
    if window.is_some_and(|window| window.is_minimized().unwrap_or(false)) {
        show(&app);
    }
    let _ = app.emit_to("main", "closing", ());
    spawn(close_without_answer(app, question, close));
}

/// Does nothing when the window was closed again since, because that question has its own time.
async fn close_without_answer<R: Runtime>(
    app: AppHandle<R>,
    question: u32,
    close: impl FnOnce(&AppHandle<R>) + Send + 'static,
) {
    sleep(ANSWER_TIME).await;
    let handle = app.clone();
    // The main thread also opens the window. On another one, the window could open while it is only half hidden, and stay blank.
    let _ = app.run_on_main_thread(move || {
        if handle.state::<Tray>().asked.load(Ordering::Relaxed) == question {
            close(&handle);
        }
    });
}

/// The page says whether it wants to tell the person about the tray before the window closes.
#[tauri::command]
pub fn explain_tray(tray: State<Tray>, explains: bool) {
    tray.explains.store(explains, Ordering::Relaxed);
}

/// The page shows its words, so the window waits for the person.
#[tauri::command]
pub fn tray_explained(tray: State<Tray>) {
    tray.asked.store(0, Ordering::Relaxed);
}

#[tauri::command]
pub fn close_window(app: AppHandle) {
    close(&app);
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    updates::quit(&app);
}

/// Shows how many conversations in the inboxes are unread.
#[tauri::command]
pub fn set_unread(app: AppHandle, tray: State<Tray>, count: u32) {
    tray.count.store(count, Ordering::Relaxed);
    let handle = app.clone();
    let draw = move |count| handle.tray_by_id(ID).is_none() || draw_icon(&handle, count);
    if tray.draw(&draw) {
        spawn(async move { app.state::<Tray>().draw_later(draw).await });
    }
}

fn tooltip(count: u32) -> String {
    match count {
        0 => "Heron".into(),
        _ => format!("Heron, {count} unread"),
    }
}

/// The icon, with the count on a white field at its lower edge.
fn icon(count: u32) -> Image<'static> {
    let glyphs = match count {
        0 => return ICON,
        1..=9 => vec![count as usize],
        10..=99 => vec![count as usize / 10, count as usize % 10],
        _ => vec![9, 9, PLUS],
    };
    let (side, mut pixels) = (ICON.width() as usize, ICON.rgba().to_vec());
    let mut paint = |x: usize, y: usize, color: [u8; 4]| pixels[(y * side + x) * 4..][..4].copy_from_slice(&color);
    // One dot around the digits and between them.
    let width = (glyphs.len() * 5 + 1) * DOT;
    let height = 9 * DOT;
    let (left, top) = (side - width, side - height);
    for y in top..side {
        for x in left..side {
            paint(x, y, [255; 4]);
        }
    }
    for (at, glyph) in glyphs.iter().enumerate() {
        for y in 0..7 * DOT {
            for x in 0..4 * DOT {
                if DIGITS[*glyph][y / DOT] & (8 >> (x / DOT)) != 0 {
                    paint(left + (at * 5 + 1) * DOT + x, top + DOT + y, [0, 0, 0, 255]);
                }
            }
        }
    }
    Image::new_owned(pixels, ICON.width(), ICON.height())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        mem,
        sync::mpsc::channel,
        thread,
    };
    use tauri::{
        test::{mock_builder, mock_context, noop_assets},
        RunEvent, WebviewWindowBuilder,
    };

    /// A window that notes what it was told, in order.
    struct Noted {
        told: RefCell<Vec<&'static str>>,
        visible: Cell<bool>,
        stuck: bool,
    }

    impl Noted {
        fn new() -> Noted {
            Noted {
                told: RefCell::default(),
                visible: Cell::new(true),
                stuck: false,
            }
        }
        fn note(&self, what: &'static str) -> tauri::Result<()> {
            self.told.borrow_mut().push(what);
            Ok(())
        }
        fn told(&self) -> Vec<&'static str> {
            mem::take(&mut self.told.borrow_mut())
        }
    }

    impl Screen for Noted {
        fn draw_page(&self, draws: bool) -> tauri::Result<()> {
            self.note(if draws { "draw" } else { "stop drawing" })
        }
        fn focus_page(&self) -> tauri::Result<()> {
            self.note("focus page")
        }
        fn is_visible(&self) -> bool {
            self.visible.get()
        }
        fn show(&self) -> tauri::Result<()> {
            self.visible.set(true);
            self.note("show")
        }
        fn hide(&self) -> tauri::Result<()> {
            if self.stuck {
                return Err(tauri::Error::WindowNotFound);
            }
            self.visible.set(false);
            self.note("hide")
        }
        fn unminimize(&self) -> tauri::Result<()> {
            self.note("unminimize")
        }
        fn focus(&self) -> tauri::Result<()> {
            self.note("focus")
        }
    }

    #[test]
    fn a_minimized_window_stays_saved_as_maximized() {
        let tray = Tray::default();
        assert!(!tray.maximized_changed(false, false));
        assert!(tray.maximized_changed(false, true));
        assert!(!tray.maximized_changed(false, true));
        // Minimized, it no longer says that it is maximized.
        assert!(!tray.maximized_changed(true, false));
        assert!(!tray.maximized_changed(false, true));
        assert!(tray.maximized_changed(false, false));
        assert!(!saved(true).contains(StateFlags::MAXIMIZED) && saved(false).contains(StateFlags::MAXIMIZED));
    }

    #[test]
    fn a_hidden_start_stays_hidden_whatever_was_kept_of_the_window() {
        assert!(!KEPT.contains(StateFlags::VISIBLE));
    }

    #[test]
    fn the_page_draws_only_while_the_window_shows() {
        let (tray, window) = (Tray::default(), Noted::new());
        tray.hide(&window).unwrap();
        assert_eq!(window.told(), ["hide", "stop drawing"]);
        // Windows can still change the size of a hidden window.
        tray.resized(&window, false);
        tray.resized(&window, true);
        assert!(window.told().is_empty());
        tray.open(&window);
        assert_eq!(window.told(), ["draw", "show", "unminimize", "focus"]);
        // The same for a minimized window, and once is enough while the person changes the size.
        tray.resized(&window, true);
        assert_eq!(window.told(), ["stop drawing"]);
        tray.resized(&window, false);
        tray.resized(&window, false);
        assert_eq!(window.told(), ["draw", "focus page"]);
        tray.resized(&window, true);
        tray.open(&window);
        assert_eq!(window.told(), ["stop drawing", "draw", "show", "unminimize", "focus"]);
        // A window that stays must not lose its page.
        let stuck = Noted {
            stuck: true,
            ..Noted::new()
        };
        assert!(tray.hide(&stuck).is_err());
        assert!(stuck.told().is_empty());
    }

    #[test]
    fn only_the_first_close_explains_the_tray() {
        let tray = Tray::default();
        assert_eq!(tray.close(true), Close::Hide);
        tray.explains.store(true, Ordering::Relaxed);
        assert_eq!(tray.close(false), Close::Quit);
        assert_eq!(tray.close(true), Close::Explain(1));
        assert_eq!(tray.asked.load(Ordering::Relaxed), 1);
        // A page that does not answer cannot keep the window open, and the wait for its answer is over.
        assert_eq!(tray.close(true), Close::Hide);
        assert_eq!(tray.asked.load(Ordering::Relaxed), 0);
        // The next question is another one, so that the wait for the first cannot end it.
        tray.explains.store(true, Ordering::Relaxed);
        assert_eq!(tray.close(true), Close::Explain(2));
    }

    /// Waits for the answer to question 1 while this one is open, and says which threads closed the window.
    fn closed_on(asked: u32) -> Vec<thread::ThreadId> {
        let app = mock_builder()
            .manage(Tray::default())
            .build(mock_context(noop_assets()))
            .unwrap();
        WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        app.state::<Tray>().asked.store(asked, Ordering::Relaxed);
        let (says, closed) = channel();
        app.run_return(move |app, event| {
            if let RunEvent::Ready = event {
                let (app, says) = (app.clone(), says.clone());
                thread::spawn(move || {
                    let time = tokio::runtime::Builder::new_current_thread()
                        .enable_time()
                        .start_paused(true)
                        .build()
                        .unwrap();
                    let close = move |_: &AppHandle<_>| says.send(thread::current().id()).unwrap();
                    time.block_on(close_without_answer(app.clone(), 1, close));
                    // The app stops with its last window.
                    app.get_webview_window("main").unwrap().destroy().unwrap();
                });
            }
        });
        closed.try_iter().collect()
    }

    #[test]
    fn a_page_that_does_not_answer_is_closed_on_the_main_thread() {
        assert_eq!(closed_on(1), [thread::current().id()]);
        assert!(closed_on(0).is_empty());
        assert!(closed_on(2).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_count_shows_once_there_is_a_taskbar() {
        let (tray, taskbar, shown) = (Tray::default(), Cell::new(false), Cell::new(None));
        let draw = |count| {
            if taskbar.get() {
                shown.set(Some(count));
            }
            taskbar.get()
        };
        tray.count.store(5, Ordering::Relaxed);
        assert!(tray.draw(draw), "nobody tries again");
        tray.count.store(6, Ordering::Relaxed);
        assert!(!tray.draw(draw), "two try again");
        let explorer = async {
            sleep(AGAIN * 3).await;
            assert_eq!(shown.get(), None);
            taskbar.set(true);
        };
        tokio::join!(tray.draw_later(draw), explorer);
        assert_eq!(shown.get(), Some(6));
        // It works again after that.
        taskbar.set(false);
        assert!(tray.draw(draw));
    }

    #[tokio::test(start_paused = true)]
    async fn a_hidden_start_waits_for_the_icon_and_not_forever() {
        let asked = Cell::new(0);
        let there_at = |last: u32| {
            asked.set(0);
            let asked = &asked;
            appears(move || async move {
                asked.set(asked.get() + 1);
                asked.get() == last
            })
        };
        assert!(there_at(3).await);
        assert_eq!(asked.get(), 3);
        assert!(!there_at(TRIES + 1).await);
        assert_eq!(asked.get(), TRIES);
    }

    #[test]
    fn a_count_that_changes_while_it_is_drawn_is_drawn_again() {
        let tray = Tray::default();
        let changes = |_| {
            tray.count.store(7, Ordering::Relaxed);
            true
        };
        assert!(tray.draw(changes));
    }

    #[test]
    fn the_menu_opens_and_quits() {
        let app = mock_builder().build(mock_context(noop_assets())).unwrap();
        let items = menu(app.handle()).unwrap().items().unwrap();
        let said: Vec<_> = items
            .iter()
            .map(|item| {
                let done = Cell::new("nothing");
                choose(item.id().as_ref(), || done.set("open"), || done.set("quit"));
                (item.as_menuitem().unwrap().text().unwrap(), done.get())
            })
            .collect();
        assert_eq!(said, [("Open Heron".into(), "open"), ("Quit".into(), "quit")]);
    }

    #[test]
    fn a_left_click_opens_the_window() {
        let click = |button, button_state| TrayIconEvent::Click {
            id: ID.into(),
            position: Default::default(),
            rect: Default::default(),
            button,
            button_state,
        };
        assert!(opens(&click(MouseButton::Left, MouseButtonState::Up)));
        // Only once for each click, and not when the menu opens.
        assert!(!opens(&click(MouseButton::Left, MouseButtonState::Down)));
        assert!(!opens(&click(MouseButton::Right, MouseButtonState::Up)));
    }

    /// The lower right part of an icon, one character for each dot.
    fn drawn(count: u32) -> Vec<String> {
        let icon = icon(count);
        let black = |x: usize, y: usize| icon.rgba()[(y * 32 + x) * 4..][..4] == [0, 0, 0, 255];
        let row = |y: usize| (1..16).map(|x| if black(x * 2, y * 2) { '#' } else { '.' }).collect();
        (8..15).map(row).collect()
    }

    #[test]
    fn the_icon_shows_the_count() {
        assert_eq!(icon(0).rgba(), ICON.rgba());
        let ends = |count, end: &str| assert!(drawn(count)[0].ends_with(end), "{count}: {:#?}", drawn(count));
        ends(7, "####.");
        ends(12, "..#...##..");
        // A number that does not fit says so.
        for count in [100, 5000, u32::MAX] {
            assert_eq!(
                drawn(count),
                [
                    ".##...##.......",
                    "#..#.#..#......",
                    "#..#.#..#..#...",
                    ".###..###.###..",
                    "...#....#..#...",
                    "...#....#......",
                    ".##...##.......",
                ]
            );
        }
        assert_eq!(
            (tooltip(0).as_str(), tooltip(5000).as_str()),
            ("Heron", "Heron, 5000 unread")
        );
    }
}
