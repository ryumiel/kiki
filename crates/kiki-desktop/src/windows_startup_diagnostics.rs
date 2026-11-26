//! Windows startup failure reporting and debug WebView startup observations.

#[cfg(debug_assertions)]
use tauri::Manager;

#[cfg(debug_assertions)]
pub(super) const DEBUG_WEBVIEW2_BROWSER_ARGUMENTS: &str =
    "--remote-debugging-port=9222 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

#[cfg(debug_assertions)]
#[derive(Clone, Copy)]
pub(super) enum NativeStartupStage {
    Preconstruction,
    SetupReached,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct NativeTokenObservation {
    integrity_rid: Option<u32>,
    elevated: Option<bool>,
}

#[cfg(debug_assertions)]
const TOKEN_LABEL_MAX_BYTES: usize = 4096;

#[cfg(debug_assertions)]
fn bounded_token_label_size(bytes: u32) -> Option<usize> {
    let bytes = usize::try_from(bytes).ok()?;
    (std::mem::size_of::<windows::Win32::Security::TOKEN_MANDATORY_LABEL>()..=TOKEN_LABEL_MAX_BYTES)
        .contains(&bytes)
        .then_some(bytes)
}

#[cfg(debug_assertions)]
fn decode_token_integrity(storage: &[usize], bytes: usize) -> Option<u32> {
    use windows::Win32::Security::TOKEN_MANDATORY_LABEL;
    if bytes > std::mem::size_of_val(storage)
        || bounded_token_label_size(u32::try_from(bytes).ok()?).is_none()
    {
        return None;
    }
    // SAFETY: Initialized storage contains a complete label. Copying unaligned
    // avoids assuming alignment beyond the checked bounds.
    let label = unsafe {
        storage
            .as_ptr()
            .cast::<TOKEN_MANDATORY_LABEL>()
            .read_unaligned()
    };
    let offset = (label.Label.Sid.0 as usize).checked_sub(storage.as_ptr() as usize)?;
    if offset < std::mem::size_of::<TOKEN_MANDATORY_LABEL>()
        || offset % std::mem::align_of::<u32>() != 0
    {
        return None;
    }
    // SAFETY: bytes is within initialized storage. Never dereference the SID
    // pointer; validate its offset through slice bounds instead.
    let data = unsafe { std::slice::from_raw_parts(storage.as_ptr().cast::<u8>(), bytes) };
    let sid = data.get(offset..offset.checked_add(12)?)?;
    // Integrity labels have SID form S-1-16-RID: revision 1, one subauthority,
    // and SECURITY_MANDATORY_LABEL_AUTHORITY. Other shapes remain unknown.
    if sid[..8] != [1, 1, 0, 0, 0, 0, 0, 16] {
        return None;
    }
    Some(u32::from_le_bytes(sid[8..12].try_into().ok()?))
}

#[cfg(debug_assertions)]
fn decode_token_elevation(
    value: windows::Win32::Security::TOKEN_ELEVATION,
    bytes: u32,
) -> Option<bool> {
    (usize::try_from(bytes).ok()? == std::mem::size_of_val(&value))
        .then_some(value.TokenIsElevated != 0)
}

#[cfg(debug_assertions)]
fn native_token_observation_with<H>(
    open: impl FnOnce() -> Option<H>,
    integrity: impl FnOnce(&H) -> Option<u32>,
    elevation: impl FnOnce(&H) -> Option<bool>,
) -> NativeTokenObservation {
    let Some(handle) = open() else {
        return NativeTokenObservation::default();
    };
    NativeTokenObservation {
        integrity_rid: integrity(&handle),
        elevated: elevation(&handle),
    }
}

#[cfg(debug_assertions)]
fn current_process_token_observation() -> NativeTokenObservation {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE},
        Security::{
            GetTokenInformation, TokenElevation, TokenIntegrityLevel, TOKEN_ELEVATION, TOKEN_QUERY,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    native_token_observation_with(
        || {
            let mut token = HANDLE::default();
            // SAFETY: Query only this process's primary token. Output is
            // initialized; successful ownership transfers exactly once.
            unsafe {
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
                if token.is_invalid() {
                    return None;
                }
                Some(OwnedHandle::from_raw_handle(token.0))
            }
        },
        |token| {
            let handle = HANDLE(token.as_raw_handle());
            let mut required = 0;
            // SAFETY: Null/zero buffer requests size; required is a live DWORD.
            let error =
                unsafe { GetTokenInformation(handle, TokenIntegrityLevel, None, 0, &mut required) }
                    .err()?;
            if error.code() != windows::core::HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0) {
                return None;
            }
            let capacity = bounded_token_label_size(required)?;
            let mut storage = [0usize; TOKEN_LABEL_MAX_BYTES / std::mem::size_of::<usize>()];
            let mut returned = 0;
            // SAFETY: Initialized aligned storage covers the bounded request.
            // OwnedHandle keeps the query-only token alive until decoding ends.
            unsafe {
                GetTokenInformation(
                    handle,
                    TokenIntegrityLevel,
                    Some(storage.as_mut_ptr().cast()),
                    required,
                    &mut returned,
                )
                .ok()?;
            }
            let returned = usize::try_from(returned).ok()?;
            if returned > capacity {
                return None;
            }
            decode_token_integrity(&storage, returned)
        },
        |token| {
            let mut value = TOKEN_ELEVATION::default();
            let mut returned = 0;
            // SAFETY: Typed initialized output and size match TOKEN_ELEVATION;
            // token remains owned and valid. Decode checks returned length.
            unsafe {
                GetTokenInformation(
                    HANDLE(token.as_raw_handle()),
                    TokenElevation,
                    Some((&mut value as *mut TOKEN_ELEVATION).cast()),
                    std::mem::size_of_val(&value) as u32,
                    &mut returned,
                )
                .ok()?;
            }
            decode_token_elevation(value, returned)
        },
    )
}

