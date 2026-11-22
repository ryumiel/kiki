use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use futures_util::{SinkExt, StreamExt};
use log::{error, info, warn};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot, RwLock};
use tokio_tungstenite::tungstenite::Message;

use kiki_core::config_registry::NetworkConfig;
use kiki_core::contracts::CONTRACT_VERSION;

use super::CoreRuntime;
use super::{
    AudioAbortReason, AudioPlaybackSink, AudioRoute, AudioTerminal, AudioTerminalSnapshot,
};
use kiki_dcs::transport::binary_audio::{decode_owned, OwnedAudioFrame, MAX_SAFE_INTEGER};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;

pub async fn run_audio_ws_server(
    runtime: Arc<RwLock<CoreRuntime>>,
    mut shutdown: broadcast::Receiver<()>,
    rio_audio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    audio_ws_bound: Arc<AtomicBool>,
    // Explicitly `send(())` after the bind attempt resolves — success or
    // failure — so the control WS's startup barrier observes `Ok(())` and
    // proceeds. The payload is unit because we only need the "resolved"
    // edge; `audio_ws_bound` already carries the result state.
    //
    // Note on drop semantics: if we returned without ever calling
    // `send(())` and let the sender drop, the receiver would resolve with
    // `Err(RecvError)`, NOT a successful signal. `run_ws_server` treats
    // that as a coordination failure and falls through with a `warn!`.
    // That is a safety net, not the happy path: we still signal
    // explicitly on every return below so the common case is `Ok(())`.
    bind_resolved: oneshot::Sender<()>,
    network: Arc<NetworkConfig>,
) {
    // `ScopeGuard`-style resolver: move the sender into an `Option` and
    // take it at each resolution point so `signal_resolved(...)` is
    // idempotent (subsequent calls no-op) and every early return is a
    // single-line reminder to signal the barrier before leaving.
    let mut bind_resolved = Some(bind_resolved);
    let signal_resolved = |tx: &mut Option<oneshot::Sender<()>>| {
        if let Some(sender) = tx.take() {
            // send() returns Err only if the receiver has already been
            // dropped; the control WS only drops it after clearing its
            // own startup barrier, so a failure here is harmless.
            let _ = sender.send(());
        }
    };

    let addr: SocketAddr = match format!("{}:{}", network.bind_host, network.audio_ws_port).parse()
    {
        Ok(a) => a,
        Err(e) => {
            error!(
                "Invalid audio WS address '{}:{}': {}. Dedicated audio IPC disabled.",
                network.bind_host, network.audio_ws_port, e
            );
            signal_resolved(&mut bind_resolved);
            return;
        }
    };

    if !addr.ip().is_loopback() {
        warn!(
            "Binding audio WS to non-loopback address {}. The server will be accessible from the network.",
            addr
        );
    }

    let listener = match TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            error!(
                "Failed to bind audio WS: {}. Dedicated audio IPC disabled.",
                e
            );
            signal_resolved(&mut bind_resolved);
            return;
        }
    };

    audio_ws_bound.store(true, Ordering::SeqCst);
    info!("Audio WS server listening on ws://{}", addr);
    signal_resolved(&mut bind_resolved);

    let mut connections = tokio::task::JoinSet::new();
    loop {
        let connection_shutdown = shutdown.resubscribe();
        tokio::select! {
            biased;
            _ = shutdown.recv() => break,
            Some(result) = connections.join_next() => {
                if let Err(error) = result {
                    log::warn!("Audio WS connection task failed: {error}");
                }
            }
            result = listener.accept() => {
                match result {
                    Ok((stream, peer)) => {
                        if rio_audio_connected.compare_exchange(
                            false, true, Ordering::SeqCst, Ordering::SeqCst
                        ).is_err() {
                            warn!("Rejecting audio client from {}: another audio connection is active", peer);
                            drop(stream);
                            continue;
                        }
                        info!("Audio client connected from {}", peer);
                        let rt = runtime.clone();
                        let audio_flag = rio_audio_connected.clone();
                        let token = expected_token.clone();
                        connections.spawn(async move {
                            handle_audio_connection(
                                stream,
                                rt,
                                audio_flag,
                                token,
                                connection_shutdown,
                            )
                            .await;
                        });
                    }
                    Err(e) => {
                        error!("Audio WS accept error: {}", e);
                    }
                }
            }
        }
    }
    info!("Shutting down Audio WS server.");
    drop(listener);
    while let Some(result) = connections.join_next().await {
        if let Err(error) = result {
            log::warn!("Audio WS connection task failed: {error}");
        }
    }

    audio_ws_bound.store(false, Ordering::SeqCst);
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AudioHandshake {
    #[serde(rename = "type")]
    kind: String,
    version: String,
    role: String,
    audio_output_version: u8,
    #[serde(default, deserialize_with = "deserialize_present_token")]
    auth_token: Option<String>,
}

fn deserialize_present_token<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    <String as serde::Deserialize>::deserialize(deserializer).map(Some)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Heartbeat {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    connection_id: String,
    nonce: u64,
}

struct Record {
    owner: Option<u64>,
    samples: u64,
    open: bool,
    begun: Instant,
    final_pending: bool,
    final_queued: bool,
    terminal_queued: bool,
    unavailable: bool,
}

const AUDIO_ADMISSION_CLOSED: &str = "headless audio admission closed";

struct Registry {
    records: BTreeMap<u64, Record>,
    last: u64,
    retired: u64,
    sink: Option<Arc<dyn AudioPlaybackSink>>,
    route: Option<AudioRoute>,
    admission: Option<crate::application::HeadlessAdmission>,
}

