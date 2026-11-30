#![allow(dead_code)]

use crate::audio::{AudioMixer, AudioSource, SfxBank};
use crate::bridge::stream::BridgeClient;
use crate::session_events::SessionEventCoordinator;
use crate::ux_events::{CollectingEventSink, UxEventSink};
use crate::SessionOwner;
use crate::{AudioError, RuntimeError};

use crate::runtime::CoreRuntime;
use async_trait::async_trait;
use kiki_api::world_model::{ActiveTx, WorldModel};
use kiki_core::contracts::OverlayPayload;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_dcs::dcs_lua::DcsCommand;
use kiki_speech::actor::SpeechHandle;
use kiki_speech::grammar::GrammarManager;
use kiki_speech::orchestrator::RecognitionOrchestrator;
use kiki_speech::ptt_dispatcher::PttDispatcher;
use kiki_speech::{
    AudioChunk, FallbackRequest, RecognitionOutcome, RecognizerBackend, SessionConfig,
    SessionHandle, SpeechError,
};
use parking_lot::Mutex as ParkingMutex;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, watch, Barrier, Mutex as TokioMutex, RwLock};

use super::super::feedback_event::PttFeedbackEvent;
use super::{PttEventLoopContext, PttHandler};

pub(crate) struct DeterministicCheckpoint {
    entered_tx: Option<oneshot::Sender<()>>,
    release_rx: oneshot::Receiver<()>,
}

impl DeterministicCheckpoint {
    pub(crate) fn new() -> (Self, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        (
            Self {
                entered_tx: Some(entered_tx),
                release_rx,
            },
            entered_rx,
            release_tx,
        )
    }

    pub(crate) async fn wait(&mut self) {
        if let Some(entered_tx) = self.entered_tx.take() {
            let _ = entered_tx.send(());
        }
        let _ = (&mut self.release_rx).await;
    }
}

pub(crate) fn sync_barrier(parties: usize) -> Arc<Barrier> {
    Arc::new(Barrier::new(parties))
}

pub(crate) struct MockAudioSource {
    running: AtomicBool,
    active: AtomicBool,
    start_should_fail: AtomicBool,
    before_start: ParkingMutex<Option<Box<dyn FnOnce() + Send>>>,
    before_press: ParkingMutex<Option<Box<dyn FnOnce() + Send>>>,
    pub(crate) start_error_msg: ParkingMutex<String>,
    #[allow(dead_code)]
    chunk_tx: mpsc::Sender<Vec<i16>>,
    chunk_rx: std::sync::Mutex<Option<mpsc::Receiver<Vec<i16>>>>,
    #[allow(dead_code)]
    rms_level: AtomicU32,
    pub(crate) dropped_chunks: AtomicU32,
    pub(crate) dropped_chunks_16k: AtomicU32,
    preroll_samples: ParkingMutex<Vec<i16>>,
}

impl MockAudioSource {
    pub(crate) fn new() -> (Arc<Self>, mpsc::Sender<Vec<i16>>) {
        let (chunk_tx, chunk_rx) = mpsc::channel(100);
        let sender = chunk_tx.clone();
        let mock = Arc::new(Self {
            running: AtomicBool::new(false),
            active: AtomicBool::new(false),
            start_should_fail: AtomicBool::new(false),
            before_start: ParkingMutex::new(None),
            before_press: ParkingMutex::new(None),
            start_error_msg: ParkingMutex::new("mock audio start failed".to_string()),
            chunk_tx,
            chunk_rx: std::sync::Mutex::new(Some(chunk_rx)),
            rms_level: AtomicU32::new(0.0f32.to_bits()),
            dropped_chunks: AtomicU32::new(0),
            dropped_chunks_16k: AtomicU32::new(0),
            preroll_samples: ParkingMutex::new(vec![]),
        });
        (mock, sender)
    }

    pub(crate) fn set_before_start(&self, before_start: impl FnOnce() + Send + 'static) {
        *self.before_start.lock() = Some(Box::new(before_start));
    }

