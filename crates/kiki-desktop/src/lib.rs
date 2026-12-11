//! Native application composition for desktop and iOS.

#[cfg(all(not(target_os = "ios"), not(test)))]
pub fn run_desktop(target: &str) -> std::process::ExitCode {
    kiki_desktop_app::run_desktop_with_context(target, || tauri::tauri_build_context!())
}

// Mobile composition has no local Core, Rio supervisor, tray or provider services.
#[cfg(target_os = "ios")]
mod audio_status;
#[cfg(target_os = "ios")]
mod client;
#[cfg(target_os = "ios")]
pub use client::{
    BaseDefinition, BaseDefinitionIdentity, BaseDefinitionObservation, BaseDefinitionOperation,
    BaseDefinitionStatusTool, ClientActivityInvocation, ClientActivityModule,
    ClientActivityOperation, ClientState,
};

#[cfg(target_os = "ios")]
pub use client::{
    PrivateTaskDispatch, PrivateTaskOperation, PrivateTaskOwner, PrivateTaskReply,
    PrivateTaskStatus,
};

#[cfg(target_os = "ios")]
mod client_state;
#[cfg(target_os = "ios")]
mod client_transport;
#[cfg(all(test, target_os = "ios"))]
#[path = "../../kiki-desktop-contracts/src/contract_exports.rs"]
mod contract_exports;
#[cfg(target_os = "ios")]
mod error;
#[cfg(target_os = "ios")]
mod ios_rio_profile;
#[cfg(target_os = "ios")]
mod media_policy;
#[cfg(target_os = "ios")]
mod native_client;
#[cfg(target_os = "ios")]
#[path = "ios_media.rs"]
mod native_media;
#[cfg(target_os = "ios")]
mod protected_rio;
#[cfg(target_os = "ios")]
mod rio_discovery;
#[cfg(all(test, not(target_os = "ios")))]
#[path = "rio_discovery/resolver.rs"]
mod rio_discovery_resolver;

#[cfg(target_os = "ios")]
#[tauri::mobile_entry_point]
pub fn run() {
    tauri::Builder::default()
        .manage(client_state::DocumentGate::default())
        .on_page_load(client_state::page_load)
        .on_window_event(client_state::window_event)
        .setup(|app| {
            use tauri::Manager;
            let path = app.path().app_config_dir()?.join("rio-endpoint.txt");
            let endpoint = std::fs::read_to_string(path).unwrap_or_default();
            // Loading a saved destination never grants attachment or media authority.
            app.manage(client::ClientState::unavailable(endpoint));
            ios_rio_profile::observe_activity();
            audio_status::install(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap,
            audio_status::get_audio_status,
            client::get_client_snapshot,
            client::client_command_confirmation_default,
            client::subscribe_native_state,
            client::read_native_state,
            client::unsubscribe_native_state,
            client::client_connect,
            client::client_foreground_activity,
            client::client_pair_protected_rio,
            rio_discovery::discover_rio_hosts,
            client::client_enable_audio,
            client::client_start,
            client::client_owned_effect,
            client::client_ptt,
            client::client_end,
            client::client_restart_conversation,
            client::client_select_voice,
            client::client_activity,
            client::client_select_device,
        ])
        .build(tauri::tauri_build_context!())
        .expect("cannot start Kiki iOS client")
        .run(|_, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                audio_status::stop();
            }
        });
}

#[cfg(target_os = "ios")]
#[tauri::command]
fn get_bootstrap() -> serde_json::Value {
    serde_json::json!({
        "current_mode":"rio_client", "pending_restart_mode":null,
        "restart_required":false, "error":null, "config_path":"ios-client-only"
    })
}
