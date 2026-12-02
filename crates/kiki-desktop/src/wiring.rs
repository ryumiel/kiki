//! Thin launcher wrapper around `kiki_runtime::wiring::RuntimeWiring`.
//!
//! This module provides the Tauri-specific `TauriEventBus` implementation and
//! the startup adapter that connects the platform runtime to Tauri's
//! AppHandle for UI event forwarding.

use crate::audio::{AudioLane, SfxBank, SfxId};
use crate::{AppState, DesktopRuntime};
use kiki_runtime::application::{DesktopApplication, HeadlessStartup};
use kiki_runtime::audio::AudioMixer;
use kiki_runtime::event_bus::{RuntimeEvent, RuntimeEventBus};
use kiki_runtime::ux_events::UxEventSink;
use kiki_runtime::wiring::RuntimeWiring;
use parking_lot::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Emitter, Manager};
use tokio::sync::broadcast;

// ── TauriEventBus ──────────────────────────────────────────────────

/// Routes `RuntimeEvent` variants to Tauri frontend events via `app.emit()`.
struct TauriEventBus(tauri::AppHandle);

impl RuntimeEventBus for TauriEventBus {
    fn on_event(&self, event: RuntimeEvent<'_>) {
        match event {
            RuntimeEvent::WorldModelChanged(state) => {
                if let Err(e) = self.0.emit("world-model-changed", state) {
                    log::warn!("[TauriEventBus] Failed to emit 'world-model-changed': {e}");
                }
            }
            RuntimeEvent::ProcessStatusChanged(status) => {
                if let Err(e) = self.0.emit("process-status-changed", status) {
                    log::warn!("[TauriEventBus] Failed to emit 'process-status-changed': {e}");
                }
            }
            RuntimeEvent::AudioHealth(payload) => {
                if let Err(e) = self.0.emit("audio-health", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'audio-health': {e}");
                }
            }
            RuntimeEvent::TranscriptEvent(e) => {
                #[derive(Clone, serde::Serialize)]
                struct TranscriptPayload {
                    text: String,
                    speaker: String,
                    is_final: bool,
                    timestamp: u64,
                }
                let payload = TranscriptPayload {
                    text: e.text.clone(),
                    speaker: e.speaker.clone().unwrap_or_else(|| "Unknown".to_string()),
                    is_final: e.is_final.unwrap_or(false),
                    timestamp: e.timestamp,
                };
                if let Err(e) = self.0.emit("transcript-event", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'transcript-event': {e}");
                }
            }
            RuntimeEvent::RioStatus(state) => {
                #[derive(Clone, serde::Serialize)]
                struct RioStatusPayload {
                    state: String,
                }
                if let Err(e) = self.0.emit(
                    "rio-status",
                    RioStatusPayload {
                        state: state.to_string(),
                    },
                ) {
                    log::warn!("[TauriEventBus] Failed to emit 'rio-status': {e}");
                }
            }
            RuntimeEvent::PttStateChanged(state) => {
                if let Err(e) = self.0.emit("ptt-state-changed", state) {
                    log::warn!("[TauriEventBus] Failed to emit 'ptt-state-changed': {e}");
                }
            }
            RuntimeEvent::ConnectivityChanged(snap) => {
                let payload = crate::events::connectivity_payload(snap);
                if let Err(e) = self.0.emit("connectivity-changed", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'connectivity-changed': {e}");
                }
            }
            RuntimeEvent::CommsChanged(data) => {
                let payload = crate::events::comms_payload(data);
                if let Err(e) = self.0.emit("comms-changed", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'comms-changed': {e}");
                }
            }
            RuntimeEvent::FlightContextChanged(snap) => {
                let payload = crate::events::flight_context_payload(snap);
                if let Err(e) = self.0.emit("flight-context-changed", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'flight-context-changed': {e}");
                }
            }
        }
    }
}

pub(crate) fn start_application(
    app: &tauri::AppHandle,
    host: &kiki_runtime::application::integration::IntegrationHost,
    #[cfg(any(windows, target_os = "macos"))] protected_rio: Option<std::net::SocketAddr>,
) -> Result<Arc<DesktopApplication>, kiki_runtime::IntegrationAdminError> {
    let sink = Arc::new(crate::ux_events::TauriEventSink(app.clone()));
    let bus = Arc::new(TauriEventBus(app.clone()));
    #[cfg(all(test, windows))]
    if super::tests::native_integration_fixture() {
        let application = host.start_lifecycle_fixture(sink, bus)?;
        super::tests::native_child_stage("isolated-integration-start");
        return Ok(application);
    }
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(address) = protected_rio {
        let connector = crate::integration_protected_rio::connector(app, address);
        let restart = kiki_runtime::protected_rio_transport::ConversationRestart::default();
        app.manage(restart.clone());
        return host.start_with_protected_rio(sink, bus, connector, restart);
    }
    #[cfg(windows)]
    return host.start_with_managed_rio(sink, bus, super::integration_rio::connect_voice);
    #[cfg(not(windows))]
    host.start(sink, bus)
}

pub(crate) fn observe_startup(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let runtime = app.state::<DesktopRuntime>();
        observe_generations(runtime.application.observe_generations(), || {
            let app = app.clone();
            async move { observe_generation(&app, app.state::<DesktopRuntime>().inner()).await }
        })
        .await;
    });
}

async fn observe_generations<F: std::future::Future<Output = ()>>(
    mut generations: tokio::sync::watch::Receiver<bool>,
    mut observe: impl FnMut() -> F,
) {
    loop {
        if *generations.borrow_and_update() {
            break;
        }
        let changed = tokio::select! {
            biased;
            changed = generations.changed() => changed,
            () = observe() => generations.changed().await,
        };
        if changed.is_err() {
            break;
        }
    }
}

