use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

#[cfg(test)]
use std::sync::atomic::AtomicBool;

use axum::response::sse::{Event, KeepAlive};
use axum::response::Sse;
use futures_util::stream::{self, BoxStream};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{json, Value};
use thiserror::Error;
use tokio::sync::{broadcast, mpsc};

use crate::subscriptions::{
    DcsBiosDeltaPayload, DeltaEngine, DeltaMeta, SubscriptionError, SubscriptionManager,
    SubscriptionUpdateResult, DELTA_COALESCE_MS,
};
use crate::world_model::{
    SourceStatus, SourceStatusMap, WorldModel, SOURCE_DCS_BIOS, SOURCE_DCS_LUA,
    SOURCE_VAICOM_EVENTS, SOURCE_VAICOM_STATE,
};
use kiki_core::context_v2::ContextSnapshotV2;
use kiki_core::contracts::{DELTA_SCHEMA_VERSION, STREAM_SCHEMA_VERSION};
use kiki_core::control_catalog::ControlCatalog;

pub const TELEMETRY_COALESCE_MS: u64 = 250;
pub const MAX_SSE_CLIENTS: usize = 8;
pub const MAX_RING_BUFFER_EVENTS: usize = 1024;
const MAX_RING_BUFFER_BYTES: usize = 8 * 1024 * 1024;
const STATE_KIND_COMMS: &str = "comms";
const STATE_KIND_DCS_BIOS_DELTA: &str = "dcs_bios_delta";

#[derive(Clone, Debug, Serialize)]
pub struct StreamFrame {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<kiki_core::mission_context::Binding>,
    #[serde(rename = "type")]
    pub lane_type: String,
    pub schema_version: String,
    pub seq: u64,
    pub snapshot_seq: Option<u64>,
    pub observed_at: Option<String>,
    pub source_epoch: StreamSourceEpoch,
    pub payload: Value,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StreamSourceEpoch {
    pub dcs_bios: u64,
    pub vaicom: u64,
    pub dcs_lua: u64,
}

#[derive(Clone)]
struct PendingTelemetry {
    snapshot_seq: Option<u64>,
    observed_at: Option<String>,
    source_epoch: StreamSourceEpoch,
    payload: Value,
}

#[derive(Clone)]
struct PendingStateDelta {
    snapshot_seq: Option<u64>,
    observed_at: Option<String>,
    source_epoch: StreamSourceEpoch,
}

#[derive(Clone, Copy, Debug, Default)]
struct SourceSignal {
    connected: bool,
    stale: bool,
    epoch: u64,
}

struct RetainedFrame {
    frame: StreamFrame,
    serialized_bytes: usize,
}

#[derive(Default)]
struct RingBuffer {
    frames: VecDeque<RetainedFrame>,
    retained_bytes: usize,
    oldest_seq: Option<u64>,
    newest_seq: Option<u64>,
}

#[derive(Debug)]
pub enum ReplayPlan {
    Replay(Vec<StreamFrame>),
    ResyncRequired,
}

struct SubscriptionRuntime {
    manager: SubscriptionManager,
    engine: DeltaEngine,
}

impl SubscriptionRuntime {
    fn new(
        source: Box<dyn kiki_core::comms::BiosMemorySource>,
        aircraft: String,
        catalog: Box<dyn ControlCatalog>,
    ) -> Self {
        Self {
            manager: SubscriptionManager::from_catalog(aircraft, catalog),
            engine: DeltaEngine::new(source),
        }
    }
}

struct StreamClientRegistration {
    guard: StreamClientGuard,
    delta_rx: mpsc::UnboundedReceiver<DcsBiosDeltaPayload>,
}

#[derive(Debug, Error)]
pub enum StreamRegistrationError {
    #[error("maximum SSE clients reached")]
    MaxClientsReached,
    #[error(transparent)]
    RegistrationFailed(#[from] SubscriptionError),
}

pub struct StreamBroadcaster {
    publication: Mutex<()>,
    current_binding: Mutex<Option<kiki_core::mission_context::Binding>>,
    current_reference_revision: AtomicU64,
    context_event_sequence: AtomicU64,
    cockpit_metadata: Option<Arc<kiki_core::cockpit_metadata::CockpitCatalog>>,
    tx: broadcast::Sender<StreamFrame>,
    seq: AtomicU64,
    client_seq: AtomicU64,
    ring_buffer: RwLock<RingBuffer>,
    pending_telemetry: Mutex<Option<PendingTelemetry>>,
    pending_state_delta: Mutex<Option<PendingStateDelta>>,
    last_telemetry_emit: Mutex<Instant>,
    last_alert_emit: Mutex<Instant>,
    last_state_emit: Mutex<Instant>,
    last_status: Mutex<HashMap<&'static str, SourceSignal>>,
    subscriptions: Arc<Mutex<SubscriptionRuntime>>,
    active_clients: Arc<AtomicUsize>,
}

impl StreamBroadcaster {
    pub fn new(
        source: Box<dyn kiki_core::comms::BiosMemorySource>,
        aircraft: String,
        catalog: Box<dyn ControlCatalog>,
    ) -> Arc<Self> {
        let cockpit_metadata = catalog.cockpit_metadata();
        let (tx, _) = broadcast::channel::<StreamFrame>(64);
        let subscriptions = Arc::new(Mutex::new(SubscriptionRuntime::new(
            source, aircraft, catalog,
        )));

        let broadcaster = Arc::new(Self {
            publication: Mutex::new(()),
            current_binding: Mutex::new(None),
            current_reference_revision: AtomicU64::new(0),
            context_event_sequence: AtomicU64::new(1),
            cockpit_metadata,
            tx,
            seq: AtomicU64::new(0),
            client_seq: AtomicU64::new(1),
            ring_buffer: RwLock::new(RingBuffer::default()),
            pending_telemetry: Mutex::new(None),
            pending_state_delta: Mutex::new(None),
            last_telemetry_emit: Mutex::new(
                Instant::now() - Duration::from_millis(TELEMETRY_COALESCE_MS),
            ),
            last_alert_emit: Mutex::new(Instant::now() - Duration::from_secs(1)),
            last_state_emit: Mutex::new(Instant::now() - Duration::from_millis(DELTA_COALESCE_MS)),
            last_status: Mutex::new(HashMap::new()),
            subscriptions,
            active_clients: Arc::new(AtomicUsize::new(0)),
        });

        broadcaster.spawn_telemetry_flush_task();
        broadcaster.spawn_state_flush_task();
        broadcaster
    }

    /// Immutable projection, independent of live subscription state.
    pub fn cockpit_metadata(&self) -> Option<Arc<kiki_core::cockpit_metadata::CockpitCatalog>> {
        self.cockpit_metadata.clone()
    }

    pub fn emit_context(&self, model: &WorldModel) {
        let _publication = self.publication.lock().expect("context publication");
        let binding = model.context.lifecycle.binding();
        let mut current = self
            .current_binding
            .lock()
            .expect("current context binding");
        let references_changed = self
            .current_reference_revision
            .swap(model.context.lifecycle.reference_revision, Ordering::SeqCst)
            != model.context.lifecycle.reference_revision;
        let binding_changed = current.as_ref() != Some(&binding);
        if binding_changed || references_changed {
            self.pending_telemetry
                .lock()
                .expect("pending telemetry")
                .take();
            self.pending_state_delta
                .lock()
                .expect("pending state")
                .take();
            *current = Some(binding);
        }
        drop(current);
        let mut snapshot =
            serde_json::to_value(model.context_snapshot()).expect("context snapshot");
        let mut last_alert = self.last_alert_emit.lock().expect("alert projection");
        if !binding_changed && last_alert.elapsed() < Duration::from_secs(1) {
            snapshot
                .as_object_mut()
                .expect("context snapshot")
                .remove("pilot_alert_observation");
        } else {
            *last_alert = Instant::now();
        }
        drop(last_alert);
        self.emit_event(
            "context_event",
            json!({
                "version": 1,
                "core_instance_id": model.context.lifecycle.core_instance_id,
                "event_sequence": self.context_event_sequence.fetch_add(1, Ordering::SeqCst),
                "event": { "kind": "snapshot", "snapshot": snapshot },
            }),
            model,
        );
    }