    #[cfg(feature = "audio-hardware")]
    pub(crate) fn set_preroll_checkpoint(&self, checkpoint: impl FnOnce() + Send + 'static) {
        *self.preroll_samples.lock() = vec![1, 2, 3];
        *self.before_press.lock() = Some(Box::new(checkpoint));
    }

    pub(crate) fn set_start_should_fail(&self, fail: bool) {
        self.start_should_fail.store(fail, Ordering::SeqCst);
    }

    pub(crate) fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
        self.active.store(running, Ordering::SeqCst);
    }
}

impl AudioSource for MockAudioSource {
    fn start(&self, _device: Option<String>) -> Result<(), RuntimeError> {
        let before_start = self.before_start.lock().take();
        if let Some(before_start) = before_start {
            before_start();
        }
        if self.start_should_fail.load(Ordering::SeqCst) {
            let msg = self.start_error_msg.lock().clone();
            return Err(AudioError::Config(msg).into());
        }
        self.running.store(true, Ordering::SeqCst);
        self.active.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn on_ptt_press(&self) -> Vec<i16> {
        if let Some(checkpoint) = self.before_press.lock().take() {
            checkpoint();
        }
        self.preroll_samples.lock().clone()
    }

    fn on_ptt_release(&self) -> Vec<i16> {
        vec![]
    }

    fn drain_pending_chunks(&self) {}

    fn take_chunk_receiver(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        self.chunk_rx.lock().expect("chunk_rx lock poisoned").take()
    }

    fn return_chunk_receiver(&self, rx: mpsc::Receiver<Vec<i16>>) {
        *self.chunk_rx.lock().expect("chunk_rx lock poisoned") = Some(rx);
    }

    fn take_chunk_receiver_16k(&self) -> Option<mpsc::Receiver<Vec<i16>>> {
        None
    }

    fn dropped_drain_chunks(&self) -> u32 {
        self.dropped_chunks.load(Ordering::SeqCst)
    }

    fn dropped_drain_chunks_16k(&self) -> u32 {
        self.dropped_chunks_16k.load(Ordering::SeqCst)
    }

    fn get_rms_level(&self) -> f32 {
        f32::from_bits(self.rms_level.load(Ordering::SeqCst))
    }

    fn get_status(&self) -> crate::audio::AudioCaptureStatus {
        crate::audio::AudioCaptureStatus {
            is_running: self.running.load(Ordering::SeqCst),
            is_ptt_active: self.active.load(Ordering::SeqCst),
            device_name: Some("MockDevice".to_string()),
        }
    }

    fn health_snapshot(&self) -> kiki_speech::AudioHealthSnapshot {
        kiki_speech::AudioHealthSnapshot {
            capture_active: self.active.load(Ordering::SeqCst),
            device_name: Some("MockDevice".to_string()),
            rms_level: None,
            ptt_active: false,
            dropped_spsc_samples: 0,
            dropped_drain_chunks: 0,
            dropped_drain_chunks_16k: 0,
            error_flag: false,
            last_error: None,
            mixer_error_flag: false,
            mixer_last_error: None,
        }
    }
}

pub(crate) struct StubRecognizerBackend;

#[cfg(all(windows, feature = "audio-hardware"))]
pub(crate) struct KeylessPeer {
    child: std::process::Child,
    endpoint: Option<std::net::SocketAddr>,
}

#[cfg(all(windows, feature = "audio-hardware"))]
impl KeylessPeer {
    pub(crate) fn new(child: std::process::Child) -> Self {
        Self {
            child,
            endpoint: None,
        }
    }

    pub(crate) fn set_endpoint(&mut self, endpoint: std::net::SocketAddr) {
        self.endpoint = Some(endpoint);
    }

    pub(crate) fn endpoint(&self) -> std::net::SocketAddr {
        self.endpoint.expect("announced keyless Rio endpoint")
    }

    fn readiness_failure(&mut self, detail: serde_json::Value) -> String {
        let process = self.child.try_wait();
        self.format_readiness_failure(detail, process)
    }

