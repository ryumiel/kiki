// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(all(not(test), not(target_os = "ios")))]
use kiki_desktop_lib::run_desktop;

fn main() -> std::process::ExitCode {
    run_desktop(env!("CARGO_BIN_NAME"))
}

// Keep the original standalone exporter and self-spawning tests in this harness.
#[cfg(any(test, target_os = "ios"))]
include!("desktop_app.rs");
