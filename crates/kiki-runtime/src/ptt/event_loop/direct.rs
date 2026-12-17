use std::collections::VecDeque;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use kiki_api::world_model::{ActiveTx, CommittedRadioContext, RadioAccess};
use kiki_desktop_contracts::device_capabilities::{self, DeviceCapabilities};
use kiki_desktop_contracts::voice_handoff;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, watch};

use self::protected::{strip_shared_hello_features, PeerSocket, ProtectedFramed};
use crate::application::ManagedRioConnector;
use crate::protected_rio_transport::verified_core_relay;
use crate::protected_rio_transport::{
    ConversationRestart, FrameStep, ProtectedRioConnectAdmission, ProtectedRioConnectError,
    ProtectedRioConnector, ProtectedRioFrame, VerifiedCoreRelay,
};

mod delivery;
use delivery::{Attempt, Notice};
mod protected;
#[cfg(windows)]
mod voice_trace;
use crate::audio::capture::direct_input::{Epochs, Packet};
use crate::audio::capture::{TaggedAudioResampler, VoiceCapturePreparation};
use crate::audio::{AudioCapture, AudioSource, DesktopAdmission, MixerHandle};
use crate::runtime::rio_v3_attachment::{
    validate_server, Attachment, Framed, Press, MAX_UTTERANCE_SAMPLES,
};
use crate::runtime::AudioPlaybackSink;
use crate::SessionOwner;
use kiki_speech::actor::{SessionCancellation, SessionTerminalCause};
use kiki_speech::resampler::{resample_24k_to_16k_stateful, ResamplerState};
use kiki_speech::{FallbackRequest, RecipientClass, RecognitionResult};

use super::super::handler::{DirectEdge, PttHandler};
use super::feedback::emit_press_error_feedback;
use super::local_start::{LocalStartRecognizer, StartAssessment};
use super::release::emit_session_end;
use super::session::{abort_all_session_tasks, mark_released, try_mark_timeout};
use super::{
    dispatch_event, PttDispatcher, PttEvent, PttEventLoopContext, PttMutableState, PttTxSlot,
};

pub(crate) struct DirectDesktopInput {
    pub(crate) endpoint: Option<SocketAddr>,
    pub(crate) managed: Option<ManagedRioConnector>,
    pub(crate) protected: Option<ProtectedRioConnector>,
    pub(crate) core_relay: Option<CoreRelaySource>,
    pub(crate) attachment_owner: Option<Arc<ProtectedAttachmentOwner>>,
    pub(crate) shared_restart: Option<ConversationRestart>,
    pub(crate) owned_foreground: Option<Arc<crate::supervisor::ProcessManager>>,
    pub(crate) epochs: Arc<Epochs>,
    pub(crate) packets: mpsc::Receiver<Packet>,
    pub(crate) edges: mpsc::Receiver<DirectEdge>,
    pub(crate) sink: Arc<dyn AudioPlaybackSink>,
    pub(crate) voice_mixer: Option<Arc<MixerHandle>>,
    pub(crate) qualified_drain: Option<Arc<QualifiedDrain>>,
    pub(crate) admission: Arc<DesktopAdmission>,
    pub(crate) capture: Arc<AudioCapture>,
    pub(crate) local_start: Option<LocalStartRecognizer>,
    pub(crate) configuration: Arc<crate::configuration::ConfigurationOwner>,
    pub(crate) fallback: Option<mpsc::Receiver<FallbackRequest>>,
    pub(crate) lifecycle: Option<LifecycleInbox>,
    #[cfg(test)]
    pub(crate) controls: Option<Arc<DirectTestControls>>,
}

impl DirectDesktopInput {
    #[cfg(target_os = "macos")]
    fn with_owned_capture(
        &self,
        launch: &crate::supervisor::RioLaunchRetirement,
        epoch: u64,
        publish: impl FnOnce(u64) -> bool,
    ) -> Option<bool> {
        let published = self
            .capture
            .start_for_owned_rio(launch, |producer| {
                !self.epochs.faulted(epoch) && publish(producer)
            })
            .ok();
        if published != Some(true) {
            self.epochs.publish_retirement(epoch);
        }
        published
    }

    fn selected_target(&self) -> Option<DialTarget> {
        if let Some(connect) = &self.protected {
            return Some(DialTarget::Protected(
                connect.clone(),
                self.admission.clone(),
                self.core_relay.clone(),
            ));
        }
        self.owned_foreground
            .clone()
            .map(|manager| {
                DialTarget::Owned(manager, self.admission.clone(), self.core_relay.clone())
            })
            .or_else(|| self.managed.clone().map(DialTarget::Managed))
    }
}

pub(crate) type QualifiedDrain = dyn Fn(u64, u64) -> Option<u64> + Send + Sync;
pub(crate) type CoreRelaySource = Arc<dyn Fn() -> VerifiedCoreRelay + Send + Sync>;

/// Integration's application lifetime owns custody of the authenticated attachment.
/// A single runtime at a time drives it. Only an explicit restart can return it.
#[derive(Default)]
pub(crate) struct ProtectedAttachmentOwner(parking_lot::Mutex<AttachmentCustody>);

#[derive(Default)]
struct AttachmentCustody {
    restarting: bool,
    closed: bool,
    parked: Option<oneshot::Sender<oneshot::Sender<Peer>>>,
}

impl ProtectedAttachmentOwner {
    pub(crate) fn prepare_restart(&self) {
        let mut custody = self.0.lock();
        if !custody.closed {
            custody.restarting = true;
        }
    }

    pub(crate) fn cancel_restart(&self) {
        let parked = {
            let mut custody = self.0.lock();
            custody.restarting = false;
            custody.parked.take()
        };
        drop(parked);
    }

    pub(crate) fn close(&self) {
        self.0.lock().closed = true;
        self.cancel_restart();
    }

    async fn take(&self) -> Option<Peer> {
        let parked = {
            let mut custody = self.0.lock();
            custody.restarting = false;
            custody.parked.take()?
        };
        let (send, receive) = oneshot::channel();
        parked.send(send).ok()?;
        receive.await.ok()
    }

    async fn return_attachment(&self, mut peer: Peer) {
        if !self.0.lock().restarting {
            return;
        }
        if !tokio::time::timeout(Duration::from_millis(2500), peer.retire_runtime())
            .await
            .is_ok_and(|result| result.is_ok())
        {
            return;
        }
        let mut custody = self.0.lock();
        if custody.restarting && !custody.closed && custody.parked.is_none() {
            let (claim, parked) = oneshot::channel();
            custody.parked = Some(claim);
            tokio::spawn(peer.wait_for_runtime(parked));
        }
    }
}

#[cfg_attr(not(all(test, windows)), allow(dead_code))]
pub(crate) enum DirectLifecycleCommand {
    #[cfg(test)]
    Start,
    End,
    Reconnect(SocketAddr),
}

pub(crate) type LifecycleInbox = Arc<tokio::sync::Mutex<mpsc::Receiver<DirectLifecycleCommand>>>;

#[cfg(test)]
pub(crate) struct DirectTestControls {
    pub(crate) commands: LifecycleInbox,
    pub(crate) playback_sink: Option<DirectTestPlayback>,
    pub(crate) observed: mpsc::UnboundedSender<Value>,
    pub(crate) allow_media: watch::Receiver<bool>,
    pub(crate) allow_edges: watch::Receiver<bool>,
    pub(crate) allow_packets: watch::Receiver<bool>,
    pub(crate) allow_admission: watch::Receiver<bool>,
    #[cfg(windows)]
    pub(crate) fallback_requests:
        parking_lot::Mutex<Option<mpsc::Sender<kiki_speech::FallbackRequest>>>,
    #[cfg(windows)]
    pub(crate) fallback_url: String,
    #[cfg(windows)]
    pub(crate) bridge_url: Option<String>,
    pub(crate) local_cancel: Option<Arc<LocalCancelTestControls>>,
}

#[cfg(test)]
pub(crate) struct DirectTestPlayback {
    pub(crate) sink: Arc<dyn AudioPlaybackSink>,
    pub(crate) qualified_drain: Option<Arc<QualifiedDrain>>,
}

#[cfg(test)]
pub(crate) struct LocalCancelTestControls {
    #[cfg(windows)]
    pub(crate) backend: parking_lot::Mutex<Option<Box<dyn kiki_speech::RecognizerBackend>>>,
    #[cfg(windows)]
    pub(crate) session_timeout: Duration,
    pub(crate) allow_timeout_watcher: watch::Receiver<bool>,
    pub(crate) before_edge:
        parking_lot::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    pub(crate) before_partial: parking_lot::Mutex<Option<super::tasks::PartialBarrier>>,
    pub(crate) cutoff_outcome: parking_lot::Mutex<Option<oneshot::Receiver<bool>>>,
}

pub(crate) async fn run_selected_desktop_ptt_event_loop(
    ctx: PttEventLoopContext,
    mut retiring: watch::Receiver<bool>,
    direct: Option<DirectDesktopInput>,
) -> bool {
    let mut state = PttMutableState {
        retiring_tasks: Some(Vec::new()),
        local_only: true,
        ..PttMutableState::default()
    };
    let dispatcher = PttDispatcher::new(ctx.core_runtime.clone(), ctx.world_model.clone(), "cli");
    let owner = direct
        .as_ref()
        .and_then(|input| input.attachment_owner.clone());
    let admission = direct
        .as_ref()
        .filter(|input| input.protected.is_some())
        .map(|input| input.admission.clone());
    let mut peer = None;
    let run = async {
        if let Some(direct) = direct {
            if direct.protected.is_some() && !direct.admission.wait_for_protected_attach().await {
                return;
            }
            run_selected(&ctx, &dispatcher, &mut state, direct, &mut peer).await;
        } else {
            // Installation failure still closes both legacy network paths.
            let events = ctx.ptt_handler.get_event_rx();
            while let Some(event) = events.lock().await.recv().await {
                dispatch_event(&ctx, &dispatcher, event, &mut state, None).await;
            }
        }
    };
    let retired = tokio::select! {
        biased;
        () = async {
            match &admission {
                Some(admission) => admission.wait_for_protected_retirement().await,
                None => std::future::pending().await,
            }
        } => true,
        result = retiring.wait_for(|closed| *closed) => result.is_ok(),
        () = run => false,
    };
    if let Some(connection) = &mut peer {
        connection.supersede_delivery(&ctx);
        connection.delivery = None;
    }
    if let Some((owner, peer)) = owner.zip(peer).filter(|_| retired) {
        owner.return_attachment(peer).await;
    }
    ctx.active_tx_tx.send_replace(ActiveTx::None);
    state.join_retiring_tasks().await
}

