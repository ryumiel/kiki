// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(not(test), not(target_os = "ios")))]
use kiki_desktop_lib::run_desktop;

fn main() -> std::process::ExitCode {
    run_desktop(env!("CARGO_BIN_NAME"))
}

// Keep the self-spawning native tests in this harness.
#[cfg(any(test, target_os = "ios"))]
include!("desktop_app.rs");

#[cfg(all(test, target_os = "macos"))]
mod protected_rio;

#[cfg(any(test, target_os = "ios"))]
fn build_tauri_context() -> tauri::Context<tauri::Wry> {
    tauri::tauri_build_context!()
}

#[cfg(any(test, target_os = "ios"))]
fn run_desktop(target: &str) -> std::process::ExitCode {
    run_desktop_with_context(target, build_tauri_context)
}