    /// Called under the same model lock as ledger capture and replay snapshots.
    pub fn emit_radio(
        &self,
        record: &kiki_core::transcript::radio::RadioRecord,
        model: &WorldModel,
    ) {
        self.emit_event(
            "context_event",
            json!({
                "version": 1,
                "core_instance_id": model.context.lifecycle.core_instance_id,
                "event_sequence": self.context_event_sequence.fetch_add(1, Ordering::SeqCst),
                "event": { "kind": "radio", "record": record },
            }),
            model,
        );
    }

    pub fn emit_mission_timer_elapsed(&self, timer_id: &str, model: &WorldModel) {
        self.emit_event(
            "context_event",
            json!({
                "version": 1,
                "core_instance_id": model.context.lifecycle.core_instance_id,
                "event_sequence": self.context_event_sequence.fetch_add(1, Ordering::SeqCst),
                "event": { "kind": "mission_timer_elapsed", "timer_id": timer_id },
            }),
            model,
        );
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StreamFrame> {
        self.tx.subscribe()
    }

    /// Returns the current number of active SSE clients.
    pub fn client_count(&self) -> usize {
        self.active_clients
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn replay_since(&self, last_event_id: Option<u64>) -> ReplayPlan {
        let Some(last_seq) = last_event_id else {
            return ReplayPlan::Replay(Vec::new());
        };

        let Ok(buffer) = self.ring_buffer.read() else {
            return ReplayPlan::ResyncRequired;
        };

        let Some(newest_seq) = buffer.newest_seq else {
            return ReplayPlan::Replay(Vec::new());
        };

        if last_seq > newest_seq {
            return ReplayPlan::Replay(Vec::new());
        }

        if let Some(oldest_seq) = buffer.oldest_seq {
            if last_seq < oldest_seq {
                return ReplayPlan::ResyncRequired;
            }
        }

        let Some(index) = buffer
            .frames
            .iter()
            .position(|entry| entry.frame.seq == last_seq)
        else {
            if last_seq == newest_seq {
                return ReplayPlan::Replay(Vec::new());
            }
            return ReplayPlan::ResyncRequired;
        };

        ReplayPlan::Replay(
            buffer
                .frames
                .iter()
                .skip(index + 1)
                .map(|entry| entry.frame.clone())
                .collect(),
        )
    }

    fn try_register_client(
        &self,
        requested_client_id: Option<String>,
        initial_subscriptions: Vec<String>,
    ) -> Result<StreamClientRegistration, StreamRegistrationError> {
        let mut current = self.active_clients.load(Ordering::SeqCst);
        loop {
            if current >= MAX_SSE_CLIENTS {
                return Err(StreamRegistrationError::MaxClientsReached);
            }
            match self.active_clients.compare_exchange(
                current,
                current + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => {
                    let client_id = requested_client_id
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| {
                            format!("sse-{}", self.client_seq.fetch_add(1, Ordering::SeqCst))
                        });

                    let (delta_tx, delta_rx) = mpsc::unbounded_channel();

                    let register_result = if let Ok(mut subscriptions) = self.subscriptions.lock() {
                        subscriptions.manager.register_client(
                            client_id.clone(),
                            delta_tx,
                            &initial_subscriptions,
                        )
                    } else {
                        Err(SubscriptionError::Internal(
                            "subscription state lock poisoned".to_string(),
                        ))
                    };

                    if let Err(error) = register_result {
                        self.active_clients.fetch_sub(1, Ordering::SeqCst);
                        return Err(StreamRegistrationError::RegistrationFailed(error));
                    }

                    return Ok(StreamClientRegistration {
                        guard: StreamClientGuard {
                            active_clients: self.active_clients.clone(),
                            subscriptions: self.subscriptions.clone(),
                            client_id,
                        },
                        delta_rx,
                    });
                }
                Err(actual) => current = actual,
            }
        }
    }

    pub fn update_subscriptions(
        &self,
        client_id: &str,
        subscribe: Vec<String>,
        unsubscribe: Vec<String>,
    ) -> Result<SubscriptionUpdateResult, SubscriptionError> {
        if let Ok(mut subscriptions) = self.subscriptions.lock() {
            subscriptions
                .manager
                .update_client(client_id, &subscribe, &unsubscribe)
        } else {
            Err(SubscriptionError::Internal(
                "subscription state lock poisoned".to_string(),
            ))
        }
    }

    pub fn ingest_dcs_bios_packet(&self, packet: &[u8], world_model: &WorldModel) {
        if let Ok(mut subscriptions) = self.subscriptions.lock() {
            subscriptions.engine.process_packet(packet);
        }

        let pending = PendingStateDelta {
            snapshot_seq: Some(world_model.revision),
            observed_at: None,
            source_epoch: source_epoch_from_sources(&world_model.sources),
        };

        if let Ok(mut slot) = self.pending_state_delta.lock() {
            *slot = Some(pending);
        }

        self.flush_state_if_due();
    }

    pub fn emit_telemetry(&self, world_model: &WorldModel) {
        let pending = PendingTelemetry {
            snapshot_seq: Some(world_model.revision),
            observed_at: None,
            source_epoch: source_epoch_from_sources(&world_model.sources),
            payload: telemetry_payload(&world_model.snapshot_for_publication()),
        };
        if let Ok(mut slot) = self.pending_telemetry.lock() {
            *slot = Some(pending);
        }
        self.flush_telemetry_if_due();
    }

    pub fn emit_status(&self, world_model: &WorldModel) {
        let source_epoch = source_epoch_from_sources(&world_model.sources);
        let observed_at = None;
        let snapshot_seq = Some(world_model.revision);
        let current = source_signals(world_model);
        let mut events = Vec::new();

        if let Ok(mut previous) = self.last_status.lock() {
            for (source_key, signal) in current {
                let had_prior = previous.contains_key(source_key);
                let prior = previous.get(source_key).copied().unwrap_or_default();

                if !prior.connected && signal.connected {
                    events.push((
                        "source_connected",
                        source_key.to_string(),
                        Some("source connection established".to_string()),
                    ));
                }
                if had_prior && !prior.stale && signal.stale {
                    events.push((
                        "source_stale",
                        source_key.to_string(),
                        Some("source updates became stale".to_string()),
                    ));
                }
                if had_prior && prior.epoch > 0 && signal.epoch > prior.epoch {
                    events.push((
                        "source_epoch_changed",
                        source_key.to_string(),
                        Some(format!("epoch {} -> {}", prior.epoch, signal.epoch)),
                    ));
                }

                previous.insert(source_key, signal);
            }
        }

        for (kind, source, message) in events {
            let frame = self.new_frame(
                "status",
                snapshot_seq,
                observed_at.clone(),
                source_epoch.clone(),
                status_payload(kind, &source, message),
            );
            self.broadcast_frame(frame);
        }
    }

    pub fn emit_state(&self, world_model: &WorldModel) {
        if let Some(comms) = &world_model.comms {
            let comms_payload =
                match serde_json::to_value(crate::state_contract::comms_response_data(comms)) {
                    Ok(payload) => payload,
                    Err(error) => {
                        log::warn!("Failed to serialize comms state: {}", error);
                        Value::Null
                    }
                };
            let payload = json!({
                "kind": STATE_KIND_COMMS,
                "comms": comms_payload
            });

            let source_epoch = source_epoch_from_sources(&world_model.sources);
            let frame = self.new_frame(
                "state",
                Some(world_model.revision),
                None,
                source_epoch,
                payload,
            );
            self.broadcast_frame(frame);
        }
    }

    pub fn emit_event(&self, kind: &str, event_data: Value, world_model: &WorldModel) {
        let mut payload = event_data;
        payload["kind"] = Value::String(kind.to_string());
        if payload.get("observed_at").is_none() {
            payload["observed_at"] = Value::String(utc_now_iso8601());
        }

        let source_epoch = source_epoch_from_sources(&world_model.sources);
        let frame = self.new_frame(
            "event",
            Some(world_model.revision),
            None,
            source_epoch,
            payload,
        );
        self.broadcast_frame(frame);
    }

    pub fn make_resync_frame(&self, message: impl Into<String>) -> StreamFrame {
        self.new_frame(
            "status",
            None,
            None,
            StreamSourceEpoch::default(),
            status_payload("resync_required", "stream", Some(message.into())),
        )
    }

    fn spawn_telemetry_flush_task(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(TELEMETRY_COALESCE_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                this.flush_telemetry_if_due();
            }
        });
    }

