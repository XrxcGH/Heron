fn main() {
    // Without this list, every window could call every command. With it, a window needs a permission for each one.
    let commands = tauri_build::AppManifest::new().commands(&[
        "show_message",
        "hide_message",
        "open_link",
        "explain_tray",
        "tray_explained",
        "close_window",
        "quit",
        "set_unread",
        "choose_updates",
        "check_for_updates",
        "download_update",
        "restart_to_update",
        "open_mail",
        "start_again",
        "show_aside",
        "aside_told",
        "starts_with_windows",
        "set_start_with_windows",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands)).expect("Heron could not be built");
}
