// Implements 13:7:1a, 13:7:5d — wraps the trunk-built site in a desktop window. Build the site first with
// DMA_API_BASE set to the service's address, since the window does not share its origin.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("could not start sudo.date");
}
