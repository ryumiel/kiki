// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "ios"))]
use kiki_desktop_lib::run_desktop;

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    let _spatial =
        (env!("CARGO_BIN_NAME") == "kiki-integration").then(kiki_runtime::spatial::start);
    run_desktop(env!("CARGO_BIN_NAME"))
}

#[cfg(target_os = "ios")]
include!("desktop_app.rs");

#[cfg(target_os = "ios")]
fn build_tauri_context() -> tauri::Context<tauri::Wry> {
    tauri::tauri_build_context!()
}

#[cfg(target_os = "ios")]
fn run_desktop(target: &str) -> std::process::ExitCode {
    run_desktop_with_context(target, build_tauri_context)
}
