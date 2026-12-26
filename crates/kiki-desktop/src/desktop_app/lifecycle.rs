use super::*;
use std::net::{SocketAddr, TcpListener};
use tokio::sync::{oneshot, Notify};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LifecycleScenario {
    IncompleteThenComplete,
    FailedCleanup,
    TrayUnavailable,
    SessionEnd,
}

pub(crate) fn lifecycle_scenario() -> Option<LifecycleScenario> {
    match std::env::var("KIKI_TEST_LIFECYCLE_SCENARIO").ok()?.as_str() {
        "incomplete" => Some(LifecycleScenario::IncompleteThenComplete),
        "failed" => Some(LifecycleScenario::FailedCleanup),
        "tray" => Some(LifecycleScenario::TrayUnavailable),
        "session-end" => Some(LifecycleScenario::SessionEnd),
        _ => panic!("unknown Windows lifecycle test scenario"),
    }
}

struct LifecycleProbe {
    scenario: LifecycleScenario,
    requests: AtomicU64,
    continuations: AtomicU64,
    continuation_ready: Notify,
    address: Option<SocketAddr>,
    fixture: Mutex<Option<(TcpListener, oneshot::Receiver<bool>)>>,
    release: Mutex<Option<oneshot::Sender<bool>>>,
    quarantine: Mutex<Option<TcpListener>>,
}

// Only the test build adds a controlled resource after real administration
// retirement. The normal continuation owns this same future through its
// unchanged bounded observation and final completion.
pub(crate) async fn controlled_administration(
    app: &AppHandle,
    administration: impl std::future::Future<Output = bool>,
) -> bool {
    let actual = administration.await;
    let Some(probe) = app.try_state::<Arc<LifecycleProbe>>() else {
        return actual;
    };
    if probe.scenario == LifecycleScenario::TrayUnavailable {
        return actual;
    }
    probe.continuations.fetch_add(1, Ordering::AcqRel);
    let (resource, release) = probe.fixture.lock().take().expect("one retained fixture");
    probe.continuation_ready.notify_one();
    if release.await.unwrap_or(false) {
        drop(resource);
        assert!(TcpListener::bind(probe.address.unwrap()).is_ok());
        eprintln!("[lifecycle-test] controlled resource retirement confirmed");
        actual
    } else {
        *probe.quarantine.lock() = Some(resource);
        eprintln!("[lifecycle-test] controlled resource retained after failure");
        false
    }
}

pub(crate) async fn observe_lifecycle_administration(
    app: &AppHandle,
    observation: impl std::future::Future<Output = Option<bool>>,
) -> Option<bool> {
    let Some(probe) = app.try_state::<Arc<LifecycleProbe>>() else {
        return observation.await;
    };
    if !matches!(
        probe.scenario,
        LifecycleScenario::IncompleteThenComplete | LifecycleScenario::FailedCleanup
    ) {
        return observation.await;
    }
    // Exercise the expiry path only once the same continuation owns the fixture.
    tokio::select! {
        biased;
        result = observation => panic!("observation settled before the custody signal: {result:?}"),
        () = probe.continuation_ready.notified() => None,
    }
}

pub(crate) fn record_lifecycle_exit_request(app: &AppHandle) {
    if let Some(probe) = app.try_state::<Arc<LifecycleProbe>>() {
        probe.requests.fetch_add(1, Ordering::AcqRel);
    }
}

async fn on_main_thread<T: Send + 'static>(
    app: &AppHandle,
    action: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> T {
    let (reply, result) = oneshot::channel();
    let target = app.clone();
    app.run_on_main_thread(move || {
        let _ = reply.send(action(&target));
    })
    .unwrap();
    result.await.unwrap()
}

#[derive(Debug)]
struct NativeStatus {
    visible: bool,
    title: String,
    fallback_menu: bool,
    tray: bool,
}

