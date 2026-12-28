/// Opens the main window and runs until it closes.
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("Heron could not start");
}