    fn spawn_state_flush_task(self: &Arc<Self>) {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(DELTA_COALESCE_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                this.flush_state_if_due();
            }
        });
    }

    fn flush_telemetry_if_due(&self) {
        let _publication = self.publication.lock().expect("context publication");
        let elapsed = if let Ok(last_emit) = self.last_telemetry_emit.lock() {
            last_emit.elapsed()
        } else {
            Duration::from_millis(TELEMETRY_COALESCE_MS)
        };

        if elapsed < Duration::from_millis(TELEMETRY_COALESCE_MS) {
            return;
        }

        let pending = if let Ok(mut slot) = self.pending_telemetry.lock() {
            slot.take()
        } else {
            None
        };

        if let Some(pending) = pending {
            if let Ok(mut last_emit) = self.last_telemetry_emit.lock() {
                *last_emit = Instant::now();
            }

            let frame = self.new_frame(
                "telemetry",
                pending.snapshot_seq,
                pending.observed_at,
                pending.source_epoch,
                pending.payload,
            );
            self.broadcast_frame(frame);
        }
    }

    fn flush_state_if_due(&self) {
        let _publication = self.publication.lock().expect("context publication");
        let elapsed = if let Ok(last_emit) = self.last_state_emit.lock() {
            last_emit.elapsed()
        } else {
            Duration::from_millis(DELTA_COALESCE_MS)
        };

        if elapsed < Duration::from_millis(DELTA_COALESCE_MS) {
            return;
        }

        let pending = if let Ok(mut slot) = self.pending_state_delta.lock() {
            slot.take()
        } else {
            None
        };

        let Some(pending) = pending else {
            return;
        };

        if let Ok(mut last_emit) = self.last_state_emit.lock() {
            *last_emit = Instant::now();
        }

        if let Ok(mut subscriptions) = self.subscriptions.lock() {
            let runtime = &mut *subscriptions;
            let deltas = runtime.engine.collect_deltas(
                &mut runtime.manager,
                DeltaMeta {
                    snapshot_seq: pending.snapshot_seq,
                    observed_at: pending.observed_at,
                    epoch: pending.source_epoch.dcs_bios,
                },
            );
            runtime.manager.dispatch_deltas(deltas);
        }
    }

    fn broadcast_frame(&self, frame: StreamFrame) {
        if let Ok(mut ring) = self.ring_buffer.write() {
            // Measure the complete compact JSON frame, including escaping and UTF-8.
            // The temporary encoding is dropped; history owns only the retained frames.
            let serialized_bytes = serde_json::to_vec(&frame).map(|bytes| bytes.len());
            let advances_history = ring.newest_seq.is_none_or(|newest| frame.seq > newest);
            ring.newest_seq = Some(
                ring.newest_seq
                    .map_or(frame.seq, |newest| newest.max(frame.seq)),
            );
            match serialized_bytes {
                Ok(bytes) if advances_history && bytes <= MAX_RING_BUFFER_BYTES => {
                    while ring.frames.len() >= MAX_RING_BUFFER_EVENTS
                        || ring.retained_bytes + bytes > MAX_RING_BUFFER_BYTES
                    {
                        if let Some(evicted) = ring.frames.pop_front() {
                            ring.retained_bytes -= evicted.serialized_bytes;
                        }
                    }
                    ring.retained_bytes += bytes;
                    ring.frames.push_back(RetainedFrame {
                        frame: frame.clone(),
                        serialized_bytes: bytes,
                    });
                }
                _ => {
                    // Unretained or delayed frames invalidate replay continuity.
                    // Never move newest_seq backward or let delayed publication
                    // repopulate history across a known gap. Conservatively clear
                    // history rather than offer an incomplete retained suffix.
                    ring.frames.clear();
                    ring.retained_bytes = 0;
                }
            }
            ring.oldest_seq = ring.frames.front().map(|entry| entry.frame.seq);
        }

        let _ = self.tx.send(frame);
    }

    fn new_frame(
        &self,
        lane_type: &str,
        snapshot_seq: Option<u64>,
        observed_at: Option<String>,
        source_epoch: StreamSourceEpoch,
        payload: Value,
    ) -> StreamFrame {
        StreamFrame {
            binding: self
                .current_binding
                .lock()
                .expect("current context binding")
                .clone(),
            lane_type: lane_type.to_string(),
            schema_version: STREAM_SCHEMA_VERSION.to_string(),
            seq: self.seq.fetch_add(1, Ordering::SeqCst),
            snapshot_seq,
            observed_at,
            source_epoch,
            payload,
        }
    }
}

pub struct StreamClientGuard {
    active_clients: Arc<AtomicUsize>,
    subscriptions: Arc<Mutex<SubscriptionRuntime>>,
    client_id: String,
}

impl Drop for StreamClientGuard {
    fn drop(&mut self) {
        if let Ok(mut subscriptions) = self.subscriptions.lock() {
            subscriptions.manager.unregister_client(&self.client_id);
        }
        self.active_clients.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn sse_response(
    broadcaster: Arc<StreamBroadcaster>,
    last_event_id: Option<&str>,
) -> Result<Sse<BoxStream<'static, Result<Event, Infallible>>>, StreamRegistrationError> {
    sse_response_internal(broadcaster, None, None, last_event_id, None, false)
}

pub fn sse_response_with_subscriptions(
    broadcaster: Arc<StreamBroadcaster>,
    subscribe: Option<String>,
    requested_client_id: Option<String>,
    last_event_id: Option<&str>,
) -> Result<Sse<BoxStream<'static, Result<Event, Infallible>>>, StreamRegistrationError> {
    sse_response_internal(
        broadcaster,
        subscribe,
        requested_client_id,
        last_event_id,
        None,
        false,
    )
}

pub fn sse_response_with_initial_context(
    broadcaster: Arc<StreamBroadcaster>,
    subscribe: Option<String>,
    requested_client_id: Option<String>,
    last_event_id: Option<&str>,
    snapshot: kiki_core::mission_context::ContextSnapshot,
) -> Result<Sse<BoxStream<'static, Result<Event, Infallible>>>, StreamRegistrationError> {
    let context_only = subscribe.as_deref() == Some("context");
    sse_response_internal(
        broadcaster,
        subscribe.filter(|_| !context_only),
        requested_client_id,
        last_event_id,
        Some(snapshot),
        context_only,
    )
}

pub(crate) fn sse_response_for_owned_context(
    broadcaster: Arc<StreamBroadcaster>,
    last_event_id: Option<&str>,
    snapshot: kiki_core::mission_context::ContextSnapshot,
) -> Result<Sse<BoxStream<'static, Result<Event, Infallible>>>, StreamRegistrationError> {
    sse_response_internal(broadcaster, None, None, last_event_id, Some(snapshot), true)
}

#[allow(dead_code)]
pub fn parse_subscribe_query(subscribe: Option<&str>) -> Vec<String> {
    parse_subscriptions(subscribe)
}

