//! Keeps Heron in the tray after its window closes.

use crate::updates;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    App, AppHandle, Manager, Window, WindowEvent,
};

const ICON: Image<'static> = tauri::include_image!("icons/32x32.png");
const ID: &str = "tray";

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

pub fn add(app: &App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Heron", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    TrayIconBuilder::with_id(ID)
        .icon(ICON)
        .tooltip("Heron")
        .menu(&Menu::with_items(app, &[&open, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show(app),
            "quit" => updates::quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Brings the window back, wherever it is.
pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Closing the window only hides it, so mail keeps arriving.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        // Without a tray icon, nobody could bring the window back.
        api.prevent_close();
        if window.app_handle().tray_by_id(ID).is_none() || window.hide().is_err() {
            updates::quit(window.app_handle());
        }
    }
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    updates::quit(&app);
}

/// Shows how many conversations in the inboxes are unread.
#[tauri::command]
pub fn set_unread(app: AppHandle, count: u32) {
    if let Some(tray) = app.tray_by_id(ID) {
        let _ = tray.set_icon(Some(icon(count)));
        let _ = tray.set_tooltip(Some(tooltip(count)));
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
