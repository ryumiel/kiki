//! One attachment and its device owner. The UI only exchanges bounded commands
//! and snapshots with this worker; no provider or service process lives here.
use crate::client::{ClientSnapshot, ConversationMode, TranscriptEntry, TranscriptRole};
use crate::client_state::SnapshotSource;
use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::native_client::{self, Decoder, Direction};
use crate::native_media::{DeviceMedia, FinalAudio};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(target_os = "macos")]
use std::fs;
use std::io::{Read, Write};
#[cfg(target_os = "macos")]
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[cfg(all(test, target_os = "macos"))]
#[path = "client_transport_offline_peer_driver.rs"]
mod client_transport_offline_peer_driver;

#[cfg(all(test, target_os = "macos"))]
#[path = "client_transport_live_training_driver.rs"]
mod client_transport_live_training_driver;

#[path = "client_endpoint.rs"]
mod client_endpoint;
use client_endpoint::ClientStream;
pub(crate) use client_endpoint::Endpoint;

const TICK: Duration = Duration::from_millis(10);
const SILENCE: Duration = Duration::from_secs(5);
const MEDIA_LIMIT: usize = 384 * 1024;
const CONTROL_LIMIT: usize = 128 * 1024;
const TOTAL_LIMIT: usize = 512 * 1024;
const MAX_CONTROL: usize = 15;

type Reply = oneshot::Sender<Result<ClientSnapshot, DesktopCommandError>>;

pub(crate) enum Command {
    Start(Reply),
    Ptt(bool, Reply),
    End(Option<Reply>),
    Select(String, String, Reply),
    #[cfg(all(test, target_os = "macos"))]
    InjectSamples(Vec<f32>),
    #[cfg(all(test, target_os = "macos"))]
    InspectMedia(oneshot::Sender<Value>),
    #[cfg(all(test, target_os = "macos"))]
    DrainOutput(usize),
    #[cfg(all(test, target_os = "macos"))]
    FailInput,
    Stop,
}

pub(crate) struct ClientTransport {
    tx: mpsc::SyncSender<Command>,
    end_tx: mpsc::SyncSender<Command>,
    pub(crate) urgent_end: Arc<AtomicBool>,
    pub(crate) stopped: Arc<AtomicBool>,
    join: Mutex<Option<thread::JoinHandle<()>>>,
    snapshot: Arc<SnapshotSource>,
}

impl ClientTransport {
    pub(crate) fn spawn(path: impl Into<Endpoint>, snapshot: Arc<SnapshotSource>) -> Self {
        let path = path.into();
        let (tx, rx) = mpsc::sync_channel(32);
        let (end_tx, end_rx) = mpsc::sync_channel(1);
        let urgent_end = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let end = Arc::clone(&urgent_end);
        let stop = Arc::clone(&stopped);
        let owner_snapshot = Arc::clone(&snapshot);
        let join = thread::Builder::new()
            .name("native-client".into())
            .spawn(move || Worker::new(path, snapshot, rx, end_rx, end, stop).run())
            .expect("native client worker");
        Self {
            tx,
            end_tx,
            urgent_end,
            stopped,
            join: Mutex::new(Some(join)),
            snapshot: owner_snapshot,
        }
    }
    #[cfg(test)]
    pub(crate) fn finished_for_test(snapshot: Arc<SnapshotSource>) -> Self {
        // Run the actual worker shutdown path without connecting or creating media.
        let (tx, rx) = mpsc::sync_channel(32);
        let (end_tx, end_rx) = mpsc::sync_channel(1);
        let urgent_end = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(true));
        let end = urgent_end.clone();
        let stop = stopped.clone();
        let state = snapshot.clone();
        let endpoint = Endpoint::select(
            Default::default(),
            Some(std::ffi::OsStr::new("tcp://127.0.0.1:1")),
        )
        .unwrap();
        let join = thread::spawn(move || Worker::new(endpoint, state, rx, end_rx, end, stop).run());
        let deadline = Instant::now() + Duration::from_secs(3);
        while !join.is_finished() {
            assert!(
                Instant::now() < deadline,
                "test worker shutdown exceeded bound"
            );
            thread::yield_now();
        }
        Self {
            tx,
            end_tx,
            urgent_end,
            stopped,
            join: Mutex::new(Some(join)),
            snapshot,
        }
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn test_set_endpoint(&self, endpoint: &str) {
        self.snapshot.lock().endpoint = endpoint.into();
    }
    pub(crate) fn snapshot_source(&self) -> &SnapshotSource {
        &self.snapshot
    }

    pub(crate) fn snapshot(&self) -> ClientSnapshot {
        self.snapshot.lock().clone()
    }
    pub(crate) fn send(&self, command: Command) -> Result<(), DesktopCommandError> {
        let channel = if matches!(command, Command::End(_)) {
            &self.end_tx
        } else {
            &self.tx
        };
        channel.try_send(command).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => unavailable("client command queue is full"),
            mpsc::TrySendError::Disconnected(_) => unavailable(
                "Native client worker stopped; explicitly Connect / Recover, then Start",
            ),
        })
    }
    pub(crate) fn end_finished(&self) -> Option<ClientSnapshot> {
        // A stop request is not cleanup completion. Reap only a finished handle;
        // joining then confirms all native ownership was dropped before recovery.
        if self
            .join
            .lock()
            .as_ref()
            .is_some_and(|join| !join.is_finished())
        {
            return None;
        }
        self.stop();
        let mut snapshot = self.snapshot.lock();
        snapshot.operation_active = false;
        snapshot.ptt_pressed = false;
        snapshot.service_ready = false;
        snapshot.authorized = false;
        snapshot.provider_ready = false;
        snapshot.core_ready = false;
        snapshot.input_ready = false;
        snapshot.output_ready = false;
        Some(snapshot.clone())
    }
    pub(crate) fn end_now(&self) {
        self.urgent_end.store(true, Ordering::Release);
        let _ = self.end_tx.try_send(Command::End(None));
    }
    pub(crate) fn mark_end(&self) {
        self.urgent_end.store(true, Ordering::Release);
    }
    #[cfg(not(target_os = "ios"))]
    pub(crate) fn close_for_restart(&self) {
        self.retire();
        self.snapshot.lock().restart_required = true;
    }
    pub(crate) fn retire(&self) {
        self.mark_end();
        let (send, mut receive) = oneshot::channel();
        let _ = self.send(Command::End(Some(send)));
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline && !self.stopped.load(Ordering::Acquire) {
            if !matches!(receive.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
                break;
            }
            thread::sleep(TICK);
        }
        self.stop();
    }
    pub(crate) fn cleanup_complete(&self) -> bool {
        self.join.lock().is_none()
    }
    pub(crate) fn stop(&self) {
        self.urgent_end.store(true, Ordering::Release);
        self.stopped.store(true, Ordering::Release);
        let _ = self.tx.try_send(Command::Stop);
        let deadline = Instant::now() + Duration::from_secs(2);
        while self
            .join
            .lock()
            .as_ref()
            .is_some_and(|join| !join.is_finished())
            && Instant::now() < deadline
        {
            thread::sleep(TICK);
        }
        let mut owner = self.join.lock();
        if owner.as_ref().is_some_and(thread::JoinHandle::is_finished) {
            if owner.take().is_some_and(|join| join.join().is_err()) {
                self.snapshot.lock().recovery = "Native client worker cleanup failed".into();
            }
        } else if owner.is_some() {
            self.snapshot.lock().recovery = "Native client worker is still cleaning up".into();
        }
    }
}

fn unavailable(message: impl Into<String>) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

struct Line {
    bytes: Vec<u8>,
    sent: usize,
    media: bool,
    end: bool,
    request_id: Option<i32>,
}

struct Pending {
    kind: &'static str,
    deadline: Instant,
    reply: Option<Reply>,
    requested_ready: Option<bool>,
    empty_release: bool,
    sent: bool,
    operation_id: Option<String>,
}

struct RetiredRequest {
    kind: &'static str,
    deadline: Instant,
    operation_id: Option<String>,
}

struct Output {
    id: i32,
    count: u64,
    played: u64,
    done: bool,
    last_report: Instant,
}

struct Upload {
    utterance: i32,
    frames: VecDeque<Vec<i16>>,
    count: Option<u64>,
    next: u64,
}

struct Worker {
    endpoint: Endpoint,
    snapshot: Arc<SnapshotSource>,
    rx: mpsc::Receiver<Command>,
    end_rx: mpsc::Receiver<Command>,
    urgent_end: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    #[cfg(unix)]
    socket: Option<ClientStream>,
    decoder: Option<Decoder>,
    writer: VecDeque<Line>,
    media_bytes: usize,
    control_bytes: usize,
    pending: HashMap<i32, Pending>,
    retired_requests: HashMap<i32, RetiredRequest>,
    end_in_flight: bool,
    end_fenced: bool,
    end_completed: bool,
    next_request: i32,
    next_utterance: i32,
    next_transcript: u64,
    pending_transcript: Option<(TranscriptRole, String)>,
    operation: Option<String>,
    ended_operation: Option<String>,
    press_pending: Option<i32>,
    pressed: Option<i32>,
    desired_hold: bool,
    upload: Option<Upload>,
    output: Option<Output>,
    retired_outputs: HashSet<i32>,
    media: Option<DeviceMedia>,
    hello: bool,
    mode: Option<ConversationMode>,
    ready_sent: bool,
    readiness_request: Option<i32>,
    last_received: Instant,
    last_write_progress: Instant,
    end_writer_since: Option<Instant>,
    last_heartbeat: Instant,
    next_attach: Instant,
    last_progress: Instant,
    held_since: Option<Instant>,
    #[cfg(all(test, target_os = "macos"))]
    live_metrics: LiveMetrics,
}

#[cfg(all(test, target_os = "macos"))]
#[derive(Default)]
struct LiveMetrics {
    released: Option<Instant>,
    first_pcm_ms: Option<f64>,
    first_non_silent_sample: Option<u64>,
    first_non_silent_played_ms: Option<f64>,
    completed: bool,
    played: u64,
    queued_while_held: u64,
    output_id: Option<i32>,
    // Qualification only: retain bounded exact admitted PCM and real cursor observations.
    pcm: Vec<u8>,
    cursor_timeline: Vec<(i32, u64, f64)>,
}