async fn native_status(app: &AppHandle) -> NativeStatus {
    on_main_thread(app, |app| {
        let window = app.get_webview_window("main").unwrap();
        let fallback_menu = app
            .menu()
            .and_then(|menu| menu.items().ok())
            .is_some_and(|items| {
                items.into_iter().any(|item| match item {
                    tauri::menu::MenuItemKind::Submenu(menu) => ["show", "hide", "quit"]
                        .into_iter()
                        .all(|id| menu.get(id).is_some()),
                    _ => false,
                })
            });
        // A hidden service desktop masks IsWindowVisible even after a successful Show.
        // On an interactive desktop keep checking the effective visibility.
        let shown = {
            use windows::Win32::{
                Foundation::HWND,
                UI::WindowsAndMessaging::{
                    GetDesktopWindow, GetWindowLongW, IsWindowVisible, GWL_STYLE, WS_VISIBLE,
                },
            };
            let hwnd = HWND(window.hwnd().unwrap().0);
            // SAFETY: these read-only queries use the current desktop and our live window.
            unsafe {
                if IsWindowVisible(GetDesktopWindow()).as_bool() {
                    window.is_visible().unwrap()
                } else {
                    GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0
                }
            }
        };
        NativeStatus {
            visible: shown,
            title: window.title().unwrap(),
            fallback_menu,
            tray: app.tray_by_id("tray").is_some(),
        }
    })
    .await
}

async fn wait_for_status(app: &AppHandle, expected: ShutdownStatus) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let status = native_status(app).await;
            if status.title.contains(expected.label()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("missing user-facing shutdown status: {expected:?}"));
}

async fn wait_for_owned_retirement(probe: &LifecycleProbe) {
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        probe.continuation_ready.notified(),
    )
    .await
    .expect("Quit did not reach owned retirement");
}

