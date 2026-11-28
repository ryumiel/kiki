use crate::application::HeadlessAdmission;
use crate::audio::AudioSource;
#[cfg(feature = "audio-hardware")]
use crate::audio::DesktopAdmission;
use crate::ptt::channel::PttChannelContext;
use crate::BridgeError;
use futures_util::{Sink, SinkExt};
use kiki_dcs::transport::binary_audio::{encode, BinaryAudioFrame, MSG_TYPE_AUDIO_CAPTURE};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

/// Callback invoked with each audio chunk captured from the stream.
type ChunkObserver = Option<Arc<dyn Fn(&[i16]) + Send + Sync>>;

enum AudioCommand {
    Start {
        session_id: u64,
        context: Option<PttChannelContext>,
        preroll: Vec<u8>,
        ptt_start_ms: u64,
    },
    Chunk {
        session_id: u64,
        data: Vec<u8>,
    },
    FinalFrame {
        session_id: u64,
        data: Vec<u8>,
    },
}

#[derive(Clone)]
pub enum WriterControl {
    Start {
        session_id: u64,
        context: Option<PttChannelContext>,
        preroll: Vec<u8>,
        ptt_start_ms: u64,
    },
    FinalFrame {
        session_id: u64,
        data: Vec<u8>,
    },
}

#[derive(Clone)]
pub struct AudioChunk {
    session_id: u64,
    data: Vec<u8>,
}

#[derive(Serialize)]
struct PttStartMessage {
    #[serde(rename = "type")]
    msg_type: String,
    ptt_channel: Option<PttChannelContext>,
    session_id: u64,
    ptt_start_ms: u64,
}

type BridgeSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub struct BridgeClient {
    connect_url: String,
    control_tx: Option<mpsc::Sender<WriterControl>>,
    ws_audio_tx: Arc<StdMutex<Option<mpsc::Sender<AudioChunk>>>>,
    writer_handle: Option<JoinHandle<()>>,
    connect_task: Option<JoinHandle<()>>,
    managed_launch: Option<String>,
    retiring_writers: Vec<JoinHandle<()>>,
    headless_admission: Option<HeadlessAdmission>,
    #[cfg(feature = "audio-hardware")]
    desktop_audio_admission: Option<Arc<DesktopAdmission>>,
    retiring: bool,
    producer_handle: Option<JoinHandle<()>>,
    retiring_producers: Vec<JoinHandle<()>>,
    pub audio_capture: Arc<dyn AudioSource>,
    pub streaming: Arc<AtomicBool>,
    chunk_observer: ChunkObserver,
    session_counter: u64,
    channel_context: Option<PttChannelContext>,
    cancel_producer: Arc<Notify>,
}

fn encode_capture_frame(data: Vec<u8>, is_final: bool) -> Vec<u8> {
    let frame = BinaryAudioFrame {
        msg_type: MSG_TYPE_AUDIO_CAPTURE,
        sample_rate: 24000,
        is_final,
        payload: data,
    };

    encode(&frame)
}

