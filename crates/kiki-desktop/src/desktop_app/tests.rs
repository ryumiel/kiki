use super::*;
use audio::codec::decode_ogg_opus_pcm16_mono_48khz;
#[cfg(windows)]
use kiki_runtime::application::integration::IntegrationAdmission;
use std::io::Cursor;

#[test]
fn command_state_follows_wiring_identity() {
    let mut cache = None;
    let wiring = Arc::new(());
    let first = AppState::cached(&mut cache, Some(wiring.clone())).unwrap();
    first.test_session_generation.store(7, Ordering::SeqCst);
    let _operation = first.test_recognition_operation.try_lock().unwrap();

    let reused = AppState::cached(&mut cache, Some(wiring)).unwrap();
    assert!(Arc::ptr_eq(&first, &reused));
    assert_eq!(reused.test_session_generation.load(Ordering::SeqCst), 7);
    assert!(reused.test_recognition_operation.try_lock().is_err());

    let replacement = Arc::new(());
    let next = AppState::cached(&mut cache, Some(replacement.clone())).unwrap();
    assert!(!Arc::ptr_eq(&first, &next));
    assert!(Arc::ptr_eq(&next.wiring, &replacement));
    assert_eq!(next.test_session_generation.load(Ordering::SeqCst), 0);
    assert!(next.test_recognition_operation.try_lock().is_ok());
    assert_eq!(first.test_session_generation.load(Ordering::SeqCst), 7);
}

#[test]
fn missing_runtime_retires_command_state_and_reports_unavailable() {
    let mut cache = None;
    let state = AppState::cached(&mut cache, Some(Arc::new(()))).unwrap();
    let retired = Arc::downgrade(&state);
    drop(state);

    let error = AppState::cached(&mut cache, None).err().unwrap();
    assert!(cache.is_none());
    assert!(retired.upgrade().is_none());
    assert_eq!(error.kind, error::DesktopErrorKind::State);
    assert_eq!(error.code, error::DesktopErrorCode::CommandUnavailable);
    assert_eq!(error.message, "Local runtime is unavailable");
}

// Preserve tests::lifecycle for the native harness's exact child selector.
#[cfg(windows)]
#[path = "lifecycle.rs"]
mod lifecycle;

#[cfg(windows)]
pub(super) use lifecycle::{
    controlled_administration, lifecycle_scenario, observe_lifecycle_administration,
    record_lifecycle_exit_request, start_lifecycle_driver, LifecycleScenario,
};

#[cfg(all(debug_assertions, windows))]
use super::windows_startup_diagnostics::DEBUG_WEBVIEW2_BROWSER_ARGUMENTS;

#[cfg(windows)]
#[test]
fn native_child_webviews_disable_shared_cdp_port() {
    for role in [ApplicationRole::Frontend, ApplicationRole::Integration] {
        let mut context = desktop_context(role, build_tauri_context);
        configure_native_child_webviews(context.config_mut());
        for window in &context.config().app.windows {
            assert!(window.additional_browser_args.is_none());
        }
    }
}

#[cfg(all(debug_assertions, windows))]
#[test]
fn debug_context_configures_webview2_remote_debugging_programmatically() {
    let context = desktop_context(ApplicationRole::Integration, build_tauri_context);

    assert!(!context.config().app.windows.is_empty());
    assert!(context.config().app.windows.iter().all(|window| {
        window.additional_browser_args.as_deref() == Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS)
    }));
}

// Hold across each native scenario so the two parents cannot start WebViews concurrently.
#[cfg(windows)]
static NATIVE_SCENARIO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(windows)]
pub(super) fn native_integration_fixture() -> bool {
    lifecycle_scenario().is_some()
        || std::env::var_os("KIKI_TEST_READY_FAILURE").as_deref()
            == Some(std::ffi::OsStr::new("integration"))
}

#[cfg(windows)]
fn native_child_command() -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.env_clear();
    for name in [
        "SystemRoot",
        "SystemDrive",
        "WINDIR",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
}