    fn format_readiness_failure(
        &self,
        detail: serde_json::Value,
        status: std::io::Result<Option<std::process::ExitStatus>>,
    ) -> String {
        let pid = self.child.id();
        let process = match status {
            Ok(None) => serde_json::json!({"status": "running"}),
            Ok(Some(status)) => serde_json::json!({"status": "exited", "code": status.code()}),
            Err(error) => {
                serde_json::json!({"status": "query_failed", "kind": format!("{:?}", error.kind()),
                "message": error.to_string(), "os_error": error.raw_os_error()})
            }
        };
        format!(
            "keyless Rio readiness failed: {}",
            serde_json::json!({
                "endpoint": self.endpoint.map(|endpoint| endpoint.to_string()),
                "child_pid": pid, "child_before_cleanup": process, "handshake": detail,
            })
        )
    }

    pub(crate) fn require_running(&mut self) -> Result<(), String> {
        match self.child.try_wait() {
            Ok(None) => Ok(()),
            status => Err(self.format_readiness_failure(
                serde_json::json!({"stage": "media_ready_response", "error": {"kind": "owner_not_running"}}),
                status,
            )),
        }
    }

    pub(crate) async fn wait_until_ready(
        &mut self,
        observations: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
        wait: std::time::Duration,
    ) -> Result<(), String> {
        let endpoint = self.endpoint().to_string();
        let outcome = tokio::time::timeout(wait, async {
            while let Some(observation) = observations.recv().await {
                if observation["test_peer_endpoint"] != endpoint {
                    continue;
                }
                if let Some(ready) = observation["test_peer_ready"].as_bool() {
                    return Some((ready, observation["test_peer_failure"].clone()));
                }
            }
            None
        })
        .await;
        let detail = match outcome {
            Ok(Some((true, _))) => return self.require_running(),
            Ok(Some((false, detail))) if !detail.is_null() => detail,
            Ok(Some((false, _))) => {
                serde_json::json!({"stage": "unobserved", "error": {"kind":"unexpected_missing_failure"}})
            }
            Ok(None) => {
                serde_json::json!({"stage": "unobserved", "error": {"kind":"observer_closed"}})
            }
            Err(error) => {
                serde_json::json!({"stage": "unobserved", "deadline_ms": wait.as_millis(),
                "error": {"kind": "observer_deadline", "message": error.to_string()}})
            }
        };
        Err(self.readiness_failure(detail))
    }
}

#[cfg(all(windows, feature = "audio-hardware"))]
impl Drop for KeylessPeer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(all(windows, feature = "audio-hardware"))]
pub(crate) fn start_keyless_peer() -> Option<KeylessPeer> {
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    let executable = match std::env::var_os("KIKI_TEST_KEYLESS_RIO") {
        Some(path) => {
            let path = std::path::PathBuf::from(path);
            assert!(
                path.is_file(),
                "KIKI_TEST_KEYLESS_RIO must name an existing file for keyless verification: {}",
                path.display()
            );
            path
        }
        None => {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/debug/kiki-rio-keyless.test.exe");
            if !path.is_file() {
                eprintln!("SKIP: optional keyless Go fixture absent; required runs must set KIKI_TEST_KEYLESS_RIO");
                return None;
            }
            path
        }
    };
    eprintln!("keyless Rio fixture: {}", executable.display());
    let mut child = KeylessPeer::new(
        Command::new(&executable)
            .arg("-test.run=^TestKeylessFixtureChild$")
            .env("KIKI_RIO_TEST_KEYLESS_CHILD", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = child.child.stdout.take().expect("keyless Rio stdout");
    let (ready, announcement) = std::sync::mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let result = std::io::BufReader::new(stdout)
            .read_line(&mut line)
            .map(|_| line);
        let _ = ready.send(result);
    });
    let line = match announcement.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(Ok(line)) => line,
        result => {
            let detail = match result {
                Ok(Err(error)) => {
                    serde_json::json!({"stage":"announce", "error": {"kind":format!("{:?}",error.kind()), "message":error.to_string(), "os_error":error.raw_os_error()}})
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    serde_json::json!({"stage":"announce", "deadline_ms":5000, "error":{"kind":"deadline"}})
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    serde_json::json!({"stage":"announce", "error":{"kind":"observer_closed"}})
                }
                Ok(Ok(_)) => unreachable!(),
            };
            let failure = child.readiness_failure(detail);
            drop(child);
            let _ = reader.join();
            panic!("{failure}");
        }
    };
    reader.join().expect("keyless Rio readiness reader");
    let address = line
        .trim()
        .strip_prefix("Kiki Rio v3 listening on ")
        .and_then(|value| value.parse::<std::net::SocketAddr>().ok())
        .filter(|endpoint| endpoint.ip().is_loopback() && endpoint.port() != 0);
    let Some(address) = address else {
        let (kind, message) = if line.is_empty() {
            (
                "UnexpectedEof",
                "child stdout closed before the listen announcement",
            )
        } else {
            (
                "invalid_announcement",
                "expected a numeric loopback listen announcement",
            )
        };
        let failure = child.readiness_failure(serde_json::json!({"stage":"announce",
            "error":{"kind":kind,"message":message}}));
        panic!("{failure}");
    };
    child.set_endpoint(address);
    Some(child)
}