async fn run_selected(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    state: &mut PttMutableState,
    mut input: DirectDesktopInput,
    mut peer: &mut Option<Peer>,
) {
    #[cfg(test)]
    if let Some(fixture) = input
        .controls
        .as_ref()
        .and_then(|controls| controls.local_cancel.as_ref())
    {
        state.allow_timeout_watcher = Some(fixture.allow_timeout_watcher.clone());
        state.before_partial = fixture.before_partial.lock().take();
    }
    if let Some(owner) = &input.attachment_owner {
        *peer = owner.take().await.and_then(|mut peer| {
            peer.resume_runtime(&input, ctx.ptt_handler.latest_direct_epoch())
                .ok()?;
            Some(peer)
        });
    }
    let mut generation = peer.as_ref().map_or(1, |peer| peer.attachment.generation());
    let mut opening = if peer.is_none() {
        input
            .selected_target()
            .or_else(|| input.endpoint.map(DialTarget::Loopback))
            .map(|target| dial_peer(target, input.sink.clone(), generation))
    } else {
        None
    };
    let mut retry_at = tokio::time::Instant::now();
    let mut reported_connect_failure = false;
    let mut protected_auth_failed = false;
    let mut reconnect = None;
    let mut retired_output = None::<Attachment>;
    let mut unsettled_end = None;
    let events = ctx.ptt_handler.get_event_rx();
    let speech_terminal = ctx.speech_handle.subscribe_session_terminal_events();
    let mut local = None;
    let mut local_capture_allowed = true;
    let mut idle_capture = None::<LocalCapture>;
    let mut radio = None::<RadioCapture>;
    let mut held_radio = None::<HeldRadio>;
    let mut radio_release = None::<PendingRadioRelease>;
    let mut start_recognition = None::<PendingStartRecognition>;
    let mut discard_start_result = false;
    let mut format = None;
    let mut deferred = None::<Deferred>;
    let mut last_input_edge = 0;
    let mut early_packets = VecDeque::<Packet>::new();
    #[cfg(test)]
    let mut edge_barrier = None::<oneshot::Receiver<()>>;
    #[cfg(test)]
    let mut receive_forced_edge_first = false;
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
        if let Some(connection) = peer
            .as_mut()
            .filter(|connection| connection.socket.is_retired())
        {
            connection.close();
        }
        #[cfg(test)]
        let can_retire_radio =
            edge_barrier.is_none() && !std::mem::take(&mut receive_forced_edge_first);
        #[cfg(not(test))]
        let can_retire_radio = true;
        if let Some(requests) = &mut input.fallback {
            while let Ok(request) = requests.try_recv() {
                associate_fallback(
                    radio.as_mut(),
                    request,
                    #[cfg(test)]
                    input.controls.as_deref(),
                );
            }
        }
        if let Some(connection) = peer.as_mut() {
            connection.present_delivery(ctx);
        }
        if held_radio
            .as_ref()
            .is_some_and(|held| input.epochs.faulted(held.press.id))
        {
            held_radio = None;
        }
        if let Some(active) = &mut radio {
            let epoch = active.capture.tagged.epoch;
            if radio_release.is_none() {
                let drained = input.capture.local_audio_queue_is_empty();
                if active.capture.tagged.timed_out()
                    || (!drained
                        && active
                            .capture
                            .tagged
                            .released
                            .is_some_and(|released| released.elapsed() >= Duration::from_secs(2)))
                {
                    input.epochs.publish_retirement(epoch);
                }
                if input.epochs.faulted(epoch) && can_retire_radio {
                    radio = None;
                    local_capture_allowed = retire_local_radio(ctx, state, &input, epoch).await;
                    state.tagged_radio = None;
                } else if active.capture.tagged.ready() && drained {
                    active.release_requested = true;
                    let speech = ctx.speech_handle.clone();
                    radio_release = Some(Box::pin(async move { speech.release().await }));
                }
            }
        }
        if radio.is_none() && local_capture_allowed {
            match held_radio.as_ref().map(|held| radio_access(&held.press)) {
                Some(RadioAccess::Withdrawn) => {
                    let held = held_radio.take().expect("withdrawn held radio press");
                    input.epochs.publish_retirement(held.press.id);
                }
                Some(RadioAccess::Current(())) => {
                    let held = held_radio.take().expect("ready held radio press");
                    let released_at = held.released;
                    let route = peer
                        .as_ref()
                        .and_then(|peer| peer.radio_route(held.press.id));
                    radio = begin_tagged_radio(
                        ctx,
                        dispatcher,
                        state,
                        &input.capture,
                        &input.epochs,
                        route,
                        held.press,
                    )
                    .await;
                    if let Some(active) = &mut radio {
                        active.capture.tagged.released = released_at;
                        for packet in held.packets {
                            active.consume(
                                packet,
                                format,
                                &input.capture,
                                &input.epochs,
                                ctx.speech_handle.is_session_active(),
                            );
                        }
                    }
                }
                Some(RadioAccess::Busy) | None => {}
            }
        }
        if let Some(capture) = &idle_capture {
            let epoch = capture.tagged.epoch;
            if capture.tagged.timed_out() {
                input.epochs.publish_retirement(epoch);
            }
            if input.epochs.faulted(epoch)
                || !peer
                    .as_ref()
                    .is_some_and(|peer| peer.accepts_idle_epoch(epoch))
                || epoch != ctx.ptt_handler.latest_direct_epoch()
            {
                #[cfg(windows)]
                if let Some(trace) = peer.as_mut().and_then(Peer::voice_trace) {
                    trace.idle_capture("retired", capture.trace_frames.unwrap_or(0), &capture.pcm);
                }
                idle_capture = None;
            } else if capture.tagged.ready() && start_recognition.is_none() {
                let capture = idle_capture.take().expect("ready local start capture");
                #[cfg(windows)]
                if let Some(trace) = peer.as_mut().and_then(Peer::voice_trace) {
                    trace.idle_capture("drained", capture.trace_frames.unwrap_or(0), &capture.pcm);
                }
                if let (Some(recognizer), Some(peer)) = (&input.local_start, &peer) {
                    let recognizer = recognizer.clone();
                    let generation = peer.attachment.generation();
                    start_recognition = Some(Box::pin(async move {
                        let assessment = recognizer.assess(epoch, &capture.pcm).await;
                        (epoch, generation, assessment)
                    }));
                }
            }
        }
        if local.is_some_and(|(epoch, _)| input.epochs.faulted(epoch)) {
            local = None;
            state.stop_local_capture().await;
            let _ = ctx.audio_capture.on_ptt_release();
            ctx.active_tx_tx.send_replace(ActiveTx::None);
        }
        if let Some(attachment) = &mut retired_output {
            attachment.settle_retiring_output(input.sink.as_ref());
            if !attachment.has_output() {
                retired_output = None;
            }
        }
        if let Some(peer) = peer.as_mut().filter(|peer| !peer.closed) {
            if let Some(first_operation) = &peer.first_status_operation {
                if let Some((instance, operation)) = unsettled_end.take() {
                    if peer.instance == instance && first_operation.as_ref() == Some(&operation) {
                        peer.attachment
                            .settle_reconnected_end(peer.sink.as_ref(), &operation);
                    }
                }
            }
            peer.observe_playback(input.qualified_drain.as_deref());
            #[cfg(test)]
            let active_epoch = peer.capture.as_ref().map(|capture| capture.press.edge);
            if peer.reap(&input.epochs).is_err() {
                peer.close();
            }
            #[cfg(test)]
            if let (Some(epoch), Some(controls)) = (active_epoch, &input.controls) {
                if peer.capture.is_none() && input.epochs.faulted(epoch) {
                    let _ = controls.observed.send(json!({"test_retired_epoch":epoch}));
                }
            }
            if deferred.as_ref().is_some_and(|pending| {
                input.epochs.faulted(pending.press.id)
                    || peer.attachment.operation() != Some(&pending.operation)
            }) {
                deferred = None;
            }
            if peer.can_begin() {
                if let Some(pending) = deferred.take() {
                    peer.begin(
                        ctx,
                        &input.epochs,
                        pending.press,
                        #[cfg(target_os = "macos")]
                        &input,
                    );
                    if let Some(edge) = pending.release {
                        peer.edge(ctx, &edge);
                    }
                    for packet in pending.packets {
                        peer.packet(packet, format, &input.epochs);
                    }
                }
            }
            if input.edges.is_empty()
                && !deferred
                    .as_ref()
                    .is_some_and(|pending| peer.matches_repress(pending))
            {
                if let Some(grant) = peer.held_grant.take() {
                    peer.present_delivery(ctx);
                    if peer
                        .apply_with_retry(
                            &ctx.ptt_handler,
                            &input.admission,
                            SocketStep::Read(Ok(grant)),
                        )
                        .await
                        .is_err()
                    {
                        peer.close();
                    }
                }
            }
        }
        if peer.as_ref().is_some_and(|peer| peer.closed) {
            let mut old = peer.take().expect("closed peer");
            old.present_delivery(ctx);
            if input.protected.is_some() {
                early_packets.clear();
                idle_capture = None;
            } else if let Some(operation) = old.unsettled_end.take() {
                unsettled_end = Some((old.instance.take(), operation));
            }
            retry_at = tokio::time::Instant::now();
            if old.attachment.has_output() {
                retired_output = Some(std::mem::replace(
                    &mut old.attachment,
                    Attachment::after_handshake(generation),
                ));
            }
            deferred = None;
            #[cfg(test)]
            if let Some(controls) = &input.controls {
                let _ = controls.observed.send(json!({"test_disconnected":true}));
            }
        }
        if retired_output.is_none() && opening.is_none() && peer.is_none() {
            let target = reconnect.take().map(DialTarget::Loopback).or_else(|| {
                if !protected_auth_failed && tokio::time::Instant::now() >= retry_at {
                    input.selected_target()
                } else {
                    None
                }
            });
            if let Some(target) = target {
                generation += 1;
                opening = Some(dial_peer(target, input.sink.clone(), generation));
            }
        }
        #[cfg(test)]
        let (edges_ready, packets_ready) =
            input.controls.as_ref().map_or((true, true), |controls| {
                let edges = *controls.allow_edges.borrow();
                let packets = *controls.allow_packets.borrow();
                if !edges {
                    let _ = controls.observed.send(json!({"test_edges_paused":true}));
                }
                if !packets {
                    let _ = controls.observed.send(json!({"test_packets_paused":true}));
                }
                (edges, packets)
            });
        #[cfg(not(test))]
        let (edges_ready, packets_ready) = (true, true);
        #[cfg(test)]
        if radio.is_some() && edge_barrier.is_none() {
            let barrier = input
                .controls
                .as_ref()
                .and_then(|controls| controls.local_cancel.as_ref()?.before_edge.lock().take());
            if let Some((entered, resume)) = barrier {
                let _ = entered.send(());
                edge_barrier = Some(resume);
            }
        }
        #[cfg(test)]
        let edges_ready = edges_ready && edge_barrier.is_none();
        tokio::select! {
            biased;
            restart = async {
                match &input.shared_restart {
                    Some(control) => control.receive().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(request) = restart {
                    if let Some(peer) = peer.as_mut().filter(|peer| !peer.closed) {
                        if let Some(socket) = peer.socket.protected() {
                            if request.select_voice {
                                socket.select_voice(request, |conversation, revision| {
                                    let owner = ctx.session_owner.lock();
                                    if !matches!(*owner, SessionOwner::Idle) || input.capture.is_active() {
                                        return Err(io::Error::other("Local voice is in use"));
                                    }
                                    let media = VoiceMediaPreparation::prepare(
                                        input.capture.clone(), input.epochs.clone(), peer.sink.as_ref(),
                                        input.voice_mixer.clone(),
                                    )?;
                                    let id = peer.attachment.queue_voice_selection(conversation, revision)
                                        .ok_or_else(|| io::Error::other("Rio request identifiers exhausted"))?;
                                    peer.voice_media = Some(media);
                                    Ok(id)
                                });
                            } else {
                                socket.restart(request, |conversation| peer.attachment.queue_conversation_restart(conversation));
                            }
                            continue;
                        }
                    }
                    let _ = request.result.send(Err(io::Error::other("Rio connection changed before the restart")));
                }
            }
            activity = async {
                match &input.shared_restart {
                    Some(control) => control.receive_activity().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(request) = activity {
                    if let Some(peer) = peer.as_mut().filter(|peer| !peer.closed) {
                        peer.change_activity(request);
                    } else {
                        let _ = request.result.send(Err(io::Error::other("Rio activity connection changed")));
                    }
                }
            }
            command = async {
                match &input.lifecycle {
                    Some(inbox) => inbox.lock().await.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match command {
                    Some(DirectLifecycleCommand::End) => {
                        if let Some(peer) = &mut peer {
                            peer.end();
                        }
                        deferred = None;
                        idle_capture = None;
                        discard_start_result |= start_recognition.is_some();
                    }
                    Some(DirectLifecycleCommand::Reconnect(endpoint))
                        if endpoint.ip().is_loopback() && endpoint.port() != 0 =>
                    {
                        if let Some(peer) = &mut peer {
                            peer.close();
                        }
                        opening = None;
                        reconnect = Some(endpoint);
                        deferred = None;
                        idle_capture = None;
                    }
                    Some(DirectLifecycleCommand::Reconnect(_)) => {}
                    #[cfg(test)]
                    Some(DirectLifecycleCommand::Start) => {
                        if let Some(peer) = &mut peer {
                            peer.attachment.start();
                        }
                    }
                    None => input.lifecycle = None,
                }
            }
            () = async {
                #[cfg(test)]
                if let Some(resume) = &mut edge_barrier {
                    let _ = resume.await;
                    return;
                }
                std::future::pending::<()>().await;
            } => {
                #[cfg(test)]
                {
                    edge_barrier = None;
                    receive_forced_edge_first = true;
                }
            }
            ready = async {
                opening.as_mut().expect("dialing Rio").await
            }, if opening.is_some() => {
                if input.protected.is_some() && input.admission.publish(|| ()).is_none() {
                    break;
                }
                opening = None;
                protected_auth_failed = ready.protected_auth_failed;
                retry_at = tokio::time::Instant::now() + Duration::from_secs(1);
                *peer = ready.peer.and_then(|mut connection| {
                    connection.operation_floor = ctx.ptt_handler.latest_direct_epoch();
                    if let (Some(socket), Some(control)) = (connection.socket.protected(), &input.shared_restart) {
                        socket.enable_restart(control.clone());
                    }
                    match connection.socket.retirement() {
                        Some(launch) => launch.while_active(|| Ok(connection)).ok(),
                        None => Some(connection),
                    }
                });
                if peer.is_some() {
                    reported_connect_failure = false;
                } else if protected_auth_failed || !reported_connect_failure {
                    if let Some(error) = ready.diagnostic {
                        log::warn!("Rio voice attachment failed: {error}");
                        reported_connect_failure = true;
                    }
                }
                #[cfg(test)]
                if let Some(controls) = &input.controls {
                    let _ = controls.observed.send(json!({
                        "test_peer_ready": peer.is_some(),
                        "test_peer_endpoint": ready.endpoint.map(|endpoint| endpoint.to_string()),
                        "test_peer_failure": ready.failure,
                    }));
                }
            }
            edge = input.edges.recv(), if edges_ready => {
                let Some(edge) = edge else { break; };
                if !edge.release && !edge.forced {
                    last_input_edge = edge.id;
                    if let Some(peer) = peer.as_mut() {
                        peer.supersede_delivery(ctx);
                    }
                }
                #[cfg(test)]
                let edge_observed = json!({"test_edge_epoch":edge.id,"test_edge_released":edge.release || edge.forced});
                if !edge.release && !edge.forced && edge.slot == PttTxSlot::TX4
                    && peer.as_ref().is_some_and(|peer| peer.accepts_epoch(edge.id))
                {
                    if let Some(peer) = peer.as_mut().filter(|peer| peer.allows_press(&edge)) {
                        if peer.can_begin() {
                            peer.begin(
                                ctx,
                                &input.epochs,
                                edge,
                                #[cfg(target_os = "macos")]
                                &input,
                            );
                        } else if deferred.is_none() {
                            deferred = peer.attachment.operation().map(|operation| Deferred {
                                operation: operation.to_owned(), press: edge, release: None,
                                packets: VecDeque::new(),
                            });
                        }
                    }
                } else if edge.release || edge.forced {
                    if let Some(capture) = idle_capture.as_mut().filter(|capture| capture.tagged.epoch == edge.id) {
                        capture.tagged.released = Some(tokio::time::Instant::now());
                        #[cfg(windows)]
                        if let Some(trace) = peer.as_mut().and_then(Peer::voice_trace) {
                            trace.idle_capture("release", capture.trace_frames.unwrap_or(0), &capture.pcm);
                        }
                    }
                    if let Some(peer) = &mut peer {
                        peer.edge(ctx, &edge);
                    }
                    if let Some(pending) = deferred.as_mut().filter(|pending| pending.press.id == edge.id) {
                        pending.release = Some(edge.clone());
                    }
                    if let Some(held) = held_radio.as_mut().filter(|held| held.press.id == edge.id) {
                        held.released = Some(tokio::time::Instant::now());
                    }
                    if radio.as_ref().is_some_and(|radio| radio.capture.tagged.epoch == edge.id) {
                        if radio_release.is_none() && (edge.forced || input.epochs.faulted(edge.id)) {
                            radio = None;
                            local_capture_allowed = retire_local_radio(ctx, state, &input, edge.id).await;
                            state.tagged_radio = None;
                        } else if let Some(active) = &mut radio {
                            if let Some(session) = &state.active_session {
                                abort_all_session_tasks(session);
                            }
                            active.capture.tagged.released = Some(tokio::time::Instant::now());
                        }
                    }
                    if local.is_some_and(|(epoch, _)| epoch == edge.id) {
                        local = None;
                        dispatch_event(ctx, dispatcher, PttEvent::Released(edge.slot), state, None).await;
                    }
                } else if edge.slot == PttTxSlot::TX4 && peer.is_some() {
                    if local_capture_allowed
                        && input.local_start.is_some()
                        && peer.as_ref().is_some_and(|peer| peer.accepts_idle_epoch(edge.id))
                        && !input.epochs.faulted(edge.id)
                        && ctx.audio_capture.allows_capture()
                        && matches!(*ctx.session_owner.lock(), SessionOwner::Idle)
                    {
                        #[cfg(windows)]
                        let trace_frames = peer.as_mut().and_then(Peer::voice_trace).map(|_| 0);
                        let mut publish = |producer| {
                            idle_capture = Some(LocalCapture {
                                tagged: TaggedCapture::new(edge.id, producer),
                                pcm: Vec::new(),
                                #[cfg(windows)]
                                trace_frames,
                            });
                            true
                        };
                        #[cfg(target_os = "macos")]
                        let owned = peer.as_ref().and_then(|peer| peer.socket.retirement()).is_some_and(|launch| {
                            input.with_owned_capture(&launch, edge.id, &mut publish);
                            true
                        });
                        #[cfg(not(target_os = "macos"))]
                        let owned = false;
                        if !owned && (ctx.audio_capture.is_running() || ctx.audio_capture.start(None).is_ok()) {
                            if let Some(producer) = input.epochs.current_producer() {
                                publish(producer);
                            }
                        }
                        #[cfg(windows)]
                        if let Some(trace) = peer.as_mut().and_then(Peer::voice_trace) {
                            let started = idle_capture.as_ref().is_some_and(|capture| capture.tagged.epoch == edge.id);
                            trace.idle_capture(if started { "began" } else { "capture_unavailable" }, 0, &[]);
                        }
                    } else {
                        #[cfg(windows)]
                        if let Some(trace) = peer.as_mut().and_then(Peer::voice_trace) {
                            trace.idle_capture("admission_blocked", 0, &[]);
                        }
                    }
                } else if local_capture_allowed && !input.epochs.faulted(edge.id) {
                    if edge.slot != PttTxSlot::TX4 {
                        let access = radio_access(&edge);
                        if access == RadioAccess::Withdrawn {
                            input.epochs.publish_retirement(edge.id);
                        } else if radio.is_none() && access == RadioAccess::Current(()) {
                            let route = peer.as_ref().and_then(|peer| peer.radio_route(edge.id));
                            radio = begin_tagged_radio(ctx, dispatcher, state, &input.capture, &input.epochs, route, edge).await;
                        } else if held_radio.is_none() {
                            held_radio = Some(HeldRadio {
                                press: edge,
                                released: None,
                                packets: VecDeque::new(),
                            });
                        }
                    } else if radio.is_none() {
                        local = Some((edge.id, edge.slot));
                        state.partial_epoch = Some((input.epochs.clone(), edge.id));
                        dispatch_event(ctx, dispatcher, PttEvent::Pressed(edge.slot), state, None).await;
                        state.partial_epoch = None;
                    }
                }
                #[cfg(test)]
                if let Some(controls) = &input.controls {
                    let _ = controls.observed.send(edge_observed);
                }
            }
            event = async { events.lock().await.recv().await } => {
                let Some(event) = event else { break; };
                if local_capture_allowed && radio.is_none() {
                    dispatch_event(ctx, dispatcher, event, state, None).await;
                }
            }
            packet = async {
                if early_packets.front().and_then(Packet::epoch).is_some_and(|epoch| epoch <= last_input_edge) {
                    early_packets.pop_front()
                } else {
                    input.packets.recv().await
                }
            }, if packets_ready => {
                let Some(packet) = packet else { break; };
                let future_epoch = packet.epoch().filter(|epoch| {
                    *epoch > last_input_edge
                        && *epoch <= input.epochs.latest.load(std::sync::atomic::Ordering::Acquire)
                        && !input.epochs.faulted(*epoch)
                });
                #[cfg(test)]
                let finished_epoch = match &packet {
                    Packet::Finished { epoch, .. } if future_epoch.is_none() => Some(*epoch),
                    _ => None,
                };
                if let Packet::Format { producer, rate, channels } = packet {
                    format = (rate != 0 && channels != 0).then_some((producer, rate, channels));
                } else if let Some(epoch) = future_epoch {
                    if early_packets.len() == 128 {
                        input.epochs.publish_retirement(epoch);
                    } else {
                        early_packets.push_back(packet);
                    }
                } else if let Some(capture) = idle_capture.as_mut().filter(|capture| packet.epoch() == Some(capture.tagged.epoch)) {
                    if !capture.consume(packet, format) {
                        input.epochs.publish_retirement(capture.tagged.epoch);
                    }
                } else if let Some(active) = radio.as_mut().filter(|radio| packet.epoch() == Some(radio.capture.tagged.epoch)) {
                    active.consume(packet, format, &input.capture, &input.epochs, ctx.speech_handle.is_session_active());
                } else if let Some(held) = held_radio.as_mut().filter(|held| packet.epoch() == Some(held.press.id)) {
                    if held.packets.len() == 128 {
                        input.epochs.publish_retirement(held.press.id);
                    } else {
                        held.packets.push_back(packet);
                    }
                } else if let Some(pending) = deferred.as_mut().filter(|pending| packet.epoch() == Some(pending.press.id)) {
                    if pending.packets.len() == 128 {
                        let id = pending.press.id;
                        input.epochs.publish_retirement(id);
                    } else {
                        pending.packets.push_back(packet);
                    }
                } else if let Some(peer) = &mut peer {
                    peer.packet(packet, format, &input.epochs);
                }
                #[cfg(test)]
                if let (Some(epoch), Some(controls)) = (finished_epoch, &input.controls) {
                    let _ = controls.observed.send(json!({"test_finished_epoch":epoch}));
                }
            }
            request = async {
                match &mut input.fallback {
                    Some(requests) => requests.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Some(request) = request {
                    associate_fallback(radio.as_mut(), request, #[cfg(test)] input.controls.as_deref());
                } else {
                    input.fallback = None;
                }
            }
            result = async { radio_release.as_mut().expect("radio release").await }, if radio_release.is_some() => {
                radio_release = None;
                let mut released = radio.take().expect("releasing radio capture");
                let timed_out = speech_terminal.borrow().as_ref().is_some_and(|terminal| {
                    terminal.session_id == released.session &&
                        terminal.terminal_cause == SessionTerminalCause::Timeout
                });
                if timed_out {
                    if let Some(session) = &state.active_session {
                        let _ = try_mark_timeout(&session.terminal_state);
                    }
                }
                if let Some(requests) = &mut input.fallback {
                    while let Ok(request) = requests.try_recv() {
                        associate_fallback(Some(&mut released), request, #[cfg(test)] input.controls.as_deref());
                    }
                }
                let fallback = !timed_out && matches!(result, RecognitionResult::Fallback)
                    && released.fallback_class.is_some();
                state.tagged_release = Some((result, fallback));
                dispatch_event(ctx, dispatcher, PttEvent::Released(released.slot), state, None).await;
                if fallback && ctx.ptt_handler.latest_direct_epoch() == released.capture.tagged.epoch {
                    let offered = match (released.route, released.fallback_class, peer.as_mut()) {
                        (Some((generation, operation)), Some(class), Some(peer)) => {
                            let press = Press {
                                control: released.control,
                                edge: released.capture.tagged.epoch,
                                generation,
                                operation,
                                context: json!({
                                    "recipient_class":class.to_string(),
                                    "ptt_channel":released.channel,
                                    "radio_index":released.committed.radio().radio_index,
                                }),
                            };
                            peer.offer_fallback(&input.epochs, press, &released.capture.pcm, released.committed)
                        }
                        _ => false,
                    };
                    let key = peer.as_ref().and_then(|peer| peer.delivery.as_ref()).filter(|_| offered).map(|a| a.key);
                    delivery::present(ctx, if offered { Notice::Processing } else { Notice::Failed }, key);
                }
            }
            (epoch, generation, assessment) = async {
                start_recognition.as_mut().expect("pending local recognition").await
            }, if start_recognition.is_some() => {
                start_recognition = None;
                let discarded = std::mem::take(&mut discard_start_result);
                let matched = assessment.accepted();
                #[cfg(windows)]
                let mut decision = if discarded { "discarded" } else if !matched { "recognition_rejected" } else { "stale_attachment_or_epoch" };
                if matched && !discarded {
                    if let Some(peer) = peer.as_mut().filter(|peer| {
                        peer.attachment.generation() == generation && peer.accepts_idle_epoch(epoch)
                    }) {
                        let prompt_sets = peer.socket.protected().is_some_and(|socket| socket.has_voice_handoff());
                        let prompts = if matches!(peer.mode.as_str(), "general" | "dcs") && (prompt_sets || peer.mode == "dcs") {
                            input.configuration.conversation_prompts(None)
                                .map(|prompts| if prompt_sets {
                                    Some(json!({"general":{}, "dcs":prompts.dcs}))
                                } else {
                                    prompts.snapshot(&peer.mode)
                                })
                        } else {
                            Ok(None)
                        };
                        let mut prompt_load_failed = false;
                        #[cfg(windows)]
                        { decision = "stale_or_retired_epoch"; }
                        ctx.ptt_handler.publish_local_start(epoch, || {
                            if prompts.is_ok() {
                                if let Some(socket) = peer.socket.protected() {
                                    socket.queue_supervised_activity(&mut peer.attachment);
                                }
                            }
                            let queued = match prompts {
                                Ok(Some(sets)) if prompt_sets => peer.attachment.start_with_prompt_sets(sets),
                                Ok(prompts) => peer.attachment.start_with_prompts(prompts),
                                Err(_) => {
                                    prompt_load_failed = true;
                                    false
                                }
                            };
                            #[cfg(windows)]
                            { decision = if prompt_load_failed { "settings_unavailable" } else if queued { "queued" } else { "attachment_rejected" }; }
                            #[cfg(not(windows))]
                            let _ = queued;
                        });
                        if prompt_load_failed {
                            emit_press_error_feedback(
                                ctx.event_sink.as_ref(),
                                &ctx.overlay_tx,
                                &ctx.feedback_tx,
                                "Cannot start: saved conversation prompts could not be loaded",
                            );
                        }
                    }
                }
                #[cfg(windows)]
                if let Some(trace) = peer.as_mut().and_then(Peer::voice_trace) {
                    trace.local_start(assessment.has_result, assessment.exact, assessment.score_passed, decision);
                }
                #[cfg(test)]
                if let Some(controls) = &input.controls {
                    let _ = controls.observed.send(json!({
                        "test_local_start_epoch": epoch, "test_local_start_matched": matched,
                    }));
                }
            }
            step = async {
                let step = Peer::next(peer.as_mut()).await;
                #[cfg(test)]
                if let (Some(peer), Some(controls)) = (&peer, &input.controls) {
                    if matches!(step, SocketStep::Write(Ok(()))) && !*controls.allow_admission.borrow() {
                        if let Some(frame) = peer.attachment.outgoing_front().filter(|frame| frame["type"] == "utterance_start") {
                            let _ = controls.observed.send(json!({"test_admission_request":frame["request_id"]}));
                            return std::future::pending().await;
                        }
                    }
                    if matches!(step, SocketStep::Write(Ok(()))) && !*controls.allow_media.borrow() {
                        if let Some(frame) = peer.attachment.outgoing_front().filter(|frame| {
                            frame["type"] == "playback"
                        }) {
                            let _ = controls.observed.send(json!({"test_playback_waiting":frame["output_id"]}));
                            return std::future::pending().await;
                        }
                        if let Some(frame) = peer.attachment.outgoing_front().filter(|frame| matches!(
                            frame["type"].as_str(), Some("input_audio" | "utterance_end")
                        )) {
                            let _ = controls.observed.send(json!({"test_media_waiting":frame["utterance_id"]}));
                            return std::future::pending().await;
                        }
                    }
                }
                step
            } => {
                if let Some(peer) = &mut peer {
                    #[cfg(test)]
                    let observed = match &step {
                        SocketStep::Read(Ok(message)) => Some(message.clone()),
                        _ => None,
                    };
                    peer.before_socket_step(ctx, &step);
                    if peer.closed { continue; }
                    match step {
                        SocketStep::Read(Ok(message))
                            if (!input.edges.is_empty() || deferred.as_ref().is_some_and(|pending| peer.matches_repress(pending)))
                                && peer.attachment.is_pending_grant(&message)
                                && validate_server(&message).is_ok() =>
                        {
                            peer.held_grant.get_or_insert(message);
                        }
                        _ => {
                            if let Err(error) = peer.apply_with_retry(&ctx.ptt_handler, &input.admission, step).await {
                                if error.kind() != io::ErrorKind::Interrupted || input.admission.publish(|| ()).is_some() {
                                    peer.close();
                                }
                            }
                        }
                    }
                    #[cfg(test)]
                    if let (Some(message), Some(controls)) = (observed, &input.controls) {
                        let _ = controls.observed.send(message);
                    }
                }
            }
            _ = tick.tick() => {
                if let Some(peer) = peer.as_mut().filter(|peer| !peer.closed) {
                    if let Err(error) = peer.refresh_device_clock().and_then(|()| peer.refresh_core_relay(&input.admission)) {
                        if error.kind() != io::ErrorKind::Interrupted || input.admission.publish(|| ()).is_some() {
                            peer.close();
                        }
                    }
                }
            }
        }
    }
}

async fn retire_local_radio(
    ctx: &PttEventLoopContext,
    state: &mut PttMutableState,
    input: &DirectDesktopInput,
    epoch: u64,
) -> bool {
    let session = state.active_session.take();
    if let Some(session) = &session {
        abort_all_session_tasks(session);
    }
    input.epochs.publish_retirement(epoch);
    let ptt_end_ms = super::utc_timestamp_epoch_ms();
    let _ = ctx.audio_capture.on_ptt_release();
    state.signal_local_capture_stop();
    ctx.active_tx_tx.send_replace(ActiveTx::None);

    let cutoff = input.capture.request_local_cutoff();

    let (finish_cutoff, quiescence) = oneshot::channel();
    let drain = async {
        let confirmed = tokio::time::timeout(Duration::from_secs(2), async {
            state.stop_local_capture().await;
            let Some(cutoff) = cutoff else {
                return false;
            };
            if cutoff.await.is_err() {
                return false;
            }
            #[cfg(test)]
            {
                let gate = input.controls.as_ref().and_then(|controls| {
                    controls.local_cancel.as_ref()?.cutoff_outcome.lock().take()
                });
                if let Some(gate) = gate {
                    return gate.await.unwrap_or(false);
                }
            }
            true
        })
        .await
        .unwrap_or(false);
        let _ = finish_cutoff.send(confirmed);
        confirmed
    };
    let Some(session) = session else {
        return drain.await;
    };
    let cancel = ctx
        .speech_handle
        .cancel_session(&session.session_state.session_id, quiescence);
    let (decision, confirmed) = tokio::join!(biased; cancel, drain);
    if decision == SessionCancellation::TimedOut {
        let _ = try_mark_timeout(&session.terminal_state);
    }
    let _ = mark_released(&session.terminal_state, false);
    emit_session_end(ctx, &session, ptt_end_ms, None);
    state.retire_session(session);
    confirmed && decision != SessionCancellation::NotCurrent
}

struct Deferred {
    operation: String,
    press: DirectEdge,
    release: Option<DirectEdge>,
    packets: VecDeque<Packet>,
}

struct Lease {
    operation: String,
    utterance: u32,
    epochs: Vec<u64>,
    last_press: Press,
    radio: Option<CommittedRadioContext>,
}

impl Lease {
    fn owns_frame(&self, frame: &Value) -> bool {
        frame["operation_id"] == self.operation && frame["utterance_id"] == self.utterance
    }
}

fn guarded_input(frame: &Value) -> bool {
    matches!(
        frame["type"].as_str(),
        Some("utterance_start" | "input_audio" | "utterance_end")
    )
}

struct PartialWrite {
    frame: Value,
    offset: usize,
}

struct Capture {
    press: Press,
    tagged: TaggedCapture,
}

struct TaggedCapture {
    epoch: u64,
    producer: u64,
    released: Option<tokio::time::Instant>,
    finished: bool,
    drain: Option<Pcm>,
}

impl TaggedCapture {
    fn new(epoch: u64, producer: u64) -> Self {
        Self {
            epoch,
            producer,
            released: None,
            finished: false,
            drain: None,
        }
    }

    fn ready(&self) -> bool {
        self.finished && self.released.is_some()
    }

    fn timed_out(&self) -> bool {
        !self.finished
            && self
                .released
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(1))
    }

    fn consume(
        &mut self,
        packet: Packet,
        format: Option<(u64, u32, u16)>,
        mut emit_pcm: impl FnMut(&[i16]) -> bool,
    ) -> bool {
        match packet {
            Packet::Boundary(_) if self.drain.is_none() && !self.finished => {
                self.drain = format
                    .filter(|(producer, _, _)| *producer == self.producer)
                    .and_then(|(_, rate, channels)| {
                        TaggedAudioResampler::new(rate, channels).map(|resampler| Pcm {
                            sequence: 0,
                            resampler,
                        })
                    });
                self.drain.is_some()
            }
            Packet::Samples {
                sequence,
                count,
                samples,
                ..
            } if !self.finished => self.drain.as_mut().is_some_and(|pcm| {
                if sequence != pcm.sequence || count == 0 || count > samples.len() {
                    return false;
                }
                pcm.sequence += 1;
                pcm.resampler
                    .push(&samples[..count])
                    .is_some_and(|converted| emit_pcm(&converted))
            }),
            Packet::Finished { packets, .. } if !self.finished => {
                self.finished = self.drain.take().is_some_and(|pcm| {
                    if pcm.sequence != packets {
                        return false;
                    }
                    pcm.resampler.finish().is_some_and(|tail| emit_pcm(&tail))
                });
                self.finished
            }
            _ => false,
        }
    }
}

struct LocalCapture {
    tagged: TaggedCapture,
    pcm: Vec<i16>,
    #[cfg(windows)]
    trace_frames: Option<usize>,
}

impl LocalCapture {
    fn consume(&mut self, packet: Packet, format: Option<(u64, u32, u16)>) -> bool {
        let pcm = &mut self.pcm;
        #[cfg(windows)]
        let count_frame = self.trace_frames.is_some() && matches!(&packet, Packet::Samples { .. });
        let accepted = self.tagged.consume(packet, format, |samples| {
            if pcm.len().saturating_add(samples.len()) > MAX_UTTERANCE_SAMPLES {
                return false;
            }
            pcm.extend_from_slice(samples);
            true
        });
        #[cfg(windows)]
        if let Some(frames) = self
            .trace_frames
            .as_mut()
            .filter(|_| accepted && count_frame)
        {
            *frames += 1;
        }
        accepted
    }
}

struct RadioCapture {
    capture: LocalCapture,
    resampler_16k: ResamplerState,
    recognition_offset_24k: usize,
    session: String,
    route: Option<(u64, String)>,
    slot: PttTxSlot,
    control: String,
    channel: crate::ptt::channel::PttChannelContext,
    fallback_class: Option<RecipientClass>,
    release_requested: bool,
    committed: CommittedRadioContext,
}

impl RadioCapture {
    fn consume(
        &mut self,
        packet: Packet,
        format: Option<(u64, u32, u16)>,
        sink: &AudioCapture,
        epochs: &Epochs,
        speech_active: bool,
    ) {
        let epoch = self.capture.tagged.epoch;
        if epochs.faulted(epoch) || self.release_requested {
            return;
        }
        if !self.capture.consume(packet, format) {
            epochs.publish_retirement(epoch);
            return;
        }
        let pcm = &self.capture.pcm;
        if !speech_active {
            self.recognition_offset_24k = pcm.len();
            self.resampler_16k.reset();
            return;
        }
        let waiting = &pcm[self.recognition_offset_24k..];
        // The 3:2 converter retains filter history but starts at phase zero
        // on every call. Hold an incomplete group for the next batch or Finish.
        let ready = if self.capture.tagged.finished {
            waiting.len()
        } else {
            waiting.len() / 3 * 3
        };
        if ready == 0 {
            return;
        }
        let converted = resample_24k_to_16k_stateful(&mut self.resampler_16k, &waiting[..ready]);
        if sink.offer_tagged_local_audio(&converted) {
            self.recognition_offset_24k += ready;
        } else {
            epochs.publish_retirement(epoch);
        }
    }
}

struct HeldRadio {
    press: DirectEdge,
    released: Option<tokio::time::Instant>,
    packets: VecDeque<Packet>,
}

fn radio_access(edge: &DirectEdge) -> RadioAccess {
    edge.radio
        .as_ref()
        .and_then(|radio| radio.committed.as_ref())
        .map_or(RadioAccess::Withdrawn, CommittedRadioContext::access)
}

async fn begin_tagged_radio(
    ctx: &PttEventLoopContext,
    dispatcher: &PttDispatcher,
    state: &mut PttMutableState,
    capture: &AudioCapture,
    epochs: &Arc<Epochs>,
    route: Option<(u64, String)>,
    mut edge: DirectEdge,
) -> Option<RadioCapture> {
    if epochs.faulted(edge.id) {
        return None;
    }
    let radio = edge.radio.take()?;
    let committed = radio.committed.clone()?;
    let channel = radio.bridge_context.clone();
    state.tagged_radio = Some(radio);
    state.partial_epoch = Some((epochs.clone(), edge.id));
    dispatch_event(ctx, dispatcher, PttEvent::Pressed(edge.slot), state, None).await;
    state.partial_epoch = None;
    let Some(session) = &state.active_session else {
        state.tagged_radio = None;
        epochs.publish_retirement(edge.id);
        ctx.active_tx_tx.send_replace(ActiveTx::None);
        return None;
    };
    let producer = epochs.current_producer().unwrap_or_else(|| {
        epochs.publish_retirement(edge.id);
        0
    });
    capture.adopt_voice_capture(producer);
    Some(RadioCapture {
        capture: LocalCapture {
            tagged: TaggedCapture::new(edge.id, producer),
            pcm: Vec::new(),
            #[cfg(windows)]
            trace_frames: None,
        },
        resampler_16k: ResamplerState::new(),
        recognition_offset_24k: 0,
        session: session.session_state.session_id.clone(),
        route,
        slot: edge.slot,
        control: edge.control(),
        channel,
        fallback_class: None,
        release_requested: false,
        committed,
    })
}

fn associate_fallback(
    radio: Option<&mut RadioCapture>,
    request: FallbackRequest,
    #[cfg(test)] controls: Option<&DirectTestControls>,
) {
    if let Some(radio) = radio.filter(|radio| {
        radio.session == request.context.session_id
            && radio.release_requested
            && radio.fallback_class.is_none()
    }) {
        radio.fallback_class = Some(request.context.recipient_class);
    } else {
        #[cfg(test)]
        if let Some(controls) = controls {
            let _ = controls
                .observed
                .send(json!({"test_fallback_discarded":true}));
        }
    }
}

type PendingStartRecognition = Pin<Box<dyn Future<Output = (u64, u64, StartAssessment)> + Send>>;
type PendingRadioRelease = Pin<Box<dyn Future<Output = RecognitionResult> + Send>>;
struct Pcm {
    sequence: u64,
    resampler: TaggedAudioResampler,
}

struct Peer {
    socket: PeerSocket,
    instance: Option<String>,
    attachment: Attachment,
    mode: String,
    delivery: Option<Attempt>,
    last_output_id: u64,
    lease: Option<Lease>,
    capture: Option<Capture>,
    voice_media: Option<VoiceMediaPreparation>,
    partial: Option<PartialWrite>,
    protected_write: Option<(Value, ProtectedRioFrame)>,
    #[cfg(test)]
    test_write_limit: Option<usize>,
    closed: bool,
    sink: Arc<dyn AudioPlaybackSink>,
    operation_floor: u64,
    held_grant: Option<Value>,
    pending_media_withdrawal: Option<u32>,
    first_status_operation: Option<Option<String>>,
    unsettled_end: Option<String>,
}

struct VoiceMediaPreparation {
    capture: Arc<AudioCapture>,
    epochs: Arc<Epochs>,
    producer: u64,
    output_route: u64,
    capture_preparation: Option<VoiceCapturePreparation>,
    mixer: Arc<MixerHandle>,
}

impl VoiceMediaPreparation {
    fn prepare(
        capture: Arc<AudioCapture>,
        epochs: Arc<Epochs>,
        sink: &dyn AudioPlaybackSink,
        mixer: Option<Arc<MixerHandle>>,
    ) -> io::Result<Self> {
        let mixer =
            mixer.ok_or_else(|| io::Error::other("Local voice playback permit is unavailable"))?;
        let output_route = sink
            .route()
            .filter(|route| route.healthy)
            .ok_or_else(|| io::Error::other("Local voice playback is unavailable"))?
            .id;
        // Prepare the selected Integration stream. No PTT lease or PCM
        // forwarding is enabled by opening the stream.
        let (producer, capture_preparation) =
            capture.prepare_voice_capture().map_err(io::Error::other)?;
        let prepared = Self {
            capture,
            epochs,
            producer,
            output_route,
            capture_preparation,
            mixer,
        };
        if !prepared.is_ready(sink) {
            return Err(io::Error::other(
                "Local voice devices changed during preparation",
            ));
        }
        Ok(prepared)
    }

    fn is_ready(&self, sink: &dyn AudioPlaybackSink) -> bool {
        self.capture.allows_capture()
            && self.capture.is_running()
            && !self.capture.has_error()
            && !self.capture.is_active()
            && self.epochs.current_producer() == Some(self.producer)
            && sink
                .route()
                .is_some_and(|route| route.healthy && route.id == self.output_route)
    }

    fn commit(self) {
        if let Some(capture) = self.capture_preparation {
            capture.commit();
        }
    }

    fn publish(
        &self,
        admission: &DesktopAdmission,
        step: impl FnOnce() -> Option<io::Result<FrameStep>>,
    ) -> Option<io::Result<FrameStep>> {
        self.mixer
            .with_voice_route(self.output_route, |healthy| {
                admission
                    .publish(|| {
                        self.epochs
                            .with_producer_permit(self.producer, || {
                                if self.capture.has_error()
                                    || self.capture.is_active()
                                    || !healthy()
                                {
                                    return None;
                                }
                                step()
                            })
                            .flatten()
                    })
                    .flatten()
            })
            .flatten()
    }
}

type DialPeer = Pin<Box<dyn Future<Output = PeerDial> + Send>>;

enum DialTarget {
    Protected(
        ProtectedRioConnector,
        Arc<DesktopAdmission>,
        Option<CoreRelaySource>,
    ),
    Owned(
        Arc<crate::supervisor::ProcessManager>,
        Arc<DesktopAdmission>,
        Option<CoreRelaySource>,
    ),
    Managed(ManagedRioConnector),
    Loopback(SocketAddr),
}

struct PeerDial {
    peer: Option<Peer>,
    diagnostic: Option<String>,
    protected_auth_failed: bool,
    #[cfg(test)]
    endpoint: Option<SocketAddr>,
    #[cfg(test)]
    failure: Option<Value>,
}

#[cfg(test)]
#[derive(Clone, Copy)]
enum HandshakeStage {
    TcpConnect,
    HelloWrite,
    HelloResponse,
    MediaReadyWrite,
    MediaReadyResponse,
}

#[cfg(test)]
impl HandshakeStage {
    fn name(self) -> &'static str {
        match self {
            Self::TcpConnect => "tcp_connect",
            Self::HelloWrite => "hello_write",
            Self::HelloResponse => "hello_response",
            Self::MediaReadyWrite => "media_ready_write",
            Self::MediaReadyResponse => "media_ready_response",
        }
    }
}

fn dial_peer(target: DialTarget, sink: Arc<dyn AudioPlaybackSink>, generation: u64) -> DialPeer {
    Box::pin(async move {
        let protected = matches!(&target, DialTarget::Protected(..));
        let managed = matches!(&target, DialTarget::Owned(..) | DialTarget::Managed(_));
        let deadline = match target {
            DialTarget::Owned(..) | DialTarget::Managed(_) | DialTarget::Protected(..) => {
                Duration::from_secs(6)
            }
            DialTarget::Loopback(_) => Duration::from_secs(1),
        };
        #[cfg(test)]
        let endpoint = match &target {
            DialTarget::Loopback(endpoint) => Some(*endpoint),
            DialTarget::Owned(..) | DialTarget::Managed(_) | DialTarget::Protected(..) => None,
        };
        #[cfg(test)]
        let mut stage = HandshakeStage::TcpConnect;
        let open = Peer::open(
            target,
            sink,
            generation,
            #[cfg(test)]
            &mut stage,
        );
        let result = if protected {
            // The Desktop connector owns the bounded credential exchange. Keep
            // its terminal result before starting the separate v3 deadline.
            Ok(open.await)
        } else {
            tokio::time::timeout(deadline, open).await
        };
        let protected_auth_failed = protected
            && matches!(&result, Ok(Err(error)) if error
                .get_ref()
                .and_then(|source| source.downcast_ref::<ProtectedRioConnectError>())
                .is_some_and(|source| !matches!(source, ProtectedRioConnectError::Transport(_))));
        let diagnostic = if managed || protected {
            match &result {
                Ok(Err(error)) if error.kind() != io::ErrorKind::NotFound => {
                    Some(error.to_string())
                }
                Err(_) => Some("connection or handshake timed out".into()),
                _ => None,
            }
        } else {
            None
        };
        #[cfg(test)]
        let failure = match &result {
            Ok(Ok(_)) => None,
            Ok(Err(error)) => Some(
                json!({"endpoint": endpoint.map(|endpoint| endpoint.to_string()), "stage": stage.name(),
                "error": {"kind": format!("{:?}", error.kind()), "message": error.to_string(), "os_error": error.raw_os_error()}}),
            ),
            Err(error) => Some(
                json!({"endpoint": endpoint.map(|endpoint| endpoint.to_string()), "stage": stage.name(),
                "deadline_ms": deadline.as_millis(), "error": {"kind": "deadline", "message": error.to_string()}}),
            ),
        };
        PeerDial {
            peer: result.ok().and_then(Result::ok),
            diagnostic,
            protected_auth_failed,
            #[cfg(test)]
            endpoint,
            #[cfg(test)]
            failure,
        }
    })
}

/// Drives the production protected dial using a mixer that opens no device.
#[cfg(all(windows, feature = "desktop-lifecycle-test"))]
pub async fn protected_rio_dial_fixture(connect: ProtectedRioConnector) -> Result<(), String> {
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let sink = Arc::new(crate::audio::MixerHandle::new(writer));
    let result = dial_peer(
        DialTarget::Protected(connect, Arc::new(DesktopAdmission::default()), None),
        sink,
        1,
    )
    .await;
    if result.peer.is_some() {
        Ok(())
    } else {
        Err(result
            .diagnostic
            .unwrap_or_else(|| "protected Rio dial failed".to_owned()))
    }
}

/// Exercise the Integration protected connection with a synthetic microphone.
#[cfg(all(windows, feature = "desktop-lifecycle-test"))]
pub async fn integration_general_fixture(
    connect: ProtectedRioConnector,
    control: ConversationRestart,
    mut microphone: mpsc::Receiver<(bool, oneshot::Sender<()>)>,
) -> Result<(), String> {
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let result = dial_peer(
        DialTarget::Protected(connect, Arc::new(DesktopAdmission::default()), None),
        Arc::new(crate::audio::MixerHandle::new(writer)),
        1,
    )
    .await;
    let mut peer = result.peer.ok_or_else(|| {
        result
            .diagnostic
            .unwrap_or_else(|| "Integration dial failed".into())
    })?;
    peer.socket
        .protected()
        .ok_or("unprotected")?
        .enable_restart(control.clone());
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    let mut held = None;
    let mut granted: Option<oneshot::Sender<()>> = None;
    loop {
        tokio::select! {
            _ = tick.tick() => peer.refresh_device_clock().map_err(|e| e.to_string())?,
            Some(request) = control.receive() => {
                let socket = peer.socket.protected().unwrap();
                if request.select_voice {
                    socket.select_voice(request, |id, revision| {
                        peer.attachment.queue_voice_selection(id, revision)
                            .ok_or_else(|| io::Error::other("selection"))
                    });
                } else {
                    socket.restart(request, |id| peer.attachment.queue_conversation_restart(id));
                }
            }
            input = microphone.recv() => {
                let Some((down, ack)) = input else { return Ok(()) };
                if down {
                    let press = Press {
                        control: "test".into(),
                        edge: 1,
                        generation: peer.attachment.generation(),
                        operation: peer.attachment.operation().ok_or("no voice grant")?.into(),
                        context: json!({"ptt_channel":{
                            "channel":"TX4", "radio_name":null, "frequency_mhz":null,
                            "recipient":null, "recipient_type":"SystemAgent", "recipient_category":null
                        }}),
                    };
                    if !peer.attachment.press(press.clone()) {
                        return Err("press rejected".into());
                    }
                    granted = Some(ack);
                    held = Some(press);
                } else {
                    let press = held.take().ok_or("not pressed")?;
                    peer.attachment.capture(&press, &[1;480]);
                    peer.attachment.release(&press);
                    let _ = ack.send(());
                }
            }
            message = peer.socket.read() => {
                let message = message.map_err(|e| e.to_string())?;
                if peer.accept_device_capability(&message).map_err(|e| e.to_string())? {
                    continue;
                }
                let socket = peer.socket.protected().unwrap();
                if socket.confirm_voice_admission(&message, true).is_some() {
                    continue;
                }
                if socket.accept_shared(&message).map_err(|e| e.to_string())? {
                    if let Some(request) = socket.take_selected_voice() {
                        let id = peer.attachment.queue_voice_readiness(true).ok_or("request limit")?;
                        socket.expect_voice_admission(id, request);
                    }
                } else if !peer.socket.observes_only() {
                    let admitted = peer.attachment.is_pending_grant(&message);
                    peer.attachment.receive(peer.sink.as_ref(), peer.attachment.generation(), &message)?;
                    if admitted {
                        if let Some(ack) = granted.take() {
                            let _ = ack.send(());
                        }
                    }
                }
            }
        }
        peer.flush_parked_control_with_deadline()
            .await
            .map_err(|e| e.to_string())?;
    }
}

/// Exercise the paired dial, PTT writer and inbound result without hardware.
/// Keep the peer connected until the caller has handed voice to another client.
#[cfg(all(windows, feature = "desktop-lifecycle-test"))]
pub async fn protected_feedback_fixture(
    connect: ProtectedRioConnector,
    samples: &[i16],
    drop_receipt: bool,
) -> io::Result<(impl Drop, Value)> {
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let sink = Arc::new(crate::audio::MixerHandle::new(writer));
    let admission = Arc::new(DesktopAdmission::default());
    let dial = dial_peer(
        DialTarget::Protected(connect, admission.clone(), None),
        sink,
        1,
    )
    .await;
    let mut peer = dial
        .peer
        .ok_or_else(|| io::Error::other(dial.diagnostic.unwrap_or_default()))?;
    let handler = PttHandler::new();
    let mut edges = handler
        .install_direct_admission(Arc::new(Epochs::default()), None)
        .unwrap();
    let button = crate::ptt::JoystickButton {
        device_uuid: Some("fixture-tx4".into()),
        device_name: "Feedback TX4".into(),
        button_code: 14,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(crate::ptt::PttBinding {
            button: button.clone(),
            display_name: button.device_name.clone(),
        }),
    );
    let mut started = false;
    let mut pressed = false;
    let mut heard_prompt = false;
    loop {
        while peer.attachment.outgoing_front().is_some() {
            peer.socket.writable().await?;
            peer.write_one(&handler, &admission)?;
        }
        let frame = peer.socket.read().await?;
        let event = &frame["event"];
        let transcript = frame["type"] == "conversation_event" && event["type"] == "transcript";
        if transcript && event["speaker"] == "pilot" && event["text"] == "Report the blank panel." {
            heard_prompt = true;
        }
        let receipt = transcript && event["speaker"] == "rio" && event["final"] == true;
        if receipt {
            assert!(heard_prompt);
            assert_eq!(event["text"], "Saved locally in Primary.");
            if drop_receipt {
                return Ok((peer, Value::Null));
            }
        }
        peer.apply_message(&handler, &frame)?;
        if frame["type"] == "output_done" {
            let (fact, _) = peer
                .attachment
                .drain_ticket()
                .expect("completed fixture audio");
            assert!(peer.attachment.complete_drain(
                peer.sink.as_ref(),
                &fact,
                frame["final_samples"].as_u64().unwrap(),
            ));
        }
        if receipt {
            return Ok((peer, frame));
        }
        if !started && frame["type"] == "status" {
            started = peer.attachment.start_with_prompts(None);
        }
        if pressed || frame["type"] != "status" {
            continue;
        }
        let Some(operation) = peer.attachment.operation().map(str::to_owned) else {
            continue;
        };
        handler.on_joystick_button_down(&button).unwrap();
        let edge = edges.recv().await.unwrap();
        let press = Press {
            control: edge.control(),
            edge: edge.id,
            generation: 1,
            operation,
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(peer.attachment.press(press.clone()));
        let (operation, utterance) = peer.attachment.pending_identity().unwrap();
        peer.lease = Some(Lease {
            operation,
            utterance,
            epochs: vec![edge.id],
            last_press: press.clone(),
            radio: None,
        });
        peer.attachment.capture(&press, samples);
        handler.on_joystick_button_up(&button);
        let release = edges.recv().await.unwrap();
        assert!(release.release && !release.forced);
        peer.attachment.release(&press);
        pressed = true;
    }
}

enum SocketStep {
    Read(io::Result<Value>),
    Write(io::Result<()>),
}

impl Peer {
    fn remember_first_status(&mut self, message: &Value) {
        if self.first_status_operation.is_none() && message["type"] == "status" {
            self.first_status_operation = Some(self.attachment.operation().map(str::to_owned));
        }
    }

    fn accepts_epoch(&self, epoch: u64) -> bool {
        !self.socket.observes_only()
            && self.attachment.operation().is_some()
            && epoch > self.operation_floor
    }

    fn radio_route(&self, epoch: u64) -> Option<(u64, String)> {
        if !self.accepts_epoch(epoch) {
            return None;
        }
        Some((
            self.attachment.generation(),
            self.attachment.operation()?.to_owned(),
        ))
    }

    fn accepts_idle_epoch(&self, epoch: u64) -> bool {
        !self.closed
            && !self.socket.observes_only()
            && self.attachment.accepts_start()
            && epoch > self.operation_floor
    }

    fn can_offer_fallback(&self) -> bool {
        !self.closed
            && !self.socket.observes_only()
            && self.delivery.is_none()
            && self.lease.is_none()
            && self.capture.is_none()
            && !self.attachment.has_output()
    }

    fn offer_fallback(
        &mut self,
        epochs: &Epochs,
        press: Press,
        pcm: &[i16],
        committed: CommittedRadioContext,
    ) -> bool {
        if pcm.is_empty()
            || pcm.len() > MAX_UTTERANCE_SAMPLES
            || !self.can_offer_fallback()
            || epochs.faulted(press.edge)
            || committed.access() == RadioAccess::Withdrawn
            || !self.attachment.press(press.clone())
        {
            return false;
        }
        if !self.attachment.pending_admission() {
            self.attachment.cancel(&press);
            return false;
        }
        let Some((operation, utterance)) = self.attachment.pending_identity() else {
            return false;
        };
        self.attachment.capture(&press, pcm);
        self.attachment.release(&press);
        self.delivery = Some(Attempt::new(
            operation.clone(),
            utterance,
            tokio::time::Instant::now(),
        ));
        self.lease = Some(Lease {
            operation,
            utterance,
            epochs: vec![press.edge],
            last_press: press,
            radio: Some(committed),
        });
        true
    }

    fn can_begin(&self) -> bool {
        !self.closed
            && self.capture.is_none()
            && match (&self.lease, self.attachment.pending_identity()) {
                (None, None) => true,
                (Some(_), Some(_)) => self.attachment.pending_admission(),
                _ => false,
            }
    }

    fn allows_press(&self, edge: &DirectEdge) -> bool {
        !self.attachment.pending_admission()
            || self
                .lease
                .as_ref()
                .is_some_and(|lease| lease.last_press.control == edge.control())
    }

    fn matches_repress(&self, pending: &Deferred) -> bool {
        self.attachment.pending_admission()
            && self.capture.as_ref().is_some_and(|capture| {
                capture.tagged.released.is_some()
                    && capture.press.operation == pending.operation
                    && capture.press.control == pending.press.control()
            })
    }

    async fn open(
        target: DialTarget,
        sink: Arc<dyn AudioPlaybackSink>,
        generation: u64,
        #[cfg(test)] stage: &mut HandshakeStage,
    ) -> io::Result<Self> {
        let (socket, instance, admission) = match target {
            DialTarget::Protected(connect, admission, core_relay) => {
                let authorize = || {
                    admission
                        .publish(|| ())
                        .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))
                };
                authorize()?;
                let mut result =
                    connect(ProtectedRioConnectAdmission::new(admission.clone())).await;
                if let Err(retired) = authorize() {
                    if let Ok(stream) = &mut result {
                        stream.abort();
                    }
                    return Err(retired);
                }
                let stream = result.map_err(|error| {
                    let kind = match error {
                        ProtectedRioConnectError::Transport(_) => io::ErrorKind::Other,
                        _ => io::ErrorKind::PermissionDenied,
                    };
                    io::Error::new(kind, error)
                })?;
                let mut socket = PeerSocket::new_protected(stream);
                if let (Some(socket), Some(source)) = (socket.protected(), core_relay) {
                    socket.bind_local_core(source);
                }
                (socket, None, Some(admission))
            }

            DialTarget::Owned(manager, admission, source) => {
                let (stream, instance, retirement) = manager
                    .connect_integration_foreground_rio()
                    .await?
                    .into_parts();
                if retirement.uses_shared_relay() {
                    let source = source
                        .ok_or_else(|| io::Error::other("supervised Rio requires local Core"))?;
                    let mut socket = PeerSocket::new_supervised(stream, retirement)?;
                    socket
                        .protected()
                        .expect("supervised shared socket")
                        .bind_local_core(source);
                    (socket, Some(instance), Some(admission))
                } else {
                    (
                        PeerSocket::Tcp(Framed::from_owned_stream(stream, retirement)),
                        Some(instance),
                        None,
                    )
                }
            }
            DialTarget::Managed(connect) => {
                let (stream, instance) = connect().await?;
                (
                    PeerSocket::Tcp(Framed::from_stream(stream)),
                    Some(instance),
                    None,
                )
            }
            DialTarget::Loopback(endpoint) => (
                PeerSocket::Tcp(Framed::connect(endpoint).await?),
                None,
                None,
            ),
        };
        let protected = admission.is_some();
        let negotiate = Self::negotiate(
            socket,
            instance,
            admission,
            sink,
            generation,
            #[cfg(test)]
            stage,
        );
        if protected {
            tokio::time::timeout(Duration::from_secs(6), negotiate)
                .await
                .map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "protected Rio v3 handshake timed out",
                    )
                })?
        } else {
            negotiate.await
        }
    }

    async fn negotiate(
        mut socket: PeerSocket,
        instance: Option<String>,
        admission: Option<Arc<DesktopAdmission>>,
        sink: Arc<dyn AudioPlaybackSink>,
        generation: u64,
        #[cfg(test)] stage: &mut HandshakeStage,
    ) -> io::Result<Self> {
        #[cfg(test)]
        {
            *stage = HandshakeStage::HelloWrite;
        }
        let shared = socket.protected().is_some_and(|socket| socket.shared());
        let mut hello = json!({"type":"hello","request_id":1,"version":3});
        if shared {
            let mut features = vec![device_capabilities::FEATURE];
            let standalone = socket.retirement().is_none();
            if standalone {
                features.push(voice_handoff::FEATURE);
                features.push(kiki_desktop_contracts::general_settings::FEATURE);
            }
            if let Some(protected) = socket.protected() {
                protected.offer_feedback(standalone, &mut features);
            }
            features.push(kiki_desktop_contracts::activity::FEATURE);
            if standalone {
                features.push(device_capabilities::SAVED_PROGRAMS);
            }
            if socket
                .protected()
                .is_some_and(|socket| socket.offers_core_relay())
            {
                features.extend([
                    verified_core_relay::FEATURE,
                    kiki_desktop_contracts::activity::MODULE_FEATURE,
                    verified_core_relay::ACTIVITY_FEATURE,
                    verified_core_relay::NOTICE_FEATURE,
                    verified_core_relay::RECORDS_FEATURE,
                    verified_core_relay::WORLD_FEATURE,
                    verified_core_relay::TIMER_FEATURE,
                ]);
            }
            hello["optional_features"] = json!(features);
        }
        socket.send_handshake(&hello, admission.as_deref()).await?;
        #[cfg(test)]
        {
            *stage = HandshakeStage::HelloResponse;
        }
        let mut reply = socket.read().await?;
        if let Some(protected) = socket.protected().filter(|socket| socket.shared()) {
            protected.negotiate_capabilities(&reply);
            protected.confirm_core_relay(&reply)?;
            strip_shared_hello_features(&mut reply)?;
        }
        validate_server(&reply).map_err(io::Error::other)?;
        if reply["type"] != "hello_reply"
            || reply["request_id"] != 1
            || reply["version"] != 3
            || reply["result"] != "ok"
        {
            return Err(io::Error::other("v3 handshake rejected"));
        }
        #[cfg(windows)]
        if let Some(trace) = socket.protected().and_then(ProtectedFramed::voice_trace) {
            trace.hello(reply["mode"] == "general", shared);
        }
        let mode = if shared && instance.is_some() {
            "dcs".into()
        } else {
            reply["mode"].as_str().unwrap_or_default().to_owned()
        };
        let mut peer = Self {
            socket,
            instance,
            attachment: Attachment::after_handshake(generation),
            mode,
            delivery: None,
            last_output_id: 0,
            lease: None,
            capture: None,
            voice_media: None,
            partial: None,
            protected_write: None,
            #[cfg(test)]
            test_write_limit: None,
            closed: false,
            sink,
            operation_floor: 0,
            held_grant: None,
            pending_media_withdrawal: None,
            first_status_operation: None,
            unsettled_end: None,
        };
        while peer
            .socket
            .protected()
            .is_some_and(|socket| socket.waiting_for_catchup())
        {
            let message = peer.socket.read().await?;
            peer.accept_handshake_status(&message)?;
        }
        #[cfg(test)]
        {
            *stage = HandshakeStage::MediaReadyWrite;
        }
        if !peer.socket.observes_only() {
            peer.socket
                .send_handshake(
                    &json!({"type":"media_ready","request_id":2,"ready":true}),
                    admission.as_deref(),
                )
                .await?;
            #[cfg(test)]
            {
                *stage = HandshakeStage::MediaReadyResponse;
            }
            loop {
                let message = peer.socket.read().await?;
                peer.accept_handshake_status(&message)?;
                if message["type"] == "reply" && message["request_id"] == 2 {
                    #[cfg(windows)]
                    if let Some(trace) = peer
                        .socket
                        .protected()
                        .and_then(ProtectedFramed::voice_trace)
                    {
                        trace.media_ack(&message, message["result"] == "ok");
                    }
                    if shared
                        && message["result"] == "not_ready"
                        && message["reason"] == "media_not_ready"
                    {
                        peer.socket
                            .protected()
                            .expect("shared protected socket")
                            .observe_only();
                        break;
                    }
                    if message["result"] != "ok" {
                        return Err(io::Error::other("v3 media readiness rejected"));
                    }
                    if shared {
                        peer.socket
                            .protected()
                            .expect("shared socket")
                            .media_admitted = true;
                        if let Some(launch) = peer.socket.retirement() {
                            launch.publish_dcs_voice_message(&message, None)?;
                        }
                    }
                    break;
                }
            }
        }
        if let Some(protected) = peer
            .socket
            .protected()
            .filter(|socket| socket.has_device_capabilities())
        {
            let request = peer
                .attachment
                .reserve_capability_request()
                .ok_or_else(|| io::Error::other("Rio request identifiers exhausted"))?;
            let publication = protected.publish_device_clock(request);
            peer.socket
                .send_handshake(&publication, admission.as_deref())
                .await?;
        }
        Ok(peer)
    }

    fn accept_handshake_status(&mut self, message: &Value) -> io::Result<()> {
        if self.accept_device_capability(message)? {
            return Ok(());
        }
        if let Some(socket) = self.socket.protected() {
            if socket.accept_shared(message)? {
                return Ok(());
            }
            if socket.shared() {
                // Rio sends observer status before admitting media. Recover
                // only from the fresh status sent after the successful reply.
                return validate_server(message)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
            }
        }
        self.receive_verified(message, |peer, message| {
            peer.attachment
                .receive(peer.sink.as_ref(), peer.attachment.generation(), message)
                .map_err(io::Error::other)?;
            peer.remember_first_status(message);
            #[cfg(windows)]
            peer.trace_received(message);
            Ok(())
        })
    }

    #[cfg(windows)]
    fn voice_trace(&mut self) -> Option<&mut voice_trace::VoiceTrace> {
        self.socket
            .protected()
            .and_then(ProtectedFramed::voice_trace)
    }

    #[cfg(windows)]
    fn trace_received(&mut self, message: &Value) {
        let operation = self.attachment.operation();
        if let Some(trace) = self
            .socket
            .protected()
            .and_then(ProtectedFramed::voice_trace)
        {
            trace.received(message, operation);
        }
    }

    fn receive_verified(
        &mut self,
        message: &Value,
        receive: impl FnOnce(&mut Self, &Value) -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(launch) = self.socket.retirement() else {
            return receive(self, message);
        };
        let update = self.attachment.voice_status_update(message);
        launch.while_active(|| receive(self, message))?;
        if let Some(update) = update {
            launch.publish_voice_state(update)?;
        }
        // A shared transcript reaches this point only after ordered-frame
        // validation. Publish after the receive guard has released its lock.
        let event = &message["event"];
        let voice_message = if !launch.uses_shared_relay() || message["type"] == "reply" {
            Some(message)
        } else if message["type"] == "conversation_event" && event["type"] == "transcript" {
            Some(event)
        } else {
            None
        };
        if let Some(voice_message) = voice_message {
            launch.publish_dcs_voice_message(voice_message, self.attachment.operation())?;
        }
        Ok(())
    }

    fn begin(
        &mut self,
        ctx: &PttEventLoopContext,
        epochs: &Epochs,
        edge: DirectEdge,
        #[cfg(target_os = "macos")] input: &DirectDesktopInput,
    ) {
        if self.closed
            || !self.accepts_epoch(edge.id)
            || epochs.faulted(edge.id)
            || !ctx.audio_capture.allows_capture()
            || !matches!(*ctx.session_owner.lock(), SessionOwner::Idle)
        {
            return;
        }
        let Some(operation) = self.attachment.operation().map(str::to_owned) else {
            return;
        };
        #[cfg(target_os = "macos")]
        if let Some(launch) = self.socket.retirement() {
            if input.with_owned_capture(&launch, edge.id, |producer| {
                self.bind_capture(edge, operation, producer)
            }) == Some(true)
            {
                self.attachment.interrupt_output(self.sink.as_ref());
                crate::live_feedback::input(&ctx.audio_mixer, &ctx.sfx_bank, true);
            }
            return;
        }
        if !ctx.audio_capture.is_running() && ctx.audio_capture.start(None).is_err() {
            return;
        }
        let Some(producer) = epochs.current_producer() else {
            return;
        };
        if epochs.faulted(edge.id) {
            return;
        }
        if self.bind_capture(edge, operation, producer) {
            self.attachment.interrupt_output(self.sink.as_ref());
            crate::live_feedback::input(&ctx.audio_mixer, &ctx.sfx_bank, true);
        }
    }

    fn bind_capture(&mut self, edge: DirectEdge, operation: String, producer: u64) -> bool {
        let press = Press {
            control: edge.control(),
            context: json!({"ptt_channel":super::context::create_stub_channel_context(edge.slot)}),
            edge: edge.id,
            generation: self.attachment.generation(),
            operation,
        };
        if self
            .lease
            .as_ref()
            .is_some_and(|lease| lease.epochs.len() >= 64)
            || !self.attachment.press(press.clone())
        {
            return false;
        }
        let Some((operation, utterance)) = self.attachment.pending_identity() else {
            return false;
        };
        let lease = self.lease.get_or_insert_with(|| Lease {
            operation: operation.clone(),
            utterance,
            epochs: Vec::new(),
            last_press: press.clone(),
            radio: None,
        });
        if lease.operation != operation || lease.utterance != utterance {
            *lease = Lease {
                operation,
                utterance,
                epochs: Vec::new(),
                last_press: press.clone(),
                radio: None,
            };
        }
        if lease.epochs.is_empty() {
            if let Some(connection) = self.socket.protected() {
                connection.pin_spatial_focus(&lease.operation, lease.utterance);
            }
        }
        lease.epochs.push(edge.id);
        lease.last_press = press.clone();
        self.capture = Some(Capture {
            press,
            tagged: TaggedCapture::new(edge.id, producer),
        });
        true
    }

    fn edge(&mut self, ctx: &PttEventLoopContext, edge: &DirectEdge) {
        if let Some(capture) = self
            .capture
            .as_mut()
            .filter(|c| c.press.edge == edge.id && c.tagged.released.is_none())
        {
            crate::live_feedback::input(&ctx.audio_mixer, &ctx.sfx_bank, false);
            capture.tagged.released = Some(tokio::time::Instant::now());
        }
        self.finish();
    }

    fn packet(&mut self, packet: Packet, format: Option<(u64, u32, u16)>, epochs: &Epochs) {
        let Some(capture) = self.capture.as_mut() else {
            return;
        };
        if packet.epoch() != Some(capture.press.edge) {
            return;
        }
        let ok = capture.tagged.consume(packet, format, |samples| {
            self.attachment.capture(&capture.press, samples);
            true
        });
        if !ok {
            epochs.publish_retirement(capture.press.edge);
        } else {
            self.finish();
        }
    }

    fn finish(&mut self) {
        if self.capture.as_ref().is_some_and(|c| c.tagged.ready()) {
            let capture = self.capture.take().expect("finished capture");
            self.attachment.release(&capture.press);
        }
    }

    fn reap(&mut self, epochs: &Epochs) -> io::Result<()> {
        if let Some(socket) = self.socket.protected() {
            socket.maintain_activity(&mut self.attachment)?;
        }
        if let Some(id) = self
            .socket
            .protected()
            .and_then(ProtectedFramed::take_cancelled_restart)
        {
            self.attachment.cancel_queued_restart(id);
        }
        if let Some(id) = self
            .socket
            .protected()
            .and_then(ProtectedFramed::take_cancelled_voice_selection)
        {
            self.voice_media = None;
            self.attachment.cancel_queued_voice_selection(id);
        }
        if let Some(id) = self
            .socket
            .protected()
            .and_then(ProtectedFramed::take_cancelled_voice_admission)
        {
            if self.discard_voice_readiness(id)? {
                self.withdraw_voice_readiness()?;
            }
        }
        self.retire_replaced_protected_write()?;
        if let Some(capture) = &self.capture {
            if capture.tagged.timed_out() {
                epochs.publish_retirement(capture.press.edge);
            }
        }
        if let Some(lease) = self.lease.as_ref().filter(|lease| {
            lease.epochs.iter().any(|id| epochs.faulted(*id))
                || lease
                    .radio
                    .as_ref()
                    .is_some_and(|radio| radio.access() == RadioAccess::Withdrawn)
        }) {
            if self.partial.as_ref().is_some_and(|partial| {
                guarded_input(&partial.frame) && lease.owns_frame(&partial.frame)
            }) {
                return Err(io::Error::other("retired partial v3 frame"));
            }
            self.retire();
        }
        Ok(())
    }

    fn discard_voice_readiness(&mut self, id: u32) -> io::Result<bool> {
        let queued = self.attachment.cancel_queued_voice_readiness(id);
        let retired = self.retire_replaced_protected_write();
        self.voice_media = None;
        retired?;
        Ok(!queued)
    }

    fn withdraw_voice_readiness(&mut self) -> io::Result<()> {
        // Rio may already have granted readiness. Withdraw it before any
        // following selection can write on this connection.
        self.pending_media_withdrawal = Some(
            self.attachment
                .queue_voice_readiness(false)
                .ok_or_else(|| io::Error::other("Rio request identifiers exhausted"))?,
        );
        Ok(())
    }

    fn retire(&mut self) {
        // The input lease does not own the observation ahead of its end.
        // Resume the same TLS frame only while it is still the queue front.
        let front = self.attachment.outgoing_front();
        let retired = self.protected_write.take_if(|(frame, _)| {
            Some(&*frame) != front
                || !matches!(
                    frame["type"].as_str(),
                    Some("world_delta" | "core_relay_observation_validity")
                )
        });
        let closed = retired.is_some_and(|(_, write)| {
            self.socket
                .protected()
                .expect("protected Rio socket")
                .retire(write)
        });
        if let Some(lease) = self.lease.take() {
            if let Some(socket) = self.socket.protected() {
                socket.retire_input();
            }
            self.capture = None;
            self.attachment.cancel(&lease.last_press);
            self.attachment
                .retire_queued(&lease.operation, lease.utterance);
        }
        if closed {
            self.close();
        }
    }

    async fn next(peer: Option<&mut Self>) -> SocketStep {
        let Some(peer) = peer else {
            return std::future::pending().await;
        };
        let waiting_for_radio = peer.attachment.outgoing_front().is_some_and(|frame| {
            guarded_input(frame)
                && peer
                    .lease
                    .as_ref()
                    .filter(|lease| lease.owns_frame(frame))
                    .and_then(|lease| lease.radio.as_ref())
                    .is_some_and(|radio| radio.access() == RadioAccess::Busy)
        });
        let frame_started = peer.partial.is_some()
            || peer
                .protected_write
                .as_ref()
                .is_some_and(|(_, frame)| frame.started());
        if waiting_for_radio && frame_started {
            // Keep the already submitted prefix intact. The runner tick or
            // a physical edge will give this owner another write opportunity.
            if let Some(mut launch) = peer.socket.retirement() {
                launch.retired().await;
                return SocketStep::Read(Err(io::ErrorKind::NotConnected.into()));
            }
            std::future::pending().await
        } else if frame_started {
            SocketStep::Write(peer.socket.writable().await)
        } else if waiting_for_radio || peer.attachment.outgoing_front().is_none() {
            SocketStep::Read(peer.socket.read().await)
        } else {
            match peer.socket.read_or_write_ready().await {
                Ok(Some(message)) => SocketStep::Read(Ok(message)),
                Ok(None) => SocketStep::Write(Ok(())),
                Err(error) => SocketStep::Read(Err(error)),
            }
        }
    }

    fn before_socket_step(&mut self, ctx: &PttEventLoopContext, step: &SocketStep) {
        // An already observed socket failure precedes any newly due wait cue.
        if matches!(step, SocketStep::Read(Ok(_)) | SocketStep::Write(Ok(()))) {
            self.present_delivery(ctx);
        }
    }

    async fn apply_with_retry(
        &mut self,
        handler: &PttHandler,
        admission: &DesktopAdmission,
        step: SocketStep,
    ) -> io::Result<()> {
        if let SocketStep::Read(Ok(message)) = &step {
            if VerifiedCoreRelay::is_server_frame(message) {
                return verified_core_relay::retry_relay_read(|expired| {
                    self.accept_core_relay_attempt(admission, message, expired)
                })
                .await;
            }
        }
        self.apply(handler, admission, step)
    }

    fn apply(
        &mut self,
        handler: &PttHandler,
        admission: &DesktopAdmission,
        step: SocketStep,
    ) -> io::Result<()> {
        match step {
            SocketStep::Read(message) => {
                let message = message?;
                if VerifiedCoreRelay::is_server_frame(&message) {
                    return self.accept_core_relay(admission, &message);
                }
                self.receive_verified(&message, |peer, message| {
                    peer.apply_message(handler, message)
                })
            }
            SocketStep::Write(ready) => {
                ready?;
                self.write_one(handler, admission)
            }
        }
    }

    fn refresh_device_clock(&mut self) -> io::Result<()> {
        let Some(socket) = self.socket.protected() else {
            return Ok(());
        };
        socket.dispatch_general(&mut self.attachment);
        if socket.needs_clock_publication() {
            let request = self
                .attachment
                .reserve_capability_request()
                .ok_or_else(|| io::Error::other("Rio request identifiers exhausted"))?;
            if !self
                .attachment
                .queue_device_frame(socket.publish_device_clock(request))
            {
                return Err(io::Error::other("Rio device publication queue is full"));
            }
        }
        Ok(())
    }

    fn refresh_core_relay(&mut self, admission: &DesktopAdmission) -> io::Result<()> {
        let Some(socket) = self
            .socket
            .protected()
            .filter(|socket| socket.offers_core_relay())
        else {
            return Ok(());
        };
        if !self.attachment.can_queue_core_relay() {
            return Ok(());
        }
        let observation_capacity = self.attachment.can_queue_core_observation();
        let frame = admission
            .publish(|| {
                socket.refresh_core_relay(observation_capacity, || {
                    self.attachment.reserve_capability_request()
                })
            })
            .ok_or(io::ErrorKind::Interrupted)??;
        self.queue_core_relay(frame)
    }

    async fn retire_runtime(&mut self) -> io::Result<()> {
        let unavailable = || io::Error::from(io::ErrorKind::NotConnected);
        let socket = self.socket.protected().ok_or_else(unavailable)?;
        let withdraw_readiness = socket.retire_runtime();
        let pending_media_withdrawal = self.pending_media_withdrawal.take().is_some();
        if self.closed
            || !socket.can_return_to_application()
            || self
                .protected_write
                .take()
                .is_some_and(|(_, frame)| socket.retire(frame))
        {
            return Err(unavailable());
        }

        self.capture = None;
        self.voice_media = None;
        self.lease = None;
        self.held_grant = None;
        self.first_status_operation = None;
        self.unsettled_end = None;
        self.attachment.retire_runtime_media(self.sink.as_ref());
        let mut media_receipt = if withdraw_readiness || pending_media_withdrawal {
            Some(
                self.attachment
                    .queue_voice_readiness(false)
                    .ok_or_else(unavailable)?,
            )
        } else {
            None
        };

        loop {
            // Report any already executed result before withdrawing its publication.
            self.flush_parked_control().await?;
            let socket = self.socket.protected().ok_or_else(unavailable)?;
            if let Some(frame) =
                socket.refresh_core_relay(false, || self.attachment.reserve_capability_request())?
            {
                socket.send_control(&frame, None).await?;
            }
            if media_receipt.is_none() && socket.core_retirement_complete() {
                return Ok(());
            }

            let message = self.socket.read().await?;
            self.apply_parked_control(&message).await?;
            if message["type"] == "reply"
                && media_receipt.is_some_and(|id| message["request_id"] == id)
            {
                if !matches!(message["result"].as_str(), Some("ok" | "not_ready")) {
                    return Err(unavailable());
                }
                media_receipt = None;
            }
        }
    }

    fn change_activity(&mut self, request: crate::protected_rio_transport::ActivityRequest) {
        if let Some(socket) = self.socket.protected() {
            socket.change_activity(request, &mut self.attachment);
        } else {
            let _ = request
                .result
                .send(Err(io::Error::other("Rio activity connection changed")));
        }
    }

    async fn wait_for_runtime(mut self, mut claim: oneshot::Receiver<oneshot::Sender<Peer>>) {
        let activity_control = self
            .socket
            .protected()
            .and_then(|socket| socket.activity_control());
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                biased;
                result = &mut claim => {
                    if let Ok(claimant) = result {
                        if self.socket.protected().is_some_and(|socket| socket.can_return_to_application()) {
                            let _ = claimant.send(self);
                        }
                    }
                    return;
                }
                activity = async {
                    match &activity_control {
                        Some(control) => control.receive_activity().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if let Some(request) = activity {
                        self.change_activity(request);
                        if self.flush_parked_control_with_deadline().await.is_err() { return; }
                    }
                }
                _ = tick.tick() => {
                    if self.refresh_device_clock().is_err() || self.flush_parked_control_with_deadline().await.is_err() { return; }
                }
                message = self.socket.read() => {
                    let result = match message {
                        Ok(message) => self.apply_parked_control(&message).await,
                        Err(error) => Err(error),
                    };
                    if result.is_err() || self.flush_parked_control_with_deadline().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    async fn apply_parked_control(&mut self, message: &Value) -> io::Result<()> {
        if VerifiedCoreRelay::is_server_frame(message) {
            let frame = verified_core_relay::retry_relay_read(|expired| {
                let socket = self.socket.protected().ok_or(io::ErrorKind::NotConnected)?;
                if expired {
                    socket.reject_expired_core_read(message)
                } else {
                    socket.receive_core_relay(message)
                }
            })
            .await?;
            self.queue_core_relay(frame)
        } else {
            self.accept_handshake_status(message)
        }
    }

    async fn flush_parked_control_with_deadline(&mut self) -> io::Result<()> {
        tokio::time::timeout(Duration::from_secs(2), self.flush_parked_control())
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    }

    async fn flush_parked_control(&mut self) -> io::Result<()> {
        let socket = self.socket.protected().ok_or(io::ErrorKind::NotConnected)?;
        socket.maintain_activity(&mut self.attachment)?;
        while let Some(message) = self.attachment.outgoing_front() {
            socket.send_control(message, None).await?;
            self.attachment.acknowledge_write();
        }
        Ok(())
    }

    fn resume_runtime(&mut self, input: &DirectDesktopInput, edge: u64) -> io::Result<()> {
        let socket = self.socket.protected().ok_or(io::ErrorKind::NotConnected)?;
        socket.resume_runtime(input.core_relay.as_ref())?;
        self.sink = input.sink.clone();
        self.operation_floor = edge;
        Ok(())
    }

    fn accept_core_relay(
        &mut self,
        admission: &DesktopAdmission,
        message: &Value,
    ) -> io::Result<()> {
        self.accept_core_relay_attempt(admission, message, false)
    }

    fn accept_core_relay_attempt(
        &mut self,
        admission: &DesktopAdmission,
        message: &Value,
        expired: bool,
    ) -> io::Result<()> {
        let launch = self.socket.retirement();
        let socket = self.socket.protected().ok_or(io::ErrorKind::InvalidData)?;
        let frame = if message["type"] == "core_relay_invoke" {
            admission
                .publish(|| {
                    let mut receive = || {
                        if expired {
                            socket.reject_expired_core_read(message)
                        } else {
                            socket.receive_core_relay(message)
                        }
                    };
                    match &launch {
                        Some(launch) => launch.while_active(receive),
                        None => receive(),
                    }
                })
                .ok_or(io::ErrorKind::Interrupted)??
        } else {
            socket.receive_core_relay(message)?
        };
        self.queue_core_relay(frame)
    }

    fn queue_core_relay(&mut self, frame: Option<Value>) -> io::Result<()> {
        if frame.is_some_and(|frame| !self.attachment.queue_core_relay(frame)) {
            return Err(io::Error::other("Rio Core relay queue is full"));
        }
        Ok(())
    }

    fn apply_message(&mut self, handler: &PttHandler, message: &Value) -> io::Result<()> {
        self.receive_message(handler, message)?;
        // Remote abort, demotion or restart can remove the end independently
        // of the local lease. Leave queued world frames intact, but let the
        // next input capture its own cut even if no relay tick intervenes.
        if let Some(socket) = self.socket.protected() {
            if !self.attachment.awaiting_completion() {
                socket.retire_input();
            }
        }
        Ok(())
    }

    fn receive_message(&mut self, handler: &PttHandler, message: &Value) -> io::Result<()> {
        if self.accept_device_capability(message)? {
            return Ok(());
        }
        let previously_observing = self.socket.observes_only();
        if let Some(socket) = self.socket.protected() {
            if message["type"] == "reply" {
                validate_server(message).map_err(io::Error::other)?;
                if self
                    .pending_media_withdrawal
                    .is_some_and(|id| message["request_id"] == id)
                {
                    if !matches!(message["result"].as_str(), Some("ok" | "not_ready")) {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    self.pending_media_withdrawal = None;
                }
                let ready = self
                    .voice_media
                    .as_ref()
                    .is_some_and(|media| media.is_ready(self.sink.as_ref()));
                if let Some(accepted) = socket.confirm_voice_admission(message, ready) {
                    let media = self.voice_media.take();
                    if accepted {
                        if let Some(media) = media {
                            media.commit();
                        }
                        self.operation_floor = handler.latest_direct_epoch();
                    } else if message["result"] == "ok" {
                        self.withdraw_voice_readiness()?;
                    }
                    return Ok(());
                }
            }
            if socket.accept_shared(message)? {
                if let Some(request) = socket.take_selected_voice() {
                    if !request.result.is_closed()
                        && self
                            .voice_media
                            .as_ref()
                            .is_some_and(|media| media.is_ready(self.sink.as_ref()))
                    {
                        let id = self
                            .attachment
                            .queue_voice_readiness(true)
                            .ok_or_else(|| io::Error::other("Rio request identifiers exhausted"))?;
                        socket.expect_voice_admission(id, request);
                    } else {
                        self.voice_media = None;
                        let _ = request.result.send(Err(io::Error::other(
                            "Local voice devices changed before admission",
                        )));
                    }
                } else if message["type"] == voice_handoff::REPLY
                    && !socket.has_pending_voice_selection()
                    && socket.voice_admission_id().is_none()
                {
                    self.voice_media = None;
                }
                if message["type"] == voice_handoff::STATE
                    && !previously_observing
                    && self.socket.observes_only()
                {
                    self.attachment.demote_shared_voice(self.sink.as_ref());
                    self.operation_floor = handler.latest_direct_epoch();
                    self.capture = None;
                    self.lease = None;
                    self.held_grant = None;
                    self.first_status_operation = None;
                }
                if message["type"] == "conversation_event"
                    && message["event"]["type"] == "restarted"
                {
                    let cancelled = self
                        .socket
                        .protected()
                        .and_then(ProtectedFramed::cancel_voice_selection_for_restart);
                    let submitted = match cancelled {
                        Some(id) => self.discard_voice_readiness(id)?,
                        None => false,
                    };
                    self.voice_media = None;
                    self.attachment
                        .shared_conversation_restarted(self.sink.as_ref());
                    if submitted {
                        self.withdraw_voice_readiness()?;
                    }
                    self.operation_floor = handler.latest_direct_epoch();
                    self.capture = None;
                    self.lease = None;
                    self.held_grant = None;
                }
                return Ok(());
            }
        }
        if self.socket.observes_only() {
            return validate_server(message).map_err(io::Error::other);
        }
        // A held grant may have crossed the deadline while waiting for
        // another input edge or the launch guard. Discard before reply()
        // can turn the buffered speech into outgoing frames.
        if self.attachment.is_pending_grant(message)
            && self
                .delivery
                .as_mut()
                .is_some_and(|a| a.expire_grant(tokio::time::Instant::now()))
        {
            if let Some(lease) = &self.lease {
                self.attachment.cancel(&lease.last_press);
            }
        }
        self.observe_first_audio(message);
        let previous = self.attachment.operation().map(str::to_owned);
        let pending_at_output_abort =
            message["type"] == "output_abort" && self.attachment.pending_identity().is_some();
        self.attachment
            .receive(self.sink.as_ref(), self.attachment.generation(), message)
            .map_err(io::Error::other)?;
        if let Some(attempt) = &mut self.delivery {
            attempt.received(message, false, tokio::time::Instant::now());
        }
        self.remember_first_status(message);
        #[cfg(windows)]
        self.trace_received(message);
        if previous.as_deref() != self.attachment.operation() {
            self.last_output_id = 0;
            // Presses already accepted by the physical handler remain
            // attached to the previous gate, even if still queued.
            self.operation_floor = handler.latest_direct_epoch();
            self.held_grant = None;
        }
        if (pending_at_output_abort && self.attachment.pending_identity().is_none())
            || self
                .lease
                .as_ref()
                .is_some_and(|lease| self.attachment.operation() != Some(lease.operation.as_str()))
        {
            self.capture = None;
            self.lease = None;
        }
        self.clear_settled_lease();
        Ok(())
    }

    fn accept_device_capability(&mut self, message: &Value) -> io::Result<bool> {
        if !message["type"]
            .as_str()
            .is_some_and(DeviceCapabilities::is_frame)
        {
            return Ok(false);
        }
        let socket = self.socket.protected().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Rio capabilities require a protected attachment",
            )
        })?;
        if let Some(result) = socket.receive_device_capability(message)? {
            if !self.attachment.queue_device_frame(result) {
                return Err(io::Error::other("Rio capability result queue is full"));
            }
        }
        Ok(true)
    }

    fn write_one(&mut self, handler: &PttHandler, admission: &DesktopAdmission) -> io::Result<()> {
        if self.socket.protected().is_some() {
            return self.write_protected(handler, admission);
        }
        let front = self.attachment.outgoing_front();
        let offset = match &self.partial {
            Some(partial) if front == Some(&partial.frame) => partial.offset,
            Some(_) => return Err(io::Error::other("partial v3 frame changed")),
            None => 0,
        };
        let Some(frame) = front else {
            return Ok(());
        };
        let lease = if guarded_input(frame) {
            Some(
                self.lease
                    .as_ref()
                    .filter(|lease| lease.owns_frame(frame))
                    .ok_or_else(|| io::Error::other("v3 frame lost its input lease"))?,
            )
        } else {
            None
        };
        let bytes = Framed::encode_line(frame)?;
        let remaining = &bytes[offset..];
        #[cfg(test)]
        let remaining = match self.test_write_limit {
            Some(limit) => &remaining[..limit.min(remaining.len())],
            None => remaining,
        };
        let write = || {
            if let Some(attempt) = self.delivery.as_ref().filter(|_| lease.is_some()) {
                attempt.check_send_deadline()?;
            }
            self.socket.try_write_tcp(remaining)
        };
        let result = publish_voice_write(handler, admission, lease, write)?;
        let offset = match result {
            Some(Ok(0)) => return Err(io::ErrorKind::WriteZero.into()),
            Some(Ok(written)) => offset + written,
            Some(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Some(Err(error)) => return Err(error),
            None if offset != 0 => return Err(io::Error::other("retired partial v3 frame")),
            None => {
                self.retire();
                return Ok(());
            }
        };
        if let Some(attempt) = &mut self.delivery {
            attempt.written(frame, offset == bytes.len(), tokio::time::Instant::now());
        }
        if offset == bytes.len() {
            self.attachment.acknowledge_write();
            self.partial = None;
            self.clear_settled_lease();
        } else if let Some(partial) = &mut self.partial {
            partial.offset = offset;
        } else {
            self.partial = Some(PartialWrite {
                frame: frame.clone(),
                offset,
            });
        }
        Ok(())
    }

    fn write_protected(
        &mut self,
        handler: &PttHandler,
        admission: &DesktopAdmission,
    ) -> io::Result<()> {
        self.retire_replaced_protected_write()?;
        let socket = self.socket.protected().expect("protected Rio socket");
        // Only an end with no plaintext accepted by TLS can move behind
        // a refresh acquired while the preceding Delta was being sent.
        if let Some(end) = self.attachment.outgoing_front().filter(|f| {
            Attachment::is_completion(f)
                && self
                    .protected_write
                    .as_ref()
                    .is_none_or(|(_, write)| !write.started())
        }) {
            let lease = self
                .lease
                .as_ref()
                .filter(|lease| lease.owns_frame(end))
                .ok_or_else(|| io::Error::other("v3 completion lost its input lease"))?;
            let prepared = !self.attachment.needs_completion(end);
            let commit = socket.prepare_input(prepared);
            let result = publish_voice_write(handler, admission, Some(lease), || {
                if let Some(attempt) = &self.delivery {
                    attempt.check_send_deadline()?;
                }
                commit()
            })?;
            match result {
                Some(Ok(frames)) => {
                    let more = !frames.is_empty() && socket.completion_tail();
                    if !frames.is_empty() {
                        // A WouldBlock before accepting plaintext left an
                        // unused encoder for the end, not for the new front.
                        self.protected_write = None;
                    }
                    self.attachment.prepare_completion(frames, more);
                }
                Some(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Some(Err(error)) => return Err(error),
                None => {
                    self.retire();
                    return Ok(());
                }
            }
        }
        let front = self.attachment.outgoing_front();
        let Some(frame) = front else { return Ok(()) };
        if frame["type"] == "activity_request" && !socket.activity_write_is_current(frame) {
            if let Some(id) = frame["request_id"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
            {
                self.attachment.cancel_queued_activity(id);
            }
            return self.retire_replaced_protected_write();
        }
        let selection = socket
            .voice_selection_id()
            .filter(|id| frame["type"] == voice_handoff::SELECT && frame["request_id"] == *id);
        let readiness = socket
            .voice_admission_id()
            .filter(|id| frame["type"] == "media_ready" && frame["request_id"] == *id);
        let lease = if guarded_input(frame) {
            let lease = self.lease.as_ref().filter(|lease| lease.owns_frame(frame));
            if lease.is_none() {
                if let Some((_, write)) = self.protected_write.take() {
                    socket.retire(write);
                }
                return Err(io::Error::other("v3 frame lost its input lease"));
            }
            lease
        } else {
            None
        };
        if self.protected_write.is_none() {
            self.protected_write = Some((
                frame.clone(),
                ProtectedRioFrame::new(Framed::encode_line(frame)?),
            ));
        }
        let (_, write) = self.protected_write.as_mut().expect("protected Rio write");
        let before = write.submitted_bytes();
        let guarded_voice = selection.is_some() || readiness.is_some();
        let step = if guarded_voice {
            // The route, desktop admission and producer guards are acquired
            // in that order for each individual TLS step.
            self.voice_media.as_ref().and_then(|media| {
                media.publish(admission, || {
                    let current = (selection.is_none() || socket.voice_selection_is_current(frame))
                        && (readiness.is_none() || socket.can_publish_voice_admission());
                    current.then(|| socket.try_step(write))
                })
            })
        } else {
            publish_voice_write(handler, admission, lease, || {
                if let Some(attempt) = self.delivery.as_ref().filter(|_| lease.is_some()) {
                    attempt.check_send_deadline()?;
                }
                socket.try_step(write)
            })?
        };
        let complete = matches!(step, Some(Ok(FrameStep::Submitted)));
        if complete || write.submitted_bytes() > before {
            if let Some(attempt) = &mut self.delivery {
                attempt.written(frame, complete, tokio::time::Instant::now());
            }
        }
        if guarded_voice && step.is_none() {
            let reason = "Local voice devices or selection changed before admission";
            if let Some(id) = selection {
                socket.cancel_voice_selection(reason);
                self.attachment.cancel_queued_voice_selection(id);
            } else if let Some(id) = socket.cancel_voice_admission(reason) {
                self.attachment.cancel_queued_voice_readiness(id);
            }
            let retired = self.retire_replaced_protected_write();
            self.voice_media = None;
            return retired;
        }
        match step {
            Some(Ok(FrameStep::Submitted)) => {
                #[cfg(windows)]
                if let Some(trace) = socket.voice_trace() {
                    trace.submitted(frame);
                }
                socket.world_submitted(frame);
                if Attachment::is_completion(frame) {
                    socket.retire_input();
                }
                socket.feedback_started(frame);
                self.protected_write = None;
                self.attachment.acknowledge_write();
                self.clear_settled_lease();
            }
            Some(Ok(_)) => {}
            Some(Err(error)) if error.kind() == io::ErrorKind::WouldBlock => {}
            Some(Err(error)) => return Err(error),
            None => self.retire(),
        }
        Ok(())
    }

    fn retire_replaced_protected_write(&mut self) -> io::Result<()> {
        if self
            .protected_write
            .as_ref()
            .is_some_and(|(frame, _)| Some(frame) != self.attachment.outgoing_front())
        {
            let (_, write) = self.protected_write.take().expect("stale protected write");
            if self
                .socket
                .protected()
                .expect("protected Rio socket")
                .retire(write)
            {
                return Err(io::Error::other("retired protected Rio frame"));
            }
        }
        Ok(())
    }

    fn clear_settled_lease(&mut self) {
        if self.attachment.pending_identity().is_none()
            && self.attachment.outgoing_front().is_none()
        {
            self.capture = None;
            self.lease = None;
        }
    }

    fn observe_playback(&mut self, qualified_drain: Option<&QualifiedDrain>) {
        self.attachment.settle_retiring_output(self.sink.as_ref());
        let Some(qualified_drain) = qualified_drain else {
            return;
        };
        let Some((fact, route_id)) = self.attachment.drain_ticket() else {
            return;
        };
        if let Some(drained) = qualified_drain(fact.owner, route_id) {
            let completed = self
                .attachment
                .complete_drain(self.sink.as_ref(), &fact, drained);
            #[cfg(windows)]
            if let Some(trace) = self
                .socket
                .protected()
                .and_then(ProtectedFramed::voice_trace)
            {
                trace.drained(&fact.operation, fact.output_id, drained, completed);
            }
            #[cfg(not(windows))]
            let _ = completed;
        }
    }

    fn end(&mut self) {
        self.attachment.end(self.sink.as_ref());
        self.capture = None;
        self.lease = None;
        self.held_grant = None;
        if let Some((_, write)) = self.protected_write.take() {
            if let Some(socket) = self.socket.protected() {
                if socket.retire(write) {
                    self.close();
                }
            }
        }
        if self
            .partial
            .as_ref()
            .is_some_and(|partial| self.attachment.outgoing_front() != Some(&partial.frame))
        {
            self.close();
        }
    }

    fn close(&mut self) {
        if !self.closed {
            if let Some(attempt) = &mut self.delivery {
                attempt.cancel_tone();
            }
            self.closed = true;
            if let Some(socket) = self.socket.protected() {
                socket.abort();
                self.protected_write = None;
                self.capture = None;
                self.lease = None;
                self.held_grant = None;
            }
            self.voice_media = None;
            self.unsettled_end = self.attachment.take_unsettled_end();
            self.attachment.detach(self.sink.as_ref());
        }
    }
}

fn publish_voice_write<T>(
    handler: &PttHandler,
    admission: &DesktopAdmission,
    lease: Option<&Lease>,
    write: impl FnOnce() -> io::Result<T>,
) -> io::Result<Option<io::Result<T>>> {
    admission
        .publish(|| match lease {
            Some(lease) => handler.direct_write_fence(&lease.epochs, |retired| {
                if retired {
                    return None;
                }
                match &lease.radio {
                    Some(radio) => match radio.with_current(write) {
                        RadioAccess::Current(result) => Some(result),
                        RadioAccess::Busy => Some(Err(io::ErrorKind::WouldBlock.into())),
                        RadioAccess::Withdrawn => None,
                    },
                    None => Some(write()),
                }
            }),
            None => Some(write()),
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::Interrupted, "desktop audio retired"))
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod writer_tests;

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn retired_owned_tx4_discards_preroll_and_releases_rejected_capture() {
    use crate::audio::{AudioAdmission, NativeStream};
    use crate::supervisor::ProcessManager;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Stream(Arc<AtomicBool>);
    impl NativeStream for Stream {}
    impl Drop for Stream {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let manager = ProcessManager::new(directory.path().into(), Default::default()).unwrap();
    let connect = async || {
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "ptt::event_loop::direct::writer_tests::voice_status_child",
                "--nocapture",
            ])
            .env("KIKI_TEST_OWNED_VOICE_STATUS_CHILD", "1");
        manager.start_voice_test_fixture(command).unwrap();
        manager
            .connect_integration_foreground_rio()
            .await
            .unwrap()
            .into_parts()
    };
    let (socket, _, launch) = connect().await;
    let old_socket = Framed::from_owned_stream(socket, launch.clone());
    let admission = Arc::new(DesktopAdmission::default());
    let capture = Arc::new(AudioCapture::with_admission(AudioAdmission::Desktop(
        admission.clone(),
    )));
    let (epochs, packets) = capture.install_direct_input().unwrap();
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let input = DirectDesktopInput {
        attachment_owner: None,
        protected: None,
        core_relay: None,
        shared_restart: None,
        endpoint: None,
        managed: None,
        owned_foreground: None,
        epochs,
        packets,
        edges: mpsc::channel(1).1,
        sink: Arc::new(crate::audio::MixerHandle::new(writer)).estimated_sink(),
        voice_mixer: None,
        qualified_drain: None,
        admission,
        capture: capture.clone(),
        local_start: None,
        configuration: Arc::new(
            crate::configuration::ConfigurationOwner::open(directory.path()).unwrap(),
        ),
        fallback: None,
        lifecycle: None,
        controls: None,
    };

    let released = Arc::new(AtomicBool::new(false));
    let callback = std::cell::RefCell::new(None::<Box<dyn FnMut(&[f32]) + Send>>);
    let mut error_callback = None;
    let rejected = Arc::new(AtomicBool::new(false));
    assert!(!capture
        .start_owned_test_stream_with_lease(
            &launch,
            |_| {
                callback.borrow_mut().as_mut().unwrap()(&[0.75; 960]);
                assert_eq!(capture.get_rms_level(), 0.0);
                assert!(capture.on_ptt_press().is_empty());
                false
            },
            |samples, _| {
                *callback.borrow_mut() = Some(samples);
                Stream(rejected.clone())
            },
            |_| {
                callback.borrow_mut().as_mut().unwrap()(&[0.75; 960]);
                Ok(())
            },
        )
        .unwrap());
    assert!(rejected.load(Ordering::Acquire));
    assert_eq!(input.epochs.current_producer(), None);

    assert!(capture
        .start_owned_test_stream_with_lease(
            &launch,
            |_| {
                callback.borrow_mut().as_mut().unwrap()(&[0.75; 960]);
                assert_eq!(capture.get_rms_level(), 0.0);
                true
            },
            |samples, error| {
                *callback.borrow_mut() = Some(samples);
                error_callback = Some(error);
                Stream(released.clone())
            },
            |_| Ok(()),
        )
        .unwrap());
    let mut callback = callback.into_inner().unwrap();
    let mut error_callback = error_callback.unwrap();
    callback(&[0.5; 960]);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let preroll = capture.on_ptt_press();
            capture.on_ptt_release();
            if preroll.iter().any(|&sample| sample != 0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("valid PCM did not reach pre-roll before retirement");

    manager.stop_rio().unwrap();
    let producer = input.epochs.current_producer();
    assert!(producer.is_some());
    callback(&[0.75; 960]);
    error_callback(cpal::StreamError::DeviceNotAvailable);
    assert!(!capture.has_error());
    assert_eq!(input.epochs.current_producer(), producer);
    assert!(capture.on_ptt_press().is_empty());
    assert_eq!(
        input.with_owned_capture(&launch, 1, |_| panic!("retired TX4 published a lease")),
        None
    );
    assert!(input.epochs.faulted(1));
    assert_eq!(input.epochs.current_producer(), None);
    assert!(released.load(Ordering::Acquire));
    callback(&[1.0; 960]);
    assert!(capture.on_ptt_press().is_empty());
    assert_eq!(
        old_socket
            .try_write(b"retired TX4 media")
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected
    );

    let (_, _, next_launch) = connect().await;
    let next_released = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        let (building, building_started) = std::sync::mpsc::channel();
        let (resume, resume_build) = std::sync::mpsc::channel();
        let capture = &capture;
        let next_launch = &next_launch;
        let launched_stream_released = next_released.clone();
        let next = scope.spawn(move || {
            capture.start_owned_test_stream(
                next_launch,
                move |_, _| {
                    building.send(()).unwrap();
                    resume_build.recv_timeout(Duration::from_secs(3)).unwrap();
                    Stream(launched_stream_released)
                },
                |_| Ok(()),
            )
        });
        building_started
            .recv_timeout(Duration::from_secs(3))
            .unwrap();

        let (retry_entering, retry_started) = std::sync::mpsc::channel();
        let (result, retry_finished) = std::sync::mpsc::channel();
        let launch = &launch;
        let stale = scope.spawn(move || {
            retry_entering.send(()).unwrap();
            result
                .send(capture.start_for_owned_rio(launch, |_| {
                    panic!("retired TX4 published a lease against a successor")
                }))
                .unwrap();
        });
        retry_started.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(
            retry_finished.recv_timeout(Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        resume.send(()).unwrap();
        assert!(next.join().unwrap().is_ok());
        assert!(retry_finished
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .is_err());
        stale.join().unwrap();
    });
    error_callback(cpal::StreamError::DeviceNotAvailable);
    assert!(!capture.has_error());
    assert!(input.epochs.current_producer().is_some());
    assert!(capture.on_ptt_press().is_empty());
    assert_eq!(input.with_owned_capture(&launch, 2, |_| true), None);
    assert!(!next_released.load(Ordering::Acquire));
    assert_eq!(
        input.with_owned_capture(&next_launch, 3, |_| true),
        Some(true)
    );
    assert!(capture.stop_confirmed());
    manager.stop_rio().unwrap();

    let (_, _, launch) = connect().await;
    let released = Arc::new(AtomicBool::new(false));
    let callbacks = std::cell::RefCell::new(None);
    let result = capture.start_owned_test_stream_with_lease(
        &launch,
        |_| panic!("retirement during play published a lease"),
        |samples, error| {
            *callbacks.borrow_mut() = Some((samples, error));
            Stream(released.clone())
        },
        |_| {
            manager.stop_rio().unwrap();
            let mut callbacks = callbacks.borrow_mut();
            let (samples, error) = callbacks.as_mut().unwrap();
            samples(&[1.0; 960]);
            error(cpal::StreamError::DeviceNotAvailable);
            Ok(())
        },
    );
    assert!(result.is_err());
    assert!(released.load(Ordering::Acquire));
    assert!(capture.on_ptt_press().is_empty());
    assert!(!capture.has_error());
    assert_eq!(input.epochs.current_producer(), None);
}