fn sse_response_internal(
    broadcaster: Arc<StreamBroadcaster>,
    subscribe: Option<String>,
    requested_client_id: Option<String>,
    last_event_id: Option<&str>,
    initial_context: Option<kiki_core::mission_context::ContextSnapshot>,
    context_only: bool,
) -> Result<Sse<BoxStream<'static, Result<Event, Infallible>>>, StreamRegistrationError> {
    let initial_subscriptions = parse_subscriptions(subscribe.as_deref());

    let registration =
        broadcaster.try_register_client(requested_client_id, initial_subscriptions)?;

    let StreamClientRegistration { guard, delta_rx } = registration;

    let rx = broadcaster.subscribe();
    let parsed_last_event_id = last_event_id.and_then(|value| value.trim().parse::<u64>().ok());
    let replay_plan = broadcaster.replay_since(parsed_last_event_id);

    let (replay_frames, replay_max_seq) = match replay_plan {
        ReplayPlan::Replay(frames) => {
            let replay_max_seq = frames.last().map(|frame| frame.seq);
            (frames, replay_max_seq)
        }
        ReplayPlan::ResyncRequired => (
            vec![broadcaster
                .make_resync_frame("last-event-id is outside replay buffer; fetch /v1/state")],
            None,
        ),
    };

    let initial_event = if let Some(snapshot) = initial_context {
        let mut initial = broadcaster.new_frame("event", None, None, StreamSourceEpoch::default(), json!({
            "kind": "context_event", "version": 1,
            "core_instance_id": snapshot.lifecycle.core_instance_id,
            "event_sequence": broadcaster.context_event_sequence.load(Ordering::SeqCst).saturating_sub(1),
            "event": { "kind": "snapshot", "snapshot": snapshot },
        }));
        initial.binding = Some(snapshot.binding);
        // The snapshot is not retained; acknowledging its fresh seq would skip replay.
        Some(frame_to_event_without_id(initial))
    } else {
        None
    };

    let replay_stream = stream::iter(
        initial_event
            .into_iter()
            .chain(
                replay_frames
                    .into_iter()
                    .filter(move |frame| !context_only || owned_context_event(frame))
                    .map(frame_to_event),
            )
            .map(Ok),
    );
    let live_stream = stream::unfold(
        (
            rx,
            (!context_only).then_some(delta_rx),
            broadcaster.clone(),
            guard,
            replay_max_seq,
        ),
        move |(mut rx, mut delta_rx, broadcaster, guard, replay_max_seq)| async move {
            loop {
                if let Some(client_delta_rx) = delta_rx.as_mut() {
                    tokio::select! {
                        recv_result = rx.recv() => {
                            match recv_result {
                                Ok(frame) => {
                                    if replay_max_seq.map(|seq| frame.seq <= seq).unwrap_or(false) {
                                        continue;
                                    }
                                    return Some((
                                        Ok(frame_to_event(frame)),
                                        (rx, delta_rx, broadcaster, guard, replay_max_seq),
                                    ));
                                }
                                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                    let frame = broadcaster.make_resync_frame(format!("lagged by {} frames", skipped));
                                    return Some((
                                        Ok(frame_to_event(frame)),
                                        (rx, delta_rx, broadcaster, guard, replay_max_seq),
                                    ));
                                }
                                Err(broadcast::error::RecvError::Closed) => return None,
                            }
                        }
                        maybe_delta = client_delta_rx.recv() => {
                            match maybe_delta {
                                Some(delta_payload) => {
                                    let frame = delta_payload_to_frame(&broadcaster, delta_payload);
                                    return Some((
                                        Ok(frame_to_event(frame)),
                                        (rx, delta_rx, broadcaster, guard, replay_max_seq),
                                    ));
                                }
                                None => {
                                    delta_rx = None;
                                    continue;
                                }
                            }
                        }
                    }
                }

                match rx.recv().await {
                    Ok(frame) => {
                        if (context_only && !owned_context_event(&frame))
                            || replay_max_seq.map(|seq| frame.seq <= seq).unwrap_or(false)
                        {
                            continue;
                        }
                        return Some((
                            Ok(frame_to_event(frame)),
                            (rx, delta_rx, broadcaster, guard, replay_max_seq),
                        ));
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let frame =
                            broadcaster.make_resync_frame(format!("lagged by {} frames", skipped));
                        return Some((
                            Ok(frame_to_event(frame)),
                            (rx, delta_rx, broadcaster, guard, replay_max_seq),
                        ));
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );

    let stream = replay_stream.chain(live_stream);

    Ok(Sse::new(stream.boxed()).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

fn owned_context_event(frame: &StreamFrame) -> bool {
    matches!(
        frame.payload["kind"].as_str(),
        Some("context_event" | "resync_required")
    )
}

fn parse_subscriptions(raw: Option<&str>) -> Vec<String> {
    raw.map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

fn delta_payload_to_frame(
    broadcaster: &StreamBroadcaster,
    mut payload: DcsBiosDeltaPayload,
) -> StreamFrame {
    let snapshot_seq = payload.snapshot_seq;
    let observed_at = payload.observed_at.clone();
    let source_epoch = StreamSourceEpoch {
        dcs_bios: payload.epoch,
        vaicom: 0,
        dcs_lua: 0,
    };

    payload.kind = Some(STATE_KIND_DCS_BIOS_DELTA.to_string());
    let payload_json = match serialize_delta_payload(payload) {
        Ok(json) => json,
        Err(error) => {
            log::warn!(
                "Failed to serialize delta payload, emitting fallback frame: {}",
                error
            );
            return broadcaster.new_frame(
                "state",
                snapshot_seq,
                observed_at,
                source_epoch,
                json!({ "kind": STATE_KIND_DCS_BIOS_DELTA, "version": DELTA_SCHEMA_VERSION, "aircraft": "", "seq": 0, "snapshot_seq": null, "epoch": 0, "observed_at": null, "ops": [], "checksum": null }),
            );
        }
    };
    let mut frame = broadcaster.new_frame(
        "state",
        snapshot_seq,
        observed_at,
        source_epoch,
        payload_json,
    );
    // Raw subscription deltas have no producer/player association. The bound
    // context path uses the receipt-qualified atomic telemetry snapshot instead.
    frame.binding = None;
    frame
}

fn serialize_delta_payload(payload: DcsBiosDeltaPayload) -> serde_json::Result<Value> {
    #[cfg(test)]
    if FORCE_DELTA_SERIALIZATION_FAILURE.swap(false, Ordering::SeqCst) {
        return Err(serde_json::Error::io(std::io::Error::other(
            "forced delta serialization failure",
        )));
    }

    serde_json::to_value(payload)
}

#[cfg(test)]
static FORCE_DELTA_SERIALIZATION_FAILURE: AtomicBool = AtomicBool::new(false);

fn frame_to_event(frame: StreamFrame) -> Event {
    let id = frame.seq.to_string();
    frame_to_event_without_id(frame).id(id)
}

fn frame_to_event_without_id(frame: StreamFrame) -> Event {
    let lane = frame.lane_type.clone();
    let data = serde_json::to_string(&frame).unwrap_or_else(|_| "{}".to_string());
    Event::default().event(lane).data(data)
}

fn telemetry_payload(snapshot_v2: &ContextSnapshotV2) -> Value {
    serde_json::to_value(snapshot_v2).unwrap_or_default()
}

fn status_payload(kind: &str, source: &str, message: Option<String>) -> Value {
    let mut payload = json!({
        "kind": kind,
        "source": source,
    });
    if let Some(text) = message {
        payload["message"] = Value::String(text);
    }
    payload
}

fn source_epoch_from_sources(sources: &SourceStatusMap) -> StreamSourceEpoch {
    let dcs_bios = sources.get(SOURCE_DCS_BIOS).map(|s| s.epoch).unwrap_or(0);
    let vaicom_state = sources
        .get(SOURCE_VAICOM_STATE)
        .map(|s| s.epoch)
        .unwrap_or(0);
    let vaicom_events = sources
        .get(SOURCE_VAICOM_EVENTS)
        .map(|s| s.epoch)
        .unwrap_or(0);
    let dcs_lua = sources.get(SOURCE_DCS_LUA).map(|s| s.epoch).unwrap_or(0);
    StreamSourceEpoch {
        dcs_bios,
        vaicom: vaicom_state.max(vaicom_events),
        dcs_lua,
    }
}

fn source_signals(world_model: &WorldModel) -> [(&'static str, SourceSignal); 4] {
    [
        (
            SOURCE_DCS_BIOS,
            map_source_signal(world_model.sources.get(SOURCE_DCS_BIOS)),
        ),
        (
            SOURCE_VAICOM_STATE,
            map_source_signal(world_model.sources.get(SOURCE_VAICOM_STATE)),
        ),
        (
            SOURCE_VAICOM_EVENTS,
            map_source_signal(world_model.sources.get(SOURCE_VAICOM_EVENTS)),
        ),
        (
            SOURCE_DCS_LUA,
            map_source_signal(world_model.sources.get(SOURCE_DCS_LUA)),
        ),
    ]
}

fn map_source_signal(status: Option<&SourceStatus>) -> SourceSignal {
    let stale = status.map(|s| s.realtime_stale()).unwrap_or(true);
    let connected = status.map(|s| s.connected).unwrap_or(false) && !stale;
    SourceSignal {
        connected,
        stale: status.map(|s| s.stale).unwrap_or(true) || stale,
        epoch: status.map(|s| s.epoch).unwrap_or(0),
    }
}

fn utc_now_iso8601() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let day_secs = (secs % 86400) as u32;
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    let s = day_secs % 60;

    let z = (secs / 86400) as i64 + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, month, d, h, m, s
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::world_model::{CommsRadio, CommsState, MissionContext, PlayerInfo};
    use kiki_core::comms::CommsRecipient;
    use kiki_dcs::dcs_bios::{DcsBiosParser, DcsControlCatalog};
    use serde_json::Value;

    const HISTORY_BUDGET: usize = 8 * 1024 * 1024;

    #[tokio::test]
    async fn context_fence_retires_coalesced_old_player_telemetry() {
        let broadcaster = history_broadcaster();
        let mut received = broadcaster.subscribe();
        let mut model = WorldModel::default();
        model.context.active("E1", Some("pilot"));
        broadcaster.emit_context(&model);
        received.try_recv().unwrap();
        model.update_from_lua(&kiki_core::context_v2::LuaSnapshot {
            ias_kts: Some(250.0),
            ..Default::default()
        });
        *broadcaster.last_telemetry_emit.lock().unwrap() = Instant::now();
        broadcaster.emit_telemetry(&model);
        assert!(broadcaster.pending_telemetry.lock().unwrap().is_some());
        model.context.player_changed(Some("rio"));
        model.withdraw_context(false);
        broadcaster.emit_context(&model);
        assert!(broadcaster.pending_telemetry.lock().unwrap().is_none());
        let barrier = received.try_recv().unwrap();
        assert_eq!(barrier.payload["kind"], "context_event");
        assert_eq!(
            barrier.binding.as_ref(),
            Some(&model.context.lifecycle.binding())
        );
        *broadcaster.last_telemetry_emit.lock().unwrap() = Instant::now() - Duration::from_secs(1);
        broadcaster.flush_telemetry_if_due();
        assert!(received.try_recv().is_err());
        broadcaster.emit_telemetry(&model);
        let fresh = received.try_recv().unwrap();
        assert!(fresh.payload["lua"]["ias_kts"].is_null());
        assert_eq!(fresh.binding, barrier.binding);
    }

    #[tokio::test]
    async fn context_subscription_matches_scoped_stream() {
        use axum::response::IntoResponse;

        let broadcaster = history_broadcaster();
        let model = WorldModel::default();
        let snapshot = model.context_snapshot();
        let manual = sse_response_with_initial_context(
            broadcaster.clone(),
            Some("context".into()),
            None,
            None,
            snapshot.clone(),
        )
        .unwrap();
        let supervised =
            sse_response_for_owned_context(broadcaster.clone(), None, snapshot).unwrap();
        broadcaster.emit_event("radio_message", json!({"text": "generic lane"}), &model);
        broadcaster.emit_event(
            "context_event",
            json!({"event": {"kind": "radio", "record": {"text": "captured radio"}}}),
            &model,
        );
        broadcaster.emit_context(&model);

        let mut received = Vec::new();
        for response in [manual, supervised] {
            let mut body = response.into_response().into_body().into_data_stream();
            let mut payloads = Vec::new();
            for expected in ["snapshot", "radio", "snapshot"] {
                let bytes = tokio::time::timeout(Duration::from_secs(2), body.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                let data = std::str::from_utf8(&bytes)
                    .unwrap()
                    .lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .unwrap();
                let frame: Value = serde_json::from_str(data).unwrap();
                assert_eq!(frame["payload"]["event"]["kind"], expected);
                payloads.push(frame["payload"].clone());
            }
            received.push(payloads);
        }
        assert_eq!(received[0], received[1]);
    }

    #[tokio::test]
    async fn bootstrap_disconnect_preserves_unseen_replay() {
        use axum::response::IntoResponse;

        let broadcaster = history_broadcaster();
        let model = WorldModel::default();
        broadcaster.emit_context(&model);
        let cursor = broadcaster.ring_buffer.read().unwrap().newest_seq.unwrap();
        for text in ["first", "second"] {
            broadcaster.emit_event("radio_message", json!({ "text": text }), &model);
        }
        let snapshot = model.context_snapshot();
        let response = sse_response_with_initial_context(
            broadcaster.clone(),
            None,
            None,
            Some(&cursor.to_string()),
            snapshot.clone(),
        )
        .unwrap()
        .into_response();
        let mut body = response.into_body().into_data_stream();
        let bootstrap = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
        let bootstrap_data: Value = serde_json::from_str(
            bootstrap
                .lines()
                .find_map(|line| line.strip_prefix("data: "))
                .unwrap(),
        )
        .unwrap();
        let schema = compile_stream_frame_schema();
        assert_schema_valid(&schema, &bootstrap_data);
        assert_eq!(bootstrap_data["payload"]["kind"], "context_event");
        assert_eq!(bootstrap_data["payload"]["event_sequence"], 1);
        let delivered_cursor = bootstrap
            .lines()
            .find_map(|line| line.strip_prefix("id: "))
            .unwrap_or(&cursor.to_string())
            .to_string();
        assert_eq!(
            delivered_cursor,
            cursor.to_string(),
            "bootstrap must not acknowledge unseen frames"
        );
        drop(body);
        assert_eq!(broadcaster.client_count(), 0);

        let response = sse_response_with_initial_context(
            broadcaster.clone(),
            None,
            None,
            Some(&delivered_cursor),
            snapshot,
        )
        .unwrap()
        .into_response();
        let mut body = response.into_body().into_data_stream();
        let _bootstrap = body.next().await.unwrap().unwrap();
        for text in ["first", "second"] {
            let chunk = String::from_utf8(body.next().await.unwrap().unwrap().to_vec()).unwrap();
            let frame: Value = serde_json::from_str(
                chunk
                    .lines()
                    .find_map(|line| line.strip_prefix("data: "))
                    .unwrap(),
            )
            .unwrap();
            assert_schema_valid(&schema, &frame);
            assert_eq!(frame["payload"]["text"], text);
            assert_eq!(
                chunk
                    .lines()
                    .find_map(|line| line.strip_prefix("id: "))
                    .unwrap(),
                frame["seq"].to_string()
            );
        }
    }

    fn history_broadcaster() -> Arc<StreamBroadcaster> {
        StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        )
    }

    fn history_frame(broadcaster: &StreamBroadcaster, payload: Value) -> StreamFrame {
        broadcaster.new_frame(
            "telemetry",
            Some(42),
            Some("quoted \"\u{e9}\"".into()),
            StreamSourceEpoch::default(),
            payload,
        )
    }

    fn replay_sequences(broadcaster: &StreamBroadcaster, cursor: Option<u64>) -> Vec<u64> {
        match broadcaster.replay_since(cursor) {
            ReplayPlan::Replay(frames) => frames.iter().map(|frame| frame.seq).collect(),
            ReplayPlan::ResyncRequired => panic!("expected replay for {cursor:?}"),
        }
    }

    fn assert_history_bounds(broadcaster: &StreamBroadcaster) {
        let ring = broadcaster.ring_buffer.read().unwrap();
        let bytes: usize = ring
            .frames
            .iter()
            .map(|entry| {
                let actual = serde_json::to_vec(&entry.frame).unwrap().len();
                assert_eq!(entry.serialized_bytes, actual);
                actual
            })
            .sum();
        assert_eq!(ring.retained_bytes, bytes);
        assert!(bytes <= HISTORY_BUDGET);
        assert!(ring.frames.len() <= MAX_RING_BUFFER_EVENTS);
    }

    // Record each frame's wire size once, then derive the expected FIFO suffix
    // independently of the broadcaster's stored sizes and eviction bookkeeping.
    fn publish_and_check_history(
        broadcaster: &StreamBroadcaster,
        expected: &mut Vec<(u64, usize)>,
        frame: StreamFrame,
    ) {
        expected.push((frame.seq, serde_json::to_vec(&frame).unwrap().len()));
        broadcaster.broadcast_frame(frame);

        let mut retained_bytes = 0;
        let retained_count = expected
            .iter()
            .rev()
            .take(MAX_RING_BUFFER_EVENTS)
            .take_while(|(_, bytes)| {
                if retained_bytes + bytes > HISTORY_BUDGET {
                    return false;
                }
                retained_bytes += bytes;
                true
            })
            .count();
        let ring = broadcaster.ring_buffer.read().unwrap();
        assert_eq!(ring.retained_bytes, retained_bytes);
        assert_eq!(ring.frames.len(), retained_count);
        assert!(ring
            .frames
            .iter()
            .map(|entry| (entry.frame.seq, entry.serialized_bytes))
            .eq(expected[expected.len() - retained_count..].iter().copied()));
    }

    #[tokio::test]
    async fn history_count_bound_preserves_small_frame_replay() {
        let broadcaster = history_broadcaster();
        assert!(replay_sequences(&broadcaster, Some(0)).is_empty());
        let mut expected = Vec::new();
        for _ in 0..MAX_RING_BUFFER_EVENTS + 2 {
            let frame = history_frame(&broadcaster, Value::Null);
            publish_and_check_history(&broadcaster, &mut expected, frame);
        }
        assert_history_bounds(&broadcaster);
        assert_eq!(
            broadcaster.ring_buffer.read().unwrap().frames.len(),
            MAX_RING_BUFFER_EVENTS
        );
        assert!(matches!(
            broadcaster.replay_since(Some(1)),
            ReplayPlan::ResyncRequired
        ));
        assert_eq!(replay_sequences(&broadcaster, Some(1023)), vec![1024, 1025]);
        for cursor in [None, Some(1025), Some(9000)] {
            assert!(replay_sequences(&broadcaster, cursor).is_empty());
        }
    }

    #[tokio::test]
    async fn history_full_gauge_batches_are_byte_bounded_without_clients() {
        let broadcaster = history_broadcaster();
        let profile: Value = serde_json::from_str(include_str!(
            "../../../contracts/aircraft/f-14/gauge-reconstruction.json"
        ))
        .unwrap();
        let mut outputs = Vec::new();
        for (identifier, channel) in profile["channels"].as_object().unwrap() {
            for (output_index, output_spec) in
                channel["outputs"].as_array().unwrap().iter().enumerate()
            {
                outputs.push(json!({
                    "identifier": identifier,
                    "component_id": channel["component_id"],
                    "output_index": output_index,
                    "output_spec": output_spec,
                    "role": channel["role"],
                    "role_status": channel["role_status"],
                    "raw": null,
                    "export_fraction": null,
                    "draw_argument": null,
                    "argument_number": channel["argument"],
                    "reading": null,
                    "categorical_state": null,
                    "reading_bracket": null,
                    "units": channel["units"],
                    "status": "unavailable",
                    "reason": "Output is unreceived, stale, or outside the catalog domain"
                }));
            }
        }
        assert_eq!(outputs.len(), 580);
        let payload = json!({"gauges": {"outputs": outputs, "source": null,
            "unavailable_reason": "Gauge reconstruction is not configured"}});
        let frame_bytes = serde_json::to_vec(&history_frame(&broadcaster, payload.clone()))
            .unwrap()
            .len();
        let count = HISTORY_BUDGET / frame_bytes + 2;
        let mut expected = Vec::new();
        for _ in 0..count {
            let frame = history_frame(&broadcaster, payload.clone());
            publish_and_check_history(&broadcaster, &mut expected, frame);
        }
        assert_history_bounds(&broadcaster);
        assert_eq!(broadcaster.client_count(), 0);
        let ring = broadcaster.ring_buffer.read().unwrap();
        let bytes: usize = ring
            .frames
            .iter()
            .map(|entry| serde_json::to_vec(&entry.frame).unwrap().len())
            .sum();
        assert!(bytes <= HISTORY_BUDGET, "retained {bytes} bytes");
        assert!(ring.frames.len() < count);
        let oldest = ring.oldest_seq.unwrap();
        let newest = ring.newest_seq.unwrap();
        drop(ring);
        assert!(matches!(
            broadcaster.replay_since(Some(oldest - 1)),
            ReplayPlan::ResyncRequired
        ));
        assert_eq!(
            replay_sequences(&broadcaster, Some(oldest)),
            (oldest + 1..=newest).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn history_exact_fit_counts_escaped_unicode_and_full_frame() {
        let broadcaster = history_broadcaster();
        let mut frame = history_frame(&broadcaster, json!("\u{e9}\n\"\\"));
        let overhead = serde_json::to_vec(&frame).unwrap().len();
        frame.payload = json!(format!(
            "{}{}",
            frame.payload.as_str().unwrap(),
            "x".repeat(HISTORY_BUDGET - overhead)
        ));
        assert_eq!(serde_json::to_vec(&frame).unwrap().len(), HISTORY_BUDGET);
        broadcaster.broadcast_frame(frame);
        assert_history_bounds(&broadcaster);
        assert_eq!(broadcaster.ring_buffer.read().unwrap().frames.len(), 1);
        broadcaster.broadcast_frame(history_frame(&broadcaster, Value::Null));
        let ring = broadcaster.ring_buffer.read().unwrap();
        assert_eq!(ring.frames.len(), 1);
        assert_eq!(ring.oldest_seq, Some(1));
    }

    #[tokio::test]
    async fn history_oversized_frame_is_live_and_creates_replay_gap() {
        let broadcaster = history_broadcaster();
        let mut rx = broadcaster.subscribe();
        broadcaster.broadcast_frame(history_frame(&broadcaster, Value::Null));
        assert_eq!(rx.try_recv().unwrap().seq, 0);
        broadcaster.broadcast_frame(history_frame(
            &broadcaster,
            json!("x".repeat(HISTORY_BUDGET)),
        ));
        assert_history_bounds(&broadcaster);
        assert_eq!(rx.try_recv().unwrap().seq, 1);
        assert!(broadcaster.ring_buffer.read().unwrap().frames.is_empty());
        assert!(matches!(
            broadcaster.replay_since(Some(0)),
            ReplayPlan::ResyncRequired
        ));
        for cursor in [None, Some(1), Some(9)] {
            assert!(replay_sequences(&broadcaster, cursor).is_empty());
        }
        for _ in 0..2 {
            broadcaster.broadcast_frame(history_frame(&broadcaster, Value::Null));
            assert_history_bounds(&broadcaster);
        }
        assert!(matches!(
            broadcaster.replay_since(Some(0)),
            ReplayPlan::ResyncRequired
        ));
        assert_eq!(replay_sequences(&broadcaster, Some(2)), vec![3]);
        assert_eq!(rx.try_recv().unwrap().seq, 2);
        assert_eq!(rx.try_recv().unwrap().seq, 3);
    }

    #[tokio::test]
    async fn history_delayed_frames_cannot_reopen_an_oversized_gap() {
        for order in [[1, 0, 2], [0, 2, 1]] {
            let broadcaster = history_broadcaster();
            let mut receiver = broadcaster.subscribe();
            let mut frames = [
                Some(history_frame(&broadcaster, Value::Null)),
                Some(history_frame(
                    &broadcaster,
                    json!("x".repeat(HISTORY_BUDGET)),
                )),
                Some(history_frame(&broadcaster, Value::Null)),
            ];
            let mut newest = 0;
            for index in order {
                broadcaster.broadcast_frame(frames[index].take().unwrap());
                newest = newest.max(index as u64);
                assert_eq!(receiver.try_recv().unwrap().seq, index as u64);
                assert_history_bounds(&broadcaster);
                assert_eq!(
                    broadcaster.ring_buffer.read().unwrap().newest_seq,
                    Some(newest)
                );
            }
            assert!(matches!(
                broadcaster.replay_since(Some(0)),
                ReplayPlan::ResyncRequired
            ));
            assert!(replay_sequences(&broadcaster, Some(2)).is_empty());
            for _ in 0..2 {
                broadcaster.broadcast_frame(history_frame(&broadcaster, Value::Null));
                assert_history_bounds(&broadcaster);
            }
            assert!(matches!(
                broadcaster.replay_since(Some(0)),
                ReplayPlan::ResyncRequired
            ));
            assert_eq!(replay_sequences(&broadcaster, Some(3)), vec![4]);
        }
    }

    #[tokio::test]
    async fn ninth_client_is_rejected_after_max_sse_clients() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        let mut registrations = Vec::new();

        for _ in 0..MAX_SSE_CLIENTS {
            registrations.push(
                broadcaster
                    .try_register_client(None, Vec::new())
                    .expect("registration should succeed up to max"),
            );
        }

        let result = broadcaster.try_register_client(None, Vec::new());
        assert!(matches!(
            result,
            Err(StreamRegistrationError::MaxClientsReached)
        ));
    }

    #[tokio::test]
    async fn dropping_client_guard_frees_capacity_for_new_client() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        let mut registrations = Vec::new();

        for _ in 0..MAX_SSE_CLIENTS {
            registrations.push(
                broadcaster
                    .try_register_client(None, Vec::new())
                    .expect("registration should succeed up to max"),
            );
        }

        assert!(matches!(
            broadcaster.try_register_client(None, Vec::new()),
            Err(StreamRegistrationError::MaxClientsReached)
        ));

        drop(registrations.pop());

        assert!(broadcaster.try_register_client(None, Vec::new()).is_ok());
    }

    #[tokio::test]
    async fn emit_event_injects_kind_into_payload() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        let world_model = WorldModel::default();
        let mut rx = broadcaster.subscribe();

        broadcaster.emit_event(
            "test_kind",
            serde_json::json!({ "extra": "data" }),
            &world_model,
        );

        let frame = rx.try_recv().expect("frame should be broadcast");
        assert_eq!(
            frame.payload["kind"],
            serde_json::Value::String("test_kind".to_string()),
            "payload.kind must match the passed kind"
        );
        assert!(
            frame.payload.get("eventType").is_none(),
            "legacy eventType must not be emitted"
        );
        assert_eq!(frame.lane_type, "event");
    }

    #[tokio::test]
    async fn every_outer_frame_family_uses_the_stream_schema_version() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );

        for lane in ["telemetry", "state", "event", "status"] {
            let frame =
                broadcaster.new_frame(lane, None, None, StreamSourceEpoch::default(), Value::Null);
            assert_eq!(frame.schema_version, STREAM_SCHEMA_VERSION, "{lane}");
        }
    }

    #[tokio::test]
    async fn delta_serialization_failure_uses_delta_version_and_preserves_outer_metadata() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        FORCE_DELTA_SERIALIZATION_FAILURE.store(true, Ordering::SeqCst);

        let frame = delta_payload_to_frame(
            &broadcaster,
            DcsBiosDeltaPayload {
                version: DELTA_SCHEMA_VERSION.to_string(),
                aircraft: "F-14B".to_string(),
                seq: 7,
                snapshot_seq: Some(42),
                epoch: 9,
                observed_at: Some("2026-02-15T00:00:00Z".to_string()),
                ops: vec![],
                checksum: None,
                kind: None,
            },
        );

        assert_eq!(frame.lane_type, "state");
        assert_eq!(frame.schema_version, STREAM_SCHEMA_VERSION);
        assert_eq!(frame.snapshot_seq, Some(42));
        assert_eq!(frame.observed_at.as_deref(), Some("2026-02-15T00:00:00Z"));
        assert_eq!(frame.source_epoch.dcs_bios, 9);
        assert_eq!(frame.payload["kind"], STATE_KIND_DCS_BIOS_DELTA);
        assert_eq!(frame.payload["version"], DELTA_SCHEMA_VERSION);
        assert_eq!(frame.payload["ops"], serde_json::json!([]));
        assert!(frame.payload["checksum"].is_null());
    }

    #[tokio::test]
    async fn emit_state_wraps_normalized_comms_payload() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        let mut world_model = WorldModel::default();
        let mut rx = broadcaster.subscribe();

        world_model.comms = Some(CommsState {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            },
            player: PlayerInfo {
                callsign: Some("Sniper 1-1".to_string()),
                ..Default::default()
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: Some(false),
                device_id: Some(1),
            }],
            recipients: HashMap::from([(
                "ATC".to_string(),
                HashMap::from([(
                    1001,
                    CommsRecipient {
                        id: 1001,
                        callsign: "Batumi Tower".to_string(),
                        freq: Some(251_000_000.0),
                        ..Default::default()
                    },
                )]),
            )]),
            ..Default::default()
        });

        broadcaster.emit_state(&world_model);

        let frame = rx.try_recv().expect("state frame should be broadcast");
        assert_eq!(frame.lane_type, "state");
        assert_eq!(
            frame.payload["kind"],
            serde_json::Value::String("comms".to_string()),
            "state comms frame must include kind discriminator"
        );
        assert!(frame.payload["comms"].is_object());
        assert_eq!(
            frame.payload["comms"]["mission"]["theatre"],
            serde_json::Value::String("Caucasus".to_string())
        );
        assert!(frame.payload["comms"]["recipients"]["ATC"].is_array());
    }

    #[tokio::test]
    async fn duplicate_requested_client_id_returns_typed_registration_error() {
        let broadcaster = StreamBroadcaster::new(
            Box::new(DcsBiosParser::new()),
            String::new(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );

        let _first = broadcaster
            .try_register_client(Some("client-1".to_string()), Vec::new())
            .expect("first registration should succeed");

        let result = broadcaster.try_register_client(Some("client-1".to_string()), Vec::new());

        assert!(matches!(
            result,
            Err(StreamRegistrationError::RegistrationFailed(
                SubscriptionError::DuplicateClient(ref client_id)
            )) if client_id == "client-1"
        ));
    }

    // --- Schema validation helpers (pattern from ws.rs) ---

    fn load_contract_schema(file: &str) -> serde_json::Value {
        let path = std::env::current_dir()
            .expect("test package directory")
            .join("../../contracts")
            .join(file);
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("Failed to read {}: {e}", path.display()));
        serde_json::from_str(&content)
            .unwrap_or_else(|e| panic!("Failed to parse {}: {e}", path.display()))
    }

    fn compile_stream_frame_schema() -> jsonschema::JSONSchema {
        let telemetry_sub = load_contract_schema("schemas/telemetry-payload.schema.json");
        let comms_sub = load_contract_schema("schemas/state-comms-payload.schema.json");
        let delta_sub = load_contract_schema("schemas/state-delta-payload.schema.json");
        let dcs_bios_delta = load_contract_schema("dcs-bios-delta.schema.json");
        let stream_frame = load_contract_schema("stream-frame.schema.json");

        jsonschema::JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".to_string(),
                load_contract_schema("cockpit-catalog.schema.json"),
            )
            .with_document(
                "urn:kiki:context".to_string(),
                load_contract_schema("context.schema.json"),
            )
            .with_document("urn:kiki:telemetry-payload".to_string(), telemetry_sub)
            .with_document("urn:kiki:state-comms-payload".to_string(), comms_sub)
            .with_document("urn:kiki:state-delta-payload".to_string(), delta_sub)
            .with_document("urn:kiki:dcs-bios-delta".to_string(), dcs_bios_delta)
            .should_validate_formats(true)
            .compile(&stream_frame)
            .unwrap_or_else(|e| panic!("Failed to compile stream-frame schema: {e}"))
    }

    fn assert_schema_valid(compiled: &jsonschema::JSONSchema, value: &serde_json::Value) {
        if let Err(errors) = compiled.validate(value) {
            let msgs: Vec<String> = errors
                .map(|e| format!("{} at {}", e, e.instance_path))
                .collect();
            panic!(
                "Schema validation failed:\n{}\nValue:\n{}",
                msgs.join("\n"),
                serde_json::to_string_pretty(value).unwrap_or_default()
            );
        }
    }

    fn assert_schema_invalid(compiled: &jsonschema::JSONSchema, value: &serde_json::Value) {
        assert!(
            compiled.validate(value).is_err(),
            "Expected schema validation to fail but it passed for:\n{}",
            serde_json::to_string_pretty(value).unwrap_or_default()
        );
    }

    fn make_envelope(lane_type: &str, payload: Value) -> Value {
        json!({
            "type": lane_type,
            "schema_version": "1.0.0",
            "seq": 1,
            "snapshot_seq": null,
            "observed_at": null,
            "source_epoch": { "dcs_bios": 1, "vaicom": 0, "dcs_lua": 0 },
            "payload": payload
        })
    }

    // --- Positive schema tests ---

    #[test]
    fn test_telemetry_frame_matches_stream_frame_schema() {
        let compiled = compile_stream_frame_schema();
        let world_model = WorldModel::default();
        let payload = telemetry_payload(&world_model.snapshot_v2);
        let frame = make_envelope("telemetry", payload);
        assert_schema_valid(&compiled, &frame);
    }

    #[test]
    fn test_state_comms_frame_matches_stream_frame_schema() {
        let compiled = compile_stream_frame_schema();
        let comms = CommsState {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            },
            player: PlayerInfo {
                callsign: Some("Sniper 1-1".to_string()),
                ..Default::default()
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: Some(false),
                device_id: Some(1),
            }],
            recipients: HashMap::from([(
                "ATC".to_string(),
                HashMap::from([(
                    1001,
                    CommsRecipient {
                        id: 1001,
                        callsign: "Batumi Tower".to_string(),
                        freq: Some(251_000_000.0),
                        ..Default::default()
                    },
                )]),
            )]),
            ..Default::default()
        };

        let comms_payload =
            serde_json::to_value(crate::state_contract::comms_response_data(&comms)).unwrap();
        let payload = json!({
            "kind": "comms",
            "comms": comms_payload
        });

        let frame = make_envelope("state", payload);
        assert_schema_valid(&compiled, &frame);
    }

    #[test]
    fn test_state_delta_frame_matches_stream_frame_schema() {
        let compiled = compile_stream_frame_schema();
        let delta = DcsBiosDeltaPayload {
            version: "1.0.0".to_string(),
            aircraft: "F-14B".to_string(),
            seq: 0,
            snapshot_seq: Some(1),
            epoch: 1,
            observed_at: Some("2026-02-15T00:00:00Z".to_string()),
            ops: vec![crate::subscriptions::DcsBiosDeltaOp::Upsert {
                id: "ALT_FEET".to_string(),
                value: Value::Number(serde_json::Number::from(15000)),
            }],
            checksum: None,
            kind: Some("dcs_bios_delta".to_string()),
        };

        let payload = serde_json::to_value(delta).unwrap();
        let frame = make_envelope("state", payload);
        assert_schema_valid(&compiled, &frame);
    }

    #[test]
    fn test_status_frame_matches_stream_frame_schema() {
        let compiled = compile_stream_frame_schema();
        for kind in &[
            "resync_required",
            "source_connected",
            "source_stale",
            "source_epoch_changed",
        ] {
            let payload = status_payload(kind, "dcs_bios", Some("test".to_string()));
            let frame = make_envelope("status", payload);
            assert_schema_valid(&compiled, &frame);
        }
    }

    #[test]
    fn test_event_frame_matches_stream_frame_schema() {
        let compiled = compile_stream_frame_schema();
        let payload = json!({
            "kind": "radio_message",
            "observed_at": "2026-02-15T00:00:00Z",
            "text": "Sniper 1-1, roger"
        });
        let frame = make_envelope("event", payload);
        assert_schema_valid(&compiled, &frame);
    }

    // --- Negative schema tests ---

    #[test]
    fn test_state_frame_rejects_missing_kind() {
        let compiled = compile_stream_frame_schema();
        // State payload with comms data but no kind discriminator
        let payload =
            json!({ "comms": { "mission": {}, "player": {}, "radios": [], "recipients": {} } });
        let frame = make_envelope("state", payload);
        assert_schema_invalid(&compiled, &frame);
    }

    #[test]
    fn test_state_frame_rejects_unknown_kind() {
        let compiled = compile_stream_frame_schema();
        let payload = json!({ "kind": "unknown_type", "comms": null });
        let frame = make_envelope("state", payload);
        assert_schema_invalid(&compiled, &frame);
    }

    #[test]
    fn test_state_frame_rejects_delta_without_kind() {
        let compiled = compile_stream_frame_schema();
        // Delta-shaped payload (version, aircraft, ops) but no kind discriminator
        let payload = json!({
            "version": "1.0.0",
            "aircraft": "F-14B",
            "seq": 0,
            "snapshot_seq": 1,
            "epoch": 1,
            "observed_at": "2026-02-15T00:00:00Z",
            "ops": [{ "op": "upsert", "id": "ALT_FEET", "value": 15000 }],
            "checksum": null
        });
        let frame = make_envelope("state", payload);
        assert_schema_invalid(&compiled, &frame);
    }

    #[test]
    fn test_status_frame_rejects_invalid_date_time_format() {
        let compiled = compile_stream_frame_schema();
        let mut frame = make_envelope(
            "status",
            status_payload("source_connected", "dcs_bios", Some("test".to_string())),
        );
        frame["observed_at"] = Value::String("not-a-date".to_string());
        assert_schema_invalid(&compiled, &frame);
    }

    #[test]
    fn test_telemetry_frame_rejects_extra_top_level_field() {
        let compiled = compile_stream_frame_schema();
        let world_model = WorldModel::default();
        let mut payload = telemetry_payload(&world_model.snapshot_v2);
        payload["bogus_extra_field"] = Value::String("should fail".to_string());
        let frame = make_envelope("telemetry", payload);
        assert_schema_invalid(&compiled, &frame);
    }

    #[test]
    fn test_dcs_lua_epoch_tracked() {
        let mut world_model = WorldModel::default();

        let dcs_lua_status = SourceStatus {
            connected: true,
            stale: false,
            epoch: 42,
            last_seen_at: Some(Instant::now()),
            stale_threshold: None,
        };
        world_model
            .sources
            .insert(SOURCE_DCS_LUA.to_string(), dcs_lua_status);

        let epoch = source_epoch_from_sources(&world_model.sources);
        assert_eq!(
            epoch.dcs_lua, 42,
            "dcs_lua epoch should be 42, not hardcoded 0"
        );

        let signals = source_signals(&world_model);
        let dcs_lua_signal = signals
            .iter()
            .find(|(name, _)| *name == SOURCE_DCS_LUA)
            .map(|(_, signal)| signal)
            .expect("dcs_lua signal should exist");

        assert!(
            dcs_lua_signal.connected,
            "dcs_lua should be connected, not hardcoded false"
        );
        assert!(
            !dcs_lua_signal.stale,
            "dcs_lua should not be stale, not hardcoded true"
        );
        assert_eq!(
            dcs_lua_signal.epoch, 42,
            "dcs_lua signal epoch should be 42, not hardcoded 0"
        );
    }
}