pub(crate) struct DelayedStartBackend {
    grammar: &'static str,
    phrase: &'static str,
    entered: TokioMutex<Option<oneshot::Sender<()>>>,
    release: TokioMutex<Option<oneshot::Receiver<()>>>,
}
impl DelayedStartBackend {
    pub(crate) fn new() -> (Self, oneshot::Receiver<()>, oneshot::Sender<()>) {
        Self::with_grammar(r#"["start conversation","[unk]"]"#, "start conversation")
    }

    pub(crate) fn with_grammar(
        grammar: &'static str,
        phrase: &'static str,
    ) -> (Self, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered, wait) = oneshot::channel();
        let (release, held) = oneshot::channel();
        (
            Self {
                grammar,
                phrase,
                entered: TokioMutex::new(Some(entered)),
                release: TokioMutex::new(Some(held)),
            },
            wait,
            release,
        )
    }
}
#[async_trait]
impl RecognizerBackend for DelayedStartBackend {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, SpeechError> {
        assert_eq!(config.grammar_json, self.grammar);
        Ok(SessionHandle::new(1))
    }
    fn push_audio(&self, _: &SessionHandle, _: &AudioChunk) -> Result<(), SpeechError> {
        Ok(())
    }
    async fn swap_grammar(&self, _: &SessionHandle, _: &str) -> Result<(), SpeechError> {
        Ok(())
    }
    async fn partial_result(&self, _: &SessionHandle) -> Result<String, SpeechError> {
        Ok(String::new())
    }
    async fn end_session(&self, _: SessionHandle) -> Result<RecognitionOutcome, SpeechError> {
        if let Some(entered) = self.entered.lock().await.take() {
            let _ = entered.send(());
        }
        if let Some(release) = self.release.lock().await.take() {
            let _ = release.await;
        }
        Ok(RecognitionOutcome::Intent {
            id: self.phrase.into(),
            raw_text: self.phrase.into(),
            confidence: 1.0,
        })
    }
}

#[async_trait]
impl RecognizerBackend for StubRecognizerBackend {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, SpeechError> {
        Ok(SessionHandle::new(config.session_id.len() as u64))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, SpeechError> {
        Ok(String::new())
    }

    async fn end_session(
        &self,
        _session: SessionHandle,
    ) -> Result<RecognitionOutcome, SpeechError> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })
    }
}

pub(crate) struct FailableStubBackend {
    should_fail: AtomicBool,
    next_handle: std::sync::atomic::AtomicU64,
}

impl FailableStubBackend {
    pub(crate) fn new(should_fail: bool) -> Self {
        Self {
            should_fail: AtomicBool::new(should_fail),
            next_handle: std::sync::atomic::AtomicU64::new(1),
        }
    }
}

#[async_trait]
impl RecognizerBackend for FailableStubBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, SpeechError> {
        if self.should_fail.load(Ordering::SeqCst) {
            return Err(SpeechError::SessionInitFailed(
                "injected session start failure".to_string(),
            ));
        }
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, SpeechError> {
        Ok(String::new())
    }

