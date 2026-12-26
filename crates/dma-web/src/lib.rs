// Implements 1:2:1a, 8:1:1a, 13:7:5e

pub mod api;
pub mod app;
pub mod audio;
pub mod components;
pub mod copy;
pub mod export;
pub mod pages;

use wasm_bindgen::prelude::*;

pub const WEB_UI_VERSION: &str = "0.1.0";

#[wasm_bindgen(start)]
pub fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