async fn repeat_quit(app: &AppHandle, probe: &LifecycleProbe, requests: u64) {
    app.exit(0);
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        while probe.requests.load(Ordering::Acquire) < requests {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("repeated ExitRequested was not delivered");
    assert_eq!(probe.continuations.load(Ordering::Acquire), 1);
    assert_eq!(
        TcpListener::bind(probe.address.unwrap())
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AddrInUse
    );
}

pub(crate) fn start_lifecycle_driver(
    app: AppHandle,
    ready: &std::path::Path,
) -> std::io::Result<()> {
    let Some(scenario) = lifecycle_scenario() else {
        return Ok(());
    };
    let (fixture, release, address) = if scenario == LifecycleScenario::TrayUnavailable {
        (None, None, None)
    } else {
        let resource = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        let address = resource.local_addr()?;
        let (release, receiver) = oneshot::channel();
        (Some((resource, receiver)), Some(release), Some(address))
    };
    let probe = Arc::new(LifecycleProbe {
        scenario,
        requests: AtomicU64::new(0),
        continuations: AtomicU64::new(0),
        continuation_ready: Notify::new(),
        address,
        fixture: Mutex::new(fixture),
        release: Mutex::new(release),
        quarantine: Mutex::new(None),
    });
    assert!(app.manage(probe.clone()));
    // Separate bounded native construction from the lifecycle scenario.
    native_child_stage("lifecycle-ready");
    std::fs::write(ready, b"ready")?;
    tauri::async_runtime::spawn(async move {
        if scenario == LifecycleScenario::IncompleteThenComplete {
            let application = app.state::<DesktopRuntime>();
            // Let Core reach its isolation check before driving shutdown. The
            // private child directory need not contain speech model assets.
            tokio::time::timeout(
                std::time::Duration::from_secs(8),
                application.application.startup(),
            )
            .await
            .expect("isolated Integration must settle startup");
        }
        if scenario == LifecycleScenario::SessionEnd {
            wait_for_owned_retirement(&probe).await;
            assert!(probe.fixture.lock().is_none());
            assert!(TcpListener::bind(probe.address.unwrap()).is_err());
            on_main_thread(&app, |_| {
                use windows::Win32::{
                    Foundation::{BOOL, HWND, LPARAM, WPARAM},
                    System::Threading::GetCurrentThreadId,
                    UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_ENDSESSION},
                };
                unsafe extern "system" fn collect_target(window: HWND, context: LPARAM) -> BOOL {
                    let mut class = [0; 64];
                    // SAFETY: enumeration supplied a window and writable buffer.
                    let length = unsafe { GetClassNameW(window, &mut class) };
                    if length > 0 && String::from_utf16_lossy(&class[..length as usize]) == "Tao Thread Event Target" {
                        // SAFETY: the caller retains this Vec for the synchronous enumeration.
                        unsafe { &mut *(context.0 as *mut Vec<HWND>) }.push(window);
                    }
                    BOOL(1)
                }
                // SAFETY: reading this thread's own identity has no preconditions.
                let thread = unsafe { GetCurrentThreadId() };
                let mut targets = Vec::<HWND>::new();
                // SAFETY: enumerate ONLY this child's current UI thread;
                // context remains exclusively borrowed until it returns.
                assert!(unsafe { EnumThreadWindows(thread, Some(collect_target), LPARAM((&mut targets as *mut Vec<HWND>) as isize)) }.as_bool());
                assert_eq!(targets.len(), 1, "one owned Tao event target required");
                let handle = targets[0];
                let mut pid = 0;
                // SAFETY: selected live window and writable process-id output.
                assert_eq!(unsafe { GetWindowThreadProcessId(handle, Some(&mut pid)) }, thread);
                assert_eq!(pid, std::process::id());
                eprintln!("[lifecycle-test] session end before confirmed retirement; owned event target verified");
                // SAFETY: post ONLY to the identity-checked private child
                // event target, never broadcast or request OS shutdown.
                unsafe { PostMessageW(handle, WM_ENDSESSION, WPARAM(1), LPARAM(0)) }
                    .unwrap();
            })
            .await;
            return;
        }
        let status = native_status(&app).await;
        assert!(status.fallback_menu, "fallback menu missing: {status:?}");
        if scenario == LifecycleScenario::TrayUnavailable {
            assert!(status.visible && !status.tray, "tray fallback: {status:?}");
            eprintln!("[lifecycle-test] injected tray failure revealed fallback menu/window");
            app.exit(0);
            return;
        }
        on_main_thread(&app, |app| {
            assert!(commands::process::set_main_visibility(app, true));
        })
        .await;
        assert!(native_status(&app).await.visible);
        commands::process::hide_window(app.clone()).await.unwrap();
        assert!(!native_status(&app).await.visible);
        app.exit(0);
        wait_for_status(&app, ShutdownStatus::Incomplete).await;
        assert!(
            probe.fixture.lock().is_none(),
            "continuation must own fixture"
        );
        repeat_quit(&app, &probe, 2).await;
        eprintln!("[lifecycle-test] hidden incomplete status retained one continuation/resource");
        probe
            .release
            .lock()
            .take()
            .unwrap()
            .send(scenario == LifecycleScenario::IncompleteThenComplete)
            .unwrap();
        if scenario == LifecycleScenario::FailedCleanup {
            wait_for_status(&app, ShutdownStatus::Failed).await;
            repeat_quit(&app, &probe, 3).await;
            assert!(probe.quarantine.lock().is_some());
            eprintln!("[lifecycle-test] failed status retained custody; test-only process containment follows");
            // Explicit test teardown of an injected terminal failure is
            // containment, not successful product Quit.
            std::process::exit(0);
        }
    });
    Ok(())
}