impl Registry {
    fn route_lost(&self) -> bool {
        route_changed(self.route, self.sink.as_ref().and_then(|sink| sink.route()))
    }
    fn new(sink: Option<Arc<dyn AudioPlaybackSink>>) -> Self {
        let route = sink.as_ref().and_then(|sink| sink.route());
        Self {
            records: BTreeMap::new(),
            last: 0,
            retired: 0,
            sink,
            route,
            admission: None,
        }
    }
    fn abort_record(
        sink: &Option<Arc<dyn AudioPlaybackSink>>,
        record: &mut Record,
        reason: AudioAbortReason,
    ) {
        record.open = false;
        if let (Some(sink), Some(owner)) = (sink, record.owner) {
            sink.abort(owner, reason);
        }
    }
    fn abort_all(&mut self, reason: AudioAbortReason) {
        for record in self.records.values_mut() {
            Self::abort_record(&self.sink, record, reason);
        }
    }
    fn apply(&mut self, frame: OwnedAudioFrame) -> Result<(), &'static str> {
        let seq = frame.output_seq;
        // A device swap can terminalize a lease independently of the socket.
        // Observe that before classifying later operations or admitting Begin.
        if let Some(sink) = &self.sink {
            for record in self.records.values_mut() {
                if record
                    .owner
                    .is_some_and(|owner| sink.terminal(owner).is_some())
                {
                    record.open = false;
                }
            }
        }
        if frame.operation == 4 {
            if seq > self.last {
                return Err("retirement beyond last owner");
            }
            self.retired = self.retired.max(seq);
            for (_, record) in self.records.range_mut(..=seq) {
                Self::abort_record(&self.sink, record, AudioAbortReason::Interrupted);
            }
            return Ok(());
        }
        if seq <= self.last && !self.records.contains_key(&seq) {
            return Ok(());
        }
        if frame.operation == 1 {
            if seq <= self.last {
                return Ok(());
            }
            if seq != self.last + 1 || self.records.values().any(|r| r.open) {
                return Err("nonconsecutive or overlapping owner");
            }
            if self.records.len() >= 1024 {
                return Err("owner capacity exhausted");
            }
            if self
                .admission
                .as_ref()
                .is_some_and(|gate| !gate.allows_work())
            {
                return Err(AUDIO_ADMISSION_CLOSED);
            }
            let owner = match &self.sink {
                Some(sink) => Some(sink.begin().map_err(|error| {
                    error!("owned playback admission failed: {error:?}");
                    "playback admission failed"
                })?),
                None => None,
            };
            // A successful Begin is still in this handler's custody.
            // Acknowledge handback against the same owner gate before
            // exposing the lease to later PCM frames.
            if self
                .admission
                .as_ref()
                .is_some_and(|gate| !gate.allows_work())
            {
                if let (Some(sink), Some(owner)) = (&self.sink, owner) {
                    sink.abort(owner, AudioAbortReason::Shutdown);
                    sink.release(owner);
                }
                return Err(AUDIO_ADMISSION_CLOSED);
            }
            self.last = seq;
            self.records.insert(
                seq,
                Record {
                    owner,
                    samples: 0,
                    open: owner.is_some(),
                    begun: Instant::now(),
                    final_pending: false,
                    final_queued: false,
                    terminal_queued: false,
                    unavailable: owner.is_none(),
                },
            );
            return Ok(());
        }
        if seq > self.last {
            return Err("future owner");
        }
        let record = self.records.get_mut(&seq).expect("known record");
        if frame.operation == 5 {
            let reason = if frame.payload[0] == 1 {
                AudioAbortReason::Interrupted
            } else {
                AudioAbortReason::Incomplete
            };
            Self::abort_record(&self.sink, record, reason);
            return Ok(());
        }
        if !record.open {
            return Ok(());
        }
        if frame.source_offset != record.samples {
            return Err("source offset mismatch");
        }
        let sink = self.sink.as_ref().expect("open owner has sink");
        let owner = record.owner.expect("open owner has lease");
        match frame.operation {
            2 => {
                let next = record
                    .samples
                    .checked_add((frame.payload.len() / 2) as u64)
                    .filter(|n| *n <= MAX_SAFE_INTEGER)
                    .ok_or("sample count overflow")?;
                sink.write_samples(owner, &frame.payload)
                    .map_err(|_| "playback write failed")?;
                record.samples = next;
            }
            3 => {
                // Count is stored before the writer can expose the End marker.
                sink.finish(owner).map_err(|error| {
                    error!("owned playback finalization failed: {error:?}");
                    "playback finalization failed"
                })?;
                record.open = false;
                record.final_pending = true;
            }
            _ => return Err("unexpected operation"),
        }
        Ok(())
    }
    fn terminal(&self, record: &Record) -> Option<AudioTerminal> {
        if record.unavailable {
            return Some(AudioTerminal::Aborted(AudioAbortReason::DeviceReset));
        }
        self.sink.as_ref()?.terminal(record.owner?)
    }
    fn terminal_snapshot(&self, record: &Record) -> Option<AudioTerminalSnapshot> {
        if record.unavailable {
            return Some(AudioTerminalSnapshot {
                outcome: AudioTerminal::Aborted(AudioAbortReason::DeviceReset),
                checkpoint: None,
            });
        }
        self.sink.as_ref()?.terminal_snapshot(record.owner?)
    }
    fn route_trusted(&self) -> bool {
        match (self.route, self.sink.as_ref().and_then(|sink| sink.route())) {
            (Some(captured), Some(current)) => {
                captured == current && captured.healthy && captured.trusted
            }
            _ => false,
        }
    }
    fn release_all(&mut self) {
        if let Some(sink) = &self.sink {
            for record in self.records.values() {
                if let Some(owner) = record.owner {
                    sink.release(owner);
                }
            }
        }
        self.records.clear();
    }
    fn check_timeouts(&mut self, now: Instant, progress: &mut u64, last_progress: &mut Instant) {
        for record in self.records.values_mut() {
            if record.open && now.duration_since(record.begun) >= Duration::from_secs(360) {
                Self::abort_record(&self.sink, record, AudioAbortReason::DeliveryTimeout);
            }
        }
        let current = self.sink.as_ref().map_or(0, |sink| sink.progress());
        if current != *progress {
            *progress = current;
            *last_progress = now;
        }
        let pending = self.sink.as_ref().map_or(0, |sink| sink.pending());
        let live_output = self.records.values().any(|record| {
            self.terminal(record).is_none()
                && record.owner.is_some_and(|owner| {
                    self.sink
                        .as_ref()
                        .is_some_and(|sink| sink.has_output(owner))
                })
        });
        if pending == 0 || !live_output {
            *last_progress = now;
        }
        if now.duration_since(*last_progress) >= Duration::from_secs(10) {
            self.abort_all(AudioAbortReason::DeviceStalled);
            *last_progress = now;
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Ack {
    Final(u64),
    Terminal(u64),
    Pong(u64),
}
#[derive(Debug)]
struct Outbound {
    text: String,
    ack: Option<Ack>,
}

fn acknowledge_pong(pending: &mut Option<u64>, nonce: u64) {
    if *pending == Some(nonce) {
        *pending = None;
    }
}

fn route_changed(captured: Option<AudioRoute>, current: Option<AudioRoute>) -> bool {
    match (captured, current) {
        (Some(old), Some(new)) => {
            old.id != new.id || (old.healthy && !new.healthy) || (old.trusted && !new.trusted)
        }
        (Some(_), None) => true,
        _ => false,
    }
}

async fn run_writer<S>(
    mut write: S,
    mut normal_rx: mpsc::Receiver<Outbound>,
    mut pong_rx: mpsc::Receiver<Outbound>,
    ack_tx: mpsc::Sender<Ack>,
    failed_tx: mpsc::Sender<()>,
    route_guard: Option<(Arc<dyn AudioPlaybackSink>, AudioRoute)>,
) where
    S: futures_util::Sink<Message> + Unpin,
{
    let mut last_was_pong = false;
    loop {
        let (next, is_pong) = if last_was_pong {
            tokio::select! { biased;
                item = normal_rx.recv() => (item, false),
                item = pong_rx.recv() => (item, true),
            }
        } else {
            tokio::select! { biased;
                item = pong_rx.recv() => (item, true),
                item = normal_rx.recv() => (item, false),
            }
        };
        let Some(item) = next else { break };
        let mut message = Some(Message::Text(item.text));
        let send = std::future::poll_fn(|cx| {
            let route_lost = || {
                route_guard
                    .as_ref()
                    .is_some_and(|(sink, captured)| route_changed(Some(*captured), sink.route()))
            };
            if route_lost() {
                return std::task::Poll::Ready(Err(()));
            }
            if message.is_some() {
                match std::pin::Pin::new(&mut write).poll_ready(cx) {
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                    std::task::Poll::Ready(Err(_)) => return std::task::Poll::Ready(Err(())),
                    std::task::Poll::Ready(Ok(())) => {}
                }
                // Readiness may have suspended while the captured route was revoked.
                if route_lost() {
                    return std::task::Poll::Ready(Err(()));
                }
                if std::pin::Pin::new(&mut write)
                    .start_send(message.take().expect("message not yet sent"))
                    .is_err()
                {
                    return std::task::Poll::Ready(Err(()));
                }
            }
            if route_lost() {
                return std::task::Poll::Ready(Err(()));
            }
            match std::pin::Pin::new(&mut write).poll_flush(cx) {
                std::task::Poll::Pending => std::task::Poll::Pending,
                std::task::Poll::Ready(Err(_)) => std::task::Poll::Ready(Err(())),
                std::task::Poll::Ready(Ok(())) if route_lost() => std::task::Poll::Ready(Err(())),
                std::task::Poll::Ready(Ok(())) => std::task::Poll::Ready(Ok(())),
            }
        });
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), send).await,
            Ok(Ok(()))
        ) {
            let _ = failed_tx.send(()).await;
            break;
        }
        if let Some(ack) = item.ack {
            if ack_tx.send(ack).await.is_err() {
                break;
            }
        }
        last_was_pong = is_pong;
    }
}

