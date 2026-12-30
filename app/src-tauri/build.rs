fn main() {
    // Without this list, every window could call every command. With it, a window needs a permission for each one.
    let commands =
        tauri_build::AppManifest::new().commands(&["show_message", "hide_message", "open_link", "quit", "set_unread"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands)).expect("Heron could not be built");
}
