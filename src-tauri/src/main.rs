// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// CEF re-launches this executable for its renderer/GPU/utility subprocesses (`--type=…`);
// the entry-point macro dispatches those before run() — before clap or the GPU re-exec see them.
#[tauri_runtime_cef::cef_entry_point]
fn main() {
    omnideck_lib::run()
}
