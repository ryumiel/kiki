//! One attachment and its device owner. The UI only exchanges bounded commands
//! and snapshots with this worker; no provider or service process lives here.
use crate::client::ClientSnapshot;
use crate::error::{DesktopCommandError, DesktopErrorCode, NativeMediaError as MediaError};
use crate::native_client::{self, Decoder, Direction};
use crate::native_media::{DeviceMedia, FinalAudio};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(target_os = "macos")]
use std::fs;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::{
    fs::{FileTypeExt, MetadataExt},
    net::UnixStream,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[cfg(all(test, target_os = "macos"))]
#[path = "client_transport_offline_peer_driver.rs"]
mod client_transport_offline_peer_driver;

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
    #[cfg(test)]
    InjectSamples(Vec<f32>),
    Stop,
}

pub(crate) struct ClientTransport {
    tx: mpsc::SyncSender<Command>,
    end_tx: mpsc::SyncSender<Command>,
    pub(crate) urgent_end: Arc<AtomicBool>,
    pub(crate) stopped: Arc<AtomicBool>,
    join: Mutex<Option<thread::JoinHandle<()>>>,
    snapshot: Arc<Mutex<ClientSnapshot>>,
}

impl ClientTransport {
    pub(crate) fn spawn(path: PathBuf, snapshot: Arc<Mutex<ClientSnapshot>>) -> Self {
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
    pub(crate) fn send(&self, command: Command) -> Result<(), DesktopCommandError> {
        let channel = if matches!(command, Command::End(_)) {
            &self.end_tx
        } else {
            &self.tx
        };
        channel
            .try_send(command)
            .map_err(|_| unavailable("client command queue is full"))
    }
    pub(crate) fn end_now(&self) {
        self.urgent_end.store(true, Ordering::Release);
        let _ = self.end_tx.try_send(Command::End(None));
    }
    pub(crate) fn mark_end(&self) {
        self.urgent_end.store(true, Ordering::Release);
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
                log::warn!("native client cleanup outcome=failed");
                let mut snapshot = self.snapshot.lock();
                if !snapshot.recovery.starts_with("Local media fault (") {
                    snapshot.recovery = "Native client worker cleanup failed".into();
                }
            }
        } else {
            log::warn!("native client cleanup outcome=pending");
            let mut snapshot = self.snapshot.lock();
            if !snapshot.recovery.starts_with("Local media fault (") {
                snapshot.recovery = "Native client worker is still cleaning up".into();
            }
        }
    }
}

fn unavailable(message: impl Into<String>) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

// Fixed local evidence only; this never contains provider or device payloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MediaFault {
    phase: &'static str,
    error: MediaError,
}

fn set_recovery(
    snapshot: &mut ClientSnapshot,
    fault: Option<MediaFault>,
    status: impl Into<String>,
) {
    snapshot.recovery = match fault {
        Some(fault) => format!(
            "Local media fault ({} / {:?}); restart Kiki",
            fault.phase, fault.error
        ),
        None => status.into(),
    };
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
    count: u64,
    next: u64,
}

struct Worker {
    path: PathBuf,
    snapshot: Arc<Mutex<ClientSnapshot>>,
    rx: mpsc::Receiver<Command>,
    end_rx: mpsc::Receiver<Command>,
    urgent_end: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    #[cfg(unix)]
    socket: Option<UnixStream>,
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
    operation: Option<String>,
    ended_operation: Option<String>,
    press_pending: Option<i32>,
    pressed: Option<i32>,
    desired_hold: bool,
    upload: Option<Upload>,
    output: Option<Output>,
    retired_outputs: HashSet<i32>,
    media: Option<DeviceMedia>,
    first_media_fault: Option<MediaFault>,
    hello: bool,
    ready_sent: bool,
    readiness_request: Option<i32>,
    last_received: Instant,
    last_write_progress: Instant,
    end_writer_since: Option<Instant>,
    last_heartbeat: Instant,
    next_attach: Instant,
    last_progress: Instant,
    held_since: Option<Instant>,
}

