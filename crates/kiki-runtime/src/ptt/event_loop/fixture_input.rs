//! Private, keyless input fixture; it is never installed by RuntimeWiring.
use super::PttEvent;
use crate::audio::capture::{TaggedBatch, TaggedDrain, TaggedProducer};
use crate::ptt::handler::{TestEdge, TestPressSnapshot};
use crate::ptt::{PttHandler, PttTxSlot};
use crate::runtime::rio_v3_attachment::{Attachment, Framed, Press};
use kiki_speech::{
    AudioChunk, RecipientClass, RecognitionOutcome, RecognizerBackend, SessionConfig,
};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub(crate) struct PeerInput {
    rx: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<serde_json::Value>>>,
    task: tokio::task::JoinHandle<()>,
}

pub(crate) struct StartMailbox {
    tx: tokio::sync::mpsc::Sender<(u64, u64, bool)>,
    rx: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<(u64, u64, bool)>>>,
}
impl StartMailbox {
    pub(crate) fn new() -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        Self {
            tx,
            rx: Arc::new(tokio::sync::Mutex::new(rx)),
        }
    }
}
impl Drop for PeerInput {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl PeerInput {
    pub(crate) fn new(mut reader: BufReader<tokio::net::tcp::OwnedReadHalf>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let task = tokio::spawn(async move {
            loop {
                let mut line = Vec::new();
                loop {
                    let Ok(available) = reader.fill_buf().await else {
                        return;
                    };
                    if available.is_empty() {
                        return;
                    }
                    let end = available.iter().position(|byte| *byte == b'\n');
                    let count = end.map_or(available.len(), |index| index + 1);
                    if line.len() + count > 65_536 {
                        return;
                    }
                    line.extend_from_slice(&available[..count]);
                    reader.consume(count);
                    if end.is_some() {
                        break;
                    }
                }
                let Ok(value) = serde_json::from_slice(&line) else {
                    break;
                };
                if tx.send(value).await.is_err() {
                    break;
                }
            }
        });
        Self {
            rx: Arc::new(tokio::sync::Mutex::new(rx)),
            task,
        }
    }
}

#[derive(Default)]
pub(crate) struct Sink {
    terminal: parking_lot::Mutex<Option<crate::runtime::AudioTerminal>>,
    samples: std::sync::atomic::AtomicU64,
}
impl crate::runtime::AudioPlaybackSink for Sink {
    fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
        *self.terminal.lock() = None;
        self.samples.store(0, std::sync::atomic::Ordering::Release);
        Ok(1)
    }
    fn write_samples(&self, _: u64, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        self.samples.fetch_add(
            (bytes.len() / 2) as u64,
            std::sync::atomic::Ordering::AcqRel,
        );
        Ok(())
    }
    fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
        Ok(())
    }
    fn abort(&self, _: u64, reason: crate::runtime::AudioAbortReason) {
        *self.terminal.lock() = Some(crate::runtime::AudioTerminal::Aborted(reason));
    }
    fn terminal(&self, _: u64) -> Option<crate::runtime::AudioTerminal> {
        *self.terminal.lock()
    }
    fn release(&self, _: u64) {}
    fn progress(&self) -> u64 {
        self.samples.load(std::sync::atomic::Ordering::Acquire)
    }
    fn pending(&self) -> u64 {
        0
    }
    fn has_output(&self, _: u64) -> bool {
        true
    }
}

pub(crate) struct RadioSnapshot {
    operation: Option<String>,
    generation: u64,
    slot: PttTxSlot,
    channel: crate::ptt::channel::PttChannelContext,
    category: Option<String>,
}

#[derive(Default)]
pub(crate) struct WriteHold {
    pub(crate) armed: std::sync::atomic::AtomicBool,
    pub(crate) entered: tokio::sync::Notify,
    pub(crate) release: tokio::sync::Notify,
}

type AcceptedOperation = Arc<parking_lot::Mutex<Option<(Option<String>, u64)>>>;

pub(crate) struct InputFixture {
    pub(crate) edges: std::sync::mpsc::Receiver<TestEdge>,
    pub(crate) ready_edge: Option<TestEdge>,
    pub(crate) resolved_edge: u64,
    pub(crate) producer: Arc<TaggedProducer>,
    pub(crate) batches: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<TaggedBatch>>>,
    pub(crate) batch_backlog: std::collections::VecDeque<TaggedBatch>,
    pub(crate) collected_notice: Option<tokio::sync::mpsc::Sender<(u64, Vec<i16>)>>,
    pub(crate) backend: Arc<dyn RecognizerBackend>,
    pub(crate) attachment: Attachment,
    pub(crate) sink: Arc<Sink>,
    pub(crate) writer: tokio::net::tcp::OwnedWriteHalf,
    pub(crate) write_hold: Option<Arc<WriteHold>>,
    pub(crate) peer: Option<PeerInput>,
    pub(crate) end_rx: Option<Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>>>,
    pub(crate) drain_rx: Option<Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>>>,
    pub(crate) output_notice: Option<tokio::sync::mpsc::Sender<()>>,
    pub(crate) playback_done: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) reconnect_rx:
        Option<Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<std::net::SocketAddr>>>>,
    pub(crate) reconnect_notice: Option<tokio::sync::mpsc::Sender<Option<String>>>,
    pub(crate) disconnect_notice: Option<tokio::sync::mpsc::Sender<()>>,
    pub(crate) idle: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) opened: Option<tokio::sync::oneshot::Sender<String>>,
    pub(crate) operation: Option<String>,
    pub(crate) accepted_operation: AcceptedOperation,
    pub(crate) owner_handler: Option<Arc<PttHandler>>,
    pub(crate) active_v3: Option<Press>,
    pub(crate) wire_presses: Vec<(String, u32, Vec<Press>)>,
    pub(crate) direct_drain: Option<TaggedDrain>,
    pub(crate) direct_released: bool,
    pub(crate) deferred_press: Option<TestEdge>,
    pub(crate) deferred_release: Option<TestEdge>,
    pub(crate) deferred_peer: std::collections::VecDeque<serde_json::Value>,
    pub(crate) pending_direct_edge: Option<u64>,
    pub(crate) finish_deadline: Option<tokio::time::Instant>,
    pub(crate) drained: Option<tokio::sync::mpsc::Sender<u64>>,
    pub(crate) radio_context: Option<RadioSnapshot>,
    pub(crate) pending_fallback: Option<(Press, Vec<i16>)>,
    pub(crate) fallback_rx: tokio::sync::mpsc::Receiver<kiki_speech::FallbackRequest>,
    pub(crate) local_stop: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) local_task: Option<tokio::task::JoinHandle<()>>,
    pub(crate) direct_done: Option<tokio::sync::oneshot::Sender<bool>>,
    pub(crate) fallback_done: Option<tokio::sync::oneshot::Sender<bool>>,
    pub(crate) last_request: Option<u64>,
    pub(crate) request_kinds: std::collections::HashMap<u64, String>,
    pub(crate) fallback_ids: std::collections::HashSet<u64>,
    pub(crate) progress: tokio::sync::mpsc::Sender<bool>,
    pub(crate) press: Option<TestEdge>,
    pub(crate) confidence: f32,
    pub(crate) start_mailbox: StartMailbox,
    pub(crate) start_authority: Option<(u64, u64)>,
    pub(crate) lifecycle: u64,
    pub(crate) recognition_task: Option<tokio::task::JoinHandle<()>>,
}