impl Worker {
    fn new(
        path: impl Into<Endpoint>,
        snapshot: Arc<SnapshotSource>,
        rx: mpsc::Receiver<Command>,
        end_rx: mpsc::Receiver<Command>,
        urgent_end: Arc<AtomicBool>,
        stopped: Arc<AtomicBool>,
    ) -> Self {
        let now = Instant::now();
        Self {
            endpoint: path.into(),
            snapshot,
            rx,
            end_rx,
            urgent_end,
            stopped,
            #[cfg(unix)]
            socket: None,
            decoder: None,
            writer: VecDeque::new(),
            media_bytes: 0,
            control_bytes: 0,
            pending: HashMap::new(),
            retired_requests: HashMap::new(),
            end_in_flight: false,
            end_fenced: false,
            end_completed: false,
            next_request: 0,
            next_utterance: 0,
            next_transcript: 0,
            pending_transcript: None,
            operation: None,
            ended_operation: None,
            press_pending: None,
            pressed: None,
            desired_hold: false,
            upload: None,
            output: None,
            retired_outputs: HashSet::new(),
            media: None,
            hello: false,
            mode: None,
            ready_sent: false,
            readiness_request: None,
            last_received: now,
            last_write_progress: now,
            end_writer_since: None,
            last_heartbeat: now,
            next_attach: now,
            last_progress: now,
            held_since: None,
            #[cfg(all(test, target_os = "macos"))]
            live_metrics: LiveMetrics::default(),
        }
    }
    fn run(&mut self) {
        while !self.stopped.load(Ordering::Acquire) {
            #[cfg(target_os = "ios")]
            if self.media.as_ref().is_some_and(DeviceMedia::retired) {
                self.command(Command::End(None));
                self.write();
                self.disconnect("iOS media or foreground authority retired; explicitly Connect / Recover, then Start");
                break;
            }

            if self.urgent_end.swap(false, Ordering::AcqRel) {
                self.local_end();
                self.end_fenced = true;
                self.end_completed = false;
            }
            while let Ok(command) = self.end_rx.try_recv() {
                self.command(command);
            }
            while let Ok(command) = self.rx.try_recv() {
                self.command(command);
            }
            if self.stopped.load(Ordering::Acquire) {
                break;
            }
            if self.decoder.is_none() && Instant::now() >= self.next_attach {
                self.attach();
            }
            self.read();
            self.check_deadlines();
            self.poll_media();
            self.pump_upload();
            if self.hello && self.last_heartbeat.elapsed() >= Duration::from_secs(1) {
                let _ = self.queue(json!({"type":"heartbeat"}), false);
                self.last_heartbeat = Instant::now();
            }
            self.write();
            thread::sleep(TICK);
        }
        self.local_end();
        #[cfg(target_os = "ios")]
        let reason = self.snapshot.lock().recovery.clone();
        #[cfg(not(target_os = "ios"))]
        let reason = "client stopped".to_string();
        self.disconnect(&reason);
    }
    fn attach(&mut self) {
        self.next_attach = Instant::now() + Duration::from_secs(1);
        if self.media.as_ref().is_some_and(|media| !media.is_ready()) {
            self.snapshot.lock().recovery = "Device cleanup or route failed; restart Kiki".into();
            return;
        }
        match self.endpoint.connect() {
            Ok(socket) => {
                self.socket = Some(socket);
                self.decoder = Decoder::new(Direction::Server).ok();
                self.last_received = Instant::now();
                self.last_heartbeat = Instant::now();
                let Ok(version) = crate::native_client::protocol_version() else {
                    self.disconnect("Native client profile is invalid");
                    return;
                };
                if self
                    .issue("hello", json!({"version":version}), None)
                    .is_err()
                {
                    self.disconnect("cannot send hello");
                }
            }
            Err(reason) => {
                self.snapshot.lock().recovery = reason;
                #[cfg(target_os = "ios")]
                self.stopped.store(true, Ordering::Release);
            }
        }
    }
    fn command(&mut self, command: Command) {
        match command {
            Command::Stop => self.stopped.store(true, Ordering::Release),
            #[cfg(all(test, target_os = "macos"))]
            Command::InjectSamples(samples) => {
                if let Some(media) = &self.media {
                    media.test_capture_samples(&samples);
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::InspectMedia(reply) => {
                let _ = reply.send(json!({
                    "capturing": self.media.as_ref().is_some_and(DeviceMedia::is_capturing),
                    "output_active": self.output.is_some(),
                    "output_samples": self.output.as_ref().map_or(0, |output| output.count),
                    "output_done": self.output.as_ref().is_some_and(|output| output.done),
                    "played_samples": self.output.as_ref().map_or(0, |output| output.played),
                    "live": {
                        "first_pcm_ms": self.live_metrics.first_pcm_ms,
                        "first_non_silent_sample": self.live_metrics.first_non_silent_sample,
                        "first_non_silent_played_ms": self.live_metrics.first_non_silent_played_ms,
                        "completed": self.live_metrics.completed,
                        "played": self.live_metrics.played,
                        "queued_while_held": self.live_metrics.queued_while_held,
                        "output_id": self.live_metrics.output_id,
                        "cursor_timeline": self.live_metrics.cursor_timeline,
                        "completed_pcm_base64": self.live_metrics.completed.then(|| STANDARD.encode(&self.live_metrics.pcm)),
                        "qualification": "actual CPAL/CoreAudio accounted cursor, observed at 50 ms polling; not acoustic onset"
                    }
                }));
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::DrainOutput(frames) => {
                if let Some(media) = &mut self.media {
                    media.test_drain_output(frames);
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::FailInput => {
                if let Some(media) = &self.media {
                    media.test_fail_input();
                }
            }
            Command::End(reply) => {
                if !self.local_end() {
                    self.snapshot.lock().recovery =
                        "Device media unavailable; explicitly Connect / Recover, then Start".into();
                }
                self.end_fenced = true;
                self.end_completed = false;
                if self.end_in_flight {
                    if let Some(reply) = reply {
                        let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    }
                    return;
                }
                let id = self.operation.clone();
                if self.hello {
                    self.end_in_flight =
                        self.issue("end", json!({"operation_id":id}), reply).is_ok();
                } else {
                    self.disconnect("End closed the pending attachment");
                    if let Some(reply) = reply {
                        let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    }
                }
            }
            Command::Select(kind, name, reply) => {
                let mut s = self.snapshot.lock();
                let list = if kind == "input" {
                    &s.available_inputs
                } else {
                    &s.available_outputs
                };
                if self.operation.is_some()
                    || self.pending.values().any(|p| p.kind == "start")
                    || !list.iter().any(|n| n == &name)
                {
                    let _ = reply.send(Err(unavailable(
                        "end the operation or choose an available device",
                    )));
                    return;
                }
                if kind == "input" {
                    s.selected_input = Some(name);
                } else {
                    s.selected_output = Some(name);
                }
                drop(s);
                self.disconnect("Reconnecting with selected devices");
                let _ = reply.send(Ok(self.snapshot.lock().clone()));
            }
            Command::Start(reply) => {
                if self.operation.is_some() {
                    let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    return;
                }
                if self.end_in_flight
                    || (self.end_fenced && !self.end_completed)
                    || !self.hello
                    || !self.ready_sent
                    || self.pending.values().any(|p| p.kind == "start")
                {
                    let _ = reply.send(Err(unavailable("Rio attachment or devices are not ready")));
                    return;
                }
                self.end_fenced = false;
                self.end_completed = false;
                let _ = self.issue("start", json!({}), Some(reply));
            }
            Command::Ptt(pressed, reply) => {
                self.desired_hold = pressed;
                if !pressed {
                    if self.press_pending.is_none() && self.pressed.is_some() {
                        self.release();
                    }
                    let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    return;
                }
                if self.pressed.is_some() || self.press_pending.is_some() {
                    let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    return;
                }
                if self.upload.is_some()
                    || !self.ready_sent
                    || self.pending.values().any(|pending| {
                        pending.kind == "ptt_release" || pending.kind == "input_abort"
                    })
                {
                    let _ = reply.send(Err(unavailable(
                        "input is still settling or devices are unavailable",
                    )));
                    self.desired_hold = false;
                    return;
                }
                let Some(operation) = self.operation.clone() else {
                    self.desired_hold = false;
                    let _ = reply.send(Err(unavailable("no admitted operation")));
                    return;
                };
                let (interrupted, played) = match self.interrupt_output() {
                    Ok(position) => position,
                    Err(()) => {
                        self.disconnect("device output interruption failed");
                        let _ = reply.send(Err(unavailable("device output interruption failed")));
                        return;
                    }
                };
                let Some(utterance) = self.next_utterance.checked_add(1) else {
                    self.disconnect("utterance identifiers exhausted");
                    let _ = reply.send(Err(unavailable("utterance identifiers exhausted")));
                    return;
                };
                self.next_utterance = utterance;
                match self.issue("ptt_press", json!({"operation_id":operation,"utterance_id":utterance,"interrupted_output_id":interrupted,"played_samples":played}), Some(reply)) {
                    Ok(id) => self.press_pending = Some(id), Err(_) => self.desired_hold = false,
                }
            }
        }
    }
    fn issue(
        &mut self,
        kind: &'static str,
        fields: Value,
        reply: Option<Reply>,
    ) -> Result<i32, ()> {
        if kind != "end"
            && self
                .pending
                .values()
                .filter(|pending| pending.kind != "end")
                .count()
                + self.retired_requests.len()
                >= MAX_CONTROL
        {
            if let Some(reply) = reply {
                let _ = reply.send(Err(unavailable("control capacity exhausted")));
            }
            return Err(());
        }
        let Some(id) = self.next_request.checked_add(1) else {
            self.disconnect("request identifiers exhausted");
            return Err(());
        };
        self.next_request = id;
        let requested_ready = (kind == "media_ready")
            .then(|| fields["ready"].as_bool())
            .flatten();
        let empty_release = kind == "ptt_release" && fields["final_samples"] == 0;
        let operation_id = (kind == "outcomes")
            .then(|| fields["operation_id"].as_str().map(str::to_owned))
            .flatten();
        let mut value = fields;
        value["type"] = json!(kind);
        value["request_id"] = json!(id);
        let deadline = Instant::now()
            + match kind {
                "hello" => Duration::from_secs(5),
                "start" | "ptt_press" => Duration::from_secs(12),
                "end" => Duration::from_secs(7),
                _ => Duration::from_secs(2),
            };
        if self.queue(value, false).is_err() {
            if let Some(reply) = reply {
                let _ = reply.send(Err(unavailable("control writer is full")));
            }
            return Err(());
        }
        self.pending.insert(
            id,
            Pending {
                kind,
                deadline,
                reply,
                requested_ready,
                empty_release,
                sent: false,
                operation_id,
            },
        );
        if kind == "media_ready" {
            self.readiness_request = Some(id);
        }
        if kind == "end" {
            self.end_writer_since = Some(Instant::now());
        }
        Ok(id)
    }
    fn queue(&mut self, value: Value, media: bool) -> Result<(), ()> {
        let end = value["type"] == "end";
        let request_id = value["request_id"]
            .as_i64()
            .and_then(|id| id.try_into().ok());
        let bytes = native_client::encode(Direction::Client, &value).map_err(|_| ())?;
        let length = bytes.len();
        if self.media_bytes + self.control_bytes + length > TOTAL_LIMIT
            || (media && self.media_bytes + length > MEDIA_LIMIT)
            || (!media && self.control_bytes + length > CONTROL_LIMIT - if end { 0 } else { 256 })
        {
            return Err(());
        }
        if media {
            self.media_bytes += length;
        } else {
            self.control_bytes += length;
        }
        if self.writer.is_empty() {
            self.last_write_progress = Instant::now();
        }
        self.writer.push_back(Line {
            bytes,
            sent: 0,
            media,
            end,
            request_id,
        });
        Ok(())
    }
    fn write(&mut self) {
        #[cfg(unix)]
        while let (Some(socket), Some(line)) = (self.socket.as_mut(), self.writer.front_mut()) {
            match socket.write(&line.bytes[line.sent..]) {
                Ok(0) => {
                    self.disconnect("Rio socket closed");
                    break;
                }
                Ok(count) => {
                    self.last_write_progress = Instant::now();
                    if let Some(id) = line.request_id {
                        if let Some(pending) = self.pending.get_mut(&id) {
                            pending.sent = true;
                        }
                    }
                    line.sent += count;
                    if line.media {
                        self.media_bytes -= count;
                    } else {
                        self.control_bytes -= count;
                    }
                    if line.sent == line.bytes.len() {
                        self.writer.pop_front();
                    } else {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.disconnect("Rio socket write failed");
                    break;
                }
            }
        }
        if self.writer.is_empty() {
            self.end_writer_since = None;
        }
    }
    fn read(&mut self) {
        #[cfg(unix)]
        {
            let mut buffer = [0u8; 8192];
            for _ in 0..8 {
                let result = match self.socket.as_mut() {
                    Some(socket) => socket.read(&mut buffer),
                    None => return,
                };
                match result {
                    Ok(0) => {
                        self.disconnect("Rio connection closed");
                        return;
                    }
                    Ok(count) => {
                        let mut values = Vec::new();
                        let valid = self.decoder.as_mut().is_some_and(|decoder| {
                            decoder
                                .push(&buffer[..count], &mut |v| values.push(v))
                                .is_ok()
                        });
                        if !valid {
                            self.disconnect("Rio sent an incompatible native client frame. Update both Rio and the client");
                            return;
                        }
                        self.last_received = Instant::now();
                        for value in values {
                            self.receive(value);
                            if self.socket.is_none() {
                                return;
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return,
                    Err(_) => {
                        self.disconnect("Rio socket read failed");
                        return;
                    }
                }
            }
        }
    }
    fn wire_mode(value: &Value) -> Option<ConversationMode> {
        match value["mode"].as_str()? {
            "dcs" => Some(ConversationMode::Dcs),
            "general" => Some(ConversationMode::General),
            "training" => Some(ConversationMode::Training),
            _ => None,
        }
    }
    fn receive(&mut self, value: Value) {
        if self.urgent_end.swap(false, Ordering::AcqRel) {
            self.local_end();
            self.end_fenced = true;
            self.end_completed = false;
        }
        let kind = value["type"].as_str().unwrap_or_default();
        if !self.hello && kind != "hello_reply" {
            self.disconnect(
                "Rio native client handshake is incompatible. Update both Rio and the client",
            );
            return;
        }
        match kind {
            "reply" | "hello_reply" => self.reply(value),
            "heartbeat" => {}
            "status" => {
                if Self::wire_mode(&value) != self.mode {
                    self.disconnect(
                        "Rio changed conversation mode. Update both Rio and the client",
                    );
                    return;
                }
                let mut s = self.snapshot.lock();
                s.core_ready = value["core"] == "ready";
                s.provider_ready = !self.end_fenced && value["provider"] == "ready";
                let reason = value["reason"].as_str().unwrap_or("unknown");
                if let Some(op) = self.operation.as_deref() {
                    if value["operation_id"].as_str() != Some(op) {
                        drop(s);
                        self.local_end();
                        // Rio retired authority; connectivity cannot resume this operation.
                        let mut s = self.snapshot.lock();
                        if s.input_ready && s.output_ready {
                            s.recovery = recovery_guidance(reason).unwrap_or_else(|| {
                                format!("Voice operation ended ({reason}). Explicitly Start a new operation when ready.")
                            });
                        }
                        return;
                    }
                }
                // Ordinary status/heartbeat updates must not hide a local media fault.
                if s.input_ready && s.output_ready {
                    if let Some(guidance) = recovery_guidance(reason) {
                        s.recovery = guidance;
                    }
                }
            }
            "transcript" => {
                if value.get("role").is_some() && self.mode != Some(ConversationMode::Training) {
                    self.disconnect(
                        "Rio sent an incompatible transcript role. Update both Rio and the client",
                    );
                    return;
                }
                if self.operation.is_some()
                    && value["operation_id"].as_str() == self.operation.as_deref()
                {
                    let role = match value["role"].as_str() {
                        Some("tower") => TranscriptRole::Tower,
                        Some("instructor") => TranscriptRole::Instructor,
                        _ if value["speaker"] == "pilot" => TranscriptRole::Pilot,
                        _ => TranscriptRole::Rio,
                    };
                    let text = value["text"].as_str().unwrap_or_default().to_owned();
                    let mut s = self.snapshot.lock();
                    let existing = self
                        .pending_transcript
                        .as_ref()
                        .filter(|(pending_role, _)| *pending_role == role)
                        .and_then(|(_, id)| s.transcript.iter().position(|entry| &entry.id == id));
                    let id = if let Some(index) = existing {
                        s.transcript[index].text = text;
                        s.transcript[index].id.clone()
                    } else {
                        let Some(id) = self.next_transcript.checked_add(1) else {
                            drop(s);
                            self.disconnect("Transcript identity exhausted; restart Kiki");
                            return;
                        };
                        self.next_transcript = id;
                        let id = id.to_string();
                        s.transcript.push(TranscriptEntry {
                            id: id.clone(),
                            role,
                            text,
                        });
                        if s.transcript.len() > 128 {
                            s.transcript.remove(0);
                        }
                        id
                    };
                    self.pending_transcript = if value["final"] == true {
                        None
                    } else {
                        Some((role, id))
                    };
                }
            }
            "outcome" => self.outcomes(std::slice::from_ref(&value["record"])),
            "outcomes_snapshot" => {
                let id = value["request_id"].as_i64().unwrap_or_default() as i32;
                if let Some(pending) = self.pending.remove(&id) {
                    if pending.kind != "outcomes"
                        || value["operation_id"].as_str() != pending.operation_id.as_deref()
                    {
                        self.disconnect("unexpected outcome completion");
                        return;
                    }
                    if value["retention"] == "not_retained" {
                        let mut snapshot = self.snapshot.lock();
                        snapshot
                            .observed_actions
                            .push("Outcomes: not_retained".into());
                        while snapshot.observed_actions.len() > 128 {
                            snapshot.observed_actions.remove(0);
                        }
                    } else if let Some(records) = value["records"].as_array() {
                        self.outcomes(records);
                    }
                    if let Some(reply) = pending.reply {
                        let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    }
                } else if let Some(retired) = self.retired_requests.remove(&id) {
                    if retired.kind != "outcomes"
                        || value["operation_id"].as_str() != retired.operation_id.as_deref()
                    {
                        self.disconnect("unexpected outcome completion");
                    }
                } else {
                    self.disconnect("unknown outcome completion");
                }
            }
            "output_audio" => self.output_audio(&value),
            "output_done" => self.output_done(&value),
            "output_abort" => {
                if value["operation_id"].as_str() == self.operation.as_deref()
                    && self
                        .output
                        .as_ref()
                        .is_some_and(|o| value["output_id"] == o.id)
                    && self.interrupt_output().is_err()
                {
                    self.disconnect("device output interruption failed");
                }
            }
            "input_aborted" => {
                if value["operation_id"].as_str() == self.operation.as_deref()
                    && (self.pressed.is_some_and(|id| value["utterance_id"] == id)
                        || self
                            .upload
                            .as_ref()
                            .is_some_and(|upload| value["utterance_id"] == upload.utterance))
                {
                    self.abort_input("Rio retired input");
                } else if value["operation_id"].as_str() == self.operation.as_deref()
                    && self.press_pending.is_some()
                    && value["utterance_id"] == self.next_utterance
                {
                    self.disconnect("Rio aborted pending input");
                }
            }
            _ => self.disconnect("unexpected Rio message"),
        }
    }
    fn reply(&mut self, value: Value) {
        let id = value["request_id"].as_f64().unwrap_or_default() as i32;
        let Some(pending) = self.pending.remove(&id) else {
            if let Some(retired) = self.retired_requests.remove(&id) {
                if retired.kind != "outcomes" {
                    return;
                }
            }
            self.disconnect(if value["type"] == "hello_reply" {
                "Rio native client handshake is incompatible. Update both Rio and the client"
            } else {
                "unmatched Rio reply"
            });
            return;
        };
        if (pending.kind == "hello") != (value["type"] == "hello_reply") {
            self.disconnect(
                "Rio native client handshake is incompatible. Update both Rio and the client",
            );
            return;
        }
        if pending.kind == "outcomes" {
            self.disconnect("unexpected outcome completion");
            return;
        }
        let result = value["result"].as_str().unwrap_or_default();
        let operation = value["operation_id"].as_str().map(str::to_owned);
        if pending.kind == "media_ready" && self.readiness_request != Some(id) {
            return;
        }
        if pending.kind == "hello" {
            let version_matches = crate::native_client::protocol_version()
                .is_ok_and(|version| value["version"].as_f64() == Some(f64::from(version)));
            let mode = Self::wire_mode(&value);
            if !version_matches || mode.is_none() || result != "ok" {
                self.disconnect(
                    if !version_matches || value["reason"] == "unsupported_version" {
                        "Rio native client version is incompatible. Update both Rio and the client"
                    } else {
                        "Rio denied native attachment"
                    },
                );
                return;
            }
            self.mode = mode;
            self.hello = true;
            {
                let mut s = self.snapshot.lock();
                s.conversation_mode = self.mode;
                s.core_applicable = Some(mode == Some(ConversationMode::Dcs));
                s.service_ready = true;
                s.authorized = true;
                s.recovery = "Connected; check devices, then Start".into();
            }
            self.prepare_media();
        } else if pending.kind == "media_ready" {
            self.readiness_request = None;
            self.ready_sent = result == "ok"
                && pending.requested_ready == Some(true)
                && self.media.as_ref().is_some_and(DeviceMedia::is_ready);
            if result != "ok" {
                self.snapshot.lock().recovery = "Rio rejected media readiness".into();
            } else if self.ready_sent {
                let mut snapshot = self.snapshot.lock();
                snapshot.input_ready = true;
                snapshot.output_ready = true;
                snapshot.recovery = "Rio media ready; Start is available".into();
            }
        } else if pending.kind == "start" && result == "ok" && !self.end_fenced {
            if let Some(op) = operation.clone() {
                if self
                    .media
                    .as_mut()
                    .is_some_and(|m| m.new_operation(&op).is_ok())
                {
                    self.operation = Some(op);
                    self.retired_outputs.clear();
                    self.next_utterance = 0;
                    let mut s = self.snapshot.lock();
                    let Some(generation) = s.operation_generation.checked_add(1) else {
                        drop(s);
                        self.disconnect("operation generations exhausted");
                        return;
                    };
                    s.operation_generation = generation;
                    s.operation_active = true;
                    s.provider_ready = true;
                    s.recovery = "Voice operation ready".into();
                } else {
                    self.local_end();
                    self.disconnect("device owner cannot begin voice operation");
                }
            } else {
                self.disconnect("Start lacked operation identity");
            }
        } else if pending.kind == "ptt_press" {
            self.press_pending = None;
            if result == "ok" && operation.as_deref() != self.operation.as_deref() {
                self.disconnect("Rio press reply had the wrong operation");
                if let Some(reply) = pending.reply {
                    let _ = reply.send(Err(unavailable("Rio press reply had the wrong operation")));
                }
                return;
            }
            if result == "ok" && operation.as_deref() == self.operation.as_deref() {
                self.pending_transcript = None;
                let utterance = self.next_utterance;
                self.pressed = Some(utterance);
                if self.desired_hold {
                    let op = self.operation.clone().unwrap_or_default();
                    if self.media.as_mut().is_some_and(|m| {
                        #[cfg(all(test, target_os = "macos"))]
                        if self.snapshot.lock().selected_input.as_deref() == Some("fixture mic") {
                            let rate = match std::env::var("KIKI_TEST_CAPTURE_RATE").as_deref() {
                                Ok("48000") => 48_000,
                                _ => 24_000,
                            };
                            return m.admit_test(&op, &utterance.to_string(), rate, 1).is_ok();
                        }
                        m.admit(&op, &utterance.to_string()).is_ok()
                    }) {
                        #[cfg(all(test, target_os = "macos"))]
                        {
                            self.live_metrics = LiveMetrics::default();
                        }
                        self.upload = Some(Upload {
                            utterance,
                            frames: VecDeque::new(),
                            count: None,
                            next: 0,
                        });
                        self.held_since = Some(Instant::now());
                        self.snapshot.lock().ptt_pressed = true;
                    } else {
                        self.abort_input("microphone admission failed");
                    }
                } else {
                    self.release();
                }
            }
        } else if pending.kind == "ptt_release" {
            if pending.empty_release
                && result == "invalid"
                && operation.is_none()
                && value["reason"] == "input_invalid"
                && self.operation.is_some()
                && !self.end_fenced
            {
                return;
            }
            if pending.empty_release
                || result != "ok"
                || operation.as_deref() != self.operation.as_deref()
            {
                self.disconnect("Rio rejected the input release");
                return;
            }
        } else if pending.kind == "end" && result == "ok" {
            self.end_in_flight = false;
            self.end_completed = true;
            if let Some(op) = self.ended_operation.clone() {
                if self
                    .issue("outcomes", json!({"operation_id":op}), None)
                    .is_err()
                {
                    self.disconnect("cannot query retained outcomes");
                    return;
                }
            }
            if !self.ready_sent
                && self.media.as_ref().is_some_and(DeviceMedia::is_ready)
                && self
                    .issue("media_ready", json!({"ready":true}), None)
                    .is_err()
            {
                self.disconnect("cannot renew media readiness after End");
                return;
            }
        } else if pending.kind == "end" {
            self.end_in_flight = false;
            self.end_completed = true;
        }
        if result != "ok" && pending.kind != "hello" {
            let reason = value["reason"].as_str().unwrap_or("unknown");
            self.snapshot.lock().recovery =
                recovery_guidance(reason).unwrap_or_else(|| format!("Rio {result}: {reason}"));
        }
        if let Some(reply) = pending.reply {
            let response = if result == "ok" {
                Ok(self.snapshot.lock().clone())
            } else {
                let reason = value["reason"].as_str().unwrap_or("unknown");
                Err(unavailable(
                    recovery_guidance(reason).unwrap_or_else(|| format!("Rio {result}: {reason}")),
                ))
            };
            let _ = reply.send(response);
        }
    }
    fn prepare_media(&mut self) {
        let (input, output) = {
            let s = self.snapshot.lock();
            (s.selected_input.clone(), s.selected_output.clone())
        };
        #[cfg(all(test, target_os = "macos"))]
        if input.as_deref() == Some("fixture mic") && output.as_deref() == Some("fixture speaker") {
            self.media = Some(DeviceMedia::test_idle());
            let _ = self.issue("media_ready", json!({"ready":true}), None);
            return;
        }
        #[cfg(all(test, target_os = "macos"))]
        if input.as_deref() == Some("fixture mic") {
            if let Some(output) = output.as_deref() {
                match DeviceMedia::test_idle_with_output(output) {
                    Ok(media) => {
                        self.media = Some(media);
                        let _ = self.issue("media_ready", json!({"ready":true}), None);
                    }
                    Err(error) => {
                        self.snapshot.lock().recovery = format!("Device media unavailable: {error}")
                    }
                }
                return;
            }
        }
        match (input, output) {
            (Some(input), Some(output)) => match DeviceMedia::ready(&input, &output) {
                Ok(media) => {
                    self.media = Some(media);
                    let _ = self.issue("media_ready", json!({"ready":true}), None);
                }
                Err(error) => {
                    self.snapshot.lock().recovery = if cfg!(target_os = "ios") {
                        format!("Device media unavailable: {error}. Allow Microphone in iOS Settings, return foreground with a usable audio route, then explicitly Connect / Recover and Start")
                    } else {
                        format!("Device media unavailable: {error}")
                    };
                }
            },
            _ => self.snapshot.lock().recovery = "Choose available input and output devices".into(),
        }
    }
    fn output_audio(&mut self, value: &Value) {
        if value["operation_id"].as_str() != self.operation.as_deref() {
            return;
        }
        let Some(id) = value["output_id"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
        else {
            return;
        };
        if self.retired_outputs.contains(&id) || self.press_pending.is_some() {
            return;
        }
        let Some(start) = value["start_sample"].as_u64() else {
            return;
        };
        let Some(encoded) = value["pcm_base64"].as_str() else {
            return;
        };
        let Ok(bytes) = STANDARD.decode(encoded) else {
            self.output_fault("invalid PCM");
            return;
        };
        let pcm: Vec<i16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        if self.output.is_none() {
            if start != 0
                || self.media.as_mut().is_none_or(|m| {
                    #[cfg(all(test, target_os = "macos"))]
                    if self.snapshot.lock().selected_output.as_deref() == Some("fixture speaker") {
                        return m
                            .begin_output_test(
                                self.operation.as_deref().unwrap_or_default(),
                                &id.to_string(),
                                48_000,
                            )
                            .is_err();
                    }
                    m.begin_output(
                        self.operation.as_deref().unwrap_or_default(),
                        &id.to_string(),
                    )
                    .is_err()
                })
            {
                self.output_fault("output admission failed");
                return;
            }
            self.output = Some(Output {
                id,
                count: 0,
                played: 0,
                done: false,
                last_report: Instant::now(),
            });
        }
        if self
            .output
            .as_ref()
            .is_none_or(|o| o.id != id || o.count != start)
            || self.media.as_mut().is_none_or(|m| {
                m.queue_output(
                    self.operation.as_deref().unwrap_or_default(),
                    &id.to_string(),
                    start,
                    &pcm,
                )
                .is_err()
            })
        {
            self.output_fault("output sequence failed");
            return;
        }
        #[cfg(all(test, target_os = "macos"))]
        if let Some(released) = self.live_metrics.released {
            self.live_metrics.output_id = Some(id);
            if self.live_metrics.pcm.len().saturating_add(bytes.len()) <= 5_760_000 {
                self.live_metrics.pcm.extend_from_slice(&bytes);
            } else {
                panic!("qualification PCM bound exceeded");
            }
            if self.live_metrics.first_pcm_ms.is_none() {
                self.live_metrics.first_pcm_ms = Some(released.elapsed().as_secs_f64() * 1000.0);
            }
            if self.live_metrics.first_non_silent_sample.is_none() {
                self.live_metrics.first_non_silent_sample = pcm
                    .iter()
                    .position(|sample| i32::from(*sample).abs() >= 128)
                    .map(|index| start + index as u64);
            }
        }
        if let Some(output) = &mut self.output {
            output.count += pcm.len() as u64;
        }
    }
    fn output_done(&mut self, value: &Value) {
        if value["operation_id"].as_str() != self.operation.as_deref() {
            return;
        }
        let Some(id) = value["output_id"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
        else {
            return;
        };
        if self.retired_outputs.contains(&id) || self.press_pending.is_some() {
            return;
        }
        let Some(count) = value["final_samples"].as_u64() else {
            return;
        };
        if self
            .output
            .as_ref()
            .is_none_or(|o| o.id != id || o.count != count)
            || self.media.as_mut().is_none_or(|m| {
                m.done_output(
                    self.operation.as_deref().unwrap_or_default(),
                    &id.to_string(),
                    count,
                )
                .is_err()
            })
        {
            self.output_fault("output final count failed");
            return;
        }
        if let Some(output) = &mut self.output {
            output.done = true;
        }
    }
    fn poll_media(&mut self) {
        if self.pressed.is_some() && self.media.as_ref().is_some_and(|media| !media.is_ready()) {
            self.abort_input("capture device changed or failed");
            return;
        }
        if let Some(since) = self.held_since {
            if since.elapsed() >= Duration::from_secs(20) {
                self.abort_input("held PTT expired");
            }
        }
        if self.output.is_none() || self.last_progress.elapsed() < Duration::from_millis(50) {
            return;
        }
        self.last_progress = Instant::now();
        match self.media.as_mut().map(DeviceMedia::progress) {
            Some(Ok(progress)) => {
                let Some(output) = self.output.as_mut() else {
                    return;
                };
                if progress.cursor < output.played || progress.cursor > output.count {
                    self.output_fault("device cursor regressed");
                    return;
                }
                let done = progress.complete && output.done && progress.cursor == output.count;
                #[cfg(all(test, target_os = "macos"))]
                {
                    assert!(
                        self.live_metrics.cursor_timeline.len() < 2400,
                        "qualification cursor bound exceeded"
                    );
                    if let Some(released) = self.live_metrics.released {
                        self.live_metrics.cursor_timeline.push((
                            output.id,
                            progress.cursor,
                            released.elapsed().as_secs_f64() * 1000.0,
                        ));
                    }
                    self.live_metrics.played = progress.cursor;
                    self.live_metrics.completed = done;
                    if self.live_metrics.first_non_silent_played_ms.is_none()
                        && self
                            .live_metrics
                            .first_non_silent_sample
                            .is_some_and(|index| progress.cursor > index)
                    {
                        self.live_metrics.first_non_silent_played_ms = self
                            .live_metrics
                            .released
                            .map(|released| released.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                let send = progress.cursor > output.played
                    || done
                    || output.last_report.elapsed() >= Duration::from_millis(100);
                let id = output.id;
                output.played = progress.cursor;
                if send {
                    output.last_report = Instant::now();
                }
                if done
                    && self.media.as_mut().is_none_or(|m| {
                        m.finish_output(
                            self.operation.as_deref().unwrap_or_default(),
                            &id.to_string(),
                        )
                        .is_err()
                    })
                {
                    self.output_fault("output cleanup failed");
                    return;
                }
                if send {
                    let state = if done { "complete" } else { "playing" };
                    let value = json!({"type":"playback","operation_id":self.operation,"output_id":id,"played_samples":progress.cursor,"state":state});
                    if self.queue(value, false).is_err() {
                        self.disconnect("playback report capacity exhausted");
                        return;
                    }
                }
                if done {
                    self.retired_outputs.insert(id);
                    self.output = None;
                }
            }
            Some(Err(_)) => self.output_fault("device playback fault"),
            None => self.output_fault("device playback unavailable"),
        }
    }
    fn output_fault(&mut self, reason: &str) {
        if let Some(output) = self.output.take() {
            let cursor = self
                .media
                .as_mut()
                .and_then(|m| {
                    m.interrupt(
                        self.operation.as_deref().unwrap_or_default(),
                        &output.id.to_string(),
                    )
                    .ok()
                })
                .unwrap_or(output.played);
            self.retired_outputs.insert(output.id);
            if self.queue(json!({"type":"playback","operation_id":self.operation,"output_id":output.id,"played_samples":cursor,"state":"aborted"}), false).is_err() {
                self.disconnect("cannot report aborted playback");
                return;
            }
        }
        self.snapshot.lock().recovery = reason.into();
        self.revoke_readiness();
    }
    fn interrupt_output(&mut self) -> Result<(Option<i32>, u64), ()> {
        let Some(output) = self.output.take() else {
            return Ok((None, 0));
        };
        let cursor = self
            .media
            .as_mut()
            .ok_or(())?
            .interrupt(
                self.operation.as_deref().unwrap_or_default(),
                &output.id.to_string(),
            )
            .map_err(|_| ())?;
        self.retired_outputs.insert(output.id);
        Ok((Some(output.id), cursor))
    }
    fn release(&mut self) {
        #[cfg(all(test, target_os = "macos"))]
        {
            self.live_metrics = LiveMetrics {
                released: Some(Instant::now()),
                queued_while_held: self.live_metrics.queued_while_held,
                ..LiveMetrics::default()
            };
        }
        let Some(utterance) = self.pressed.take() else {
            return;
        };
        self.held_since = None;
        self.snapshot.lock().ptt_pressed = false;
        let Some(operation) = self.operation.clone() else {
            return;
        };
        let final_audio = if self.media.as_ref().is_some_and(DeviceMedia::is_capturing) {
            self.media
                .as_mut()
                .and_then(|m| m.release(&operation, &utterance.to_string()).ok())
        } else {
            Some(FinalAudio {
                frames: vec![],
                final_samples: 0,
            })
        };
        match final_audio {
            Some(audio) => {
                let upload = self.upload.get_or_insert_with(|| Upload {
                    utterance,
                    frames: VecDeque::new(),
                    count: None,
                    next: 0,
                });
                upload.frames.extend(audio.frames);
                upload.count = Some(audio.final_samples);
            }
            None => {
                self.pressed = Some(utterance);
                self.abort_input("capture failed");
            }
        }
    }
    fn pump_upload(&mut self) {
        if let (Some(utterance), Some(operation)) = (self.pressed, self.operation.clone()) {
            match self
                .media
                .as_mut()
                .map(|media| media.drain_input(&operation, &utterance.to_string()))
            {
                Some(Ok(frames)) => {
                    if let Some(upload) = self.upload.as_mut() {
                        // Bound the second handoff as well as the capture worker queue.
                        if upload.frames.len() + frames.len() > 64 {
                            self.abort_input("capture upload capacity exhausted");
                            return;
                        }
                        upload.frames.extend(frames);
                    }
                }
                _ => {
                    self.abort_input("capture streaming failed");
                    return;
                }
            }
        }
        for _ in 0..32 {
            if self.urgent_end.load(Ordering::Acquire) {
                return;
            }
            let before = self
                .upload
                .as_ref()
                .map(|upload| (upload.next, upload.frames.len()));
            self.pump_one_upload();
            let after = self
                .upload
                .as_ref()
                .map(|upload| (upload.next, upload.frames.len()));
            if after.is_none() || before == after {
                return;
            }
        }
    }
    fn pump_one_upload(&mut self) {
        let Some(upload) = self.upload.as_ref() else {
            return;
        };
        let Some(operation) = self.operation.clone() else {
            self.upload = None;
            return;
        };
        if let Some(frame) = upload.frames.front() {
            let frame_len = frame.len();
            let mut bytes = Vec::with_capacity(frame.len() * 2);
            for sample in frame {
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
            let next = upload.next;
            let value = json!({"type":"input_audio","operation_id":operation,"utterance_id":upload.utterance,"start_sample":next,"pcm_base64":STANDARD.encode(bytes)});
            if self.queue(value, true).is_ok() {
                #[cfg(all(test, target_os = "macos"))]
                if self.pressed.is_some() {
                    self.live_metrics.queued_while_held += 1;
                }
                if let Some(upload) = self.upload.as_mut() {
                    upload.next += frame_len as u64;
                    upload.frames.pop_front();
                }
            }
            return;
        }
        let Some(count) = upload.count else {
            return;
        };
        let (utterance, next) = (upload.utterance, upload.next);
        if count != next {
            self.abort_input("capture count mismatch");
            return;
        }
        if self
            .issue(
                "ptt_release",
                json!({"operation_id":operation,"utterance_id":utterance,"final_samples":count}),
                None,
            )
            .is_ok()
        {
            self.upload = None;
        }
    }
    fn abort_input(&mut self, reason: &str) {
        self.pending_transcript = None;
        let utterance = self
            .pressed
            .take()
            .or_else(|| self.upload.as_ref().map(|u| u.utterance));
        self.upload = None;
        let partial_media = self.writer.iter().any(|line| line.media && line.sent > 0);
        self.writer.retain(|line| !line.media || line.sent > 0);
        self.media_bytes = self
            .writer
            .iter()
            .filter(|line| line.media)
            .map(|line| line.bytes.len() - line.sent)
            .sum();
        self.held_since = None;
        self.desired_hold = false;
        self.snapshot.lock().ptt_pressed = false;
        if let Some(media) = self.media.as_mut() {
            media.end();
        }
        if partial_media {
            self.disconnect("input retired during partial wire frame");
            return;
        }
        if let (Some(operation), Some(utterance)) = (self.operation.clone(), utterance) {
            let _ = self.issue(
                "input_abort",
                json!({"operation_id":operation,"utterance_id":utterance}),
                None,
            );
        }
        self.snapshot.lock().recovery = reason.into();
        self.revoke_readiness();
    }
    fn local_end(&mut self) -> bool {
        self.readiness_request = None;
        let mut media_available = true;
        if let Some(media) = self.media.as_mut() {
            media.end();
            media_available = media.is_ready();
            if !media_available {
                self.ready_sent = false;
                let mut snapshot = self.snapshot.lock();
                snapshot.input_ready = false;
                snapshot.output_ready = false;
            }
        }
        self.pending_transcript = None;
        self.desired_hold = false;
        self.press_pending = None;
        self.pressed = None;
        self.upload = None;
        self.output = None;
        self.held_since = None;
        if let Some(op) = self.operation.take() {
            self.ended_operation = Some(op);
        }
        self.writer.retain(|line| line.sent > 0 || line.end);
        self.media_bytes = self
            .writer
            .iter()
            .filter(|l| l.media)
            .map(|l| l.bytes.len() - l.sent)
            .sum();
        self.control_bytes = self
            .writer
            .iter()
            .filter(|l| !l.media)
            .map(|l| l.bytes.len() - l.sent)
            .sum();
        for (id, pending) in self.pending.drain().collect::<Vec<_>>() {
            if pending.kind == "end" {
                self.pending.insert(id, pending);
                continue;
            }
            if pending.sent {
                self.retired_requests.insert(
                    id,
                    RetiredRequest {
                        kind: pending.kind,
                        deadline: pending.deadline,
                        operation_id: pending.operation_id,
                    },
                );
            }
            if let Some(reply) = pending.reply {
                let _ = reply.send(Err(unavailable("operation ended")));
            }
        }
        let mut s = self.snapshot.lock();
        s.operation_active = false;
        s.ptt_pressed = false;
        s.provider_ready = false;
        // Readiness loss includes intentional lifecycle retirement. It does not
        // diagnose failed cleanup or replace the caller's causal disconnect.
        media_available
    }
    fn revoke_readiness(&mut self) {
        self.ready_sent = false;
        self.readiness_request = None;
        {
            let mut s = self.snapshot.lock();
            s.input_ready = false;
            s.output_ready = false;
        }
        if self.hello {
            let _ = self.issue("media_ready", json!({"ready":false}), None);
        }
    }
    fn outcomes(&mut self, records: &[Value]) {
        let mut s = self.snapshot.lock();
        for record in records {
            let op = record["operation_id"].as_str();
            if op != self.operation.as_deref() && op != self.ended_operation.as_deref() {
                continue;
            }
            let entry = format!(
                "{} {} {}: {}",
                record["trace_id"].as_str().unwrap_or_default(),
                record["result"].as_str().unwrap_or_default(),
                record["intent_id"].as_str().unwrap_or_default(),
                record["reason"].as_str().unwrap_or_default()
            );
            if !s.observed_actions.contains(&entry) {
                s.observed_actions.push(entry.chars().take(4096).collect());
            }
        }
        while s.observed_actions.len() > 128 {
            s.observed_actions.remove(0);
        }
    }
    fn check_deadlines(&mut self) {
        if self.decoder.is_none() {
            return;
        }
        if self.last_received.elapsed() >= SILENCE {
            self.disconnect("Rio heartbeat timed out");
            return;
        }
        if !self.writer.is_empty() && self.last_write_progress.elapsed() >= SILENCE {
            self.disconnect("Rio writer blocked");
            return;
        }
        if self.end_writer_since.is_some_and(|since| {
            !self.writer.is_empty() && since.elapsed() >= Duration::from_millis(500)
        }) {
            self.disconnect("End could not clear the socket writer promptly");
            return;
        }
        if let Some(kind) = self
            .pending
            .values()
            .find(|p| p.deadline <= Instant::now())
            .map(|p| p.kind)
        {
            self.disconnect(&format!("Rio {kind} deadline expired"));
            return;
        }
        if self
            .retired_requests
            .values()
            .any(|retired| retired.deadline <= Instant::now())
        {
            self.disconnect("Rio retired completion deadline expired");
        }
    }
    fn disconnect(&mut self, reason: &str) {
        #[cfg(target_os = "ios")]
        self.stopped.store(true, Ordering::Release);
        // Revoke the public attachment projection before cleanup or socket loss.
        {
            let mut s = self.snapshot.lock();
            s.service_ready = false;
            s.authorized = false;
            s.provider_ready = false;
            s.core_ready = false;
            s.conversation_mode = None;
            s.core_applicable = None;
            s.input_ready = false;
            s.output_ready = false;
            s.recovery = reason.into();
        }
        self.hello = false;
        self.mode = None;
        self.local_end();
        #[cfg(unix)]
        {
            self.socket = None;
        }
        if let Some(mut decoder) = self.decoder.take() {
            let _had_partial_line = decoder.buffered_bytes() != 0;
            let _ = decoder.finish();
        }
        self.ready_sent = false;
        self.readiness_request = None;
        self.end_in_flight = false;
        self.end_fenced = false;
        self.end_completed = false;
        self.retired_requests.clear();
        self.next_request = 0;
        self.next_utterance = 0;
        if self.media.as_ref().is_some_and(DeviceMedia::is_ready) {
            self.media = None;
        }
        self.writer.clear();
        self.end_writer_since = None;
        self.media_bytes = 0;
        self.control_bytes = 0;
        for (_, pending) in self.pending.drain() {
            if let Some(reply) = pending.reply {
                let _ = reply.send(Err(unavailable(reason)));
            }
        }
        let mut s = self.snapshot.lock();
        s.recovery = reason.into();
        s.transcript.clear();
        s.observed_actions.clear();
        self.next_attach = Instant::now() + Duration::from_secs(1);
    }
}

fn recovery_guidance(reason: &str) -> Option<String> {
    match reason {
        "configure_native_provider" | "provider_unavailable" | "PROVIDER_LOST" => Some(format!(
            "Rio provider unavailable ({reason}). Check the provider configuration, credentials/authentication and connection in Rio, then explicitly Start a new operation."
        )),
        "TRAINING_ROLE_VOICE_UNAVAILABLE" => Some(
            "Training tower audio unavailable. Start or restore the local MLX Audio service and run a synthesis preflight, then explicitly Start a new operation.".into(),
        ),
        "TRAINING_INSTRUCTOR_UNAVAILABLE" => Some(
            "Training Flight Instructor unavailable. Check the Realtime service connection and Rio authentication, then explicitly Start a new operation.".into(),
        ),
        "TRAINING_DIRECTOR_UNAVAILABLE" => Some(
            "Training Scenario Director unavailable. Check the cloud text service connection and Rio authentication, then explicitly Start a new operation.".into(),
        ),
        "TRAINING_TRANSCRIPTION_UNAVAILABLE" => Some(
            "Training transcription unavailable. Check the speech recognition service connection and Rio authentication, then explicitly Start a new operation.".into(),
        ),
        "TRAINING_RESPONSE_INVALID" => Some(
            "Training response could not be used safely. Check Rio diagnostics for the failed response, then explicitly Start a new operation.".into(),
        ),
        "media_not_ready" | "READINESS_LOST" => Some(format!(
            "Client media unavailable ({reason}). Check microphone permission and input/output devices, then explicitly Start a new operation when ready."
        )),
        _ => None,
    }
}

fn inspect_endpoint(path: &Path) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        return Err("Native client socket trust requires macOS".into());
    }
    #[cfg(target_os = "macos")]
    {
        let profile: Value =
            serde_json::from_str(include_str!("../../../contracts/native-client-v2.json"))
                .map_err(|_| "Native client profile is invalid")?;
        let max_path = profile["max_socket_path_bytes"]
            .as_u64()
            .ok_or("Native client profile has no path limit")?;
        let relative = profile["socket_relative_path"]
            .as_str()
            .ok_or("Native client profile has no socket path")?;
        if !path.is_absolute()
            || !path.ends_with(Path::new(relative))
            || path.as_os_str().as_encoded_bytes().len() as u64 > max_path
        {
            return Err("Choose a shorter absolute shared KIKI_DATA_DIR".into());
        }
        let mut current = PathBuf::from("/");
        let root = fs::symlink_metadata(&current).map_err(|_| "Cannot inspect endpoint root")?;
        if !root.is_dir() || root.uid() != 0 || (root.mode() & 0o022) != 0 {
            return Err("Unsafe endpoint root".into());
        }
        if inspect_acl(&current)?
            .split(|b| *b == b'\n')
            .skip(1)
            .any(|line| line.windows(5).any(|w| w == b"allow"))
        {
            return Err("Unsafe endpoint root ACL".into());
        }
        let components: Vec<_> = path.components().collect();
        if components
            .iter()
            .skip(1)
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err("Rio endpoint path has unsafe components".into());
        }
        let private_from = components.len().saturating_sub(4);
        for (index, component) in components.iter().enumerate().skip(1) {
            current.push(component.as_os_str());
            let metadata = fs::symlink_metadata(&current)
                .map_err(|_| format!("Missing Rio endpoint: {}", current.display()))?;
            let endpoint = index == components.len() - 1;
            if metadata.file_type().is_symlink()
                || (endpoint && !metadata.file_type().is_socket())
                || (!endpoint && !metadata.is_dir())
            {
                return Err(format!("Unsafe Rio endpoint: {}", current.display()));
            }
            unsafe extern "C" {
                fn geteuid() -> u32;
            }
            let uid = unsafe { geteuid() };
            let mode = metadata.mode() & 0o7777;
            if endpoint {
                if metadata.uid() != uid || mode != 0o600 {
                    return Err("Rio socket owner or mode is unsafe".into());
                }
            } else if index >= private_from {
                if metadata.uid() != uid || mode & 0o777 != 0o700 {
                    return Err("Rio private ancestor is unsafe".into());
                }
            } else if metadata.uid() != uid && metadata.uid() != 0 {
                return Err("Rio ancestor owner is unsafe".into());
            } else if (mode & 0o022) != 0 && !(metadata.uid() == 0 && mode == 0o1777) {
                return Err("Rio ancestor is writable by another user".into());
            }
            let listing = inspect_acl(&current)?;
            if listing
                .split(|b| *b == b'\n')
                .skip(1)
                .any(|line| line.windows(5).any(|w| w == b"allow"))
            {
                return Err("Rio endpoint ACL grants unsafe access".into());
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn inspect_acl(path: &Path) -> Result<Vec<u8>, String> {
    use std::process::Stdio;
    let mut child = std::process::Command::new("/bin/ls")
        .arg("-lde")
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Cannot inspect endpoint ACL".to_string())?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(TICK),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Endpoint ACL inspection timed out".into());
            }
        }
    };
    if !status.success() {
        return Err("Endpoint ACL inspection failed".into());
    }
    let mut listing = Vec::new();
    child
        .stdout
        .take()
        .ok_or("Endpoint ACL output missing")?
        .take(8193)
        .read_to_end(&mut listing)
        .map_err(|_| "Cannot read endpoint ACL")?;
    if listing.len() > 8192 {
        return Err("Endpoint ACL output is too large".into());
    }
    Ok(listing)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};

    const OP: &str = "0123456789abcdef0123456789abcdef";

    fn snapshot(path: &Path) -> Arc<SnapshotSource> {
        Arc::new(SnapshotSource::new(ClientSnapshot {
            endpoint: path.display().to_string(),
            service_ready: false,
            authorized: false,
            provider_ready: false,
            input_ready: true,
            output_ready: true,
            core_ready: false,
            conversation_mode: None,
            core_applicable: None,
            operation_active: false,
            operation_generation: 0,
            ptt_pressed: false,
            selected_input: Some("fixture mic".into()),
            selected_output: Some("fixture speaker".into()),
            available_inputs: vec!["fixture mic".into()],
            available_outputs: vec!["fixture speaker".into()],
            device_names: Default::default(),
            transcript: vec![],
            observed_actions: vec![],
            recovery: String::new(),
            restart_required: false,
        }))
    }
    #[test]
    fn stop_flag_does_not_authorize_finished_cleanup() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let (release, held) = mpsc::channel();
        let join = thread::spawn(move || held.recv().unwrap());
        let transport = ClientTransport {
            tx,
            end_tx,
            urgent_end: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(true)),
            join: Mutex::new(Some(join)),
            snapshot: snapshot(Path::new("unused-test-endpoint")),
        };
        assert!(
            transport.end_finished().is_none(),
            "stop flag bypassed unfinished cleanup"
        );
        assert!(!transport.cleanup_complete());
        release.send(()).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while transport.end_finished().is_none() {
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        assert!(transport.cleanup_complete());
    }

    #[test]
    fn panicked_worker_cleanup_failure_survives_repeated_end() {
        let state = snapshot(Path::new("unused-test-endpoint"));
        let transport = ClientTransport::finished_for_test(state);
        transport.stop(); // Reap the actual normal worker before the failure fixture.
        let join = thread::spawn(|| panic!("controlled worker join failure"));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !join.is_finished() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        *transport.join.lock() = Some(join);
        let ended = transport
            .end_finished()
            .expect("failed worker must have finished cleanup");
        assert_eq!(ended.recovery, "Native client worker cleanup failed");
        assert!(!ended.input_ready && !ended.output_ready && !ended.operation_active);
        let again = transport.end_finished().unwrap();
        assert_eq!(again.recovery, ended.recovery);
        assert!(transport.cleanup_complete());
    }

    #[test]
    fn command_capacity_is_distinct_from_disconnected_worker() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let transport = ClientTransport {
            tx,
            end_tx,
            urgent_end: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            join: Mutex::new(None),
            snapshot: snapshot(Path::new("unused-test-endpoint")),
        };
        let start = || Command::Start(oneshot::channel().0);
        transport.send(start()).unwrap();
        let full = transport.send(start()).unwrap_err();
        assert_eq!(full.message, "client command queue is full");
        drop(rx);
        let disconnected = transport.send(start()).unwrap_err();
        assert!(disconnected.message.contains("worker stopped"));
        assert_eq!(full.code, disconnected.code); // Existing public error contract.
    }

    fn endpoint() -> (tempfile::TempDir, PathBuf, UnixListener) {
        let root = tempfile::Builder::new()
            .prefix("kiki-nc-")
            .tempdir_in("/private/tmp")
            .unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let dir = root.path().join("runtime/rio-client");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(
            root.path().join("runtime"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        (root, path, listener)
    }
    fn read<S: Read>(reader: &mut BufReader<S>, expected: &str) -> Value {
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(!line.is_empty(), "missing {expected}");
            let value: Value = serde_json::from_str(&line).unwrap();
            if value["type"] == expected {
                return value;
            }
            assert_eq!(value["type"], "heartbeat");
        }
    }
    fn send<S: Write>(reader: &mut BufReader<S>, value: Value) {
        reader
            .get_mut()
            .write_all(&native_client::encode(Direction::Server, &value).unwrap())
            .unwrap();
    }
    fn wait_ready(state: &Arc<SnapshotSource>) {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if state.lock().recovery.contains("Start is available") {
                return;
            }
            thread::sleep(TICK);
        }
        panic!("attachment was not ready: {}", state.lock().recovery);
    }

    #[test]
    fn tcp_incompatible_version_never_prepares_media_and_explains_update() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-fixture"));
        let transport = ClientTransport::spawn(
            Endpoint::Tcp(listener.local_addr().unwrap()),
            Arc::clone(&state),
        );
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"invalid","reason":"unsupported_version"}),
        );
        let mut bytes = [0; 1];
        assert_eq!(peer.read(&mut bytes).unwrap(), 0);
        assert!(state
            .lock()
            .recovery
            .contains("Update both Rio and the client"));
        assert_eq!(state.lock().conversation_mode, None);
        assert!(!state.lock().input_ready);
        assert!(!state.lock().operation_active);
        transport.stop();
    }

    #[test]
    fn tcp_failed_connect_keeps_media_unallocated() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = Endpoint::Tcp(listener.local_addr().unwrap());
        drop(listener);
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("tcp-fixture"));
        let mut worker = Worker::new(
            endpoint,
            state.clone(),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.attach();
        assert!(worker.socket.is_none());
        assert!(worker.media.is_none());
        assert!(worker.pending.is_empty());
        assert!(!state.lock().service_ready);
        assert!(state.lock().recovery.contains("KIKI_RIO_CLIENT_ENDPOINT"));
    }

    #[test]
    fn tcp_worker_orders_hello_start_capture_release_playback_and_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-fixture"));
        let transport = ClientTransport::spawn(
            Endpoint::Tcp(listener.local_addr().unwrap()),
            Arc::clone(&state),
        );
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        assert_eq!(hello["version"], 2);
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        assert_eq!(ready["ready"], true);
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        assert!(!state.lock().operation_active);
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Start(tx)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(rx.blocking_recv().unwrap().unwrap().operation_active);
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Ptt(true, tx)).unwrap();
        let press = read(&mut peer, "ptt_press");
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        transport
            .send(Command::InjectSamples(vec![0.1; 960]))
            .unwrap();
        let audio = read(&mut peer, "input_audio");
        assert_eq!(audio["start_sample"], 0);
        assert_eq!(audio["utterance_id"], press["utterance_id"]);
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Ptt(false, tx)).unwrap();
        assert!(!rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        let mut total = STANDARD
            .decode(audio["pcm_base64"].as_str().unwrap())
            .unwrap()
            .len()
            / 2;
        let release = loop {
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            let value: Value = serde_json::from_str(&line).unwrap();
            match value["type"].as_str().unwrap() {
                "input_audio" => {
                    assert_eq!(value["start_sample"], total);
                    total += STANDARD
                        .decode(value["pcm_base64"].as_str().unwrap())
                        .unwrap()
                        .len()
                        / 2;
                }
                "ptt_release" => break value,
                "heartbeat" => {}
                other => panic!("unexpected {other}"),
            }
        };
        assert!(total > 0);
        assert_eq!(release["final_samples"], total);
        send(
            &mut peer,
            json!({"type":"reply","request_id":release["request_id"],"result":"ok","operation_id":OP,"reason":"input_committed"}),
        );
        send(
            &mut peer,
            json!({"type":"output_audio","operation_id":OP,"output_id":1,"start_sample":0,"pcm_base64":STANDARD.encode([0u8;960])}),
        );
        send(
            &mut peer,
            json!({"type":"output_done","operation_id":OP,"output_id":1,"final_samples":480}),
        );
        let output_deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let (tx, mut rx) = oneshot::channel();
            transport.send(Command::InspectMedia(tx)).unwrap();
            let media = loop {
                match rx.try_recv() {
                    Ok(media) => break media,
                    Err(oneshot::error::TryRecvError::Closed) => {
                        panic!("media inspection channel closed")
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {
                        assert!(
                            Instant::now() < output_deadline,
                            "media inspection timed out"
                        );
                        thread::sleep(TICK);
                    }
                }
            };
            if media["output_active"] == true {
                break;
            }
            assert!(
                Instant::now() < output_deadline,
                "TCP output was not admitted"
            );
            thread::sleep(TICK);
        }
        transport.send(Command::DrainOutput(960)).unwrap();
        loop {
            let playback = read(&mut peer, "playback");
            if playback["state"] == "complete" {
                assert_eq!(playback["played_samples"], 480);
                break;
            }
        }
        transport.end_now();
        let end = read(&mut peer, "end");
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        assert!(!state.lock().operation_active);
        drop(peer);
        let until = Instant::now() + Duration::from_secs(1);
        while state.lock().service_ready && Instant::now() < until {
            thread::sleep(TICK);
        }
        assert_eq!(state.lock().conversation_mode, None);
        assert!(!state.lock().ptt_pressed);
        transport.stop();
    }

    #[test]
    fn actual_socket_hello_media_ready_and_start_precede_capture() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for mode in ["dcs", "general", "training"] {
            let (_root, path, listener) = endpoint();
            let state = snapshot(&path);
            let transport = ClientTransport::spawn(path, Arc::clone(&state));
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let hello = read(&mut reader, "hello");
            assert_eq!(hello["version"], 2);
            send(
                &mut reader,
                json!({"type":"hello_reply","version":2,"mode":mode,"request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
            );
            let ready = read(&mut reader, "media_ready");
            assert_eq!(ready["ready"], true);
            send(
                &mut reader,
                json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
            );
            send(
                &mut reader,
                json!({"type":"status","mode":mode,"provider":"unavailable","core":if mode != "dcs" { "not_applicable" } else { "unavailable" },"operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}),
            );
            wait_ready(&state);
            assert_eq!(state.lock().core_applicable, Some(mode == "dcs"));
            assert!(!state.lock().core_ready);
            assert!(!state.lock().provider_ready);
            assert!(!state.lock().ptt_pressed);
            let (tx, rx) = oneshot::channel();
            transport.send(Command::Start(tx)).unwrap();
            let start = read(&mut reader, "start");
            assert!(!state.lock().ptt_pressed);
            send(
                &mut reader,
                json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
            );
            assert!(rx.blocking_recv().unwrap().unwrap().operation_active);
            transport.end_now();
            let end = read(&mut reader, "end");
            assert!(end["operation_id"].is_null());
            assert!(!state.lock().operation_active);
            send(
                &mut reader,
                json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
            );
            transport.stop();
            assert!(
                transport.join.lock().is_none(),
                "owned worker joins on shutdown"
            );
        }
    }

    #[test]
    fn absent_rio_recovers_then_only_explicit_start_begins_operation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        drop(listener);
        fs::remove_file(&path).unwrap();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path.clone(), Arc::clone(&state));
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && !state.lock().recovery.contains("Missing Rio endpoint") {
            thread::sleep(TICK);
        }
        assert!(state.lock().recovery.contains("Missing Rio endpoint"));
        assert!(!state.lock().service_ready);

        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < until + Duration::from_secs(2));
                    thread::sleep(TICK);
                }
                Err(error) => panic!("accept failed: {error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let hello = read(&mut reader, "hello");
        send(
            &mut reader,
            json!({"type":"hello_reply","version":2,"mode":"dcs","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut reader, "media_ready");
        send(
            &mut reader,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        assert!(!state.lock().operation_active);
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Start(tx)).unwrap();
        let start = read(&mut reader, "start");
        send(
            &mut reader,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(rx.blocking_recv().unwrap().unwrap().operation_active);
        transport.stop();
    }

    #[test]
    fn general_peer_failure_interruption_end_and_fresh_start_preserve_authority() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general",
            "request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],
            "result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        assert_eq!(
            state.lock().conversation_mode,
            Some(ConversationMode::General)
        );
        assert_eq!(state.lock().core_applicable, Some(false));
        assert!(!state.lock().ptt_pressed);

        for reason in [
            "configure_native_provider",
            "provider_unavailable",
            "media_not_ready",
            "TRAINING_ROLE_VOICE_UNAVAILABLE",
            "TRAINING_INSTRUCTOR_UNAVAILABLE",
            "TRAINING_DIRECTOR_UNAVAILABLE",
            "TRAINING_TRANSCRIPTION_UNAVAILABLE",
            "TRAINING_RESPONSE_INVALID",
        ] {
            let (tx, rx) = oneshot::channel();
            transport.send(Command::Start(tx)).unwrap();
            let start = read(&mut peer, "start");
            send(
                &mut peer,
                json!({"type":"reply","request_id":start["request_id"],
                "result":"not_ready","operation_id":null,"reason":reason}),
            );
            assert!(rx.blocking_recv().unwrap().is_err());
            let guidance = match reason {
                "media_not_ready" => "microphone permission",
                "TRAINING_ROLE_VOICE_UNAVAILABLE" => "MLX Audio",
                "TRAINING_INSTRUCTOR_UNAVAILABLE" => "Flight Instructor",
                "TRAINING_DIRECTOR_UNAVAILABLE" => "Scenario Director",
                "TRAINING_TRANSCRIPTION_UNAVAILABLE" => "speech recognition",
                "TRAINING_RESPONSE_INVALID" => "Rio diagnostics",
                _ => "credentials/authentication",
            };
            assert!(state.lock().recovery.contains(guidance));
            assert!(!state.lock().operation_active);
            assert!(!state.lock().ptt_pressed);
        }
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Start(tx)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],
            "result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        let first = rx.blocking_recv().unwrap().unwrap();
        assert!(first.operation_active);
        assert!(!first.ptt_pressed);
        // PTT interrupts the admitted output through the production device owner.
        send(
            &mut peer,
            json!({"type":"output_audio","operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8;960])}),
        );
        thread::sleep(TICK * 3);
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Ptt(true, tx)).unwrap();
        let press = read(&mut peer, "ptt_press");
        assert_eq!(press["interrupted_output_id"], 1);
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],
            "result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Ptt(false, tx)).unwrap();
        assert!(!rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        let release = read(&mut peer, "ptt_release");
        assert_eq!(release["final_samples"], 0);
        send(
            &mut peer,
            json!({"type":"reply","request_id":release["request_id"],
            "result":"invalid","operation_id":null,"reason":"input_invalid"}),
        );
        let (tx, rx) = oneshot::channel();
        transport.send(Command::End(Some(tx))).unwrap();
        let end = read(&mut peer, "end");
        assert!(!state.lock().operation_active);
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        assert!(!rx.blocking_recv().unwrap().unwrap().operation_active);
        let outcomes = read(&mut peer, "outcomes");
        send(
            &mut peer,
            json!({"type":"outcomes_snapshot","request_id":outcomes["request_id"],
            "operation_id":OP,"retention":"not_retained","records":[]}),
        );
        const NEXT: &str = "abcdef0123456789abcdef0123456789";
        let (tx, rx) = oneshot::channel();
        transport.send(Command::Start(tx)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],
            "result":"ok","operation_id":NEXT,"reason":"operation_started"}),
        );
        assert!(
            rx.blocking_recv().unwrap().unwrap().operation_generation > first.operation_generation
        );
        send(
            &mut peer,
            json!({"type":"status","mode":"general","core":"not_applicable",
            "provider":"unavailable","operation_id":null,"input_active":false,
            "output_active":false,"reason":"PROVIDER_LOST"}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while state.lock().operation_active && Instant::now() < deadline {
            thread::sleep(TICK);
        }
        assert!(!state.lock().operation_active);
        assert!(state.lock().recovery.contains("credentials/authentication"));
        send(
            &mut peer,
            json!({"type":"status","mode":"general","core":"not_applicable",
            "provider":"unavailable","operation_id":null,"input_active":false,
            "output_active":false,"reason":"connected"}),
        );
        send(
            &mut peer,
            json!({"type":"output_audio","operation_id":NEXT,"output_id":2,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8;960])}),
        );
        thread::sleep(TICK * 3);
        assert!(!state.lock().operation_active);
        assert!(!state.lock().ptt_pressed);
        assert_eq!(
            state.lock().conversation_mode,
            Some(ConversationMode::General)
        );
        transport.stop();
    }

    fn transcript_worker() -> (Worker, BufReader<UnixStream>) {
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        worker.mode = Some(ConversationMode::Training);
        worker.media = Some(DeviceMedia::test_idle());
        worker.ready_sent = true;
        let start = worker.issue("start", json!({}), None).unwrap();
        let mut peer = BufReader::new(peer);
        send(
            &mut peer,
            json!({"type":"reply","request_id":start,"result":"ok",
            "operation_id":OP,"reason":"operation_started"}),
        );
        worker.read();
        assert!(worker.snapshot.lock().operation_active);
        (worker, peer)
    }

    fn receive_instructor(worker: &mut Worker, peer: &mut BufReader<UnixStream>, text: &str) {
        send(
            peer,
            json!({"type":"transcript","operation_id":OP,"speaker":"rio",
            "role":"instructor","text":text,"final":false}),
        );
        worker.read();
    }

    #[test]
    fn queued_press_preserves_pending_transcript_identity() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        receive_instructor(&mut worker, &mut peer, "Earlier");
        let original = worker.snapshot.lock().transcript[0].id.clone();
        let (tx, _rx) = oneshot::channel();
        worker.command(Command::Ptt(true, tx));
        assert!(worker.press_pending.is_some());
        receive_instructor(&mut worker, &mut peer, "Earlier response");
        let snapshot = worker.snapshot.lock();
        assert_eq!(snapshot.transcript.len(), 1);
        assert_eq!(snapshot.transcript[0].id, original);
        assert_eq!(snapshot.transcript[0].text, "Earlier response");
    }