fn pcm16_to_bytes(samples: &[i16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

async fn close_sink_with_timeout<S>(sink: &mut S)
where
    S: Sink<Message> + Unpin,
{
    let _ = timeout(Duration::from_secs(5), sink.close()).await;
}

#[derive(Default)]
struct WriterAdmission {
    #[cfg(feature = "audio-hardware")]
    desktop: Option<Arc<DesktopAdmission>>,
}

impl WriterAdmission {
    async fn send<S>(&self, sink: &mut S, message: Message) -> Result<bool, S::Error>
    where
        S: Sink<Message> + Unpin,
    {
        #[cfg(feature = "audio-hardware")]
        if let Some(gate) = &self.desktop {
            use std::{future::poll_fn, pin::Pin};

            poll_fn(|cx| Pin::new(&mut *sink).poll_ready(cx)).await?;
            let Some(sent) = gate.publish(|| Pin::new(&mut *sink).start_send(message)) else {
                return Ok(false);
            };
            sent?;
            sink.flush().await?;
            return Ok(true);
        }

        sink.send(message).await?;
        Ok(true)
    }
}

async fn send_sink_with_timeout<S>(
    sink: &mut S,
    admission: &WriterAdmission,
    message: Message,
    session_id: u64,
    frame_name: &str,
) -> Result<(), ()>
where
    S: Sink<Message> + Unpin,
    <S as Sink<Message>>::Error: std::fmt::Display,
{
    match timeout(Duration::from_secs(5), admission.send(sink, message)).await {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(()),
        Ok(Err(error)) => {
            log::warn!(
                "[Bridge] WebSocket send failed for {frame_name} (session {session_id}): {error}"
            );
            close_sink_with_timeout(sink).await;
            Err(())
        }
        Err(_) => {
            log::warn!("[Bridge] WebSocket send timeout for {frame_name} (session {session_id})");
            close_sink_with_timeout(sink).await;
            Err(())
        }
    }
}

async fn writer_loop<S>(
    mut sink: S,
    mut control_rx: mpsc::Receiver<WriterControl>,
    mut audio_rx: mpsc::Receiver<AudioChunk>,
    admission: WriterAdmission,
) where
    S: Sink<Message> + Unpin,
    <S as Sink<Message>>::Error: std::fmt::Display,
{
    let mut current_session: Option<u64> = None;
    let mut control_closed = false;
    let mut audio_closed = false;
    let mut chunks_sent: u64 = 0;

    loop {
        if control_closed && audio_closed {
            break;
        }

        let next_command = tokio::select! {
            biased;
            control = control_rx.recv(), if !control_closed => {
                match control {
                    Some(WriterControl::Start {
                        session_id,
                        context,
                        preroll,
                        ptt_start_ms,
                    }) => Some(AudioCommand::Start {
                        session_id,
                        context,
                        preroll,
                        ptt_start_ms,
                    }),
                    Some(WriterControl::FinalFrame { session_id, data }) => {
                        Some(AudioCommand::FinalFrame { session_id, data })
                    }
                    None => {
                        control_closed = true;
                        None
                    }
                }
            }
            audio = audio_rx.recv(), if !audio_closed => {
                match audio {
                    Some(AudioChunk { session_id, data }) => {
                        Some(AudioCommand::Chunk { session_id, data })
                    }
                    None => {
                        audio_closed = true;
                        None
                    }
                }
            }
        };

        let Some(command) = next_command else {
            continue;
        };

        match command {
            AudioCommand::Start {
                session_id,
                context,
                preroll,
                ptt_start_ms,
            } => {
                let channel_name = context
                    .as_ref()
                    .and_then(|c| c.recipient.as_deref())
                    .unwrap_or("none")
                    .to_string();

                let ptt_start = PttStartMessage {
                    msg_type: "ptt_start".to_string(),
                    ptt_channel: context,
                    session_id,
                    ptt_start_ms,
                };

                let ptt_start_json = match serde_json::to_string(&ptt_start) {
                    Ok(json) => json,
                    Err(error) => {
                        log::warn!(
                            "[Bridge] Failed to serialize ptt_start for session {session_id}: {error}"
                        );
                        continue;
                    }
                };

                if send_sink_with_timeout(
                    &mut sink,
                    &admission,
                    Message::Text(ptt_start_json),
                    session_id,
                    "ptt_start",
                )
                .await
                .is_err()
                {
                    break;
                }

                log::info!(
                    "[Bridge:sid={session_id}] Session started: preroll={}B channel={channel_name}",
                    preroll.len()
                );

                let preroll_binary = encode_capture_frame(preroll, false);
                if send_sink_with_timeout(
                    &mut sink,
                    &admission,
                    Message::Binary(preroll_binary),
                    session_id,
                    "preroll",
                )
                .await
                .is_err()
                {
                    break;
                }

                current_session = Some(session_id);
                chunks_sent = 0;
            }
            AudioCommand::Chunk { session_id, data } => {
                if current_session != Some(session_id) {
                    log::debug!(
                        "[Bridge] Dropping stale audio chunk for session {session_id}; active session: {:?}",
                        current_session
                    );
                    continue;
                }

                let binary = encode_capture_frame(data, false);
                if send_sink_with_timeout(
                    &mut sink,
                    &admission,
                    Message::Binary(binary),
                    session_id,
                    "audio_chunk",
                )
                .await
                .is_err()
                {
                    break;
                }
                chunks_sent += 1;
            }
            AudioCommand::FinalFrame { session_id, data } => {
                if current_session != Some(session_id) {
                    log::debug!(
                        "[Bridge] Dropping stale final frame for session {session_id}; active session: {:?}",
                        current_session
                    );
                    continue;
                }

                let final_binary = encode_capture_frame(data.clone(), true);
                if send_sink_with_timeout(
                    &mut sink,
                    &admission,
                    Message::Binary(final_binary),
                    session_id,
                    "final_frame",
                )
                .await
                .is_err()
                {
                    break;
                }

                log::info!(
                    "[Bridge:sid={session_id}] Session ended: chunks_sent={chunks_sent} final_frame={}B",
                    data.len()
                );

                current_session = None;
            }
        }
    }

    close_sink_with_timeout(&mut sink).await;
}

/// Base WebSocket URL for the Rio audio endpoint (no token).
pub(crate) const RIO_AUDIO_WS_URL: &str = "ws://localhost:8080/audio";

impl BridgeClient {
    #[cfg(test)]
    pub(crate) fn set_test_connect_url(&mut self, url: String) {
        self.connect_url = url;
    }

    pub fn new(audio_capture: Arc<dyn AudioSource>, ipc_token: Option<&str>) -> Self {
        Self {
            connect_url: kiki_core::ipc_token::append_token_query(RIO_AUDIO_WS_URL, ipc_token),
            control_tx: None,
            ws_audio_tx: Arc::new(StdMutex::new(None)),
            writer_handle: None,
            connect_task: None,
            managed_launch: None,
            retiring_writers: Vec::new(),
            headless_admission: None,
            #[cfg(feature = "audio-hardware")]
            desktop_audio_admission: None,
            retiring: false,
            producer_handle: None,
            retiring_producers: Vec::new(),
            audio_capture,
            streaming: Arc::new(AtomicBool::new(false)),
            chunk_observer: None,
            session_counter: 0,
            channel_context: None,
            cancel_producer: Arc::new(Notify::new()),
        }
    }

    pub fn set_chunk_observer(&mut self, observer: ChunkObserver) {
        self.chunk_observer = observer;
    }

    /// Returns the WebSocket URL this client connects to.
    /// Callers should clone the URL, drop the lock, then pass to `connect_ws`.
    pub fn connect_url(&self) -> &str {
        &self.connect_url
    }

    pub async fn connect_ws(
        url: &str,
    ) -> Result<
        (
            mpsc::Sender<WriterControl>,
            mpsc::Sender<AudioChunk>,
            JoinHandle<()>,
        ),
        String,
    > {
        Ok(Self::spawn_writer(
            Self::open_transport(url).await?,
            WriterAdmission::default(),
        ))
    }

    async fn open_transport(url: &str) -> Result<BridgeSocket, String> {
        let safe_url = kiki_core::ipc_token::redact_url_query(url);
        let connect_result = timeout(Duration::from_secs(10), connect_async(url))
            .await
            .map_err(|_| format!("Failed to connect: timeout after 10s ({safe_url})"))?;
        let (socket, _) = connect_result.map_err(|_| format!("Failed to connect to {safe_url}"))?;
        Ok(socket)
    }

    fn spawn_writer<S>(
        socket: S,
        admission: WriterAdmission,
    ) -> (
        mpsc::Sender<WriterControl>,
        mpsc::Sender<AudioChunk>,
        JoinHandle<()>,
    )
    where
        S: Sink<Message> + Unpin + Send + 'static,
        S::Error: std::fmt::Display + Send,
    {
        // The writer never polls reads. Keep the unsplit sink so start_send
        // reaches the WebSocket under admission instead of staging a frame
        // for a later SplitSink flush.
        let (control_tx, control_rx) = mpsc::channel(4);
        let (audio_tx, audio_rx) = mpsc::channel(32);
        let handle = tokio::spawn(writer_loop(socket, control_rx, audio_rx, admission));
        (control_tx, audio_tx, handle)
    }

    pub(crate) fn set_headless_admission(&mut self, admission: HeadlessAdmission) {
        self.headless_admission = Some(admission);
    }

    #[cfg(feature = "audio-hardware")]
    pub(crate) fn set_desktop_audio_admission(&mut self, gate: Arc<DesktopAdmission>) {
        self.desktop_audio_admission = Some(gate);
    }

    pub(crate) fn publish_capture<T>(&self, publish: impl FnOnce() -> T) -> Option<T> {
        if self.retiring {
            return None;
        }
        #[cfg(feature = "audio-hardware")]
        if let Some(gate) = &self.desktop_audio_admission {
            return gate.publish(publish);
        }
        self.audio_capture.allows_capture().then(publish)
    }

    pub(crate) fn publish_capture_control(
        &self,
        sender: &mpsc::Sender<WriterControl>,
        command: WriterControl,
    ) -> Option<Result<(), mpsc::error::TrySendError<()>>> {
        self.publish_capture(|| sender.try_reserve().map(|permit| permit.send(command)))
    }

    fn tracks_retirement(&self) -> bool {
        #[cfg(feature = "audio-hardware")]
        if self.desktop_audio_admission.is_some() {
            return true;
        }
        self.headless_admission.is_some()
    }

    fn can_install_writer(&self) -> bool {
        !self.retiring
            && self.audio_capture.allows_capture()
            && self
                .headless_admission
                .as_ref()
                .is_none_or(HeadlessAdmission::allows_work)
    }

    /// Reserve one connection attempt before spawning it. The task keeps only
    /// a weak bridge reference, and does not start a writer until handback.
    pub(crate) async fn connect_in_background(bridge: &Arc<Mutex<Self>>) {
        let mut client = bridge.lock().await;
        if client.retiring
            || (client.headless_admission.is_none() && !client.audio_capture.allows_capture())
            || client.is_connected_and_alive()
            || client
                .connect_task
                .as_ref()
                .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        let url = client.connect_url.clone();
        let mut admission = client.headless_admission.clone();
        let bridge = Arc::downgrade(bridge);
        client.connect_task = Some(tokio::spawn(async move {
            if let Some(admission) = &mut admission {
                if !admission.wait_until_ready().await {
                    return;
                }
            }
            let socket = match Self::open_transport(&url).await {
                Ok(socket) => socket,
                Err(error) => {
                    log::info!("[Bridge] Background connection unavailable: {error}");
                    return;
                }
            };
            let Some(bridge) = bridge.upgrade() else {
                return;
            };
            let mut client = bridge.lock().await;
            if client.can_install_writer() && !client.is_connected_and_alive() {
                let admission = WriterAdmission {
                    #[cfg(feature = "audio-hardware")]
                    desktop: client.desktop_audio_admission.clone(),
                };
                let (control_tx, audio_tx, writer) = Self::spawn_writer(socket, admission);
                client.install_writer(control_tx, audio_tx, writer);
            }
        }));
    }

    fn retire_writer(&mut self, writer: JoinHandle<()>) {
        writer.abort();
        self.retiring_writers.retain(|task| !task.is_finished());
        self.retiring_writers.push(writer);
    }

    #[cfg(test)]
    pub(crate) fn take_test_connection_task(&mut self) -> Option<JoinHandle<()>> {
        self.connect_task.take()
    }

    pub fn is_connected_and_alive(&self) -> bool {
        self.control_tx.is_some()
            && self
                .writer_handle
                .as_ref()
                .is_some_and(|writer_handle| !writer_handle.is_finished())
    }

    pub(crate) fn capture_ready_for(&self, launch: &str) -> bool {
        self.managed_launch.as_deref() == Some(launch) && self.is_connected_and_alive()
    }

    pub(crate) fn select_managed_launch(&mut self, launch: Option<&str>) {
        if self.managed_launch.as_deref() == launch {
            return;
        }
        if let Some(task) = self.connect_task.take() {
            self.retire_writer(task);
        }
        self.mark_disconnected();
        self.managed_launch = launch.map(str::to_owned);
    }

    pub(crate) fn mark_disconnected(&mut self) {
        log::info!("[Bridge] Marked disconnected — writer dropped");
        self.control_tx = None;
        *self.ws_audio_tx.lock().unwrap() = None;
        if let Some(writer) = self.writer_handle.take() {
            if self.tracks_retirement() {
                self.retire_writer(writer);
            }
        }
        self.channel_context = None;
        // Do NOT abort producer_handle or set streaming=false
    }

    pub fn install_writer(
        &mut self,
        control_tx: mpsc::Sender<WriterControl>,
        audio_tx: mpsc::Sender<AudioChunk>,
        writer_handle: JoinHandle<()>,
    ) {
        if !self.can_install_writer() {
            self.retire_writer(writer_handle);
            return;
        }
        self.control_tx = Some(control_tx);
        *self.ws_audio_tx.lock().unwrap() = Some(audio_tx);
        if let Some(previous) = self.writer_handle.replace(writer_handle) {
            if self.tracks_retirement() {
                self.retire_writer(previous);
            }
        }
        log::info!("[Bridge] Writer installed — connection active");
    }

    #[allow(dead_code)]
    fn spawn_audio_producer(
        streaming: Arc<AtomicBool>,
        audio_capture: Arc<dyn AudioSource>,
        ws_audio_tx: Arc<StdMutex<Option<mpsc::Sender<AudioChunk>>>>,
        session_id: u64,
        chunk_observer: ChunkObserver,
        cancel: Arc<Notify>,
    ) -> JoinHandle<()> {
        tokio::spawn(async move {
            log::info!("[Bridge:sid={session_id}] Audio producer started");
            let chunk_rx_opt = audio_capture.take_chunk_receiver();
            let Some(mut chunk_rx) = chunk_rx_opt else {
                log::warn!("[Bridge:sid={session_id}] chunk receiver unavailable \u{2014} skipping audio producer");
                return;
            };
            loop {
                if !streaming.load(Ordering::SeqCst) {
                    break;
                }
                let notified = cancel.notified();
                tokio::select! {
                    chunk = chunk_rx.recv() => {
                        let Some(audio_chunk) = chunk else { break; };
                        if !audio_capture.allows_capture() {
                            break;
                        }

                        // Always call observer first (local Vosk path)
                        if let Some(observer) = chunk_observer.as_ref() {
                            observer(&audio_chunk);
                        }

                        // Optionally forward to WebSocket (non-blocking)
                        let data = pcm16_to_bytes(&audio_chunk);
                        if let Ok(guard) = ws_audio_tx.try_lock() {
                            if let Some(ref tx) = *guard {
                                match tx.try_send(AudioChunk { session_id, data }) {
                                    Ok(()) => {}
                                    Err(mpsc::error::TrySendError::Full(_)) => {
                                        log::debug!(
                                            "[Bridge] Dropping audio chunk: writer channel full for session {session_id}"
                                        );
                                    }
                                    Err(mpsc::error::TrySendError::Closed(_)) => {
                                        log::debug!(
                                            "[Bridge] WS channel closed for session {session_id}, continuing local-only"
                                        );
                                    }
                                }
                            }
                        }
                    }
                    _ = notified => {
                        log::info!("[Bridge:sid={session_id}] Producer cancelled via Notify");
                        break;
                    }
                }
            }
            audio_capture.return_chunk_receiver(chunk_rx);
            log::info!("[Bridge:sid={session_id}] Audio producer exited");
        })
    }

    fn retain_stopping_producer(&mut self) {
        if let Some(task) = self.producer_handle.take() {
            if self.tracks_retirement() {
                self.retiring_producers.retain(|task| !task.is_finished());
                self.retiring_producers.push(task);
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn start_capture(&mut self) {
        if self.retiring || !self.audio_capture.allows_capture() {
            return;
        }
        // Signal any existing producer to stop cooperatively
        self.streaming.store(false, Ordering::SeqCst);
        self.cancel_producer.notify_one();
        self.retain_stopping_producer();
        // Create a fresh cancel signal for the new producer
        self.cancel_producer = Arc::new(Notify::new());
        self.streaming.store(true, Ordering::SeqCst);
        self.session_counter = self.session_counter.wrapping_add(1);
        self.producer_handle = Some(Self::spawn_audio_producer(
            self.streaming.clone(),
            self.audio_capture.clone(),
            self.ws_audio_tx.clone(),
            self.session_counter,
            self.chunk_observer.clone(),
            self.cancel_producer.clone(),
        ));
    }

    pub fn prepare_start_audio_streaming(
        &mut self,
        channel_context: Option<PttChannelContext>,
        preroll: Vec<u8>,
        ptt_start_ms: u64,
    ) -> Result<(mpsc::Sender<WriterControl>, WriterControl), BridgeError> {
        let control_tx = self
            .control_tx
            .as_ref()
            .ok_or(BridgeError::NotConnected)?
            .clone();
        self.channel_context = channel_context.clone();
        let session_id = self.session_counter;
        let start_command = WriterControl::Start {
            session_id,
            context: channel_context,
            preroll,
            ptt_start_ms,
        };
        Ok((control_tx, start_command))
    }

    #[allow(dead_code)]
    pub(crate) fn stop_audio_streaming(&mut self) {
        let remaining_samples = self.stop_capture();
        self.send_final_frame(&remaining_samples);
    }

    pub(crate) fn stop_capture(&mut self) -> Vec<i16> {
        self.streaming.store(false, Ordering::SeqCst);
        self.cancel_producer.notify_one();
        self.retain_stopping_producer();
        self.channel_context = None;

        self.audio_capture.on_ptt_release()
    }

    pub(crate) fn send_final_frame(&mut self, remaining_samples: &[i16]) {
        let Some(control_tx) = self.control_tx.as_ref().cloned() else {
            return;
        };

        let remaining_bytes = pcm16_to_bytes(remaining_samples);
        match self.publish_capture_control(
            &control_tx,
            WriterControl::FinalFrame {
                session_id: self.session_counter,
                data: remaining_bytes,
            },
        ) {
            None | Some(Ok(())) => {}
            Some(Err(mpsc::error::TrySendError::Full(_))) => {
                log::warn!(
                    "[Bridge] Dropping final audio frame: control channel full (session {})",
                    self.session_counter
                );
            }
            Some(Err(mpsc::error::TrySendError::Closed(_))) => {
                log::warn!(
                    "[Bridge] Failed to send final audio frame: writer channel closed (session {})",
                    self.session_counter
                );
                self.mark_disconnected();
            }
        }
    }

    /// Fence bridge installation and transfer the outstanding transport joins.
    pub(crate) fn begin_shutdown(&mut self) -> Vec<JoinHandle<()>> {
        self.retiring = true;
        self.control_tx = None;
        *self.ws_audio_tx.lock().unwrap() = None;
        let mut tasks = std::mem::take(&mut self.retiring_writers);
        for task in [self.connect_task.take(), self.writer_handle.take()]
            .into_iter()
            .flatten()
        {
            task.abort();
            tasks.push(task);
        }
        self.streaming.store(false, Ordering::SeqCst);
        self.cancel_producer.notify_one();
        tasks.extend(self.producer_handle.take());
        tasks.append(&mut self.retiring_producers);
        self.channel_context = None;
        tasks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioCapture;
    use futures_util::task::{Context, Poll};
    use kiki_dcs::transport::binary_audio::{decode, MSG_TYPE_AUDIO_CAPTURE};
    use std::pin::Pin;
    use std::sync::Arc;
    use tokio::time::{sleep, timeout};

    const TEST_SESSION_ID: u64 = 1;

    #[test]
    fn bridge_client_url_no_token() {
        let capture = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let client = BridgeClient::new(capture, None);
        assert_eq!(client.connect_url(), RIO_AUDIO_WS_URL);
    }

    #[test]
    fn bridge_client_url_with_token() {
        let capture = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let client = BridgeClient::new(capture, Some("abc123"));
        assert_eq!(
            client.connect_url(),
            format!("{RIO_AUDIO_WS_URL}?token=abc123")
        );
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ChannelSinkError {
        Full,
        Closed,
    }

    impl std::fmt::Display for ChannelSinkError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                ChannelSinkError::Full => write!(f, "capture channel full"),
                ChannelSinkError::Closed => write!(f, "capture channel closed"),
            }
        }
    }

    impl std::error::Error for ChannelSinkError {}

    struct ChannelSink {
        tx: mpsc::Sender<Message>,
    }

    impl Sink<Message> for ChannelSink {
        type Error = ChannelSinkError;

        fn poll_ready(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, item: Message) -> Result<(), Self::Error> {
            let this = self.get_mut();
            this.tx.try_send(item).map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => ChannelSinkError::Full,
                mpsc::error::TrySendError::Closed(_) => ChannelSinkError::Closed,
            })
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test]
    async fn desktop_writer_discards_queued_start_when_readiness_returns_after_quit() {
        use std::future::Future;
        use tokio::sync::oneshot;

        struct HeldSink {
            sink: ChannelSink,
            entered: Option<oneshot::Sender<()>>,
            release: oneshot::Receiver<()>,
        }

        impl Sink<Message> for HeldSink {
            type Error = ChannelSinkError;

            fn poll_ready(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                if let Some(entered) = self.entered.take() {
                    let _ = entered.send(());
                }
                Pin::new(&mut self.release)
                    .poll(cx)
                    .map(|result| result.map_err(|_| ChannelSinkError::Closed))
            }

            fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), Self::Error> {
                Pin::new(&mut self.sink).start_send(message)
            }

            fn poll_flush(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Pin::new(&mut self.sink).poll_flush(cx)
            }

            fn poll_close(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Pin::new(&mut self.sink).poll_close(cx)
            }
        }

        let (tx, mut received) = mpsc::channel(2);
        let (entered_tx, entered) = oneshot::channel();
        let (resume, release) = oneshot::channel();
        let sink = HeldSink {
            sink: ChannelSink { tx },
            entered: Some(entered_tx),
            release,
        };
        let gate = Arc::new(DesktopAdmission::default());
        let (control_tx, _audio_tx, writer) = BridgeClient::spawn_writer(
            sink,
            WriterAdmission {
                desktop: Some(gate.clone()),
            },
        );
        control_tx
            .send(WriterControl::Start {
                session_id: 1,
                context: None,
                preroll: vec![1, 2],
                ptt_start_ms: 0,
            })
            .await
            .unwrap();

        timeout(Duration::from_secs(1), entered)
            .await
            .unwrap()
            .unwrap();
        assert!(gate.close());
        resume.send(()).unwrap();
        timeout(Duration::from_secs(1), writer)
            .await
            .unwrap()
            .unwrap();
        assert!(received.recv().await.is_none());
    }

    fn spawn_capture_writer(
        control_capacity: usize,
        audio_capacity: usize,
        sink_capacity: usize,
    ) -> (
        mpsc::Sender<WriterControl>,
        mpsc::Sender<AudioChunk>,
        mpsc::Receiver<Message>,
        JoinHandle<()>,
    ) {
        let (capture_tx, capture_rx) = mpsc::channel(sink_capacity);
        let sink = ChannelSink { tx: capture_tx };
        let (control_tx, control_rx) = mpsc::channel(control_capacity);
        let (audio_tx, audio_rx) = mpsc::channel(audio_capacity);
        let writer_handle = tokio::spawn(writer_loop(
            sink,
            control_rx,
            audio_rx,
            WriterAdmission::default(),
        ));
        (control_tx, audio_tx, capture_rx, writer_handle)
    }

    fn spawn_capture_writer_with_channels(
        control_rx: mpsc::Receiver<WriterControl>,
        audio_rx: mpsc::Receiver<AudioChunk>,
        sink_capacity: usize,
    ) -> (mpsc::Receiver<Message>, JoinHandle<()>) {
        let (capture_tx, capture_rx) = mpsc::channel(sink_capacity);
        let sink = ChannelSink { tx: capture_tx };
        let writer_handle = tokio::spawn(writer_loop(
            sink,
            control_rx,
            audio_rx,
            WriterAdmission::default(),
        ));
        (capture_rx, writer_handle)
    }

    async fn recv_message_or_panic(rx: &mut mpsc::Receiver<Message>, label: &str) -> Message {
        timeout(Duration::from_secs(1), rx.recv())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {label}"))
            .unwrap_or_else(|| panic!("writer closed before {label}"))
    }

    fn assert_binary_payload(message: Message, expected_payload: &[u8], is_final: bool) {
        match message {
            Message::Binary(bytes) => {
                let decoded = decode(&bytes).expect("binary audio frame should decode");
                assert_eq!(
                    decoded.msg_type, MSG_TYPE_AUDIO_CAPTURE,
                    "binary message should be audio-capture type"
                );
                assert_eq!(
                    decoded.sample_rate, 24000,
                    "binary message should use 24kHz sample rate"
                );
                assert_eq!(
                    decoded.payload, expected_payload,
                    "binary payload should match expected bytes"
                );
                assert_eq!(
                    decoded.is_final, is_final,
                    "final-frame marker mismatch for binary message"
                );
            }
            other => panic!("expected binary message, got {other:?}"),
        }
    }

    async fn shutdown_writer(
        control_tx: mpsc::Sender<WriterControl>,
        audio_tx: mpsc::Sender<AudioChunk>,
        writer_handle: JoinHandle<()>,
    ) {
        drop(control_tx);
        drop(audio_tx);
        timeout(Duration::from_secs(1), writer_handle)
            .await
            .expect("writer should stop after channels are dropped")
            .expect("writer task should not panic");
    }

    #[test]
    fn test_ptt_start_message_is_json() {
        let ptt_start = PttStartMessage {
            msg_type: "ptt_start".to_string(),
            ptt_channel: None,
            session_id: TEST_SESSION_ID,
            ptt_start_ms: 0,
        };

        let json = serde_json::to_string(&ptt_start).expect("Serialization failed");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed["type"], "ptt_start");
        assert!(parsed["ptt_channel"].is_null());
    }

    #[test]
    fn test_ptt_start_message_with_channel_context() {
        let ctx = PttChannelContext {
            channel: crate::ptt::PttTxSlot::TX1,
            radio_name: Some("UHF".to_string()),
            frequency_mhz: Some(265.0),
            recipient: Some("Texaco".to_string()),
            recipient_category: Some("Tanker".to_string()),
            recipient_type: crate::ptt::channel::RecipientType::Radio,
        };

        let ptt_start = PttStartMessage {
            msg_type: "ptt_start".to_string(),
            ptt_channel: Some(ctx),
            session_id: TEST_SESSION_ID,
            ptt_start_ms: 0,
        };

        let json = serde_json::to_string(&ptt_start).expect("Serialization failed");
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed["type"], "ptt_start");
        assert!(parsed["ptt_channel"].is_object());
    }

    #[test]
    fn test_audio_chunks_are_binary_frames() {
        let samples: Vec<i16> = vec![100, -200, 300];
        let audio_bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        let frame = kiki_dcs::transport::binary_audio::BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: false,
            payload: audio_bytes.clone(),
        };

        let encoded = kiki_dcs::transport::binary_audio::encode(&frame);

        assert_eq!(encoded[0], 0x02);
        assert_eq!(&encoded[1..5], &24000u32.to_le_bytes());
        assert_eq!(encoded[5], 0x00);

        let decoded = decode(&encoded).expect("decode should succeed");
        assert_eq!(decoded.payload, audio_bytes);
        assert!(!decoded.is_final);
    }

    #[test]
    fn test_ptt_release_sends_binary_final() {
        let samples: Vec<i16> = vec![42, -42];
        let audio_bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        let frame = kiki_dcs::transport::binary_audio::BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: true,
            payload: audio_bytes.clone(),
        };

        let encoded = kiki_dcs::transport::binary_audio::encode(&frame);

        assert_eq!(encoded[5], 0x01);

        let decoded = decode(&encoded).expect("decode should succeed");
        assert!(decoded.is_final);
        assert_eq!(decoded.msg_type, MSG_TYPE_AUDIO_CAPTURE);
        assert_eq!(decoded.payload, audio_bytes);
    }

    #[test]
    fn test_ptt_release_empty_payload_is_valid() {
        let frame = kiki_dcs::transport::binary_audio::BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: true,
            payload: vec![],
        };

        let encoded = kiki_dcs::transport::binary_audio::encode(&frame);

        assert_eq!(encoded.len(), 6);
        assert_eq!(encoded[0], 0x02);
        assert_eq!(encoded[5], 0x01);

        let decoded = decode(&encoded).expect("decode should succeed");
        assert!(decoded.is_final);
        assert!(decoded.payload.is_empty());
    }

    #[test]
    fn test_i16_to_le_bytes_conversion() {
        let samples: Vec<i16> = vec![i16::MIN, 0, i16::MAX];
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        assert_eq!(&bytes[0..2], &[0x00, 0x80]); // i16::MIN LE
        assert_eq!(&bytes[2..4], &[0x00, 0x00]);
        assert_eq!(&bytes[4..6], &[0xFF, 0x7F]); // i16::MAX LE
    }

    #[tokio::test]
    async fn test_writer_sends_frames_in_order() {
        let (control_tx, audio_tx, mut capture_rx, writer_handle) = spawn_capture_writer(8, 8, 32);

        control_tx
            .send(WriterControl::Start {
                session_id: TEST_SESSION_ID,
                context: None,
                preroll: vec![0x10, 0x20],
                ptt_start_ms: 0,
            })
            .await
            .expect("start command should queue");

        let start_message = recv_message_or_panic(&mut capture_rx, "ptt_start text frame").await;
        match start_message {
            Message::Text(text) => {
                let parsed: serde_json::Value =
                    serde_json::from_str(&text).expect("ptt_start should be valid JSON");
                assert_eq!(parsed["type"], "ptt_start", "start frame type mismatch");
                assert!(
                    parsed["ptt_channel"].is_null(),
                    "ptt_channel should be null for this test"
                );
                assert_eq!(parsed["session_id"], TEST_SESSION_ID);
                assert_eq!(parsed["ptt_start_ms"], 0);
            }
            other => panic!("expected text start frame, got {other:?}"),
        }

        let preroll_message = recv_message_or_panic(&mut capture_rx, "preroll frame").await;
        assert_binary_payload(preroll_message, &[0x10, 0x20], false);

        let chunk_payloads = [vec![1, 2], vec![3, 4], vec![5, 6]];
        for payload in chunk_payloads {
            audio_tx
                .send(AudioChunk {
                    session_id: TEST_SESSION_ID,
                    data: payload.clone(),
                })
                .await
                .expect("audio chunk should queue");
            let message = recv_message_or_panic(&mut capture_rx, "audio chunk frame").await;
            assert_binary_payload(message, &payload, false);
        }

        control_tx
            .send(WriterControl::FinalFrame {
                session_id: TEST_SESSION_ID,
                data: vec![0xFA, 0xFB],
            })
            .await
            .expect("final-frame command should queue");

        let final_message = recv_message_or_panic(&mut capture_rx, "final frame").await;
        assert_binary_payload(final_message, &[0xFA, 0xFB], true);

        shutdown_writer(control_tx, audio_tx, writer_handle).await;
    }

    #[tokio::test]
    async fn test_stale_chunks_discarded_by_session_id() {
        let (control_tx, audio_tx, mut capture_rx, writer_handle) = spawn_capture_writer(8, 8, 32);

        control_tx
            .send(WriterControl::Start {
                session_id: TEST_SESSION_ID,
                context: None,
                preroll: vec![0xAA],
                ptt_start_ms: 0,
            })
            .await
            .expect("start command should queue");

        let _ = recv_message_or_panic(&mut capture_rx, "ptt_start text frame").await;
        let _ = recv_message_or_panic(&mut capture_rx, "preroll frame").await;

        audio_tx
            .send(AudioChunk {
                session_id: TEST_SESSION_ID + 1,
                data: vec![9, 9],
            })
            .await
            .expect("stale chunk should queue");
        audio_tx
            .send(AudioChunk {
                session_id: TEST_SESSION_ID,
                data: vec![1, 2, 3],
            })
            .await
            .expect("valid chunk should queue");

        let next_message = recv_message_or_panic(&mut capture_rx, "valid chunk frame").await;
        assert_binary_payload(next_message, &[1, 2, 3], false);

        let no_more = timeout(Duration::from_millis(100), capture_rx.recv()).await;
        assert!(
            no_more.is_err(),
            "stale chunk should be dropped; no additional message expected"
        );

        shutdown_writer(control_tx, audio_tx, writer_handle).await;
    }

    #[tokio::test]
    async fn test_stop_audio_streaming_completes_instantly() {
        let audio_capture = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let mut client = BridgeClient::new(audio_capture, None);

        timeout(Duration::from_millis(10), async {
            client.stop_audio_streaming();
        })
        .await
        .expect("stop_audio_streaming should not block");
    }

    #[tokio::test]
    async fn application_bridge_retirement_retains_capture_producer() {
        let audio = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let mut client = BridgeClient::new(audio, None);
        let (stopped, wait_for_stop) = tokio::sync::oneshot::channel();
        client.producer_handle = Some(tokio::spawn(async move {
            wait_for_stop.await.unwrap();
        }));
        let tasks = client.begin_shutdown();
        let _ = stopped.send(());
        assert_eq!(tasks.len(), 1, "retirement dropped the producer join");
        for task in tasks {
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn application_bridge_rejects_writer_after_retirement() {
        let audio = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let mut client = BridgeClient::new(audio, None);
        let (control_tx, audio_tx, _frames, writer) = spawn_capture_writer(4, 8, 8);
        assert!(client.begin_shutdown().is_empty());
        client.install_writer(control_tx, audio_tx, writer);
        assert!(
            !client.is_connected_and_alive(),
            "retired bridge accepted a late writer"
        );
        let mut rejected = client.begin_shutdown();
        assert_eq!(rejected.len(), 1);
        assert!(rejected.pop().unwrap().await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn application_bridge_retirement_joins_pending_upgrade() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let audio = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let mut bridge = BridgeClient::new(audio, None);
        bridge.connect_url = format!("ws://{}", listener.local_addr().unwrap());
        let bridge = Arc::new(Mutex::new(bridge));

        BridgeClient::connect_in_background(&bridge).await;
        let (_unupgraded_socket, _) = timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut tasks = bridge.lock().await.begin_shutdown();
        assert_eq!(
            tasks.len(),
            1,
            "retirement must receive the pending connection"
        );
        let pending = tasks.pop().unwrap();
        assert!(timeout(Duration::from_secs(2), pending)
            .await
            .unwrap()
            .unwrap_err()
            .is_cancelled());
        assert!(!bridge.lock().await.is_connected_and_alive());
    }

    #[tokio::test]
    async fn test_rapid_ptt_toggle_100_cycles() {
        let audio_capture = Arc::new(AudioCapture::new()) as Arc<dyn AudioSource>;
        let mut client = BridgeClient::new(audio_capture, None);

        let (control_tx, audio_tx, _capture_rx, writer_handle) = spawn_capture_writer(16, 64, 2048);
        client.install_writer(control_tx, audio_tx, writer_handle);

        timeout(Duration::from_secs(5), async {
            for _ in 0..100 {
                let preroll = client.audio_capture.on_ptt_press();
                let preroll_bytes = pcm16_to_bytes(&preroll);
                client.start_capture();
                let (control_tx, start_command) = client
                    .prepare_start_audio_streaming(None, preroll_bytes, 0)
                    .expect("client should be connected");
                control_tx
                    .send(start_command)
                    .await
                    .expect("start command should queue");
                sleep(Duration::from_millis(1)).await;
                client.stop_audio_streaming();
            }
        })
        .await
        .expect("100 rapid start/stop cycles should finish within 5 seconds");

        for task in client.begin_shutdown() {
            let _ = task.await;
        }
    }

    #[tokio::test]
    async fn test_control_channel_priority_over_audio() {
        let (control_tx, control_rx) = mpsc::channel(8);
        let (audio_tx, audio_rx) = mpsc::channel(32);

        control_tx
            .send(WriterControl::Start {
                session_id: TEST_SESSION_ID,
                context: None,
                preroll: vec![0x11],
                ptt_start_ms: 0,
            })
            .await
            .expect("start command should queue");

        for idx in 0..32u8 {
            audio_tx
                .try_send(AudioChunk {
                    session_id: TEST_SESSION_ID,
                    data: vec![idx],
                })
                .expect("audio channel should accept up to capacity");
        }

        control_tx
            .send(WriterControl::FinalFrame {
                session_id: TEST_SESSION_ID,
                data: vec![0xFE],
            })
            .await
            .expect("final-frame command should queue");

        let (mut capture_rx, writer_handle) =
            spawn_capture_writer_with_channels(control_rx, audio_rx, 64);

        let _ = recv_message_or_panic(&mut capture_rx, "ptt_start text frame").await;
        let _ = recv_message_or_panic(&mut capture_rx, "preroll frame").await;
        let next = recv_message_or_panic(&mut capture_rx, "priority final frame").await;
        assert_binary_payload(next, &[0xFE], true);

        drop(control_tx);
        drop(audio_tx);
        timeout(Duration::from_secs(1), writer_handle)
            .await
            .expect("writer should stop after channels close")
            .expect("writer should not panic");
    }
}
