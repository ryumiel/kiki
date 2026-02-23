//! PTT event loop — receives PTT press/release events and orchestrates audio
//! capture, speech recognition, bridge streaming, and intent dispatch.
//!
//! Extracted from `main.rs` setup() to keep the application entry point focused
//! on Tauri wiring.

use crate::audio::{AudioCapture, AudioLane, AudioMixer, SfxBank, SfxId};
use crate::bridge::stream::BridgeClient;
use crate::overlay_bridge;
use crate::SessionOwner;

use naval_aviation_core::{
    contracts::{ToolRequest, CONTRACT_VERSION},
    speech::{
        actor::SpeechHandle,
        orchestrator::RecognitionResult,
        pipeline::PttPressOutcome,
        structured_payload::build_structured_payload,
    },
    world_model::{ActiveTx, WorldModel},
    CoreRuntime,
};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;
use super::channel::{PttChannelContext, RecipientType};
use super::{PttEvent, PttHandler, PttTxSlot};
use tauri::AppHandle;
use tokio::sync::{watch, Mutex as TokioMutex, RwLock};

/// Bundles all the Arc-cloned handles that the PTT event loop captures.
pub(crate) struct PttEventLoopContext {
    pub ptt_handler: Arc<PttHandler>,
    pub bridge_client: Arc<TokioMutex<BridgeClient>>,
    pub audio_capture: Arc<AudioCapture>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub sfx_bank: Arc<Mutex<SfxBank>>,
    pub app_handle: AppHandle,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub core_runtime: Arc<RwLock<CoreRuntime>>,
    pub active_tx_tx: watch::Sender<ActiveTx>,
    pub speech_handle: Arc<SpeechHandle>,
    pub session_owner: Arc<Mutex<SessionOwner>>,
}

/// Run the PTT event loop. This function never returns under normal operation;
/// it loops forever, processing PTT press/release events from the joystick
/// listener.
pub(crate) async fn run_ptt_event_loop(ctx: PttEventLoopContext) {
    let ptt_events = ctx.ptt_handler.get_event_rx();

    loop {
        let (event, drained_count, recv_wait) = {
            let mut rx = ptt_events.lock().await;
            let recv_started_at = Instant::now();
            let first_event = rx.recv().await;
            let recv_wait = recv_started_at.elapsed();

            let Some(mut event) = first_event else {
                break;
            };

            let mut drained = 0u32;
            while let Ok(next) = rx.try_recv() {
                event = next;
                drained = drained.saturating_add(1);
            }

            (event, drained, recv_wait)
        };

        if drained_count > 0 {
            log::warn!(
                "[{}] PTT EventLoop: coalesced {} stale events, processing final {:?}",
                utc_timestamp_ms(),
                drained_count,
                event
            );
        }

        log::info!(
            "[{}] PTT EventLoop: received {:?} (recv_wait_ms={}, queue_event_age_ms=unknown)",
            utc_timestamp_ms(),
            event,
            recv_wait.as_millis()
        );

        match event {
            PttEvent::Pressed(channel) => {
                handle_ptt_pressed(&ctx, channel).await;
            }
            PttEvent::Released(channel) => {
                handle_ptt_released(&ctx, channel).await;
            }
        }
    }
}

// ── Press handling ──────────────────────────────────────────────────────────