pub(super) async fn install_acceptance(ctx: &super::PttEventLoopContext) {
    let Some(fixture) = &ctx.fixture_input else {
        return;
    };
    let mut fixture = fixture.lock().await;
    fixture.owner_handler = Some(ctx.ptt_handler.clone());
    let producer = fixture.producer.clone();
    let operation = fixture.accepted_operation.clone();
    let world = ctx.world_model.clone();
    install_acceptance_owner(&ctx.ptt_handler, producer, operation, world);
}

fn install_acceptance_owner(
    handler: &PttHandler,
    producer: Arc<TaggedProducer>,
    operation: AcceptedOperation,
    world: Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
) {
    handler.test_install_observer(Box::new(move |edge| {
        if edge.release || edge.forced {
            producer.set_epoch(0);
            return;
        }
        producer.set_epoch(edge.id);
        let Some(operation) = operation.try_lock() else {
            return;
        };
        let context = if edge.slot == PttTxSlot::TX4 {
            super::context::resolve_press_context_from_model(edge.slot, None)
        } else {
            let Ok(world) = world.try_read() else {
                return;
            };
            super::context::resolve_press_context_from_model(edge.slot, Some(&world))
        };
        let Some((operation, generation)) = operation.as_ref() else {
            return;
        };
        edge.snapshot = Some(TestPressSnapshot {
            operation: operation.clone(),
            generation: *generation,
            context,
        });
    }));
}

type SharedReceiver<T> = Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<T>>>;

pub(super) struct SelectSources {
    pub(super) peer: Option<SharedReceiver<serde_json::Value>>,
    pub(super) batches: Option<SharedReceiver<TaggedBatch>>,
    pub(super) deadline: Option<tokio::time::Instant>,
    pub(super) end: Option<SharedReceiver<()>>,
    pub(super) drain: Option<SharedReceiver<()>>,
    pub(super) reconnect: Option<SharedReceiver<std::net::SocketAddr>>,
    pub(super) recognition: SharedReceiver<(u64, u64, bool)>,
}

impl Drop for InputFixture {
    fn drop(&mut self) {
        if let Some(task) = self.recognition_task.take() {
            task.abort();
        }
        if let Some(task) = self.local_task.take() {
            task.abort();
        }
    }
}