#[cfg(debug_assertions)]
fn selected_cdp_port(value: &str) -> Option<u16> {
    let port = value.strip_prefix("--remote-debugging-port=")?;
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().filter(|port| *port != 0)
}

#[cfg(debug_assertions)]
fn configured_cdp_port(config: &tauri::utils::config::Config) -> Option<u16> {
    let mut ports = config.app.windows.iter().map(|window| {
        let mut switches = window
            .additional_browser_args
            .as_deref()?
            .split_ascii_whitespace()
            .filter(|value| value.starts_with("--remote-debugging-port"));
        let port = selected_cdp_port(switches.next()?)?;
        switches.next().is_none().then_some(port)
    });
    let port = ports.next()??;
    ports.all(|other| other == Some(port)).then_some(port)
}

#[cfg(debug_assertions)]
fn native_startup_receipt(
    stage: NativeStartupStage,
    pid: u32,
    configured_cdp: Option<u16>,
    token: Option<NativeTokenObservation>,
    read_env: impl Fn(&str) -> Result<String, std::env::VarError>,
) -> String {
    let configured_cdp =
        configured_cdp.map_or_else(|| "unknown".to_owned(), |port| port.to_string());
    let selected_cdp = read_env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .ok()
        .and_then(|value| selected_cdp_port(&value))
        .map_or_else(|| "unknown".to_string(), |port| port.to_string());
    let profile_env = match read_env("WEBVIEW2_USER_DATA_FOLDER") {
        Ok(value) if value.is_empty() => "empty",
        Ok(_) => "present",
        Err(std::env::VarError::NotPresent) => "missing",
        Err(std::env::VarError::NotUnicode(_)) => "unreadable",
    };
    let (stage, setup_reached) = match stage {
        NativeStartupStage::Preconstruction => ("preconstruction", false),
        NativeStartupStage::SetupReached => ("setup-reached", true),
    };
    let integrity_rid = token
        .and_then(|value| value.integrity_rid)
        .map_or_else(|| "unknown".into(), |rid| rid.to_string());
    let elevated = token
        .and_then(|value| value.elevated)
        .map_or_else(|| "unknown".into(), |value| value.to_string());
    let token_query = if token.is_some() {
        "attempted"
    } else {
        "not-attempted"
    };
    format!(
        "[native-startup] stage={stage} pid={pid} selected_cdp_input={selected_cdp} profile_env={profile_env} configured_api_cdp={configured_cdp} setup_reached={setup_reached} token_query={token_query} integrity_rid={integrity_rid} elevated={elevated}"
    )
}

#[cfg(debug_assertions)]
fn emit_native_startup_receipt(
    stage: NativeStartupStage,
    configured_cdp: Option<u16>,
    read_env: impl Fn(&str) -> Result<String, std::env::VarError> + std::panic::UnwindSafe,
    observe_token: impl FnOnce() -> Option<NativeTokenObservation> + std::panic::UnwindSafe,
    emit: impl FnOnce(&str) + std::panic::UnwindSafe,
) {
    // Observation must not turn an otherwise successful startup into a failure.
    let _ = std::panic::catch_unwind(move || {
        let token = observe_token();
        emit(&native_startup_receipt(
            stage,
            std::process::id(),
            configured_cdp,
            token,
            read_env,
        ));
    });
}

