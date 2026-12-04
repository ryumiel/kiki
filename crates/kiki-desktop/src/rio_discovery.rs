//! Fixed-type LAN discovery for the enrollment address form.

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "rio_discovery/apple.rs"]
mod platform;
#[cfg(windows)]
#[path = "rio_discovery/windows.rs"]
mod platform;

#[path = "rio_discovery/resolver.rs"]
mod resolver;

const SERVICE_TYPE: &str = "_kiki-rio._tcp";

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
pub(super) struct RioHost {
    name: String,
    address: String,
}

#[tauri::command]
pub(super) async fn discover_rio_hosts(
    window: tauri::WebviewWindow,
) -> Result<Vec<RioHost>, String> {
    if window.label() != "main" {
        return Err("Rio discovery is unavailable to this webview.".into());
    }
    #[cfg(target_os = "ios")]
    let activity = crate::ios_rio_profile::ForegroundActivity::current()
        .ok_or("Open Kiki to find Rio Hosts.")?;
    let mut hosts = tauri::async_runtime::spawn_blocking(move || {
        static SCAN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _scan = SCAN
            .try_lock()
            .map_err(|_| "Rio discovery is already running.")?;
        #[cfg(target_os = "ios")]
        if !activity.is_current() {
            return Ok(Vec::new());
        }
        platform::browse()
    })
    .await
    .map_err(|_| "Rio discovery could not complete.")??;
    #[cfg(target_os = "ios")]
    if !activity.is_current() {
        return Ok(Vec::new());
    }
    hosts.sort_unstable();
    hosts.dedup();
    Ok(hosts)
}