async fn handle_ptt_pressed(ctx: &PttEventLoopContext, channel: PttTxSlot) {
    // Guard: skip if a test session owns the pipeline
    {
        let owner = ctx.session_owner.lock();
        if !matches!(*owner, SessionOwner::Idle) {
            log::warn!(
                "[{}] PTT Pressed: ignored — session owned by {:?}",
                utc_timestamp_ms(),
                *owner
            );
            return;
        }
    }

    log::info!(
        "[{}] PTT Pressed: begin channel={:?}",
        utc_timestamp_ms(),
        channel
    );

    log::debug!(
        "[{}] PTT Pressed: audio_capture running={}",
        utc_timestamp_ms(),
        ctx.audio_capture.is_running()
    );

    if !ctx.audio_capture.is_running() {
        match ctx.audio_capture.start(None) {
            Ok(()) => {
                log::info!(
                    "[{}] PTT Pressed: audio capture started (default device)",
                    utc_timestamp_ms()
                );
            }
            Err(error) => {
                log::warn!(
                    "[{}] PTT Pressed: audio capture start failed: {}",
                    utc_timestamp_ms(),
                    error
                );
            }
        }
    }

    // Drain stale audio chunks before capturing preroll
    log::debug!(
        "[{}] PTT Pressed: draining pending chunks...",
        utc_timestamp_ms()
    );
    ctx.audio_capture.drain_pending_chunks().await;
    log::debug!(
        "[{}] PTT Pressed: drain complete, capturing preroll",
        utc_timestamp_ms()
    );
    let preroll_samples = ctx.audio_capture.on_ptt_press();
    let ptt_start_ms = utc_timestamp_epoch_ms();
    let preroll: Vec<u8> = preroll_samples
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    if let Some(ptt_sfx) = ctx.sfx_bank.lock().get(SfxId::PttPushed) {
        ctx.audio_mixer
            .lock()
            .play_oneshot(AudioLane::Sfx, ptt_sfx);
    }
    log::info!(
        "[{}] PTT Pressed: on_ptt_press captured preroll_samples={}",
        utc_timestamp_ms(),
        preroll_samples.len()
    );

    let previous_active_tx = *ctx.active_tx_tx.borrow();
    let next_active_tx = active_tx_for_slot(channel);
    if let Err(error) = ctx.active_tx_tx.send(next_active_tx) {
        log::warn!(
            "[{}] ActiveTx update failed {:?} -> {:?}: {}",
            utc_timestamp_ms(),
            previous_active_tx,
            next_active_tx,
            error
        );
    } else {
        log::info!(
            "[{}] ActiveTx: {:?} -> {:?}",
            utc_timestamp_ms(),
            previous_active_tx,
            next_active_tx
        );
    }

    // Resolve context for ALL TX slots (Vosk-first)
    let (bridge_context, radio_ctx): (
        PttChannelContext,
        Option<naval_aviation_core::world_model::RadioContext>,
    ) = match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let radio_index = match channel {
                PttTxSlot::TX1 => 0usize,
                PttTxSlot::TX2 => 1,
                PttTxSlot::TX3 => 2,
                _ => unreachable!(),
            };
            let rctx = {
                let model: tokio::sync::RwLockReadGuard<'_, WorldModel> =
                    ctx.world_model.read().await;
                model.resolve_radio_context(radio_index)
            };
            let bridge_ctx = PttChannelContext {
                channel,
                radio_name: rctx.radio_name.clone(),
                frequency_mhz: rctx.frequency_mhz,
                recipient: rctx.recipient.clone(),
                recipient_category: rctx.recipient_category.clone(),
                recipient_type: if rctx.is_intercom { RecipientType::Ics } else { RecipientType::Radio },
            };
            (bridge_ctx, Some(rctx))
        }
        PttTxSlot::TX4 => {
            use naval_aviation_core::world_model::RadioContext;
            let sys_ctx = RadioContext {
                radio_index: 0,
                radio_name: None,
                frequency_mhz: None,
                player_callsign: None,
                recipient: Some("Jarvis".to_string()),
                recipient_category: Some("System".to_string()),
                recipients_on_frequency: vec![("Jarvis".to_string(), "System".to_string())],
                is_intercom: false,
            };
            (create_stub_channel_context(channel), Some(sys_ctx))
        }
    };
    let has_listener = match (&bridge_context.recipient_type, &radio_ctx) {
        (RecipientType::Radio | RecipientType::Ics, Some(rctx)) => rctx.has_listener(),
        _ => has_listener_stub(&bridge_context),
    };
    log::info!(
        "[{}] PTT Pressed: context resolved channel={:?} freq={} listener={}",
        utc_timestamp_ms(),
        channel,
        bridge_context
            .frequency_mhz
            .map(|f| format!("{:.3}", f))
            .unwrap_or_else(|| "none".to_string()),
        has_listener
    );

    if !has_listener {
        overlay_bridge::emit_overlay(
            &ctx.app_handle,
            "No listener on this frequency",
            Some(3000),
        );
        log::warn!(
            "[{}] PTT Pressed: no listener on freq={}, skipping stream start",
            utc_timestamp_ms(),
            bridge_context
                .frequency_mhz
                .map(|f| format!("{:.3}", f))
                .unwrap_or_else(|| "unknown".to_string())
        );
        return;
    }

    // Start Vosk session for all channels that have a radio context.
    if let Some(ref rctx) = radio_ctx {
        let press_outcome = ctx.speech_handle.press(rctx.clone()).await;
        match press_outcome {
            PttPressOutcome::SessionStarted { recipient_class } => {
                log::info!(
                    "[{}] Vosk session started class={recipient_class}",
                    utc_timestamp_ms()
                );
            }
            PttPressOutcome::UnmappedCategory { category } => {
                log::debug!(
                    "[{}] Vosk skipped: unmapped category {category:?}",
                    utc_timestamp_ms()
                );
            }
            PttPressOutcome::Error(e) => {
                log::warn!("[{}] Vosk start failed: {e}", utc_timestamp_ms());
            }
        }
    }

    // Feed preroll samples to Vosk so early speech is not lost
    if radio_ctx.is_some() && !preroll_samples.is_empty() {
        let _ = ctx.speech_handle.push_audio_chunk_24k(&preroll_samples);
    }

    // Start audio capture producer (feeds Vosk via chunk_observer)
    {
        let mut client = ctx.bridge_client.lock().await;
        client.start_capture();
    }

    // Background WS connect (non-blocking, optional for agent fallback path)
    let should_connect = {
        let mut client = ctx.bridge_client.lock().await;
        if client.is_connected_and_alive() {
            false
        } else {
            client.mark_disconnected();
            true
        }
    };

    if should_connect {
        log::info!(
            "[Bridge] Not connected — initiating background connection to ws://localhost:8080/audio"
        );
        let bridge_for_ws = ctx.bridge_client.clone();
        tokio::spawn(async move {
            match BridgeClient::connect_ws("ws://localhost:8080/audio").await {
                Ok((control_tx, audio_tx, writer_handle)) => {
                    let mut client = bridge_for_ws.lock().await;
                    if client.is_connected_and_alive() {
                        writer_handle.abort();
                    } else {
                        client.install_writer(control_tx, audio_tx, writer_handle);
                    }
                }
                Err(e) => log::warn!("[Bridge] Background WS connect failed: {e}"),
            }
        });
    }

    // Optionally send WS start command if already connected (non-blocking)
    {
        let mut client = ctx.bridge_client.lock().await;
        if client.is_connected_and_alive() {
            match client.prepare_start_audio_streaming(
                Some(bridge_context),
                preroll,
                ptt_start_ms,
            ) {
                Ok((control_tx, command)) => {
                    if let Err(error) = control_tx.try_send(command) {
                        client.mark_disconnected();
                        log::warn!(
                            "[{}] BridgeClient: start_audio_streaming send failed: {}",
                            utc_timestamp_ms(),
                            error
                        );
                    } else {
                        log::info!(
                            "[{}] PTT Pressed: WS streaming started",
                            utc_timestamp_ms()
                        );
                    }
                }
                Err(error) => {
                    log::debug!(
                        "[{}] BridgeClient: WS not ready, Vosk-only mode: {}",
                        utc_timestamp_ms(),
                        error
                    );
                }
            }
        }
    }
}