    #[test]
    fn denied_press_preserves_pending_transcript_identity() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        receive_instructor(&mut worker, &mut peer, "Earlier");
        let original = worker.snapshot.lock().transcript[0].id.clone();
        let (tx, rx) = oneshot::channel();
        worker.command(Command::Ptt(true, tx));
        let request = worker.press_pending.unwrap();
        send(
            &mut peer,
            json!({"type":"reply","request_id":request,"result":"busy",
            "operation_id":OP,"reason":"input_busy"}),
        );
        worker.read();
        assert!(rx.blocking_recv().unwrap().is_err());
        receive_instructor(&mut worker, &mut peer, "Earlier response");
        let snapshot = worker.snapshot.lock();
        assert_eq!(snapshot.transcript.len(), 1);
        assert_eq!(snapshot.transcript[0].id, original);
        assert_eq!(snapshot.transcript[0].text, "Earlier response");
    }

    #[test]
    fn admitted_press_starts_next_transcript_group_even_after_early_release() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for early_release in [false, true] {
            let (mut worker, mut peer) = transcript_worker();
            receive_instructor(&mut worker, &mut peer, "Earlier");
            let original = worker.snapshot.lock().transcript[0].id.clone();
            let (tx, rx) = oneshot::channel();
            worker.command(Command::Ptt(true, tx));
            let request = worker.press_pending.unwrap();
            if early_release {
                let (tx, rx) = oneshot::channel();
                worker.command(Command::Ptt(false, tx));
                assert!(!rx.blocking_recv().unwrap().unwrap().ptt_pressed);
            }
            send(
                &mut peer,
                json!({"type":"reply","request_id":request,"result":"ok",
                "operation_id":OP,"reason":"input_admitted"}),
            );
            worker.read();
            assert_eq!(
                rx.blocking_recv().unwrap().unwrap().ptt_pressed,
                !early_release
            );
            assert_eq!(
                worker.media.as_ref().unwrap().is_capturing(),
                !early_release
            );
            assert!(worker.pending_transcript.is_none());
            if early_release {
                worker.pump_one_upload();
                assert!(worker
                    .pending
                    .values()
                    .any(|p| p.kind == "ptt_release" && p.empty_release));
            }
            receive_instructor(&mut worker, &mut peer, "Next response");
            assert_eq!(worker.snapshot.lock().transcript.len(), 2);
            assert_ne!(worker.snapshot.lock().transcript[1].id, original);
            worker.abort_input("test retirement");
            assert!(worker.pending_transcript.is_none());
            assert!(!worker.media.as_ref().unwrap().is_capturing());
            worker.disconnect("test disconnect");
            assert!(worker.snapshot.lock().transcript.is_empty());
        }
    }

    #[test]
    fn successful_press_reply_for_wrong_operation_disconnects() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        receive_instructor(&mut worker, &mut peer, "Earlier");
        let (tx, rx) = oneshot::channel();
        worker.command(Command::Ptt(true, tx));
        let request = worker.press_pending.unwrap();
        send(
            &mut peer,
            json!({"type":"reply","request_id":request,"result":"ok",
            "operation_id":"1123456789abcdef0123456789abcdef","reason":"input_admitted"}),
        );
        worker.read();
        assert!(rx.blocking_recv().unwrap().is_err());
        assert!(worker.socket.is_none());
        assert!(worker.operation.is_none());
        assert!(worker.press_pending.is_none());
        assert!(worker.pending_transcript.is_none());
        assert!(!worker.media.as_ref().is_some_and(DeviceMedia::is_capturing));
        let snapshot = worker.snapshot.lock();
        assert!(!snapshot.operation_active);
        assert!(!snapshot.ptt_pressed);
        assert!(snapshot.transcript.is_empty());
        assert!(snapshot
            .recovery
            .contains("press reply had the wrong operation"));
    }

    #[test]
    fn oversized_transcript_is_rejected_before_snapshot_admission() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        let text = format!("{}끝🛫TAIL", "a".repeat(4097 - 6));
        assert_eq!(text.chars().count(), 4097);
        let value = json!({"type":"transcript","operation_id":OP,"speaker":"rio",
            "role":"instructor","text":text,"final":false});
        // Bypass the validating sender to exercise the untrusted receive boundary.
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        peer.get_mut().write_all(&bytes).unwrap();
        worker.read();
        assert!(worker.socket.is_none());
        assert_eq!(worker.next_transcript, 0, "invalid text reached projection");
        assert!(worker.pending_transcript.is_none());
        let snapshot = worker.snapshot.lock();
        assert!(snapshot.transcript.is_empty());
        assert!(snapshot
            .recovery
            .contains("incompatible native client frame"));
    }

    #[test]
    fn validated_transcript_preserves_full_text_at_schema_limit() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        for length in 4091..=4096 {
            let text = format!("{}끝🛫TAIL", "a".repeat(length - 6));
            assert_eq!(text.chars().count(), length);
            receive_instructor(&mut worker, &mut peer, &text);
            let snapshot = worker.snapshot.lock();
            assert_eq!(snapshot.transcript.len(), 1);
            assert_eq!(snapshot.transcript[0].text, text);
        }
    }

    #[test]
    fn transcript_partials_replace_one_stable_message_until_final() {
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        worker.mode = Some(ConversationMode::Training);
        worker.operation = Some(OP.into());
        for text in ["Gun", "Gunfighter", "Gunfighter One One"] {
            worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"rio","role":"instructor","text":text,"final":false}));
            assert_eq!(state.lock().transcript.len(), 1);
            assert_eq!(state.lock().transcript[0].id, "1");
            assert_eq!(state.lock().transcript[0].text, text);
        }
        worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"rio","role":"instructor","text":"Gunfighter One One.","final":true}));
        assert_eq!(state.lock().transcript.len(), 1);
        assert_eq!(state.lock().transcript[0].id, "1");
        worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"rio","role":"instructor","text":"Gunfighter One One.","final":true}));
        assert_eq!(state.lock().transcript.len(), 2);
        assert_eq!(state.lock().transcript[1].id, "2");
        worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"pilot","text":"Ready", "final":false}));
        worker.abort_input("test retirement");
        worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"pilot","text":"New turn", "final":false}));
        assert_eq!(state.lock().transcript.len(), 4);
        worker.disconnect("test disconnect");
        assert!(worker.pending_transcript.is_none());
    }

    #[test]
    fn transcript_roles_and_identity_survive_bounded_rotation() {
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        worker.mode = Some(ConversationMode::Training);
        worker.operation = Some(OP.into());
        for role in [None, Some("tower"), Some("instructor")] {
            let mut message = json!({"type":"transcript","operation_id":OP,"speaker":"rio","text":"Repeated","final":true});
            if let Some(role) = role {
                message["role"] = role.into();
            }
            native_client::encode(Direction::Server, &message).unwrap();
            worker.receive(message);
        }
        assert_eq!(
            state
                .lock()
                .transcript
                .iter()
                .map(|e| e.role)
                .collect::<Vec<_>>(),
            [
                TranscriptRole::Rio,
                TranscriptRole::Tower,
                TranscriptRole::Instructor
            ]
        );
        let anchor = state.lock().transcript[2].clone();
        for _ in 0..127 {
            worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"pilot","text":"Repeated","final":true}));
        }
        let snapshot = state.lock();
        assert_eq!(snapshot.transcript.len(), 128);
        assert_eq!(snapshot.transcript[0], anchor);
        assert_eq!(
            snapshot
                .transcript
                .iter()
                .map(|e| &e.id)
                .collect::<HashSet<_>>()
                .len(),
            128
        );
        assert_eq!(snapshot.transcript[127].role, TranscriptRole::Pilot);
        drop(snapshot);
        let last_id = worker.next_transcript;
        worker.disconnect("fixture reset");
        assert!(state.lock().transcript.is_empty());
        assert_eq!(worker.next_transcript, last_id);
    }

    #[test]
    fn refined_transcript_role_rejects_non_training_attachment() {
        for mode in [ConversationMode::General, ConversationMode::Dcs] {
            let (_tx, rx) = mpsc::sync_channel(1);
            let (_end_tx, end_rx) = mpsc::sync_channel(1);
            let state = snapshot(Path::new("/private/tmp/unused.sock"));
            let mut worker = Worker::new(
                PathBuf::new(),
                Arc::clone(&state),
                rx,
                end_rx,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            worker.hello = true;
            worker.mode = Some(mode);
            worker.operation = Some(OP.into());
            worker.receive(json!({"type":"transcript","operation_id":OP,"speaker":"rio","role":"tower","text":"Rejected","final":true}));
            assert!(state.lock().transcript.is_empty());
            assert!(state
                .lock()
                .recovery
                .contains("incompatible transcript role"));
            assert!(worker.operation.is_none());
        }
    }

    #[test]
    fn training_failure_guidance_identifies_the_service_and_explicit_restart() {
        for (reason, service) in [
            ("TRAINING_ROLE_VOICE_UNAVAILABLE", "MLX Audio"),
            ("TRAINING_INSTRUCTOR_UNAVAILABLE", "Flight Instructor"),
            ("TRAINING_DIRECTOR_UNAVAILABLE", "Scenario Director"),
            ("TRAINING_TRANSCRIPTION_UNAVAILABLE", "speech recognition"),
            ("TRAINING_RESPONSE_INVALID", "Rio diagnostics"),
        ] {
            let guidance = recovery_guidance(reason).unwrap();
            assert!(guidance.contains(service));
            assert!(guidance.contains("explicitly Start a new operation"));
            if reason == "TRAINING_ROLE_VOICE_UNAVAILABLE" {
                assert!(guidance.contains("synthesis preflight"));
                assert!(!guidance.contains("authentication"));
            }
        }
        assert!(recovery_guidance("secret credential detail").is_none());
    }

    #[test]
    fn training_runtime_failure_guidance_survives_ordinary_status() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        worker.mode = Some(ConversationMode::Training);
        state.lock().input_ready = true;
        state.lock().output_ready = true;
        for reason in [
            "TRAINING_ROLE_VOICE_UNAVAILABLE",
            "heartbeat",
            "provider_changed",
        ] {
            worker.receive(
                json!({"type":"status","mode":"training","core":"not_applicable",
                "provider":"unavailable","operation_id":null,"input_active":false,
                "output_active":false,"reason":reason}),
            );
            assert!(state.lock().recovery.contains("MLX Audio"));
            assert!(!state.lock().operation_active);
            assert!(!state.lock().ptt_pressed);
        }
    }

    #[test]
    fn provider_status_never_hides_revoked_media_readiness() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        worker.mode = Some(ConversationMode::General);
        state.lock().input_ready = false;
        state.lock().output_ready = false;
        state.lock().recovery = "Device media unavailable: microphone permission denied".into();
        worker.receive(
            json!({"type":"status","mode":"general","core":"not_applicable",
            "provider":"unavailable","operation_id":null,"input_active":false,
            "output_active":false,"reason":"provider_unavailable"}),
        );
        assert!(state
            .lock()
            .recovery
            .contains("microphone permission denied"));
        assert!(!state.lock().input_ready);
        assert!(!state.lock().operation_active);
    }

    #[test]
    fn unsafe_socket_mode_sends_no_bytes() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !state.lock().recovery.contains("unsafe") && Instant::now() < deadline {
            thread::sleep(TICK);
        }
        assert!(listener.accept().is_err());
        assert!(state.lock().recovery.contains("unsafe"));
        transport.stop();
    }

    #[test]
    fn general_handshake_projects_applicability_with_integral_wire_numbers() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let hello = read(&mut reader, "hello");
        send(
            &mut reader,
            json!({"type":"hello_reply","version":2.0,"mode":"general","request_id":hello["request_id"].as_f64().unwrap(),"result":"ok","reason":"version_accepted"}),
        );
        read(&mut reader, "media_ready");
        assert_eq!(
            state.lock().conversation_mode,
            Some(ConversationMode::General)
        );
        assert_eq!(state.lock().core_applicable, Some(false));
        send(
            &mut reader,
            json!({"type":"status","mode":"general","core":"not_applicable","provider":"unavailable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}),
        );
        thread::sleep(TICK * 2);
        assert!(state.lock().authorized);
        assert!(!state.lock().core_ready);
        transport.stop();
    }

    #[test]
    fn invalid_handshakes_never_prepare_media() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for mut response in [
            json!({"type":"hello_reply","version":1,"mode":"dcs","result":"ok","reason":"version_accepted"}),
            json!({"type":"hello_reply","version":2,"mode":"dcs","request_id":99,"result":"ok","reason":"version_accepted"}),
            json!({"type":"hello_reply","version":2,"result":"ok","reason":"version_accepted"}),
            json!({"type":"hello_reply","version":2,"mode":"unknown","result":"ok","reason":"version_accepted"}),
            json!({"type":"reply","result":"ok","operation_id":null,"reason":"version_accepted"}),
        ] {
            let (_root, path, listener) = endpoint();
            let state = snapshot(&path);
            let transport = ClientTransport::spawn(path, Arc::clone(&state));
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(socket);
            let hello = read(&mut reader, "hello");
            if response["request_id"].is_null() {
                response["request_id"] = hello["request_id"].clone();
            }
            reader
                .get_mut()
                .write_all(format!("{}\n", response).as_bytes())
                .unwrap();
            let mut line = String::new();
            assert_eq!(
                reader.read_line(&mut line).unwrap(),
                0,
                "no media preparation after incompatible handshake"
            );
            assert!(!state.lock().authorized);
            assert!(state.lock().recovery.contains("Update both"));
            transport.stop();
        }
    }

    #[test]
    fn changed_status_mode_disconnects_and_reconnect_starts_unknown() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let hello = read(&mut reader, "hello");
        send(
            &mut reader,
            json!({"type":"hello_reply","version":2,"mode":"dcs","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        read(&mut reader, "media_ready");
        assert_eq!(
            serde_json::to_value(&*state.lock()).unwrap()["conversation_mode"],
            "dcs"
        );
        send(
            &mut reader,
            json!({"type":"status","mode":"general","core":"not_applicable","provider":"unavailable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}),
        );
        let mut line = String::new();
        assert_eq!(reader.read_line(&mut line).unwrap(), 0);
        assert!(!state.lock().authorized);
        assert!(serde_json::to_value(&*state.lock()).unwrap()["conversation_mode"].is_null());
        assert!(serde_json::to_value(&*state.lock()).unwrap()["core_applicable"].is_null());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        read(&mut reader, "hello");
        assert!(!state.lock().authorized);
        assert!(serde_json::to_value(&*state.lock()).unwrap()["conversation_mode"].is_null());
        transport.stop();
    }

    #[test]
    fn rejected_hello_version_never_admits_media() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let hello = read(&mut reader, "hello");
        send(
            &mut reader,
            json!({"type":"hello_reply","version":2,"mode":"dcs","request_id":hello["request_id"],
            "result":"invalid","reason":"unsupported_version"}),
        );
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline && !state.lock().recovery.contains("incompatible") {
            thread::sleep(TICK);
        }
        assert!(state.lock().recovery.contains("incompatible"));
        assert!(!state.lock().authorized);
        let mut line = String::new();
        assert_eq!(
            reader.read_line(&mut line).unwrap(),
            0,
            "no media_ready after version rejection"
        );
        transport.stop();
    }

    #[test]
    fn release_while_press_pending_commits_empty_without_opening_microphone() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let hello = read(&mut reader, "hello");
        send(
            &mut reader,
            json!({"type":"hello_reply","version":2,"mode":"dcs","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut reader, "media_ready");
        send(
            &mut reader,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start_tx, start_rx) = oneshot::channel();
        transport.send(Command::Start(start_tx)).unwrap();
        let start = read(&mut reader, "start");
        send(
            &mut reader,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(start_rx.blocking_recv().unwrap().unwrap().operation_active);
        let (press_tx, press_rx) = oneshot::channel();
        transport.send(Command::Ptt(true, press_tx)).unwrap();
        let press = read(&mut reader, "ptt_press");
        let (release_tx, release_rx) = oneshot::channel();
        transport.send(Command::Ptt(false, release_tx)).unwrap();
        assert!(!release_rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        send(
            &mut reader,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(!press_rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        let release = read(&mut reader, "ptt_release");
        assert_eq!(release["final_samples"], 0);
        assert_eq!(release["utterance_id"], press["utterance_id"]);
        assert!(!state.lock().ptt_pressed);
        send(
            &mut reader,
            json!({"type":"reply","request_id":release["request_id"],
            "result":"invalid","operation_id":null,"reason":"input_invalid"}),
        );
        send(
            &mut reader,
            json!({"type":"status","mode":"dcs","provider":"connecting","core":"unavailable",
            "operation_id":OP,"input_active":false,"output_active":false,
            "reason":"input_released"}),
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        while state.lock().provider_ready && Instant::now() < deadline {
            thread::sleep(TICK);
        }
        let after_empty = state.lock().clone();
        assert!(!after_empty.provider_ready, "Rio status was not processed");
        assert!(
            after_empty.operation_active,
            "empty input ended the operation"
        );
        assert!(after_empty.authorized);
        assert!(!after_empty.ptt_pressed);
        let (next_tx, next_rx) = oneshot::channel();
        transport.send(Command::Ptt(true, next_tx)).unwrap();
        let next = read(&mut reader, "ptt_press");
        assert_eq!(next["operation_id"], OP);
        assert_eq!(next["utterance_id"], 2);
        let (next_release_tx, next_release_rx) = oneshot::channel();
        transport
            .send(Command::Ptt(false, next_release_tx))
            .unwrap();
        assert!(
            !next_release_rx
                .blocking_recv()
                .unwrap()
                .unwrap()
                .ptt_pressed
        );
        send(
            &mut reader,
            json!({"type":"reply","request_id":next["request_id"],
            "result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(!next_rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        let next_empty = read(&mut reader, "ptt_release");
        assert_eq!(next_empty["utterance_id"], 2);
        assert_eq!(next_empty["final_samples"], 0);
        assert_eq!(state.lock().operation_generation, 1);
        transport.stop();
    }

    #[test]
    fn rejected_nonempty_and_unexpected_empty_replies_revoke_the_operation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for (empty_release, result, operation, reason) in [
            (false, "invalid", Value::Null, "input_invalid"),
            (true, "invalid", json!(OP), "input_invalid"),
            (true, "invalid", Value::Null, "other_reason"),
            (true, "ok", json!(OP), "input_committed"),
        ] {
            let (_tx, rx) = mpsc::sync_channel(1);
            let (_end_tx, end_rx) = mpsc::sync_channel(1);
            let state = snapshot(Path::new("/private/tmp/unused.sock"));
            let mut worker = Worker::new(
                PathBuf::new(),
                Arc::clone(&state),
                rx,
                end_rx,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            worker.operation = Some(OP.into());
            state.lock().operation_active = true;
            worker.pending.insert(
                1,
                Pending {
                    kind: "ptt_release",
                    deadline: Instant::now() + Duration::from_secs(2),
                    reply: None,
                    requested_ready: None,
                    empty_release,
                    sent: false,
                    operation_id: None,
                },
            );
            worker.reply(json!({"type":"reply","request_id":1,"result":result,
                "operation_id":operation,"reason":reason}));
            assert!(!state.lock().operation_active);
            assert!(!state.lock().authorized);
            assert!(state.lock().recovery.contains("rejected the input release"));
        }
    }

    #[test]
    fn admitted_capture_sends_contiguous_full_frames_before_exact_release() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let hello = read(&mut reader, "hello");
        send(
            &mut reader,
            json!({"type":"hello_reply","version":2,"mode":"dcs","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut reader, "media_ready");
        send(
            &mut reader,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start_tx, start_rx) = oneshot::channel();
        transport.send(Command::Start(start_tx)).unwrap();
        let start = read(&mut reader, "start");
        send(
            &mut reader,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(start_rx.blocking_recv().unwrap().unwrap().operation_active);
        let (press_tx, press_rx) = oneshot::channel();
        transport.send(Command::Ptt(true, press_tx)).unwrap();
        let press = read(&mut reader, "ptt_press");
        assert!(!state.lock().ptt_pressed);
        send(
            &mut reader,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(press_rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        transport
            .send(Command::InjectSamples(vec![0.25; 967]))
            .unwrap();
        // Receiving both full frames while PTT is still held proves actual
        // socket streaming, rather than just ordering audio before release.
        for (start, samples) in [(0, 480), (480, 480)] {
            let frame = read(&mut reader, "input_audio");
            assert_eq!(frame["start_sample"], start);
            assert_eq!(
                STANDARD
                    .decode(frame["pcm_base64"].as_str().unwrap())
                    .unwrap()
                    .len(),
                samples * 2
            );
            assert_eq!(
                STANDARD
                    .decode(frame["pcm_base64"].as_str().unwrap())
                    .unwrap(),
                [8192i16.to_le_bytes(); 480].concat()
            );
        }
        assert!(state.lock().ptt_pressed);
        let (release_tx, release_rx) = oneshot::channel();
        transport.send(Command::Ptt(false, release_tx)).unwrap();
        assert!(!release_rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        let tail = read(&mut reader, "input_audio");
        assert_eq!(tail["start_sample"], 960);
        let bytes = STANDARD
            .decode(tail["pcm_base64"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes, [8192i16.to_le_bytes(); 7].concat());
        let release = read(&mut reader, "ptt_release");
        assert_eq!(release["final_samples"], 967);
        assert_eq!(release["utterance_id"], press["utterance_id"]);
        transport.stop();
    }

    #[test]
    fn held_upload_backpressure_aborts_without_release_or_successor_audio() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let mut media = DeviceMedia::test_idle();
        media.new_operation(OP).unwrap();
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        worker.media = Some(media);
        worker.operation = Some(OP.into());
        worker.pressed = Some(1);
        worker.upload = Some(Upload {
            utterance: 1,
            frames: vec![vec![1; 480]; 64].into(),
            count: None,
            next: 0,
        });
        // Saturate the socket's bounded pending media. Capture must fail
        // explicitly when its next handoff cannot fit; never commit a gap.
        let audio = json!({"type":"input_audio","operation_id":OP,"utterance_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])});
        while worker.queue(audio.clone(), true).is_ok() {}
        worker.pump_upload();
        assert_eq!(worker.upload.as_ref().unwrap().frames.len(), 64);
        worker
            .media
            .as_ref()
            .unwrap()
            .test_capture_samples(&[0.25; 480]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while worker.pressed.is_some() && Instant::now() < deadline {
            worker.pump_upload();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(worker.pressed.is_none());
        assert!(worker.upload.is_none());
        assert!(worker.writer.iter().all(|line| !line.media));
        assert!(worker
            .pending
            .values()
            .all(|pending| pending.kind != "ptt_release"));
        assert!(worker
            .pending
            .values()
            .any(|pending| pending.kind == "input_abort"));
        // A later utterance has a new capture owner and no prior pending frames.
        let successor = "1123456789abcdef0123456789abcdef";
        worker
            .media
            .as_mut()
            .unwrap()
            .new_operation(successor)
            .unwrap();
        worker
            .media
            .as_mut()
            .unwrap()
            .admit_test(successor, "2", 24_000, 1)
            .unwrap();
        worker
            .media
            .as_ref()
            .unwrap()
            .test_capture_samples(&[0.5; 7]);
        let final_audio = worker
            .media
            .as_mut()
            .unwrap()
            .release(successor, "2")
            .unwrap();
        assert_eq!(final_audio.final_samples, 7);
        assert_eq!(final_audio.frames, vec![vec![16384; 7]]);
    }

    #[test]
    fn saturated_media_is_purged_for_end_without_truncating_a_partial_line() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let audio = json!({"type":"input_audio","operation_id":OP,"utterance_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])});
        while worker.queue(audio.clone(), true).is_ok() {}
        assert!(worker.media_bytes <= MEDIA_LIMIT);
        assert!(worker.writer.len() > 2);
        worker.writer.front_mut().unwrap().sent = 3;
        worker.media_bytes -= 3;
        let original = worker.writer.front().unwrap().bytes.clone();
        worker.local_end();
        assert_eq!(worker.writer.len(), 1);
        assert_eq!(worker.writer.front().unwrap().bytes, original);
        assert_eq!(worker.writer.front().unwrap().sent, 3);
        worker
            .issue("end", json!({"operation_id":null}), None)
            .unwrap();
        assert_eq!(worker.writer.len(), 2);
        assert_eq!(
            worker.writer.back().unwrap().bytes,
            native_client::encode(
                Direction::Client,
                &json!({"type":"end","request_id":1,"operation_id":null})
            )
            .unwrap()
        );
    }

    #[test]
    fn accepted_revoked_media_readiness_keeps_fault_visible_and_capture_off() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.media = Some(DeviceMedia::test_idle());
        worker.hello = true;
        worker.ready_sent = true;
        {
            let mut snapshot = state.lock();
            snapshot.input_ready = true;
            snapshot.output_ready = true;
            snapshot.recovery = "device playback fault".into();
        }
        worker.revoke_readiness();
        let revoked = worker.writer.back().unwrap();
        let request: Value = serde_json::from_slice(&revoked.bytes).unwrap();
        assert_eq!(request["type"], "media_ready");
        assert_eq!(request["ready"], false);
        worker.reply(json!({"type":"reply","request_id":request["request_id"],
            "result":"ok","operation_id":null,"reason":"media_updated"}));
        assert!(!worker.ready_sent);
        let snapshot = state.lock();
        assert!(!snapshot.input_ready);
        assert!(!snapshot.output_ready);
        assert_eq!(snapshot.recovery, "device playback fault");
    }

    #[test]
    fn late_accepted_ready_cannot_override_newer_revocation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.media = Some(DeviceMedia::test_idle());
        worker.hello = true;
        let old_id = worker
            .issue("media_ready", json!({"ready":true}), None)
            .unwrap();
        state.lock().recovery = "device playback fault".into();
        worker.revoke_readiness();
        worker.reply(json!({"type":"reply","request_id":old_id,
            "result":"ok","operation_id":null,"reason":"media_updated"}));
        assert!(!worker.ready_sent);
        assert!(!state.lock().input_ready);
        assert!(!state.lock().output_ready);
        assert_eq!(state.lock().recovery, "device playback fault");
    }

    fn end_during_initial_readiness(sent: bool) {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        worker.prepare_media();
        let old_id = worker.readiness_request.unwrap();
        let mut reader = BufReader::new(peer);
        if sent {
            worker.write();
            let old = read(&mut reader, "media_ready");
            assert_eq!(old["request_id"], old_id);
            assert_eq!(old["ready"], true);
        }
        worker.command(Command::End(None));
        assert!(!worker.media.as_ref().unwrap().is_capturing());
        assert!(!worker.ready_sent);
        assert_eq!(worker.readiness_request, None);
        assert_eq!(worker.retired_requests.contains_key(&old_id), sent);
        worker.write();
        let end = read(&mut reader, "end");
        assert_eq!(end["operation_id"], Value::Null);
        if sent {
            send(
                &mut reader,
                json!({"type":"reply","request_id":old_id,
                "result":"ok","operation_id":null,"reason":"media_updated"}),
            );
            worker.read();
            assert!(!worker.retired_requests.contains_key(&old_id));
            assert!(!worker.ready_sent, "retired readiness reopened admission");
        } else {
            assert!(!worker.pending.contains_key(&old_id));
            assert!(!worker.retired_requests.contains_key(&old_id));
        }
        send(
            &mut reader,
            json!({"type":"reply","request_id":end["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(worker.end_completed);
        assert!(!worker.ready_sent, "retired readiness reopened admission");
        let (early_tx, mut early_rx) = oneshot::channel();
        worker.command(Command::Start(early_tx));
        assert!(early_rx.try_recv().unwrap().is_err());
        let fresh_id = worker
            .readiness_request
            .expect("End did not renew readiness");
        assert!(fresh_id > old_id);
        worker.write();
        let fresh = read(&mut reader, "media_ready");
        assert_eq!(fresh["request_id"], fresh_id);
        assert_eq!(fresh["ready"], true);
        send(
            &mut reader,
            json!({"type":"reply","request_id":fresh_id,
            "result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        worker.read();
        assert!(worker.ready_sent);
        assert!(!worker.media.as_ref().unwrap().is_capturing());
        let (start_tx, mut start_rx) = oneshot::channel();
        worker.command(Command::Start(start_tx));
        worker.write();
        let start = read(&mut reader, "start");
        send(
            &mut reader,
            json!({"type":"reply","request_id":start["request_id"],
            "result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        worker.read();
        assert!(start_rx.try_recv().unwrap().unwrap().operation_active);
        assert!(!worker.media.as_ref().unwrap().is_capturing());
    }

    #[test]
    fn end_renews_sent_initial_readiness_without_accepting_old_ack() {
        end_during_initial_readiness(true);
    }

    #[test]
    fn end_renews_wholly_unsent_initial_readiness() {
        end_during_initial_readiness(false);
    }

    #[test]
    fn retired_media_keeps_causal_disconnect_reason_through_final_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("unused-test-endpoint"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state.clone(),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let mut media = DeviceMedia::test_ready();
        media.admit_test(OP, "1", 24_000, 1).unwrap();
        media.test_fail_input(); // Readiness loss, not a failed cleanup.
        worker.media = Some(media);
        let cause =
            "iOS media or foreground authority retired; explicitly Connect / Recover, then Start";
        worker.disconnect(cause);
        worker.local_end(); // Same final shutdown call as Worker::run after retirement.
        assert_eq!(state.lock().recovery, cause);
        assert!(!state.lock().input_ready && !state.lock().output_ready);
    }

    #[test]
    fn end_does_not_renew_readiness_after_device_cleanup_failure() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        worker.ready_sent = true;
        worker.operation = Some(OP.into());
        let mut media = DeviceMedia::test_idle();
        media.new_operation(OP).unwrap();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media.test_fail_output_cleanup();
        worker.media = Some(media);
        let mut reader = BufReader::new(peer);
        worker.command(Command::End(None));
        assert_eq!(
            state.lock().recovery,
            "Device media unavailable; explicitly Connect / Recover, then Start"
        );
        assert!(!worker.media.as_ref().unwrap().is_ready());
        worker.write();
        let end = read(&mut reader, "end");
        send(
            &mut reader,
            json!({"type":"reply","request_id":end["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(!worker.ready_sent);
        assert_eq!(worker.readiness_request, None);
        assert!(!state.lock().output_ready);
        assert!(worker.writer.iter().all(|line| {
            serde_json::from_slice::<Value>(&line.bytes).unwrap()["type"] != "media_ready"
        }));
        let (start_tx, mut start_rx) = oneshot::channel();
        worker.command(Command::Start(start_tx));
        assert!(start_rx.try_recv().unwrap().is_err());
    }

    #[test]
    fn repeated_end_retains_original_unsent_line_until_acknowledged() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        let (first_tx, first_rx) = oneshot::channel();
        worker.command(Command::End(Some(first_tx)));
        let end_line = worker.writer.front().unwrap().bytes.clone();
        let end_request: Value = serde_json::from_slice(&end_line).unwrap();
        assert_eq!(end_request["type"], "end");
        assert_eq!(worker.writer.front().unwrap().sent, 0);
        let (second_tx, second_rx) = oneshot::channel();
        worker.command(Command::End(Some(second_tx)));
        assert!(second_rx.blocking_recv().unwrap().is_ok());
        worker.local_end(); // urgent revocation before the socket becomes writable
        assert_eq!(worker.writer.len(), 1);
        assert_eq!(worker.writer.front().unwrap().bytes, end_line);

        let (socket, peer) = UnixStream::pair().unwrap();
        worker.socket = Some(socket.into());
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.write();
        let mut reader = BufReader::new(peer);
        let delivered = read(&mut reader, "end");
        assert_eq!(delivered["request_id"], end_request["request_id"]);
        worker.reply(
            json!({"type":"reply","request_id":end_request["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        assert!(first_rx.blocking_recv().unwrap().is_ok());
        assert!(!worker.end_in_flight);
    }

    #[test]
    fn sent_outcomes_snapshot_after_another_end_keeps_attachment() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        worker.operation = Some(OP.into());
        state.lock().operation_active = true;
        let mut reader = BufReader::new(peer);
        let (first_tx, first_rx) = oneshot::channel();
        worker.command(Command::End(Some(first_tx)));
        worker.write();
        let first = read(&mut reader, "end");
        send(
            &mut reader,
            json!({"type":"reply","request_id":first["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(first_rx.blocking_recv().unwrap().is_ok());
        worker.write();
        let old_query = read(&mut reader, "outcomes");
        let (second_tx, second_rx) = oneshot::channel();
        worker.command(Command::End(Some(second_tx)));
        worker.write();
        let second = read(&mut reader, "end");
        send(
            &mut reader,
            json!({"type":"outcomes_snapshot",
            "request_id":old_query["request_id"],"operation_id":OP,
            "retention":"not_retained","records":[]}),
        );
        worker.read();
        assert!(
            worker.hello,
            "late retired query disconnected the attachment"
        );
        assert!(worker.pending.contains_key(
            &second["request_id"]
                .as_i64()
                .unwrap_or_default()
                .try_into()
                .unwrap()
        ));
        send(
            &mut reader,
            json!({"type":"reply","request_id":second["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(second_rx.blocking_recv().unwrap().is_ok());
        assert!(worker.hello);
    }

    #[test]
    fn urgent_end_consumes_original_acknowledgement_after_local_revocation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let urgent = Arc::new(AtomicBool::new(false));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::clone(&urgent),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        worker.media = Some(DeviceMedia::test_idle());
        worker.operation = Some(OP.into());
        state.lock().operation_active = true;
        let mut reader = BufReader::new(peer);
        let (reply_tx, mut reply_rx) = oneshot::channel();
        worker.command(Command::End(Some(reply_tx)));
        worker.write();
        let request = read(&mut reader, "end");
        urgent.store(true, Ordering::Release);
        send(
            &mut reader,
            json!({"type":"reply","request_id":request["request_id"],
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(!worker.media.as_ref().unwrap().is_capturing());
        assert!(!state.lock().operation_active);
        assert!(worker.end_fenced);
        assert!(worker.hello);
        assert!(reply_rx
            .try_recv()
            .expect("End acknowledgement was dropped")
            .is_ok());
        assert!(!worker.end_in_flight);
        assert!(!worker
            .pending
            .contains_key(&request["request_id"].as_i64().unwrap().try_into().unwrap()));
        worker.check_deadlines();
        assert!(worker.hello);
    }

    #[test]
    fn urgent_end_consumes_sent_outcomes_snapshot_after_local_revocation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        const NEXT_OP: &str = "fedcba9876543210fedcba9876543210";
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let urgent = Arc::new(AtomicBool::new(false));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::clone(&urgent),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        worker.ended_operation = Some(OP.into());
        worker.operation = Some(NEXT_OP.into());
        state.lock().operation_active = true;
        let mut media = DeviceMedia::test_idle();
        media.new_operation(NEXT_OP).unwrap();
        media.admit_test(NEXT_OP, "1", 24_000, 1).unwrap();
        worker.media = Some(media);
        let mut reader = BufReader::new(peer);
        let id = worker
            .issue("outcomes", json!({"operation_id":OP}), None)
            .unwrap();
        worker.write();
        assert_eq!(read(&mut reader, "outcomes")["request_id"], id);
        assert!(worker.media.as_ref().unwrap().is_capturing());
        urgent.store(true, Ordering::Release);
        send(
            &mut reader,
            json!({"type":"outcomes_snapshot","request_id":id,
            "operation_id":OP,"retention":"not_retained","records":[]}),
        );
        worker.read();
        assert!(worker.end_fenced);
        assert!(!worker.media.as_ref().unwrap().is_capturing());
        assert!(!state.lock().operation_active);
        assert!(worker.hello);
        assert!(!worker.retired_requests.contains_key(&id));
        assert!(!worker.pending.contains_key(&id));
        worker.check_deadlines();
        assert!(worker.hello);
    }

    #[test]
    fn live_outcomes_query_rejects_ordinary_reply() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.hello = true;
        let mut reader = BufReader::new(peer);
        let id = worker
            .issue("outcomes", json!({"operation_id":OP}), None)
            .unwrap();
        worker.write();
        assert_eq!(read(&mut reader, "outcomes")["request_id"], id);
        send(
            &mut reader,
            json!({"type":"reply","request_id":id,
            "result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(!worker.hello);
        assert!(state.lock().recovery.contains("outcome completion"));
        assert!(state.lock().observed_actions.is_empty());
    }

    #[test]
    fn live_ordinary_cancellation_replies_remain_valid() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        for (kind, fields, reason) in [
            ("start", json!({}), "start_cancelled"),
            (
                "ptt_press",
                json!({"operation_id":OP,"utterance_id":1,
                "interrupted_output_id":null,"played_samples":0}),
                "press_cancelled",
            ),
        ] {
            let id = worker.issue(kind, fields, None).unwrap();
            worker.reply(json!({"type":"reply","request_id":id,"result":"not_ready",
                "operation_id":null,"reason":reason}));
            assert!(
                worker.hello,
                "{kind} cancellation disconnected the attachment"
            );
        }
    }

    #[test]
    fn partially_transmitted_control_line_finishes_before_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        let id = worker
            .issue("outcomes", json!({"operation_id":OP}), None)
            .unwrap();
        let original = worker.writer.front().unwrap().bytes.clone();
        let (socket, peer) = UnixStream::pair().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());
        worker
            .socket
            .as_mut()
            .unwrap()
            .write_all(&original[..3])
            .unwrap();
        worker.writer.front_mut().unwrap().sent = 3;
        worker.control_bytes -= 3;
        worker.pending.get_mut(&id).unwrap().sent = true;
        worker.command(Command::End(None));
        assert_eq!(worker.writer.front().unwrap().bytes, original);
        assert_eq!(worker.writer.front().unwrap().sent, 3);
        assert!(worker.retired_requests.contains_key(&id));
        worker.write();
        let mut reader = BufReader::new(peer);
        let completed = read(&mut reader, "outcomes");
        assert_eq!(completed["request_id"], id);
        let end = read(&mut reader, "end");
        assert!(end["request_id"].as_i64().unwrap() > i64::from(id));
    }

    #[test]
    fn repeated_acknowledged_end_drops_wholly_unsent_query_metadata() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        worker.socket = Some(socket.into());
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut reader = BufReader::new(peer);
        worker.hello = true;
        worker.operation = Some(OP.into());
        for _ in 0..(MAX_CONTROL + 2) {
            worker.command(Command::End(None));
            worker.write();
            let end = read(&mut reader, "end");
            worker.reply(json!({"type":"reply","request_id":end["request_id"],
                "result":"ok","operation_id":null,"reason":"operation_ended"}));
            assert!(worker.writer.iter().any(|line| line.sent == 0
                && serde_json::from_slice::<Value>(&line.bytes).unwrap()["type"] == "outcomes"));
        }
        worker.local_end();
        assert!(
            worker.retired_requests.is_empty(),
            "unsent queries have no reply source"
        );
        assert!(worker.hello);
    }

    #[test]
    fn sent_retirements_count_against_control_admission() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let (socket, peer) = UnixStream::pair().unwrap();
        worker.socket = Some(socket.into());
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut reader = BufReader::new(peer);
        worker.hello = true;
        for _ in 0..MAX_CONTROL {
            worker
                .issue("outcomes", json!({"operation_id":OP}), None)
                .unwrap();
            worker.write();
            let _ = read(&mut reader, "outcomes");
            worker.local_end();
        }
        assert!(worker
            .issue("outcomes", json!({"operation_id":OP}), None)
            .is_err());
        let end_id = worker
            .issue("end", json!({"operation_id":null}), None)
            .unwrap();
        worker.ended_operation = Some(OP.into());
        worker.reply(json!({"type":"reply","request_id":end_id,
            "result":"ok","operation_id":null,"reason":"operation_ended"}));
        assert!(!worker.hello, "outcomes capacity failure was not visible");
        assert!(state
            .lock()
            .recovery
            .contains("cannot query retained outcomes"));
    }

    #[test]
    fn sent_retirement_keeps_its_queued_deadline() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        let (socket, peer) = UnixStream::pair().unwrap();
        worker.socket = Some(socket.into());
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut reader = BufReader::new(peer);
        worker.hello = true;
        let id = worker
            .issue("outcomes", json!({"operation_id":OP}), None)
            .unwrap();
        worker.write();
        let _ = read(&mut reader, "outcomes");
        worker.pending.get_mut(&id).unwrap().deadline = Instant::now() - TICK;
        worker.local_end();
        worker.check_deadlines();
        assert!(
            !worker.hello,
            "retired sent query escaped its queued deadline"
        );
        assert!(state.lock().recovery.contains("deadline"));
    }

    #[test]
    fn retired_completions_require_known_id_kind_and_outcomes_identity() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for (kind, mut completion, survives) in [
            (
                "outcomes",
                json!({"type":"outcomes_snapshot","request_id":1,
                "operation_id":OP,"retention":"not_retained","records":[]}),
                true,
            ),
            (
                "outcomes",
                json!({"type":"outcomes_snapshot","request_id":1,
                "operation_id":"fedcba9876543210fedcba9876543210",
                "retention":"not_retained","records":[]}),
                false,
            ),
            (
                "outcomes",
                json!({"type":"reply","request_id":1,"result":"invalid",
                "operation_id":null,"reason":"input_invalid"}),
                false,
            ),
            (
                "media_ready",
                json!({"type":"outcomes_snapshot","request_id":1,
                "operation_id":OP,"retention":"not_retained","records":[]}),
                false,
            ),
            (
                "media_ready",
                json!({"type":"reply","request_id":1,
                "result":"not_ready","operation_id":null,"reason":"media_not_ready"}),
                true,
            ),
        ] {
            let (_tx, rx) = mpsc::sync_channel(1);
            let (_end_tx, end_rx) = mpsc::sync_channel(1);
            let state = snapshot(Path::new("/private/tmp/unused.sock"));
            let mut worker = Worker::new(
                PathBuf::new(),
                state,
                rx,
                end_rx,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            worker.hello = true;
            worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
            let (socket, peer) = UnixStream::pair().unwrap();
            worker.socket = Some(socket.into());
            peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
            let mut reader = BufReader::new(peer);
            let fields = if kind == "outcomes" {
                json!({"operation_id":OP})
            } else {
                json!({"ready":true})
            };
            let id = worker.issue(kind, fields, None).unwrap();
            worker.write();
            let _ = read(&mut reader, kind);
            worker.local_end();
            completion["request_id"] = json!(id);
            worker.receive(completion.clone());
            assert_eq!(worker.hello, survives);
            if survives {
                worker.receive(completion);
                assert!(!worker.hello, "duplicate completion was accepted");
            }
        }

        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        worker.receive(json!({"type":"outcomes_snapshot","request_id":1,
            "operation_id":OP,"retention":"not_retained","records":[]}));
        assert!(!worker.hello, "unknown completion retained attachment");
    }

    #[test]
    fn live_outcomes_snapshot_rejects_wrong_operation_identity() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        let id = worker
            .issue("outcomes", json!({"operation_id":OP}), None)
            .unwrap();
        worker.receive(json!({"type":"outcomes_snapshot","request_id":id,
            "operation_id":"fedcba9876543210fedcba9876543210",
            "retention":"not_retained","records":[]}));
        assert!(!worker.hello);
    }

    #[test]
    fn queued_start_deadline_revokes_attachment_and_fails_waiter() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        let (reply, result) = oneshot::channel();
        worker.pending.insert(
            1,
            Pending {
                kind: "start",
                deadline: Instant::now() - TICK,
                reply: Some(reply),
                requested_ready: None,
                empty_release: false,
                sent: false,
                operation_id: None,
            },
        );
        worker.check_deadlines();
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(state.lock().recovery.contains("deadline"));
        assert!(worker.decoder.is_none());
    }

    #[test]
    fn server_silence_revokes_attachment_without_replay() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.decoder = Some(Decoder::new(Direction::Server).unwrap());
        worker.last_received = Instant::now() - SILENCE;
        worker.check_deadlines();
        assert!(state.lock().recovery.contains("heartbeat"));
        assert!(worker.decoder.is_none());
        assert!(worker.writer.is_empty());
    }

    #[test]
    fn generation_done_waits_for_measured_drain_and_retired_audio_stays_silent() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            state,
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.media = Some(DeviceMedia::test_idle());
        worker.media.as_mut().unwrap().new_operation(OP).unwrap();
        worker.operation = Some(OP.into());
        worker.hello = true;
        let frame = json!({"type":"output_audio","operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])});
        worker.receive(frame.clone());
        worker.receive(
            json!({"type":"output_done","operation_id":OP,"output_id":1,"final_samples":480}),
        );
        worker.last_progress = Instant::now() - Duration::from_millis(100);
        worker.poll_media();
        assert!(worker.output.is_some());
        assert!(
            worker.writer.is_empty(),
            "generation done is not playback complete"
        );
        worker.media.as_mut().unwrap().test_drain_output(960);
        worker.last_progress = Instant::now() - Duration::from_millis(100);
        worker.poll_media();
        assert!(worker.output.is_none());
        assert!(worker.retired_outputs.contains(&1));
        let complete: Value = serde_json::from_slice(&worker.writer.back().unwrap().bytes).unwrap();
        assert_eq!(complete["state"], "complete");
        assert_eq!(complete["played_samples"], 480);
        let before = worker.writer.len();
        worker.receive(frame);
        assert_eq!(worker.writer.len(), before);
        assert!(worker.output.is_none());
    }

    #[test]
    fn one_dimensional_final_count_mismatch_aborts_without_complete() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.media = Some(DeviceMedia::test_idle());
        worker.media.as_mut().unwrap().new_operation(OP).unwrap();
        worker.operation = Some(OP.into());
        worker.hello = true;
        worker.receive(
            json!({"type":"output_audio","operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])}),
        );
        worker.receive(
            json!({"type":"output_done","operation_id":OP,"output_id":1,"final_samples":481}),
        );
        assert!(!state.lock().output_ready);
        assert!(worker.retired_outputs.contains(&1));
        let reports: Vec<Value> = worker
            .writer
            .iter()
            .filter_map(|line| serde_json::from_slice(&line.bytes).ok())
            .collect();
        assert!(reports
            .iter()
            .any(|report| report["type"] == "playback" && report["state"] == "aborted"));
        assert!(!reports.iter().any(|report| report["state"] == "complete"));
    }

    #[test]
    fn failed_device_cleanup_keeps_owner_and_blocks_reattachment() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.media = Some(DeviceMedia::test_idle());
        worker.media.as_mut().unwrap().new_operation(OP).unwrap();
        worker
            .media
            .as_mut()
            .unwrap()
            .begin_output_test(OP, "1", 48_000)
            .unwrap();
        worker.media.as_mut().unwrap().test_fail_output_cleanup();
        worker.operation = Some(OP.into());
        worker.disconnect("socket lost");
        assert!(worker.media.is_some(), "failed cleanup retains its owner");
        assert!(!state.lock().output_ready);
        worker.attach();
        assert!(state.lock().recovery.contains("restart Kiki"));
        assert!(worker.decoder.is_none());
    }

    #[test]
    fn failed_output_interruption_cannot_admit_successor_press() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let state = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut worker = Worker::new(
            PathBuf::new(),
            Arc::clone(&state),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.media = Some(DeviceMedia::test_idle());
        worker.media.as_mut().unwrap().new_operation(OP).unwrap();
        worker
            .media
            .as_mut()
            .unwrap()
            .begin_output_test(OP, "1", 48_000)
            .unwrap();
        worker.media.as_mut().unwrap().test_fail_output_cleanup();
        worker.output = Some(Output {
            id: 1,
            count: 0,
            played: 0,
            done: false,
            last_report: Instant::now(),
        });
        worker.operation = Some(OP.into());
        worker.ready_sent = true;
        worker.hello = true;
        let (reply, result) = oneshot::channel();
        worker.command(Command::Ptt(true, reply));
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(worker.operation.is_none());
        assert!(worker.media.is_some(), "failed cleanup remains owned");
        assert!(!worker
            .writer
            .iter()
            .any(|line| line.bytes.windows(9).any(|part| part == b"ptt_press")));
    }
}