    async fn end_session(
        &self,
        _session: SessionHandle,
    ) -> Result<RecognitionOutcome, SpeechError> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })
    }
}

#[cfg(all(windows, feature = "audio-hardware"))]
type RecognitionEndGate = Arc<
    parking_lot::Mutex<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
>;

pub(crate) struct IntentReturningBackend {
    next_handle: std::sync::atomic::AtomicU64,
    outcome: Arc<std::sync::Mutex<RecognitionOutcome>>,
    observed_audio: Option<tokio::sync::mpsc::UnboundedSender<Vec<i16>>>,
    partial: String,
    #[cfg(all(windows, feature = "audio-hardware"))]
    end_gate: RecognitionEndGate,
}

impl IntentReturningBackend {
    pub(crate) fn new(outcome: RecognitionOutcome) -> Self {
        Self {
            next_handle: std::sync::atomic::AtomicU64::new(1),
            outcome: Arc::new(std::sync::Mutex::new(outcome)),
            observed_audio: None,
            partial: String::new(),
            #[cfg(all(windows, feature = "audio-hardware"))]
            end_gate: Arc::default(),
        }
    }
    pub(crate) fn outcome_handle(&self) -> Arc<std::sync::Mutex<RecognitionOutcome>> {
        self.outcome.clone()
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    pub(crate) fn observe_audio(
        mut self,
        sender: tokio::sync::mpsc::UnboundedSender<Vec<i16>>,
    ) -> Self {
        self.observed_audio = Some(sender);
        self
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    pub(crate) fn with_partial(mut self, partial: &str) -> Self {
        self.partial = partial.to_owned();
        self
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    pub(crate) fn end_gate(&self) -> RecognitionEndGate {
        self.end_gate.clone()
    }
}

#[async_trait]
impl RecognizerBackend for IntentReturningBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, SpeechError> {
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, chunk: &AudioChunk) -> Result<(), SpeechError> {
        if let Some(observed) = &self.observed_audio {
            let _ = observed.send(chunk.samples.clone());
        }
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, SpeechError> {
        Ok(self.partial.clone())
    }

    async fn end_session(
        &self,
        _session: SessionHandle,
    ) -> Result<RecognitionOutcome, SpeechError> {
        #[cfg(all(windows, feature = "audio-hardware"))]
        {
            let gate = self.end_gate.lock().take();
            if let Some((entered, resume)) = gate {
                let _ = entered.send(());
                let _ = resume.await;
            }
        }
        Ok(self
            .outcome
            .lock()
            .expect("intent outcome lock poisoned")
            .clone())
    }
}

pub(crate) struct PartialEmittingBackend {
    next_handle: std::sync::atomic::AtomicU64,
    partial_texts: std::sync::Mutex<std::collections::VecDeque<String>>,
    partial_checkpoint: TokioMutex<Option<DeterministicCheckpoint>>,
}

impl PartialEmittingBackend {
    pub(crate) fn new(partials: Vec<String>) -> Self {
        Self {
            next_handle: std::sync::atomic::AtomicU64::new(1),
            partial_texts: std::sync::Mutex::new(partials.into()),
            partial_checkpoint: TokioMutex::new(None),
        }
    }

    pub(crate) fn with_partial_checkpoint(self, checkpoint: DeterministicCheckpoint) -> Self {
        Self {
            partial_checkpoint: TokioMutex::new(Some(checkpoint)),
            ..self
        }
    }
}

#[async_trait]
impl RecognizerBackend for PartialEmittingBackend {
    async fn start_session(&self, _config: SessionConfig) -> Result<SessionHandle, SpeechError> {
        Ok(SessionHandle::new(
            self.next_handle.fetch_add(1, Ordering::SeqCst),
        ))
    }

    fn push_audio(&self, _session: &SessionHandle, _chunk: &AudioChunk) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn swap_grammar(
        &self,
        _session: &SessionHandle,
        _grammar_json: &str,
    ) -> Result<(), SpeechError> {
        Ok(())
    }

    async fn partial_result(&self, _session: &SessionHandle) -> Result<String, SpeechError> {
        if let Some(mut checkpoint) = self.partial_checkpoint.lock().await.take() {
            checkpoint.wait().await;
        }
        Ok(self
            .partial_texts
            .lock()
            .expect("partials lock poisoned")
            .pop_front()
            .unwrap_or_default())
    }

    async fn end_session(
        &self,
        _session: SessionHandle,
    ) -> Result<RecognitionOutcome, SpeechError> {
        Ok(RecognitionOutcome::Unknown {
            raw_text: String::new(),
        })
    }
}

pub(crate) struct TestHandles {
    pub(crate) fallback_rx: Option<mpsc::Receiver<FallbackRequest>>,
    #[allow(dead_code)]
    pub(crate) audio_chunk_tx: mpsc::Sender<Vec<i16>>,
    #[allow(dead_code)]
    pub(crate) audio_chunk_16k_tx: mpsc::Sender<Vec<i16>>,
    pub(crate) audio_source: Arc<MockAudioSource>,
    pub(crate) overlay_rx: broadcast::Receiver<OverlayPayload>,
    pub(crate) event_sink: Arc<CollectingEventSink>,
    #[allow(dead_code)]
    pub(crate) dcs_cmd_rx: mpsc::Receiver<DcsCommand>,
    #[allow(dead_code)]
    pub(crate) feedback_rx: broadcast::Receiver<PttFeedbackEvent>,
}

pub(crate) struct TestContextConfig {
    pub(crate) backend: Box<dyn RecognizerBackend>,
    pub(crate) session_timeout: Duration,
}

impl Default for TestContextConfig {
    fn default() -> Self {
        Self {
            backend: Box::new(StubRecognizerBackend),
            session_timeout: Duration::from_secs(20),
        }
    }
}

pub(crate) fn make_test_context() -> (PttEventLoopContext, TestHandles) {
    make_test_context_with_config(TestContextConfig::default())
}

pub(crate) fn make_test_context_with_config(
    config: TestContextConfig,
) -> (PttEventLoopContext, TestHandles) {
    let (audio_source, audio_chunk_tx) = MockAudioSource::new();
    let audio_capture: Arc<dyn AudioSource> = audio_source.clone();

    let bridge_client = Arc::new(TokioMutex::new(BridgeClient::new(
        audio_capture.clone(),
        None,
    )));

    #[cfg(feature = "audio-hardware")]
    let (test_mixer, _rio_state) = AudioMixer::new_test(48000);
    #[cfg(not(feature = "audio-hardware"))]
    let test_mixer = AudioMixer::new_test(48000);
    let audio_mixer = Arc::new(ParkingMutex::new(test_mixer));
    let sfx_bank = Arc::new(ParkingMutex::new(SfxBank::empty()));

    let event_sink = Arc::new(CollectingEventSink::new());

    let (active_tx_tx, active_tx_rx) = watch::channel(ActiveTx::None);
    let mut world_model = WorldModel::default();
    world_model.set_active_tx_receiver(active_tx_rx);
    let world_model = Arc::new(RwLock::new(world_model));

    let (dcs_cmd_tx, dcs_cmd_rx) = mpsc::channel::<DcsCommand>(16);
    let (overlay_tx, overlay_rx) = broadcast::channel::<OverlayPayload>(64);
    let (feedback_tx, feedback_rx) = broadcast::channel::<PttFeedbackEvent>(64);
    let core_runtime = Arc::new(RwLock::new(CoreRuntime::new(
        dcs_cmd_tx,
        false,
        overlay_tx.clone(),
        None,
        None,
        None,
    )));
    let session_event_coordinator = Arc::new(SessionEventCoordinator::new(event_sink.clone()));
    {
        let mut runtime = core_runtime
            .try_write()
            .expect("test core_runtime lock should be uncontended");
        runtime.set_session_event_coordinator(Some(session_event_coordinator.clone()));
    }

    let catalog = Arc::new(
        IntentCatalog::load_default().expect("IntentCatalog::load_default failed in test"),
    );
    let grammar_manager = Arc::new(GrammarManager::new(catalog.clone()));
    let (fallback_tx, fallback_rx) = mpsc::channel::<FallbackRequest>(8);
    let orchestrator = RecognitionOrchestrator::new(
        catalog,
        config.backend,
        fallback_tx,
        grammar_manager.clone(),
    );
    let (audio_tx_16k, audio_rx_16k) = mpsc::channel::<Vec<i16>>(256);
    let speech_handle = Arc::new(SpeechHandle::new(
        orchestrator,
        grammar_manager,
        config.session_timeout,
        audio_rx_16k,
    ));

    let ptt_handler = Arc::new(PttHandler::new());
    let session_owner = Arc::new(ParkingMutex::new(SessionOwner::Idle));

    let ctx = PttEventLoopContext {
        ptt_handler,
        bridge_client,
        audio_capture,
        audio_mixer,
        sfx_bank,
        event_sink: event_sink.clone(),
        session_event_coordinator,
        world_model,
        core_runtime,
        active_tx_tx,
        speech_handle,
        session_owner,
        overlay_tx,
        feedback_tx,
    };

    let handles = TestHandles {
        fallback_rx: Some(fallback_rx),
        audio_chunk_tx,
        audio_chunk_16k_tx: audio_tx_16k,
        audio_source,
        overlay_rx,
        event_sink,
        dcs_cmd_rx,
        feedback_rx,
    };

    (ctx, handles)
}

pub(crate) fn make_dispatcher(ctx: &PttEventLoopContext) -> PttDispatcher {
    PttDispatcher::new(ctx.core_runtime.clone(), ctx.world_model.clone(), "test")
}

pub(crate) async fn setup_comms_for_jester(ctx: &PttEventLoopContext) {
    setup_jester_world(ctx.world_model.as_ref()).await;
}

pub(crate) async fn setup_jester_world(
    world_model: &tokio::sync::RwLock<kiki_api::world_model::WorldModel>,
) {
    setup_jester_radios(world_model, 1).await;
}

pub(crate) async fn setup_jester_radios(
    world_model: &tokio::sync::RwLock<kiki_api::world_model::WorldModel>,
    radios: usize,
) {
    world_model
        .write()
        .await
        .update_from_vaicom(&jester_radio_snapshot(radios));
}

pub(crate) fn jester_radio_snapshot(radios: usize) -> kiki_api::world_model::VaicomSnapshot {
    use kiki_api::world_model::{CommsRadio, VaicomSnapshot};
    use kiki_core::comms::CommsRecipient;
    use std::collections::HashMap;

    let mut recipients_map: HashMap<String, HashMap<u64, CommsRecipient>> = HashMap::new();
    let mut jester_map = HashMap::new();
    jester_map.insert(
        1u64,
        CommsRecipient {
            id: 1,
            callsign: "Jester".to_string(),
            freq: Some(251.0),
            ..Default::default()
        },
    );
    recipients_map.insert("Jester".to_string(), jester_map);

    VaicomSnapshot {
        radios: vec![
            CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: None,
                volume: None,
                guard: None,
                intercom: None,
                device_id: None,
            };
            radios
        ],
        recipients: recipients_map,
        ..Default::default()
    }
}

pub(crate) fn ux_events_by_kind(
    event_sink: &CollectingEventSink,
    channel: &str,
    kind: &str,
) -> Vec<serde_json::Value> {
    event_sink
        .events()
        .into_iter()
        .filter_map(|(ch, payload)| {
            if ch == channel && payload.get("kind").and_then(|v| v.as_str()) == Some(kind) {
                Some(payload)
            } else {
                None
            }
        })
        .collect()
}

pub(crate) fn overlay_messages(event_sink: &CollectingEventSink) -> Vec<String> {
    event_sink
        .events()
        .into_iter()
        .filter_map(|(ch, payload)| {
            if ch != "overlay-trigger" {
                return None;
            }
            payload
                .get("message")
                .and_then(|value| value.as_str())
                .map(ToString::to_string)
        })
        .collect()
}

pub(crate) fn as_ux_sink(sink: Arc<CollectingEventSink>) -> Arc<dyn UxEventSink> {
    sink
}