// ── Release handling ────────────────────────────────────────────────────────

async fn handle_ptt_released(ctx: &PttEventLoopContext, channel: PttTxSlot) {
    log::info!(
        "[{}] PTT Released: begin channel={:?}",
        utc_timestamp_ms(),
        channel
    );

    let remaining_samples = {
        let mut client = ctx.bridge_client.lock().await;
        let samples = client.stop_capture();
        client.send_final_frame(&samples);
        samples
    };

    if !remaining_samples.is_empty() {
        let _ = ctx.speech_handle.push_audio_chunk_24k(&remaining_samples);
    }

    // Resolve release context for all TX slots
    let release_ctx = match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let radio_index = match channel {
                PttTxSlot::TX1 => 0usize,
                PttTxSlot::TX2 => 1,
                PttTxSlot::TX3 => 2,
                _ => unreachable!(),
            };
            let model: tokio::sync::RwLockReadGuard<'_, WorldModel> =
                ctx.world_model.read().await;
            let rctx = model.resolve_radio_context(radio_index);
            let vctx = model.validation_context();
            drop(model);
            Some((rctx, vctx))
        }
        PttTxSlot::TX4 => {
            // SystemAgent: skip Vosk recognition
            None
        }
    };

    if let Some((ref rctx, _)) = release_ctx {
        log::info!(
            "[{}] PTT Released: context resolved channel={:?} freq={}",
            utc_timestamp_ms(),
            channel,
            rctx.frequency_mhz
                .map(|f| format!("{:.3}", f))
                .unwrap_or_else(|| "none".to_string())
        );
    }

    if let Some((radio_ctx, validation_ctx)) = release_ctx {
        let result = ctx.speech_handle.release().await;
        match &result {
            RecognitionResult::Dispatched { intent_id, .. }
            | RecognitionResult::DispatchedWithParameter { intent_id, .. }
            | RecognitionResult::DispatchedStructured { intent_id, .. } => {
                let mut payload = serde_json::Map::new();
                let mut skip_dispatch = false;
                if let Some(recipient) = radio_ctx.recipient.as_ref() {
                    payload.insert("recipient".to_string(), json!(recipient));
                }

                match &result {
                    RecognitionResult::DispatchedWithParameter { parameter, .. } => {
                        payload.insert("parameter".to_string(), json!(parameter));
                    }
                    RecognitionResult::DispatchedStructured {
                        resolved_class,
                        command,
                        ..
                    } => {
                        let structured_payload =
                            build_structured_payload(&radio_ctx, *resolved_class, command);
                        if structured_payload.recipient_ambiguous
                            && radio_ctx.recipients_on_frequency.len() > 1
                        {
                            log::info!(
                                "[{}] Vosk structured recipient ambiguous; routing to fallback",
                                utc_timestamp_ms()
                            );
                            skip_dispatch = true;
                        }
                        payload.extend(structured_payload.payload);
                    }
                    _ => {}
                }

                if !skip_dispatch {
                    let request = ToolRequest {
                        version: CONTRACT_VERSION.to_string(),
                        intent: intent_id.clone(),
                        payload: if payload.is_empty() {
                            None
                        } else {
                            Some(serde_json::Value::Object(payload))
                        },
                        context_id: "cli".to_string(),
                        trace_id: None,
                        timestamp: None,
                    };

                    let mut runtime: tokio::sync::RwLockWriteGuard<'_, CoreRuntime> =
                        ctx.core_runtime.write().await;
                    let response = runtime.process_tool_request(&validation_ctx, request);
                    drop(runtime);

                    if response.executed {
                        log::info!(
                            "[{}] Vosk dispatched: {intent_id}",
                            utc_timestamp_ms()
                        );
                    } else {
                        log::warn!(
                            "[{}] Vosk blocked: {intent_id} ({:?})",
                            utc_timestamp_ms(),
                            response.blocked_reason
                        );
                    }
                } else {
                    log::info!(
                        "[{}] Vosk structured dispatch skipped due to ambiguous recipient",
                        utc_timestamp_ms()
                    );
                }
            }
            RecognitionResult::Fallback => {
                log::info!("[{}] Vosk fallback triggered", utc_timestamp_ms());
            }
            RecognitionResult::Error(msg) => {
                log::warn!("[{}] Vosk error: {msg}", utc_timestamp_ms());
            }
        }
    }

    let previous_active_tx = *ctx.active_tx_tx.borrow();
    if let Err(error) = ctx.active_tx_tx.send(ActiveTx::None) {
        log::warn!(
            "[{}] ActiveTx update failed {:?} -> {:?}: {}",
            utc_timestamp_ms(),
            previous_active_tx,
            ActiveTx::None,
            error
        );
    } else {
        log::info!(
            "[{}] ActiveTx: {:?} -> {:?}",
            utc_timestamp_ms(),
            previous_active_tx,
            ActiveTx::None
        );
    }

    log::info!(
        "[{}] BridgeClient: stop_capture + final_frame complete",
        utc_timestamp_ms()
    );
}

// ── Helpers ─────────────────────────────────────────────────────────────────

#[allow(dead_code)]
fn create_stub_channel_context(channel: PttTxSlot) -> PttChannelContext {
    match channel {
        PttTxSlot::TX4 => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::SystemAgent,
        },
        _ => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Radio,
        },
    }
}

fn has_listener_stub(context: &PttChannelContext) -> bool {
    match context.recipient_type {
        RecipientType::SystemAgent => true,
        RecipientType::Radio | RecipientType::Ics => context.recipient.is_some(),
    }
}

fn utc_timestamp_ms() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_timestamp_epoch_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

fn active_tx_for_slot(channel: PttTxSlot) -> ActiveTx {
    match channel {
        PttTxSlot::TX1 => ActiveTx::Radio(0),
        PttTxSlot::TX2 => ActiveTx::Radio(1),
        PttTxSlot::TX3 => ActiveTx::Radio(2),
        PttTxSlot::TX4 => ActiveTx::None,
    }
}
