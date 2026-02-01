// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod bridge;
mod dcs;
mod overlay;
mod ptt;
mod settings;
mod supervisor;
mod vr;

use parking_lot::Mutex;
use std::sync::Arc;
use supervisor::{ProcessManager, ProcessStatus};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder},
    tray::{TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, State,
};
use vr::SteamVrOverlay;

struct AppState {
    process_manager: Arc<ProcessManager>,
    vr_overlay: Arc<Mutex<SteamVrOverlay>>,
}

#[tauri::command]
fn show_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[tauri::command]
fn hide_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

#[tauri::command]
fn start_core(state: State<AppState>) -> Result<(), String> {
    state.process_manager.start_core()
}

#[tauri::command]
fn stop_core(state: State<AppState>) -> Result<(), String> {
    state.process_manager.stop_core()
}

#[tauri::command]
fn start_agent(state: State<AppState>) -> Result<(), String> {
    state.process_manager.start_agent()
}

#[tauri::command]
fn stop_agent(state: State<AppState>) -> Result<(), String> {
    state.process_manager.stop_agent()
}

#[tauri::command]
fn get_process_status(state: State<AppState>) -> Vec<ProcessStatus> {
    state.process_manager.get_status()
}

#[tauri::command]
fn init_vr_overlay(state: State<AppState>) -> Result<(), String> {
    let mut vr = state.vr_overlay.lock();
    vr.init()?;
    vr.create_dashboard_overlay("com.jarvis.launcher", "Jarvis")?;
    Ok(())
}

#[tauri::command]
fn show_vr_overlay(state: State<AppState>) -> Result<(), String> {
    let vr = state.vr_overlay.lock();
    vr.show_overlay()
}

#[tauri::command]
fn hide_vr_overlay(state: State<AppState>) -> Result<(), String> {
    let vr = state.vr_overlay.lock();
    vr.hide_overlay()
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    let show_i = MenuItemBuilder::with_id("show", "Show").build(app)?;
    let hide_i = MenuItemBuilder::with_id("hide", "Hide").build(app)?;
    let quit_i = MenuItemBuilder::with_id("quit", "Quit").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[&show_i, &hide_i, &quit_i])
        .build()?;

    let _ = TrayIconBuilder::with_id("tray")
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "show" => {
                show_window(app.clone());
            }
            "hide" => {
                hide_window(app.clone());
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    let is_visible = window.is_visible().unwrap_or(false);
                    if is_visible {
                        let _ = window.hide();
                    } else {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
            }
        })
        .build(app)?;

    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let workspace_path = std::env::current_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("."))
                .parent()
                .unwrap_or(&std::path::PathBuf::from("."))
                .to_path_buf();

            let process_manager = Arc::new(ProcessManager::new(workspace_path)?);
            let vr_overlay = Arc::new(Mutex::new(SteamVrOverlay::new()));
            app.manage(AppState {
                process_manager,
                vr_overlay,
            });

            setup_tray(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            settings::get_settings,
            settings::save_settings,
            dcs::detect_dcs,
            dcs::get_dcs_saved_games_path,
            dcs::install_vaicom_scripts,
            dcs::restore_dcs_scripts,
            audio::devices::get_input_devices,
            audio::devices::get_output_devices,
            show_window,
            hide_window,
            start_core,
            stop_core,
            start_agent,
            stop_agent,
            get_process_status,
            init_vr_overlay,
            show_vr_overlay,
            hide_vr_overlay,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