#[cfg(debug_assertions)]
pub(super) fn log_native_startup_receipt(
    stage: NativeStartupStage,
    config: &tauri::utils::config::Config,
) {
    emit_native_startup_receipt(
        stage,
        configured_cdp_port(config),
        |key| std::env::var(key),
        || match stage {
            NativeStartupStage::Preconstruction => Some(current_process_token_observation()),
            NativeStartupStage::SetupReached => None,
        },
        |receipt| log::info!("{receipt}"),
    );
}

#[cfg(debug_assertions)]
const PROFILE_PATH_MAX_UTF16: usize = 32_768;

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum NativeProfileAdmission {
    Match,
    Mismatch,
    Unknown,
}

#[cfg(debug_assertions)]
fn expected_native_profile(
    config: &tauri::utils::config::Config,
    input: Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use tauri::utils::config::AppDirectoriesOverride;

    let AppDirectoriesOverride::Directories(dirs) = config.app.app_directories_override.as_ref()?
    else {
        return None;
    };
    if dirs.config.is_some() || dirs.data.is_some() || dirs.cache.is_some() || dirs.log.is_some() {
        return None;
    }
    let expected = dirs.local_data.as_ref()?;
    let input = std::path::PathBuf::from(input?);
    let valid = |path: &std::path::Path| {
        let units = path
            .as_os_str()
            .encode_wide()
            .take(PROFILE_PATH_MAX_UTF16)
            .collect::<Vec<_>>();
        path.is_absolute() && units.len() < PROFILE_PATH_MAX_UTF16 && !units.contains(&0)
    };
    // Exact native-path equality only: no filesystem lookup or alias expansion.
    (valid(expected) && valid(&input) && expected == &input).then(|| expected.clone())
}

#[cfg(debug_assertions)]
/// # Safety
/// On success, getter must keep raw valid through the returned owner until its
/// NUL terminator or PROFILE_PATH_MAX_UTF16 readable units, whichever is first.
unsafe fn native_profile_admission_with<H>(
    expected: Option<&std::path::Path>,
    getter: impl FnOnce(&mut windows_core::PWSTR) -> (bool, H),
) -> NativeProfileAdmission {
    use std::os::windows::ffi::OsStringExt;

    let Some(expected) = expected.filter(|path| path.is_absolute()) else {
        return NativeProfileAdmission::Unknown;
    };
    let mut raw = windows_core::PWSTR::null();
    let (succeeded, _allocation) = getter(&mut raw);
    if !succeeded || raw.is_null() {
        return NativeProfileAdmission::Unknown;
    }
    let mut units = Vec::new();
    for index in 0..PROFILE_PATH_MAX_UTF16 {
        // SAFETY: The caller supplies a valid owned COM string or bounded test buffer.
        let unit = unsafe { raw.as_ptr().add(index).read() };
        if unit == 0 {
            let actual = std::path::PathBuf::from(std::ffi::OsString::from_wide(&units));
            return if units.is_empty() || !actual.is_absolute() {
                NativeProfileAdmission::Unknown
            } else if actual == expected {
                NativeProfileAdmission::Match
            } else {
                NativeProfileAdmission::Mismatch
            };
        }
        units.push(unit);
    }
    NativeProfileAdmission::Unknown
}

#[cfg(debug_assertions)]
fn emit_native_profile_receipt(
    port: Option<u16>,
    observe: impl FnOnce() -> NativeProfileAdmission + std::panic::UnwindSafe,
    emit: impl FnOnce(&str) + std::panic::UnwindSafe,
) {
    let admission = match std::panic::catch_unwind(observe) {
        Ok(NativeProfileAdmission::Match) => "match",
        Ok(NativeProfileAdmission::Mismatch) => "mismatch",
        Ok(NativeProfileAdmission::Unknown) | Err(_) => "unknown",
    };
    let port = port.map_or_else(|| "unknown".to_owned(), |port| port.to_string());
    let receipt = format!(
        "[native-profile] pid={} configured_api_cdp={port} admission={admission}",
        std::process::id(),
    );
    let _ = std::panic::catch_unwind(|| emit(&receipt));
}

