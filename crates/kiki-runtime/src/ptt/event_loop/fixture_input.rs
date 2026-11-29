//! Private, keyless input fixture; it is never installed by RuntimeWiring.
use super::PttEvent;
use crate::audio::capture::{TaggedBatch, TaggedDrain, TaggedProducer};
use crate::ptt::handler::TestEdge;
use crate::ptt::{PttHandler, PttTxSlot};
use crate::runtime::rio_v3_attachment::{Attachment, Press};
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

struct Sink;
impl crate::runtime::AudioPlaybackSink for Sink {
    fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
        Ok(1)
    }
    fn write_samples(&self, _: u64, _: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        Ok(())
    }
    fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
        Ok(())
    }
    fn abort(&self, _: u64, _: crate::runtime::AudioAbortReason) {}
    fn terminal(&self, _: u64) -> Option<crate::runtime::AudioTerminal> {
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

pub(crate) struct RadioSnapshot {
    operation: Option<String>,
    slot: PttTxSlot,
    channel: crate::ptt::channel::PttChannelContext,
    category: Option<String>,
}

pub(crate) struct InputFixture {
    pub(crate) edges: std::sync::mpsc::Receiver<TestEdge>,
    pub(crate) producer: Arc<TaggedProducer>,
    pub(crate) batches: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<TaggedBatch>>>,
    pub(crate) backend: Arc<dyn RecognizerBackend>,
    pub(crate) attachment: Attachment,
    pub(crate) writer: tokio::net::tcp::OwnedWriteHalf,
    pub(crate) peer: Option<PeerInput>,
    pub(crate) end_rx: Option<Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<()>>>>,
    pub(crate) idle: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) opened: Option<tokio::sync::oneshot::Sender<String>>,
    pub(crate) operation: Option<String>,
    pub(crate) active_v3: Option<Press>,
    pub(crate) direct_drain: Option<TaggedDrain>,
    pub(crate) direct_released: bool,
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

type SharedReceiver<T> = Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<T>>>;

pub(super) struct SelectSources {
    pub(super) peer: Option<SharedReceiver<serde_json::Value>>,
    pub(super) batches: Option<SharedReceiver<TaggedBatch>>,
    pub(super) deadline: Option<tokio::time::Instant>,
    pub(super) end: Option<SharedReceiver<()>>,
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
    async fn flush(&mut self) -> bool {
        for frame in self.attachment.take_outgoing() {
            if frame["type"] == "utterance_start"
                && frame["context"].get("recipient_class").is_some()
            {
                if let Some(id) = frame["utterance_id"].as_u64() {
                    self.fallback_ids.insert(id);
                }
            }
            if let Some(request) = frame["request_id"].as_u64() {
                if self.request_kinds.len() >= 64 {
                    self.attachment.detach(&Sink);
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
            let Ok(mut line) = serde_json::to_vec(&frame) else {
                return false;
            };
            line.push(b'\n');
            if self.writer.write_all(&line).await.is_err() {
                return false;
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
            recognition: self.start_mailbox.rx.clone(),
        }
    }
    pub(crate) async fn end(&mut self) {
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
        self.direct_drain = None;
        self.finish_deadline = None;
        self.attachment.end(&Sink);
        self.operation = None;
        self.flush().await;
    }
    pub(crate) async fn on_finish_timeout(&mut self) {
        self.finish_deadline = None;
        self.direct_drain = None;
        if let Some(press) = self.active_v3.take() {
            self.attachment.cancel(&press);
            self.flush().await;
        }
    }
    pub(crate) async fn on_batch(&mut self, batch: Option<TaggedBatch>) {
        let Some(press) = self.active_v3.clone() else {
            return;
        };
        let Some(drain) = &mut self.direct_drain else {
            return;
        };
        let Some(batch) = batch else {
            self.attachment.cancel(&press);
            self.direct_drain = None;
            self.active_v3 = None;
            self.finish_deadline = None;
            self.flush().await;
            return;
        };
        let finished = matches!(batch, TaggedBatch::Finished(id, _, _) if id == press.edge);
        let tail = drain.push(batch);
        if !drain.valid() {
            self.attachment.cancel(&press);
            self.direct_drain = None;
            self.active_v3 = None;
            self.finish_deadline = None;
        } else {
            let ready = drain.take_ready();
            if !ready.is_empty() {
                self.attachment.capture(&press, &ready);
            }
            if finished {
                if self.direct_released {
                    if let Some(tail) = tail {
                        self.attachment.capture(&press, &tail);
                        self.attachment.release(&press);
                    } else {
                        self.attachment.cancel(&press);
                    }
                } else {
                    self.attachment.cancel(&press);
                }
                self.direct_drain = None;
                self.active_v3 = None;
                self.finish_deadline = None;
                if let Some(drained) = &self.drained {
                    let _ = drained.send(press.edge).await;
                }
            }
        }
        self.flush().await;
    }
    pub(crate) async fn on_peer(&mut self, value: Option<serde_json::Value>) {
        let Some(value) = value else {
            self.peer = None;
            self.lifecycle = self.lifecycle.wrapping_add(1);
            self.start_authority = None;
            self.attachment.detach(&Sink);
            self.operation = None;
            self.active_v3 = None;
            self.direct_drain = None;
            self.finish_deadline = None;
            self.producer.set_epoch(0);
            return;
        };
        if self.attachment.receive(&Sink, 1, &value).is_err() {
            self.operation = None;
            self.active_v3 = None;
            self.direct_drain = None;
            self.finish_deadline = None;
            return;
        }
        if value["type"] == "status" {
            let operation = value["operation_id"].as_str().map(str::to_string);
            if self.operation != operation {
                self.fallback_ids.clear();
                self.lifecycle = self.lifecycle.wrapping_add(1);
                self.start_authority = None;
            }
            self.operation = operation;
            if self.operation.is_none() {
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
            self.flush().await;
        }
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
        if handler.test_edges_lost() {
            self.producer.set_epoch(0);
            self.press = None;
            self.pending_fallback = None;
            self.direct_drain = None;
            self.finish_deadline = None;
            if let Some(press) = self.active_v3.take() {
                self.attachment.cancel(&press);
                self.flush().await;
            }
            return !radio;
        }
        let Ok(edge) = self.edges.try_recv() else {
            return true;
        };
        match event {
            PttEvent::Pressed(_) if !edge.release && !edge.forced => {
                self.lifecycle = self.lifecycle.wrapping_add(1);
                self.start_authority = None;
                self.producer.set_epoch(edge.id);
                if radio {
                    self.pending_fallback = None;
                    let context =
                        super::context::resolve_press_context(slot, ctx.world_model.as_ref()).await;
                    self.radio_context = Some(RadioSnapshot {
                        operation: self.operation.clone(),
                        slot,
                        channel: context.bridge_context,
                        category: context.radio_ctx.and_then(|r| r.recipient_category),
                    });
                } else if let Some(operation) = self.operation.clone() {
                    let press = Press {
                        control: format!("{:?}", edge.button),
                        edge: edge.id,
                        generation: 1,
                        operation,
                        context: serde_json::json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
                    };
                    if self.attachment.press(press.clone()) && self.flush().await {
                        self.active_v3 = Some(press);
                        self.direct_drain = Some(TaggedDrain::new(edge.id, 24_000, 1));
                        self.direct_released = false;
                    }
                }
                self.press = Some(edge);
                let _ = self.progress.send(true).await;
            }
            PttEvent::Released(_) => {
                self.producer.set_epoch(0);
                let _ = self.progress.send(false).await;
                let Some(press) = self.press.take() else {
                    return true;
                };
                if !radio && self.operation.is_some() {
                    if handler.test_edges_lost()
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
                    match self.batches.lock().await.try_recv() {
                        Ok(batch) => {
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
                    if !handler.test_edges_lost()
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
                                    generation: 1,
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
                } else if self.operation.is_none() {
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
    if handler.test_edges_lost()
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