fn checkpoint_wire(samples: u64, checkpoint: Option<u64>, trusted: bool) -> Option<u64> {
    checkpoint
        .filter(|value| trusted && *value > 0 && *value <= samples && *value <= MAX_SAFE_INTEGER)
}

fn terminal_wire(terminal: AudioTerminal) -> (&'static str, &'static str) {
    match terminal {
        AudioTerminal::Drained => ("drained", "completed"),
        AudioTerminal::Aborted(reason) => (
            "aborted",
            match reason {
                AudioAbortReason::Interrupted => "interrupted",
                AudioAbortReason::Incomplete => "incomplete",
                AudioAbortReason::TransportLost => "transport_lost",
                AudioAbortReason::DeviceReset => "device_reset",
                AudioAbortReason::DeviceStalled => "device_stalled",
                AudioAbortReason::DeliveryTimeout => "delivery_timeout",
                AudioAbortReason::ProtocolError => "protocol_error",
                AudioAbortReason::Shutdown => "shutdown",
            },
        ),
    }
}

async fn handle_audio_connection(
    stream: tokio::net::TcpStream,
    runtime: Arc<RwLock<CoreRuntime>>,
    rio_audio_connected: Arc<AtomicBool>,
    expected_token: Option<Arc<str>>,
    mut shutdown: broadcast::Receiver<()>,
) {
    let ws_config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig {
        max_message_size: Some(256 * 1024),
        max_frame_size: Some(256 * 1024),
        ..Default::default()
    };
    let setup = async {
        let mut ws = tokio_tungstenite::accept_async_with_config(stream, Some(ws_config))
            .await
            .map_err(|_| ())?;
        let text = match ws.next().await {
            Some(Ok(Message::Text(text))) => text,
            _ => return Err(()),
        };
        validate_audio_handshake(&text, &expected_token).map_err(|_| ())?;
        let (sink, admission) = {
            let runtime = runtime.read().await;
            (runtime.audio_playback(), runtime.headless_admission.clone())
        };
        let connection_id = uuid::Uuid::new_v4().to_string();
        let ready =
            serde_json::json!({"type":"audio_ready","version":1,"connection_id":connection_id});
        ws.send(Message::Text(ready.to_string()))
            .await
            .map_err(|_| ())?;
        Ok::<_, ()>((ws, connection_id, sink, admission))
    };
    let setup = tokio::select! {
        biased;
        _ = shutdown.recv() => None,
        result = tokio::time::timeout(Duration::from_secs(10), setup) => result.ok(),
    };
    let (ws, connection_id, sink, admission) = match setup {
        Some(Ok(value)) => value,
        _ => {
            rio_audio_connected.store(false, Ordering::SeqCst);
            return;
        }
    };
    let mut registry = Registry::new(sink);
    registry.admission = admission;
    let (write, mut read) = ws.split();
    let (normal_tx, normal_rx) = mpsc::channel::<Outbound>(8);
    let (pong_tx, pong_rx) = mpsc::channel::<Outbound>(1);
    let (ack_tx, mut ack_rx) = mpsc::channel::<Ack>(16);
    let (failed_tx, mut failed_rx) = mpsc::channel::<()>(1);
    let route_guard = registry.sink.clone().zip(registry.route);
    let writer = tokio::spawn(run_writer(
        write,
        normal_rx,
        pong_rx,
        ack_tx,
        failed_tx,
        route_guard,
    ));
    let mut tick = tokio::time::interval(Duration::from_millis(25));
    let mut last_ping = Instant::now();
    let mut nonce = 0u64;
    let mut outstanding: Option<(u64, Instant)> = None;
    let mut peer_nonce = 0u64;
    let mut pong_pending: Option<u64> = None;
    let mut last_progress = Instant::now();
    let mut progress = registry.sink.as_ref().map_or(0, |sink| sink.progress());
    let mut close_reason = AudioAbortReason::TransportLost;
    loop {
        tokio::select! {
            msg = read.next() => match msg {
                Some(Ok(Message::Binary(bytes))) => {
                    match decode_owned(&bytes)
                        .map_err(|_| "invalid audio frame")
                        .and_then(|frame| registry.apply(frame))
                    {
                        Ok(()) => {}
                        Err(AUDIO_ADMISSION_CLOSED) => {
                            close_reason = AudioAbortReason::Shutdown;
                            break;
                        }
                        Err(_) => {
                            close_reason = AudioAbortReason::ProtocolError;
                            break;
                        }
                    }
                }
                Some(Ok(Message::Text(text))) => {
                    let Ok(hb) = serde_json::from_str::<Heartbeat>(&text) else { close_reason = AudioAbortReason::ProtocolError; break; };
                    if hb.version != 1 || hb.connection_id != connection_id || hb.nonce == 0 || hb.nonce > MAX_SAFE_INTEGER {
                        close_reason = AudioAbortReason::ProtocolError; break;
                    }
                    match hb.kind.as_str() {
                        "audio_ping" if hb.nonce > peer_nonce => {
                            peer_nonce = hb.nonce;
                            let text = serde_json::json!({"type":"audio_pong","version":1,"connection_id":connection_id,"nonce":hb.nonce}).to_string();
                            if pong_tx.try_send(Outbound { text, ack: Some(Ack::Pong(hb.nonce)) }).is_err() { break; }
                            pong_pending = Some(hb.nonce);
                        }
                        "audio_pong" if outstanding.is_some_and(|(sent, _)| sent == hb.nonce) => { outstanding = None; }
                        _ => { close_reason = AudioAbortReason::ProtocolError; break; }
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                _ => {}
            },
            Some(ack) = ack_rx.recv() => match ack {
                Ack::Pong(nonce) => acknowledge_pong(&mut pong_pending, nonce),
                Ack::Final(seq) => if let Some(record) = registry.records.get_mut(&seq) { record.final_pending = false; record.final_queued = false; },
                Ack::Terminal(seq) => if let Some(record) = registry.records.remove(&seq) {
                    if let (Some(sink), Some(owner)) = (&registry.sink, record.owner) { sink.release(owner); }
                },
            },
            _ = failed_rx.recv() => break,
            _ = shutdown.recv() => { close_reason = AudioAbortReason::Shutdown; break; },
            _ = tick.tick() => {
                let now = Instant::now();
                if outstanding.is_some_and(|(_, at)| now.duration_since(at) >= Duration::from_secs(5)) { break; }
                if outstanding.is_none() && now.duration_since(last_ping) >= Duration::from_secs(2) {
                    if nonce == MAX_SAFE_INTEGER { break; }
                    nonce += 1;
                    let text = serde_json::json!({"type":"audio_ping","version":1,"connection_id":connection_id,"nonce":nonce}).to_string();
                    if normal_tx.try_send(Outbound { text, ack: None }).is_ok() { outstanding = Some((nonce, now)); last_ping = now; }
                }
                if registry.route_lost() { close_reason = AudioAbortReason::DeviceReset; break; }
                registry.check_timeouts(now, &mut progress, &mut last_progress);
                let mut messages = Vec::new();
                for (&seq, record) in &registry.records {
                    if record.final_pending && !record.final_queued {
                        messages.push((seq, true, serde_json::json!({"type":"audio_final_received","version":1,"connection_id":connection_id,"output_seq":seq,"source_samples":record.samples}).to_string()));
                    } else if !record.final_pending && !record.terminal_queued {
                        if let Some(snapshot) = registry.terminal_snapshot(record) {
                            let (outcome, reason) = terminal_wire(snapshot.outcome);
                            let mut value = serde_json::json!({"type":"audio_terminal","version":1,"connection_id":connection_id,"output_seq":seq,"source_samples":record.samples,"outcome":outcome,"reason":reason});
                            if let Some(checkpoint) = checkpoint_wire(record.samples, snapshot.checkpoint, registry.route_trusted()) {
                                value["playback_checkpoint_source_samples"] = checkpoint.into();
                            }
                            messages.push((seq, false, value.to_string()));
                        }
                    }
                }
                for (seq, final_receipt, text) in messages {
                    let ack = if final_receipt { Ack::Final(seq) } else { Ack::Terminal(seq) };
                    if normal_tx.try_send(Outbound { text, ack: Some(ack) }).is_err() { break; }
                    let record = registry.records.get_mut(&seq).expect("record retained until ack");
                    if final_receipt { record.final_queued = true; } else { record.terminal_queued = true; }
                }
            }
        }
    }
    registry.abort_all(close_reason);
    registry.release_all();
    writer.abort();
    let _ = writer.await;
    rio_audio_connected.store(false, Ordering::SeqCst);
}

const MAX_AUDIO_HANDSHAKE_BYTES: usize = 4096;
fn validate_audio_handshake(
    text: &str,
    expected_token: &Option<Arc<str>>,
) -> Result<(), &'static str> {
    if text.len() > MAX_AUDIO_HANDSHAKE_BYTES {
        return Err("handshake too large");
    }
    let handshake: AudioHandshake = serde_json::from_str(text).map_err(|_| "invalid handshake")?;
    if handshake.kind != "handshake" {
        return Err("expected handshake message");
    }
    if handshake.version != CONTRACT_VERSION {
        return Err("version mismatch");
    }
    if handshake.role != "rio_audio" {
        return Err("expected role rio_audio");
    }
    if handshake.audio_output_version != 1 {
        return Err("audio version mismatch");
    }
    if handshake
        .auth_token
        .as_ref()
        .is_some_and(|token| token.is_empty())
    {
        return Err("invalid auth token");
    }
    if let Some(expected) = expected_token {
        if !kiki_core::ipc_token::verify_token(
            expected,
            handshake.auth_token.as_deref().unwrap_or(""),
        ) {
            return Err("invalid auth token");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    // `super::*;` already re-exports `CoreRuntime`, `CONTRACT_VERSION`,
    // `NetworkConfig`, the logging macros, and the atomic/sync types used
    // by the parent. Only pull in symbols that the parent does not.
    use super::*;
    use kiki_core::contracts::OverlayPayload;
    use tokio::sync::{mpsc, oneshot};

    #[test]
    fn loss_of_trust_invalidates_captured_route_before_send() {
        let captured = AudioRoute {
            id: 1,
            healthy: true,
            trusted: true,
        };
        let current = AudioRoute {
            trusted: false,
            ..captured
        };
        assert!(route_changed(Some(captured), Some(current)));
    }

    #[test]
    fn terminal_checkpoint_requires_trusted_route_and_accepted_bound() {
        assert_eq!(checkpoint_wire(24_000, Some(12_000), true), Some(12_000));
        assert_eq!(checkpoint_wire(24_000, Some(24_001), true), None);
        assert_eq!(checkpoint_wire(24_000, Some(12_000), false), None);
        assert_eq!(checkpoint_wire(24_000, None, true), None);
    }

    #[cfg(all(feature = "audio-hardware", windows))]
    #[test]
    fn successor_route_cannot_rescue_captured_socket() {
        use crate::audio::{AudioMixer, MixerHandle};
        let (_old_mixer, writer) = AudioMixer::new_test(24_000);
        let handle = Arc::new(MixerHandle::new(writer));
        let registry = Registry::new(Some(handle.clone()));
        let (_new_mixer, writer) = AudioMixer::new_test(24_000);
        handle.swap_state(writer);
        assert!(registry.route_lost());
        assert!(!registry.route_trusted());
    }

    #[cfg(all(feature = "audio-hardware", windows))]
    #[test]
    fn reconnect_on_same_unhealthy_route_does_not_repeat_loss() {
        use crate::audio::{AudioLane, AudioMixer, MixerHandle};
        let (mixer, writer) = AudioMixer::new_test(24_000);
        mixer.set_volume(AudioLane::Rio, 0.0);
        let sink: Arc<dyn AudioPlaybackSink> = Arc::new(MixerHandle::new(writer));
        let registry = Registry::new(Some(sink));
        assert!(!registry.route_lost());
        assert!(!registry.route_trusted());
    }

    #[cfg(all(feature = "audio-hardware", windows))]
    #[test]
    fn captured_route_loss_is_observed_after_owner_release() {
        use crate::audio::{AudioLane, AudioMixer, MixerHandle};
        let (mixer, writer) = AudioMixer::new_test(24_000);
        let sink: Arc<dyn AudioPlaybackSink> = Arc::new(MixerHandle::new(writer));
        let registry = Registry::new(Some(sink.clone()));
        let owner = sink.begin().unwrap();
        sink.finish(owner).unwrap();
        mixer.mix_for_test(1);
        assert_eq!(sink.terminal(owner), Some(AudioTerminal::Drained));
        sink.release(owner);
        assert!(sink.terminal(owner).is_none());
        assert!(!registry.route_lost());
        mixer.set_volume(AudioLane::Rio, 0.0);
        assert!(registry.route_lost());
    }

    #[cfg(feature = "audio-hardware")]
    fn registry_with_mixer() -> (Registry, crate::audio::AudioMixer) {
        let (mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(writer));
        (Registry::new(Some(sink)), mixer)
    }

    fn frame(
        operation: u8,
        output_seq: u64,
        source_offset: u64,
        payload: Vec<u8>,
    ) -> OwnedAudioFrame {
        OwnedAudioFrame {
            operation,
            output_seq,
            source_offset,
            sample_rate: if operation <= 3 { 24_000 } else { 0 },
            payload,
        }
    }

    #[test]
    fn delayed_pong_ack_does_not_clear_a_newer_pending_pong() {
        let mut pending = Some(2);
        acknowledge_pong(&mut pending, 1);
        assert_eq!(pending, Some(2));
        acknowledge_pong(&mut pending, 2);
        assert_eq!(pending, None);
    }

    #[tokio::test]
    async fn application_audio_retires_owner_when_quit_wins_during_begin() {
        type Quit = Box<dyn FnOnce() + Send>;
        #[derive(Default)]
        struct Sink {
            quit: std::sync::Mutex<Option<Quit>>,
            outcomes: std::sync::Mutex<Vec<(&'static str, u64)>>,
        }
        impl AudioPlaybackSink for Sink {
            fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
                // Run the owner's Quit between the precheck and the return
                // of the newly acquired playback lease.
                self.quit.lock().unwrap().take().unwrap()();
                Ok(7)
            }
            fn abort(&self, owner: u64, reason: AudioAbortReason) {
                assert_eq!(reason, AudioAbortReason::Shutdown);
                self.outcomes.lock().unwrap().push(("abort", owner));
            }
            fn release(&self, owner: u64) {
                self.outcomes.lock().unwrap().push(("release", owner));
            }
            fn write_samples(&self, _: u64, _: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
                Ok(())
            }
            fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
                Ok(())
            }
            fn terminal(&self, _: u64) -> Option<AudioTerminal> {
                None
            }
            fn progress(&self) -> u64 {
                0
            }
            fn pending(&self) -> u64 {
                0
            }
            fn has_output(&self, _: u64) -> bool {
                false
            }
        }
        let (admission, quit) = crate::application::HeadlessAdmission::ready_for_test();
        let sink = Arc::new(Sink::default());
        *sink.quit.lock().unwrap() = Some(Box::new(quit));
        let mut registry = Registry::new(Some(sink.clone()));
        registry.admission = Some(admission);
        assert_eq!(
            registry.apply(frame(1, 1, 0, vec![])),
            Err(AUDIO_ADMISSION_CLOSED)
        );
        assert!(registry.records.is_empty());
        assert_eq!(
            *sink.outcomes.lock().unwrap(),
            [("abort", 7), ("release", 7)]
        );
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn application_retiring_audio_refuses_a_new_owner() {
        let admission = crate::application::HeadlessAdmission::retiring_for_test();
        assert!(!admission.allows_work());
        let (mut registry, _mixer) = registry_with_mixer();
        registry.admission = Some(admission);
        assert_eq!(
            registry.apply(frame(1, 1, 0, vec![])),
            Err(AUDIO_ADMISSION_CLOSED)
        );
        assert!(registry.records.is_empty());
    }

    #[test]
    fn absent_device_aborts_without_claiming_callback_drain() {
        let mut registry = Registry::new(None);
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(2, 1, 0, vec![0, 1])).unwrap();
        registry.apply(frame(3, 1, 1, vec![])).unwrap();
        assert_eq!(
            registry.terminal(&registry.records[&1]),
            Some(AudioTerminal::Aborted(AudioAbortReason::DeviceReset))
        );
        assert!(!registry.records[&1].final_pending);
    }

    struct TestRoute(Arc<AtomicBool>);
    impl AudioPlaybackSink for TestRoute {
        fn route(&self) -> Option<AudioRoute> {
            let healthy = self.0.load(Ordering::SeqCst);
            Some(AudioRoute {
                id: 1,
                healthy,
                trusted: healthy,
            })
        }
        fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
            Ok(1)
        }
        fn write_samples(&self, _: u64, _: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
            Ok(())
        }
        fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
            Ok(())
        }
        fn abort(&self, _: u64, _: AudioAbortReason) {}
        fn terminal(&self, _: u64) -> Option<AudioTerminal> {
            None
        }
        fn release(&self, _: u64) {}
        fn progress(&self) -> u64 {
            0
        }
        fn pending(&self) -> u64 {
            0
        }
        fn has_output(&self, _: u64) -> bool {
            false
        }
    }

    struct ControlledWrite {
        ready: Arc<AtomicBool>,
        flush: Arc<AtomicBool>,
        ready_polled: Arc<AtomicBool>,
        flush_polled: Arc<AtomicBool>,
        accepted: Arc<std::sync::atomic::AtomicUsize>,
        waker: Arc<futures_util::task::AtomicWaker>,
    }
    impl futures_util::Sink<Message> for ControlledWrite {
        type Error = ();
        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), ()>> {
            self.ready_polled.store(true, Ordering::SeqCst);
            self.waker.register(cx.waker());
            if self.ready.load(Ordering::SeqCst) {
                std::task::Poll::Ready(Ok(()))
            } else {
                std::task::Poll::Pending
            }
        }
        fn start_send(self: std::pin::Pin<&mut Self>, _: Message) -> Result<(), ()> {
            self.accepted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), ()>> {
            self.flush_polled.store(true, Ordering::SeqCst);
            self.waker.register(cx.waker());
            if self.flush.load(Ordering::SeqCst) {
                std::task::Poll::Ready(Ok(()))
            } else {
                std::task::Poll::Pending
            }
        }
        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), ()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn writer_rechecks_route_after_readiness_and_while_flushing() {
        for block_flush in [false, true] {
            let healthy = Arc::new(AtomicBool::new(true));
            let route: Arc<dyn AudioPlaybackSink> = Arc::new(TestRoute(healthy.clone()));
            let captured = route.route().unwrap();
            let ready = Arc::new(AtomicBool::new(block_flush));
            let flush = Arc::new(AtomicBool::new(!block_flush));
            let ready_polled = Arc::new(AtomicBool::new(false));
            let flush_polled = Arc::new(AtomicBool::new(false));
            let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let waker = Arc::new(futures_util::task::AtomicWaker::new());
            let writer_sink = ControlledWrite {
                ready: ready.clone(),
                flush: flush.clone(),
                ready_polled: ready_polled.clone(),
                flush_polled: flush_polled.clone(),
                accepted: accepted.clone(),
                waker: waker.clone(),
            };
            let (normal_tx, normal_rx) = mpsc::channel(1);
            let (_pong_tx, pong_rx) = mpsc::channel(1);
            let (ack_tx, mut ack_rx) = mpsc::channel(1);
            let (failed_tx, mut failed_rx) = mpsc::channel(1);
            normal_tx
                .send(Outbound {
                    text: "terminal".into(),
                    ack: Some(Ack::Terminal(1)),
                })
                .await
                .unwrap();
            let writer = tokio::spawn(run_writer(
                writer_sink,
                normal_rx,
                pong_rx,
                ack_tx,
                failed_tx,
                Some((route, captured)),
            ));
            tokio::time::timeout(Duration::from_secs(2), async {
                while !if block_flush {
                    flush_polled.load(Ordering::SeqCst)
                } else {
                    ready_polled.load(Ordering::SeqCst)
                } {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            healthy.store(false, Ordering::SeqCst);
            ready.store(true, Ordering::SeqCst);
            flush.store(true, Ordering::SeqCst);
            waker.wake();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), failed_rx.recv())
                    .await
                    .unwrap(),
                Some(())
            );
            writer.await.unwrap();
            assert_eq!(accepted.load(Ordering::SeqCst), usize::from(block_flush));
            assert!(ack_rx.try_recv().is_err());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn full_outbound_queue_is_bounded_and_blocked_send_times_out() {
        let (normal_tx, normal_rx) = mpsc::channel(8);
        let (pong_tx, pong_rx) = mpsc::channel(1);
        let (ack_tx, _ack_rx) = mpsc::channel(16);
        let (failed_tx, mut failed_rx) = mpsc::channel(1);
        for _ in 0..8 {
            assert!(normal_tx
                .try_send(Outbound {
                    text: "x".into(),
                    ack: None
                })
                .is_ok());
        }
        assert!(normal_tx
            .try_send(Outbound {
                text: "overflow".into(),
                ack: None
            })
            .is_err());
        assert!(pong_tx
            .try_send(Outbound {
                text: "pong".into(),
                ack: None
            })
            .is_ok());
        let sink = futures_util::sink::unfold((), |(), _message: Message| async {
            std::future::pending::<Result<(), ()>>().await
        });
        let writer = tokio::spawn(run_writer(
            Box::pin(sink),
            normal_rx,
            pong_rx,
            ack_tx,
            failed_tx,
            None,
        ));
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(failed_rx.recv().await, Some(()));
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn writer_prioritizes_pong_over_queued_results() {
        let (normal_tx, normal_rx) = mpsc::channel(8);
        let (pong_tx, pong_rx) = mpsc::channel(1);
        let (ack_tx, mut ack_rx) = mpsc::channel(16);
        let (failed_tx, _failed_rx) = mpsc::channel(1);
        normal_tx
            .try_send(Outbound {
                text: "result".into(),
                ack: Some(Ack::Final(1)),
            })
            .unwrap();
        pong_tx
            .try_send(Outbound {
                text: "pong".into(),
                ack: Some(Ack::Pong(2)),
            })
            .unwrap();
        let next_pong = pong_tx.clone();
        let sink = futures_util::sink::unfold((), move |(), message: Message| {
            let next_pong = next_pong.clone();
            async move {
                if message == Message::Text("pong".into()) {
                    next_pong
                        .try_send(Outbound {
                            text: "pong2".into(),
                            ack: Some(Ack::Pong(3)),
                        })
                        .unwrap();
                }
                Ok::<(), ()>(())
            }
        });
        let writer = tokio::spawn(run_writer(
            Box::pin(sink),
            normal_rx,
            pong_rx,
            ack_tx,
            failed_tx,
            None,
        ));
        assert!(matches!(ack_rx.recv().await, Some(Ack::Pong(2))));
        assert!(matches!(ack_rx.recv().await, Some(Ack::Final(1))));
        assert!(matches!(ack_rx.recv().await, Some(Ack::Pong(3))));
        writer.abort();
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn reclaimed_cutoff_still_retires_predecessor_and_preserves_successor() {
        let (mut registry, _mixer) = registry_with_mixer();
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(2, 1, 0, vec![0, 1])).unwrap();
        registry.apply(frame(3, 1, 1, vec![])).unwrap();
        registry.apply(frame(1, 2, 0, vec![])).unwrap();
        registry.apply(frame(5, 2, 0, vec![2])).unwrap();
        let removed = registry.records.remove(&2).unwrap();
        registry
            .sink
            .as_ref()
            .unwrap()
            .release(removed.owner.unwrap());
        registry.apply(frame(1, 3, 0, vec![])).unwrap();
        registry.apply(frame(4, 2, 0, vec![])).unwrap();
        assert_eq!(
            registry.terminal(&registry.records[&1]),
            Some(AudioTerminal::Aborted(AudioAbortReason::Interrupted))
        );
        assert_eq!(registry.terminal(&registry.records[&3]), None);
        // Late shaped operations for the reclaimed B are harmless.
        registry.apply(frame(3, 2, 999, vec![])).unwrap();
        assert!(registry.records[&3].open);
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn current_offset_is_checked_after_stale_owner_classification() {
        let (mut registry, _mixer) = registry_with_mixer();
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(3, 1, 0, vec![])).unwrap();
        registry.apply(frame(1, 2, 0, vec![])).unwrap();
        registry.apply(frame(3, 1, 999, vec![])).unwrap();
        assert!(registry.records[&2].open);
        assert_eq!(
            registry.apply(frame(2, 2, 1, vec![0, 1])),
            Err("source offset mismatch")
        );
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn future_sequence_and_begin_gap_are_rejected() {
        let (mut registry, _mixer) = registry_with_mixer();
        assert_eq!(
            registry.apply(frame(1, 2, 0, vec![])),
            Err("nonconsecutive or overlapping owner")
        );
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        assert_eq!(
            registry.apply(frame(2, 2, 0, vec![0, 1])),
            Err("future owner")
        );
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn stopped_callback_aborts_sealed_output_after_receipt_but_not_idle_open() {
        let (mut registry, _mixer) = registry_with_mixer();
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        let start = Instant::now();
        let mut last_progress = start;
        let mut progress = 0;
        registry.check_timeouts(
            start + Duration::from_secs(20),
            &mut progress,
            &mut last_progress,
        );
        assert_eq!(registry.terminal(&registry.records[&1]), None);
        registry.apply(frame(2, 1, 0, vec![0, 1])).unwrap();
        registry.apply(frame(3, 1, 1, vec![])).unwrap();
        registry.records.get_mut(&1).unwrap().final_pending = false; // writer acknowledged receipt
        registry.check_timeouts(
            start + Duration::from_secs(31),
            &mut progress,
            &mut last_progress,
        );
        assert_eq!(
            registry.terminal(&registry.records[&1]),
            Some(AudioTerminal::Aborted(AudioAbortReason::DeviceStalled))
        );
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn missing_final_times_out_only_open_successor() {
        let (mut registry, _mixer) = registry_with_mixer();
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(2, 1, 0, vec![0, 1])).unwrap();
        registry.apply(frame(3, 1, 1, vec![])).unwrap();
        registry.apply(frame(1, 2, 0, vec![])).unwrap();
        let now = registry.records[&2].begun + Duration::from_secs(360);
        let mut last_progress = now; // predecessor is still making progress
        let mut progress = registry.sink.as_ref().unwrap().progress();
        registry.check_timeouts(now, &mut progress, &mut last_progress);
        assert_eq!(registry.terminal(&registry.records[&1]), None);
        assert_eq!(
            registry.terminal(&registry.records[&2]),
            Some(AudioTerminal::Aborted(AudioAbortReason::DeliveryTimeout))
        );
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn progressing_sealed_predecessor_keeps_queued_successor_live_without_duration_cap() {
        let (mut registry, mixer) = registry_with_mixer();
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(2, 1, 0, [0, 1].repeat(60))).unwrap();
        registry.apply(frame(3, 1, 60, vec![])).unwrap();
        registry.apply(frame(1, 2, 0, vec![])).unwrap();
        registry.apply(frame(2, 2, 0, vec![0, 1])).unwrap();
        registry.apply(frame(3, 2, 1, vec![])).unwrap();
        let start = Instant::now();
        let mut last_progress = start;
        let mut progress = registry.sink.as_ref().unwrap().progress();
        for step in 1..=50 {
            mixer.mix_for_test(1); // actual callback selection, not a synthetic counter
            registry.check_timeouts(
                start + Duration::from_secs(step * 9),
                &mut progress,
                &mut last_progress,
            );
            assert_eq!(registry.terminal(&registry.records[&1]), None);
            assert_eq!(registry.terminal(&registry.records[&2]), None);
        }
        mixer.mix_for_test(20);
        assert_eq!(
            registry.terminal(&registry.records[&1]),
            Some(AudioTerminal::Drained)
        );
        assert_eq!(
            registry.terminal(&registry.records[&2]),
            Some(AudioTerminal::Drained)
        );
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn retired_ring_entries_do_not_start_remainder_only_successor_stall() {
        let (_mixer, writer) = crate::audio::AudioMixer::new_test(48_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(writer));
        let mut registry = Registry::new(Some(sink));
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(2, 1, 0, [0, 1].repeat(480))).unwrap();
        registry.apply(frame(5, 1, 0, vec![1])).unwrap();
        registry.apply(frame(1, 2, 0, vec![])).unwrap();
        registry.apply(frame(2, 2, 0, vec![0, 1])).unwrap(); // resampler remainder only
        assert!(registry.sink.as_ref().unwrap().pending() > 0);
        let start = Instant::now();
        let mut progress = registry.sink.as_ref().unwrap().progress();
        let mut last_progress = start;
        registry.check_timeouts(
            start + Duration::from_secs(11),
            &mut progress,
            &mut last_progress,
        );
        assert_eq!(registry.terminal(&registry.records[&2]), None);
        assert!(registry.records[&2].open);
    }

    #[cfg(feature = "audio-hardware")]
    #[test]
    fn device_swap_terminalizes_old_writer_before_successor_admission() {
        let (_old_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(writer));
        let mut registry = Registry::new(Some(sink.clone()));
        registry.apply(frame(1, 1, 0, vec![])).unwrap();
        registry.apply(frame(2, 1, 0, vec![0, 1])).unwrap();
        let (_new_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        sink.swap_state(writer);
        registry.apply(frame(2, 1, 999, vec![0, 1])).unwrap();
        registry.apply(frame(1, 2, 0, vec![])).unwrap();
        assert_eq!(
            registry.terminal(&registry.records[&1]),
            Some(AudioTerminal::Aborted(AudioAbortReason::DeviceReset))
        );
        assert!(registry.records[&2].open);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test]
    async fn socket_receipt_and_terminal_are_distinct_and_identified() {
        use kiki_dcs::transport::binary_audio::encode_owned;
        let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let address = listener.local_addr().unwrap();
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel::<OverlayPayload>(1);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let (mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        runtime.set_audio_playback(Some(Arc::new(crate::audio::MixerHandle::new(writer))));
        let runtime = Arc::new(RwLock::new(runtime));
        let connected = Arc::new(AtomicBool::new(true));
        let (_shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let flag = connected.clone();
        let acceptor = listener.clone();
        let server_runtime = runtime.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = acceptor.accept().await.unwrap();
            handle_audio_connection(stream, server_runtime, flag, None, shutdown_rx).await;
        });
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1}}"#,
            CONTRACT_VERSION
        );
        client.send(Message::Text(handshake.clone())).await.unwrap();
        let ready = tokio::time::timeout(Duration::from_secs(2), client.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(ready) = ready else {
            panic!("expected ready")
        };
        let ready: serde_json::Value = serde_json::from_str(&ready).unwrap();
        assert_eq!(ready["type"], "audio_ready");
        for operation in [
            frame(1, 1, 0, vec![]),
            frame(2, 1, 0, vec![0, 1]),
            frame(3, 1, 1, vec![]),
        ] {
            client
                .send(Message::Binary(encode_owned(&operation).unwrap()))
                .await
                .unwrap();
        }
        let receipt = tokio::time::timeout(Duration::from_secs(2), client.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(receipt) = receipt else {
            panic!("expected receipt")
        };
        let receipt: serde_json::Value = serde_json::from_str(&receipt).unwrap();
        assert_eq!(receipt["type"], "audio_final_received");
        assert_eq!(receipt["connection_id"], ready["connection_id"]);
        assert_eq!(receipt["source_samples"], 1);
        client
            .send(Message::Binary(
                encode_owned(&frame(5, 1, 0, vec![1])).unwrap(),
            ))
            .await
            .unwrap();
        let terminal = tokio::time::timeout(Duration::from_secs(2), client.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(terminal) = terminal else {
            panic!("expected terminal")
        };
        let terminal: serde_json::Value = serde_json::from_str(&terminal).unwrap();
        assert_eq!(terminal["type"], "audio_terminal");
        assert_eq!(terminal["outcome"], "aborted");
        assert_eq!(terminal["reason"], "interrupted");
        assert_eq!(terminal["output_seq"], 1);
        client.close(None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(!connected.load(Ordering::SeqCst));

        // The next incarnation starts only after the previous teardown fenced
        // its leases; stale samples still in the ring cannot reach it.
        connected.store(true, Ordering::SeqCst);
        let flag = connected.clone();
        let shutdown_rx = _shutdown_tx.subscribe();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_audio_connection(stream, runtime, flag, None, shutdown_rx).await;
        });
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        client.send(Message::Text(handshake)).await.unwrap();
        let Message::Text(next_ready) = client.next().await.unwrap().unwrap() else {
            panic!("expected ready")
        };
        let next_ready: serde_json::Value = serde_json::from_str(&next_ready).unwrap();
        assert_ne!(next_ready["connection_id"], ready["connection_id"]);
        for operation in [
            frame(1, 1, 0, vec![]),
            frame(2, 1, 0, vec![0, 64]),
            frame(3, 1, 1, vec![]),
        ] {
            client
                .send(Message::Binary(encode_owned(&operation).unwrap()))
                .await
                .unwrap();
        }
        let Message::Text(receipt) = client.next().await.unwrap().unwrap() else {
            panic!("expected receipt")
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&receipt).unwrap()["type"],
            "audio_final_received"
        );
        let selected = mixer.mix_for_test(2);
        assert!((selected[0] - 0.5).abs() < 0.001);
        assert_eq!(selected[1], 0.0);
        let Message::Text(terminal) = client.next().await.unwrap().unwrap() else {
            panic!("expected terminal")
        };
        let terminal: serde_json::Value = serde_json::from_str(&terminal).unwrap();
        assert_eq!(terminal["outcome"], "drained");
        assert_eq!(terminal["connection_id"], next_ready["connection_id"]);
        client.close(None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(!connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn socket_sends_trusted_frozen_checkpoint_and_releases_after_ack() {
        use kiki_dcs::transport::binary_audio::encode_owned;
        struct Sink {
            finished: AtomicBool,
            released: AtomicBool,
            healthy: AtomicBool,
        }
        impl AudioPlaybackSink for Sink {
            fn route(&self) -> Option<AudioRoute> {
                Some(AudioRoute {
                    id: 1,
                    healthy: self.healthy.load(Ordering::SeqCst),
                    trusted: self.healthy.load(Ordering::SeqCst),
                })
            }
            fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
                Ok(1)
            }
            fn write_samples(&self, _: u64, _: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
                Ok(())
            }
            fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
                self.finished.store(true, Ordering::SeqCst);
                Ok(())
            }
            fn abort(&self, _: u64, _: AudioAbortReason) {}
            fn terminal(&self, _: u64) -> Option<AudioTerminal> {
                self.finished
                    .load(Ordering::SeqCst)
                    .then_some(AudioTerminal::Drained)
            }
            fn terminal_snapshot(&self, _: u64) -> Option<AudioTerminalSnapshot> {
                self.terminal(1).map(|outcome| AudioTerminalSnapshot {
                    outcome,
                    checkpoint: Some(12_000),
                })
            }
            fn release(&self, _: u64) {
                self.released.store(true, Ordering::SeqCst);
            }
            fn progress(&self) -> u64 {
                0
            }
            fn pending(&self) -> u64 {
                0
            }
            fn has_output(&self, _: u64) -> bool {
                true
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (command_tx, _) = mpsc::channel(1);
        let (overlay_tx, _) = broadcast::channel::<OverlayPayload>(1);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let sink = Arc::new(Sink {
            finished: AtomicBool::new(false),
            released: AtomicBool::new(false),
            healthy: AtomicBool::new(true),
        });
        runtime.set_audio_playback(Some(sink.clone()));
        let runtime = Arc::new(RwLock::new(runtime));
        let connected = Arc::new(AtomicBool::new(true));
        let (_shutdown, shutdown_rx) = broadcast::channel(1);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_audio_connection(stream, runtime, connected, None, shutdown_rx).await;
        });
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        client.send(Message::Text(format!(r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1}}"#, CONTRACT_VERSION))).await.unwrap();
        let _ready = client.next().await.unwrap().unwrap();
        for operation in [
            frame(1, 1, 0, vec![]),
            frame(2, 1, 0, vec![0; 48_000]),
            frame(3, 1, 24_000, vec![]),
        ] {
            client
                .send(Message::Binary(encode_owned(&operation).unwrap()))
                .await
                .unwrap();
        }
        let Message::Text(receipt) = client.next().await.unwrap().unwrap() else {
            panic!("expected receipt")
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&receipt).unwrap()["type"],
            "audio_final_received"
        );
        let Message::Text(terminal) = client.next().await.unwrap().unwrap() else {
            panic!("expected terminal")
        };
        let terminal: serde_json::Value = serde_json::from_str(&terminal).unwrap();
        assert_eq!(terminal["source_samples"], 24_000);
        assert_eq!(terminal["playback_checkpoint_source_samples"], 12_000);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !sink.released.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        sink.healthy.store(false, Ordering::SeqCst);
        let closed = tokio::time::timeout(Duration::from_secs(2), client.next())
            .await
            .unwrap();
        assert!(matches!(
            closed,
            None | Some(Err(_)) | Some(Ok(Message::Close(_)))
        ));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn heartbeat_keeps_open_output_alive_then_half_open_timeout_revokes_it() {
        use kiki_dcs::transport::binary_audio::encode_owned;
        struct TestSink(std::sync::Mutex<Option<AudioAbortReason>>);
        impl AudioPlaybackSink for TestSink {
            fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
                Ok(1)
            }
            fn write_samples(&self, _: u64, _: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
                Ok(())
            }
            fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
                Ok(())
            }
            fn abort(&self, _: u64, reason: AudioAbortReason) {
                *self.0.lock().unwrap() = Some(reason);
            }
            fn terminal(&self, _: u64) -> Option<AudioTerminal> {
                self.0.lock().unwrap().map(AudioTerminal::Aborted)
            }
            fn release(&self, _: u64) {}
            fn progress(&self) -> u64 {
                0
            }
            fn pending(&self) -> u64 {
                0
            }
            fn has_output(&self, _: u64) -> bool {
                false
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel::<OverlayPayload>(1);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let sink = Arc::new(TestSink(std::sync::Mutex::new(None)));
        runtime.set_audio_playback(Some(sink.clone()));
        let runtime = Arc::new(RwLock::new(runtime));
        let connected = Arc::new(AtomicBool::new(true));
        let (_shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let flag = connected.clone();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_audio_connection(stream, runtime, flag, None, shutdown_rx).await;
        });
        let (mut client, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        client.send(Message::Text(format!(r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1}}"#, CONTRACT_VERSION))).await.unwrap();
        let Message::Text(ready) = client.next().await.unwrap().unwrap() else {
            panic!("expected ready")
        };
        let ready: serde_json::Value = serde_json::from_str(&ready).unwrap();
        let connection_id = ready["connection_id"].as_str().unwrap();
        client
            .send(Message::Binary(
                encode_owned(&frame(1, 1, 0, vec![])).unwrap(),
            ))
            .await
            .unwrap();
        // A peer ping is an ordering barrier proving Begin reached the receiver.
        client.send(Message::Text(serde_json::json!({"type":"audio_ping","version":1,"connection_id":connection_id,"nonce":1}).to_string())).await.unwrap();
        let Message::Text(pong) = client.next().await.unwrap().unwrap() else {
            panic!("expected pong")
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&pong).unwrap()["type"],
            "audio_pong"
        );
        tokio::time::pause();
        for expected in 1..=3 {
            tokio::time::advance(Duration::from_secs(2)).await;
            let Message::Text(ping) = client.next().await.unwrap().unwrap() else {
                panic!("expected ping")
            };
            let ping: serde_json::Value = serde_json::from_str(&ping).unwrap();
            assert_eq!(ping["nonce"], expected);
            client.send(Message::Text(serde_json::json!({"type":"audio_pong","version":1,"connection_id":connection_id,"nonce":expected}).to_string())).await.unwrap();
            tokio::task::yield_now().await;
            assert_eq!(*sink.0.lock().unwrap(), None);
        }
        tokio::time::advance(Duration::from_secs(2)).await;
        let Message::Text(_unanswered) = client.next().await.unwrap().unwrap() else {
            panic!("expected ping")
        };
        tokio::time::advance(Duration::from_secs(5)).await;
        server.await.unwrap();
        assert_eq!(
            *sink.0.lock().unwrap(),
            Some(AudioAbortReason::TransportLost)
        );
        assert!(!connected.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn bind_resolved_signals_on_address_parse_failure() {
        // The startup-barrier contract: `run_audio_ws_server` must always
        // signal the `bind_resolved` oneshot before returning, including on
        // early returns like the address-parse failure path. Otherwise the
        // control WS task would block forever on its startup barrier and
        // no handshakes would be emitted.
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel::<OverlayPayload>(1);
        let runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx, false, overlay_tx, None, None, None,
        )));
        let (_sd_tx, shutdown) = broadcast::channel::<()>(1);
        let audio_ws_bound = Arc::new(AtomicBool::new(false));
        let (bind_resolved_tx, bind_resolved_rx) = oneshot::channel::<()>();

        // Craft a NetworkConfig with a bind host that will fail the
        // `SocketAddr::parse` downstream. `parse_bind_host` at the
        // registry layer normally filters these out, but constructing
        // `NetworkConfig` directly bypasses that guard and exercises the
        // defensive early-return branch.
        let network = Arc::new(NetworkConfig {
            bind_host: "not-a-valid-ip".to_string(),
            ..NetworkConfig::default()
        });

        run_audio_ws_server(
            runtime,
            shutdown,
            Arc::new(AtomicBool::new(false)),
            None,
            audio_ws_bound.clone(),
            bind_resolved_tx,
            network,
        )
        .await;

        assert!(
            !audio_ws_bound.load(Ordering::SeqCst),
            "audio_ws_bound must remain false when bind attempt fails",
        );
        assert!(
            bind_resolved_rx.await.is_ok(),
            "bind_resolved must fire even on the early-return parse-failure path",
        );
    }

    #[test]
    fn valid_handshake_accepted() {
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1}}"#,
            CONTRACT_VERSION
        );
        assert!(validate_audio_handshake(&handshake, &None).is_ok());
    }

    #[test]
    fn handshake_rejects_null_token_unknown_fields_and_wrong_media_version() {
        for extra in [r#", "auth_token": null"#, r#", "extra": true"#] {
            let handshake = format!(
                r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1{}}}"#,
                CONTRACT_VERSION, extra
            );
            assert!(validate_audio_handshake(&handshake, &None).is_err());
        }
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":2}}"#,
            CONTRACT_VERSION
        );
        assert!(validate_audio_handshake(&handshake, &None).is_err());
    }

    #[test]
    fn wrong_role_rejected() {
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio","audio_output_version":1}}"#,
            CONTRACT_VERSION
        );
        assert_eq!(
            validate_audio_handshake(&handshake, &None).unwrap_err(),
            "expected role rio_audio"
        );
    }

    #[test]
    fn version_mismatch_rejected() {
        let handshake = r#"{"type":"handshake","version":"99.99.99","role":"rio_audio","audio_output_version":1}"#;
        assert_eq!(
            validate_audio_handshake(handshake, &None).unwrap_err(),
            "version mismatch"
        );
    }

    #[test]
    fn missing_fields_rejected() {
        // Missing version
        let no_version = r#"{"type":"handshake","role":"rio_audio","audio_output_version":1}"#;
        assert_eq!(
            validate_audio_handshake(no_version, &None).unwrap_err(),
            "invalid handshake"
        );

        // Missing role
        let no_role = format!(r#"{{"type":"handshake","version":"{}"}}"#, CONTRACT_VERSION);
        assert_eq!(
            validate_audio_handshake(&no_role, &None).unwrap_err(),
            "invalid handshake"
        );

        // Missing type
        let no_type = format!(
            r#"{{"version":"{}","role":"rio_audio","audio_output_version":1}}"#,
            CONTRACT_VERSION
        );
        assert_eq!(
            validate_audio_handshake(&no_type, &None).unwrap_err(),
            "invalid handshake"
        );

        // Invalid JSON
        assert_eq!(
            validate_audio_handshake("not json", &None).unwrap_err(),
            "invalid handshake"
        );
    }

    #[test]
    fn invalid_token_rejected() {
        let token: Arc<str> = Arc::from("correct-secret");
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1,"auth_token":"wrong-secret"}}"#,
            CONTRACT_VERSION
        );
        assert_eq!(
            validate_audio_handshake(&handshake, &Some(token)).unwrap_err(),
            "invalid auth token"
        );
    }

    #[test]
    fn correct_token_accepted() {
        let token: Arc<str> = Arc::from("correct-secret");
        let handshake = format!(
            r#"{{"type":"handshake","version":"{}","role":"rio_audio","audio_output_version":1,"auth_token":"correct-secret"}}"#,
            CONTRACT_VERSION
        );
        assert!(validate_audio_handshake(&handshake, &Some(token)).is_ok());
    }
}