#[cfg(windows)]
pub(super) fn native_child_stage(stage: &str) {
    if std::env::var_os("KIKI_TEST_READY_FAILURE").is_none() && lifecycle_scenario().is_none() {
        return;
    }
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
    eprintln!(
        "[native-test] stage={stage} elapsed_ms={} thread={:x}",
        elapsed.as_millis(),
        // SAFETY: returns the current thread ID without accessing other threads.
        unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
    );
}

#[cfg(windows)]
struct NativeTestChild {
    process: std::process::Child,
    output: std::path::PathBuf,
    started: std::time::Instant,
}

#[cfg(windows)]
impl NativeTestChild {
    fn spawn(command: &mut std::process::Command, output: std::path::PathBuf) -> Self {
        let file = std::fs::File::create(&output).unwrap();
        // No pipe can fill while the parent polls or remain open in a
        // WebView descendant after the owned child exits.
        command.stdout(file.try_clone().unwrap()).stderr(file);
        let started = std::time::Instant::now();
        Self {
            process: command.spawn().unwrap(),
            output,
            started,
        }
    }

    fn diagnostics(&self) -> String {
        use std::io::{Read, Seek, SeekFrom};
        const LIMIT: u64 = 16 * 1024;
        let mut file = std::fs::File::open(&self.output).unwrap();
        let offset = file.metadata().unwrap().len().saturating_sub(LIMIT);
        file.seek(SeekFrom::Start(offset)).unwrap();
        let mut bytes = Vec::new();
        file.take(LIMIT).read_to_end(&mut bytes).unwrap();
        format!(
            "pid={} elapsed_ms={} truncated={}\n{}",
            self.process.id(),
            self.started.elapsed().as_millis(),
            offset != 0,
            String::from_utf8_lossy(&bytes)
        )
    }

    fn output_contains(&self, text: &str) -> bool {
        use std::io::Read;
        let needle = text.as_bytes();
        if needle.is_empty() {
            return true;
        }
        let mut file = std::fs::File::open(&self.output).unwrap();
        let mut chunk = [0; 4096];
        let mut window = Vec::with_capacity(chunk.len() + needle.len());
        loop {
            let count = file.read(&mut chunk).unwrap();
            if count == 0 {
                return false;
            }
            window.extend_from_slice(&chunk[..count]);
            if window.windows(needle.len()).any(|part| part == needle) {
                return true;
            }
            // Preserve matches that straddle reads, without retaining the
            // complete output or restricting assertions to the display tail.
            let consumed = window.len().saturating_sub(needle.len() - 1);
            window.drain(..consumed);
        }
    }

    fn terminate_after_startup_timeout(&mut self, root: &std::path::Path) -> std::io::Result<()> {
        let profile = root.join("webview");
        eprintln!(
            "[native-timeout] startup deadline reached pid={} elapsed_ms={}",
            self.process.id(),
            self.started.elapsed().as_millis()
        );
        let diagnostics = self.diagnostics();
        let build_thread = diagnostics.lines().rev().find_map(|line| {
            let (_, thread) = line
                .strip_prefix("[native-test] stage=webview-build-call ")?
                .rsplit_once(" thread=")?;
            u32::from_str_radix(thread, 16).ok()
        });
        let snapshot = super::windows_native_timeout::before_terminate(
            &mut self.process,
            &profile,
            build_thread,
        );
        self.terminate()?;
        if let Some(snapshot) = snapshot {
            super::windows_native_timeout::after_terminate(self.process.id(), &profile, &snapshot);
        }
        Ok(())
    }

