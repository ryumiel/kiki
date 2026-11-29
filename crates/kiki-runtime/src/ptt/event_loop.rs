//! PTT event loop — receives PTT press/release events and orchestrates audio
//! capture, speech recognition, bridge streaming, and intent dispatch.

pub(super) mod context;
#[cfg(all(windows, feature = "audio-hardware"))]
mod direct;
mod feedback;
#[cfg(all(feature = "audio-hardware", any(windows, test)))]
mod local_start;
mod press;
mod release;
mod session;
mod tasks;
#[cfg(all(windows, feature = "audio-hardware"))]
pub(crate) use context::resolve_press_context_from_model;
#[cfg(all(windows, feature = "audio-hardware"))]
pub(crate) use direct::QualifiedDrain;
#[cfg(all(windows, feature = "audio-hardware"))]
pub(crate) use direct::{run_selected_desktop_ptt_event_loop, DirectDesktopInput};
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use direct::{
    DirectLifecycleCommand as DirectTestCommand, DirectTestControls, DirectTestPlayback,
    LocalCancelTestControls,
};
#[cfg(all(windows, feature = "audio-hardware"))]
pub(crate) use local_start::LocalStartRecognizer;
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use tasks::PartialBarrier;
#[cfg(all(test, windows, feature = "audio-hardware"))]
pub(crate) use test_support::{
    setup_jester_world, start_keyless_peer, DelayedStartBackend, IntentReturningBackend,
};

use crate::application::HeadlessAdmission;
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
    #[cfg(all(test, feature = "audio-hardware"))]
    pub(crate) fixture_input: Option<Arc<TokioMutex<fixture_input::InputFixture>>>,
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
            #[cfg(all(test, feature = "audio-hardware"))]
            let fixture_enabled = ctx.fixture_input.is_some();
            #[cfg(not(all(test, feature = "audio-hardware")))]
            let fixture_enabled = false;
            if !fixture_enabled {
                while let Ok(next) = rx.try_recv() {
                    event = next;
                    drained = drained.saturating_add(1);
                }
            }
            Some((event, drained, recv_wait))
        };
        #[cfg(all(test, feature = "audio-hardware"))]
        let next = async {
            tokio::pin!(next);
            loop {
                if let Some(fixture) = &ctx.fixture_input {
                    let fixture_input::SelectSources {
                        peer,
                        batches,
                        deadline,
                        end,
                        drain,
                        reconnect,
                        recognition,
                    } = fixture.lock().await.sources();
                    let accepted_edge = { fixture.lock().await.edges.try_recv() };
                    if let Ok(edge) = accepted_edge {
                        let event = if edge.release || edge.forced {
                            PttEvent::Released(edge.slot)
                        } else {
                            PttEvent::Pressed(edge.slot)
                        };
                        fixture.lock().await.ready_edge = Some(edge);
                        return Some((event, 0, std::time::Duration::ZERO));
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_millis(1)) => {
                            let mut fixture = fixture.lock().await;
                            fixture.flush().await;
                            fixture.drain_owned_backlog().await;
                            fixture.replay_peer().await;
                        }
                        _ = async { ptt_events.lock().await.recv().await } => {}
                        message = async { match peer { Some(rx) => rx.lock().await.recv().await, None => std::future::pending().await } } => {
                            fixture.lock().await.on_peer(message).await;
                        }
                        batch = async { match batches { Some(rx) => rx.lock().await.recv().await, None => std::future::pending().await } } => {
                            fixture.lock().await.on_batch(batch).await;
                        }
                        _ = async { match deadline { Some(deadline) => tokio::time::sleep_until(deadline).await, None => std::future::pending().await } } => {
                            fixture.lock().await.on_finish_timeout().await;
                        }
                        command = async { match end { Some(rx) => rx.lock().await.recv().await, None => std::future::pending().await } } => {
                            if command.is_some() { fixture.lock().await.end().await; }
                            else { fixture.lock().await.end_rx = None; }
                        }
                        command = async { match drain { Some(rx) => rx.lock().await.recv().await, None => std::future::pending().await } } => {
                            if command.is_some() { fixture.lock().await.observe_device_drain().await; }
                            else { fixture.lock().await.drain_rx = None; }
                        }
                        address = async { match reconnect { Some(rx) => rx.lock().await.recv().await, None => std::future::pending().await } } => {
                            if let Some(address) = address { fixture.lock().await.reconnect(address).await; }
                            else { fixture.lock().await.reconnect_rx = None; }
                        }
                        result = async { recognition.lock().await.recv().await } => {
                            fixture.lock().await.on_start_result(ctx.ptt_handler.as_ref(), result).await;
                        }
                    }
                } else {
                    return next.await;
                }
            }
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
        #[cfg(all(test, feature = "audio-hardware"))]
        if let Some(fixture) = &ctx.fixture_input {
            fixture.lock().await.replay_peer().await;
        }
    }

    if headless.is_none() && desktop.is_none() {
        return true;
    }
    ctx.active_tx_tx.send_replace(ActiveTx::None);
    let mut complete = true;
    if desktop.is_some() {
        let tasks = ctx.bridge_client.lock().await.begin_shutdown();
        for task in tasks {
            if let Err(error) = task.await {
                complete &= error.is_cancelled();
            }
        }
    }
    state.join_retiring_tasks().await && complete
}

async fn dispatch_event(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    event: PttEvent,
    state: &mut PttMutableState,
    admission: Option<&HeadlessAdmission>,
) {
    #[cfg(all(test, feature = "audio-hardware"))]
    if let Some(fixture) = &ctx.fixture_input {
        if fixture.lock().await.handle(ctx, &event).await {
            return;
        }
    }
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
            if admission.is_some() && !std::mem::take(&mut state.headless_press_admitted) {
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

#[cfg(all(test, feature = "audio-hardware"))]
mod fixture_input;