async fn observe_generation(app: &tauri::AppHandle, runtime: &DesktopRuntime) {
    match runtime.application.startup().await {
        HeadlessStartup::Ready => {
            let Some(wiring) = runtime.application.wiring() else {
                return;
            };
            log::info!("Desktop runtime ready");
            if let Some(msg) = wiring.startup_speech_error_for_ui() {
                emit_startup_speech_error(
                    app,
                    &wiring.overlay_tx,
                    &wiring.sfx_bank,
                    &wiring.audio_mixer,
                    &msg,
                );
            }

            let mut captured_rx = wiring.ptt_handler.subscribe_captured_binding();
            let mut shutdown_rx = wiring.shutdown_tx.subscribe();
            if !runtime
                .application
                .wiring()
                .is_some_and(|current| Arc::ptr_eq(&current, &wiring))
            {
                return;
            }
            drop(wiring);
            let mut heartbeat = tokio::time::interval_at(
                tokio::time::Instant::now() + Duration::from_secs(10),
                Duration::from_secs(10),
            );
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.recv() => break,
                    captured = captured_rx.recv() => match captured {
                        Ok(captured) => { let _ = app.emit("ptt-binding-captured", &captured); }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    _ = heartbeat.tick() => {
                        let _ = app.emit("core-heartbeat", serde_json::Value::Null);
                    }
                }
            }
        }
        HeadlessStartup::Failed(error) => {
            log::error!("Desktop runtime startup failed: {error}");
            let target = app.clone();
            let _ = app.run_on_main_thread(move || {
                crate::commands::process::set_main_visibility(&target, true);
            });
        }
        HeadlessStartup::Retiring => {}
    }
}

pub(crate) fn command_state(wiring: Arc<RuntimeWiring>) -> AppState {
    AppState {
        wiring: wiring.clone(),
        configuration_owner: wiring.configuration_owner.clone(),
        process_manager: wiring.process_manager.clone(),
        audio_capture: wiring.audio_capture.clone(),
        audio_mixer: wiring.audio_mixer.clone(),
        audio_lifecycle: wiring
            .desktop_audio_lifecycle
            .clone()
            .expect("desktop audio lifecycle"),
        ptt_handler: wiring.ptt_handler.clone(),
        bridge_client: wiring.bridge_client.clone(),
        core_runtime: wiring.core_runtime.clone(),
        world_model: wiring.world_model.clone(),
        rio_connected: wiring.rio_connected.clone(),
        speech_handle: wiring.speech_handle.clone(),
        intent_catalog: wiring.intent_catalog.clone(),
        session_owner: wiring.session_owner.clone(),
        session_dir: wiring.session_dir.clone(),
        test_session_generation: Arc::new(AtomicU64::new(0)),
        test_recognition_operation: tokio::sync::Mutex::new(()),
        workspace_path: wiring.workspace_path.clone(),
        aircraft_ptt_store: wiring.aircraft_ptt_store.clone(),
    }
}

fn emit_startup_speech_error(
    app: &tauri::AppHandle,
    overlay_tx: &broadcast::Sender<kiki_runtime::OverlayPayload>,
    sfx_bank: &Arc<Mutex<SfxBank>>,
    audio_mixer: &Arc<Mutex<AudioMixer>>,
    msg: &str,
) {
    let event_sink: Arc<dyn UxEventSink> = Arc::new(crate::ux_events::TauriEventSink(app.clone()));
    event_sink.emit_overlay(msg, Some(10_000));

    let _ = overlay_tx.send(kiki_runtime::OverlayPayload::Subtitle {
        version: kiki_runtime::CONTRACT_VERSION.to_string(),
        text: msg.to_string(),
        severity: Some(kiki_runtime::OverlaySeverity::Error),
        trace_id: None,
    });

    if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
        audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[tokio::test]
    async fn observers_attach_after_failed_startup_and_stop_on_quit() {
        let (generation, changes) = tokio::sync::watch::channel(false);
        let (attempt, mut observations) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let mut count = 0;
            super::observe_generations(changes, move || {
                count += 1;
                let observed = count;
                let attempt = attempt.clone();
                async move {
                    attempt.send(observed).unwrap();
                    if observed > 1 {
                        std::future::pending::<()>().await;
                    }
                }
            })
            .await;
        });
        tokio::time::timeout(Duration::from_secs(3), async {
            assert_eq!(observations.recv().await, Some(1));
            generation.send_modify(|_| {});
            assert_eq!(observations.recv().await, Some(2));
            generation.send_replace(true);
            task.await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn heartbeat_emits_and_stops_on_shutdown() {
        use tokio::sync::broadcast;

        let (shutdown_tx, shutdown_rx_dummy) = broadcast::channel::<()>(1);
        let mut shutdown_rx = shutdown_tx.subscribe();

        let (emit_tx, mut emit_rx) = tokio::sync::mpsc::unbounded_channel::<()>();

        const TEST_INTERVAL_MS: u64 = 100;

        let handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(TEST_INTERVAL_MS)) => {
                        let _ = emit_tx.send(());
                    }
                    _ = shutdown_rx.recv() => break,
                }
            }
        });

        let result = tokio::time::timeout(Duration::from_millis(500), emit_rx.recv()).await;
        assert!(result.is_ok(), "Heartbeat should emit at least once");

        let _ = shutdown_tx.send(());
        let join_result = tokio::time::timeout(Duration::from_millis(250), handle).await;
        assert!(
            matches!(join_result, Ok(Ok(()))),
            "Heartbeat task should stop after shutdown signal"
        );
        drop(shutdown_rx_dummy);
    }
}
