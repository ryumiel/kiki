// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(target_os = "ios"))]
use kiki_desktop_lib::run_desktop;

fn main() -> std::process::ExitCode {
    run_desktop(env!("CARGO_BIN_NAME"))
}

#[cfg(target_os = "ios")]
include!("desktop_app.rs");
