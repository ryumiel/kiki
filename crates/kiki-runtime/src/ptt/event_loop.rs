//! PTT event loop — receives PTT press/release events and orchestrates audio
//! capture, speech recognition, and intent dispatch.

pub(super) mod context;
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
mod direct;
mod feedback;
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
mod local_start;
mod press;
mod release;
mod session;
mod tasks;
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) use context::resolve_committed_press;
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use context::resolve_press_context_from_model;
#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) use direct::DirectTestControls;
#[cfg(all(
    windows,
    feature = "audio-hardware",
    feature = "desktop-lifecycle-test"
))]
pub use direct::{integration_general_fixture, protected_rio_dial_fixture};
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) use direct::{
    run_selected_desktop_ptt_event_loop, CoreRelaySource, DirectDesktopInput,
    ProtectedAttachmentOwner, QualifiedDrain,
};
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use direct::{
    DirectLifecycleCommand as DirectTestCommand, DirectTestPlayback, LocalCancelTestControls,
};
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) use local_start::LocalStartRecognizer;
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use tasks::PartialBarrier;
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use test_support::{
    jester_radio_snapshot, setup_jester_radios, setup_jester_world, start_keyless_peer,
    DelayedStartBackend, IntentReturningBackend, KeylessPeer, StubRecognizerBackend,
};

use crate::application::HeadlessAdmission;
use crate::audio::{AudioMixer, AudioSource, SfxBank};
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
use tokio::sync::{broadcast, watch, RwLock};

use session::PttMutableState;

use super::feedback_event::PttFeedbackEvent;
use super::{PttEvent, PttHandler, PttTxSlot};

pub struct PttEventLoopContext {
    pub ptt_handler: Arc<PttHandler>,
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
    run_loop(ctx, None, None).await;
}

pub(crate) async fn run_headless_ptt_event_loop(
    ctx: PttEventLoopContext,
    admission: HeadlessAdmission,
    shutdown: broadcast::Receiver<()>,
) -> bool {
    run_loop(ctx, Some((admission, shutdown)), None).await
}

#[cfg(feature = "audio-hardware")]
pub(crate) async fn run_desktop_ptt_event_loop(
    ctx: PttEventLoopContext,
    retiring: watch::Receiver<bool>,
) -> bool {
    run_loop(ctx, None, Some(retiring)).await
}

async fn run_loop(
    ctx: PttEventLoopContext,
    mut headless: Option<(HeadlessAdmission, broadcast::Receiver<()>)>,
    mut desktop: Option<watch::Receiver<bool>>,
) -> bool {
    let ptt_events = ctx.ptt_handler.get_event_rx();
    let dispatcher = PttDispatcher::new(ctx.core_runtime.clone(), ctx.world_model.clone(), "cli");
    let mut state = PttMutableState {
        retiring_tasks: (headless.is_some() || desktop.is_some()).then(Vec::new),
        ..PttMutableState::default()
    };

    loop {
        let next = async {
            let mut rx = ptt_events.lock().await;
            let recv_started_at = Instant::now();
            let mut event = rx.recv().await?;
            let recv_wait = recv_started_at.elapsed();
            let mut drained = 0u32;
            let claimed = state.claimed_channel();
            let mut released = None;
            while let Ok(next) = rx.try_recv() {
                if let PttEvent::Released(slot) = event {
                    if Some(slot) == claimed {
                        released = Some(slot);
                    }
                }
                event = next;
                drained = drained.saturating_add(1);
            }
            // A later press/release pair may have been coalesced away. End
            // the held session only if its own release was in the batch.
            if let (PttEvent::Released(_), Some(slot)) = (&event, released) {
                event = PttEvent::Released(slot);
            }
            Some((event, drained, recv_wait))
        };
        let next = if let Some((_, shutdown)) = &mut headless {
            tokio::select! {
                biased;
                _ = shutdown.recv() => None,
                event = next => event,
            }
        } else if let Some(retiring) = &mut desktop {
            tokio::select! {
                biased;
                _ = retiring.wait_for(|closed| *closed) => None,
                event = next => event,
            }
        } else {
            next.await
        };
        let Some((event, drained_count, recv_wait)) = next else {
            break;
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

        let admission = headless.as_ref().map(|(admission, _)| admission);
        let dispatch = dispatch_event(&ctx, &dispatcher, event, &mut state, admission);
        if let Some(retiring) = &mut desktop {
            tokio::select! {
                biased;
                _ = retiring.wait_for(|closed| *closed) => break,
                () = dispatch => {}
            }
        } else {
            dispatch.await;
        }
    }

    if headless.is_none() && desktop.is_none() {
        return true;
    }
    ctx.active_tx_tx.send_replace(ActiveTx::None);
    state.join_retiring_tasks().await
}

async fn dispatch_event(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    event: PttEvent,
    state: &mut PttMutableState,
    admission: Option<&HeadlessAdmission>,
) {
    match event {
        PttEvent::Pressed(channel) => {
            if let Some(gate) = admission {
                if !gate.allows_work() {
                    return;
                }
                state.headless_press_admitted = true;
            }
            press::handle_pressed(ctx, channel, state, admission).await;
        }
        PttEvent::Released(channel) => {
            if admission.is_some() && !state.headless_press_admitted {
                return;
            }
            release::handle_released(ctx, dispatcher, channel, state).await;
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