#[cfg(debug_assertions)]
pub(super) fn schedule_native_profile_receipt(app: &tauri::App) {
    // This existing harness marker gates observation; it grants no resource authority.
    if std::env::var_os("KIKI_E2E_FRONTEND_PORT").is_none() {
        return;
    }
    // Read-only observer setup must not make ordinary application startup fail.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let port = configured_cdp_port(app.config());
        let expected = port.and_then(|_| {
            expected_native_profile(app.config(), std::env::var_os("WEBVIEW2_USER_DATA_FOLDER"))
        });
        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        // A missing/undelivered receipt remains unknown; never wait or retry.
        let _ = window.with_webview(move |webview| {
            emit_native_profile_receipt(
                port,
                std::panic::AssertUnwindSafe(move || {
                    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment7;
                    use windows_core::Interface;
                    if expected.is_none() {
                        return NativeProfileAdmission::Unknown;
                    }
                    let Ok(environment) = webview.environment().cast::<ICoreWebView2Environment7>()
                    else {
                        return NativeProfileAdmission::Unknown;
                    };
                    // SAFETY: UserDataFolder returns a valid NUL-terminated COM string.
                    // The matching SDK owner retains it through the bounded read, including
                    // nonnull output on HRESULT failure, and frees it on every return.
                    unsafe {
                        native_profile_admission_with(expected.as_deref(), |raw| {
                            let result = environment.UserDataFolder(raw);
                            let allocation = webview2_com::CoTaskMemPWSTR::from(*raw);
                            (result.is_ok(), allocation)
                        })
                    }
                }),
                |receipt| log::info!("{receipt}"),
            );
        });
    }));
}

#[cfg(debug_assertions)]
pub(super) fn configure_debug_webviews(config: &mut tauri::utils::config::Config) {
    for window in &mut config.app.windows {
        window
            .additional_browser_args
            .get_or_insert_with(|| DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.to_owned());
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{stage}: {detail}")]
pub(super) struct ReadyStartupError {
    pub(super) stage: &'static str,
    pub(super) detail: String,
}

pub(super) fn show_startup_error_if_unattended(error: &(dyn std::error::Error + 'static)) {
    use std::ffi::c_void;
    use windows::{
        core::w,
        Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
    };
    #[repr(C)]
    struct UserObjectFlags {
        inherit: i32,
        reserved: i32,
        flags: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetFileType(handle: *mut c_void) -> u32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetProcessWindowStation() -> *mut c_void;
        fn GetUserObjectInformationW(
            handle: *mut c_void,
            index: i32,
            info: *mut c_void,
            length: u32,
            needed: *mut u32,
        ) -> i32;
    }
    // SAFETY: native handles are only observed; flags is a properly sized output.
    unsafe {
        let stderr = GetStdHandle((-12i32) as u32);
        if !stderr.is_null() && stderr as isize != -1 && GetFileType(stderr) != 0 {
            return;
        }
        let mut flags = UserObjectFlags {
            inherit: 0,
            reserved: 0,
            flags: 0,
        };
        let station = GetProcessWindowStation();
        if station.is_null()
            || GetUserObjectInformationW(
                station,
                1,
                (&mut flags as *mut UserObjectFlags).cast(),
                std::mem::size_of::<UserObjectFlags>() as u32,
                std::ptr::null_mut(),
            ) == 0
            || flags.flags & 1 == 0
        {
            return;
        }
        let message = if error
            .downcast_ref::<kiki_runtime::application::identity::IdentityError>()
            .is_some()
            || matches!(
                error.downcast_ref::<kiki_runtime::IntegrationAdminError>(),
                Some(kiki_runtime::IntegrationAdminError::Security)
            ) {
            "Local Integration identity or endpoint was refused. With Integration stopped, initialize an absent identity or finish a matching pending identity before launch; also check the protected data root."
        } else if let Some(ready) = error.downcast_ref::<ReadyStartupError>() {
            match ready.stage {
                "WebView" => "Kiki could not create its WebView window. Check that WebView2 is installed and the window profile is accessible, then retry.",
                "Show dispatcher" => "Kiki could not schedule Frontend window activation. Restart Kiki and retry.",
                "Tray" => "Kiki could not create the Integration tray icon. Check that the Windows notification area is available, then retry.",
                "Window menu" => "Kiki could not create the Integration window menu. Check the Windows desktop session, then retry.",
                "Builder" => "Kiki could not build its desktop application. Check WebView2 and the desktop configuration, then retry.",
                _ => "Kiki could not finish starting its runtime. Check the protected data root and runtime configuration, then retry.",
            }
        } else {
            "Kiki startup was refused. Check the protected data root and whether another instance is starting, then retry."
        };
        let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
        let _ = MessageBoxW(
            None,
            windows::core::PCWSTR(text.as_ptr()),
            w!("Kiki startup failed"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(all(test, debug_assertions))]
mod tests;
