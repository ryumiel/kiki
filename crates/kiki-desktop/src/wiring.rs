//! Thin launcher wrapper around `kiki_runtime::wiring::RuntimeWiring`.
//!
//! This module provides the Tauri-specific `TauriEventBus` implementation and
//! the `wire_tauri()` function that connects the platform runtime to Tauri's
//! AppHandle for UI event forwarding.

use crate::audio::{AudioLane, SfxBank, SfxId};
use crate::events::{CommsChangedPayload, ConnectivityChangedPayload, FlightContextChangedPayload};
use crate::{AppState, PreviewProcess};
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
                let payload = ConnectivityChangedPayload::from(snap);
                if let Err(e) = self.0.emit("connectivity-changed", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'connectivity-changed': {e}");
                }
            }
            RuntimeEvent::CommsChanged(data) => {
                let payload = CommsChangedPayload::from(data);
                if let Err(e) = self.0.emit("comms-changed", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'comms-changed': {e}");
                }
            }
            RuntimeEvent::FlightContextChanged(snap) => {
                let payload = FlightContextChangedPayload::from(snap);
                if let Err(e) = self.0.emit("flight-context-changed", payload) {
                    log::warn!("[TauriEventBus] Failed to emit 'flight-context-changed': {e}");
                }
            }
        }
    }
}

// ── wire_tauri ─────────────────────────────────────────────────────

/// Stage UI_ATTACH — connect platform RuntimeWiring to Tauri's AppHandle.
///
/// Delegates subsystem init to `kiki_runtime::wiring::RuntimeWiring` and
/// adds only the Tauri-specific pieces: event bus, captured-binding forwarding,
/// heartbeat, startup speech error emission, and AppState registration.
pub(crate) fn wire_tauri(wiring: RuntimeWiring, app: &mut tauri::App) {
    // Restore saved PTT bindings + audio volumes
    wiring.restore_settings();

    // Wire VR overlay (Windows only)
    #[cfg(windows)]
    {
        let vr = wiring.wire_vr_owned();
        if app.manage(crate::VrHandleState(Mutex::new(Some(vr)))) {
            let state = app.state::<crate::VrHandleState>();
            if let Some(vr) = state.0.lock().as_ref() {
                vr.activate();
            };
        }
    }

    // Build Tauri-specific trait impls
    let event_sink: Arc<dyn UxEventSink> =
        Arc::new(crate::ux_events::TauriEventSink(app.handle().clone()));
    let event_bus: Arc<dyn RuntimeEventBus> = Arc::new(TauriEventBus(app.handle().clone()));

    // Start platform services (PTT loop, joystick, WS connect, event bus consumers)
    wiring.start_services(event_sink, event_bus);

    // Emit startup speech error if detected
    if let Some(msg) = wiring.startup_speech_error_for_ui() {
        emit_startup_speech_error(
            app,
            &wiring.overlay_tx,
            &wiring.sfx_bank,
            &wiring.audio_mixer,
            &msg,
        );
    }

    // Tauri-specific: forward captured PTT binding notifications
    {
        let mut captured_rx = wiring.ptt_handler.subscribe_captured_binding();
        let app_for_captured = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            while let Ok(captured) = captured_rx.recv().await {
                if let Err(e) = app_for_captured.emit("ptt-binding-captured", &captured) {
                    log::warn!("[Tauri] Failed to emit ptt-binding-captured event: {e}");
                }
            }
        });
    }

    // Tauri-specific: core heartbeat (10s interval, shutdown-aware)
    {
        const HEARTBEAT_INTERVAL_SECS: u64 = 10;
        let handle_hb = app.handle().clone();
        let mut shutdown_rx = wiring.shutdown_tx.subscribe();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(HEARTBEAT_INTERVAL_SECS)) => {
                        let _ = handle_hb.emit("core-heartbeat", serde_json::Value::Null);
                    }
                    _ = shutdown_rx.recv() => break,
                }
            }
        });
    }

    // Register AppState
    app.manage(AppState {
        configuration_owner: wiring.configuration_owner.clone(),
        process_manager: wiring.process_manager.clone(),
        shutdown_tx: wiring.shutdown_tx.clone(),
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
    });
    app.manage(PreviewProcess(Mutex::new(None)));
}

fn emit_startup_speech_error(
    app: &tauri::App,
    overlay_tx: &broadcast::Sender<kiki_runtime::OverlayPayload>,
    sfx_bank: &Arc<Mutex<SfxBank>>,
    audio_mixer: &Arc<Mutex<AudioMixer>>,
    msg: &str,
) {
    let event_sink: Arc<dyn UxEventSink> =
        Arc::new(crate::ux_events::TauriEventSink(app.handle().clone()));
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