    fn terminate(&mut self) -> std::io::Result<()> {
        if self.process.try_wait()?.is_none() {
            self.process.kill()?;
        }
        self.process.wait()?;
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for NativeTestChild {
    fn drop(&mut self) {
        if let Err(error) = self.terminate() {
            // Do not wait indefinitely after a failed termination request,
            // or panic a second time while containing a parent failure.
            eprintln!(
                "native child {} containment failed: {error}",
                self.process.id()
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn native_output_fixture_child() {
    use std::io::Write;
    use std::os::windows::io::AsHandle;
    match std::env::var("KIKI_TEST_NATIVE_OUTPUT").as_deref() {
        Ok("flood") => {
            // Account for libtest's stdout header in the shared file so the
            // only retirement receipt really straddles a 4096-byte read.
            let prefix =
                std::fs::File::from(std::io::stderr().as_handle().try_clone_to_owned().unwrap())
                    .metadata()
                    .map(|metadata| metadata.len() % 4096)
                    .unwrap_or(0) as usize;
            let padding = (4096 + 4090 - prefix) % 4096;
            std::io::stderr().write_all(&vec![b'x'; padding]).unwrap();
            eprintln!("[shutdown] Desktop retirement confirmed");
            std::io::stderr().write_all(&[b'x'; 128 * 1024]).unwrap();
            eprintln!("\n[native-test] stage=output-complete");
        }
        Ok("stdout-flood") => std::io::stdout().write_all(&[b'x'; 128 * 1024]).unwrap(),
        Ok("stall") => {
            eprintln!("[native-test] stage=controlled-stall");
            loop {
                std::thread::park();
            }
        }
        _ => {}
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_child_output_is_bounded_and_early_drop_reaps() {
    use std::os::windows::io::{AsHandle, AsRawHandle};
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::Threading::WaitForSingleObject,
    };
    let temp = tempfile::tempdir().unwrap();
    for mode in ["flood", "stall"] {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "tests::native_output_fixture_child",
                "--nocapture",
            ])
            .env("KIKI_TEST_NATIVE_OUTPUT", mode);
        let mut child = NativeTestChild::spawn(&mut command, temp.path().join(mode));
        let handle = child.process.as_handle().try_clone_to_owned().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let diagnostics = child.diagnostics();
            if mode == "stall" && diagnostics.contains("stage=controlled-stall") {
                assert!(child.process.try_wait().unwrap().is_none());
                assert!(diagnostics.contains("truncated=false"));
                break;
            }
            if let Some(status) = child.process.try_wait().unwrap() {
                assert_eq!(mode, "flood", "{diagnostics}");
                assert!(status.success(), "{diagnostics}");
                let diagnostics = child.diagnostics();
                assert!(diagnostics.contains("stage=output-complete"));
                assert!(diagnostics.contains("truncated=true"));
                assert!(diagnostics.len() < 17 * 1024);
                assert!(!diagnostics.contains("[shutdown] Desktop retirement confirmed"));
                assert!(child.output_contains("[shutdown] Desktop retirement confirmed"));
                let output = std::fs::read_to_string(&child.output).unwrap();
                assert_eq!(
                    output
                        .find("[shutdown] Desktop retirement confirmed")
                        .unwrap()
                        % 4096,
                    4090
                );
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{mode}: {diagnostics}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // Simulate the parent returning early while its owned child is
        // stalled. Keep a handle to prove Drop actually ended that process.
        drop(child);
        // SAFETY: handle owns a live reference to this exact child process.
        assert_eq!(
            unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) },
            WAIT_OBJECT_0
        );
    }
}

#[cfg(windows)]
pub(crate) fn configure_native_child_webviews(config: &mut tauri::utils::config::Config) {
    for window in &mut config.app.windows {
        // These children exercise native lifecycle, not CDP. The ordinary
        // debug port must not become another shared process resource.
        window.additional_browser_args = None;
    }
}

fn make_binding(device_name: &str, button_code: u32) -> PttBinding {
    PttBinding {
        button: ptt::JoystickButton {
            device_uuid: Some(format!("{}-uuid", device_name)),
            device_name: device_name.to_string(),
            button_code,
        },
        display_name: format!("{} Button {}", device_name, button_code),
    }
}

#[cfg(windows)]
#[test]
fn actual_setup_failure_child() {
    if std::env::var_os("KIKI_TEST_READY_FAILURE").is_none() {
        return;
    }
    match run_product(ApplicationRole::Integration, build_tauri_context) {
        Ok(()) => std::process::exit(0),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_setup_failures_exit_and_rebind() {
    use kiki_runtime::application::frontend_activation::{
        claim_or_notify, FrontendActivationAdmission,
    };
    use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
    let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
    let root = temp.path().join("Kiki");
    let paths = kiki_core::paths::AppPaths {
        config: root.join("config"),
        frontend_settings_root: root.join("frontend"),
        logs: root.join("logs"),
        dcs_backups: root.join("backups"),
        dcs_patcher: root.join("patcher"),
        runtime: root.join("runtime"),
        sessions: root.join("sessions"),
        mode: kiki_core::paths::AppMode::Custom(root.clone()),
        root: root.clone(),
    };
    for stage in ["frontend", "integration"] {
        let _scenario_guard = NATIVE_SCENARIO.lock().await;
        if stage == "integration" {
            run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        }
        let mut command = if stage == "integration" {
            let mut command = native_child_command();
            command.current_dir(temp.path());
            command
        } else {
            std::process::Command::new(std::env::current_exe().unwrap())
        };
        command
            .args([
                "--exact",
                "tests::actual_setup_failure_child",
                "--nocapture",
            ])
            .env("KIKI_TEST_READY_FAILURE", stage)
            .env("KIKI_TEST_BLOCK_RUNTIME", "1")
            .env("KIKI_DATA_DIR", &root)
            .env_remove("WEBVIEW2_USER_DATA_FOLDER");
        let mut child =
            NativeTestChild::spawn(&mut command, temp.path().join(format!("{stage}.log")));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(12);
        let status = loop {
            if let Some(status) = child.process.try_wait().unwrap() {
                break status;
            }
            if std::time::Instant::now() >= deadline {
                child
                    .terminate_after_startup_timeout(&root)
                    .expect("contain setup-failure child");
                panic!(
                    "{stage}: setup failure did not exit: {}",
                    child.diagnostics()
                );
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let error = child.diagnostics();
        eprintln!("{stage}: {error}");
        assert_eq!(status.code(), Some(1), "{stage}: {error}");
        assert!(
            error.contains(if stage == "frontend" {
                "injected pre-window failure"
            } else {
                "injected partial Integration failure"
            }),
            "unexpected failure: {error}"
        );
        if stage == "integration" {
            assert!(
                error.contains("stage=isolated-integration-start"),
                "{error}"
            );
            assert!(
                root.join("webview").is_dir(),
                "private WebView profile missing"
            );
        }
        if stage == "frontend" {
            let FrontendActivationAdmission::Primary(guard) = claim_or_notify().await else {
                panic!("Frontend custody not rebound")
            };
            guard.finish().await.unwrap();
        } else {
            let IntegrationAdmission::Primary(host) =
                IntegrationHost::admit(&paths, || Box::pin(async { false }))
                    .await
                    .unwrap()
            else {
                panic!("Integration custody not rebound")
            };
            assert!(host.retire().await);
        }
    }
}

#[test]
fn test_ptt_binding_save_reload_round_trip() {
    let mut settings = settings::Settings {
        version: 3,
        ..Default::default()
    };
    let binding = make_binding("Warthog", 5);

    apply_ptt_binding_to_settings(&mut settings, PttTxSlot::TX1, Some(binding.clone()));

    let json = serde_json::to_string(&settings).unwrap();
    let reloaded_settings: settings::Settings = serde_json::from_str(&json).unwrap();

    let handler = ptt::PttHandler::new();
    kiki_runtime::settings::restore_ptt_bindings(&handler, &reloaded_settings);

    let loaded = handler.get_binding(PttTxSlot::TX1).unwrap();
    assert_eq!(loaded.button.device_uuid, binding.button.device_uuid);
    assert_eq!(loaded.button.device_name, binding.button.device_name);
    assert_eq!(loaded.button.button_code, binding.button.button_code);
    assert_eq!(loaded.display_name, binding.display_name);
}

#[test]
fn test_ptt_binding_clear_removes_hashmap_entry() {
    let mut settings = settings::Settings {
        version: 3,
        ..Default::default()
    };

    apply_ptt_binding_to_settings(
        &mut settings,
        PttTxSlot::TX2,
        Some(make_binding("Warthog", 3)),
    );
    assert!(settings.ptt.bindings.contains_key(&PttTxSlot::TX2));

    apply_ptt_binding_to_settings(&mut settings, PttTxSlot::TX2, None);

    assert!(!settings.ptt.bindings.contains_key(&PttTxSlot::TX2));
}

#[cfg(not(dev))]
#[test]
fn embedded_scripts_match_current_frontend_bundle() {
    let context = desktop_context(ApplicationRole::Integration, build_tauri_context);
    let dist = std::env::current_dir()
        .expect("test package directory")
        .join("../../desktop/dist");
    let index = context
        .assets()
        .get(&"/index.html".into())
        .expect("embedded index must decode");
    let index = std::str::from_utf8(&index).expect("embedded index must be UTF-8");
    let mut scripts = 0;
    for script in index.split("<script").skip(1) {
        let attributes = script.split('>').next().unwrap();
        if let Some((_, source)) = attributes.split_once("src=\"") {
            let source = source.split('"').next().unwrap();
            let embedded = context
                .assets()
                .get(&source.into())
                .unwrap_or_else(|| panic!("index script {source} must exist and decode"));
            let expected = std::fs::read(dist.join(source.trim_start_matches('/')))
                .expect("current frontend script must exist");
            assert!(embedded.as_ref() == expected, "stale script {source}");
            scripts += 1;
        }
    }
    assert!(scripts > 0, "production index must reference JavaScript");
    // Cover newly added lazy chunks as well as the index entry point.
    for entry in std::fs::read_dir(dist.join("assets")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "js") {
            let key = format!("/assets/{}", path.file_name().unwrap().to_str().unwrap());
            let embedded = context
                .assets()
                .get(&key.as_str().into())
                .unwrap_or_else(|| panic!("script {key} must exist and decode"));
            assert!(
                embedded.as_ref() == std::fs::read(&path).unwrap(),
                "stale {key}"
            );
        }
    }
}

const TEST_OPUS: &[u8] = include_bytes!("../tests/fixtures/test_voice_sample.opus");

#[test]
fn test_decode_valid_ogg_opus_returns_pcm16_bytes() {
    let decoded = decode_ogg_opus_pcm16_mono_48khz(Cursor::new(TEST_OPUS)).unwrap();
    assert!(!decoded.is_empty());
    assert_eq!(decoded.len() % 2, 0);
}

#[test]
fn test_decode_invalid_ogg_opus_returns_descriptive_error() {
    let error = decode_ogg_opus_pcm16_mono_48khz(Cursor::new([0xFF, 0xFF, 0xFF])).unwrap_err();
    let error_text = error.to_string();
    assert!(
        error_text.contains("Opus")
            || error_text.contains("invalid")
            || error_text.contains("Invalid")
    );
}


#[cfg(any(windows, target_os = "macos"))]
#[test]
fn only_integration_main_view_gets_the_protected_runtime_activity_route() {
    use super::{integration_activity_allowed, ApplicationRole, DeploymentMode};
    let local = Some(DeploymentMode::LocalRuntime);
    assert!(integration_activity_allowed(ApplicationRole::Integration, local, "main"));
    assert!(!integration_activity_allowed(ApplicationRole::Integration, local, "settings"));
    assert!(!integration_activity_allowed(ApplicationRole::Frontend, local, "main"));
    assert!(!integration_activity_allowed(ApplicationRole::Integration, Some(DeploymentMode::RioClient), "main"));
}

#[cfg(windows)]
#[test]
fn integration_activity_ipc_does_not_require_frontend_managed_state() {
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
    use tauri::webview::InvokeRequest;
    use serde_json::json;

    // Integration installs the protected control and deliberately has no Frontend ClientState.
    let app = mock_builder()
        .manage(kiki_runtime::protected_rio_transport::ConversationRestart::default())
        .invoke_handler(tauri::generate_handler![super::client::client_activity])
        .build(mock_context(noop_assets()))
        .unwrap();
    for (label, expected) in [
        ("main", "The displayed Rio activity is no longer available"),
        ("other", "Change Rio activity from the main window"),
    ] {
        let window = tauri::WebviewWindowBuilder::new(&app, label, Default::default()).build().unwrap();
        for op in ["start", "end"] {
            let request = InvokeRequest {
                cmd: "client_activity".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(json!({
                    "epoch":"fixture", "conversationId":"0123456789abcdef0123456789abcdef",
                    "operation":{"op":op, "activity":"dcs", "activity_revision":"0"},
                })),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            };
            let result = get_ipc_response(&window, request).expect_err("fixture has no attached Rio");
            assert_eq!(result["message"], expected);
        }
    }
}