#[test]
fn actual_lifecycle_fault_child() {
    if lifecycle_scenario().is_none() {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_lifecycle_faults_retain_custody() {
    use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
    for scenario in ["session-end", "incomplete", "failed", "tray"] {
        let scenario_started = std::time::Instant::now();
        let _scenario_guard = NATIVE_SCENARIO.lock().await;
        let fixture_started = std::time::Instant::now();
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
        run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        let mut command = super::native_child_command();
        command
            .current_dir(temp.path())
            .args([
                "--exact",
                "tests::lifecycle::actual_lifecycle_fault_child",
                "--nocapture",
            ])
            .env("KIKI_TEST_LIFECYCLE_SCENARIO", scenario)
            .env("KIKI_DATA_DIR", &root)
            .env("RUST_LOG", "info");
        let mut child = NativeTestChild::spawn(&mut command, temp.path().join("child.log"));
        let ready = root.join("lifecycle-ready");
        let budget = std::time::Duration::from_secs(12);
        let startup_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut lifecycle_deadline = None;
        let mut waiting_quit = None;
        let mut ready_seen = None;
        let status = loop {
            if let Some(status) = child.process.try_wait().unwrap() {
                break Some(status);
            }
            let now = std::time::Instant::now();
            if now >= lifecycle_deadline.unwrap_or(startup_deadline) {
                if lifecycle_deadline.is_none() {
                    child
                        .terminate_after_startup_timeout(&root)
                        .expect("contain lifecycle child");
                } else {
                    child.terminate().expect("contain lifecycle child");
                }
                break None;
            }
            if lifecycle_deadline.is_none() && ready.is_file() {
                ready_seen = Some(now);
                lifecycle_deadline = Some(now + budget);
                if scenario == "session-end" {
                    waiting_quit = Some(crate::integration_cli::quit_wait_for_test(&paths).await);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let exit_seen = std::time::Instant::now();
        let diagnostics = child.diagnostics();
        eprintln!("{scenario}: {diagnostics}");
        assert_eq!(
            status.and_then(|status| status.code()),
            Some(0),
            "{scenario}, lifecycle_ready={}: {diagnostics}",
            ready.is_file(),
        );
        assert!(ready.is_file(), "native driver did not become ready");
        assert!(
            diagnostics.contains("stage=isolated-integration-start"),
            "{diagnostics}"
        );
        assert!(
            !temp.path().join("%SystemDrive%").exists(),
            "{scenario}: native child created an unexpanded Windows cache path"
        );
        assert!(
            root.join("webview").is_dir(),
            "private WebView profile missing"
        );
        let expected = match scenario {
            "incomplete" => "controlled resource retirement confirmed",
            "failed" => "failed status retained custody; test-only process containment follows",
            "tray" => "injected tray failure revealed fallback menu/window",
            "session-end" => "session end before confirmed retirement",
            _ => unreachable!(),
        };
        assert!(diagnostics.contains(expected), "{scenario}: {diagnostics}");
        if scenario == "incomplete" {
            assert!(
                child.output_contains(
                    "Native Integration fixture owns loopback Core IPC and no installed adapters"
                ),
                "{diagnostics}"
            );
        }
        if scenario == "session-end" {
            assert!(!child.output_contains("[shutdown] Desktop retirement confirmed"));
            let result = waiting_quit.expect("parent exercised waiting Quit");
            assert!(
                matches!(result, Err((6, ref text)) if text == "Integration exited without confirmed cleanup."),
                "{result:?}"
            );
        } else if scenario != "failed" {
            assert!(
                diagnostics.contains("[shutdown] Desktop retirement confirmed"),
                "{scenario}: {diagnostics}"
            );
        }
        let spawned = child.started;
        let cleanup_started = std::time::Instant::now();
        drop(child);
        drop(temp);
        let ready_ms = ready_seen.map(|ready| (ready - spawned).as_millis());
        let lifecycle_ms = ready_seen.map(|ready| (exit_seen - ready).as_millis());
        eprintln!(
            "[lifecycle-phases] {scenario} lock_ms={} fixture_ms={} ready_ms={ready_ms:?} lifecycle_ms={lifecycle_ms:?} child_ms={} cleanup_ms={} scenario_ms={}",
            (fixture_started - scenario_started).as_millis(),
            (spawned - fixture_started).as_millis(),
            (exit_seen - spawned).as_millis(),
            cleanup_started.elapsed().as_millis(),
            fixture_started.elapsed().as_millis(),
        );
    }
}