impl InputFixture {
    pub(super) async fn retire_peer(&mut self) {
        let had_peer = self.peer.is_some();
        self.deferred_press = None;
        self.deferred_release = None;
        self.deferred_peer.clear();
        self.batch_backlog.clear();
        self.pending_direct_edge = None;
        self.peer = None;
        self.attachment
            .prepare_fixture_reconnect(self.sink.as_ref());
        self.operation = None;
        *self.accepted_operation.lock() = None;
        self.lifecycle = self.lifecycle.wrapping_add(1);
        self.start_authority = None;
        if let Some(task) = self.recognition_task.take() {
            task.abort();
        }
        self.pending_fallback = None;
        self.radio_context = None;
        self.active_v3 = None;
        self.wire_presses.clear();
        self.direct_drain = None;
        self.finish_deadline = None;
        self.request_kinds.clear();
        self.fallback_ids.clear();
        if self
            .press
            .as_ref()
            .is_none_or(|press| press.slot == PttTxSlot::TX4)
        {
            self.press = None;
        }
        self.producer.set_epoch(0);
        let _ = self.writer.shutdown().await;
        if had_peer {
            if let Some(notice) = &self.disconnect_notice {
                let _ = notice.try_send(());
            }
        }
    }
    fn register_press(&mut self, press: &Press) -> bool {
        let Some((operation, id)) = self.attachment.pending_identity() else {
            return false;
        };
        if let Some((_, _, presses)) = self
            .wire_presses
            .iter_mut()
            .find(|(op, n, _)| *op == operation && *n == id)
        {
            if presses.len() >= 64 {
                self.attachment.cancel(press);
                return false;
            }
            presses.push(press.clone());
        } else {
            if self.wire_presses.len() >= 64 {
                self.attachment.cancel(press);
                return false;
            }
            self.wire_presses.push((operation, id, vec![press.clone()]));
        }
        true
    }
    fn fence_invalid(&mut self) {
        let mut index = 0;
        while index < self.wire_presses.len() {
            let invalid = self.wire_presses[index].2.iter().any(|press| {
                self.owner_handler
                    .as_ref()
                    .is_some_and(|handler| handler.test_edge_invalid(press.edge))
                    || self.producer.invalid(press.edge)
            });
            if invalid {
                let (operation, id, presses) = self.wire_presses.remove(index);
                if let Some(press) = presses.last() {
                    self.attachment.cancel(press);
                }
                self.attachment.retire_queued(&operation, id);
                if self.active_v3.as_ref().is_some_and(|p| presses.contains(p)) {
                    self.batch_backlog.retain(|batch| {
                        !presses.iter().any(|p| Self::batch_epoch(batch) == p.edge)
                    });
                    self.active_v3 = None;
                    self.direct_drain = None;
                    self.finish_deadline = None;
                }
            } else {
                index += 1;
            }
        }
    }
    fn frame_invalid(&self, frame: &serde_json::Value) -> bool {
        if !matches!(
            frame["type"].as_str(),
            Some("utterance_start" | "input_audio" | "utterance_end")
        ) {
            return false;
        }
        self.wire_presses
            .iter()
            .find(|(op, id, _)| frame["operation_id"] == *op && frame["utterance_id"] == *id)
            .is_some_and(|(_, _, presses)| {
                presses.iter().any(|press| {
                    self.owner_handler
                        .as_ref()
                        .is_some_and(|h| h.test_edge_invalid(press.edge))
                        || self.producer.invalid(press.edge)
                })
            })
    }
    pub(crate) fn accepted_context(&self) -> Option<super::context::PttPressContext> {
        self.press
            .as_ref()?
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.context.clone())
    }
    pub(crate) fn start_local_capture(&mut self, ctx: &super::PttEventLoopContext) {
        let capture = ctx.audio_capture.clone();
        let speech = ctx.speech_handle.clone();
        let Some(mut chunks) = capture.take_chunk_receiver() else {
            return;
        };
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        self.local_stop = Some(stop);
        self.local_task = Some(tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = &mut stopped => break,
                    chunk = chunks.recv() => match chunk {
                        Some(samples) => { let _ = speech.push_audio_chunk_24k(&samples); },
                        None => break,
                    },
                }
            }
            capture.return_chunk_receiver(chunks);
        }));
    }
    pub(crate) async fn stop_local_capture(&mut self) {
        if let Some(stop) = self.local_stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.local_task.take() {
            let _ = task.await;
        }
    }
    pub(super) async fn flush(&mut self) -> bool {
        loop {
            self.fence_invalid();
            let Some(frame) = self.attachment.pop_outgoing() else {
                break;
            };
            let Ok(mut line) = serde_json::to_vec(&frame) else {
                return false;
            };
            line.push(b'\n');
            if matches!(
                frame["type"].as_str(),
                Some("input_audio" | "utterance_end")
            ) {
                if let Some(hold) = &self.write_hold {
                    if hold.armed.swap(false, std::sync::atomic::Ordering::AcqRel) {
                        hold.entered.notify_one();
                        hold.release.notified().await;
                    }
                }
            }
            let mut sent = 0;
            loop {
                let ready = tokio::select! {
                    result = self.writer.writable() => Some(result),
                    _ = tokio::time::sleep(std::time::Duration::from_millis(1)) => None,
                };
                if matches!(ready, Some(Err(_))) {
                    self.retire_peer().await;
                    return false;
                }
                if self.frame_invalid(&frame) {
                    if sent != 0 {
                        self.retire_peer().await;
                        return false;
                    }
                    self.attachment.restore_outgoing(frame.clone());
                    self.fence_invalid();
                    break;
                }
                if ready.is_none() {
                    continue;
                }
                let media = matches!(
                    frame["type"].as_str(),
                    Some("utterance_start" | "input_audio" | "utterance_end")
                );
                let edges = self
                    .wire_presses
                    .iter()
                    .find(|(op, id, _)| {
                        frame["operation_id"] == *op && frame["utterance_id"] == *id
                    })
                    .map(|(_, _, presses)| {
                        presses.iter().map(|press| press.edge).collect::<Vec<_>>()
                    });
                if media && (self.owner_handler.is_none() || edges.is_none()) {
                    self.retire_peer().await;
                    return false;
                }
                let write = if media {
                    match (&self.owner_handler, edges) {
                        (Some(handler), Some(edges)) => {
                            handler.test_write_fence(&edges, |invalid_edge| {
                                self.producer.test_write_fence(&edges, |invalid_pcm| {
                                    if invalid_edge || invalid_pcm {
                                        None
                                    } else {
                                        Some(self.writer.try_write(&line[sent..]))
                                    }
                                })
                            })
                        }
                        _ => None,
                    }
                } else {
                    Some(self.writer.try_write(&line[sent..]))
                };
                let Some(write) = write else {
                    if sent != 0 {
                        self.retire_peer().await;
                        return false;
                    }
                    self.attachment.restore_outgoing(frame.clone());
                    self.fence_invalid();
                    break;
                };
                match write {
                    Ok(0) => {
                        self.retire_peer().await;
                        return false;
                    }
                    Ok(n) => {
                        sent += n;
                        if sent == line.len() {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                    Err(_) => {
                        self.retire_peer().await;
                        return false;
                    }
                }
            }
            if sent == 0 {
                continue;
            }
            if frame["type"] == "utterance_start"
                && frame["context"].get("recipient_class").is_some()
            {
                if let Some(id) = frame["utterance_id"].as_u64() {
                    self.fallback_ids.insert(id);
                }
            }
            if let Some(request) = frame["request_id"].as_u64() {
                if self.request_kinds.len() >= 64 {
                    self.attachment.detach(self.sink.as_ref());
                    self.operation = None;
                    return false;
                }
                self.last_request = Some(request);
                let mut kind = frame["type"].as_str().unwrap_or("").to_string();
                if kind == "utterance_end"
                    && frame["utterance_id"]
                        .as_u64()
                        .is_some_and(|id| self.fallback_ids.remove(&id))
                {
                    kind = "fallback_end".into();
                }
                self.request_kinds.insert(request, kind);
            }
            if matches!(
                frame["type"].as_str(),
                Some("utterance_end" | "input_abort")
            ) {
                self.wire_presses.retain(|(op, id, _)| {
                    !(frame["operation_id"] == *op && frame["utterance_id"] == *id)
                });
            }
        }
        true
    }
    pub(super) fn sources(&self) -> SelectSources {
        SelectSources {
            peer: self.peer.as_ref().map(|peer| peer.rx.clone()),
            batches: self.direct_drain.as_ref().map(|_| self.batches.clone()),
            deadline: self.finish_deadline,
            end: self.end_rx.clone(),
            drain: self.drain_rx.clone(),
            reconnect: self.reconnect_rx.clone(),
            recognition: self.start_mailbox.rx.clone(),
        }
    }
    pub(crate) async fn end(&mut self) {
        self.deferred_press = None;
        self.deferred_release = None;
        self.deferred_peer.clear();
        self.batch_backlog.clear();
        self.pending_direct_edge = None;
        self.lifecycle = self.lifecycle.wrapping_add(1);
        self.start_authority = None;
        if self
            .press
            .as_ref()
            .is_none_or(|press| press.slot == PttTxSlot::TX4)
        {
            self.producer.set_epoch(0);
            self.press = None;
        }
        self.pending_fallback = None;
        self.fallback_ids.clear();
        self.active_v3 = None;
        self.wire_presses.clear();
        self.direct_drain = None;
        self.finish_deadline = None;
        self.attachment.end(self.sink.as_ref());
        self.operation = None;
        *self.accepted_operation.lock() = None;
        self.flush().await;
    }
    pub(crate) async fn observe_device_drain(&mut self) {
        let Some(fact) = self.attachment.output_drain_fact() else {
            return;
        };
        *self.sink.terminal.lock() = Some(crate::runtime::AudioTerminal::Drained);
        if self.attachment.observe_drain(self.sink.as_ref(), &fact) {
            self.flush().await;
        }
    }
    pub(crate) async fn reconnect(&mut self, address: std::net::SocketAddr) {
        if self.peer.is_some() {
            self.retire_peer().await;
        }
        let reconnect = async {
            let mut framed = Framed::connect(address).await?;
            framed
                .send(&serde_json::json!({"type":"hello","request_id":2000000000,"version":3}))
                .await?;
            framed
                .settle_reconnect(&mut self.attachment, self.sink.as_ref())
                .await?;
            framed
                .send(
                    &serde_json::json!({"type":"media_ready","request_id":2000000001,"ready":true}),
                )
                .await?;
            Ok::<_, std::io::Error>(framed)
        };
        let Ok(Ok(framed)) =
            tokio::time::timeout(std::time::Duration::from_secs(2), reconnect).await
        else {
            return;
        };
        let (reader, writer) = framed.into_parts();
        self.writer = writer;
        self.peer = Some(PeerInput::new(reader));
        self.operation = self.attachment.operation().map(str::to_string);
        *self.accepted_operation.lock() = match &self.operation {
            Some(operation) => Some((Some(operation.clone()), self.attachment.generation())),
            None if self.attachment.accepts_start() => Some((None, self.attachment.generation())),
            None => None,
        };
        if !self.flush().await {
            return;
        }
        if let Some(notice) = &self.reconnect_notice {
            let _ = notice.try_send(self.operation.clone());
        }
    }
    fn batch_epoch(batch: &TaggedBatch) -> u64 {
        match batch {
            TaggedBatch::Boundary(id)
            | TaggedBatch::Samples(id, _, _)
            | TaggedBatch::Finished(id, _, _) => *id,
        }
    }
    fn stash_batch(&mut self, batch: TaggedBatch) {
        let id = Self::batch_epoch(&batch);
        let owned = self.active_v3.as_ref().is_some_and(|p| p.edge == id)
            || self.deferred_press.as_ref().is_some_and(|p| p.id == id)
            || self.press.as_ref().is_some_and(|p| p.id == id)
            || (id > self.resolved_edge
                && self.owner_handler.as_ref().is_some_and(|handler| {
                    handler.test_accepted_tx4(
                        id,
                        self.attachment.generation(),
                        self.operation.as_deref(),
                    )
                }));
        if id == 0 || !owned {
            return;
        }
        if self
            .owner_handler
            .as_ref()
            .is_some_and(|handler| handler.test_edge_invalid(id))
        {
            self.purge_epoch(id);
            return;
        }
        if self.batch_backlog.len() >= 64 {
            if let Some(handler) = &self.owner_handler {
                handler.test_retire_edge(id);
            }
            self.purge_epoch(id);
        } else {
            self.batch_backlog.push_back(batch);
        }
    }
    fn purge_epoch(&mut self, id: u64) {
        self.batch_backlog
            .retain(|batch| Self::batch_epoch(batch) != id);
    }
    fn take_batch(&mut self, id: u64) -> Option<TaggedBatch> {
        let index = self
            .batch_backlog
            .iter()
            .position(|batch| Self::batch_epoch(batch) == id)?;
        self.batch_backlog.remove(index)
    }
    pub(super) async fn drain_owned_backlog(&mut self) {
        if self.active_v3.is_none() && self.deferred_press.is_some() {
            self.reconsider_deferred().await;
        }
        while let Some(id) = self.active_v3.as_ref().map(|press| press.edge) {
            let Some(batch) = self.take_batch(id) else {
                break;
            };
            self.on_batch_inner(Some(batch), true).await;
        }
    }
    async fn reconsider_deferred(&mut self) {
        let Some(next) = self.deferred_press.take() else {
            return;
        };
        let release = self.deferred_release.take();
        self.begin_direct(next).await;
        if let Some(release) = release {
            let matched = self.press.as_ref().is_some_and(|down| {
                down.id == release.id
                    && down.button == release.button
                    && !self
                        .owner_handler
                        .as_ref()
                        .is_some_and(|h| h.test_edge_invalid(down.id))
            }) && release.release
                && !release.forced;
            self.press = None;
            if matched && self.direct_drain.is_some() {
                self.direct_released = true;
                self.finish_deadline =
                    Some(tokio::time::Instant::now() + std::time::Duration::from_secs(1));
            } else if let Some(active) = self.active_v3.take() {
                self.attachment.cancel(&active);
                self.direct_drain = None;
            }
        }
    }
    pub(crate) async fn on_finish_timeout(&mut self) {
        self.finish_deadline = None;
        self.direct_drain = None;
        if let Some(press) = self.active_v3.take() {
            self.attachment.cancel(&press);
            self.purge_epoch(press.edge);
            self.flush().await;
        }
        self.reconsider_deferred().await;
    }
    pub(crate) async fn on_batch(&mut self, batch: Option<TaggedBatch>) {
        self.on_batch_inner(batch, false).await;
    }
    async fn on_batch_inner(&mut self, batch: Option<TaggedBatch>, dequeued: bool) {
        let Some(press) = self.active_v3.clone() else {
            return;
        };
        if self.direct_drain.is_none() {
            return;
        }
        let Some(batch) = batch else {
            self.attachment.cancel(&press);
            self.direct_drain = None;
            self.active_v3 = None;
            self.finish_deadline = None;
            self.purge_epoch(press.edge);
            if let Some(next) = self.deferred_press.take() {
                if let Some(handler) = &self.owner_handler {
                    handler.test_retire_edge(next.id);
                }
                self.purge_epoch(next.id);
            }
            self.deferred_release = None;
            self.flush().await;
            return;
        };
        if Self::batch_epoch(&batch) != press.edge {
            self.stash_batch(batch);
            return;
        }
        let batch = if !dequeued
            && self
                .batch_backlog
                .iter()
                .any(|queued| Self::batch_epoch(queued) == press.edge)
        {
            self.stash_batch(batch);
            let Some(queued) = self.take_batch(press.edge) else {
                self.attachment.cancel(&press);
                self.direct_drain = None;
                self.active_v3 = None;
                self.finish_deadline = None;
                self.flush().await;
                self.reconsider_deferred().await;
                return;
            };
            queued
        } else {
            batch
        };
        let finished = matches!(batch, TaggedBatch::Finished(id, _, _) if id == press.edge);
        let drain = self.direct_drain.as_mut().unwrap();
        let tail = drain.push(batch);
        if !drain.valid() {
            self.attachment.cancel(&press);
            self.direct_drain = None;
            self.active_v3 = None;
            self.finish_deadline = None;
            self.purge_epoch(press.edge);
            self.reconsider_deferred().await;
        } else {
            let ready = drain.take_ready();
            if !ready.is_empty() {
                self.attachment.capture(&press, &ready);
            }
            if finished {
                let accepted_up = self.direct_released
                    || self
                        .owner_handler
                        .as_ref()
                        .is_some_and(|handler| handler.test_edge_released(press.edge));
                if accepted_up {
                    if let Some(tail) = tail {
                        self.attachment.capture(&press, &tail);
                        self.attachment.release(&press);
                        self.pending_direct_edge =
                            self.attachment.pending_admission().then_some(press.edge);
                    } else {
                        self.attachment.cancel(&press);
                    }
                } else {
                    self.attachment.cancel(&press);
                }
                self.direct_drain = None;
                self.active_v3 = None;
                self.finish_deadline = None;
                self.purge_epoch(press.edge);
                if let Some(drained) = &self.drained {
                    let _ = drained.send(press.edge).await;
                }
                self.reconsider_deferred().await;
            }
        }
        self.flush().await;
        self.replay_peer().await;
    }
    pub(crate) async fn on_peer(&mut self, value: Option<serde_json::Value>) {
        let Some(value) = value else {
            self.retire_peer().await;
            return;
        };
        let admission = value["request_id"]
            .as_u64()
            .and_then(|id| self.request_kinds.get(&id))
            .is_some_and(|kind| kind == "utterance_start");
        if value["type"] == "reply" && admission && self.waits_for_accepted_edge() {
            if self.deferred_peer.len() >= 64 {
                self.retire_peer().await;
            } else {
                self.deferred_peer.push_back(value);
            }
            return;
        }
        self.apply_peer(value).await;
    }
    fn waits_for_accepted_edge(&self) -> bool {
        let Some(handler) = &self.owner_handler else {
            return false;
        };
        let previous = self
            .active_v3
            .as_ref()
            .map(|press| press.edge)
            .or(self.pending_direct_edge);
        let latest = handler.test_latest_edge();
        previous.is_some_and(|edge| {
            latest > edge && latest > self.resolved_edge && !handler.test_edge_invalid(latest)
        })
    }
    pub(super) async fn replay_peer(&mut self) {
        if self.waits_for_accepted_edge() {
            return;
        }
        while let Some(frame) = self.deferred_peer.pop_front() {
            self.apply_peer(frame).await;
        }
    }
    async fn apply_peer(&mut self, value: serde_json::Value) {
        self.fence_invalid();
        let generation = self.attachment.generation();
        if self
            .attachment
            .receive(self.sink.as_ref(), generation, &value)
            .is_err()
        {
            self.retire_peer().await;
            return;
        }
        self.attachment.settle_retiring_output(self.sink.as_ref());
        if value["type"] == "output_done" {
            if let Some(notice) = &self.output_notice {
                let _ = notice.try_send(());
            }
        }
        if value["type"] == "status" {
            let operation = self.attachment.operation().map(str::to_string);
            if self.operation != operation {
                self.fallback_ids.clear();
                self.lifecycle = self.lifecycle.wrapping_add(1);
                self.start_authority = None;
            }
            self.operation = operation;
            if value["reason"] == "playback_progress" && value["output_active"] == false {
                if let Some(done) = self.playback_done.take() {
                    let _ = done.send(());
                }
            }
            *self.accepted_operation.lock() = match &self.operation {
                Some(operation) => Some((Some(operation.clone()), self.attachment.generation())),
                None if self.attachment.accepts_start() => {
                    Some((None, self.attachment.generation()))
                }
                None => None,
            };
            if self.attachment.accepts_start() {
                if let Some(idle) = self.idle.take() {
                    let _ = idle.send(());
                }
            }
            if let (Some(sender), Some(operation)) = (self.opened.take(), self.operation.clone()) {
                let _ = sender.send(operation);
            }
        }
        if value["type"] == "reply" {
            if let Some(kind) = value["request_id"]
                .as_u64()
                .and_then(|id| self.request_kinds.remove(&id))
            {
                if kind == "utterance_start" || kind == "utterance_end" {
                    self.pending_direct_edge = None;
                }
                if kind == "utterance_start" && value["result"] != "ok" {
                    self.fallback_ids.clear();
                }
                let done = match kind.as_str() {
                    "utterance_end" => self.direct_done.take(),
                    "fallback_end" => self.fallback_done.take(),
                    _ => None,
                };
                if let Some(done) = done {
                    let _ = done.send(value["result"] == "ok");
                }
            }
        }
        self.flush().await;
    }
    pub(crate) async fn on_start_result(
        &mut self,
        handler: &PttHandler,
        result: Option<(u64, u64, bool)>,
    ) {
        let Some((edge, generation, recognized)) = result else {
            return;
        };
        if self.start_authority != Some((edge, generation)) {
            return;
        }
        self.start_authority = None;
        if recognized
            && self.operation.is_none()
            && self.press.is_none()
            && handler.test_admit_idle_start(edge, || self.attachment.start())
        {
            *self.accepted_operation.lock() = None;
            self.flush().await;
        }
    }
    async fn begin_direct(&mut self, edge: TestEdge) {
        let eligible = self
            .owner_handler
            .as_ref()
            .is_none_or(|handler| !handler.test_edge_invalid(edge.id))
            && !self.producer.invalid(edge.id)
            && edge
                .snapshot
                .as_ref()
                .is_some_and(|s| s.generation == self.attachment.generation());
        if let Some(operation) = edge
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.operation.clone())
            .filter(|operation| eligible && Some(operation) == self.operation.as_ref())
        {
            let press = Press {
                control: format!("{:?}", edge.button),
                edge: edge.id,
                generation: edge.snapshot.as_ref().unwrap().generation,
                operation,
                context: serde_json::json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
            };
            if self.attachment.press(press.clone()) && self.register_press(&press) {
                self.active_v3 = Some(press.clone());
                if !self.flush().await {
                    return;
                }
                self.direct_drain = Some(TaggedDrain::new(edge.id, 24_000, 1));
                self.direct_released = false;
            }
        }
        self.pending_direct_edge = None;
        self.press = Some(edge);
    }
    pub(crate) async fn handle(
        &mut self,
        ctx: &super::PttEventLoopContext,
        event: &PttEvent,
    ) -> bool {
        let handler = ctx.ptt_handler.as_ref();
        let slot = match event {
            PttEvent::Pressed(slot) | PttEvent::Released(slot) => *slot,
        };
        let radio = slot != PttTxSlot::TX4;
        self.fence_invalid();
        self.flush().await;
        let Some(edge) = self.ready_edge.take() else {
            return true;
        };
        self.resolved_edge = self.resolved_edge.max(edge.id);
        if handler.test_edge_invalid(edge.id) && !edge.forced {
            self.pending_fallback = None;
            self.flush().await;
            return !radio;
        }
        match event {
            PttEvent::Pressed(_) if !edge.release && !edge.forced => {
                if let Some(id) = self
                    .deferred_press
                    .as_ref()
                    .map(|p| p.id)
                    .filter(|id| handler.test_edge_invalid(*id))
                {
                    self.deferred_press = None;
                    if self
                        .deferred_release
                        .as_ref()
                        .is_some_and(|release| release.id == id)
                    {
                        self.deferred_release = None;
                    }
                    self.purge_epoch(id);
                }
                self.lifecycle = self.lifecycle.wrapping_add(1);
                self.start_authority = None;
                if !radio && self.direct_released && self.direct_drain.is_some() {
                    if self.deferred_press.is_none() {
                        self.deferred_press = Some(edge);
                    } else {
                        handler.test_retire_edge(edge.id);
                    }
                    let _ = self.progress.send(true).await;
                    return true;
                }
                if radio {
                    self.pending_fallback = None;
                    self.radio_context = edge.snapshot.as_ref().map(|snapshot| RadioSnapshot {
                        operation: snapshot.operation.clone(),
                        generation: snapshot.generation,
                        slot,
                        channel: snapshot.context.bridge_context.clone(),
                        category: snapshot
                            .context
                            .radio_ctx
                            .as_ref()
                            .and_then(|r| r.recipient_category.clone()),
                    });
                } else {
                    self.begin_direct(edge).await;
                    self.replay_peer().await;
                    let _ = self.progress.send(true).await;
                    return true;
                }
                self.press = Some(edge);
                let _ = self.progress.send(true).await;
            }
            PttEvent::Released(_) => {
                let _ = self.progress.send(false).await;
                if !radio
                    && self
                        .deferred_press
                        .as_ref()
                        .is_some_and(|down| down.id == edge.id && down.button == edge.button)
                {
                    if self.deferred_release.is_none() {
                        self.deferred_release = Some(edge);
                    } else {
                        handler.test_retire_edge(edge.id);
                    }
                    return true;
                }
                let Some(press) = self.press.take() else {
                    return true;
                };
                if !radio && self.operation.is_some() {
                    if handler.test_edge_invalid(press.id)
                        || edge.forced
                        || !edge.release
                        || press.id != edge.id
                        || press.button != edge.button
                    {
                        if let Some(v3) = self.active_v3.take() {
                            self.attachment.cancel(&v3);
                            self.flush().await;
                        }
                        self.direct_drain = None;
                        self.finish_deadline = None;
                    } else {
                        self.direct_released = true;
                        if self.direct_drain.is_some() {
                            self.finish_deadline = Some(
                                tokio::time::Instant::now() + std::time::Duration::from_secs(1),
                            );
                        }
                    }
                    return true;
                }
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
                let mut batches = Vec::new();
                loop {
                    let queued = self.take_batch(press.id);
                    let incoming = match queued {
                        Some(batch) => Ok(batch),
                        None => self.batches.lock().await.try_recv(),
                    };
                    match incoming {
                        Ok(batch) => {
                            let id = Self::batch_epoch(&batch);
                            if id != press.id {
                                if self
                                    .active_v3
                                    .as_ref()
                                    .is_some_and(|active| active.edge == id)
                                {
                                    self.on_batch(Some(batch)).await;
                                } else {
                                    self.stash_batch(batch);
                                }
                                continue;
                            }
                            let done =
                                matches!(batch, TaggedBatch::Finished(id, _, _) if id == press.id);
                            batches.push(batch);
                            if done {
                                break;
                            }
                        }
                        Err(_) if tokio::time::Instant::now() < deadline => {
                            tokio::time::sleep(std::time::Duration::from_millis(1)).await
                        }
                        Err(_) => {
                            self.pending_fallback = None;
                            return !radio;
                        }
                    }
                }
                if radio {
                    let mut drain = TaggedDrain::new(press.id, 24_000, 1);
                    let mut samples = None;
                    for batch in batches {
                        if let Some(pcm) = drain.push(batch) {
                            samples = Some(pcm);
                        }
                    }
                    if let (Some(notice), Some(samples)) = (&self.collected_notice, &samples) {
                        let _ = notice.try_send((press.id, samples.clone()));
                    }
                    if !handler.test_edge_invalid(press.id)
                        && !edge.forced
                        && edge.release
                        && press.id == edge.id
                        && press.button == edge.button
                    {
                        if let (Some(snapshot), Some(samples)) =
                            (self.radio_context.take(), samples)
                        {
                            let Some(operation) = snapshot
                                .operation
                                .filter(|operation| Some(operation) == self.operation.as_ref())
                            else {
                                return !radio;
                            };
                            let Some(category) = snapshot.category else {
                                return !radio;
                            };
                            let Ok(channel) = serde_json::to_string(&snapshot.channel) else {
                                return !radio;
                            };
                            self.pending_fallback = Some((
                                Press {
                                    control: format!(
                                        "{:?}|{:?}|{}",
                                        press.button, snapshot.slot, channel
                                    ),
                                    edge: press.id,
                                    generation: snapshot.generation,
                                    operation,
                                    context: serde_json::json!({"recipient_class":category}),
                                },
                                samples,
                            ));
                        }
                    }
                } else if let Some(v3) = self.active_v3.take() {
                    if handler.test_edges_lost()
                        || edge.forced
                        || !edge.release
                        || press.id != edge.id
                        || press.button != edge.button
                    {
                        self.attachment.cancel(&v3);
                    } else {
                        let mut drain = TaggedDrain::new(press.id, 24_000, 1);
                        let mut samples = None;
                        for batch in batches {
                            if let Some(pcm) = drain.push(batch) {
                                samples = Some(pcm);
                            }
                        }
                        if let Some(samples) = samples {
                            self.attachment.capture(&v3, &samples);
                            self.attachment.release(&v3);
                        } else {
                            self.attachment.cancel(&v3);
                        }
                    }
                    self.flush().await;
                } else if self.operation.is_none()
                    && press.snapshot.as_ref().is_some_and(|snapshot| {
                        snapshot.operation.is_none()
                            && snapshot.generation == self.attachment.generation()
                    })
                {
                    if let Some(task) = self.recognition_task.take() {
                        task.abort();
                    }
                    let id = press.id;
                    let generation = self.lifecycle;
                    self.start_authority = Some((id, generation));
                    let backend = self.backend.clone();
                    let handler = ctx.ptt_handler.clone();
                    let confidence = self.confidence;
                    let tx = self.start_mailbox.tx.clone();
                    self.recognition_task = Some(tokio::spawn(async move {
                        let mut candidate = Attachment::new(1);
                        let recognized = tokio::time::timeout(
                            std::time::Duration::from_secs(2),
                            idle_start(
                                &handler,
                                press,
                                edge,
                                batches,
                                backend.as_ref(),
                                confidence,
                                &mut candidate,
                            ),
                        )
                        .await
                        .unwrap_or(false);
                        let _ = tx.try_send((id, generation, recognized));
                    }));
                }
            }
            _ => {
                self.press = None;
                self.producer.set_epoch(0);
            }
        }
        !radio
    }

    pub(crate) async fn local_result(
        &mut self,
        handler: &PttHandler,
        result: &kiki_speech::RecognitionResult,
        session_id: Option<&str>,
    ) {
        let Some((press, samples)) = self.pending_fallback.take() else {
            while self.fallback_rx.try_recv().is_ok() {}
            return;
        };
        if !matches!(result, kiki_speech::RecognitionResult::Fallback) {
            return;
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(100);
        let request = loop {
            let Ok(Some(request)) =
                tokio::time::timeout_at(deadline, self.fallback_rx.recv()).await
            else {
                return;
            };
            if Some(request.context.session_id.as_str()) == session_id {
                break request;
            }
        };
        let end_pending = match &self.end_rx {
            Some(rx) => rx.lock().await.try_recv().is_ok(),
            None => false,
        };
        if end_pending {
            self.end().await;
            return;
        }
        if let Some(rx) = self.peer.as_ref().map(|peer| peer.rx.clone()) {
            loop {
                let frame = rx.lock().await.try_recv().ok();
                let Some(frame) = frame else {
                    break;
                };
                self.on_peer(Some(frame)).await;
            }
        }
        let mut admitted = false;
        if press.context["recipient_class"].as_str()
            != Some(request.context.recipient_class.to_string().as_str())
            || request.audio_samples.is_empty()
            || !handler.test_admit_idle_start(press.edge, || {
                admitted = self.attachment.press(press.clone());
            })
            || !admitted
            || !self.register_press(&press)
            || !self.flush().await
        {
            return;
        }
        self.attachment.capture(&press, &samples);
        self.attachment.release(&press);
        self.flush().await;
    }
}

pub(super) async fn idle_start(
    handler: &PttHandler,
    press: TestEdge,
    release: TestEdge,
    batches: impl IntoIterator<Item = TaggedBatch>,
    backend: &dyn RecognizerBackend,
    confidence: f32,
    attachment: &mut Attachment,
) -> bool {
    if handler.test_edge_invalid(press.id)
        || press.slot != PttTxSlot::TX4
        || press.release
        || press.forced
        || !release.release
        || release.forced
        || press.id != release.id
        || press.button != release.button
        || press.slot != release.slot
        || !confidence.is_finite()
    {
        return false;
    }
    let mut drain = TaggedDrain::new(press.id, 24_000, 1);
    let mut samples = None;
    for batch in batches {
        if let Some(pcm) = drain.push(batch) {
            samples = Some(pcm);
        }
    }
    let Some(samples) = samples.filter(|pcm| !pcm.is_empty()) else {
        return false;
    };
    let samples_16k = kiki_speech::resampler::resample_24k_to_16k(&samples);
    let mut vad = kiki_speech::vad::VadState::new(4.0, 3);
    if !samples_16k
        .chunks(320)
        .any(|chunk| !vad.process(chunk).is_silence)
    {
        return false;
    }
    let Ok(session) = backend
        .start_session(SessionConfig {
            grammar_id: RecipientClass::Jester,
            session_id: format!("fixture-start-{}", press.id),
            grammar_json: "[\"start conversation\",\"[unk]\"]".into(),
        })
        .await
    else {
        return false;
    };
    let chunk = AudioChunk {
        samples: samples_16k,
        timestamp_ms: 0,
    };
    if backend.push_audio(&session, &chunk).is_err() {
        let _ = backend.end_session(session).await;
        return false;
    }
    let Ok(RecognitionOutcome::Intent {
        raw_text,
        confidence: actual,
        ..
    }) = backend.end_session(session).await
    else {
        return false;
    };
    if raw_text != "start conversation" || !actual.is_finite() || actual < confidence {
        return false;
    }
    attachment.start();
    true
}

#[cfg(test)]
mod tests {
    use super::super::test_support::ExactStartBackend;
    use super::*;
    use crate::ptt::{JoystickButton, PttBinding};

    #[tokio::test]
    async fn accepted_press_retains_route_and_epoch_before_delayed_dispatch() {
        let (ctx, _) = super::super::test_support::make_test_context();
        super::super::test_support::setup_comms_for_jester(&ctx).await;
        let edges = ctx.ptt_handler.test_edge_receiver();
        let button = JoystickButton {
            device_uuid: Some("fixture".into()),
            device_name: "fixture".into(),
            button_code: 1,
        };
        ctx.ptt_handler.set_binding(
            PttTxSlot::TX1,
            Some(PttBinding {
                button: button.clone(),
                display_name: "radio".into(),
            }),
        );
        let (producer, mut batches) = TaggedProducer::new(8);
        let producer = Arc::new(producer);
        let operation = Arc::new(parking_lot::Mutex::new(Some((
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            1,
        ))));
        install_acceptance_owner(
            &ctx.ptt_handler,
            producer.clone(),
            operation.clone(),
            ctx.world_model.clone(),
        );
        ctx.ptt_handler.on_joystick_button_down(&button).unwrap();
        producer.callback(&[0.0]);
        producer.callback(&vec![0.4; 480]);
        ctx.ptt_handler.on_joystick_button_up(&button);
        ctx.world_model.write().await.comms.as_mut().unwrap().radios[0].frequency_mhz = 305.0;
        *operation.lock() = Some((Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()), 2));
        producer.callback(&vec![0.9; 480]);
        let press = edges.try_recv().unwrap();
        let release = edges.try_recv().unwrap();
        let snapshot = press.snapshot.unwrap();
        assert_eq!(
            snapshot.operation.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(snapshot.context.bridge_context.frequency_mhz, Some(251.0));
        assert_eq!(release.id, press.id);
        let mut drain = TaggedDrain::new(press.id, 24_000, 1);
        let mut captured = None;
        while let Ok(batch) = batches.try_recv() {
            if let Some(samples) = drain.push(batch) {
                captured = Some(samples);
            }
        }
        assert_eq!(captured.unwrap(), vec![(0.4_f32 * 32767.0) as i16; 480]);
    }

    #[tokio::test]
    async fn silence_never_starts_even_if_backend_claims_a_match() {
        let handler = PttHandler::new();
        let edges = handler.test_edge_receiver();
        let button = JoystickButton {
            device_uuid: None,
            device_name: "test".into(),
            button_code: 4,
        };
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: button.clone(),
                display_name: "test".into(),
            }),
        );
        let (producer, mut batches) = TaggedProducer::new(8);
        handler.on_joystick_button_down(&button).unwrap();
        let press = edges.try_recv().unwrap();
        producer.set_epoch(press.id);
        producer.callback(&[0.0]);
        producer.callback(&vec![0.0; 480]);
        handler.on_joystick_button_up(&button);
        let release = edges.try_recv().unwrap();
        producer.set_epoch(0);
        producer.callback(&[0.0]);
        let backend = ExactStartBackend(RecognitionOutcome::Intent {
            id: "start conversation".into(),
            raw_text: "start conversation".into(),
            confidence: 1.0,
        });
        let mut attachment = Attachment::new(1);
        assert!(
            !idle_start(
                &handler,
                press,
                release,
                std::iter::from_fn(|| batches.try_recv().ok()),
                &backend,
                0.7,
                &mut attachment
            )
            .await
        );
        assert!(attachment.take_outgoing().is_empty());
    }

    #[tokio::test]
    async fn unknown_and_low_confidence_do_not_start() {
        for outcome in [
            RecognitionOutcome::Unknown {
                raw_text: "[unk]".into(),
            },
            RecognitionOutcome::Intent {
                id: "start conversation".into(),
                raw_text: "start conversation".into(),
                confidence: 0.2,
            },
        ] {
            let handler = PttHandler::new();
            let edges = handler.test_edge_receiver();
            let button = JoystickButton {
                device_uuid: None,
                device_name: "test".into(),
                button_code: 4,
            };
            handler.set_binding(
                PttTxSlot::TX4,
                Some(PttBinding {
                    button: button.clone(),
                    display_name: "test".into(),
                }),
            );
            let (producer, mut batches) = TaggedProducer::new(8);
            handler.on_joystick_button_down(&button).unwrap();
            let press = edges.try_recv().unwrap();
            producer.set_epoch(press.id);
            producer.callback(&[0.0]);
            producer.callback(&vec![0.5; 480]);
            handler.on_joystick_button_up(&button);
            let release = edges.try_recv().unwrap();
            producer.set_epoch(0);
            producer.callback(&[0.0]);
            let mut attachment = Attachment::new(1);
            assert!(
                !idle_start(
                    &handler,
                    press,
                    release,
                    std::iter::from_fn(|| batches.try_recv().ok()),
                    &ExactStartBackend(outcome),
                    0.7,
                    &mut attachment
                )
                .await
            );
            assert!(attachment.take_outgoing().is_empty());
        }
    }
}