impl Worker {
    fn new(
        path: PathBuf,
        snapshot: Arc<Mutex<ClientSnapshot>>,
        rx: mpsc::Receiver<Command>,
        end_rx: mpsc::Receiver<Command>,
        urgent_end: Arc<AtomicBool>,
        stopped: Arc<AtomicBool>,
    ) -> Self {
        let now = Instant::now();
        Self {
            path,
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
            operation: None,
            ended_operation: None,
            press_pending: None,
            pressed: None,
            desired_hold: false,
            upload: None,
            output: None,
            retired_outputs: HashSet::new(),
            media: None,
            first_media_fault: None,
            hello: false,
            ready_sent: false,
            readiness_request: None,
            last_received: now,
            last_write_progress: now,
            end_writer_since: None,
            last_heartbeat: now,
            next_attach: now,
            last_progress: now,
            held_since: None,
        }
    }
    fn status(&self, status: impl Into<String>) {
        set_recovery(&mut self.snapshot.lock(), self.first_media_fault, status);
    }
    fn media_fault(&mut self, phase: &'static str, error: MediaError) {
        if self.first_media_fault.is_none() {
            self.first_media_fault = Some(MediaFault { phase, error });
            log::warn!("native media fault phase={phase} category={error:?}");
        }
        self.status("");
    }
    fn media_failed<T>(
        &mut self,
        phase: &'static str,
        result: Option<Result<T, MediaError>>,
    ) -> bool {
        match result {
            Some(Ok(_)) => false,
            Some(Err(error)) => {
                self.media_fault(phase, error);
                true
            }
            None => true,
        }
    }
    fn run(&mut self) {
        while !self.stopped.load(Ordering::Acquire) {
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
        self.disconnect("client stopped");
    }
    fn attach(&mut self) {
        self.next_attach = Instant::now() + Duration::from_secs(1);
        if self.media.as_ref().is_some_and(|media| !media.is_ready()) {
            self.status("Device cleanup or route failed; restart Kiki");
            return;
        }
        if let Err(reason) = inspect_endpoint(&self.path) {
            self.status(reason);
            return;
        }
        #[cfg(unix)]
        match UnixStream::connect(&self.path) {
            Ok(socket) => {
                if socket.set_nonblocking(true).is_err() {
                    self.status("cannot configure client socket");
                    return;
                }
                self.socket = Some(socket);
                self.decoder = Decoder::new(Direction::Server).ok();
                self.last_received = Instant::now();
                self.last_heartbeat = Instant::now();
                if self.issue("hello", json!({"version":1}), None).is_err() {
                    self.disconnect("cannot send hello");
                }
            }
            Err(_) => self
                .status("Rio is unavailable; start the separately configured native Rio service"),
        }
    }
    fn command(&mut self, command: Command) {
        match command {
            Command::Stop => self.stopped.store(true, Ordering::Release),
            #[cfg(test)]
            Command::InjectSamples(samples) => {
                if let Some(media) = &self.media {
                    media.test_capture_samples(&samples);
                }
            }
            Command::End(reply) => {
                self.local_end();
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
                            self.disconnect("Rio sent an invalid native client frame");
                            return;
                        }
                        self.last_received = Instant::now();
                        for value in values {
                            self.receive(value);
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
    fn receive(&mut self, value: Value) {
        if self.urgent_end.swap(false, Ordering::AcqRel) {
            self.local_end();
            self.end_fenced = true;
            self.end_completed = false;
        }
        let kind = value["type"].as_str().unwrap_or_default();
        if !self.hello && kind != "reply" {
            self.disconnect("Rio sent a message before hello acceptance");
            return;
        }
        match kind {
            "reply" => self.reply(value),
            "heartbeat" => {}
            "status" => {
                let mut s = self.snapshot.lock();
                s.core_ready = value["core"] == "ready";
                s.provider_ready = !self.end_fenced && value["provider"] == "ready";
                if let Some(op) = self.operation.as_deref() {
                    if value["operation_id"].as_str() != Some(op) {
                        drop(s);
                        self.local_end();
                    }
                }
            }
            "transcript" => {
                if value["operation_id"].as_str() == self.operation.as_deref() {
                    let mut s = self.snapshot.lock();
                    let text = value["text"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(4090)
                        .collect::<String>();
                    s.transcript.push(
                        format!(
                            "{}: {}",
                            value["speaker"].as_str().unwrap_or_default(),
                            text
                        )
                        .chars()
                        .take(4096)
                        .collect(),
                    );
                    if s.transcript.len() > 128 {
                        s.transcript.remove(0);
                    }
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
        let id = value["request_id"].as_i64().unwrap_or_default() as i32;
        let Some(pending) = self.pending.remove(&id) else {
            if let Some(retired) = self.retired_requests.remove(&id) {
                if retired.kind != "outcomes" {
                    return;
                }
            }
            self.disconnect("unmatched Rio reply");
            return;
        };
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
            if result != "ok" || operation.is_some() {
                self.disconnect(if value["reason"] == "unsupported_version" {
                    "Rio native client version is incompatible"
                } else {
                    "Rio denied native attachment"
                });
                return;
            }
            self.hello = true;
            {
                let mut s = self.snapshot.lock();
                s.service_ready = true;
                s.authorized = true;
                set_recovery(
                    &mut s,
                    self.first_media_fault,
                    "Connected; check devices, then Start",
                );
            }
            self.prepare_media();
        } else if pending.kind == "media_ready" {
            self.readiness_request = None;
            self.ready_sent = result == "ok"
                && pending.requested_ready == Some(true)
                && self.media.as_ref().is_some_and(DeviceMedia::is_ready);
            if result != "ok" {
                self.status("Rio rejected media readiness");
            } else if self.ready_sent {
                let mut snapshot = self.snapshot.lock();
                snapshot.input_ready = true;
                snapshot.output_ready = true;
                set_recovery(
                    &mut snapshot,
                    self.first_media_fault,
                    "Rio media ready; Start is available",
                );
            }
        } else if pending.kind == "start" && result == "ok" && !self.end_fenced {
            if let Some(op) = operation.clone() {
                let admitted = self.media.as_mut().map(|m| m.new_operation(&op));
                if !self.media_failed("operation admission", admitted) {
                    self.first_media_fault = None;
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
                    set_recovery(&mut s, self.first_media_fault, "Voice operation ready");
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
                let utterance = self.next_utterance;
                self.pressed = Some(utterance);
                if self.desired_hold {
                    let op = self.operation.clone().unwrap_or_default();
                    let admitted = self.media.as_mut().map(|m| {
                        #[cfg(test)]
                        if self.snapshot.lock().selected_input.as_deref() == Some("fixture mic") {
                            return m.admit_test(&op, &utterance.to_string(), 24_000, 1);
                        }
                        m.admit(&op, &utterance.to_string())
                    });
                    if !self.media_failed("capture admission", admitted) {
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
            self.status(format!(
                "Rio {result}: {}",
                value["reason"].as_str().unwrap_or("unknown")
            ));
        }
        if let Some(reply) = pending.reply {
            let response = if result == "ok" {
                Ok(self.snapshot.lock().clone())
            } else {
                Err(unavailable(format!(
                    "Rio {result}: {}",
                    value["reason"].as_str().unwrap_or("unknown")
                )))
            };
            let _ = reply.send(response);
        }
    }
    fn prepare_media(&mut self) {
        let (input, output) = {
            let s = self.snapshot.lock();
            (s.selected_input.clone(), s.selected_output.clone())
        };
        #[cfg(test)]
        if input.as_deref() == Some("fixture mic") && output.as_deref() == Some("fixture speaker") {
            self.media = Some(DeviceMedia::test_idle());
            self.first_media_fault = None;
            self.status("Connected; check devices, then Start");
            let _ = self.issue("media_ready", json!({"ready":true}), None);
            return;
        }
        match (input, output) {
            (Some(input), Some(output)) => match DeviceMedia::ready(&input, &output) {
                Ok(media) => {
                    self.media = Some(media);
                    self.first_media_fault = None;
                    self.status("Connected; check devices, then Start");
                    let _ = self.issue("media_ready", json!({"ready":true}), None);
                }
                Err(error) => {
                    self.media_fault("device preparation", error);
                }
            },
            _ => self.status("Choose available input and output devices"),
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
            let admitted = if start == 0 {
                self.media.as_mut().map(|m| {
                    #[cfg(test)]
                    if self.snapshot.lock().selected_output.as_deref() == Some("fixture speaker") {
                        return m.begin_output_test(
                            self.operation.as_deref().unwrap_or_default(),
                            &id.to_string(),
                            48_000,
                        );
                    }
                    m.begin_output(
                        self.operation.as_deref().unwrap_or_default(),
                        &id.to_string(),
                    )
                })
            } else {
                None
            };
            if self.media_failed("output admission", admitted) {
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
        let accepted = if self
            .output
            .as_ref()
            .is_some_and(|o| !(o.id != id || o.count != start))
        {
            self.media.as_mut().map(|m| {
                m.queue_output(
                    self.operation.as_deref().unwrap_or_default(),
                    &id.to_string(),
                    start,
                    &pcm,
                )
            })
        } else {
            None
        };
        if self.media_failed("output queue", accepted) {
            self.output_fault("output sequence failed");
            return;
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
        let accepted = if self
            .output
            .as_ref()
            .is_some_and(|o| !(o.id != id || o.count != count))
        {
            self.media.as_mut().map(|m| {
                m.done_output(
                    self.operation.as_deref().unwrap_or_default(),
                    &id.to_string(),
                    count,
                )
            })
        } else {
            None
        };
        if self.media_failed("output final", accepted) {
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
                let send = progress.cursor > output.played
                    || done
                    || output.last_report.elapsed() >= Duration::from_millis(100);
                let id = output.id;
                output.played = progress.cursor;
                if send {
                    output.last_report = Instant::now();
                }
                if done {
                    let retired = self.media.as_mut().map(|m| {
                        m.finish_output_observed(
                            self.operation.as_deref().unwrap_or_default(),
                            &id.to_string(),
                        )
                    });
                    let retired = retired.map(|(result, fault)| {
                        if let Some(error) = fault {
                            self.media_fault("output retirement", error);
                        }
                        result
                    });
                    if self.media_failed("output retirement", retired) {
                        self.output_fault("output cleanup failed");
                        return;
                    }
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
            Some(Err(error)) => {
                self.media_fault("output progress", error);
                self.output_fault("device playback fault");
            }
            None => self.output_fault("device playback unavailable"),
        }
    }
    fn output_fault(&mut self, reason: &str) {
        if let Some(output) = self.output.take() {
            let interrupted = self.media.as_mut().map(|m| {
                m.interrupt_observed(
                    self.operation.as_deref().unwrap_or_default(),
                    &output.id.to_string(),
                )
            });
            let interrupted = interrupted.map(|(result, fault)| {
                if let Some(error) = fault {
                    self.media_fault("output interruption", error);
                }
                result
            });
            let cursor = match interrupted {
                Some(Ok(cursor)) => cursor,
                Some(Err(error)) => {
                    self.media_fault("output interruption", error);
                    output.played
                }
                None => output.played,
            };
            self.retired_outputs.insert(output.id);
            if self.queue(json!({"type":"playback","operation_id":self.operation,"output_id":output.id,"played_samples":cursor,"state":"aborted"}), false).is_err() {
                self.disconnect("cannot report aborted playback");
                return;
            }
        }
        self.status(reason);
        self.revoke_readiness();
    }
    fn interrupt_output(&mut self) -> Result<(Option<i32>, u64), ()> {
        let Some(output) = self.output.take() else {
            return Ok((None, 0));
        };
        let (result, fault) = self.media.as_mut().ok_or(())?.interrupt_observed(
            self.operation.as_deref().unwrap_or_default(),
            &output.id.to_string(),
        );
        if let Some(error) = fault {
            self.media_fault("output interruption", error);
        }
        let cursor = match result {
            Ok(cursor) => cursor,
            Err(error) => {
                self.media_fault("output interruption", error);
                return Err(());
            }
        };
        self.retired_outputs.insert(output.id);
        Ok((Some(output.id), cursor))
    }
    fn release(&mut self) {
        let Some(utterance) = self.pressed.take() else {
            return;
        };
        self.held_since = None;
        self.snapshot.lock().ptt_pressed = false;
        let Some(operation) = self.operation.clone() else {
            return;
        };
        let final_audio = if self.media.as_ref().is_some_and(DeviceMedia::is_capturing) {
            match self
                .media
                .as_mut()
                .map(|m| m.release(&operation, &utterance.to_string()))
            {
                Some(Ok(audio)) => Some(audio),
                Some(Err(error)) => {
                    self.media_fault("capture release", error);
                    None
                }
                None => None,
            }
        } else {
            Some(FinalAudio {
                frames: vec![],
                final_samples: 0,
            })
        };
        match final_audio {
            Some(audio) => {
                self.upload = Some(Upload {
                    utterance,
                    frames: audio.frames.into(),
                    count: audio.final_samples,
                    next: 0,
                });
            }
            None => {
                self.pressed = Some(utterance);
                self.abort_input("capture failed");
            }
        }
    }
    fn pump_upload(&mut self) {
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
                if let Some(upload) = self.upload.as_mut() {
                    upload.next += frame_len as u64;
                    upload.frames.pop_front();
                }
            }
            return;
        }
        let (utterance, count, next) = (upload.utterance, upload.count, upload.next);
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
        self.end_media("capture abort");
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
        self.status(reason);
        self.revoke_readiness();
    }
    fn end_media(&mut self, phase: &'static str) {
        if let Some(media) = self.media.as_mut() {
            let error = media.end();
            if let Some(error) = error {
                self.media_fault(phase, error);
            }
        }
    }
    fn local_end(&mut self) {
        self.readiness_request = None;
        self.end_media("operation end");
        if let Some(media) = self.media.as_mut() {
            if !media.is_ready() {
                self.ready_sent = false;
                let mut snapshot = self.snapshot.lock();
                snapshot.input_ready = false;
                snapshot.output_ready = false;
                set_recovery(
                    &mut snapshot,
                    self.first_media_fault,
                    "Device cleanup failed; restart Kiki",
                );
            }
        }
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
        self.local_end();
        #[cfg(unix)]
        {
            self.socket = None;
        }
        if let Some(mut decoder) = self.decoder.take() {
            let _had_partial_line = decoder.buffered_bytes() != 0;
            let _ = decoder.finish();
        }
        self.hello = false;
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
        s.service_ready = false;
        s.authorized = false;
        s.provider_ready = false;
        s.core_ready = false;
        s.input_ready = false;
        s.output_ready = false;
        set_recovery(&mut s, self.first_media_fault, reason);
        s.transcript.clear();
        s.observed_actions.clear();
        self.next_attach = Instant::now() + Duration::from_secs(1);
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
            serde_json::from_str(include_str!("../../../contracts/native-client-v1.json"))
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
    use std::os::unix::net::UnixListener;

    const OP: &str = "0123456789abcdef0123456789abcdef";

    fn snapshot(path: &Path) -> Arc<Mutex<ClientSnapshot>> {
        Arc::new(Mutex::new(ClientSnapshot {
            endpoint: path.display().to_string(),
            service_ready: false,
            authorized: false,
            provider_ready: false,
            input_ready: true,
            output_ready: true,
            core_ready: false,
            operation_active: false,
            operation_generation: 0,
            ptt_pressed: false,
            selected_input: Some("fixture mic".into()),
            selected_output: Some("fixture speaker".into()),
            available_inputs: vec!["fixture mic".into()],
            available_outputs: vec!["fixture speaker".into()],
            transcript: vec![],
            observed_actions: vec![],
            recovery: String::new(),
            restart_required: false,
        }))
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
    fn read(reader: &mut BufReader<UnixStream>, expected: &str) -> Value {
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
    fn send(reader: &mut BufReader<UnixStream>, value: Value) {
        reader
            .get_mut()
            .write_all(&native_client::encode(Direction::Server, &value).unwrap())
            .unwrap();
    }
    fn wait_ready(state: &Arc<Mutex<ClientSnapshot>>) {
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until {
            if state.lock().recovery.contains("Start is available") {
                return;
            }
            thread::sleep(TICK);
        }
        panic!("attachment was not ready: {}", state.lock().recovery);
    }

    fn diagnostic_worker() -> Worker {
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        Worker::new(
            PathBuf::new(),
            snapshot(Path::new("/private/tmp/unused.sock")),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        )
    }

    #[test]
    fn observed_output_fault_survives_end_cleanup_status_and_failed_start() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = diagnostic_worker();
        worker.media = Some(DeviceMedia::test_idle());
        worker.media.as_mut().unwrap().new_operation(OP).unwrap();
        worker.operation = Some(OP.into());
        worker.hello = true;
        worker.output_audio(&json!({"operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])}));
        worker.media.as_mut().unwrap().test_output_timing_fault();
        worker.media.as_mut().unwrap().test_fail_output_cleanup();
        worker.last_progress = Instant::now() - Duration::from_millis(100);
        worker.poll_media();
        assert_eq!(
            worker.first_media_fault,
            Some(MediaFault {
                phase: "output progress",
                error: MediaError::Timing
            })
        );
        let original = worker.snapshot.lock().recovery.clone();
        assert!(original.contains("output progress / Timing"));
        assert!(!original.contains("cleanup"));
        worker.local_end();
        assert!(worker.media.is_some());
        assert!(!worker.media.as_ref().unwrap().is_ready());
        assert_eq!(worker.snapshot.lock().recovery, original);
        let ready_id = worker
            .issue("media_ready", json!({"ready":false}), None)
            .unwrap();
        worker.reply(
            json!({"type":"reply","request_id":ready_id,"result":"invalid",
            "operation_id":null,"reason":"media_unavailable"}),
        );
        let start_id = worker.issue("start", json!({}), None).unwrap();
        worker.reply(json!({"type":"reply","request_id":start_id,"result":"ok",
            "operation_id":"abcdef0123456789abcdef0123456789","reason":"started"}));
        assert!(worker.operation.is_none());
        assert_eq!(worker.snapshot.lock().recovery, original);
        worker.attach();
        assert_eq!(worker.snapshot.lock().recovery, original);
    }

    #[test]
    fn interruption_before_progress_preserves_monitor_fault_through_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for cleanup_failed in [false, true] {
            let mut worker = diagnostic_worker();
            worker.media = Some(DeviceMedia::test_idle());
            worker.media.as_mut().unwrap().new_operation(OP).unwrap();
            worker.operation = Some(OP.into());
            worker.output_audio(&json!({"operation_id":OP,"output_id":1,
                "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])}));
            worker.media.as_mut().unwrap().test_output_timing_fault();
            if cleanup_failed {
                worker.media.as_mut().unwrap().test_fail_output_cleanup();
                assert_eq!(worker.interrupt_output(), Err(()));
            } else {
                assert_eq!(worker.interrupt_output(), Ok((Some(1), 0)));
            }
            assert!(worker.output.is_none());
            assert_eq!(
                worker.first_media_fault,
                Some(MediaFault {
                    phase: "output interruption",
                    error: MediaError::Timing
                })
            );
            let original = worker.snapshot.lock().recovery.clone();
            worker.local_end();
            assert_eq!(worker.snapshot.lock().recovery, original);
            assert!(original.contains("output interruption / Timing"));
        }
    }

    #[test]
    fn completed_output_retains_fault_published_during_retirement_join() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for cleanup_failed in [false, true] {
            let mut worker = diagnostic_worker();
            worker.media = Some(DeviceMedia::test_idle());
            worker.media.as_mut().unwrap().new_operation(OP).unwrap();
            worker.operation = Some(OP.into());
            worker.output_audio(&json!({"operation_id":OP,"output_id":1,
                "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])}));
            worker.output_done(&json!({"operation_id":OP,"output_id":1,"final_samples":480}));
            let media = worker.media.as_mut().unwrap();
            media.test_drain_output(960);
            media.test_publish_output_fault_on_stop();
            if cleanup_failed {
                media.test_fail_output_cleanup();
            }
            worker.last_progress = Instant::now() - Duration::from_millis(100);
            worker.poll_media();
            assert_eq!(
                worker.first_media_fault,
                Some(MediaFault {
                    phase: "output retirement",
                    error: MediaError::Timing
                })
            );
            assert!(worker.output.is_none());
            assert_eq!(worker.media.as_ref().unwrap().is_ready(), !cleanup_failed);
            let playback: Value = worker
                .writer
                .iter()
                .filter_map(|line| serde_json::from_slice::<Value>(&line.bytes).ok())
                .find(|value| value["type"] == "playback")
                .unwrap();
            assert_eq!(playback["played_samples"], 480);
            assert_eq!(
                playback["state"],
                if cleanup_failed {
                    "aborted"
                } else {
                    "complete"
                }
            );
            let original = worker.snapshot.lock().recovery.clone();
            worker.local_end();
            assert_eq!(worker.snapshot.lock().recovery, original);
        }
    }

    #[test]
    fn healthy_new_owner_and_successful_start_clear_old_fault() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = diagnostic_worker();
        worker.media_fault("capture release", MediaError::Loss);
        worker.snapshot.lock().selected_input = None;
        worker.prepare_media();
        assert!(
            worker.first_media_fault.is_some(),
            "missing selection cannot clear evidence"
        );
        worker.snapshot.lock().selected_input = Some("fixture mic".into());
        worker.prepare_media();
        assert!(worker.first_media_fault.is_none());
        assert!(!worker
            .snapshot
            .lock()
            .recovery
            .contains("Local media fault"));
        // An ordinary End permits a new operation; only successful admission
        // clears retained evidence, including after a rejected Start reply.
        worker.media_fault("capture release", MediaError::Loss);
        let failed = worker.issue("start", json!({}), None).unwrap();
        worker.reply(
            json!({"type":"reply","request_id":failed,"result":"invalid",
            "operation_id":null,"reason":"not_ready"}),
        );
        assert!(worker.first_media_fault.is_some());
        let started = worker.issue("start", json!({}), None).unwrap();
        worker.reply(json!({"type":"reply","request_id":started,"result":"ok",
            "operation_id":OP,"reason":"started"}));
        assert!(worker.first_media_fault.is_none());
        assert_eq!(worker.snapshot.lock().recovery, "Voice operation ready");
        worker.local_end();
        assert!(worker.media.as_ref().unwrap().is_ready());
        assert!(worker.first_media_fault.is_none());
    }

    #[test]
    fn transport_rejection_and_missing_media_do_not_invent_device_evidence() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = diagnostic_worker();
        worker.operation = Some(OP.into());
        worker.output_audio(&json!({"operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":"!"}));
        assert!(worker.first_media_fault.is_none());
        assert_eq!(worker.snapshot.lock().recovery, "invalid PCM");
        worker.output_audio(&json!({"operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])}));
        assert!(worker.first_media_fault.is_none());
        assert_eq!(worker.snapshot.lock().recovery, "output admission failed");
    }

    #[test]
    fn actual_socket_hello_media_ready_and_start_precede_capture() {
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
        assert_eq!(hello["version"], 1);
        send(
            &mut reader,
            json!({"type":"reply","request_id":hello["request_id"],"result":"ok","operation_id":null,"reason":"version_accepted"}),
        );
        let ready = read(&mut reader, "media_ready");
        assert_eq!(ready["ready"], true);
        send(
            &mut reader,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        send(
            &mut reader,
            json!({"type":"status","provider":"unavailable","core":"unavailable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}),
        );
        wait_ready(&state);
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
            json!({"type":"reply","request_id":hello["request_id"],"result":"ok","operation_id":null,"reason":"version_accepted"}),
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
    fn unsafe_socket_mode_sends_no_bytes() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_root, path, listener) = endpoint();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        let state = snapshot(&path);
        let transport = ClientTransport::spawn(path, Arc::clone(&state));
        listener.set_nonblocking(true).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(listener.accept().is_err());
        assert!(state.lock().recovery.contains("unsafe"));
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
            json!({"type":"reply","request_id":hello["request_id"],
            "result":"invalid","operation_id":null,"reason":"unsupported_version"}),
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
            json!({"type":"reply","request_id":hello["request_id"],"result":"ok","operation_id":null,"reason":"version_accepted"}),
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
            json!({"type":"status","provider":"connecting","core":"unavailable",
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
            json!({"type":"reply","request_id":hello["request_id"],"result":"ok","operation_id":null,"reason":"version_accepted"}),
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
        let (release_tx, release_rx) = oneshot::channel();
        transport.send(Command::Ptt(false, release_tx)).unwrap();
        assert!(!release_rx.blocking_recv().unwrap().unwrap().ptt_pressed);
        for (start, samples) in [(0, 480), (480, 480), (960, 7)] {
            let frame = read(&mut reader, "input_audio");
            assert_eq!(frame["start_sample"], start);
            assert_eq!(
                STANDARD
                    .decode(frame["pcm_base64"].as_str().unwrap())
                    .unwrap()
                    .len(),
                samples * 2
            );
        }
        let release = read(&mut reader, "ptt_release");
        assert_eq!(release["final_samples"], 967);
        assert_eq!(release["utterance_id"], press["utterance_id"]);
        transport.stop();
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
        worker.socket = Some(socket);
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
            worker.socket = Some(socket);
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
