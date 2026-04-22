//! PTT event loop — receives PTT press/release events and orchestrates audio
//! capture, speech recognition, bridge streaming, and intent dispatch.

mod context;
mod feedback;
mod press;
mod release;
mod session;
mod tasks;

use crate::audio::{AudioMixer, AudioSource, SfxBank};
use crate::bridge::stream::BridgeClient;
use crate::session_events::SessionEventCoordinator;
use crate::ux_events::UxEventSink;
use crate::SessionOwner;

use crate::runtime::CoreRuntime;
use kiki_api::world_model::{ActiveTx, WorldModel};
use kiki_core::contracts::OverlayPayload;
use kiki_speech::actor::SpeechHandle;
use kiki_speech::ptt_dispatcher::PttDispatcher;

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, watch, Mutex as TokioMutex, RwLock};

use session::PttMutableState;

use super::feedback_event::PttFeedbackEvent;
use super::{PttEvent, PttHandler, PttTxSlot};

pub struct PttEventLoopContext {
    pub ptt_handler: Arc<PttHandler>,
    pub bridge_client: Arc<TokioMutex<BridgeClient>>,
    pub audio_capture: Arc<dyn AudioSource>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    pub sfx_bank: Arc<Mutex<SfxBank>>,
    pub event_sink: Arc<dyn UxEventSink>,
    pub session_event_coordinator: Arc<SessionEventCoordinator>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub core_runtime: Arc<RwLock<CoreRuntime>>,
    pub active_tx_tx: watch::Sender<ActiveTx>,
    pub speech_handle: Arc<SpeechHandle>,
    pub session_owner: Arc<Mutex<SessionOwner>>,
    pub overlay_tx: broadcast::Sender<OverlayPayload>,
    pub feedback_tx: broadcast::Sender<PttFeedbackEvent>,
}

pub async fn run_ptt_event_loop(ctx: PttEventLoopContext) {
    let ptt_events = ctx.ptt_handler.get_event_rx();
    let dispatcher = PttDispatcher::new(ctx.core_runtime.clone(), ctx.world_model.clone(), "cli");
    let mut state = PttMutableState::default();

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
                press::handle_pressed(&ctx, channel, &mut state).await;
            }
            PttEvent::Released(channel) => {
                release::handle_released(&ctx, &dispatcher, channel, &mut state).await;
            }
        }
    }
}

fn utc_timestamp_ms() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn utc_timestamp_epoch_ms() -> u64 {
    chrono::Utc::now().timestamp_millis() as u64
}

#[cfg(test)]
mod integration_tests;

#[cfg(test)]
mod test_support;
