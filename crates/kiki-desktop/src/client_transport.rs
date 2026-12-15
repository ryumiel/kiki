//! One attachment and its device owner. The UI only exchanges bounded commands
//! and snapshots with this worker; no provider or service process lives here.
use crate::client::{
    ClientSnapshot, ConfirmationOperation, ConversationMode, TranscriptEntry, TranscriptRole,
};
use crate::client_state::SnapshotSource;
use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::native_client::{self, Decoder, Direction};
use crate::native_media::{DeviceMedia, FinalAudio};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kiki_desktop_contracts::activity::{self, ActivityClient, SnapshotEffect};
use kiki_desktop_contracts::device_capabilities::{self, DeviceCapabilities};
use kiki_desktop_contracts::general_settings;
#[path = "client_character.rs"]
mod character;
#[path = "client_activity_transport.rs"]
pub(crate) mod client_activity_transport;
#[path = "client_base_definition.rs"]
pub(crate) mod client_base_definition;
#[cfg(any(windows, target_os = "macos"))]
#[path = "client_feedback.rs"]
mod client_feedback;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) use client_feedback::VoiceInbox;
#[path = "client_input.rs"]
mod client_input;
#[path = "client_output.rs"]
mod client_output;
#[path = "client_private_task.rs"]
pub(crate) mod client_private_task;
#[path = "client_training.rs"]
mod client_training;
#[cfg(windows)]
#[path = "../../kiki-desktop-app/src/saved_program_catalog.rs"]
mod saved_program_catalog;
#[cfg(windows)]
#[path = "../../kiki-desktop-app/src/saved_programs.rs"]
mod saved_programs;
#[cfg(windows)]
#[path = "../../kiki-desktop-app/src/saved_shortcut_catalog.rs"]
mod saved_shortcut_catalog;
#[cfg(windows)]
#[path = "saved_shortcuts.rs"]
mod saved_shortcuts;

#[cfg(windows)]
#[path = "saved_catalogs.rs"]
mod saved_catalogs;

#[cfg(windows)]
#[path = "client_device_work.rs"]
mod client_device_work;

#[cfg(any(windows, target_os = "macos"))]
use crate::native_media::feedback_policy::Fact;
use kiki_desktop_contracts::shared_conversation::{Cursor, FrameKind};
use kiki_desktop_contracts::voice_handoff::{self, VoiceRole};
use parking_lot::Mutex;
use serde_json::{json, Value};
#[cfg(all(test, target_os = "macos"))]
use std::collections::HashSet;
use std::collections::{HashMap, VecDeque};
#[cfg(target_os = "macos")]
use std::fs;
use std::io::{Read, Write};
#[cfg(target_os = "macos")]
use std::os::unix::fs::{FileTypeExt, MetadataExt};
#[cfg(unix)]
use std::path::Path;
#[cfg(any(target_os = "macos", all(test, windows)))]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[cfg(all(test, any(target_os = "macos", windows)))]
#[path = "client_transport_offline_peer_driver.rs"]
mod client_transport_offline_peer_driver;

#[cfg(all(test, windows))]
#[path = "client_transport_file_audio_driver.rs"]
mod client_transport_file_audio_driver;

#[cfg(all(test, target_os = "macos"))]
#[path = "client_transport_live_training_driver.rs"]
mod client_transport_live_training_driver;

#[path = "client_endpoint.rs"]
mod client_endpoint;
use client_endpoint::ClientStream;
pub(crate) use client_endpoint::Endpoint;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) use client_endpoint::{MANAGED_LABEL, OWNED_GENERAL_LABEL};

const TICK: Duration = Duration::from_millis(10);
const SILENCE: Duration = Duration::from_secs(5);
const MEDIA_LIMIT: usize = 384 * 1024;
const CONTROL_LIMIT: usize = 128 * 1024;
const TOTAL_LIMIT: usize = 512 * 1024;
const MAX_CONTROL: usize = 15;
const CONFIRMATION_GET: &str = "command_confirmation_default_get";
const CONFIRMATION_SET: &str = "command_confirmation_default_set";

fn confirmation_request(kind: &str) -> bool {
    matches!(kind, CONFIRMATION_GET | CONFIRMATION_SET)
}

type Reply = oneshot::Sender<Result<ClientSnapshot, DesktopCommandError>>;
type OwnedReply<T> = oneshot::Sender<Result<T, DesktopCommandError>>;
type OwnedWait = (
    OwnedReply<()>,
    oneshot::Receiver<Result<ClientSnapshot, DesktopCommandError>>,
);

/// The two slots belong to this worker, not to the observed UI projection.
/// Cleanup is deposited separately from the ordinary bounded command queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnedEffectKind {
    Start,
    Press,
}

struct OwnedEffect {
    token: String,
    attempt: String,
    request: Option<i32>,
    operation: Option<String>,
    utterance: Option<i32>,
    cleanup: Option<OwnedReply<()>>,
    begin_wait: Option<OwnedWait>,
    phase: OwnedPhase,
    abort_request: Option<i32>,
}

enum OwnedPhase {
    Reserved,
    ClaimingBegin,
    ClaimingReply,
    Active,
    Dispatching,
    Waiting(oneshot::Receiver<Result<ClientSnapshot, DesktopCommandError>>),
    Settling,
    Ending,
    Failed { physical: bool },
}

#[derive(Default)]
struct OwnedEffects {
    ingress: Arc<Mutex<()>>,
    retiring: bool,
    start: Option<OwnedEffect>,
    press: Option<OwnedEffect>,
    #[cfg(test)]
    hold_priority: bool,
    #[cfg(test)]
    priority_checks: u64,
    #[cfg(test)]
    capture_admissions: u64,
    #[cfg(all(test, any(windows, target_os = "macos")))]
    capture_prepared: Option<Box<dyn FnOnce() + Send>>,
    #[cfg(all(test, target_os = "macos"))]
    abort_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(all(test, unix))]
    retirement_gate: Option<(mpsc::Sender<bool>, mpsc::Receiver<()>)>,
    #[cfg(test)]
    ending_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(test)]
    stopped_but_unavailable: bool,
    #[cfg(test)]
    dispatch_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(test)]
    begin_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(test)]
    reply_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(test)]
    claimed_begin_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(test)]
    claimed_reply_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(all(test, target_os = "macos"))]
    scoped_release_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    #[cfg(all(test, target_os = "macos"))]
    scoped_release_fault: bool,
}

impl OwnedEffects {
    fn slot(&mut self, kind: OwnedEffectKind) -> &mut Option<OwnedEffect> {
        match kind {
            OwnedEffectKind::Start => &mut self.start,
            OwnedEffectKind::Press => &mut self.press,
        }
    }

    fn find(&mut self, token: &str) -> Option<&mut OwnedEffect> {
        self.start
            .as_mut()
            .filter(|record| record.token == token)
            .or_else(|| self.press.as_mut().filter(|record| record.token == token))
    }
}

pub(crate) enum Command {
    GeneralEditor(tokio::sync::oneshot::Sender<Option<general_settings::Editor>>),
    #[cfg(any(windows, target_os = "macos"))]
    Feedback(
        String,
        Arc<AtomicBool>,
        Box<kiki_desktop_contracts::feedback::FeedbackDraft>,
        OwnedReply<kiki_desktop_contracts::feedback::FeedbackReply>,
    ),
    OwnedReserve(OwnedEffectKind, OwnedReply<String>),
    OwnedBegin(String, OwnedReply<()>),
    Start(Reply),
    RestoreGeneral(String, u32, Reply),
    Ptt(bool, Reply),
    End(Option<Reply>),
    ScopedEnd(Reply),
    ScopedRelease(Reply),
    Select(String, String, Reply),
    ConfirmationSetting(String, ConfirmationOperation, OwnedReply<bool>),
    RestartConversation(String, String, Reply),
    SelectVoice(String, String, Reply),
    ClientActivity(
        String,
        String,
        client_activity_transport::Operation,
        OwnedReply<Value>,
    ),
    Character(String, String, Value, OwnedReply<Value>),
    BaseDefinition(
        String,
        String,
        client_base_definition::Operation,
        OwnedReply<Value>,
    ),
    PrivateTask(
        String,
        String,
        client_private_task::Operation,
        OwnedReply<client_private_task::TaskReply>,
    ),
    BaseObservations(
        String,
        String,
        OwnedReply<Vec<client_base_definition::Observation>>,
    ),
    Activity(
        String,
        String,
        activity::Operation,
        OwnedReply<activity::Snapshot>,
    ),
    #[cfg(target_os = "ios")]
    EnableAudio(String, Reply),
    #[cfg(all(test, target_os = "macos"))]
    InjectSamples(Vec<f32>),
    #[cfg(all(test, target_os = "macos"))]
    InspectMedia(oneshot::Sender<Value>),
    #[cfg(all(test, target_os = "macos"))]
    AwaitOutputDone(oneshot::Sender<()>),
    #[cfg(all(test, target_os = "macos"))]
    AwaitPlayback(oneshot::Sender<()>),
    #[cfg(all(test, target_os = "macos"))]
    DrainOutput(usize),
    #[cfg(all(test, target_os = "macos"))]
    FailInput,
    #[cfg(all(test, windows))]
    FailGeneralPlayback {
        native: bool,
        observed: oneshot::Sender<Result<(), crate::error::NativeMediaError>>,
    },
    #[cfg(all(test, target_os = "macos"))]
    AbortInputForTest,
    #[cfg(all(test, target_os = "macos"))]
    HoldWorker(mpsc::Sender<()>, mpsc::Receiver<()>),
    Stop,
    #[cfg(any(windows, target_os = "macos"))]
    DetachSelected {
        epoch: String,
        deadline: Instant,
        reply: mpsc::Sender<bool>,
    },
}

pub(crate) struct ClientTransport {
    v3: bool,
    #[cfg(windows)]
    voice_route: WindowsVoiceRoute,
    tx: mpsc::SyncSender<Command>,
    end_tx: mpsc::SyncSender<Command>,
    pub(crate) urgent_end: Arc<AtomicBool>,
    pub(crate) stopped: Arc<AtomicBool>,
    join: Mutex<Option<thread::JoinHandle<bool>>>,
    cleanup_failed: Arc<AtomicBool>,
    snapshot: Arc<SnapshotSource>,
    owned: Arc<Mutex<OwnedEffects>>,
}

#[cfg(windows)]
enum WindowsVoiceRoute {
    Verified,
    OwnedGeneral(kiki_runtime::supervisor::process::RioLaunchRetirement),
    Unverified,
}

#[cfg(windows)]
fn supports_verified_voice(endpoint: &Endpoint) -> bool {
    matches!(endpoint, Endpoint::Managed(_) | Endpoint::ProtectedV3(..))
}

pub(crate) type PromptSource =
    Arc<dyn Fn(Option<ConversationMode>) -> Result<Option<Value>, &'static str> + Send + Sync>;

impl ClientTransport {
    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) fn try_spawn(
        path: impl Into<Endpoint>,
        snapshot: Arc<SnapshotSource>,
        prompt_source: Option<PromptSource>,
        #[cfg(target_os = "ios")] foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
    ) -> std::io::Result<Self> {
        Self::spawn_pinned(
            path,
            snapshot,
            prompt_source,
            #[cfg(any(windows, target_os = "macos"))]
            None,
            #[cfg(target_os = "ios")]
            foreground,
        )
    }

    pub(crate) fn spawn_pinned(
        path: impl Into<Endpoint>,
        snapshot: Arc<SnapshotSource>,
        prompt_source: Option<PromptSource>,
        #[cfg(any(windows, target_os = "macos"))] expected_instance: Option<String>,
        #[cfg(target_os = "ios")] foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
    ) -> std::io::Result<Self> {
        Self::spawn_with_socket(
            path.into(),
            snapshot,
            prompt_source,
            #[cfg(any(windows, target_os = "macos"))]
            expected_instance,
            #[cfg(any(windows, target_os = "macos"))]
            None,
            #[cfg(any(windows, target_os = "macos"))]
            None,
            #[cfg(target_os = "ios")]
            foreground,
        )
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn spawn_training_observer(
        path: Endpoint,
        snapshot: Arc<SnapshotSource>,
        loss_notice: tokio::sync::watch::Sender<u64>,
        inbox: VoiceInbox,
    ) -> std::io::Result<Self> {
        Self::spawn_with_socket(path, snapshot, None, None, None, Some((loss_notice, inbox)))
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn spawn_owned_general(
        connection: kiki_runtime::supervisor::process::OwnedRioConnection,
        snapshot: Arc<SnapshotSource>,
        prompt_source: Option<PromptSource>,
    ) -> std::io::Result<Self> {
        let (socket, _, retirement) = connection.into_parts();
        let socket = socket.into_std()?;
        socket.set_nodelay(true)?;
        socket.set_nonblocking(true)?;
        retirement.while_active(|| Ok(()))?;
        Self::spawn_with_socket(
            Endpoint::OwnedGeneral,
            snapshot,
            prompt_source,
            None,
            Some(ClientStream::OwnedGeneral(socket, retirement)),
            None,
        )
    }

    fn spawn_with_socket(
        path: Endpoint,
        snapshot: Arc<SnapshotSource>,
        prompt_source: Option<PromptSource>,
        #[cfg(any(windows, target_os = "macos"))] expected_instance: Option<String>,
        #[cfg(any(windows, target_os = "macos"))] initial_general: Option<ClientStream>,
        #[cfg(any(windows, target_os = "macos"))] observer: Option<(
            tokio::sync::watch::Sender<u64>,
            VoiceInbox,
        )>,
        #[cfg(target_os = "ios")] foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
    ) -> std::io::Result<Self> {
        let v3 = path.is_v3();
        #[cfg(windows)]
        let voice_route = if supports_verified_voice(&path) {
            WindowsVoiceRoute::Verified
        } else if let Some(retirement) = initial_general
            .as_ref()
            .and_then(ClientStream::general_retirement)
        {
            WindowsVoiceRoute::OwnedGeneral(retirement.clone())
        } else {
            WindowsVoiceRoute::Unverified
        };
        let (tx, rx) = mpsc::sync_channel(32);
        let (end_tx, end_rx) = mpsc::sync_channel(1);
        let urgent_end = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let end = Arc::clone(&urgent_end);
        let stop = Arc::clone(&stopped);
        let owner_snapshot = Arc::clone(&snapshot);
        let cleanup_failed = Arc::new(AtomicBool::new(false));
        let owned = Arc::new(Mutex::new(OwnedEffects::default()));
        let worker_owned = owned.clone();
        let failure = cleanup_failed.clone();
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(instance) = expected_instance {
            snapshot.pin_managed_instance(instance);
        }
        let join = thread::Builder::new()
            .name("native-client".into())
            .spawn(move || {
                let mut worker = Worker::new(path, snapshot, rx, end_rx, end, stop);
                worker.owned = worker_owned;
                worker.prompt_source = prompt_source;
                #[cfg(any(windows, target_os = "macos"))]
                {
                    worker.initial_general = initial_general;
                    if let Some((loss_notice, inbox)) = observer {
                        worker.training.loss_notice = Some(loss_notice);
                        worker.feedback.inbox = inbox;
                    }
                }
                #[cfg(target_os = "ios")]
                {
                    worker.foreground = foreground;
                }
                run_owned(&mut worker, &failure, || loop {
                    thread::park();
                })
            })?;
        Ok(Self {
            v3,
            #[cfg(windows)]
            voice_route,
            tx,
            end_tx,
            urgent_end,
            stopped,
            join: Mutex::new(Some(join)),
            cleanup_failed,
            snapshot: owner_snapshot,
            owned,
        })
    }
    #[cfg(windows)]
    pub(crate) fn has_verified_voice_route(&self) -> bool {
        match &self.voice_route {
            WindowsVoiceRoute::Verified => true,
            WindowsVoiceRoute::OwnedGeneral(retirement) => retirement
                .while_active(|| Ok(self.snapshot.lock().authorized))
                .unwrap_or(false),
            WindowsVoiceRoute::Unverified => false,
        }
    }

    #[cfg(all(test, windows))]
    pub(crate) fn pause_owned_begin_for_test(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, at_begin) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        self.owned.lock().begin_gate = Some((entered, paused));
        (at_begin, resume)
    }

    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) fn spawn(path: impl Into<Endpoint>, snapshot: Arc<SnapshotSource>) -> Self {
        Self::try_spawn(
            path,
            snapshot,
            None,
            #[cfg(target_os = "ios")]
            None,
        )
        .expect("native client worker")
    }
    #[cfg(all(test, any(target_os = "macos", target_os = "ios")))]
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
            v3: false,
            tx,
            end_tx,
            urgent_end,
            stopped,
            join: Mutex::new(Some(join)),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot,
            owned: Arc::new(Mutex::new(OwnedEffects::default())),
        }
    }
    #[cfg(all(test, target_os = "ios"))]
    pub(crate) fn retiring_for_test(
        snapshot: Arc<SnapshotSource>,
        v3: bool,
        finish: impl FnOnce() + Send + 'static,
    ) -> Self {
        let mut transport = Self::finished_for_test(snapshot);
        assert!(transport.join.get_mut().take().unwrap().join().unwrap());
        transport.v3 = v3;
        transport.stopped.store(false, Ordering::Release);
        let running = transport.stopped.clone();
        *transport.join.get_mut() = Some(thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !running.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(TICK);
            }
            assert!(
                running.load(Ordering::Acquire),
                "test worker was not retired"
            );
            finish();
            true
        }));
        transport
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn test_set_endpoint(&self, endpoint: &str) {
        update_snapshot(&self.snapshot, |s| s.endpoint = endpoint.into());
    }
    pub(crate) fn snapshot_source(&self) -> &SnapshotSource {
        &self.snapshot
    }

    pub(crate) fn snapshot(&self) -> ClientSnapshot {
        self.snapshot.lock().clone()
    }
    pub(crate) fn cleanup_owned(&self, token: &str, reply: OwnedReply<()>) {
        let ingress = self.owned.lock().ingress.clone();
        let _claim = ingress.lock();
        let mut records = self.owned.lock();
        match records.find(token) {
            None => {
                let _ = reply.send(Ok(()));
            }
            Some(record) if record.cleanup.is_some() => {
                let _ = reply.send(Err(unavailable("owned cleanup is already pending")));
            }
            Some(record)
                if self.cleanup_failed.load(Ordering::Acquire)
                    || (self.stopped.load(Ordering::Acquire) && record.request.is_none()) =>
            {
                let _ = reply.send(Err(unavailable("owned cleanup was not confirmed")));
            }
            Some(record) if matches!(record.phase, OwnedPhase::Failed { .. }) => {
                let _ = reply.send(Err(unavailable("owned cleanup was not confirmed")));
            }
            Some(record)
                if matches!(
                    record.phase,
                    OwnedPhase::Dispatching | OwnedPhase::Waiting(_)
                ) =>
            {
                let _ = reply.send(Err(unavailable("owned cleanup is already pending")));
            }
            Some(record) => record.cleanup = Some(reply),
        }
    }
    pub(crate) fn send(&self, command: Command) -> Result<(), DesktopCommandError> {
        if self.cleanup_failed.load(Ordering::Acquire) {
            return Err(unavailable(
                "Native client worker cleanup failed; restart Kiki",
            ));
        }
        if matches!(
            command,
            Command::Start(_)
                | Command::RestoreGeneral(..)
                | Command::Ptt(true, _)
                | Command::Select(..)
        ) && self.owned.lock().retiring
        {
            return Err(unavailable("Native client worker is retiring"));
        }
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
        snapshot.revoke_attachment();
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
        update_snapshot(&self.snapshot, |s| s.restart_required = true);
    }
    pub(crate) fn retire(&self) {
        if self.v3 {
            self.detach();
            return;
        }
        self.owned.lock().retiring = true;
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
    pub(crate) fn detach(&self) {
        self.owned.lock().retiring = true;
        self.stop();
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn detach_selected(&self, epoch: String) -> Result<bool, DesktopCommandError> {
        if !self.stopped.load(Ordering::Acquire) {
            let (reply, result) = mpsc::channel();
            let deadline = Instant::now() + Duration::from_secs(2);
            self.send(Command::DetachSelected {
                epoch,
                deadline,
                reply,
            })?;
            if !result
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| unavailable("Client did not confirm Disconnect"))?
            {
                return Ok(false);
            }
        }
        self.stop();
        Ok(true)
    }
    pub(crate) fn cleanup_complete(&self) -> bool {
        let owner = self.join.lock();
        owner.is_none() && !self.cleanup_failed.load(Ordering::Acquire)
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
            if owner
                .take()
                .is_some_and(|join| !matches!(join.join(), Ok(true)))
            {
                self.cleanup_failed.store(true, Ordering::Release);
                let mut snapshot = self.snapshot.lock();
                snapshot.revoke_attachment();
                snapshot.recovery = "Native client worker cleanup failed".into();
            }
        } else if owner.is_some() {
            let reason = if self.cleanup_failed.load(Ordering::Acquire) {
                "Native client worker cleanup failed"
            } else {
                "Native client worker is still cleaning up"
            };
            update_snapshot(&self.snapshot, |s| s.recovery = reason.into());
        }
    }
}

fn fresh_effect_id() -> String {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("native-{id}")
}

fn update_snapshot<R>(
    snapshot: &SnapshotSource,
    update: impl FnOnce(&mut ClientSnapshot) -> R,
) -> R {
    update(&mut snapshot.lock())
}

fn unavailable(message: impl Into<String>) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

enum QueueError {
    Encoding,
    Full,
}

struct Line {
    bytes: Vec<u8>,
    sent: usize,
    media: bool,
    end: bool,
    device_reply: bool,
    request_id: Option<i32>,
    media_utterance: Option<i32>,
}

struct Pending {
    kind: &'static str,
    deadline: Instant,
    reply: Option<Reply>,
    confirmation_reply: Option<(OwnedReply<bool>, Option<bool>)>,
    restart: Option<(String, String)>,
    requested_ready: Option<bool>,
    empty_release: bool,
    sent: bool,
    operation_id: Option<String>,
    utterance_id: Option<i32>,
}

impl Pending {
    fn survives_operation_end(&self) -> bool {
        self.restart.is_some()
            || self.kind == voice_handoff::SELECT
            || matches!(self.kind, general_settings::GET | general_settings::PUT)
            || self.kind == "activity_request"
            || self.kind == client_activity_transport::REQUEST
            || self.kind == client_base_definition::REQUEST
            || self.kind.starts_with("feedback_")
            || self.kind == client_private_task::REQUEST
            || self.kind == "capability_publish_v2"
            || confirmation_request(self.kind)
    }
}

struct RetiredRequest {
    peer_confirmed: bool,
    kind: &'static str,
    deadline: Instant,
    operation_id: Option<String>,
}

struct ActivityExchange {
    id: i32,
    list: bool,
    expected: Option<(u64, u64)>,
    epoch: String,
    reply: Option<OwnedReply<activity::Snapshot>>,
}

#[derive(Default)]
struct V3State {
    status_seen: bool,
    recover_end: Option<String>,
}

struct Worker {
    endpoint: Endpoint,
    snapshot: Arc<SnapshotSource>,
    attempt_id: String,
    rx: mpsc::Receiver<Command>,
    end_rx: mpsc::Receiver<Command>,
    urgent_end: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    owned: Arc<Mutex<OwnedEffects>>,
    socket: Option<ClientStream>,
    #[cfg(any(windows, target_os = "macos"))]
    initial_general: Option<ClientStream>,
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
    input: client_input::Capture,
    playback: client_output::Playback,
    v3: V3State,
    media: Option<DeviceMedia>,
    prepare_media_on_attach: bool,
    #[cfg(target_os = "ios")]
    foreground: Option<crate::ios_rio_profile::ForegroundActivity>,
    hello: bool,
    shared_stream: bool,
    shared_media_admitted: bool,
    character: character::Character,
    voice_handoff_negotiated: bool,
    voice_state: Option<voice_handoff::VoiceState>,
    voice_selection: Option<(i32, String, u64)>,
    confirmation_available: bool,
    client_activity: client_activity_transport::Owner,
    training: client_training::Training,
    device_capabilities: DeviceCapabilities,
    clock_source: fn() -> Option<chrono::DateTime<chrono::FixedOffset>>,
    clock_offset: Option<Option<i32>>,
    activities: ActivityClient,
    base_definition: client_base_definition::Client,
    #[cfg(any(windows, target_os = "macos"))]
    feedback: client_feedback::Client,
    private_task: client_private_task::Client,
    activity_exchange: Option<ActivityExchange>,
    #[cfg(windows)]
    device_work: client_device_work::Owner,
    shared_cursor: Cursor,
    general: Option<general_settings::Channel>,
    shared_operation_active: bool,
    mode: Option<ConversationMode>,
    prompt_source: Option<PromptSource>,
    ready_sent: bool,
    readiness_request: Option<i32>,
    last_received: Instant,
    last_write_progress: Instant,
    end_writer_since: Option<Instant>,
    last_heartbeat: Instant,
    next_attach: Instant,
    last_progress: Instant,
    #[cfg(all(test, target_os = "macos"))]
    live_metrics: LiveMetrics,
    #[cfg(all(test, target_os = "macos"))]
    await_output_done: Option<oneshot::Sender<()>>,
    #[cfg(all(test, target_os = "macos"))]
    await_playback: Option<oneshot::Sender<()>>,
}

#[cfg(all(test, target_os = "macos"))]
#[derive(Default)]
struct LiveMetrics {
    released: Option<Instant>,
    first_pcm_ms: Option<f64>,
    first_non_silent_sample: Option<u64>,
    first_non_silent_played_ms: Option<f64>,
    first_non_silent_handoff_ms: Option<f64>,
    completed: bool,
    played: u64,
    queued_while_held: u64,
    output_id: Option<i32>,
    // Qualification only: retain bounded exact admitted PCM and real cursor observations.
    pcm: Vec<u8>,
    cursor_timeline: Vec<(i32, u64, f64)>,
}

fn run_owned(worker: &mut Worker, failure: &AtomicBool, quarantine: impl FnOnce()) -> bool {
    if worker.run() {
        return true;
    }
    failure.store(true, Ordering::Release);
    // Drop the command receivers so racing requests cannot wait on a parked owner.
    let (_, rx) = mpsc::sync_channel(1);
    let (_, end_rx) = mpsc::sync_channel(1);
    worker.rx = rx;
    worker.end_rx = end_rx;
    update_snapshot(&worker.snapshot, |s| {
        s.recovery = "Native client worker cleanup failed".into()
    });
    // Keep the physical owner on its worker thread until process termination.
    quarantine();
    false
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
        let attempt_id = fresh_effect_id();
        let endpoint = path.into();
        // On iOS, preparing the device activates AVAudioSession. A v3
        // attachment can recover Rio's operation and cursor without audio.
        let prepare_media_on_attach = !(cfg!(target_os = "ios") && endpoint.is_v3());
        Self {
            endpoint,
            training: client_training::Training::on_source(Arc::clone(&snapshot)),
            snapshot,
            attempt_id,
            rx,
            end_rx,
            urgent_end,
            stopped,
            owned: Arc::new(Mutex::new(OwnedEffects::default())),
            socket: None,
            #[cfg(any(windows, target_os = "macos"))]
            initial_general: None,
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
            input: Default::default(),
            playback: Default::default(),
            v3: V3State::default(),
            media: None,
            prepare_media_on_attach,
            #[cfg(target_os = "ios")]
            foreground: None,
            hello: false,
            shared_stream: false,
            shared_media_admitted: false,
            character: Default::default(),
            voice_handoff_negotiated: false,
            voice_state: None,
            voice_selection: None,
            confirmation_available: false,
            client_activity: client_activity_transport::Owner::default(),
            device_capabilities: DeviceCapabilities::default(),
            clock_source: || Some(chrono::Local::now().fixed_offset()),
            clock_offset: None,
            activities: ActivityClient::default(),
            base_definition: client_base_definition::Client::default(),
            #[cfg(any(windows, target_os = "macos"))]
            feedback: client_feedback::Client::default(),
            private_task: client_private_task::Client::default(),
            activity_exchange: None,
            #[cfg(windows)]
            device_work: client_device_work::Owner::new(),
            shared_cursor: Cursor::default(),
            general: None,
            shared_operation_active: false,
            mode: None,
            prompt_source: None,
            ready_sent: false,
            readiness_request: None,
            last_received: now,
            last_write_progress: now,
            end_writer_since: None,
            last_heartbeat: now,
            next_attach: now,
            last_progress: now,
            #[cfg(all(test, target_os = "macos"))]
            live_metrics: LiveMetrics::default(),
            #[cfg(all(test, target_os = "macos"))]
            await_output_done: None,
            #[cfg(all(test, target_os = "macos"))]
            await_playback: None,
        }
    }
    fn run(&mut self) -> bool {
        while !self.stopped.load(Ordering::Acquire) {
            #[cfg(target_os = "ios")]
            if self.foreground_retired()
                || (self.media.as_ref().is_some_and(DeviceMedia::retired)
                    && !self.discard_unadmitted_shared_media())
            {
                self.retire_ios_media();
                break;
            }

            self.process_owned_cleanup();
            self.process_urgent_end();
            while let Ok(command) = self.end_rx.try_recv() {
                self.process_owned_cleanup();
                self.command(command);
            }
            while let Ok(command) = self.rx.try_recv() {
                self.process_owned_cleanup();
                self.command(command);
                if self.stopped.load(Ordering::Acquire) {
                    break;
                }
            }
            if self.stopped.load(Ordering::Acquire) {
                break;
            }
            if self.decoder.is_none() && Instant::now() >= self.next_attach {
                self.attach();
            }
            self.read();
            self.process_owned_cleanup();
            self.check_deadlines();
            self.process_owned_cleanup();
            self.poll_media();
            self.pump_client_training();
            self.dispatch_general();
            self.refresh_device_clock();
            self.pump_activity_results();
            #[cfg(windows)]
            self.poll_device_work();
            if self.endpoint.is_v3() {
                self.pump_v3_playback();
            }
            self.pump_upload();
            if self.hello && self.last_heartbeat.elapsed() >= Duration::from_secs(1) {
                let _ = self.queue(json!({"type":"heartbeat"}), false);
                self.last_heartbeat = Instant::now();
            }
            #[cfg(target_os = "ios")]
            if self.foreground_retired() {
                self.retire_ios_media();
                break;
            }
            self.write();
            thread::sleep(TICK);
        }
        #[cfg(target_os = "ios")]
        let reason = self.snapshot.lock().recovery.clone();
        #[cfg(not(target_os = "ios"))]
        let reason = "client stopped".to_string();
        self.disconnect(&reason);
        self.media.is_none()
    }

    #[cfg(target_os = "ios")]
    fn foreground_retired(&self) -> bool {
        self.endpoint.is_v3()
            && !self
                .foreground
                .is_some_and(crate::ios_rio_profile::ForegroundActivity::is_current)
    }

    fn discard_unadmitted_shared_media(&mut self) -> bool {
        if !self.shared_stream || self.shared_media_admitted {
            return false;
        }
        self.media = None;
        true
    }

    #[cfg(any(target_os = "ios", all(test, target_os = "macos")))]
    fn retire_ios_media(&mut self) {
        let recovery = if self.endpoint.is_v3() {
            "iOS media or foreground authority retired; explicitly Connect / Recover"
        } else {
            self.command(Command::End(None));
            self.write();
            "iOS media or foreground authority retired; explicitly Connect / Recover, then Start"
        };
        self.disconnect(recovery);
    }

    fn process_owned_cleanup(&mut self) {
        if self.endpoint.is_v3() && self.owned.lock().retiring {
            return;
        }
        #[cfg(test)]
        {
            let mut records = self.owned.lock();
            if records.hold_priority {
                return;
            }
            records.priority_checks += 1;
        }
        for kind in [OwnedEffectKind::Start, OwnedEffectKind::Press] {
            let completed_wait = {
                let mut records = self.owned.lock();
                records.slot(kind).as_mut().and_then(|record| {
                    if let OwnedPhase::Waiting(receive) = &mut record.phase {
                        match receive.try_recv() {
                            Ok(result) => Some(result.map(|_| ())),
                            Err(oneshot::error::TryRecvError::Closed) => {
                                Some(Err(unavailable("owned cleanup was not confirmed")))
                            }
                            Err(oneshot::error::TryRecvError::Empty) => None,
                        }
                    } else {
                        None
                    }
                })
            };
            if let Some(result) = completed_wait {
                if kind == OwnedEffectKind::Press && result.is_ok() {
                    if let Some(record) = self.owned.lock().slot(kind).as_mut() {
                        record.phase = OwnedPhase::Settling;
                    }
                } else {
                    self.retire_owned(kind, result.is_ok());
                }
                continue;
            }
            let action = {
                let mut records = self.owned.lock();
                let slot = records.slot(kind);
                let Some(record) = slot.as_mut() else {
                    continue;
                };
                if matches!(record.phase, OwnedPhase::Failed { .. }) {
                    if let Some((reply, _)) = record.begin_wait.take() {
                        let _ = reply.send(Err(unavailable("owned begin was not confirmed")));
                    }
                    if let Some(reply) = record.cleanup.take() {
                        let _ = reply.send(Err(unavailable("owned cleanup was not confirmed")));
                    }
                    continue;
                }
                if matches!(
                    record.phase,
                    OwnedPhase::Ending | OwnedPhase::ClaimingBegin | OwnedPhase::ClaimingReply
                ) {
                    continue;
                }
                if let Some((_, receive)) = record.begin_wait.as_mut() {
                    match receive.try_recv() {
                        Ok(result) => {
                            let (reply, _) = record.begin_wait.take().unwrap();
                            let failed = result.is_err();
                            let _ = reply.send(result.map(|_| ()));
                            if failed && matches!(record.phase, OwnedPhase::Active) {
                                if let Some(cleanup) = record.cleanup.take() {
                                    let _ = cleanup.send(Ok(()));
                                }
                                *slot = None;
                                continue;
                            }
                        }
                        Err(oneshot::error::TryRecvError::Closed) => {
                            let (reply, _) = record.begin_wait.take().unwrap();
                            let _ = reply.send(Err(unavailable("owned begin was not confirmed")));
                            if matches!(record.phase, OwnedPhase::Active) {
                                if let Some(cleanup) = record.cleanup.take() {
                                    let _ = cleanup.send(Ok(()));
                                }
                                *slot = None;
                                continue;
                            }
                        }
                        Err(oneshot::error::TryRecvError::Empty) => {}
                    }
                }
                if matches!(record.phase, OwnedPhase::Waiting(_)) {
                    continue;
                }
                if matches!(record.phase, OwnedPhase::Settling) {
                    if record.cleanup.is_some() {
                        if !self.snapshot.lock().clone().input_ready {
                            let _ = record
                                .cleanup
                                .take()
                                .unwrap()
                                .send(Err(unavailable("owned release was not confirmed")));
                            record.phase = OwnedPhase::Failed { physical: true };
                        } else if self.input.pending() != record.request
                            && self.input.utterance().is_none()
                            && !self.pending.values().any(|pending| {
                                matches!(pending.kind, "ptt_release" | "input_abort")
                            })
                        {
                            let _ = record.cleanup.take().unwrap().send(Ok(()));
                            *slot = None;
                        }
                    }
                    continue;
                }
                if record.cleanup.is_none() {
                    continue;
                }
                let same_attachment = self.hello && record.attempt == self.attempt_id;
                if self.endpoint.is_v3() && kind == OwnedEffectKind::Press {
                    let exact = same_attachment
                        && record.utterance.is_some()
                        && record.utterance == self.input.pressed()
                        && record.operation == self.operation;
                    drop(records);
                    let confirmed = !exact || self.release_v3();
                    self.retire_owned(kind, confirmed);
                    continue;
                }
                let exact = match kind {
                    OwnedEffectKind::Start => {
                        record.request.is_some_and(|id| {
                            self.pending.get(&id).is_some_and(|p| p.kind == "start")
                        }) || record
                            .operation
                            .as_ref()
                            .is_some_and(|op| self.operation.as_ref() == Some(op))
                    }
                    OwnedEffectKind::Press => {
                        record
                            .operation
                            .as_ref()
                            .is_some_and(|op| self.operation.as_ref() == Some(op))
                            && (record.request == self.input.pending()
                                || record.utterance == self.input.pressed())
                    }
                };
                if !same_attachment || !exact {
                    let _ = record.cleanup.take().unwrap().send(Ok(()));
                    *slot = None;
                    continue;
                }
                record.phase = OwnedPhase::Dispatching;
                record.token.clone()
            };
            #[cfg(test)]
            let gate = { self.owned.lock().dispatch_gate.take() };
            #[cfg(test)]
            if let Some((entered, resume)) = gate {
                let _ = entered.send(());
                let _ = resume.recv();
            }
            let (send, receive) = oneshot::channel();
            match kind {
                OwnedEffectKind::Start => self.command(Command::ScopedEnd(send)),
                OwnedEffectKind::Press => self.command(Command::ScopedRelease(send)),
            }
            let mut records = self.owned.lock();
            if let Some(record) = records.find(&action) {
                if matches!(record.phase, OwnedPhase::Dispatching)
                    || (kind == OwnedEffectKind::Start
                        && matches!(record.phase, OwnedPhase::Ending))
                {
                    record.phase = OwnedPhase::Waiting(receive);
                }
            }
        }
    }
    fn attach(&mut self) {
        #[cfg(target_os = "ios")]
        if self.foreground_retired() {
            self.retire_ios_media();
            return;
        }
        self.attempt_id = fresh_effect_id();
        self.next_attach = Instant::now() + Duration::from_secs(1);
        if self.media.as_ref().is_some_and(|media| !media.is_ready()) {
            update_snapshot(&self.snapshot, |s| {
                s.recovery = "Device cleanup or route failed; restart Kiki".into()
            });
            return;
        }
        let socket = self.connect_socket();
        #[cfg(target_os = "ios")]
        if self.foreground_retired() {
            self.retire_ios_media();
            return;
        }
        match socket {
            Ok(socket) => self.attach_socket(socket),
            Err(reason) => {
                update_snapshot(&self.snapshot, |s| s.recovery = reason);
                #[cfg(target_os = "ios")]
                self.stopped.store(true, Ordering::Release);
            }
        }
    }

    fn attach_socket(&mut self, socket: ClientStream) {
        self.shared_stream = socket.shared_conversation();
        #[cfg(any(windows, target_os = "macos"))]
        self.feedback.attach(match &socket {
            ClientStream::Protected(stream) if self.shared_stream => stream.feedback_identity(),
            _ => None,
        });
        self.socket = Some(socket);
        let v3 = self.endpoint.is_v3();
        self.decoder = Decoder::new_stream(Direction::Server, v3, self.shared_stream).ok();
        self.last_received = Instant::now();
        self.last_heartbeat = Instant::now();
        self.send_hello();
    }

    fn send_hello(&mut self) {
        let Ok(version) = crate::native_client::protocol_version(self.endpoint.is_v3()) else {
            self.disconnect("Native client profile is invalid");
            return;
        };
        let mut fields = json!({"version":version});
        if self.shared_stream && self.endpoint.observes_training() {
            fields["optional_features"] = json!([
                device_capabilities::FEATURE,
                client_activity_transport::FEATURE,
                client_training::FEATURE,
                client_training::OUTPUT_FEATURE,
                client_training::MODEL_AUDIO_FEATURE,
                client_training::OBSERVER_FEATURE,
                voice_handoff::FEATURE,
                activity::FEATURE
            ]);
        } else if self.shared_stream {
            fields["optional_features"] = json!([
                native_client::CONFIRMATION_FEATURE,
                device_capabilities::FEATURE,
                client_activity_transport::FEATURE,
                client_training::FEATURE,
                client_training::OUTPUT_FEATURE,
                client_training::MODEL_AUDIO_FEATURE,
                character::FEATURE,
                character::PERSISTENT,
                voice_handoff::FEATURE,
                activity::FEATURE,
                device_capabilities::SAVED_PROGRAMS,
                device_capabilities::SAVED_SHORTCUTS,
                client_base_definition::FEATURE,
                client_base_definition::GENERAL_FEATURE,
                general_settings::FEATURE,
                client_private_task::FEATURE
            ]);
        }
        #[cfg(windows)]
        if let Some(features) = fields
            .get_mut("optional_features")
            .filter(|_| !self.endpoint.observes_training())
            .and_then(Value::as_array_mut)
        {
            features.push(json!(device_capabilities::SAVED_CATALOG_REFRESH));
        }
        #[cfg(any(windows, target_os = "macos"))]
        if self.feedback.host.is_some() {
            fields["optional_features"]
                .as_array_mut()
                .unwrap()
                .push(json!(client_feedback::FEATURE));
        }
        if self.issue("hello", fields, None).is_err() {
            self.disconnect("cannot send hello");
        }
    }

    fn connect_socket(&mut self) -> Result<ClientStream, String> {
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(socket) = self.initial_general.take() {
            return Ok(socket);
        }
        #[cfg(any(windows, target_os = "macos"))]
        if matches!(self.endpoint, Endpoint::Managed(_)) {
            #[cfg(windows)]
            let connecting = crate::integration_rio::connect_voice;
            #[cfg(target_os = "macos")]
            let connecting = crate::managed_darwin::connect_voice;
            let (socket, instance) = tauri::async_runtime::block_on(async {
                tokio::time::timeout(Duration::from_secs(1), connecting()).await
            })
            .map_err(|_| "Timed out checking managed Rio".to_string())?
            .map_err(|error| format!("Cannot verify managed Rio: {error}"))?;
            let socket = socket.into_std().map_err(|error| error.to_string())?;
            return self.pin_managed_socket(socket, instance);
        }
        self.endpoint.connect()
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn pin_managed_socket(
        &mut self,
        socket: std::net::TcpStream,
        instance: String,
    ) -> Result<ClientStream, String> {
        socket
            .set_nodelay(true)
            .map_err(|error| error.to_string())?;
        socket
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        if !self.snapshot.pin_managed_instance(instance) {
            return Err("Managed Rio changed. Select Connect / Recover to attach to it.".into());
        }
        Ok(ClientStream::Tcp(socket))
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::GeneralEditor(reply) => {
                let editor = self
                    .shared_cursor
                    .ready()
                    .and(self.general.as_ref())
                    .map(|g| g.editor.clone());
                let _ = reply.send(editor);
            }
            #[cfg(all(test, windows))]
            Command::FailGeneralPlayback { native, observed } => {
                assert!(self.endpoint.is_owned_general());
                const OP: &str = "fedcba9876543210fedcba9876543210";
                let media = self.media.as_mut().unwrap();
                let result = media.new_operation(OP).and_then(|()| {
                    if native {
                        media.begin_output_guarded(OP, "1", None)
                    } else {
                        media.begin_output_test(OP, "1", 48_000)
                    }
                });
                if result.is_ok() {
                    media.test_signal_output_stream_fault();
                    assert!(media.progress().is_err());
                    self.output_fault("device playback fault");
                }
                let _ = observed.send(result);
            }
            Command::ConfirmationSetting(epoch, operation, reply) => {
                self.command_confirmation(&epoch, operation, reply)
            }
            Command::RestartConversation(epoch, conversation, reply) => {
                self.restart_conversation(epoch, conversation, reply);
            }
            Command::SelectVoice(epoch, conversation, reply) => {
                self.select_voice(epoch, conversation, reply);
            }
            Command::ClientActivity(epoch, conversation, operation, reply) => {
                self.issue_client_activity(&epoch, &conversation, operation, reply);
            }
            #[cfg(any(windows, target_os = "macos"))]
            Command::Feedback(epoch, delivered, action, reply) => {
                self.issue_feedback(epoch, delivered, *action, reply)
            }
            Command::PrivateTask(epoch, conversation, operation, reply) => {
                self.issue_private_task(epoch, &conversation, operation, reply);
            }
            Command::Character(epoch, conversation, request, reply) => {
                if !reply.is_closed() {
                    let _ = reply.send(self.character_request(&epoch, &conversation, request));
                }
            }
            Command::BaseDefinition(epoch, conversation, operation, reply) => {
                self.issue_base_definition(&epoch, &conversation, operation, reply);
            }
            Command::BaseObservations(epoch, conversation, reply) => {
                let result = if self.owns_base_conversation(&epoch, &conversation) {
                    Ok(self.base_definition.take_observations())
                } else {
                    Err(unavailable("The displayed Rio conversation changed"))
                };
                let _ = reply.send(result);
            }
            Command::Activity(epoch, conversation, operation, reply) => {
                if reply.is_closed() {
                    return;
                }
                if !self.snapshot.owns_authorized_attachment(&epoch)
                    || !self
                        .shared_cursor
                        .ready()
                        .is_some_and(|(id, _)| id == conversation)
                {
                    let _ = reply.send(Err(unavailable("The displayed Rio conversation changed")));
                    return;
                }
                self.issue_activity(operation, Some(reply));
            }
            #[cfg(any(windows, target_os = "macos"))]
            Command::DetachSelected {
                epoch,
                deadline,
                reply,
            } => {
                let matched =
                    Instant::now() < deadline && self.snapshot.attachment_epoch() == epoch;
                if matched {
                    self.owned.lock().retiring = true;
                    self.stopped.store(true, Ordering::Release);
                }
                let _ = reply.send(matched);
            }
            Command::OwnedReserve(kind, reply) => {
                #[cfg(any(windows, target_os = "macos"))]
                if self.owned_general_retired() {
                    let _ = reply.send(Err(unavailable("General Rio has stopped")));
                    return;
                }
                if !self.hello || self.snapshot.lock().clone().restart_required {
                    let _ = reply.send(Err(unavailable("Rio attachment is not authenticated")));
                    return;
                }
                let mut records = self.owned.lock();
                if records.retiring || reply.is_closed() {
                    let _ = reply.send(Err(unavailable("owned reservation is unavailable")));
                    return;
                }
                let slot = records.slot(kind);
                if slot.as_ref().is_some_and(|record| {
                    !matches!(record.phase, OwnedPhase::Reserved)
                        || record.request.is_some()
                        || record.cleanup.is_some()
                }) {
                    let _ = reply.send(Err(unavailable("owned effect is already active")));
                    return;
                }
                let token = fresh_effect_id();
                *slot = Some(OwnedEffect {
                    token: token.clone(),
                    attempt: self.attempt_id.clone(),
                    request: None,
                    operation: None,
                    utterance: None,
                    cleanup: None,
                    begin_wait: None,
                    phase: OwnedPhase::Reserved,
                    abort_request: None,
                });
                let _ = reply.send(Ok(token));
            }
            Command::OwnedBegin(token, reply) => {
                #[cfg(test)]
                let begin_gate = { self.owned.lock().begin_gate.take() };
                #[cfg(test)]
                if let Some((entered, resume)) = begin_gate {
                    let _ = entered.send(());
                    let _ = resume.recv();
                }
                let ingress = self.owned.lock().ingress.clone();
                let _claim = ingress.lock();
                let kind = {
                    let mut records = self.owned.lock();
                    let kind = if records.start.as_ref().is_some_and(|r| r.token == token) {
                        OwnedEffectKind::Start
                    } else {
                        OwnedEffectKind::Press
                    };
                    if records.retiring || reply.is_closed() {
                        let _ = reply.send(Err(unavailable("owned reservation is unavailable")));
                        return;
                    }
                    let Some(record) = records.find(&token) else {
                        let _ = reply.send(Err(unavailable("owned reservation is retired")));
                        return;
                    };
                    if record.request.is_some() || !matches!(record.phase, OwnedPhase::Reserved) {
                        let _ = reply.send(Err(unavailable("owned reservation is unavailable")));
                        return;
                    }
                    if !self.hello
                        || self.snapshot.lock().clone().restart_required
                        || record.attempt != self.attempt_id
                        || record.cleanup.is_some()
                    {
                        if let Some(mut retired) = records.slot(kind).take() {
                            if let Some(cleanup) = retired.cleanup.take() {
                                let _ = cleanup.send(Ok(()));
                            }
                        }
                        let _ = reply.send(Err(unavailable("owned reservation is unavailable")));
                        return;
                    }
                    record.phase = OwnedPhase::ClaimingBegin;
                    kind
                };
                drop(_claim);
                #[cfg(test)]
                let claimed_gate = { self.owned.lock().claimed_begin_gate.take() };
                #[cfg(test)]
                if let Some((entered, resume)) = claimed_gate {
                    let _ = entered.send(());
                    let _ = resume.recv();
                }
                #[cfg(any(windows, target_os = "macos"))]
                if self.owned_general_retired() {
                    self.retire_unused_owned(kind);
                    let _ = reply.send(Err(unavailable("General Rio has stopped")));
                    return;
                }
                if kind == OwnedEffectKind::Press && self.endpoint.is_v3() {
                    let mut reply = Some(reply);
                    let result = self.admit_v3_press(|worker| {
                        if let Some(record) = worker.owned.lock().find(&token) {
                            record.phase = OwnedPhase::Active;
                            record.operation = worker.operation.clone();
                            record.utterance = worker.input.pressed();
                        }
                        let _ = reply.take().unwrap().send(Ok(()));
                    });
                    if let Err(error) = result {
                        self.retire_unused_owned(kind);
                        let _ = reply.take().unwrap().send(Err(error));
                    }
                    return;
                }
                // A legacy no-op must never acquire ownership of a foreign effect.
                let occupied = match kind {
                    OwnedEffectKind::Start => {
                        self.operation.is_some() || self.pending.values().any(|p| p.kind == "start")
                    }
                    OwnedEffectKind::Press => {
                        self.input.pressed().is_some() || self.input.pending().is_some()
                    }
                };
                if occupied {
                    self.retire_unused_owned(kind);
                    let _ = reply.send(Err(unavailable("effect is already active")));
                    return;
                }
                let (send, mut receive) = oneshot::channel();
                match kind {
                    OwnedEffectKind::Start => self.command(Command::Start(send)),
                    OwnedEffectKind::Press => self.command(Command::Ptt(true, send)),
                }
                match receive.try_recv() {
                    Ok(result) => {
                        self.retire_unused_owned(kind);
                        let _ = reply.send(match result {
                            Ok(_) => Err(unavailable("owned effect was not admitted")),
                            Err(error) => Err(error),
                        });
                        return;
                    }
                    Err(oneshot::error::TryRecvError::Closed) => {
                        self.retire_unused_owned(kind);
                        let _ = reply.send(Err(unavailable("owned effect was not admitted")));
                        return;
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {}
                }
                let id = self.next_request;
                let mut records = self.owned.lock();
                if let Some(record) = records.find(&token) {
                    record.request = Some(id);
                    record.phase = OwnedPhase::Active;
                    record.operation = self.operation.clone();
                    record.utterance =
                        (kind == OwnedEffectKind::Press).then_some(self.next_utterance);
                    record.begin_wait = Some((reply, receive));
                }
            }
            Command::Stop => self.stopped.store(true, Ordering::Release),
            #[cfg(all(test, target_os = "macos"))]
            Command::HoldWorker(entered, resume) => {
                let _ = entered.send(());
                let _ = resume.recv();
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::InjectSamples(samples) => {
                if let Some(media) = &self.media {
                    media.test_capture_samples(&samples);
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::AwaitOutputDone(reply) => {
                if self.playback.active().is_some_and(|output| output.done) {
                    let _ = reply.send(());
                } else {
                    assert!(self.await_output_done.replace(reply).is_none());
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::AwaitPlayback(reply) => {
                if self.playback.active().is_none() && self.live_metrics.completed {
                    let _ = reply.send(());
                } else {
                    assert!(self.await_playback.replace(reply).is_none());
                }
            }
            #[cfg(all(test, target_os = "macos"))]
            Command::InspectMedia(reply) => {
                let _ = reply.send(json!({
                    "capturing": self.media.as_ref().is_some_and(DeviceMedia::is_capturing),
                    "desired_hold": self.input.holding(),
                    "end_fenced": self.end_fenced,
                    "end_in_flight": self.end_in_flight,
                    "output_active": self.playback.active().is_some(),
                    "output_samples": self.playback.active().map_or(0, |output| output.count),
                    "output_done": self.playback.active().is_some_and(|output| output.done),
                    "played_samples": self.playback.active().map_or(0, |output| output.played),
                    "live": {
                        "first_pcm_ms": self.live_metrics.first_pcm_ms,
                        "first_non_silent_sample": self.live_metrics.first_non_silent_sample,
                        "first_non_silent_played_ms": self.live_metrics.first_non_silent_played_ms,
                        "first_non_silent_handoff_ms": self.live_metrics.first_non_silent_handoff_ms,
                        "completed": self.live_metrics.completed,
                        "played": self.live_metrics.played,
                        "queued_while_held": self.live_metrics.queued_while_held,
                        "output_id": self.live_metrics.output_id,
                        "cursor_timeline": self.live_metrics.cursor_timeline,
                        "completed_pcm_base64": self.live_metrics.completed.then(|| STANDARD.encode(&self.live_metrics.pcm)),
                        "qualification": "handoff clock sampled in the output callback; played cursor observed at 50 ms polling"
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
            #[cfg(all(test, target_os = "macos"))]
            Command::AbortInputForTest => {
                let gate = { self.owned.lock().abort_gate.take() };
                if let Some((entered, resume)) = gate {
                    let _ = entered.send(());
                    let _ = resume.recv();
                }
                self.abort_input("held PTT expired");
            }
            Command::End(reply) => self.end_command(reply, false),
            Command::ScopedEnd(reply) => self.end_command(Some(reply), true),
            Command::ScopedRelease(reply) => {
                #[cfg(all(test, target_os = "macos"))]
                let gate = { self.owned.lock().scoped_release_gate.take() };
                #[cfg(all(test, target_os = "macos"))]
                if let Some((entered, resume)) = gate {
                    let _ = entered.send(());
                    let _ = resume.recv();
                    if self.owned.lock().scoped_release_fault {
                        if let Some(media) = &self.media {
                            media.test_fail_input();
                        }
                    }
                }
                self.input.hold(false);
                if self.input.pending().is_none() && self.input.pressed().is_some() {
                    self.release();
                }
                let _ = reply.send(Ok(self.snapshot.lock().clone()));
            }
            Command::Select(kind, name, reply) => {
                let selected = update_snapshot(&self.snapshot, |s| {
                    let list = if kind == "input" {
                        &s.available_inputs
                    } else {
                        &s.available_outputs
                    };
                    if self.operation.is_some()
                        || self.pending.values().any(|p| p.kind == "start")
                        || !list.iter().any(|n| n == &name)
                    {
                        return false;
                    }
                    if kind == "input" {
                        s.selected_input = Some(name);
                    } else {
                        s.selected_output = Some(name);
                    }
                    true
                });
                if !selected {
                    let _ = reply.send(Err(unavailable(
                        "end the operation or choose an available device",
                    )));
                    return;
                }
                self.disconnect("Reconnecting with selected devices");
                let _ = reply.send(Ok(self.snapshot.lock().clone()));
            }
            #[cfg(target_os = "ios")]
            Command::EnableAudio(attachment, reply) => {
                if !self.endpoint.is_v3()
                    || !self.hello
                    || !self.v3.status_seen
                    || self.end_in_flight
                    || self.stopped.load(Ordering::Acquire)
                    || self.foreground_retired()
                    || !self.snapshot.owns_attachment(&attachment)
                {
                    let _ = reply.send(Err(unavailable(
                        "Connect to protected Rio before enabling audio",
                    )));
                    return;
                }
                if !self.ready_sent && self.readiness_request.is_none() {
                    if self.media.is_none() {
                        self.prepare_media(Some(attachment));
                    } else {
                        self.advertise_media_ready();
                    }
                }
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
                    || (self.endpoint.is_v3() && !self.v3.status_seen)
                    || !self.ready_sent
                    || self.pending.values().any(|p| p.kind == "start")
                {
                    let _ = reply.send(Err(unavailable("Rio attachment or devices are not ready")));
                    return;
                }
                let prompts = match (&self.prompt_source, self.mode) {
                    (
                        Some(read),
                        Some(mode @ (ConversationMode::General | ConversationMode::Dcs)),
                    ) if self.endpoint.is_v3()
                        && (self.voice_handoff_negotiated || mode == ConversationMode::Dcs) =>
                    {
                        match read((!self.voice_handoff_negotiated).then_some(mode)) {
                            Ok(prompts) => prompts,
                            Err(_) => {
                                let _ = reply.send(Err(unavailable(
                                    "Cannot start: saved conversation prompts could not be loaded",
                                )));
                                return;
                            }
                        }
                    }
                    _ => None,
                };
                let mut prompts = prompts;
                let use_native_general = self.base_definition.general;
                if self.voice_handoff_negotiated {
                    if let Some(sets) = prompts.as_mut().and_then(Value::as_object_mut) {
                        sets.insert("general".into(), json!({}));
                    }
                } else if self.mode == Some(ConversationMode::General) {
                    prompts = None;
                }
                let fields = if self.voice_handoff_negotiated {
                    prompts.map_or_else(|| json!({}), |sets| json!({"prompt_sets": sets}))
                } else {
                    prompts.map_or_else(|| json!({}), |prompts| json!({"prompts": prompts}))
                };
                self.end_fenced = false;
                self.end_completed = false;
                if use_native_general && !self.base_definition.is_author() {
                    self.prepare_general_start(fields, None, reply);
                } else {
                    let _ = self.issue("start", fields, Some(reply));
                }
            }
            Command::RestoreGeneral(epoch, generation, reply) => {
                let expected = {
                    let snapshot = self.snapshot.lock();
                    snapshot.operation_generation == generation
                        && snapshot.general_definition_required == Some(true)
                };
                let Some(operation) = self.operation.clone().filter(|_| {
                    expected
                        && self.base_definition.general
                        && self.ready_sent
                        && !self.end_fenced
                        && !self.end_in_flight
                        && self.snapshot.owns_authorized_attachment(&epoch)
                }) else {
                    let _ = reply.send(Err(unavailable("The Rio voice operation changed")));
                    return;
                };
                self.prepare_general_start(json!({}), Some(operation), reply);
            }
            Command::Ptt(pressed, reply) => {
                if self.endpoint.is_v3() {
                    let result = if pressed {
                        if self.owned.lock().press.is_some() {
                            Err(unavailable("PTT is owned by another control"))
                        } else {
                            self.press_v3()
                        }
                    } else {
                        let confirmed = self.release_v3();
                        self.retire_owned(OwnedEffectKind::Press, confirmed);
                        confirmed
                            .then_some(())
                            .ok_or_else(|| unavailable("capture release failed"))
                    };
                    let _ = reply.send(result.map(|()| self.snapshot.lock().clone()));
                    return;
                }
                if pressed
                    && self.owned.lock().press.as_ref().is_some_and(|record| {
                        record.cleanup.is_some()
                            || matches!(
                                record.phase,
                                OwnedPhase::Settling
                                    | OwnedPhase::Waiting(_)
                                    | OwnedPhase::Dispatching
                                    | OwnedPhase::Failed { .. }
                                    | OwnedPhase::Ending
                            )
                    })
                {
                    let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    return;
                }
                self.input.hold(pressed);
                if !pressed {
                    if let Some(record) = self.owned.lock().press.as_mut() {
                        if record.request.is_some() && matches!(record.phase, OwnedPhase::Active) {
                            record.phase = OwnedPhase::Settling;
                        }
                    }
                    if self.input.pending().is_none() && self.input.pressed().is_some() {
                        self.release();
                    }
                    let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    return;
                }
                if self.input.pressed().is_some() || self.input.pending().is_some() {
                    let _ = reply.send(Ok(self.snapshot.lock().clone()));
                    return;
                }
                if self.input.utterance().is_some()
                    || !self.ready_sent
                    || self.pending.values().any(|pending| {
                        pending.kind == "ptt_release" || pending.kind == "input_abort"
                    })
                {
                    let _ = reply.send(Err(unavailable(
                        "input is still settling or devices are unavailable",
                    )));
                    self.input.hold(false);
                    return;
                }
                let Some(operation) = self.operation.clone() else {
                    self.input.hold(false);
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
                match self.issue("ptt_press", json!({"operation_id":operation,"utterance_id":utterance,"interrupted_output_id":interrupted,"played_samples":played.unwrap_or_default()}), Some(reply)) {
                    Ok(id) => self.input.request(id), Err(_) => self.input.hold(false),
                }
            }
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn owned_general_retired(&self) -> bool {
        self.endpoint.is_owned_general()
            && self
                .socket
                .as_ref()
                .and_then(ClientStream::general_retirement)
                .is_none_or(|retirement| retirement.while_active(|| Ok(())).is_err())
    }
    fn retire_owned(&self, kind: OwnedEffectKind, confirmed: bool) {
        self.finish_owned(kind, confirmed, false);
    }

    fn finish_owned(&self, kind: OwnedEffectKind, confirmed: bool, deadline_expired: bool) {
        let physical_failure = self.media.as_ref().is_none_or(|media| !media.is_ready());
        let mut records = self.owned.lock();
        let slot = records.slot(kind);
        if let Some(mut record) = slot.take() {
            let released_ios_owner = cfg!(target_os = "ios") && self.media.is_none() && confirmed;
            let physically_failed = matches!(record.phase, OwnedPhase::Failed { physical: true })
                && !released_ios_owner;
            let confirmed = !physically_failed
                && (confirmed
                    || (record.request.is_none()
                        && !matches!(record.phase, OwnedPhase::Dispatching)));
            let result = || {
                if deadline_expired && record.request.is_some() {
                    Err(unavailable("owned cleanup deadline expired"))
                } else if confirmed {
                    Ok(())
                } else {
                    Err(unavailable("owned cleanup was not confirmed"))
                }
            };
            if let Some(reply) = record.cleanup.take() {
                let _ = reply.send(result());
            }
            if let Some((reply, _)) = record.begin_wait.take() {
                let _ = reply.send(Err(unavailable("owned begin was not confirmed")));
            }
            if !confirmed {
                record.phase = OwnedPhase::Failed {
                    physical: physically_failed || physical_failure,
                };
                *slot = Some(record);
            }
        }
    }
    fn retire_unused_owned(&self, kind: OwnedEffectKind) {
        let mut records = self.owned.lock();
        let slot = records.slot(kind);
        if slot
            .as_ref()
            .is_some_and(|record| matches!(record.phase, OwnedPhase::Failed { .. }))
        {
            return;
        }
        if let Some(mut record) = slot.take() {
            if let Some(reply) = record.cleanup.take() {
                let _ = reply.send(Ok(()));
            }
        }
    }
    fn retire_releasing(&self, confirmed: bool) {
        let releasing = self
            .owned
            .lock()
            .press
            .as_ref()
            .is_some_and(|record| matches!(record.phase, OwnedPhase::Settling));
        if releasing {
            self.retire_owned(OwnedEffectKind::Press, confirmed);
        }
    }
    fn can_end_operation(&self) -> bool {
        !self.shared_stream || self.shared_media_admitted
    }

    fn process_urgent_end(&mut self) {
        if self.urgent_end.swap(false, Ordering::AcqRel) && self.can_end_operation() {
            self.prepare_end();
            self.end_fenced = true;
            self.end_completed = false;
        }
    }

    fn end_command(&mut self, reply: Option<Reply>, scoped: bool) {
        if !self.can_end_operation() {
            if let Some(reply) = reply {
                let _ = reply.send(Err(unavailable(
                    "Only the media attachment can end the operation",
                )));
            }
            return;
        }
        let id = self
            .operation
            .clone()
            .or_else(|| self.v3.recover_end.clone());
        if self.endpoint.is_v3() && !self.end_in_flight && self.hello {
            self.v3.recover_end = id.clone();
        }
        let available = self.prepare_end();
        if !available {
            update_snapshot(&self.snapshot, |s| {
                s.recovery =
                    "Device media unavailable; explicitly Connect / Recover, then Start".into()
            });
        }
        self.end_fenced = true;
        self.end_completed = false;
        if scoped && !available {
            if self.hello && !self.end_in_flight {
                self.end_in_flight = self.issue("end", json!({"operation_id":id}), None).is_ok();
            }
            if let Some(reply) = reply {
                let _ = reply.send(Err(unavailable("owned cleanup was not confirmed")));
            }
            return;
        }
        if self.end_in_flight {
            if let Some(reply) = reply {
                let _ = reply.send(Ok(self.snapshot.lock().clone()));
            }
            return;
        }
        if self.hello {
            self.end_in_flight = self.issue("end", json!({"operation_id":id}), reply).is_ok();
        } else {
            self.disconnect("End closed the pending attachment");
            if let Some(reply) = reply {
                let _ = reply.send(Ok(self.snapshot.lock().clone()));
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
                + self
                    .retired_requests
                    .values()
                    .filter(|entry| !entry.peer_confirmed)
                    .count()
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
        let operation_id = matches!(
            kind,
            "outcomes" | "ptt_release" | "ptt_press" | "input_abort"
        )
        .then(|| fields["operation_id"].as_str().map(str::to_owned))
        .flatten();
        let utterance_id = matches!(kind, "ptt_release" | "ptt_press" | "input_abort")
            .then(|| {
                fields["utterance_id"]
                    .as_i64()
                    .and_then(|id| i32::try_from(id).ok())
            })
            .flatten();
        let mut value = fields;
        let wire_kind = if self.endpoint.is_v3() {
            match kind {
                "ptt_press" => "utterance_start",
                "ptt_release" => "utterance_end",
                _ => kind,
            }
        } else {
            kind
        };
        value["type"] = json!(wire_kind);
        value["request_id"] = json!(id);
        let deadline = Instant::now()
            + match kind {
                "hello" => Duration::from_secs(5),
                // Rio can route a shared Start to Training before the client sees
                // the selection. Cover 30s of retirement, 9s of setup and transit.
                "start"
                    if self.endpoint.is_v3()
                        && (self.mode == Some(ConversationMode::Training)
                            || self.shared_stream) =>
                {
                    Duration::from_secs(42)
                }
                "start" | "ptt_press" => Duration::from_secs(12),
                // Go can wait up to ten seconds for the provider commit.
                "ptt_release" if self.endpoint.is_v3() => Duration::from_secs(12),
                client_activity_transport::REQUEST
                    if matches!(
                        value["op"].as_str(),
                        Some("speak" | "model" | "model_audio" | "finalize")
                    ) =>
                {
                    Duration::from_secs(33)
                }
                "end" | client_activity_transport::REQUEST => Duration::from_secs(7),
                "feedback_submit" => Duration::from_secs(65),
                "feedback_read" | "feedback_list" | "feedback_status" => Duration::from_secs(10),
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
                confirmation_reply: None,
                restart: None,
                requested_ready,
                empty_release,
                sent: false,
                operation_id,
                utterance_id,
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
        self.try_queue(&value, media).map_err(|_| ())
    }

    fn try_queue(&mut self, value: &Value, media: bool) -> Result<(), QueueError> {
        let end = value["type"] == "end";
        let device_reply = matches!(
            value["type"].as_str(),
            Some("capability_result" | "saved_catalog_refresh_reply")
        );
        let request_id = value["request_id"]
            .as_i64()
            .and_then(|id| id.try_into().ok());
        let request_id = if value["type"] == "saved_catalog_refresh_reply" {
            None
        } else {
            request_id
        };
        let media_utterance = media
            .then(|| {
                value["utterance_id"]
                    .as_i64()
                    .and_then(|id| id.try_into().ok())
            })
            .flatten();
        let bytes = native_client::encode_stream(
            Direction::Client,
            value,
            self.endpoint.is_v3(),
            self.shared_stream,
        )
        .map_err(|_| QueueError::Encoding)?;
        let length = bytes.len();
        if self.media_bytes + self.control_bytes + length > TOTAL_LIMIT
            || (media && self.media_bytes + length > MEDIA_LIMIT)
            || (!media && self.control_bytes + length > CONTROL_LIMIT - if end { 0 } else { 256 })
        {
            return Err(QueueError::Full);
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
            device_reply,
            request_id,
            media_utterance,
        });
        Ok(())
    }
    fn write(&mut self) {
        loop {
            if self.stopped.load(Ordering::Acquire)
                || (self.endpoint.is_v3() && self.owned.lock().retiring)
            {
                break;
            }
            self.process_owned_cleanup();
            if self.activity_exchange.as_ref().is_some_and(|exchange| {
                self.writer
                    .front()
                    .is_some_and(|line| line.request_id == Some(exchange.id))
                    && !self.snapshot.owns_authorized_attachment(&exchange.epoch)
            }) {
                self.disconnect("Rio connection changed before the activity request was sent");
                break;
            }
            if self
                .writer
                .front()
                .and_then(|line| line.request_id)
                .and_then(|id| self.pending.get(&id))
                .and_then(|pending| pending.restart.as_ref())
                .is_some_and(|(epoch, _)| !self.snapshot.owns_authorized_attachment(epoch))
            {
                self.disconnect("Rio connection changed before the restart was sent");
                break;
            }
            let (Some(socket), Some(line)) = (self.socket.as_mut(), self.writer.front_mut()) else {
                break;
            };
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
                            let message = if self.shared_stream {
                                "Rio sent an invalid shared conversation frame"
                            } else {
                                "Rio sent an incompatible native client frame. Update both Rio and the client"
                            };
                            self.disconnect(message);
                            return;
                        }
                        self.last_received = Instant::now();
                        for value in values {
                            #[cfg(any(windows, target_os = "macos"))]
                            if self.owned_general_retired() {
                                self.disconnect("General Rio has stopped");
                                return;
                            }
                            self.receive(value);
                            #[cfg(any(windows, target_os = "macos"))]
                            if self.owned_general_retired() {
                                self.disconnect("General Rio has stopped");
                                return;
                            }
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
    fn command_confirmation(
        &mut self,
        epoch: &str,
        operation: ConfirmationOperation,
        reply: OwnedReply<bool>,
    ) {
        let available = self.confirmation_available
            && self.shared_cursor.ready().is_some()
            && self.snapshot.owns_authorized_attachment(epoch);
        if matches!(operation, ConfirmationOperation::Availability) {
            let _ = reply.send(Ok(available));
            return;
        }
        if !available {
            let _ = reply.send(Err(unavailable(
                "This Rio attachment has no shared command confirmation setting",
            )));
            return;
        }
        let (kind, fields, expected) = match operation {
            ConfirmationOperation::Get => (CONFIRMATION_GET, json!({}), None),
            ConfirmationOperation::Set { value } => {
                (CONFIRMATION_SET, json!({"value": value}), Some(value))
            }
            ConfirmationOperation::Availability => unreachable!(),
        };
        if let Ok(id) = self.issue(kind, fields, None) {
            if let Some(pending) = self.pending.get_mut(&id) {
                pending.confirmation_reply = Some((reply, expected));
                return;
            }
        }
        let _ = reply.send(Err(unavailable("Could not send the Rio setting request")));
    }

    fn confirmation_reply(&mut self, value: Value) {
        let id = value["request_id"].as_f64().unwrap_or_default() as i32;
        if !self.confirmation_available
            || !self
                .pending
                .get(&id)
                .is_some_and(|pending| pending.confirmation_reply.is_some())
        {
            self.disconnect("Rio sent an unnegotiated or unmatched command confirmation reply");
            return;
        }
        let Some((reply, expected)) = self
            .pending
            .remove(&id)
            .and_then(|pending| pending.confirmation_reply)
        else {
            return;
        };
        let result = if value["result"] == "ok" {
            value["value"]
                .as_bool()
                .filter(|current| expected.is_none_or(|request| request == *current))
                .ok_or_else(|| {
                    unavailable("Rio returned an inconsistent command confirmation value")
                })
        } else {
            Err(unavailable(
                "Rio could not confirm the setting. Read the current value before writing again.",
            ))
        };
        let _ = reply.send(result);
    }

    fn restart_conversation(&mut self, epoch: String, conversation: String, reply: Reply) {
        if !self
            .shared_cursor
            .ready()
            .is_some_and(|(id, _)| id == conversation)
            || !self.snapshot.owns_authorized_attachment(&epoch)
            || self
                .pending
                .values()
                .any(|pending| pending.restart.is_some())
            || reply.is_closed()
        {
            let _ = reply.send(Err(unavailable(
                "The displayed Rio conversation cannot be restarted",
            )));
            return;
        }
        if let Ok(id) = self.issue(
            "conversation_restart",
            json!({"conversation_id": conversation}),
            Some(reply),
        ) {
            self.pending.get_mut(&id).expect("issued request").restart =
                Some((epoch, conversation));
        }
    }

    fn select_voice(&mut self, epoch: String, conversation: String, reply: Reply) {
        self.select_voice_with_prepare(epoch, conversation, reply, |worker, _attachment_id| {
            worker.prepare_media(
                #[cfg(target_os = "ios")]
                Some(_attachment_id),
            );
        });
    }

    fn issue_client_activity(
        &mut self,
        epoch: &str,
        conversation: &str,
        operation: client_activity_transport::Operation,
        reply: OwnedReply<Value>,
    ) {
        if reply.is_closed() {
            return;
        }
        if !self.snapshot.owns_authorized_attachment(epoch)
            || !self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| id == conversation)
        {
            let _ = reply.send(Err(unavailable("The displayed Rio conversation changed")));
            return;
        }
        let operation = match operation {
            client_activity_transport::Operation::TrainingStart { expected_revision } => {
                if self.device_capabilities.activity_publication().is_none() {
                    let _ = reply.send(Err(unavailable(
                        "Rio has not confirmed this client's publication",
                    )));
                    return;
                }
                self.training.start(expected_revision, reply);
                return;
            }
            client_activity_transport::Operation::TrainingEnd { expected_revision } => {
                if expected_revision
                    .as_ref()
                    .is_some_and(|revision| !self.activities.owns_revision(revision))
                {
                    let _ = reply.send(Err(unavailable("The displayed Rio activity changed")));
                    return;
                }
                self.training.end(reply);
                return;
            }
            client_activity_transport::Operation::Install(module) => {
                let result =
                    if self.client_activity.install(module) && self.publish_device_capabilities() {
                        Ok(json!({"result": "installed"}))
                    } else {
                        Err(unavailable("Could not install the Rio activity module"))
                    };
                let _ = reply.send(result);
                return;
            }
            operation => operation,
        };
        let Some((op, request)) = self.client_activity.request(
            conversation,
            operation,
            self.device_capabilities
                .activity_publication()
                .map(|(_, id)| id),
        ) else {
            let _ = reply.send(Err(unavailable(
                "Rio activity prerequisites are unavailable",
            )));
            return;
        };
        if let Ok(id) = self.issue(client_activity_transport::REQUEST, request, None) {
            self.client_activity.expect(id, op, reply);
        } else {
            let _ = reply.send(Err(unavailable("Could not queue the Rio activity request")));
        }
    }

    fn issue_private_task(
        &mut self,
        epoch: String,
        conversation: &str,
        operation: client_private_task::Operation,
        reply: OwnedReply<client_private_task::TaskReply>,
    ) {
        if reply.is_closed() {
            return;
        }
        if !self.snapshot.owns_authorized_attachment(&epoch)
            || !self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| id == conversation)
        {
            let _ = reply.send(Err(unavailable("The Rio task owner changed")));
            return;
        }
        if !self.private_task.available {
            let _ = reply.send(Ok(client_private_task::TaskReply {
                sequence: operation.sequence(),
                status: client_private_task::Status::Unsupported,
                dispatch: None,
                text: None,
            }));
            return;
        }
        if self.private_task.pending.is_some() {
            let _ = reply.send(Err(unavailable("A Rio task request is awaiting its reply")));
            return;
        }
        match self.issue(
            client_private_task::REQUEST,
            operation.payload(conversation),
            None,
        ) {
            Ok(id) => {
                self.private_task.pending = Some(client_private_task::Pending {
                    id,
                    sequence: operation.sequence(),
                    epoch,
                    reply,
                })
            }
            Err(()) => {
                let _ = reply.send(Err(unavailable("Could not send the Rio task request")));
            }
        }
    }

    fn receive_private_task(&mut self, frame: Value) {
        let Some(pending) = self.private_task.pending.as_ref() else {
            return;
        };
        if frame["request_id"] != pending.id
            || frame["sequence"] != pending.sequence
            || !self.snapshot.owns_authorized_attachment(&pending.epoch)
            || !self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| frame["conversation_id"] == id)
        {
            return;
        }
        let pending = self
            .private_task
            .pending
            .take()
            .expect("matched task request");
        self.pending.remove(&pending.id);
        let result = serde_json::from_value(frame)
            .map_err(|_| unavailable("Rio returned an invalid task result"));
        let _ = pending.reply.send(result);
    }

    fn retire_private_task_request(&mut self, reason: &'static str) {
        let Some(pending) = self.private_task.pending.take() else {
            return;
        };
        self.remove_unsent_control(pending.id);
        let _ = pending.reply.send(Err(unavailable(reason)));
    }

    fn remove_unsent_control(&mut self, id: i32) {
        self.pending.remove(&id);
        self.writer.retain(|line| {
            if line.request_id == Some(id) && line.sent == 0 {
                self.control_bytes -= line.bytes.len();
                return false;
            }
            true
        });
    }

    fn owns_base_conversation(&self, epoch: &str, conversation: &str) -> bool {
        self.base_definition.available
            && self.snapshot.owns_authorized_attachment(epoch)
            && self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| id == conversation)
    }

    fn dispatch_general(&mut self) {
        if self.shared_cursor.ready().is_none() {
            return;
        }
        if let Some(mut channel) = self.general.take() {
            channel
                .dispatch(|kind, payload| self.issue(kind, payload, None).ok().map(|id| id as u32));
            if self.hello {
                self.general = Some(channel);
            }
        }
    }

    fn prepare_general_start(
        &mut self,
        fields: Value,
        restore_operation: Option<String>,
        reply: Reply,
    ) {
        let Some((conversation, _)) = self.shared_cursor.ready() else {
            let _ = reply.send(Err(unavailable("The Rio conversation is unavailable")));
            return;
        };
        if self.base_definition.pending.is_some() {
            let _ = reply.send(Err(unavailable("Rio base definition authoring is busy")));
            return;
        }
        let operation = client_base_definition::Operation::General { expected: None };
        let completion = client_base_definition::Completion::Start {
            fields,
            restore_operation,
            reply,
        };
        let conversation = conversation.to_owned();
        self.queue_base_definition(&conversation, operation, completion);
    }

    fn issue_base_definition(
        &mut self,
        epoch: &str,
        conversation: &str,
        operation: client_base_definition::Operation,
        reply: OwnedReply<Value>,
    ) {
        if reply.is_closed() {
            return;
        }
        if !self.owns_base_conversation(epoch, conversation)
            || self.base_definition.pending.is_some()
        {
            let _ = reply.send(Err(unavailable(
                "Rio base definition authoring is unavailable or busy",
            )));
            return;
        }
        self.queue_base_definition(
            conversation,
            operation,
            client_base_definition::Completion::Request(reply),
        );
    }

    fn queue_base_definition(
        &mut self,
        conversation: &str,
        operation: client_base_definition::Operation,
        completion: client_base_definition::Completion,
    ) {
        use client_base_definition::{Completion, Operation, Pending};
        let fail = |completion, reason| match completion {
            Completion::Request(reply) => {
                let _ = reply.send(Err(unavailable(reason)));
            }
            Completion::Start { reply, .. } => {
                let _ = reply.send(Err(unavailable(reason)));
            }
        };
        if matches!(operation, Operation::General { .. }) && !self.base_definition.general {
            fail(
                completion,
                "Rio does not support native General definitions",
            );
            return;
        }
        let (payload, request) = match operation.prepare(conversation) {
            Ok(prepared) => prepared,
            Err(reason) => {
                fail(completion, reason);
                return;
            }
        };
        match self.issue(client_base_definition::REQUEST, payload, None) {
            Ok(id) => {
                self.base_definition.pending = Some(Pending {
                    id,
                    completion,
                    request,
                })
            }
            Err(()) => fail(completion, "Could not send the Rio base definition request"),
        }
    }

    fn receive_base_definition(&mut self, frame: Value) {
        if !self.base_definition.available
            || !self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| frame["conversation_id"] == id)
        {
            return;
        }
        if frame["type"] == "base_definition_admission" {
            let _ = self.base_definition.observe(&frame);
        } else if self
            .base_definition
            .pending
            .as_ref()
            .is_some_and(|pending| frame["request_id"] == pending.id)
        {
            let pending = self
                .base_definition
                .pending
                .take()
                .expect("matched base request");
            self.pending.remove(&pending.id);
            self.base_definition.confirmed(pending.request, &frame);
            match pending.completion {
                client_base_definition::Completion::Request(reply) => {
                    let _ = reply.send(Ok(frame));
                }
                client_base_definition::Completion::Start {
                    fields,
                    restore_operation,
                    reply,
                } => {
                    let can_start = frame["result"] == "ok" && self.base_definition.is_author()
                        || frame["result"] == "conflict";
                    #[cfg(target_os = "ios")]
                    let can_start = can_start && !self.foreground_retired();
                    if can_start
                        && !reply.is_closed()
                        && !self.end_fenced
                        && self.ready_sent
                        && !self.urgent_end.load(Ordering::Acquire)
                        && !self.stopped.load(Ordering::Acquire)
                    {
                        if let Some(operation) = restore_operation {
                            if self.operation.as_deref() == Some(operation.as_str()) {
                                update_snapshot(&self.snapshot, |snapshot| {
                                    snapshot.general_definition_required = None;
                                    snapshot.recovery = "Voice operation ready".into();
                                });
                                let _ = reply.send(Ok(self.snapshot.lock().clone()));
                            } else {
                                let _ =
                                    reply.send(Err(unavailable("The Rio voice operation changed")));
                            }
                        } else {
                            self.start_after_general_registration(pending.id, fields, reply);
                        }
                    } else {
                        let _ = reply
                            .send(Err(unavailable("Could not use the Rio General definition")));
                    }
                }
            }
        }
    }

    fn start_after_general_registration(&mut self, registration: i32, fields: Value, reply: Reply) {
        // Cleanup and the transition from registration to voice Start share
        // the same claim as the initial owned effect.
        let owned = Arc::clone(&self.owned);
        let ingress = owned.lock().ingress.clone();
        let _claim = ingress.lock();
        let cancelled = owned.lock().start.as_ref().is_some_and(|record| {
            record.request == Some(registration)
                && (record.cleanup.is_some() || !matches!(record.phase, OwnedPhase::Active))
        });
        if cancelled {
            let _ = reply.send(Err(unavailable("Owned Start was cancelled")));
            return;
        }
        if let Ok(id) = self.issue("start", fields, Some(reply)) {
            if let Some(record) = owned
                .lock()
                .start
                .as_mut()
                .filter(|record| record.request == Some(registration))
            {
                record.request = Some(id);
            }
        }
    }

    fn receive_client_activity(&mut self, frame: Value) {
        let Some(id) = frame["request_id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
        else {
            return;
        };
        if self
            .pending
            .get(&id)
            .is_some_and(|p| p.kind == client_activity_transport::REQUEST)
        {
            self.pending.remove(&id);
            let conversation = self.shared_cursor.ready().map(|(id, _)| id);
            if self.training.owns(id) {
                if conversation.is_some() && frame["conversation_id"].as_str() == conversation {
                    self.training.reply(id, frame);
                }
            } else {
                self.client_activity.receive(id, frame, conversation);
            }
        }
    }

    fn pump_client_training(&mut self) {
        let Some((conversation, _)) = self.shared_cursor.ready() else {
            return;
        };
        let Some(id) = self.next_request.checked_add(1) else {
            return;
        };
        let publication = self
            .device_capabilities
            .activity_publication()
            .map(|(_, id)| id);
        if let Some(request) = self.training.next(conversation, publication, id) {
            if self
                .issue(client_activity_transport::REQUEST, request, None)
                .is_err()
                && self.training.send_failed(id)
            {
                self.disconnect("Could not queue a required Training activity request");
            }
        }
    }

    fn issue_activity(
        &mut self,
        operation: activity::Operation,
        reply: Option<OwnedReply<activity::Snapshot>>,
    ) {
        let id = self
            .next_request
            .checked_add(1)
            .and_then(|id| u32::try_from(id).ok());
        let list = matches!(operation, activity::Operation::List);
        let request = if self.activity_exchange.is_none() {
            id.and_then(|id| match operation {
                activity::Operation::List => self.activities.list(id),
                activity::Operation::Start {
                    activity,
                    activity_revision,
                    target,
                } if self.activities.owns_revision(&activity_revision) => self.activities.start(
                    id,
                    activity,
                    target.as_ref().map(activity::OwnedTarget::borrowed),
                ),
                activity::Operation::End {
                    activity,
                    activity_revision,
                } if self.activities.owns_revision(&activity_revision) => {
                    self.activities.end(id, activity)
                }
                _ => None,
            })
        } else {
            None
        };
        let Some(request) = request else {
            if let Some(reply) = reply {
                let _ = reply.send(Err(unavailable(
                    "Rio activity state is unavailable or still being confirmed",
                )));
            }
            return;
        };
        match self.issue("activity_request", request, None) {
            Ok(id) => {
                self.activity_exchange = Some(ActivityExchange {
                    id,
                    list,
                    expected: None,
                    epoch: self.snapshot.attachment_epoch(),
                    reply,
                })
            }
            Err(()) => {
                if let Some(reply) = reply {
                    let _ =
                        reply.send(Err(unavailable("Could not queue the Rio activity request")));
                }
            }
        }
    }

    fn take_activity(&mut self) -> Option<OwnedReply<activity::Snapshot>> {
        let exchange = self.activity_exchange.take()?;
        self.pending.remove(&exchange.id);
        exchange.reply
    }

    fn finish_activity(&mut self, result: Result<activity::Snapshot, DesktopCommandError>) {
        if let Some(reply) = self.take_activity() {
            let _ = reply.send(result);
        }
    }

    fn recover_activity(&mut self) {
        self.activities.require_list();
        update_snapshot(&self.snapshot, |snapshot| snapshot.shared_activity = None);
        if self.activity_exchange.is_none() {
            self.issue_activity(activity::Operation::List, None);
        }
    }

    fn receive_activity(&mut self, value: &Value) {
        if !self.activities.enabled() {
            self.disconnect("Rio sent an unnegotiated activity frame");
            return;
        }
        if !self
            .shared_cursor
            .ready()
            .is_some_and(|(id, _)| value["conversation_id"] == id)
        {
            return;
        }
        if value["type"] == "activity_state" {
            match self.activities.receive_state(value) {
                SnapshotEffect::ListRequired => {
                    self.recover_activity();
                    return;
                }
                SnapshotEffect::Applied => {
                    let activity = self.activities.snapshot();
                    update_snapshot(&self.snapshot, |snapshot| {
                        snapshot.shared_activity = activity.cloned()
                    });
                    self.training.observe_availability(
                        activity.and_then(|state| state.unavailable_client_activity.as_deref()),
                    );
                    if let Some(ended_request) =
                        activity.and_then(|state| self.training.observe_selection(state))
                    {
                        self.pending.remove(&ended_request);
                    }
                }
                SnapshotEffect::Ignored => {}
            }
        } else {
            let Some(exchange) = &mut self.activity_exchange else {
                return;
            };
            if value["request_id"] != exchange.id
                || !self.snapshot.owns_authorized_attachment(&exchange.epoch)
            {
                return;
            }
            if value["result"] != "ok" {
                let result = value["result"].as_str().unwrap_or("invalid");
                self.finish_activity(Err(unavailable(format!(
                    "Rio activity request returned {result}"
                ))));
                if result == "stale" {
                    self.recover_activity();
                }
                return;
            }
            exchange.expected = value["activity_revision"]
                .as_str()
                .and_then(|id| id.parse().ok())
                .zip(
                    value["state_revision"]
                        .as_str()
                        .and_then(|id| id.parse().ok()),
                );
            if exchange.list {
                self.activities.receive_list_reply(value);
                return;
            }
        }
        let Some(exchange) = &self.activity_exchange else {
            return;
        };
        if exchange.list && self.activities.awaiting_list() {
            return;
        }
        let Some((activity_revision, state_revision)) = exchange.expected else {
            return;
        };
        if let Some(snapshot) = self.activities.snapshot().filter(|snapshot| {
            snapshot.activity_revision >= activity_revision
                && snapshot.state_revision >= state_revision
        }) {
            self.finish_activity(Ok(snapshot.clone()));
        } else if !exchange.list && value["type"] == "activity_reply" {
            let reply = self.take_activity();
            self.activities.require_list();
            self.issue_activity(activity::Operation::List, reply);
        }
    }

    fn select_voice_with_prepare(
        &mut self,
        epoch: String,
        conversation: String,
        reply: Reply,
        prepare: impl FnOnce(&mut Self, String),
    ) {
        let target = self
            .shared_cursor
            .ready()
            .is_some_and(|(id, _)| id == conversation);
        let available = self
            .voice_state
            .filter(|state| state.role != VoiceRole::Owner);
        let attachment = self.snapshot.authorized_attachment_id(&epoch);
        if !target
            || available.is_none()
            || attachment.is_none()
            || self.voice_selection.is_some()
            || reply.is_closed()
        {
            let _ = reply.send(Err(unavailable(
                "Voice cannot be selected for this connection",
            )));
            return;
        }
        if self.media.as_ref().is_none_or(|media| !media.is_ready()) {
            prepare(self, attachment.expect("authorized attachment"));
        }
        if self.stopped.load(Ordering::Acquire) || !self.snapshot.owns_authorized_attachment(&epoch)
        {
            // Desktop disconnect must confirm physical cleanup on the retained owner.
            #[cfg(target_os = "ios")]
            {
                self.media = None;
            }
            let _ = reply.send(Err(unavailable(
                "Voice cannot be selected for this connection",
            )));
            return;
        }
        #[cfg(target_os = "ios")]
        if self.foreground_retired() {
            self.media = None;
            let _ = reply.send(Err(unavailable(
                "Voice cannot be selected for this connection",
            )));
            return;
        }
        if self.media.as_ref().is_none_or(|media| !media.is_ready()) {
            let _ = reply.send(Err(unavailable(
                "Prepare the local microphone and speakers first",
            )));
            return;
        }
        let revision = available.expect("available voice").revision;
        if let Ok(request) = self.issue(
            voice_handoff::SELECT,
            json!({"conversation_id": conversation, "voice_revision": revision.to_string()}),
            Some(reply),
        ) {
            self.voice_selection = Some((request, conversation, revision));
            #[cfg(all(test, windows))]
            if let Some(device) = crate::native_media::file_audio::device() {
                device.stage(json!({"stage": "selection_queued", "revision": revision}));
            }
        }
    }

    fn receive_voice_state(&mut self, frame: &Value) -> bool {
        let Some(next) = self
            .shared_cursor
            .ready()
            .and_then(|(id, _)| voice_handoff::role(frame, id, self.voice_state))
        else {
            return false;
        };
        let old = self.voice_state.replace(next);
        if old.is_some_and(|state| state.role == VoiceRole::Owner) && next.role != VoiceRole::Owner
        {
            self.ready_sent = false;
            self.shared_media_admitted = false;
            #[cfg(any(windows, target_os = "macos"))]
            self.local_end_inner();
            #[cfg(any(windows, target_os = "macos"))]
            let confirmed = self
                .media
                .as_ref()
                .is_none_or(DeviceMedia::cleanup_confirmed);
            #[cfg(target_os = "ios")]
            let confirmed = self.local_end_inner();
            self.retire_owned(OwnedEffectKind::Press, confirmed);
            self.retire_owned(OwnedEffectKind::Start, confirmed);
            if !confirmed {
                self.disconnect("Device cleanup failed after losing voice ownership; restart Kiki");
                return true;
            }
            // The next owner may recover the same shared operation. Its local
            // media must be freshly prepared, since End retired this policy.
            self.media = None;
        }
        update_snapshot(&self.snapshot, |snapshot| {
            snapshot.shared_voice_role = Some(next.role);
            if next.role != VoiceRole::Owner {
                snapshot.input_ready = false;
                snapshot.output_ready = false;
            }
        });
        #[cfg(all(test, windows))]
        if let Some(device) = crate::native_media::file_audio::device() {
            device.stage(
                json!({"stage": "role_applied", "role": next.role, "revision": next.revision}),
            );
        }
        if old.is_none()
            && next.role == VoiceRole::Owner
            && self.media.as_ref().is_some_and(DeviceMedia::is_ready)
        {
            self.advertise_media_ready();
        }
        true
    }

    fn voice_selection_reply(&mut self, frame: &Value) {
        let Some((request, conversation, revision)) = self.voice_selection.as_ref() else {
            return;
        };
        if frame["request_id"] != *request {
            return;
        }
        let (request, conversation, revision) = (*request, conversation.clone(), *revision);
        self.voice_selection = None;
        #[cfg(all(test, windows))]
        if let Some(device) = crate::native_media::file_audio::device() {
            device.stage(json!({"stage": "rio_decision", "result": frame["result"], "revision": frame["voice_revision"]}));
        }
        let confirmed = frame["result"] == "ok"
            && frame["conversation_id"] == conversation
            && self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| id == conversation)
            && self.voice_state.is_some_and(|state| {
                state.role == VoiceRole::Owner
                    && state.revision > revision
                    && frame["voice_revision"]
                        .as_str()
                        .and_then(|value| value.parse().ok())
                        == Some(state.revision)
            });
        if confirmed {
            self.end_fenced = false;
            self.end_completed = false;
            self.v3.recover_end = None;
            self.advertise_media_ready();
        }
        if let Some(reply) = self
            .pending
            .remove(&request)
            .and_then(|pending| pending.reply)
        {
            let result = if confirmed {
                Ok(self.snapshot.lock().clone())
            } else {
                Err(unavailable(voice_handoff::failure(frame)))
            };
            let _ = reply.send(result);
        }
    }

    fn restart_reply(&mut self, value: Value) {
        let Some(id) = value["request_id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
        else {
            return;
        };
        if !self
            .pending
            .get(&id)
            .is_some_and(|pending| pending.restart.is_some())
        {
            return;
        }
        let Some(Pending {
            reply: Some(reply),
            restart: Some((epoch, previous)),
            ..
        }) = self.pending.remove(&id)
        else {
            return;
        };
        let acknowledged = value["seq"]
            .as_str()
            .and_then(|seq| seq.parse::<u64>().ok());
        let ordered = self
            .shared_cursor
            .ready()
            .is_some_and(|(conversation, last)| {
                conversation != previous
                    && value["conversation_id"] == conversation
                    && acknowledged.is_some_and(|ack| ack <= last)
            });
        let result = if value["result"] == "ok"
            && ordered
            && self.snapshot.owns_authorized_attachment(&epoch)
        {
            Ok(self.snapshot.lock().clone())
        } else {
            Err(unavailable(
                "Rio did not confirm the restart of the displayed conversation",
            ))
        };
        let _ = reply.send(result);
    }

    fn receive_shared(&mut self, value: &Value) -> bool {
        if !self.shared_stream || !self.v3.status_seen {
            return false;
        }
        let Some(conversation) = value["conversation_id"].as_str() else {
            return false;
        };
        let Some(sequence) = value["seq"]
            .as_str()
            .and_then(|seq| seq.parse::<u64>().ok())
        else {
            return false;
        };
        let event = &value["event"];
        let Some(kind) = FrameKind::from_wire(
            value["type"].as_str().unwrap_or_default(),
            event["type"].as_str(),
        ) else {
            return false;
        };
        let Ok(accepted) = self.shared_cursor.accept(kind, conversation, sequence) else {
            return false;
        };
        self.activities.sync_conversation(&self.shared_cursor);
        match accepted {
            FrameKind::Snapshot => {
                self.clear_shared_display(None);
                self.project_shared_operation(&value["state"]);
                return true;
            }
            FrameKind::Ready => {
                self.finish_shared_attachment(conversation);
                return true;
            }
            FrameKind::Restart => {
                #[cfg(windows)]
                self.device_work.retire_program_authority();
                self.client_activity.reset_conversation();
                self.training.reset(false);
                if let Some(pending) = &self.base_definition.pending {
                    let request_id = pending.id;
                    self.writer.retain(|line| {
                        if line.request_id == Some(request_id) && line.sent == 0 {
                            self.control_bytes -= line.bytes.len();
                            return false;
                        }
                        true
                    });
                }
                self.base_definition.reset();
                #[cfg(any(windows, target_os = "macos"))]
                {
                    self.retire_feedback_text();
                }
                self.retire_private_task_request("The Rio conversation restarted");
                self.pending.retain(|_, request| {
                    !matches!(
                        request.kind,
                        client_activity_transport::REQUEST | client_base_definition::REQUEST
                    )
                });
                self.finish_activity(Err(unavailable("The Rio conversation restarted")));
                self.clear_shared_display(Some(conversation));
                self.project_shared_operation(&event["state"]);
                return true;
            }
            FrameKind::History | FrameKind::Live => {}
        }
        if accepted == FrameKind::Live && event["type"] == "state" {
            self.project_shared_operation(&event["state"]);
        } else if event["type"] == "transcript" {
            if event.get("speaker_role").is_some() && !self.training.has_model_audio() {
                return false;
            }
            let role = match event["speaker_role"]
                .as_str()
                .or_else(|| event["role"].as_str())
            {
                Some("tower") => TranscriptRole::Tower,
                Some("instructor") => TranscriptRole::Instructor,
                _ if event["speaker"] == "pilot" => TranscriptRole::Pilot,
                _ => TranscriptRole::Rio,
            };
            let text = event["text"].as_str().unwrap_or_default().to_owned();
            update_snapshot(&self.snapshot, |snapshot| {
                snapshot.transcript.push(TranscriptEntry {
                    id: format!("{conversation}:{sequence}"),
                    role,
                    text,
                });
                if snapshot.transcript.len() > 128 {
                    snapshot.transcript.remove(0);
                }
            });
        } else if event["type"] == "outcome" {
            #[cfg(any(windows, target_os = "macos"))]
            if accepted == FrameKind::Live {
                self.live_result(&event["record"]);
            }
            self.outcomes(std::slice::from_ref(&event["record"]));
        }
        true
    }

    fn finish_shared_attachment(&mut self, conversation: &str) {
        // Rio serializes retained history before later request replies.
        // Publish authority after recovery so the settings UI can query safely.
        let guidance = if self.prepare_media_on_attach {
            "Connected. Check devices, then Start."
        } else {
            "Connected. Select Enable audio."
        };
        update_snapshot(&self.snapshot, |snapshot| {
            snapshot.service_ready = true;
            snapshot.authorized = true;
            snapshot.shared_conversation_id = Some(conversation.to_owned());
            snapshot.recovery = guidance.into();
        });
        if self.device_capabilities.negotiated() {
            #[cfg(windows)]
            self.poll_catalogs();
            if !self.publish_device_capabilities() {
                return;
            }
        }
        if self.prepare_media_on_attach {
            self.prepare_media(
                #[cfg(target_os = "ios")]
                None,
            );
        }
    }

    fn refresh_device_clock(&mut self) {
        if !self.endpoint.observes_training()
            && self.device_capabilities.negotiated()
            && self.shared_cursor.ready().is_some()
        {
            let offset = (self.clock_source)().map(|s| s.offset().local_minus_utc());
            if self.clock_offset != Some(offset) {
                self.publish_catalog_with_offset(offset);
            }
        }
    }

    fn publish_device_capabilities(&mut self) -> bool {
        self.publish_catalog_with_offset(
            (self.clock_source)().map(|s| s.offset().local_minus_utc()),
        )
    }

    fn publish_catalog_with_offset(&mut self, offset: Option<i32>) -> bool {
        self.clock_offset = Some(offset);
        let publication = if self.endpoint.observes_training() {
            json!({"context": {}, "capabilities": []})
        } else {
            let mut publication = device_capabilities::clock_catalog(offset);
            self.client_activity.extend_catalog(&mut publication);
            #[cfg(windows)]
            self.device_work.extend_catalog(&mut publication);
            publication
        };
        self.device_capabilities.set_local_catalog(&publication);
        if !self.device_capabilities.needs_publication() {
            return true;
        }
        let Ok(id) = self.issue("capability_publish_v2", publication, None) else {
            self.disconnect("Could not publish the Rio device capabilities");
            return false;
        };
        self.device_capabilities.expect_publication(id as u32);
        true
    }

    #[cfg(windows)]
    fn poll_device_work(&mut self) {
        let conversation = self.shared_cursor.ready().map(|(id, _)| id);
        let program = self.device_work.poll_program(conversation);
        if !self.send_device_outcome(program) {
            return;
        }
        let conversation = self.shared_cursor.ready().map(|(id, _)| id);
        let shortcut = self
            .device_work
            .poll_shortcut(&self.device_capabilities, conversation);
        if self.send_device_outcome(shortcut) {
            self.poll_catalogs();
        }
    }

    #[cfg(windows)]
    fn send_device_outcome(&mut self, outcome: Option<client_device_work::Outcome>) -> bool {
        use client_device_work::Outcome;
        let Some(outcome) = outcome else { return true };
        let (reply, reason) = match outcome {
            Outcome::Program(reply) => (reply, "Could not send the saved program result"),
            Outcome::Shortcut(reply) => (reply, "Could not send the saved shortcut result"),
            Outcome::Refresh(reply) => (reply, "Could not send saved catalog refresh result"),
        };
        if self.queue(reply, false).is_err() {
            self.disconnect(reason);
            return false;
        }
        true
    }

    #[cfg(windows)]
    fn poll_catalogs(&mut self) {
        let Some((conversation, _)) = self.shared_cursor.ready() else {
            return;
        };
        if !self.device_capabilities.saved_programs() {
            return;
        }
        let progress = self
            .device_work
            .poll_catalogs(&mut self.device_capabilities, conversation);
        if progress.publish && !self.publish_device_capabilities() {
            return;
        }
        if self.send_device_outcome(progress.reply) {
            let failure = self.device_work.start_scan(&self.device_capabilities);
            self.send_device_outcome(failure);
        }
    }

    fn pump_activity_results(&mut self) {
        while let Some((id, frame)) = self.client_activity.next_result() {
            // Encoding is deterministic. Only capacity can recover on a later tick.
            if matches!(self.try_queue(&frame, false), Err(QueueError::Full)) {
                break;
            }
            self.client_activity.retire_result(id);
        }
    }

    fn receive_device_capability(&mut self, frame: &Value) {
        if !self.device_capabilities.negotiated() {
            self.disconnect("Rio sent an unnegotiated device capability frame");
            return;
        }
        if frame["type"] == "capability_invoke" && frame["activity_incarnation"].is_string() {
            let conversation = self.shared_cursor.ready().map(|(id, _)| id);
            let publication = self.device_capabilities.activity_publication();
            if let Some((id, reply)) = self
                .client_activity
                .invoke(frame, conversation, publication)
            {
                if matches!(self.try_queue(&reply, false), Err(QueueError::Full)) {
                    self.client_activity.defer_rejection(id, reply);
                }
            }
            return;
        }
        if frame["type"] == "capability_publish_reply"
            && self.device_capabilities.expects_publication_reply(frame)
        {
            if frame["result"] == "ok" {
                if let Some(publication) = frame["publication_id"].as_str() {
                    if self
                        .device_capabilities
                        .activity_publication()
                        .map(|(_, id)| id)
                        != Some(publication)
                    {
                        self.training.reset(false);
                    }
                    self.client_activity.acknowledge_publication(publication);
                }
            }
            if let Some(id) = frame["request_id"]
                .as_i64()
                .and_then(|id| i32::try_from(id).ok())
            {
                self.pending.remove(&id);
                self.retired_requests.remove(&id);
            }
        }
        let clock = (self.clock_source)();
        let offset = clock.as_ref().map(|s| s.offset().local_minus_utc());
        if self.shared_cursor.ready().is_some()
            && self.clock_offset != Some(offset)
            && !self.publish_catalog_with_offset(offset)
        {
            return;
        }
        let conversation = self.shared_cursor.ready().map(|(id, _)| id);
        #[cfg(windows)]
        if let Some(call) =
            conversation.and_then(|id| self.device_capabilities.claim_saved_program(frame, id))
        {
            let stopped = self.stopped.clone();
            let owned = self.owned.clone();
            let outcome = self.device_work.execute(call, move || {
                !owned.lock().retiring && !stopped.load(Ordering::Acquire)
            });
            self.send_device_outcome(outcome);
            return;
        }
        if let Some(result) = self.device_capabilities.receive(frame, conversation, || {
            clock.map(|s| s.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        }) {
            if self.queue(result, false).is_err() {
                self.disconnect("Could not send the Rio device capability result");
            }
        }
        if frame["type"] == "capability_publish_reply" {
            #[cfg(all(test, windows))]
            if let Some(device) = crate::native_media::file_audio::device() {
                device.events.published.notify_one();
            }
            if self.device_capabilities.needs_publication() && self.shared_cursor.ready().is_some()
            {
                self.publish_device_capabilities();
            }
            #[cfg(windows)]
            {
                let current = self.shared_cursor.ready().map(|(id, _)| id);
                let outcome = self
                    .device_work
                    .finish_refresh(&self.device_capabilities, current);
                self.send_device_outcome(outcome);
            }
        }
    }

    #[cfg(windows)]
    fn receive_catalog_refresh(&mut self, frame: &Value) {
        if !self.device_capabilities.saved_catalog_refresh() {
            self.disconnect("Rio sent an unnegotiated saved catalog refresh");
            return;
        }
        if let Some(request) = frame["request_id"]
            .as_i64()
            .and_then(|id| i32::try_from(id).ok())
        {
            let conversation = frame["conversation_id"].as_str().unwrap_or_default();
            let current = self.shared_cursor.ready().map(|(id, _)| id);
            if let Some(reply) = self
                .device_work
                .request_refresh(request, conversation, current)
            {
                self.send_device_outcome(Some(reply));
            } else {
                self.poll_catalogs();
            }
        }
    }

    fn project_shared_operation(&mut self, state: &Value) {
        let operation = state["operation_id"].as_str();
        self.shared_operation_active = operation.is_some();
        if self.operation.is_some() && self.operation.as_deref() != operation {
            let available = self.local_end();
            self.retire_owned(OwnedEffectKind::Press, available);
        }
        // Shared state drives the view. Media still requires the local
        // operation and the existing media admission path.
        let local_operation = self.operation.as_deref();
        update_snapshot(&self.snapshot, |snapshot| {
            snapshot.operation_active = operation.is_some();
            if operation.is_none() || operation != local_operation {
                snapshot.provider_ready = false;
                snapshot.general_definition_required = None;
            }
        });
    }

    fn clear_shared_display(&self, conversation: Option<&str>) {
        update_snapshot(&self.snapshot, |snapshot| {
            snapshot.transcript.clear();
            snapshot.observed_actions.clear();
            snapshot.shared_conversation_id = conversation.map(str::to_owned);
            snapshot.shared_activity = None;
        });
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
        self.process_owned_cleanup();
        self.process_urgent_end();
        let kind = value["type"].as_str().unwrap_or_default();
        if !self.hello && kind != "hello_reply" {
            self.disconnect(
                "Rio native client handshake is incompatible. Update both Rio and the client",
            );
            return;
        }
        match kind {
            "reply" | "hello_reply" => {
                let id = value["request_id"].as_f64().unwrap_or_default() as i32;
                let admitting = self
                    .pending
                    .get(&id)
                    .is_some_and(|pending| matches!(pending.kind, "start" | "ptt_press"));
                if admitting {
                    #[cfg(test)]
                    let gate = { self.owned.lock().reply_gate.take() };
                    #[cfg(test)]
                    if let Some((entered, resume)) = gate {
                        let _ = entered.send(());
                        let _ = resume.recv();
                    }
                    let ingress = self.owned.lock().ingress.clone();
                    let (cancelled, priority) = {
                        let _claim = ingress.lock();
                        let mut records = self.owned.lock();
                        let mut cancelled = false;
                        let mut priority = false;
                        for kind in [OwnedEffectKind::Start, OwnedEffectKind::Press] {
                            if let Some(record) = records.slot(kind).as_mut() {
                                priority |= record.cleanup.is_some();
                                if record.request == Some(id) {
                                    cancelled = record.cleanup.is_some()
                                        || !matches!(record.phase, OwnedPhase::Active);
                                    if !cancelled {
                                        record.phase = OwnedPhase::ClaimingReply;
                                    }
                                }
                            }
                        }
                        (cancelled, priority)
                    };
                    #[cfg(test)]
                    let claimed_gate = { self.owned.lock().claimed_reply_gate.take() };
                    #[cfg(test)]
                    if let Some((entered, resume)) = claimed_gate {
                        let _ = entered.send(());
                        let _ = resume.recv();
                    }
                    if priority {
                        self.process_owned_cleanup();
                    }
                    if cancelled {
                        if let Some(reply) = self
                            .pending
                            .get_mut(&id)
                            .and_then(|pending| pending.reply.take())
                        {
                            let _ = reply.send(Err(unavailable(
                                "owned effect was canceled before admission",
                            )));
                        }
                    }
                    self.reply(value);
                    if !cancelled {
                        let mut records = self.owned.lock();
                        for kind in [OwnedEffectKind::Start, OwnedEffectKind::Press] {
                            if let Some(record) = records.slot(kind).as_mut().filter(|r| {
                                r.request == Some(id)
                                    && matches!(r.phase, OwnedPhase::ClaimingReply)
                            }) {
                                record.phase = OwnedPhase::Active;
                            }
                        }
                    }
                } else {
                    self.reply(value);
                }
            }
            "heartbeat" => {}
            "command_confirmation_default_reply" => self.confirmation_reply(value),
            #[cfg(windows)]
            "saved_catalog_refresh" => self.receive_catalog_refresh(&value),
            #[cfg(not(windows))]
            "saved_catalog_refresh" => {
                self.disconnect("Rio sent an unnegotiated saved catalog refresh")
            }
            kind if DeviceCapabilities::is_frame(kind) => self.receive_device_capability(&value),
            "activity_state" | "activity_reply" => self.receive_activity(&value),
            "client_activity_reply" => self.receive_client_activity(value),
            general_settings::REPLY => {
                if let Some(id) = self.general.as_mut().and_then(|g| g.receive(&value)) {
                    self.pending.remove(&(id as i32));
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            kind if kind.starts_with("feedback_") => self.receive_feedback(value),
            client_private_task::REPLY => self.receive_private_task(value),
            "base_definition_reply" | "base_definition_admission" => {
                self.receive_base_definition(value)
            }
            "client_activity_fact" => {
                if self
                    .shared_cursor
                    .ready()
                    .is_some_and(|(id, _)| value["conversation_id"] == id)
                {
                    self.training.fact(&value);
                }
            }
            voice_handoff::STATE if self.voice_handoff_negotiated => {
                if !self.receive_voice_state(&value) {
                    self.disconnect("Rio sent an invalid voice role");
                }
            }
            voice_handoff::REPLY if self.voice_handoff_negotiated => {
                self.voice_selection_reply(&value)
            }
            voice_handoff::STATE | voice_handoff::REPLY => {
                self.disconnect("Rio sent an unnegotiated voice handoff frame");
            }
            "conversation_restart_reply" => self.restart_reply(value),
            "conversation_snapshot"
            | "conversation_history"
            | "conversation_ready"
            | "conversation_event" => {
                if !self.receive_shared(&value) {
                    self.disconnect("Rio sent an invalid shared conversation sequence");
                }
            }
            "status" => {
                if Self::wire_mode(&value) != self.mode {
                    self.disconnect(
                        "Rio changed conversation mode. Update both Rio and the client",
                    );
                    return;
                }
                let reason = value["reason"].as_str().unwrap_or("unknown");
                if self.endpoint.is_v3() && !self.update_v3_status(&value) {
                    return;
                }
                if self
                    .operation
                    .as_deref()
                    .is_some_and(|op| value["operation_id"].as_str() != Some(op))
                {
                    let available = self.local_end();
                    self.retire_owned(OwnedEffectKind::Press, available);
                    // Rio retired authority; connectivity cannot resume this operation.
                    update_snapshot(&self.snapshot, |s| {
                        s.core_ready = value["core"] == "ready";
                        if s.input_ready && s.output_ready {
                            s.recovery = activity_recovery_guidance(reason, s).unwrap_or_else(|| {
                                format!("Voice operation ended ({reason}). Explicitly Start a new operation when ready.")
                            });
                        }
                    });
                    return;
                }
                // Ordinary status/heartbeat updates must not hide a local media fault.
                update_snapshot(&self.snapshot, |s| {
                    s.core_ready = value["core"] == "ready";
                    s.provider_ready = !self.end_fenced && value["provider"] == "ready";
                    if s.input_ready && s.output_ready {
                        if let Some(guidance) = activity_recovery_guidance(reason, s) {
                            s.recovery = guidance;
                        }
                    }
                });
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
                    let id = update_snapshot(&self.snapshot, |s| {
                        let existing = self
                            .pending_transcript
                            .as_ref()
                            .filter(|(pending_role, _)| *pending_role == role)
                            .and_then(|(_, id)| {
                                s.transcript.iter().position(|entry| &entry.id == id)
                            });
                        let id = if let Some(index) = existing {
                            s.transcript[index].text = text;
                            s.transcript[index].id.clone()
                        } else {
                            let id = self.next_transcript.checked_add(1)?;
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
                        Some(id)
                    });
                    let Some(id) = id else {
                        self.disconnect("Transcript identity exhausted; restart Kiki");
                        return;
                    };
                    self.pending_transcript = if value["final"] == true {
                        None
                    } else {
                        Some((role, id))
                    };
                }
            }
            "outcome" => {
                #[cfg(any(windows, target_os = "macos"))]
                self.live_result(&value["record"]);
                self.outcomes(std::slice::from_ref(&value["record"]));
            }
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
                        update_snapshot(&self.snapshot, |snapshot| {
                            snapshot
                                .observed_actions
                                .push("Outcomes: not_retained".into());
                            while snapshot.observed_actions.len() > 128 {
                                snapshot.observed_actions.remove(0);
                            }
                        });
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
            kind if kind.starts_with("character_") && self.character.enabled => {
                self.character_frame(&value)
            }
            "output_audio" => self.output_audio(&value),
            "output_done" => self.output_done(&value),
            "output_abort" => {
                if value["operation_id"].as_str() == self.operation.as_deref()
                    && self
                        .playback
                        .active()
                        .is_some_and(|o| value["output_id"] == o.id)
                    && self.interrupt_output().is_err()
                {
                    self.disconnect("device output interruption failed");
                }
            }
            "input_aborted" => {
                if self.endpoint.is_v3() {
                    let utterance = value["utterance_id"].as_f64().unwrap_or_default() as i32;
                    if value["operation_id"].as_str() == self.operation.as_deref()
                        && self.input.utterance() == Some(utterance)
                    {
                        self.retire_v3_input("Rio retired input", false);
                    }
                    return;
                }
                let owned_abort = self
                    .owned
                    .lock()
                    .press
                    .as_ref()
                    .filter(|record| {
                        record.operation.as_deref() == value["operation_id"].as_str()
                            && record
                                .utterance
                                .is_some_and(|id| value["utterance_id"] == id)
                    })
                    .map(|record| record.abort_request.is_some());
                if value["operation_id"].as_str() == self.operation.as_deref()
                    && owned_abort.is_some()
                {
                    // Rio emits this event inside the local abort handler, before its reply.
                    // Local media was already fenced; keep the exact request and its deadline.
                    if owned_abort != Some(true) || value["reason"] != "INPUT_ABORTED" {
                        self.peer_aborted_input(value["utterance_id"].as_i64().unwrap() as i32);
                    }
                } else if value["operation_id"].as_str() == self.operation.as_deref()
                    && (self
                        .input
                        .pressed()
                        .is_some_and(|id| value["utterance_id"] == id)
                        || self
                            .input
                            .utterance()
                            .is_some_and(|id| value["utterance_id"] == id))
                {
                    self.abort_input("Rio retired input");
                } else if value["operation_id"].as_str() == self.operation.as_deref()
                    && self.input.pending().is_some()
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
                    if self.endpoint.is_v3()
                        && retired.kind == "start"
                        && self.end_in_flight
                        && self.v3.recover_end.is_none()
                        && value["type"] == "reply"
                        && value["result"] == "ok"
                    {
                        self.v3.recover_end = value["operation_id"].as_str().map(str::to_owned);
                    }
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
        if confirmation_request(pending.kind) {
            self.disconnect("Rio sent an unexpected command confirmation reply");
            return;
        }
        if pending.kind == "outcomes" {
            self.disconnect("unexpected outcome completion");
            return;
        }
        let scoped_admission = match pending.kind {
            "start" => self
                .owned
                .lock()
                .start
                .as_ref()
                .is_some_and(|r| r.request == Some(id)),
            "ptt_press" => self
                .owned
                .lock()
                .press
                .as_ref()
                .is_some_and(|r| r.request == Some(id)),
            _ => false,
        };
        let result = value["result"].as_str().unwrap_or_default();
        let shared_stale_end = self.shared_stream
            && pending.kind == "end"
            && result == "stale"
            && value["reason"] == "operation_stale";
        let operation = value["operation_id"].as_str().map(str::to_owned);
        if pending.kind == "media_ready" && self.readiness_request != Some(id) {
            return;
        }
        if pending.kind == "hello" {
            let version_matches = crate::native_client::protocol_version(self.endpoint.is_v3())
                .is_ok_and(|version| value["version"].as_f64() == Some(f64::from(version)));
            if self.shared_stream && value["reason"] == "unsupported_version" && result == "invalid"
            {
                let direction = crate::native_client::protocol_version(true)
                    .ok()
                    .zip(value["version"].as_f64());
                let message = match direction {
                    Some((local, peer)) if f64::from(local) > peer => {
                        "Rio voice version is older. Update Rio."
                    }
                    Some((local, peer)) if f64::from(local) < peer => {
                        "This app’s voice version is older. Update this app."
                    }
                    _ => "Rio reported an incompatible voice version.",
                };
                self.disconnect(message);
                return;
            }
            let mode = Self::wire_mode(&value);
            let mode_matches = if self.endpoint.is_owned_general() {
                mode == Some(ConversationMode::General)
            } else {
                mode.is_some()
            };
            if !version_matches || !mode_matches || result != "ok" {
                self.disconnect(
                    if value["reason"] == "protected_shared_required" {
                        "Rio requires a protected shared connection. Update both peers and select the paired profile."
                    } else if !version_matches || value["reason"] == "unsupported_version" {
                        "Rio native client version is incompatible. Update both Rio and the client"
                    } else {
                        "Rio denied native attachment"
                    },
                );
                return;
            }
            self.mode = mode;
            self.hello = true;
            self.device_capabilities
                .negotiate(self.shared_stream, &value);
            self.device_capabilities
                .negotiate_saved_commands(self.shared_stream, &value);
            self.voice_handoff_negotiated = voice_handoff::negotiated(self.shared_stream, &value);
            self.character.persistent = self.voice_handoff_negotiated
                && value["optional_features"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|f| f == character::PERSISTENT));
            self.character.enabled = self.character.persistent
                || self.voice_handoff_negotiated
                    && value["optional_features"]
                        .as_array()
                        .is_some_and(|list| list.iter().any(|f| f == character::FEATURE));
            self.activities = ActivityClient::from_hello(self.shared_stream, &value);
            self.client_activity.negotiate(self.shared_stream, &value);
            if self.shared_stream && !self.endpoint.observes_training() {
                if let Some(ClientStream::Protected(stream)) = &self.socket {
                    self.general =
                        general_settings::Channel::negotiated(stream.settings_identity(), &value);
                }
            }
            self.base_definition.available = self.shared_stream
                && !self.endpoint.observes_training()
                && value["optional_features"]
                    .as_array()
                    .is_some_and(|features| {
                        features
                            .iter()
                            .any(|id| id == client_base_definition::FEATURE)
                    });
            self.base_definition.general = self.base_definition.available
                && value["optional_features"]
                    .as_array()
                    .is_some_and(|features| {
                        features
                            .iter()
                            .any(|id| id == client_base_definition::GENERAL_FEATURE)
                    });
            if self.endpoint.is_owned_general() && !self.base_definition.general {
                self.disconnect(
                    "Owned Rio does not support client-owned General definitions. Update Rio.",
                );
                return;
            }
            #[cfg(any(windows, target_os = "macos"))]
            {
                self.feedback.available = self.feedback.host.is_some()
                    && value["optional_features"]
                        .as_array()
                        .is_some_and(|features| {
                            features.iter().any(|id| id == client_feedback::FEATURE)
                        });
            }
            self.private_task.available = self.shared_stream
                && !self.endpoint.observes_training()
                && value["optional_features"]
                    .as_array()
                    .is_some_and(|features| {
                        features.iter().any(|id| id == client_private_task::FEATURE)
                    });
            self.training.negotiate(self.shared_stream, &value);
            // A paired Integration observer can use Feedback even when Rio
            // has no activity model. Still require explicit observer admission.
            #[cfg(any(windows, target_os = "macos"))]
            let feedback_observer = self.feedback.available;
            #[cfg(target_os = "ios")]
            let feedback_observer = false;
            if self.endpoint.observes_training()
                && !value["optional_features"]
                    .as_array()
                    .is_some_and(|features| {
                        features
                            .iter()
                            .any(|feature| feature == client_training::OBSERVER_FEATURE)
                            && (feedback_observer
                                || features
                                    .iter()
                                    .any(|feature| feature == client_training::FEATURE))
                    })
            {
                self.stopped.store(true, Ordering::Release);
                #[cfg(any(windows, target_os = "macos"))]
                self.snapshot.mark_feedback_unsupported();
                self.disconnect("Rio does not support the Integration Training observer");
                return;
            }
            self.confirmation_available = self.shared_stream
                && value["optional_features"]
                    .as_array()
                    .is_some_and(|features| {
                        features
                            .iter()
                            .any(|id| id == native_client::CONFIRMATION_FEATURE)
                    });
            {
                update_snapshot(&self.snapshot, |s| {
                    s.conversation_mode = self.mode;
                    s.core_applicable = Some(mode == Some(ConversationMode::Dcs));
                    if self.prepare_media_on_attach && !self.shared_stream {
                        s.recovery = "Connected; check devices, then Start".into();
                        if !self.endpoint.is_owned_general() {
                            s.service_ready = true;
                            s.authorized = true;
                        }
                    }
                });
            }
            if self.prepare_media_on_attach && !self.shared_stream {
                self.prepare_media(
                    #[cfg(target_os = "ios")]
                    None,
                );
            }
        } else if pending.kind == "media_ready" {
            self.readiness_request = None;
            let accepted = result == "ok" && pending.requested_ready == Some(true);
            self.ready_sent = accepted && self.media.as_ref().is_some_and(DeviceMedia::is_ready);
            if result != "ok" || (accepted && !self.ready_sent) {
                self.discard_unadmitted_shared_media();
            }
            self.shared_media_admitted |= self.shared_stream && accepted;
            if result != "ok" {
                update_snapshot(&self.snapshot, |s| {
                    s.recovery = "Rio rejected media readiness".into()
                });
            } else if self.shared_stream && accepted && self.media.is_none() {
                // The device retired while its readiness reply was in flight.
                self.revoke_readiness();
            } else if self.ready_sent {
                self.ready_sent = self.publish_readiness(|snapshot| {
                    snapshot.input_ready = true;
                    snapshot.output_ready = true;
                    snapshot.recovery = if self.endpoint.is_v3() && snapshot.operation_active {
                        "Voice operation ready"
                    } else {
                        "Rio media ready; Start is available"
                    }
                    .into();
                });
            }
        } else if pending.kind == "start" && result == "ok" && !self.end_fenced {
            if let Some(op) = operation.clone() {
                if !self.begin_operation(op, false) {
                    self.disconnect("device owner cannot begin voice operation");
                    return;
                }
            } else {
                self.disconnect("Start lacked operation identity");
            }
        } else if pending.kind == "ptt_press" && self.endpoint.is_v3() {
            let admission = self.input.resolve_request(result == "ok");
            if result == "ok" && operation != self.operation {
                self.disconnect("Rio admission reply had the wrong operation");
                return;
            }
            // A rejected press leaves the same utterance number for another owner.
            #[cfg(any(windows, target_os = "macos"))]
            if self.feedback.available
                && result == "ok"
                && value["reason"] == "input_admitted"
                && pending.operation_id == operation
            {
                if let (Some(op), Some(id)) = (&operation, pending.utterance_id) {
                    self.feedback.started(op, id);
                }
            }
            if admission == client_input::Admission::Denied {
                self.retire_v3_input("Rio declined input", false);
                if self.base_definition.general
                    && self.operation.is_some()
                    && operation == self.operation
                    && value["reason"] == "definition_required"
                {
                    self.base_definition.clear_author();
                    update_snapshot(&self.snapshot, |snapshot| {
                        snapshot.general_definition_required = Some(true);
                        snapshot.recovery = "Select Restore General, then press PTT again".into();
                    });
                }
            } else if admission == client_input::Admission::AbortLateGrant {
                self.abort_v3_lease(pending.utterance_id);
            } else {
                self.pending_transcript = None;
                update_snapshot(&self.snapshot, |snapshot| {
                    snapshot.general_definition_required = None
                });
            }
        } else if pending.kind == "ptt_press" {
            self.input.settle_request();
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
                self.input.admit(utterance);
                if self.input.holding() {
                    let op = self.operation.clone().unwrap_or_default();
                    if self.begin_capture(&op, utterance) {
                        #[cfg(test)]
                        {
                            self.owned.lock().capture_admissions += 1;
                        }
                        #[cfg(all(test, target_os = "macos"))]
                        {
                            self.live_metrics = LiveMetrics::default();
                        }
                        self.input.begin_upload(utterance);
                        self.input.capturing(Instant::now());
                        update_snapshot(&self.snapshot, |s| s.ptt_pressed = true);
                        #[cfg(any(windows, target_os = "macos"))]
                        self.feedback(Fact::Started);
                    } else {
                        self.abort_input("microphone admission failed");
                    }
                } else {
                    self.release();
                }
            }
        } else if pending.kind == "ptt_release" {
            if self.endpoint.is_v3() {
                if result == "ok" && operation != pending.operation_id {
                    self.disconnect("Rio input completion had the wrong operation");
                    return;
                }
            } else {
                if pending.empty_release
                    && result == "invalid"
                    && operation.is_none()
                    && value["reason"] == "input_invalid"
                    && self.operation.is_some()
                    && !self.end_fenced
                {
                    self.retire_releasing(true);
                    return;
                }
                if pending.empty_release
                    || result != "ok"
                    || operation.as_deref() != self.operation.as_deref()
                {
                    self.retire_releasing(false);
                    self.disconnect("Rio rejected the input release");
                    return;
                }
                self.retire_releasing(true);
            }
        } else if pending.kind == "input_abort" {
            let matched = self
                .owned
                .lock()
                .press
                .as_ref()
                .is_some_and(|record| record.abort_request == Some(id));
            if matched {
                let confirmed = result == "ok"
                    && operation.as_deref() == self.operation.as_deref()
                    && self.media.as_ref().is_some_and(DeviceMedia::is_ready);
                self.retire_owned(OwnedEffectKind::Press, confirmed);
            }
        } else if pending.kind == "end" && result == "ok" {
            self.v3.recover_end = None;
            self.end_in_flight = false;
            self.end_completed = true;
            let retain_outcomes =
                !self.endpoint.is_v3() || self.mode == Some(ConversationMode::Dcs);
            if let Some(op) = self.ended_operation.clone().filter(|_| retain_outcomes) {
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
            self.v3.recover_end = None;
            self.end_in_flight = false;
            self.end_completed = false;
            if shared_stale_end {
                self.end_fenced = false;
            }
        }
        if pending.kind == "end" {
            // Rio has already retired the targeted operation on a stale End.
            // The owned cleanup still retains a local physical failure.
            let confirmed = result == "ok" || shared_stale_end;
            self.retire_owned(OwnedEffectKind::Start, confirmed);
            self.retire_owned(OwnedEffectKind::Press, confirmed);
        }
        if pending.kind == "start" || pending.kind == "ptt_press" {
            let kind = if pending.kind == "start" {
                OwnedEffectKind::Start
            } else {
                OwnedEffectKind::Press
            };
            let mut records = self.owned.lock();
            let slot = records.slot(kind);
            if let Some(record) = slot
                .as_mut()
                .filter(|record| result == "ok" && record.request == Some(id))
            {
                record.operation = self.operation.clone();
            }
        }
        if result != "ok" && pending.kind != "hello" {
            let reason = value["reason"].as_str().unwrap_or("unknown");
            update_snapshot(&self.snapshot, |s| {
                if reason != "definition_required" || s.general_definition_required != Some(true) {
                    s.recovery = activity_recovery_guidance(reason, s)
                        .unwrap_or_else(|| format!("Rio {result}: {reason}"));
                }
            });
        }
        if let Some(reply) = pending.reply {
            let response = if result == "ok" {
                let snapshot = self.snapshot.lock().clone();
                let admitted = match pending.kind {
                    "start" => snapshot.operation_active && self.operation == operation,
                    "ptt_press" => snapshot.ptt_pressed,
                    _ => true,
                };
                if scoped_admission && !admitted {
                    Err(unavailable("owned effect was not admitted"))
                } else {
                    Ok(snapshot)
                }
            } else {
                let reason = value["reason"].as_str().unwrap_or("unknown");
                Err(unavailable(
                    activity_recovery_guidance(reason, &self.snapshot.lock())
                        .unwrap_or_else(|| format!("Rio {result}: {reason}")),
                ))
            };
            let _ = reply.send(response);
        }
    }
    fn advertise_media_ready(&mut self) {
        if self.voice_handoff_negotiated
            && (!self
                .voice_state
                .is_some_and(|state| state.role == VoiceRole::Owner)
                || self.voice_selection.is_some())
        {
            return;
        }
        let _ = self.issue("media_ready", json!({"ready": true}), None);
    }

    fn prepare_media(&mut self, #[cfg(target_os = "ios")] attachment: Option<String>) {
        if self.endpoint.observes_training() {
            return;
        }
        #[cfg(target_os = "ios")]
        let authority: Option<crate::native_media::PreparationAuthority> =
            match (self.endpoint.is_v3(), self.foreground, attachment.clone()) {
                (true, Some(foreground), Some(attachment)) => {
                    let stopped = Arc::clone(&self.stopped);
                    let snapshot = Arc::clone(&self.snapshot);
                    Some(Box::new(move || {
                        !stopped.load(Ordering::Acquire)
                            && foreground.is_current()
                            && snapshot.owns_attachment(&attachment)
                    }))
                }
                (true, _, _) => return,
                (false, _, _) => None,
            };
        let (input, output) = {
            let s = self.snapshot.lock().clone();
            (s.selected_input, s.selected_output)
        };
        #[cfg(all(test, windows))]
        if self.endpoint.is_owned_general()
            && input.as_deref() == Some("owned test input")
            && output.as_deref() == Some("owned test output")
        {
            let mut media = DeviceMedia::test_ready();
            media.end();
            self.media = Some(media);
            self.advertise_media_ready();
            return;
        }
        #[cfg(all(test, any(target_os = "macos", windows)))]
        if input.as_deref() == Some("fixture mic") && output.as_deref() == Some("fixture speaker") {
            self.media = Some(DeviceMedia::test_idle());
            self.advertise_media_ready();
            return;
        }
        #[cfg(all(test, target_os = "macos"))]
        if input.as_deref() == Some("fixture mic") {
            if let Some(output) = output.as_deref() {
                match DeviceMedia::test_idle_with_output(output) {
                    Ok(media) => {
                        #[cfg(any(windows, target_os = "macos"))]
                        let retirement = self
                            .socket
                            .as_ref()
                            .and_then(ClientStream::general_retirement)
                            .cloned();
                        #[cfg(any(windows, target_os = "macos"))]
                        if let Some(retirement) = retirement {
                            let mut prepared = Some(media);
                            let mut old = None;
                            if retirement
                                .while_active(|| {
                                    old = self.media.replace(prepared.take().unwrap());
                                    Ok(())
                                })
                                .is_err()
                            {
                                drop(prepared);
                                return;
                            }
                            drop(old);
                            self.advertise_media_ready();
                            return;
                        }
                        self.media = Some(media);
                        self.advertise_media_ready();
                    }
                    Err(error) => update_snapshot(&self.snapshot, |s| {
                        s.recovery = format!("Device media unavailable: {error}")
                    }),
                }
                return;
            }
        }
        match (input, output) {
            (Some(input), Some(output)) => {
                let prepared = DeviceMedia::ready(
                    &input,
                    &output,
                    #[cfg(target_os = "ios")]
                    authority,
                );
                #[cfg(target_os = "ios")]
                if self.stopped.load(Ordering::Acquire)
                    || self.foreground_retired()
                    || attachment
                        .as_deref()
                        .is_some_and(|id| !self.snapshot.owns_attachment(id))
                {
                    return;
                }
                match prepared.and_then(|mut media| {
                    if let Some(operation) = self.operation.as_deref() {
                        media.new_operation(operation)?;
                    }
                    Ok(media)
                }) {
                    Ok(media) => {
                        self.media = Some(media);
                        self.advertise_media_ready();
                    }
                    Err(error) => {
                        update_snapshot(&self.snapshot, |s| {
                            s.recovery = if !self.prepare_media_on_attach {
                                format!("Device media unavailable: {error}. Allow Microphone in iOS Settings, return to Kiki with a usable audio route, then select Enable audio")
                            } else if cfg!(target_os = "ios") {
                                format!("Device media unavailable: {error}. Allow Microphone in iOS Settings, return foreground with a usable audio route, then explicitly Connect / Recover and Start")
                            } else {
                                format!("Device media unavailable: {error}")
                            }
                        });
                    }
                }
            }
            _ => update_snapshot(&self.snapshot, |s| {
                s.recovery = "Choose available input and output devices".into()
            }),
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
        if self.playback.is_retired(id)
            || (!self.endpoint.is_v3() && self.input.pending().is_some())
        {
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
        if self.playback.active().is_none() {
            #[cfg(any(windows, target_os = "macos"))]
            let retirement = self
                .socket
                .as_ref()
                .and_then(ClientStream::general_retirement)
                .cloned();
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
                    let operation = self.operation.as_deref().unwrap_or_default();
                    #[cfg(any(windows, target_os = "macos"))]
                    let prepared =
                        m.begin_output_guarded(operation, &id.to_string(), retirement.as_ref());
                    #[cfg(target_os = "ios")]
                    let prepared = m.begin_output(operation, &id.to_string());
                    prepared.is_err()
                })
            {
                self.output_fault("output admission failed");
                return;
            }
            self.playback.begin(id, Instant::now());
        }
        let v3 = self.endpoint.is_v3();
        if let Err(reason) = self.playback.accept(id, start, &pcm, v3) {
            self.output_fault(reason);
            return;
        }
        if !v3 && !self.feed_output(id, start, &pcm) {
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
        if v3 {
            self.pump_v3_playback();
        }
    }
    fn feed_output(&mut self, id: i32, start: u64, pcm: &[i16]) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        let retirement = self
            .socket
            .as_ref()
            .and_then(ClientStream::general_retirement)
            .cloned();
        if self.media.as_mut().is_none_or(|media| {
            let operation = self.operation.as_deref().unwrap_or_default();
            #[cfg(any(windows, target_os = "macos"))]
            let queued = media.queue_output_guarded(
                operation,
                &id.to_string(),
                start,
                pcm,
                retirement.as_ref(),
            );
            #[cfg(target_os = "ios")]
            let queued = media.queue_output(operation, &id.to_string(), start, pcm);
            queued.is_err()
        }) {
            self.output_fault("output sequence failed");
            return false;
        }
        self.playback.queued(pcm.len());
        true
    }
    fn pump_v3_playback(&mut self) {
        while let Some(delivery) = self.playback.next_delivery() {
            match delivery {
                client_output::Delivery::Audio(id, start, pcm) => {
                    if !self.feed_output(id, start, &pcm) {
                        break;
                    }
                }
                client_output::Delivery::Finish(id, count) => {
                    self.finish_output_input(id, count);
                    break;
                }
            }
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
        if self.playback.is_retired(id)
            || (!self.endpoint.is_v3() && self.input.pending().is_some())
        {
            return;
        }
        let Some(count) = value["final_samples"].as_u64() else {
            return;
        };
        if self.character.owns(id) {
            if self
                .playback
                .active()
                .is_some_and(|o| o.count == count && !o.done)
            {
                self.playback.finished_input()
            } else {
                self.leave_character()
            }
            return;
        }
        if self.endpoint.is_v3() {
            if !self.playback.buffer_end(id, count) {
                self.output_fault("output final count failed");
                return;
            }
            self.pump_v3_playback();
            return;
        }
        self.finish_output_input(id, count);
    }
    fn finish_output_input(&mut self, id: i32, count: u64) {
        if self
            .playback
            .active()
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
        self.playback.finished_input();
        #[cfg(all(test, target_os = "macos"))]
        if let Some(waiter) = self.await_output_done.take() {
            let _ = waiter.send(());
        }
    }
    fn poll_media(&mut self) {
        if self.character.expired() {
            self.leave_character();
        }
        if self.input.pressed().is_some()
            && self.media.as_ref().is_some_and(|media| !media.is_ready())
        {
            self.abort_input("capture device changed or failed");
            return;
        }
        if !self.endpoint.is_v3()
            && self
                .input
                .held_since()
                .is_some_and(|since| since.elapsed() >= Duration::from_secs(20))
        {
            self.abort_input("held PTT expired");
        }
        let Some(id) = self.playback.active().map(|o| o.id) else {
            return;
        };
        if self.character.owns(id) {
            return;
        }
        if self.last_progress.elapsed() < Duration::from_millis(50) {
            return;
        }
        self.last_progress = Instant::now();
        match self.media.as_mut().map(DeviceMedia::progress) {
            Some(Ok(progress)) => {
                let receipt = match self.playback.observe(id, progress, Instant::now()) {
                    Ok(Some(receipt)) => receipt,
                    Ok(None) => return,
                    Err(reason) => {
                        self.output_fault(reason);
                        return;
                    }
                };
                #[cfg(all(test, target_os = "macos"))]
                {
                    assert!(
                        self.live_metrics.cursor_timeline.len() < 2400,
                        "qualification cursor bound exceeded"
                    );
                    if let Some(released) = self.live_metrics.released {
                        self.live_metrics.cursor_timeline.push((
                            id,
                            progress.cursor,
                            released.elapsed().as_secs_f64() * 1000.0,
                        ));
                    }
                    self.live_metrics.played = progress.cursor;
                    self.live_metrics.completed = receipt.complete;
                    if self.live_metrics.first_non_silent_handoff_ms.is_none() {
                        self.live_metrics.first_non_silent_handoff_ms = self
                            .media
                            .as_ref()
                            .and_then(DeviceMedia::test_first_non_silent_handoff)
                            .zip(self.live_metrics.released)
                            .and_then(|(handoff, release)| handoff.checked_duration_since(release))
                            .map(|duration| duration.as_secs_f64() * 1000.0);
                    }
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
                if receipt.complete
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
                if receipt.report {
                    let state = if receipt.complete {
                        "complete"
                    } else {
                        "playing"
                    };
                    let value = json!({"type":"playback","operation_id":self.operation,"output_id":id,"played_samples":progress.cursor,"state":state});
                    if self.queue(value, false).is_err() {
                        self.disconnect("playback report capacity exhausted");
                        return;
                    }
                }
                if receipt.complete {
                    #[cfg(all(test, windows))]
                    if let Some(device) = crate::native_media::file_audio::device() {
                        device.stage(json!({"stage": "playback_complete_queued", "samples": progress.cursor}));
                    }
                    self.playback.retire();
                    #[cfg(all(test, target_os = "macos"))]
                    if let Some(waiter) = self.await_playback.take() {
                        let _ = waiter.send(());
                    }
                }
            }
            Some(Err(_)) => self.output_fault("device playback fault"),
            None => self.output_fault("device playback unavailable"),
        }
    }
    fn output_fault(&mut self, reason: &str) {
        if let Some(output) = self.playback.retire() {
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

            let value = if self.endpoint.is_v3() {
                json!({"type":"playback","operation_id":self.operation,"state":"aborted","interruption":{"kind":"position_unavailable","output_id":output.id}})
            } else {
                json!({"type":"playback","operation_id":self.operation,"output_id":output.id,"played_samples":cursor,"state":"aborted"})
            };
            if self.queue(value, false).is_err() {
                self.disconnect("cannot report aborted playback");
                return;
            }
        }
        update_snapshot(&self.snapshot, |s| s.recovery = reason.into());
        self.revoke_readiness();
    }
    fn interrupt_output(&mut self) -> Result<(Option<i32>, Option<u64>), ()> {
        let Some(output) = self.playback.retire() else {
            return Ok((None, None));
        };
        if self.character.owns(output.id) {
            self.character.finish(true);
            return Ok((
                Some(output.id),
                (output.played > 0).then_some(output.played),
            ));
        }
        let result = self.media.as_mut().ok_or(())?.interrupt(
            self.operation.as_deref().unwrap_or_default(),
            &output.id.to_string(),
        );
        let cursor = match result {
            Ok(cursor) => Some(cursor),
            #[cfg(windows)]
            Err(crate::error::NativeMediaError::Timing) if self.endpoint.is_v3() => None,
            Err(_) => return Err(()),
        };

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
        let Some(utterance) = self.input.release() else {
            return;
        };
        #[cfg(any(windows, target_os = "macos"))]
        self.feedback(Fact::Ended);
        update_snapshot(&self.snapshot, |s| s.ptt_pressed = false);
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
                self.input.finish_legacy(utterance, audio);
            }
            None => {
                self.input.admit(utterance);
                self.abort_input("capture failed");
            }
        }
    }
    fn publish_readiness(&self, update: impl FnOnce(&mut ClientSnapshot)) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        if self.endpoint.is_owned_general() {
            return self
                .socket
                .as_ref()
                .and_then(ClientStream::general_retirement)
                .is_some_and(|retirement| {
                    retirement
                        .while_active(|| {
                            update_snapshot(&self.snapshot, update);
                            Ok(())
                        })
                        .is_ok()
                });
        }
        update_snapshot(&self.snapshot, update);
        true
    }

    fn update_v3_status(&mut self, value: &Value) -> bool {
        let operation = value["operation_id"].as_str();
        let next = value["next_utterance_id"].as_f64().unwrap_or(1.0) as i32;
        if self.shared_stream {
            self.v3.status_seen = true;
            // Rio also sends the active operation to observers. Its accepted
            // media readiness reply authorizes the following status for recovery.
            if self.shared_media_admitted
                && !self.end_fenced
                && self.operation.is_none()
                && self.retry_end_for_operation(operation)
            {
                return false;
            }
            if self.ready_sent && !self.end_fenced && self.operation.is_none() {
                if let Some(operation) = operation {
                    if !self.begin_operation(operation.to_owned(), true) {
                        self.disconnect("device owner cannot recover shared voice operation");
                        return false;
                    }
                    self.next_utterance = next - 1;
                }
            } else if self.operation.as_deref() == operation {
                self.next_utterance = self.next_utterance.max(next - 1);
            }
            return true;
        }
        if !self.v3.status_seen {
            self.v3.status_seen = true;
            if let Some(op) = operation {
                if !self.begin_operation(op.to_owned(), true) {
                    self.disconnect("device owner cannot recover voice operation");
                    return false;
                }
                self.next_utterance = next - 1;
            }
            if (self.endpoint.is_owned_general() || !self.prepare_media_on_attach)
                && !self.publish_readiness(|s| {
                    s.service_ready = true;
                    s.authorized = true;
                    if !self.prepare_media_on_attach {
                        s.recovery = "Connected; select Enable audio".into();
                    }
                })
            {
                return false;
            }
            if self.retry_end_for_operation(operation) {
                return false;
            }
        } else if self.operation.as_deref() == operation {
            self.next_utterance = self.next_utterance.max(next - 1);
        }
        true
    }

    fn retry_end_for_operation(&mut self, operation: Option<&str>) -> bool {
        let target = self.v3.recover_end.take();
        if !target.as_deref().is_some_and(|id| Some(id) == operation) {
            return false;
        }
        self.v3.recover_end = target;
        self.end_command(None, false);
        self.v3.recover_end = None;
        true
    }

    fn begin_operation(&mut self, operation: String, recovering: bool) -> bool {
        let media_ready = if let Some(media) = &mut self.media {
            if media.new_operation(&operation).is_err() {
                return false;
            }
            true
        } else if recovering {
            false
        } else {
            return false;
        };
        #[cfg(any(windows, target_os = "macos"))]
        let retirement = self
            .socket
            .as_ref()
            .and_then(ClientStream::general_retirement)
            .cloned();
        let publish = || {
            self.operation = Some(operation);
            self.playback.new_operation();
            self.next_utterance = 0;
            self.input.set_capture_id(0);
            update_snapshot(&self.snapshot, |s| {
                let Some(generation) = s.operation_generation.checked_add(1) else {
                    return false;
                };
                s.operation_generation = generation;
                s.operation_active = true;
                s.provider_ready = true;
                s.general_definition_required = None;
                if media_ready {
                    s.recovery = "Voice operation ready".into();
                }
                true
            })
        };
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(retirement) = retirement {
            return retirement.while_active(|| Ok(publish())).unwrap_or(false);
        }
        publish()
    }

    fn press_v3(&mut self) -> Result<(), DesktopCommandError> {
        self.admit_v3_press(|_| {})
    }

    fn admit_v3_press(
        &mut self,
        on_admitted: impl FnOnce(&mut Self),
    ) -> Result<(), DesktopCommandError> {
        #[cfg(any(windows, target_os = "macos"))]
        if self.owned_general_retired() {
            return Err(unavailable("General Rio has stopped"));
        }
        let Some(operation) = self.operation.clone() else {
            return Err(unavailable("no admitted operation"));
        };
        if !self.input.can_press()
            || self.end_fenced
            || !self.ready_sent
            || self
                .pending
                .values()
                .any(|pending| pending.kind == "input_abort")
        {
            return Err(unavailable(
                "input is still settling or devices are unavailable",
            ));
        }
        let resuming = self.input.pending().is_some();
        let utterance = if resuming {
            self.next_utterance
        } else {
            self.next_utterance
                .checked_add(1)
                .ok_or_else(|| unavailable("utterance identifiers exhausted"))?
        };
        let capture_id = self
            .input
            .capture_id()
            .checked_add(1)
            .ok_or_else(|| unavailable("capture identifiers exhausted"))?;
        if !self.begin_capture(&operation, capture_id) {
            self.retire_v3_input("microphone admission failed", true);
            return Err(unavailable("microphone admission failed"));
        }
        #[cfg(all(test, any(windows, target_os = "macos")))]
        {
            let prepared = self.owned.lock().capture_prepared.take();
            if let Some(prepared) = prepared {
                prepared();
            }
        }
        if resuming {
            self.input.resume_upload();
        } else {
            self.issue_v3_press(&operation, utterance)?;
        }
        let publish = |worker: &mut Self| {
            worker.input.set_capture_id(capture_id);
            worker.input.admit(utterance);
            worker.input.capturing(Instant::now());
            update_snapshot(&worker.snapshot, |s| s.ptt_pressed = true);
            on_admitted(worker);
        };

        #[cfg(any(windows, target_os = "macos"))]
        if let Some(retirement) = self
            .socket
            .as_ref()
            .and_then(ClientStream::general_retirement)
            .cloned()
        {
            // CPAL startup may block. Publish and admit samples only after native
            // preparation, with the same fence that governs the certified socket.
            return match retirement.while_active(|| {
                self.media.as_ref().unwrap().activate_capture();
                publish(self);
                Ok(())
            }) {
                Ok(()) => {
                    // The launch read guard has dropped. Device setup may block.
                    self.feedback(Fact::Started);
                    Ok(())
                }
                Err(_) => {
                    self.disconnect("General Rio has stopped");
                    Err(unavailable("General Rio has stopped"))
                }
            };
        }
        publish(self);
        #[cfg(any(windows, target_os = "macos"))]
        self.feedback(Fact::Started);
        Ok(())
    }

    fn issue_v3_press(
        &mut self,
        operation: &str,
        utterance: i32,
    ) -> Result<(), DesktopCommandError> {
        let (interrupted, played) = self.interrupt_output().map_err(|()| {
            self.disconnect("device output interruption failed");
            unavailable("device output interruption failed")
        })?;
        let interruption = match (interrupted, played) {
            (Some(output_id), Some(played)) => {
                json!({"kind":"position_estimated","output_id":output_id,"played_samples":played})
            }
            (Some(output_id), None) => {
                json!({"kind":"position_unavailable","output_id":output_id})
            }
            (None, _) => json!({"kind":"none"}),
        };
        self.next_utterance = utterance;
        self.input.begin_upload(utterance);
        let id = self
            .issue(
                "ptt_press",
                json!({
                    "operation_id":operation,"utterance_id":utterance,"interruption":interruption
                }),
                None,
            )
            .map_err(|()| {
                self.disconnect("cannot queue utterance admission");
                unavailable("cannot queue utterance admission")
            })?;
        self.input.request(id);
        Ok(())
    }

    fn begin_capture(&mut self, operation: &str, id: i32) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        let defer_samples = self.endpoint.is_owned_general();
        #[cfg(any(windows, target_os = "macos"))]
        let launch_active = self
            .socket
            .as_ref()
            .and_then(ClientStream::general_retirement)
            .map(|r| r.active_signal());
        #[cfg(all(test, any(windows, target_os = "macos")))]
        let synthetic = self.owned.lock().capture_prepared.is_some();
        self.media.as_mut().is_some_and(|media| {
            #[cfg(all(test, any(windows, target_os = "macos")))]
            if synthetic {
                return media
                    .admit_test(operation, &id.to_string(), 24_000, 1)
                    .is_ok();
            }
            #[cfg(all(test, target_os = "macos"))]
            if self.snapshot.lock().selected_input.as_deref() == Some("fixture mic") {
                let rate = match std::env::var("KIKI_TEST_CAPTURE_RATE").as_deref() {
                    Ok("48000") => 48_000,
                    _ => 24_000,
                };
                return media
                    .admit_test(operation, &id.to_string(), rate, 1)
                    .is_ok();
            }
            media
                .admit(
                    operation,
                    &id.to_string(),
                    #[cfg(any(windows, target_os = "macos"))]
                    defer_samples,
                    #[cfg(any(windows, target_os = "macos"))]
                    launch_active,
                )
                .is_ok()
        })
    }

    fn drain_v3_input(&mut self) {
        let Some(operation) = self
            .operation
            .as_deref()
            .filter(|_| self.input.pressed().is_some())
        else {
            return;
        };
        match self
            .media
            .as_mut()
            .map(|media| media.drain_input(operation, &self.input.capture_id().to_string()))
        {
            Some(Ok(frames)) => {
                self.buffer_v3_input(frames);
            }
            _ => self.retire_v3_input("capture streaming failed", true),
        }
    }

    fn buffer_v3_input(&mut self, frames: Vec<Vec<i16>>) -> bool {
        if let Err(reason) = self.input.buffer(frames, true) {
            self.retire_v3_input(reason, true);
            return false;
        }
        true
    }

    fn release_v3(&mut self) -> bool {
        if self.input.release().is_none() {
            return true;
        }
        #[cfg(all(test, target_os = "macos"))]
        {
            self.live_metrics = LiveMetrics {
                released: Some(Instant::now()),
                ..LiveMetrics::default()
            };
        }
        #[cfg(any(windows, target_os = "macos"))]
        self.feedback(Fact::Ended);
        update_snapshot(&self.snapshot, |s| s.ptt_pressed = false);
        let audio =
            self.media
                .as_mut()
                .zip(self.operation.as_deref())
                .and_then(|(media, operation)| {
                    media
                        .release(operation, &self.input.capture_id().to_string())
                        .ok()
                });
        let Some(audio) = audio else {
            self.retire_v3_input("capture release failed", true);
            return false;
        };
        if self.buffer_v3_input(audio.frames) {
            self.input.finish_buffered();
        }
        true
    }

    fn retire_v3_input(&mut self, reason: &str, abort: bool) {
        let utterance = self.input.retire_pending();
        if let Some((media, operation)) = self.media.as_mut().zip(self.operation.as_deref()) {
            if media.is_capturing() {
                let _ = media.release(operation, &self.input.capture_id().to_string());
            }
        }
        let ready = self.media.as_ref().is_some_and(DeviceMedia::is_ready);
        self.retire_owned(OwnedEffectKind::Press, ready);
        update_snapshot(&self.snapshot, |s| {
            s.ptt_pressed = false;
            s.recovery = reason.into();
        });
        if let Some(utterance) = utterance {
            self.writer
                .retain(|line| line.media_utterance != Some(utterance) || line.sent != 0);
            self.media_bytes = self
                .writer
                .iter()
                .filter(|line| line.media)
                .map(|line| line.bytes.len() - line.sent)
                .sum();
            if self.input.pending().is_none() && abort {
                self.abort_v3_lease(Some(utterance));
            }
        }
        if !ready {
            self.revoke_readiness();
        }
    }

    fn abort_v3_lease(&mut self, utterance: Option<i32>) {
        if let (Some(utterance), Some(operation)) = (utterance, self.operation.clone()) {
            if self
                .issue(
                    "input_abort",
                    json!({"operation_id":operation,"utterance_id":utterance}),
                    None,
                )
                .is_err()
            {
                self.disconnect("cannot abort retired input");
            }
        }
    }
    fn pump_upload(&mut self) {
        if self.endpoint.is_v3() {
            self.drain_v3_input();
            if self.input.pending().is_some() {
                return;
            }
        } else {
            if let (Some(utterance), Some(operation)) =
                (self.input.pressed(), self.operation.clone())
            {
                match self
                    .media
                    .as_mut()
                    .map(|media| media.drain_input(&operation, &utterance.to_string()))
                {
                    Some(Ok(frames)) => {
                        if let Err(reason) = self.input.buffer(frames, false) {
                            self.abort_input(reason);
                            return;
                        }
                    }
                    _ => {
                        self.abort_input("capture streaming failed");
                        return;
                    }
                }
            }
        }
        for _ in 0..32 {
            self.process_owned_cleanup();
            if self.urgent_end.load(Ordering::Acquire) {
                return;
            }
            if !self.pump_one_upload() {
                return;
            }
        }
    }
    fn pump_one_upload(&mut self) -> bool {
        let Some(operation) = self.operation.as_deref() else {
            self.input.clear_upload();
            return false;
        };
        match self.input.next_delivery() {
            Ok(Some(client_input::Delivery::Audio {
                utterance,
                start,
                samples,
            })) => {
                let bytes: Vec<_> = samples
                    .iter()
                    .flat_map(|sample| sample.to_le_bytes())
                    .collect();
                let value = json!({"type":"input_audio","operation_id":operation,"utterance_id":utterance,"start_sample":start,"pcm_base64":STANDARD.encode(bytes)});
                if self.queue(value, true).is_err() {
                    return false;
                }
                #[cfg(all(test, target_os = "macos"))]
                if self.input.pressed().is_some() {
                    self.live_metrics.queued_while_held += 1;
                }
                self.input.audio_queued();
                true
            }
            Ok(Some(client_input::Delivery::Release { utterance, count })) => {
                let value = json!({"operation_id":operation,"utterance_id":utterance,"final_samples":count});
                if self.issue("ptt_release", value, None).is_ok() {
                    self.input.clear_upload();
                }
                false
            }
            Ok(None) => false,
            Err(reason) => {
                self.abort_input(reason);
                false
            }
        }
    }
    fn peer_aborted_input(&mut self, utterance: i32) {
        let exact = self.owned.lock().press.as_ref().is_some_and(|record| {
            record.operation.as_deref() == self.operation.as_deref()
                && record.utterance == Some(utterance)
        });
        self.pending_transcript = None;
        self.input.abort();
        self.input.hold(false);
        update_snapshot(&self.snapshot, |s| s.ptt_pressed = false);
        let completions: Vec<_> = self
            .pending
            .iter()
            .filter_map(|(id, pending)| {
                (matches!(pending.kind, "ptt_press" | "ptt_release" | "input_abort")
                    && pending.operation_id.as_deref() == self.operation.as_deref()
                    && pending.utterance_id == Some(utterance))
                .then_some(*id)
            })
            .collect();
        for id in completions {
            if self.input.pending() == Some(id) {
                self.input.settle_request();
            }
            if let Some(pending) = self.pending.remove(&id) {
                if pending.sent {
                    // Keep recent peer-confirmed IDs within the existing bounded map.
                    // Evicted replies retain the ordinary unmatched-reply behavior.
                    if self
                        .retired_requests
                        .values()
                        .filter(|entry| entry.peer_confirmed)
                        .count()
                        >= MAX_CONTROL
                    {
                        if let Some(oldest) = self
                            .retired_requests
                            .iter()
                            .filter_map(|(id, entry)| entry.peer_confirmed.then_some(*id))
                            .min()
                        {
                            self.retired_requests.remove(&oldest);
                        }
                    }
                    self.retired_requests.insert(
                        id,
                        RetiredRequest {
                            peer_confirmed: true,
                            kind: pending.kind,
                            deadline: pending.deadline,
                            operation_id: pending.operation_id,
                        },
                    );
                } else {
                    self.writer.retain(|line| line.request_id != Some(id));
                }
                if let Some(reply) = pending.reply {
                    let _ = reply.send(Err(unavailable("Rio retired input")));
                }
            }
        }
        self.control_bytes = self
            .writer
            .iter()
            .filter(|line| !line.media)
            .map(|line| line.bytes.len() - line.sent)
            .sum();
        let partial_media = self.writer.iter().any(|line| line.media && line.sent > 0);
        self.writer.retain(|line| !line.media || line.sent > 0);
        self.media_bytes = self
            .writer
            .iter()
            .filter(|line| line.media)
            .map(|line| line.bytes.len() - line.sent)
            .sum();
        let local_cleanup = match (self.media.as_mut(), self.operation.as_deref()) {
            (Some(media), Some(operation)) if media.is_capturing() => {
                media.release(operation, &utterance.to_string()).is_ok() && media.is_ready()
            }
            (Some(media), _) => media.is_ready(),
            _ => false,
        };
        if partial_media {
            self.disconnect("input retired during partial wire frame");
            return;
        }
        if exact {
            self.retire_owned(OwnedEffectKind::Press, local_cleanup);
        }
        if !local_cleanup {
            self.revoke_readiness();
        }
        update_snapshot(&self.snapshot, |s| s.recovery = "Rio retired input".into());
    }
    fn abort_input(&mut self, reason: &str) {
        if self.endpoint.is_v3() {
            self.retire_v3_input(reason, true);
            return;
        }
        let utterance = self.input.pressed().or_else(|| self.input.utterance());
        let owned = self.owned.lock().press.as_ref().is_some_and(|record| {
            record.operation.is_some()
                && record.operation.as_deref() == self.operation.as_deref()
                && utterance.is_some()
                && record.utterance == utterance
        });
        if owned {
            let mut records = self.owned.lock();
            if let Some(record) = records.press.as_mut() {
                if !matches!(record.phase, OwnedPhase::Failed { .. }) {
                    record.phase = OwnedPhase::Ending;
                }
            }
        }
        self.pending_transcript = None;
        self.input.abort();
        let partial_media = self.writer.iter().any(|line| line.media && line.sent > 0);
        self.writer.retain(|line| !line.media || line.sent > 0);
        self.media_bytes = self
            .writer
            .iter()
            .filter(|line| line.media)
            .map(|line| line.bytes.len() - line.sent)
            .sum();
        self.input.hold(false);
        update_snapshot(&self.snapshot, |s| s.ptt_pressed = false);
        if let Some(media) = self.media.as_mut() {
            media.end();
        }
        if partial_media {
            self.disconnect("input retired during partial wire frame");
            return;
        }
        let media_ready = self.media.as_ref().is_some_and(DeviceMedia::is_ready);
        if let (Some(operation), Some(utterance)) = (self.operation.clone(), utterance) {
            let result = self.issue(
                "input_abort",
                json!({"operation_id":operation,"utterance_id":utterance}),
                None,
            );
            if let Ok(id) = result {
                if let Some(record) = self.owned.lock().press.as_mut().filter(|record| {
                    record.operation.as_deref() == Some(operation.as_str())
                        && record.utterance == Some(utterance)
                }) {
                    record.abort_request = Some(id);
                }
                if owned && !media_ready {
                    self.retire_owned(OwnedEffectKind::Press, false);
                }
            } else if owned {
                self.retire_owned(OwnedEffectKind::Press, false);
            }
        } else if owned {
            self.retire_owned(OwnedEffectKind::Press, media_ready);
        }
        update_snapshot(&self.snapshot, |s| s.recovery = reason.into());
        self.revoke_readiness();
    }
    fn local_end(&mut self) -> bool {
        let available = self.local_end_inner();
        self.retire_owned(OwnedEffectKind::Start, available);
        let awaiting_abort_retirement = self.owned.lock().press.as_ref().is_some_and(|record| {
            record.abort_request.is_some() && matches!(record.phase, OwnedPhase::Ending)
        });
        if !awaiting_abort_retirement || !available {
            self.retire_owned(OwnedEffectKind::Press, available);
        }
        available
    }
    fn prepare_end(&mut self) -> bool {
        if self.endpoint.is_v3() && !self.end_in_flight && self.hello && self.operation.is_some() {
            self.v3.recover_end = self.operation.clone();
        }
        {
            let mut records = self.owned.lock();
            for kind in [OwnedEffectKind::Start, OwnedEffectKind::Press] {
                if let Some(record) = records.slot(kind).as_mut() {
                    if !matches!(record.phase, OwnedPhase::Failed { .. }) {
                        record.phase = OwnedPhase::Ending;
                    }
                }
            }
        }
        #[cfg(test)]
        let ending_gate = { self.owned.lock().ending_gate.take() };
        #[cfg(test)]
        if let Some((entered, resume)) = ending_gate {
            let _ = entered.send(());
            let _ = resume.recv();
        }
        let available = self.local_end_inner();
        if !available {
            self.retire_owned(OwnedEffectKind::Start, false);
            self.retire_owned(OwnedEffectKind::Press, false);
        }
        available
    }
    fn local_end_inner(&mut self) -> bool {
        self.character.reset();
        self.readiness_request = None;
        let mut cleanup_confirmed = true;
        if let Some(media) = self.media.as_mut() {
            media.end();
            let reusable = media.is_ready();
            let synchronously_stopped = cfg!(target_os = "ios");
            #[cfg(test)]
            let (reusable, synchronously_stopped) = if self.owned.lock().stopped_but_unavailable {
                (false, true)
            } else {
                (reusable, synchronously_stopped)
            };
            // Swift End has joined the native stop even when the old handle
            // remains unavailable. Readiness still controls new admission.
            cleanup_confirmed = synchronously_stopped || reusable;
            if !reusable {
                self.ready_sent = false;
                update_snapshot(&self.snapshot, |snapshot| {
                    snapshot.input_ready = false;
                    snapshot.output_ready = false;
                });
            }
        }
        self.pending_transcript = None;
        self.input.end();
        self.playback.retire();
        if let Some(op) = self.operation.take() {
            self.ended_operation = Some(op);
        }
        self.writer.retain(|line| {
            line.sent > 0
                || line.end
                || line.device_reply
                || line
                    .request_id
                    .and_then(|id| self.pending.get(&id))
                    .is_some_and(Pending::survives_operation_end)
        });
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
            if pending.kind == "end" || pending.survives_operation_end() {
                self.pending.insert(id, pending);
                continue;
            }
            if pending.sent {
                self.retired_requests.insert(
                    id,
                    RetiredRequest {
                        peer_confirmed: false,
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
        update_snapshot(&self.snapshot, |s| {
            s.operation_active = self.shared_operation_active;
            s.ptt_pressed = false;
            s.provider_ready = false;
            s.general_definition_required = None;
        });
        cleanup_confirmed
    }
    fn revoke_readiness(&mut self) {
        self.ready_sent = false;
        self.readiness_request = None;
        {
            update_snapshot(&self.snapshot, |s| {
                s.input_ready = false;
                s.output_ready = false;
            });
        }
        if self.hello {
            let _ = self.issue("media_ready", json!({"ready":false}), None);
        }
    }
    #[cfg(any(windows, target_os = "macos"))]
    fn feedback(&mut self, fact: Fact) {
        if !self.ready_sent
            || self.end_fenced
            || !self.can_end_operation()
            || (self.voice_handoff_negotiated
                && !self.voice_state.is_some_and(|s| s.role == VoiceRole::Owner))
        {
            return;
        }
        if let Some(media) = self.media.as_mut() {
            media.feedback(fact);
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn live_result(&mut self, record: &Value) {
        use kiki_core::contracts::ToolOutcome;
        if self.operation.is_none() || record["operation_id"].as_str() != self.operation.as_deref()
        {
            return;
        }
        // Shared records also describe queries, device actions and transport
        // refusals. Only a Core mutation can carry a live action cue. Direct
        // calls retain the requested intent instead of the published tool ID.
        let Some(intent) = record["intent_id"].as_str() else {
            return;
        };
        let published = matches!(
            intent,
            "execute_comm"
                | "execute_checklist"
                | "execute_jester"
                | "start_mission_timer"
                | "cancel_mission_timer"
        );
        let direct = intent.starts_with("CHK.")
            || intent.starts_with("COMMS.")
            || intent.starts_with("JESTER.");
        if !published && !direct {
            return;
        }
        match record["reason"].as_str() {
            None
            | Some(
                "core_relay_rejected"
                | "invalid_arguments"
                | "tool_rejected"
                | "core_authority_unavailable"
                | "request_not_sent",
            ) => return,
            Some("context_changed") if direct => return,
            _ => {}
        }
        self.feedback(match record["result"].as_str() {
            Some("queued") => Fact::Action(ToolOutcome::Queued),
            Some("executed") if intent == "execute_checklist" || intent.starts_with("CHK.") => {
                Fact::ChecklistChanged
            }
            Some("executed") => Fact::Action(ToolOutcome::Executed),
            Some("rejected") => Fact::Action(ToolOutcome::Blocked),
            _ => return,
        });
    }

    fn outcomes(&mut self, records: &[Value]) {
        update_snapshot(&self.snapshot, |s| {
            for record in records {
                let op = record["operation_id"].as_str();
                if !self.shared_stream
                    && op != self.operation.as_deref()
                    && op != self.ended_operation.as_deref()
                {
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
        });
    }
    fn check_deadlines(&mut self) {
        if self.decoder.is_none() {
            return;
        }
        if self.last_received.elapsed() >= SILENCE {
            self.disconnect_after_deadline("Rio heartbeat timed out");
            return;
        }
        if !self.writer.is_empty() && self.last_write_progress.elapsed() >= SILENCE {
            self.disconnect_after_deadline("Rio writer blocked");
            return;
        }
        if self.end_writer_since.is_some_and(|since| {
            !self.writer.is_empty() && since.elapsed() >= Duration::from_millis(500)
        }) {
            self.disconnect_after_deadline("End could not clear the socket writer promptly");
            return;
        }
        if self.activity_exchange.as_ref().is_some_and(|exchange| {
            !exchange.list
                && self
                    .pending
                    .get(&exchange.id)
                    .is_some_and(|pending| pending.sent && pending.deadline <= Instant::now())
        }) {
            self.finish_activity(Err(unavailable("Rio did not confirm the activity request")));
            self.recover_activity();
        }
        // A lost settings reply must not retire a healthy voice attachment.
        if let Some(id) = self.pending.iter().find_map(|(&id, p)| {
            (matches!(p.kind, general_settings::GET | general_settings::PUT)
                && p.deadline <= Instant::now())
            .then_some(id)
        }) {
            self.remove_unsent_control(id);
            if let Some(channel) = &mut self.general {
                channel.expire(id as u32);
            }
        }
        if self.private_task.pending.as_ref().is_some_and(|exchange| {
            self.pending
                .get(&exchange.id)
                .is_some_and(|request| request.deadline <= Instant::now())
        }) {
            self.retire_private_task_request("Rio did not confirm the private task request");
        }
        if let Some(kind) = self
            .pending
            .values()
            .find(|p| p.deadline <= Instant::now())
            .map(|p| p.kind)
        {
            self.disconnect_after_deadline(&format!("Rio {kind} deadline expired"));
            return;
        }
        if self
            .retired_requests
            .values()
            .any(|retired| !retired.peer_confirmed && retired.deadline <= Instant::now())
        {
            self.disconnect_after_deadline("Rio retired completion deadline expired");
        }
    }
    fn disconnect(&mut self, reason: &str) {
        #[cfg(all(test, windows))]
        if let Some(device) = crate::native_media::file_audio::device() {
            device.stage(json!({"stage": "disconnected", "reason": reason}));
        }
        self.disconnect_inner(reason, false);
    }

    fn disconnect_after_deadline(&mut self, reason: &str) {
        self.disconnect_inner(reason, true);
    }

    fn disconnect_inner(&mut self, reason: &str, deadline_expired: bool) {
        #[cfg(target_os = "ios")]
        self.stopped.store(true, Ordering::Release);
        #[cfg(windows)]
        self.device_work.retire();
        // Revoke the public attachment projection before cleanup or socket loss.
        {
            let mut s = self.snapshot.lock();
            s.revoke_attachment();
            s.recovery = reason.into();
        }
        self.hello = false;
        self.general = None;
        self.shared_stream = false;
        self.shared_media_admitted = false;
        self.character = Default::default();
        self.voice_handoff_negotiated = false;
        self.voice_state = None;
        self.voice_selection = None;
        self.confirmation_available = false;
        self.device_capabilities = DeviceCapabilities::default();
        self.client_activity.disconnected();
        self.base_definition = client_base_definition::Client::default();
        #[cfg(any(windows, target_os = "macos"))]
        self.feedback.disconnect();
        self.private_task = client_private_task::Client::default();
        self.training.reset(true);
        self.clock_offset = None;
        self.activities = ActivityClient::default();
        self.finish_activity(Err(unavailable(reason)));
        self.shared_cursor = Cursor::default();
        self.shared_operation_active = false;
        self.mode = None;
        let cleanup_confirmed = self.local_end_inner();
        // A new General attachment constructs a fresh media owner. The old
        // devices may be unavailable once their streams are fully retired.
        #[cfg(any(windows, target_os = "macos"))]
        let cleanup_confirmed = if self.endpoint.is_owned_general() {
            self.media
                .as_ref()
                .is_none_or(DeviceMedia::cleanup_confirmed)
        } else {
            cleanup_confirmed
        };
        #[cfg(all(test, unix))]
        let retirement_gate = { self.owned.lock().retirement_gate.take() };
        #[cfg(all(test, unix))]
        if let Some((entered, resume)) = retirement_gate {
            let _ = entered.send(self.socket.is_some());
            let _ = resume.recv();
        }
        self.socket = None;
        if let Some(mut decoder) = self.decoder.take() {
            let _had_partial_line = decoder.buffered_bytes() != 0;
            let _ = decoder.finish();
        }
        // iOS End synchronously stops the Swift owner. A backgrounded or
        // interrupted owner stays unavailable even after that stop, so drop
        // the handle before confirming transport retirement. macOS retains
        // the existing quarantine when local cleanup cannot be established.
        if cleanup_confirmed {
            self.media = None;
        }
        self.finish_owned(OwnedEffectKind::Start, cleanup_confirmed, deadline_expired);
        self.finish_owned(OwnedEffectKind::Press, cleanup_confirmed, deadline_expired);
        self.ready_sent = false;
        self.readiness_request = None;
        self.end_in_flight = false;
        self.end_fenced = false;
        self.end_completed = false;
        self.retired_requests.clear();
        self.next_request = 0;
        self.next_utterance = 0;
        self.v3.status_seen = false;
        self.input.set_capture_id(0);
        self.writer.clear();
        self.end_writer_since = None;
        self.media_bytes = 0;
        self.control_bytes = 0;
        for (_, pending) in self.pending.drain() {
            if let Some(reply) = pending.reply {
                let _ = reply.send(Err(unavailable(reason)));
            }
            if let Some((reply, _)) = pending.confirmation_reply {
                let _ = reply.send(Err(unavailable(
                    "Rio did not confirm the setting. Read the current value before writing again.",
                )));
            }
        }
        update_snapshot(&self.snapshot, |s| s.recovery = reason.into());
        self.next_attach = Instant::now() + Duration::from_secs(1);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.retire_owned(OwnedEffectKind::Start, false);
        self.retire_owned(OwnedEffectKind::Press, false);
    }
}

fn activity_recovery_guidance(reason: &str, snapshot: &ClientSnapshot) -> Option<String> {
    if reason == "activity_playback_unavailable"
        && snapshot.shared_activity.as_ref().is_some_and(|activity| {
            activity.selection
                == Some(
                    kiki_desktop_contracts::activity::Selection::FlightTraining {
                        activity: kiki_desktop_contracts::activity::TrainingId::FlightTraining,
                    },
                )
                || activity.unavailable_client_activity.as_deref() == Some("flight_training")
        })
    {
        return recovery_guidance("training_voice_unavailable");
    }
    recovery_guidance(reason)
}

fn recovery_guidance(reason: &str) -> Option<String> {
    match reason {
        "definition_required" => Some("Register a base definition with Rio before starting conversation.".into()),
        "activity_owner_required" => Some(
            "Connect a Training-capable Frontend to a protected Rio profile and select Flight Training before voice Start.".into(),
        ),
        "configure_native_provider" | "provider_unavailable" | "PROVIDER_LOST" => Some(format!(
            "Rio provider unavailable ({reason}). Check the provider configuration, credentials/authentication and connection in Rio, then explicitly Start a new operation."
        )),
        "activity_unavailable" => Some(
            "Activity owner unavailable. Select an activity or restart the conversation to start General.".into(),
        ),
        "activity_playback_unavailable" => Some(
            "Activity playback unavailable. Check the activity's voice service, then explicitly Start a new operation.".into(),
        ),
        "training_voice_unavailable" => Some(
            "Training tower audio unavailable. On the Rio host, verify the Kokoro runtime, model and English voice resources. On Apple Silicon, check RIO_TRAINING_SWIFT_DIR or reinstall the Training runtime beside Rio. If the foreground Rio diagnostic reports a stalled synthesis, relaunch Rio. Then explicitly Start a new operation.".into(),
        ),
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

#[cfg(unix)]
fn inspect_endpoint(path: &Path) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err("Native client socket trust requires macOS".into())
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

#[cfg(all(test, windows))]
#[test]
fn owned_general_recovers_only_after_confirmed_playback_teardown() {
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    const OP: &str = "0123456789abcdef0123456789abcdef";
    for cleanup_fails in [false, true] {
        let (_tx, commands) = mpsc::sync_channel(1);
        let (_end, ends) = mpsc::sync_channel(1);
        let mut snapshot =
            crate::client::ClientState::transport_fixture(OWNED_GENERAL_LABEL.into()).snapshot();
        snapshot.service_ready = true;
        snapshot.input_ready = true;
        snapshot.output_ready = true;
        let mut worker = Worker::new(
            Endpoint::OwnedGeneral,
            Arc::new(SnapshotSource::new(snapshot)),
            commands,
            ends,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let mut media = DeviceMedia::test_ready();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media.test_signal_output_stream_fault();
        if cleanup_fails {
            media.test_fail_output_cleanup();
        }
        assert!(media.progress().is_err());
        worker.media = Some(media);
        worker.output_fault("device playback fault");
        assert!(worker.snapshot.lock().service_ready);
        assert!(!worker.snapshot.lock().output_ready);
        worker.disconnect("recover requested");
        assert_eq!(worker.media.is_some(), cleanup_fails);
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[tokio::test]
#[ignore = "requires a staged Frontend test executable and matching Go sidecar"]
async fn owned_general_discards_capture_when_launch_retires_during_begin() {
    use kiki_desktop_contracts::rio_voice::{RioPreferences, RioProvider};
    use kiki_runtime::supervisor::process::ProcessManager;

    let profile = std::path::PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
    assert!(profile.is_absolute() && profile.join("frontend-sidecar-fixture").is_file());
    for retire in [false, true] {
        let manager = Arc::new(ProcessManager::new(profile.clone(), Default::default()).unwrap());
        let handle = manager
            .start_general_rio(&RioPreferences {
                provider: RioProvider::OpenAi,
                openai_auth_path: Some(profile.join("missing-fixture-auth.json")),
            })
            .unwrap();
        let (stream, _, retirement) = manager
            .connect_foreground_rio(&handle)
            .await
            .unwrap()
            .into_parts();
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (_tx, commands) = mpsc::sync_channel(1);
        let (_end, ends) = mpsc::sync_channel(1);
        let snapshot =
            crate::client::ClientState::transport_fixture(OWNED_GENERAL_LABEL.into()).snapshot();
        let mut worker = Worker::new(
            Endpoint::OwnedGeneral,
            Arc::new(SnapshotSource::new(snapshot)),
            commands,
            ends,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.socket = Some(ClientStream::OwnedGeneral(
            stream.into_std().unwrap(),
            retirement,
        ));
        worker.hello = true;
        worker.operation = Some("0123456789abcdef0123456789abcdef".into());
        worker.media = Some(DeviceMedia::test_ready());
        worker.ready_sent = true;
        let (reply, mut reserved) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reply));
        let token = reserved.try_recv().unwrap().unwrap();
        let supervisor = manager.clone();
        worker.owned.lock().capture_prepared = Some(Box::new(move || {
            if retire {
                supervisor.stop_rio().unwrap();
            }
        }));
        let (reply, mut begun) = oneshot::channel();
        worker.command(Command::OwnedBegin(token, reply));
        let result = begun.try_recv().unwrap();
        if retire {
            assert_eq!(result.unwrap_err().message, "General Rio has stopped");
            assert!(!worker.snapshot.lock().ptt_pressed);
            assert!(worker
                .media
                .as_ref()
                .is_none_or(|media| !media.is_capturing()));
            assert!(worker.owned.lock().press.is_none());
            assert!(worker.writer.is_empty());
        } else {
            result.unwrap();
            assert!(worker.snapshot.lock().ptt_pressed);
            assert!(worker.media.as_ref().unwrap().is_capturing());
            assert!(!worker.writer.is_empty());
            worker.disconnect("Fixture closed Frontend");
            manager.stop_rio().unwrap();
        }
    }
}

#[cfg(all(test, windows))]
mod managed_windows_tests {
    use super::*;
    use crate::{
        bootstrap::ApplicationRole,
        client::{command_allowed, dispatch_owned_effect, NativeOwnedEffectRequest},
    };
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;

    const SHARED_CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
    const SHARED_OPERATION: &str = "fedcba9876543210fedcba9876543210";

    mod feedback_tests {
        include!("client_feedback_tests.rs");
    }

    fn shared_settings_fixture(operation: Option<&str>) -> Worker {
        let (_send, commands) = mpsc::sync_channel(1);
        let (_end, ends) = mpsc::sync_channel(1);
        let snapshot =
            crate::client::ClientState::transport_fixture("protected fixture".into()).snapshot();
        let mut worker = Worker::new(
            Endpoint::TcpV3("127.0.0.1:1".parse().unwrap()),
            Arc::new(SnapshotSource::new(snapshot)),
            commands,
            ends,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.prepare_media_on_attach = false;
        shared_hello(&mut worker, operation);
        worker
    }

    fn shared_hello(worker: &mut Worker, operation: Option<&str>) {
        worker.shared_stream = true;
        let id = worker
            .issue(
                "hello",
                json!({
                    "version": 3, "optional_features": [native_client::CONFIRMATION_FEATURE]
                }),
                None,
            )
            .unwrap();
        worker.receive(json!({
            "type": "hello_reply", "request_id": id, "version": 3, "mode": "general",
            "result": "ok", "reason": "version_accepted",
            "optional_features": [native_client::CONFIRMATION_FEATURE]
        }));
        worker.receive(shared_status(operation, "connected"));
    }

    fn shared_status(operation: Option<&str>, reason: &str) -> Value {
        let mut status = json!({
            "type": "status", "mode": "general", "operation_id": operation,
            "provider": if operation.is_some() { "ready" } else { "unavailable" },
            "core": "not_applicable", "reason": reason, "input_active": false, "output_active": false
        });
        if operation.is_some() {
            status["next_utterance_id"] = json!(7);
        }
        status
    }

    fn frames(worker: &Worker, kind: &str) -> Vec<Value> {
        worker
            .writer
            .iter()
            .filter_map(|line| {
                serde_json::from_slice::<Value>(&line.bytes)
                    .ok()
                    .filter(|frame| frame["type"] == kind)
            })
            .collect()
    }

    fn character_fixture() -> Worker {
        let mut w = shared_settings_fixture(Some(SHARED_OPERATION));
        finish_active_shared_recovery(&mut w);
        w.snapshot.lock().authorized = true;
        w.voice_handoff_negotiated = true;
        w.character.enabled = true;
        w.operation = Some(SHARED_OPERATION.into());
        w.receive(json!({"type":voice_handoff::STATE,"conversation_id":SHARED_CONVERSATION,"voice_revision":"2","role":"owner"}));
        w
    }

    #[test]
    fn character_persistent_cancel_and_drain_reuse_one_subscription() {
        let mut w = character_fixture();
        w.character.persistent = true;
        let _observation = crate::client_state::Observation::new(&w.snapshot);
        let epoch = w.snapshot.attachment_epoch();
        let request = |w: &mut Worker, v| w.character_request(&epoch, SHARED_CONVERSATION, v);
        let sid = SHARED_OPERATION;
        request(&mut w, json!({"op":"open","session":sid})).unwrap();
        w.receive(json!({"type":"character_ready","session_id":sid}));
        for id in 1..=3 {
            w.receive(json!({"type":"character_audio","session_id":sid,"operation_id":sid,"output_id":id,"start_sample":0,"samples":480}));
            w.receive(json!({"type":"character_playing","session_id":sid,"output_id":id}));
            let poll = json!({"op":"poll","session":sid,"output":id,"cursor":480});
            if id == 2 {
                assert_eq!(w.interrupt_output().unwrap().0, Some(id));
                let resume = json!({"op":"resume","session":sid,"output":id});
                assert!(request(&mut w, resume.clone()).is_err());
                w.receive(json!({"type":"character_drained","session_id":sid,"output_id":id,"final_samples":480}));
                w.receive(json!({"type":"character_cancelled","session_id":sid,"output_id":id}));
                assert_eq!(request(&mut w, poll).unwrap()["cancelled"], true);
                request(&mut w, resume.clone()).unwrap();
                assert!(request(&mut w, resume).is_err());
            } else {
                w.receive(json!({"type":"output_done","operation_id":sid,"output_id":id,"final_samples":480}));
                w.receive(json!({"type":"character_drained","session_id":sid,"output_id":id,"final_samples":480}));
                assert_eq!(request(&mut w, poll).unwrap()["ready"], true);
            }
        }
        assert_eq!(frames(&w, "character_subscribe").len(), 1);
        assert_eq!(frames(&w, "character_resumed").len(), 1);
        assert_eq!(frames(&w, "playback").len(), 2);
    }

    #[test]
    fn character_owner_reports_only_after_playout_and_drain() {
        let mut w = character_fixture();
        let _observation = crate::client_state::Observation::new(&w.snapshot);
        let epoch = w.snapshot.attachment_epoch();
        let request =
            |w: &mut Worker, v| w.character_request(&epoch, SHARED_CONVERSATION, v).unwrap();
        request(&mut w, json!({"op":"open","session":SHARED_OPERATION}));
        assert_eq!(frames(&w, "character_subscribe")[0]["voice_revision"], "2");
        w.receive(json!({"type":"character_ready","session_id":SHARED_OPERATION}));
        w.receive(json!({"type":"character_audio","session_id":SHARED_OPERATION,"operation_id":SHARED_OPERATION,"output_id":1,"start_sample":0,"samples":480}));
        w.receive(json!({"type":"output_done","operation_id":SHARED_OPERATION,"output_id":1,"final_samples":480}));
        let poll = json!({"op":"poll","session":SHARED_OPERATION,"output":1,"cursor":480});
        request(&mut w, poll.clone());
        assert!(frames(&w, "playback").is_empty());
        w.receive(json!({"type":"character_playing","session_id":SHARED_OPERATION,"output_id":1}));
        request(&mut w, poll.clone());
        assert_eq!(frames(&w, "playback")[0]["state"], "playing");
        w.receive(json!({"type":"character_drained","session_id":SHARED_OPERATION,"output_id":1,"final_samples":480}));
        assert_eq!(request(&mut w, poll)["renew"], true);
        assert_eq!(frames(&w, "playback")[1]["state"], "complete");
        assert!(w.playback.is_retired(1));
    }

    #[test]
    fn character_interruption_fences_stale_reports_and_audio() {
        let mut w = character_fixture();
        let _observation = crate::client_state::Observation::new(&w.snapshot);
        let epoch = w.snapshot.attachment_epoch();
        let request =
            |w: &mut Worker, v| w.character_request(&epoch, SHARED_CONVERSATION, v).unwrap();
        let old = SHARED_OPERATION;
        let new = SHARED_CONVERSATION;
        let open = json!({"op":"open","session":old});
        assert!(w
            .character_request("retired", SHARED_CONVERSATION, open.clone())
            .is_err());
        request(&mut w, open);
        w.receive(json!({"type":"character_ready","session_id":old}));
        let range = json!({"type":"character_audio","session_id":old,"operation_id":SHARED_OPERATION,"output_id":1,"start_sample":0,"samples":480});
        w.receive(range.clone());
        w.receive(json!({"type":"character_playing","session_id":old,"output_id":1}));
        request(
            &mut w,
            json!({"op":"poll","session":old,"output":1,"cursor":240}),
        );
        w.issue_v3_press(SHARED_OPERATION, 2).unwrap();
        let start = frames(&w, "utterance_start");
        assert_eq!(
            start[0]["interruption"],
            json!({"kind":"position_estimated","output_id":1,"played_samples":240})
        );
        request(&mut w, json!({"op":"open","session":new}));
        w.receive(range);
        w.receive(json!({"type":"character_closed","session_id":old}));
        w.receive(json!({"type":"output_done","operation_id":SHARED_OPERATION,"output_id":1,"final_samples":480}));
        assert!(w.playback.active().is_none());
        assert_eq!(
            request(
                &mut w,
                json!({"op":"poll","session":old,"output":1,"cursor":480})
            )["closed"],
            true
        );
        w.receive(json!({"type":"character_ready","session_id":new}));
        assert_eq!(
            request(&mut w, json!({"op":"poll","session":new}))["ready"],
            true
        );
        assert_eq!(frames(&w, "playback").len(), 1);
    }

    #[test]
    fn frontend_and_integration_observer_use_the_same_training_commands() {
        for integration in [false, true] {
            let mut worker = shared_settings_fixture(None);
            let _observation = crate::client_state::Observation::new(&worker.snapshot);
            if integration {
                worker.endpoint = Endpoint::TrainingObserver(
                    "127.0.0.1:1".parse().unwrap(),
                    PathBuf::from("observer fixture"),
                );
                worker.prepare_media();
                assert!(worker.media.is_none());
            }
            let features = json!({"optional_features":[device_capabilities::FEATURE,
                client_activity_transport::FEATURE, client_training::FEATURE,
                client_training::OUTPUT_FEATURE, client_training::MODEL_AUDIO_FEATURE,
                client_training::OBSERVER_FEATURE, activity::FEATURE]});
            worker.training.negotiate(true, &features);
            worker.device_capabilities.negotiate(true, &features);
            worker.activities = ActivityClient::from_hello(true, &features);
            worker.receive(
                json!({"type":"conversation_snapshot","conversation_id":SHARED_CONVERSATION,
                "seq":"0","state":{"operation_id":null,"activity":null},"history_truncated":false}),
            );
            worker.receive(json!({"type":"conversation_ready","conversation_id":SHARED_CONVERSATION,"seq":"0"}));
            let publication = frames(&worker, "capability_publish_v2").pop().unwrap();
            if integration {
                assert_eq!(publication["context"], json!({}));
                assert_eq!(publication["capabilities"], json!([]));
            }
            worker.receive(
                json!({"type":"capability_publish_reply","request_id":publication["request_id"],
                "result":"ok","provider_id":"22222222222222222222222222222222",
                "publication_id":"33333333333333333333333333333333"}),
            );
            let (reply, mut started) = oneshot::channel();
            worker.command(Command::ClientActivity(
                worker.snapshot.attachment_epoch(),
                SHARED_CONVERSATION.into(),
                client_activity_transport::Operation::TrainingStart {
                    expected_revision: None,
                },
                reply,
            ));
            for (op, revision) in [("register", "0"), ("select", "1"), ("start", "2")] {
                worker.pump_client_training();
                let request = frames(&worker, client_activity_transport::REQUEST)
                    .pop()
                    .unwrap_or_else(|| panic!("missing Training {op} on observer={integration}"));
                assert_eq!(request["op"], op);
                worker.receive(json!({"type":"client_activity_reply","request_id":request["request_id"],
                    "conversation_id":SHARED_CONVERSATION,"activity_revision":revision,"result":"ok",
                    "incarnation":"44444444444444444444444444444444"}));
            }
            assert_eq!(started.try_recv().unwrap().unwrap()["result"], "ok");
            worker.receive(
                json!({"type":"activity_state","conversation_id":SHARED_CONVERSATION,
                "activity_revision":"2","state_revision":"2","cores":[],
                "selection":{"activity":"flight_training"}}),
            );
            let queued = frames(&worker, client_activity_transport::REQUEST).len();
            let (reply, mut stale_end) = oneshot::channel();
            worker.command(Command::ClientActivity(
                worker.snapshot.attachment_epoch(),
                SHARED_CONVERSATION.into(),
                client_activity_transport::Operation::TrainingEnd {
                    expected_revision: Some("1".into()),
                },
                reply,
            ));
            assert!(stale_end.try_recv().unwrap().is_err());
            worker.pump_client_training();
            assert_eq!(
                frames(&worker, client_activity_transport::REQUEST).len(),
                queued
            );
            let (reply, mut ended) = oneshot::channel();
            worker.command(Command::ClientActivity(
                worker.snapshot.attachment_epoch(),
                SHARED_CONVERSATION.into(),
                client_activity_transport::Operation::TrainingEnd {
                    expected_revision: Some("2".into()),
                },
                reply,
            ));
            worker.pump_client_training();
            let request = frames(&worker, client_activity_transport::REQUEST)
                .pop()
                .unwrap();
            assert_eq!(request["op"], "end");
            worker.receive(
                json!({"type":"activity_state","conversation_id":SHARED_CONVERSATION,
                "activity_revision":"3","state_revision":"3","cores":[],"selection":null}),
            );
            let id = request["request_id"].as_i64().unwrap() as i32;
            assert!(!worker.pending.contains_key(&id));
            assert!(!worker.snapshot.training_owner().active);
            worker.receive(
                json!({"type":"client_activity_reply","request_id":request["request_id"],
                "conversation_id":SHARED_CONVERSATION,"activity_revision":"3","result":"stale"}),
            );
            assert_eq!(ended.try_recv().unwrap().unwrap()["result"], "ok");
        }
    }

    #[test]
    fn output_requests_wait_for_the_rio_output_deadline() {
        let mut worker = shared_settings_fixture(None);
        let now = Instant::now();
        let id = worker
            .issue(
                client_activity_transport::REQUEST,
                json!({
                    "op":"finalize", "conversation_id":SHARED_CONVERSATION,
                    "activity_id":"fixture", "definition_revision":SHARED_CONVERSATION,
                    "incarnation":SHARED_CONVERSATION, "operation_id":SHARED_CONVERSATION, "media_epoch":"1", "turn":"1",
                    "text":"Synthetic completion.", "preview_request_id":17
                }),
                None,
            )
            .unwrap();
        assert!(worker.pending[&id].deadline >= now + Duration::from_secs(33));
        let model = worker
            .issue(
                client_activity_transport::REQUEST,
                json!({
                    "op":"model_audio", "conversation_id":SHARED_CONVERSATION,
                    "activity_id":"fixture", "definition_revision":SHARED_CONVERSATION,
                    "incarnation":SHARED_CONVERSATION, "operation_id":SHARED_CONVERSATION,
                    "media_epoch":"1", "turn":"1", "output_profile_id":"coach",
                    "instructions":"Explain the fictional exercise.", "input":"What should I repeat?"
                }),
                None,
            )
            .unwrap();
        assert!(worker.pending[&model].deadline >= now + Duration::from_secs(33));
    }

    #[test]
    fn shared_activity_recovers_missing_state_without_replaying_start() {
        let mut worker = shared_settings_fixture(None);
        let _observation = crate::client_state::Observation::new(&worker.snapshot);
        worker.activities =
            ActivityClient::from_hello(true, &json!({"optional_features":[activity::FEATURE]}));
        worker.receive(
            json!({"type":"conversation_snapshot","conversation_id":SHARED_CONVERSATION,"seq":"0",
            "state": {"operation_id":null,"activity":null},"history_truncated":false}),
        );
        worker.receive(
            json!({"type":"conversation_ready","conversation_id":SHARED_CONVERSATION,"seq":"0"}),
        );
        worker.receive(json!({"type":"activity_state","conversation_id":SHARED_CONVERSATION,"activity_revision":"0",
            "state_revision":"0","selection":null,"cores":[]}));
        let (reply, mut response) = oneshot::channel();
        worker.command(Command::Activity(
            worker.snapshot.attachment_epoch(),
            SHARED_CONVERSATION.into(),
            activity::Operation::Start {
                activity: activity::Activity::FlightTraining,
                activity_revision: "0".into(),
                target: None,
            },
            reply,
        ));
        let start = frames(&worker, "activity_request")
            .pop()
            .expect("activity start frame");
        assert_eq!(start["op"], "start");
        assert_eq!(start["activity_revision"], "0");
        worker.receive(json!({"type":"activity_reply","conversation_id":SHARED_CONVERSATION,"request_id":start["request_id"],
            "activity_revision":"1","state_revision":"1","result":"ok"}));
        let exchanges = frames(&worker, "activity_request");
        assert_eq!(exchanges.len(), 2);
        assert_eq!(exchanges[1]["op"], "list");
        assert!(response.try_recv().is_err());
        worker.receive(json!({"type":"activity_reply","conversation_id":SHARED_CONVERSATION,"request_id":exchanges[1]["request_id"],
            "activity_revision":"1","state_revision":"1","result":"ok"}));
        worker.receive(json!({"type":"activity_state","conversation_id":SHARED_CONVERSATION,"activity_revision":"1",
            "state_revision":"1","selection":{"activity":"flight_training"},"cores":[]}));
        assert_eq!(
            response.try_recv().unwrap().unwrap().selection,
            Some(activity::Selection::FlightTraining {
                activity: activity::TrainingId::FlightTraining
            })
        );
        assert!(worker.activity_exchange.is_none());
        assert_eq!(worker.shared_cursor.ready(), Some((SHARED_CONVERSATION, 0)));
        let (reply, mut stale) = oneshot::channel();
        worker.command(Command::Activity(
            worker.snapshot.attachment_epoch(),
            SHARED_CONVERSATION.into(),
            activity::Operation::End {
                activity: activity::Activity::FlightTraining,
                activity_revision: "0".into(),
            },
            reply,
        ));
        assert!(stale.try_recv().unwrap().is_err());
        assert_eq!(frames(&worker, "activity_request").len(), 2);

        let (reply, mut lost) = oneshot::channel();
        worker.command(Command::Activity(
            worker.snapshot.attachment_epoch(),
            SHARED_CONVERSATION.into(),
            activity::Operation::End {
                activity: activity::Activity::FlightTraining,
                activity_revision: "1".into(),
            },
            reply,
        ));
        let cleared = json!({"type":"activity_state","conversation_id":SHARED_CONVERSATION,"activity_revision":"2",
            "state_revision":"2","selection":null,"cores":[]});
        worker.receive(cleared.clone());
        worker.finish_activity(Err(unavailable("Activity reply timed out")));
        worker.recover_activity();
        assert!(lost.try_recv().unwrap().is_err());
        assert!(worker.snapshot.lock().shared_activity.is_none());
        let list = frames(&worker, "activity_request").pop().unwrap();
        assert_eq!(list["op"], "list");
        worker.receive(json!({"type":"activity_reply","conversation_id":SHARED_CONVERSATION,"request_id":list["request_id"],
            "activity_revision":"2","state_revision":"2","result":"ok"}));
        worker.receive(cleared);
        assert_eq!(
            worker
                .snapshot
                .lock()
                .shared_activity
                .as_ref()
                .unwrap()
                .activity_revision,
            2
        );
    }

    fn ready_device_fixture(worker: &mut Worker) {
        worker.receive(json!({
            "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "0",
            "state": {"operation_id": null, "activity": null}, "history_truncated": false
        }));
        worker.receive(json!({
            "type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq": "0"
        }));
    }

    fn activity_fixture() -> (
        Worker,
        mpsc::Receiver<client_activity_transport::Invocation>,
        Value,
    ) {
        use client_activity_transport::{Effect, Module};
        let mut w = shared_settings_fixture(None);
        let hello = json!({"optional_features":[device_capabilities::FEATURE,client_activity_transport::FEATURE]});
        w.device_capabilities.negotiate(true, &hello);
        w.client_activity.negotiate(true, &hello);
        ready_device_fixture(&mut w);
        let publication = frames(&w, "capability_publish_v2").pop().unwrap();
        let provider = "22222222222222222222222222222222";
        let revision = "33333333333333333333333333333333";
        let incarnation = "44444444444444444444444444444444";
        w.receive(
            json!({"type":"capability_publish_reply","request_id":publication["request_id"],
            "result":"ok","provider_id":provider,"publication_id":revision}),
        );
        let (calls, rx) = mpsc::sync_channel(1);
        assert!(w.client_activity.install(Module {
            id: "activity".into(),
            revision: "definition".into(),
            instructions: "report status".into(),
            capabilities: vec![json!({"id":"status","readOnly":true})],
            calls
        }));
        let (tx, _) = oneshot::channel();
        w.client_activity.expect(1, Effect::Start, tx);
        w.client_activity.receive(
            1,
            json!({"conversation_id":SHARED_CONVERSATION,"result":"ok","incarnation":incarnation}),
            Some(SHARED_CONVERSATION),
        );
        let invoke = json!({"type":"capability_invoke","conversation_id":SHARED_CONVERSATION,
            "provider_id":provider,"publication_id":revision,"activity_incarnation":incarnation,
            "definition_revision":"definition","scope_revision":"1","call_id":"1",
            "capability_id":"status","read_only":true,"arguments":{}});
        (w, rx, invoke)
    }

    fn fill_activity_writer(w: &mut Worker, invoke: &Value) {
        let filler = json!({"type":"capability_result","conversation_id":SHARED_CONVERSATION,
            "provider_id":invoke["provider_id"],"publication_id":invoke["publication_id"],
            "call_id":"9","result":"rejected"});
        while w.queue(filler.clone(), false).is_ok() {}
        assert!(w.control_bytes > CONTROL_LIMIT - 1024);
    }

    #[test]
    fn activity_rejection_survives_full_writer_once() {
        let (mut w, rx, invoke) = activity_fixture();
        fill_activity_writer(&mut w, &invoke);
        w.receive(invoke.clone());
        w.pump_activity_results();
        w.receive(invoke.clone());
        assert!(rx.try_recv().is_err());
        assert!(w.shared_stream);
        w.writer.clear();
        w.control_bytes = 0;
        w.pump_activity_results();
        w.receive(invoke.clone());
        w.pump_activity_results();
        assert_eq!(
            frames(&w, "capability_result"),
            vec![json!({"type":"capability_result",
            "conversation_id":SHARED_CONVERSATION,"provider_id":invoke["provider_id"],
            "publication_id":invoke["publication_id"],"call_id":"1","result":"rejected"})]
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn activity_rejections_are_bounded_separately_from_module_calls() {
        use client_activity_transport::MAX_CALLS;
        let (mut w, rx, mut invoke) = activity_fixture();
        invoke["scope_revision"] = json!("0");
        let mut calls = Vec::new();
        for id in 1..=MAX_CALLS {
            invoke["call_id"] = json!(id.to_string());
            w.receive(invoke.clone());
            calls.push(rx.try_recv().unwrap());
        }
        fill_activity_writer(&mut w, &invoke);
        for id in MAX_CALLS + 1..=MAX_CALLS * 4 {
            invoke["call_id"] = json!(id.to_string());
            w.receive(invoke.clone());
        }
        assert!(rx.try_recv().is_err());
        for call in calls {
            call.result.send(Some(json!({"ok":true}))).unwrap();
        }
        w.pump_activity_results();
        w.writer.clear();
        w.control_bytes = 0;
        w.pump_activity_results();
        w.receive(invoke.clone());
        w.pump_activity_results();
        let results = frames(&w, "capability_result");
        assert_eq!(results.len(), MAX_CALLS * 2);
        for id in 1..=MAX_CALLS * 2 {
            let expected = id.to_string();
            let result = results.iter().find(|f| f["call_id"] == expected).unwrap();
            assert_eq!(
                result["result"],
                if id <= MAX_CALLS {
                    "executed"
                } else {
                    "rejected"
                }
            );
        }
        assert!(rx.try_recv().is_err());
        invoke["call_id"] = json!((MAX_CALLS * 4 + 1).to_string());
        w.receive(invoke);
        assert_eq!(
            rx.try_recv().unwrap().call_id,
            (MAX_CALLS * 4 + 1).to_string()
        );
    }

    #[test]
    fn activity_rejections_retire_with_their_conversation_or_connection() {
        for disconnect in [false, true] {
            let (mut w, _rx, invoke) = activity_fixture();
            fill_activity_writer(&mut w, &invoke);
            w.receive(invoke);
            assert!(w.client_activity.next_result().is_some());
            if disconnect {
                w.disconnect("test disconnect");
            } else {
                w.client_activity.reset_conversation();
            }
            assert!(w.client_activity.next_result().is_none());
        }
    }

    #[test]
    fn activity_encoding_failure_does_not_block_next_result() {
        let (mut w, _rx, mut invoke) = activity_fixture();
        w.client_activity
            .defer_rejection(1, json!({"type":"capability_result"}));
        fill_activity_writer(&mut w, &invoke);
        invoke["call_id"] = json!("2");
        w.receive(invoke);
        w.writer.clear();
        w.control_bytes = 0;
        w.pump_activity_results();
        let results = frames(&w, "capability_result");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["call_id"], "2");
        assert!(w.client_activity.next_result().is_none());
    }

    #[test]
    fn pending_shortcut_preparation_allows_progress_and_disconnect_retires_it() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(None);
        ready_device_fixture(&mut worker);
        let preparation = worker.device_work.pending_shortcut(
            SHARED_CONVERSATION,
            Instant::now() + Duration::from_secs(10),
        );
        worker.poll_device_work();

        // Force a playback report while the preparation channel is still empty.
        let mut media = DeviceMedia::test_ready();
        media
            .begin_output_test(SHARED_CONVERSATION, "1", 48_000)
            .unwrap();
        worker.operation = Some(SHARED_CONVERSATION.into());
        worker.media = Some(media);
        let last_report = Instant::now() - Duration::from_secs(1);
        worker.last_progress = last_report;
        worker.playback.begin(1, last_report);
        worker.playback.queued(480);
        worker.poll_media();
        assert_eq!(frames(&worker, "playback")[0]["state"], "playing");

        worker.receive(json!({
            "type": "conversation_event", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "event": {"type": "state", "state": {"operation_id": null, "activity": null}}
        }));
        assert_eq!(worker.shared_cursor.ready(), Some((SHARED_CONVERSATION, 1)));
        assert!(worker.device_work.shortcut_pending());
        assert!(!worker.device_work.program_pending());

        worker.disconnect("fixture attachment closed");
        shared_hello(&mut worker, None);
        ready_device_fixture(&mut worker);
        assert_eq!(worker.shared_cursor.ready(), Some((SHARED_CONVERSATION, 0)));
        assert!(preparation
            .send(Err(saved_programs::ProgramError::Unavailable))
            .is_err());
        worker.poll_device_work();
        assert!(!worker.device_work.shortcut_pending());
        assert!(frames(&worker, "capability_result").is_empty());
    }

    #[test]
    fn expired_shortcut_preparation_closes_its_receiver_before_a_late_result() {
        let mut worker = shared_settings_fixture(None);
        ready_device_fixture(&mut worker);
        let late = worker
            .device_work
            .pending_shortcut(SHARED_CONVERSATION, Instant::now());
        worker.poll_device_work();
        assert_eq!(
            frames(&worker, "capability_result")[0]["reason"],
            "deadline_elapsed"
        );
        assert!(!worker.device_work.shortcut_pending());
        assert!(!worker.device_work.program_pending());
        assert!(late
            .send(Err(saved_programs::ProgramError::Unavailable))
            .is_err());
    }

    #[test]
    fn shared_device_clock_publishes_after_ready_and_reads_local_clock_once() {
        const PROVIDER: &str = "22222222222222222222222222222222";
        const REVISION: &str = "33333333333333333333333333333333";
        let mut worker = shared_settings_fixture(None);
        worker.device_capabilities.negotiate(
            true,
            &json!({
                "optional_features": [device_capabilities::FEATURE]
            }),
        );
        worker.receive(json!({
            "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "0",
            "state": {"operation_id": null, "activity": null}, "history_truncated": false
        }));
        assert!(frames(&worker, "capability_publish_v2").is_empty());
        worker.receive(json!({
            "type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq": "0"
        }));
        let publication = frames(&worker, "capability_publish_v2");
        assert_eq!(publication.len(), 1);
        assert_eq!(publication[0]["capabilities"][0]["id"], "read_device_clock");
        worker.receive(json!({
            "type": "capability_publish_reply", "request_id": publication[0]["request_id"],
            "result": "ok", "provider_id": PROVIDER, "publication_id": REVISION
        }));
        worker.receive(json!({
            "type": "capability_availability", "conversation_id": SHARED_CONVERSATION,
            "providers": [{"provider_id": PROVIDER, "capabilities": publication[0]["capabilities"]}]
        }));
        let invoke = json!({
            "type": "capability_invoke", "conversation_id": SHARED_CONVERSATION,
            "provider_id": PROVIDER, "publication_id": REVISION, "capability_id": "read_device_clock",
            "read_only": true, "arguments": {}, "call_id": "3"
        });
        let lower = chrono::Utc::now().timestamp_millis();
        worker.receive(invoke.clone());
        worker.receive(invoke);
        let upper = chrono::Utc::now().timestamp_millis();
        let results = frames(&worker, "capability_result");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["call_id"], "3");
        assert_eq!(results[0]["provider_id"], PROVIDER);
        assert_eq!(results[0]["publication_id"], REVISION);
        let clock = chrono::DateTime::parse_from_rfc3339(
            results[0]["output"]["local_time"].as_str().unwrap(),
        )
        .unwrap();
        assert!((lower..=upper).contains(&clock.timestamp_millis()));
        worker.receive(json!({
            "type": "conversation_event", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "event": {"type": "state", "state": {"operation_id": null, "activity": null}}
        }));
        assert_eq!(worker.shared_cursor.ready(), Some((SHARED_CONVERSATION, 1)));
    }

    #[cfg(windows)]
    fn compile_saved_probe(root: &tempfile::TempDir) -> (PathBuf, PathBuf) {
        let exe = root.path().join("probe.exe");
        let source = root.path().join("probe.rs");
        let receipt = root.path().join("receipt.txt");
        std::fs::write(
            &source,
            include_bytes!("../../kiki-desktop-app/tests/fixtures/saved_program_probe.rs"),
        )
        .unwrap();
        assert!(std::process::Command::new(
            std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into())
        )
        .args(["--edition", "2021", "-C", "linker=lld-link"])
        .arg(source)
        .arg("-o")
        .arg(&exe)
        .status()
        .unwrap()
        .success());
        (exe, receipt)
    }

    #[test]
    fn delayed_saved_program_allows_media_and_reconnect_retires_launch() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let root = tempfile::tempdir().unwrap();
        let (exe, receipt) = compile_saved_probe(&root);
        let slot = |value| json!({"type":"fixed","value":value});
        let catalog = json!({"device":"Desk","programs":[{"id":"probe","description":"Record start",
            "executable":exe,"allow_paired_invocation":true,"confirmation":"always","success":"completed",
            "arguments":[slot(receipt.to_str().unwrap()),slot(""),slot("0")]}]});
        std::fs::write(
            root.path().join("commands.json"),
            serde_json::to_vec(&catalog).unwrap(),
        )
        .unwrap();

        let mut w = shared_settings_fixture(None);
        w.device_work.set_catalog_root(root.path());
        let hello = json!({"optional_features":[device_capabilities::FEATURE,device_capabilities::SAVED_PROGRAMS]});
        w.device_capabilities.negotiate(true, &hello);
        w.device_capabilities.negotiate_saved_commands(true, &hello);
        ready_device_fixture(&mut w);
        let provider = "22222222222222222222222222222222";
        let publication = "33333333333333333333333333333333";
        let accept = |w: &mut Worker, revision: &str| {
            let p = frames(w, "capability_publish_v2").pop().unwrap();
            w.receive(json!({"type":"capability_publish_reply","request_id":p["request_id"],"result":"ok","provider_id":provider,"publication_id":revision}));
            w.receive(json!({"type":"capability_availability","conversation_id":SHARED_CONVERSATION,"providers":[{"provider_id":provider,"capabilities":p["capabilities"]}]}));
        };
        accept(&mut w, "11111111111111111111111111111111");
        finish_file_reads(&mut w);
        accept(&mut w, publication);

        let (entered, resume) = w.device_work.pause_program_launch();
        w.receive(
            json!({"type":"capability_invoke","conversation_id":SHARED_CONVERSATION,
            "provider_id":provider,"publication_id":publication,"capability_id":"probe",
            "arguments":{},"call_id":"1","read_only":false}),
        );
        entered.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut media = DeviceMedia::test_ready();
        media
            .begin_output_test(SHARED_CONVERSATION, "1", 48_000)
            .unwrap();
        w.operation = Some(SHARED_CONVERSATION.into());
        w.media = Some(media);
        let last_report = Instant::now() - Duration::from_secs(1);
        w.last_progress = last_report;
        w.playback.begin(1, last_report);
        w.playback.queued(480);
        w.poll_media();
        assert_eq!(frames(&w, "playback")[0]["state"], "playing");
        w.receive(
            json!({"type":"conversation_event", "conversation_id":SHARED_CONVERSATION,
            "seq":"1", "event":{"type":"state","state":{"operation_id":null,"activity":null}}}),
        );
        assert_eq!(w.shared_cursor.ready(), Some((SHARED_CONVERSATION, 1)));
        w.disconnect("fixture attachment replaced");
        shared_hello(&mut w, None);
        ready_device_fixture(&mut w);
        assert_eq!(w.shared_cursor.ready(), Some((SHARED_CONVERSATION, 0)));
        resume
            .send(())
            .expect("transport must progress before validation resumes");
        assert_eq!(
            entered.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        w.poll_device_work();
        assert!(frames(&w, "capability_result").is_empty());
        assert!(
            !receipt.with_extension("starts").exists(),
            "retired call started a process"
        );
    }

    fn exercise_catalog_withdrawal(withdraw_before_launch: bool) {
        let root = tempfile::tempdir().unwrap();
        let (exe, receipt) = compile_saved_probe(&root);
        let release = root.path().join("release");
        let slot = |value| json!({"type":"fixed","value":value});
        let catalog = json!({"device":"Desk","programs":[{"id":"probe","description":"Record start",
            "executable":exe,"allow_paired_invocation":true,"confirmation":"always","success":"completed",
            "arguments":[slot(receipt.to_str().unwrap()),slot(release.to_str().unwrap()),slot("0")]}]});
        std::fs::write(
            root.path().join("commands.json"),
            serde_json::to_vec(&catalog).unwrap(),
        )
        .unwrap();

        let mut w = shared_settings_fixture(None);
        w.device_work.set_catalog_root(root.path());
        let hello = json!({"optional_features":[device_capabilities::FEATURE,device_capabilities::SAVED_PROGRAMS]});
        w.device_capabilities.negotiate(true, &hello);
        w.device_capabilities.negotiate_saved_commands(true, &hello);
        ready_device_fixture(&mut w);
        let provider = "22222222222222222222222222222222";
        let publication = "33333333333333333333333333333333";
        let accept = |w: &mut Worker, revision: &str| {
            let p = frames(w, "capability_publish_v2").pop().unwrap();
            w.receive(json!({"type":"capability_publish_reply","request_id":p["request_id"],"result":"ok","provider_id":provider,"publication_id":revision}));
            w.receive(json!({"type":"capability_availability","conversation_id":SHARED_CONVERSATION,"providers":[{"provider_id":provider,"capabilities":p["capabilities"]}]}));
        };
        accept(&mut w, "11111111111111111111111111111111");
        finish_file_reads(&mut w);
        accept(&mut w, publication);

        let invoke = |w: &mut Worker, rev: &str, id: &str| {
            w.receive(
                json!({"type":"capability_invoke","conversation_id":SHARED_CONVERSATION,
                "provider_id":provider,"publication_id":rev,"capability_id":"probe",
                "arguments":{},"call_id":id,"read_only":false}),
            );
        };
        let starts =
            || std::fs::read_to_string(receipt.with_extension("starts")).unwrap_or_default();
        let finish_program = |w: &mut Worker| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while w.device_work.program_pending() {
                assert!(Instant::now() < deadline);
                w.poll_device_work();
                thread::yield_now();
            }
        };
        let pause = if withdraw_before_launch {
            Some(w.device_work.pause_program_launch())
        } else {
            None
        };
        invoke(&mut w, publication, "1");
        if let Some((entered, _)) = &pause {
            entered.recv_timeout(Duration::from_secs(2)).unwrap();
        } else {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !receipt.exists() || w.device_work.program_preparing() {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            assert_eq!(starts(), "1");
            assert!(w.device_work.program_pending());
        }

        let manifest = root.path().join("commands.json");
        let original = std::fs::read(&manifest).unwrap();
        std::fs::remove_file(&manifest).unwrap();
        w.device_work.scan_now();
        w.poll_catalogs();
        finish_file_reads(&mut w);
        assert!(
            !frames(&w, "capability_publish_v2").last().unwrap()["capabilities"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["id"] == "probe")
        );
        accept(&mut w, "44444444444444444444444444444444");
        std::fs::write(&manifest, original).unwrap();
        w.device_work.scan_now();
        w.poll_catalogs();
        finish_file_reads(&mut w);
        let restored = "55555555555555555555555555555555";
        accept(&mut w, restored);
        assert_eq!(w.device_capabilities.accepted_revision(), Some(restored));

        std::fs::write(release, []).unwrap();
        if let Some((_, resume)) = pause {
            resume
                .send(())
                .expect("withdrawal and restoration must precede release");
        }
        finish_program(&mut w);
        let replies = frames(&w, "capability_result");
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["publication_id"], publication);
        if withdraw_before_launch {
            assert_eq!(
                starts(),
                "",
                "withdrawn call started under its old publication"
            );
            assert_eq!(replies[0]["reason"], "definition_changed_before_execution");
        } else {
            assert_eq!(replies[0]["result"], "executed");
            assert_eq!(starts(), "1");
            assert!(receipt.with_extension("finished").exists());
            std::fs::remove_file(&receipt).unwrap();
        }

        invoke(&mut w, restored, "2");
        finish_program(&mut w);
        let replies = frames(&w, "capability_result");
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[1]["publication_id"], restored);
        assert_eq!(replies[1]["result"], "executed");
        assert_eq!(starts(), if withdraw_before_launch { "1" } else { "11" });
    }

    #[test]
    fn catalog_withdrawal_cancels_pending_program_before_republication() {
        exercise_catalog_withdrawal(true);
    }

    #[test]
    fn catalog_withdrawal_preserves_already_committed_program() {
        exercise_catalog_withdrawal(false);
    }

    #[cfg(windows)]
    #[test]
    fn replay_saved_file_on_live_rio() {
        use std::io::{BufRead, Write};
        let Ok(address) = std::env::var("KIKI_TEST_REPLAY_LISTENER") else {
            return;
        };
        let address: std::net::SocketAddr = address.parse().unwrap();
        assert!(address.ip().is_loopback());
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let mut read = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
        let snapshot = read();
        let root = tempfile::tempdir().unwrap();
        let (exe, receipt) = compile_saved_probe(&root);
        let mut w = shared_settings_fixture(None);
        w.device_work.set_catalog_root(root.path());
        let hello = json!({"optional_features":[device_capabilities::FEATURE,device_capabilities::SAVED_PROGRAMS,device_capabilities::SAVED_CATALOG_REFRESH]});
        w.device_capabilities.negotiate(true, &hello);
        w.device_capabilities.negotiate_saved_commands(true, &hello);
        let ready = json!({"type":"conversation_ready","conversation_id":snapshot["conversation_id"],"seq":snapshot["seq"]});
        w.receive(snapshot);
        w.receive(ready);
        for i in 0..2 {
            let packet = frames(&w, "capability_publish_v2").pop().unwrap();
            writeln!(stream, "{packet}").unwrap();
            w.receive(read());
            w.receive(read());
            if i == 0 {
                finish_file_reads(&mut w);
                let fixed = |value| json!({"type":"fixed","value":value});
                let doc = json!({"device":"Desk","programs":[{"id":"flight_log","description":"Record test receipt","confirmation":"never","success":"completed",
                    "allow_paired_invocation":true,"executable":exe,"arguments":[fixed(receipt.to_str().unwrap()),fixed(""),fixed("0"),fixed("live edit")]}]});
                std::fs::write(
                    root.path().join("commands.json"),
                    serde_json::to_vec(&doc).unwrap(),
                )
                .unwrap();
                let count = frames(&w, "capability_publish_v2").len();
                let limit = Instant::now() + Duration::from_secs(4);
                while frames(&w, "capability_publish_v2").len() == count {
                    assert!(Instant::now() < limit);
                    w.poll_catalogs();
                    thread::sleep(TICK);
                }
            }
        }
        let invocation = read();
        assert_eq!(invocation["type"], "capability_invoke");
        w.receive(invocation);
        let deadline = Instant::now() + Duration::from_secs(4);
        while w.device_work.program_pending() {
            assert!(Instant::now() < deadline);
            w.poll_device_work();
            thread::yield_now();
        }
        let result = frames(&w, "capability_result").pop().unwrap();
        assert_eq!(result["result"], "executed");
        assert_eq!(
            std::fs::read_to_string(receipt)
                .unwrap()
                .split(char::from(0))
                .next_back(),
            Some("live edit")
        );
        writeln!(stream, "{result}").unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn saved_files_replace_on_one_attachment_and_fence_private_argument_changes() {
        use std::fs;
        let root = tempfile::tempdir().unwrap();
        let (exe, receipt) = compile_saved_probe(&root);
        let commands = root.path().join("commands.json");
        let shortcuts = root.path().join("shortcuts.json");
        let save = |argument: &str| {
            let slot = |value| json!({"type":"fixed","value":value});
            let doc = json!({"device":"Desk","programs":[{"id":"probe","description":"Record one argument",
                "executable":exe,"allow_paired_invocation":true,"confirmation":"always","success":"completed",
                "arguments":[slot(receipt.to_str().unwrap()),slot(""),slot("0"),slot(argument)]}]});
            let next = root.path().join("next.json");
            fs::write(&next, serde_json::to_vec(&doc).unwrap()).unwrap();
            fs::rename(next, &commands).unwrap();
        };
        save("first");
        fs::write(&shortcuts, br#"{"device":"Desk","shortcuts":[{"id":"cue","description":"Test cue","keys":[119],"allow_paired_invocation":true}]}"#).unwrap();
        let mut w = shared_settings_fixture(None);
        w.device_work.set_catalog_root(root.path());
        let hello = json!({"optional_features":[device_capabilities::FEATURE,device_capabilities::SAVED_PROGRAMS,
            device_capabilities::SAVED_SHORTCUTS,device_capabilities::SAVED_CATALOG_REFRESH]});
        w.device_capabilities.negotiate(true, &hello);
        w.device_capabilities.negotiate_saved_commands(true, &hello);
        w.receive(json!({"type":"conversation_snapshot","conversation_id":SHARED_CONVERSATION,"seq":"0","state":{"operation_id":null,"activity":null},"history_truncated":false}));
        w.receive(
            json!({"type":"conversation_ready","conversation_id":SHARED_CONVERSATION,"seq":"0"}),
        );
        let publish = |w: &Worker| frames(w, "capability_publish_v2").pop().unwrap();
        let provider = "22222222222222222222222222222222";
        let accept = |w: &mut Worker, rev: &str| {
            let p = publish(w);
            w.receive(json!({"type":"capability_publish_reply","request_id":p["request_id"],"result":"ok","provider_id":provider,"publication_id":rev}));
            w.receive(
                json!({"type":"capability_availability","conversation_id":SHARED_CONVERSATION,
                "providers":[{"provider_id":provider,"capabilities":p["capabilities"]}]}),
            );
        };
        let invoke = |w: &mut Worker, rev: &str, id: &str| {
            w.receive(json!({"type":"capability_invoke","conversation_id":SHARED_CONVERSATION,"provider_id":provider,
                "publication_id":rev,"capability_id":"probe","arguments":{},"call_id":id,"read_only":false}));
        };
        let scan = |w: &mut Worker| {
            w.device_work.scan_now();
            w.poll_catalogs();
            finish_file_reads(w);
        };
        accept(&mut w, "11111111111111111111111111111111");
        finish_file_reads(&mut w);
        let first = publish(&w);
        assert_eq!(first["context"]["device"], "Desk");
        assert_eq!(first["capabilities"].as_array().unwrap().len(), 3);
        let first_id = "33333333333333333333333333333333";
        let second_id = "44444444444444444444444444444444";
        accept(&mut w, first_id);
        save("second value");
        invoke(&mut w, first_id, "1");
        let limit = Instant::now() + Duration::from_secs(5);
        while w.device_work.program_pending() {
            assert!(Instant::now() < limit);
            w.poll_device_work();
            thread::yield_now();
        }
        assert_eq!(
            frames(&w, "capability_result").last().unwrap()["reason"],
            "definition_changed_before_execution"
        );
        assert!(!receipt.exists());
        w.receive(json!({"type":"saved_catalog_refresh","conversation_id":SHARED_CONVERSATION,"request_id":73}));
        finish_file_reads(&mut w);
        assert!(frames(&w, "saved_catalog_refresh_reply").is_empty());
        let second = publish(&w);
        assert_ne!(first["request_id"], second["request_id"]);
        assert_eq!(first["capabilities"], second["capabilities"]);
        accept(&mut w, second_id);
        assert_eq!(
            frames(&w, "saved_catalog_refresh_reply").last().unwrap()["publication_id"],
            second_id
        );
        fs::write(&shortcuts, b"{").unwrap();
        w.receive(json!({"type":"saved_catalog_refresh","conversation_id":SHARED_CONVERSATION,"request_id":74}));
        finish_file_reads(&mut w);
        assert_eq!(
            frames(&w, "saved_catalog_refresh_reply").last().unwrap()["result"],
            "unavailable"
        );
        assert_eq!(publish(&w), second);
        invoke(&mut w, second_id, "2");
        let limit = Instant::now() + Duration::from_secs(5);
        while w.device_work.program_pending() {
            assert!(Instant::now() < limit);
            w.poll_device_work();
            thread::yield_now();
        }
        assert_eq!(
            frames(&w, "capability_result").last().unwrap()["result"],
            "executed"
        );
        assert_eq!(
            fs::read_to_string(&receipt)
                .unwrap()
                .split(char::from(0))
                .next_back(),
            Some("second value")
        );
        fs::write(&shortcuts, br#"{"device":"Desk","shortcuts":[]}"#).unwrap();
        scan(&mut w);
        assert_eq!(publish(&w)["capabilities"].as_array().unwrap().len(), 2);
        accept(&mut w, "55555555555555555555555555555555");
        fs::remove_file(&commands).unwrap();
        scan(&mut w);
        accept(&mut w, "66666666666666666666666666666666");
        fs::remove_file(&shortcuts).unwrap();
        scan(&mut w);
        let empty = publish(&w);
        assert_eq!(empty["capabilities"].as_array().unwrap().len(), 1);
        assert_eq!(empty["context"]["device"], "Desk");
        assert_eq!(w.shared_cursor.ready(), Some((SHARED_CONVERSATION, 0)));
    }

    #[cfg(windows)]
    fn finish_file_reads(w: &mut Worker) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while w.device_work.reading() {
            assert!(Instant::now() < deadline, "saved file scan timed out");
            w.poll_catalogs();
            thread::yield_now();
        }
    }

    #[test]
    fn device_catalog_edits_and_refresh_share_the_live_attachment() {
        const PROVIDER: &str = "22222222222222222222222222222222";
        const FIRST: &str = "33333333333333333333333333333333";
        const SECOND: &str = "44444444444444444444444444444444";
        const FINAL: &str = "55555555555555555555555555555555";
        let mut w = shared_settings_fixture(None);
        #[cfg(windows)]
        let root = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        {
            w.device_work.set_catalog_root(root.path());
        }
        let hello = json!({"optional_features":[device_capabilities::FEATURE,device_capabilities::SAVED_PROGRAMS,device_capabilities::SAVED_CATALOG_REFRESH]});
        w.device_capabilities.negotiate(true, &hello);
        w.device_capabilities.negotiate_saved_commands(true, &hello);
        w.clock_source = || Some(chrono::Utc::now().fixed_offset());
        w.receive(json!({"type":"conversation_snapshot","conversation_id":SHARED_CONVERSATION,"seq":"0","state":{"operation_id":null,"activity":null},"history_truncated":false}));
        w.receive(
            json!({"type":"conversation_ready","conversation_id":SHARED_CONVERSATION,"seq":"0"}),
        );
        let published = |w: &Worker| frames(w, "capability_publish_v2").last().unwrap().clone();
        let accept = |w: &mut Worker, p: &Value, rev: &str| {
            w.receive(json!({"type":"capability_publish_reply","request_id":p["request_id"],"result":"ok","provider_id":PROVIDER,"publication_id":rev}));
            let providers = if p["capabilities"].as_array().unwrap().is_empty() {
                json!([])
            } else {
                json!([{"provider_id":PROVIDER,"capabilities":p["capabilities"]}])
            };
            w.receive(json!({"type":"capability_availability","conversation_id":SHARED_CONVERSATION,"providers":providers}));
        };
        let invoke = |w: &mut Worker, id: &str, rev: &str| {
            w.receive(json!({"type":"capability_invoke","conversation_id":SHARED_CONVERSATION,"provider_id":PROVIDER,"publication_id":rev,"capability_id":"read_device_clock","arguments":{},"call_id":id,"read_only":true}));
            frames(w, "capability_result").last().unwrap()["result"].clone()
        };
        let first = published(&w);
        accept(&mut w, &first, FIRST);
        assert_eq!(invoke(&mut w, "1", FIRST), "executed");
        w.clock_source = || {
            Some(chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(3600).unwrap()))
        };
        w.refresh_device_clock();
        let edit = published(&w);
        assert_ne!(edit["context"], first["context"]);
        w.clock_source = || None;
        w.refresh_device_clock();
        assert_eq!(published(&w), edit);
        assert_eq!(invoke(&mut w, "2", FIRST), "rejected");
        w.receive(json!({"type":"capability_publish_reply","request_id":edit["request_id"],"result":"invalid"}));
        let empty = published(&w);
        assert_eq!(empty["capabilities"], json!([]));
        #[cfg(windows)]
        {
            w.receive(json!({"type":"saved_catalog_refresh","conversation_id":SHARED_CONVERSATION,"request_id":73}));
            assert!(frames(&w, "saved_catalog_refresh_reply").is_empty());
        }
        #[cfg(windows)]
        finish_file_reads(&mut w);
        accept(&mut w, &empty, SECOND);
        #[cfg(windows)]
        assert_eq!(
            frames(&w, "saved_catalog_refresh_reply").last().unwrap()["publication_id"],
            SECOND
        );
        assert_eq!(invoke(&mut w, "3", FIRST), "rejected");
        w.clock_source = || Some(chrono::Utc::now().fixed_offset());
        w.refresh_device_clock();
        let restore = published(&w);
        accept(&mut w, &restore, FINAL);
        assert_eq!(invoke(&mut w, "4", FINAL), "executed");
        assert_eq!(w.shared_cursor.ready(), Some((SHARED_CONVERSATION, 0)));
    }

    #[test]
    fn shared_settings_wait_for_recovery_after_reconnect() {
        let history_end = 1800;
        let text = "x".repeat(4096);
        for interrupted in [true, false] {
            let mut worker = shared_settings_fixture(None);
            assert!(
                !worker.snapshot.lock().authorized,
                "hello and status admitted the attachment"
            );
            worker.receive(json!({
                "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION,
                "seq": history_end.to_string(), "state": {"operation_id": null, "activity": null},
                "history_truncated": false
            }));
            for seq in 1..=if interrupted { 32 } else { history_end } {
                worker.receive(json!({
                    "type": "conversation_history", "conversation_id": SHARED_CONVERSATION, "seq": seq.to_string(),
                    "event": {"type": "transcript", "operation_id": SHARED_OPERATION,
                              "speaker": "rio", "text": text, "final": true}
                }));
            }
            assert!(
                !worker.snapshot.lock().authorized,
                "history admitted the attachment"
            );
            assert!(
                worker.pending.is_empty(),
                "a control deadline was armed during recovery"
            );
            if interrupted {
                worker.disconnect("fixture connection ended during recovery");
                assert!(!worker.shared_operation_active);
                assert!(worker.shared_cursor.ready().is_none());
            } else {
                worker.receive(json!({
                    "type": "conversation_ready", "conversation_id": SHARED_CONVERSATION,
                    "seq": history_end.to_string()
                }));
                assert!(worker.snapshot.lock().authorized);
                assert_eq!(worker.snapshot.lock().transcript.len(), 128);
            }
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn live_feedback_is_owned_and_history_is_silent() {
        use kiki_runtime::audio::SfxId::*;
        let mut worker = shared_settings_fixture(None);
        let mut record = json!({"operation_id":SHARED_OPERATION, "intent_id":"start_mission_timer",
            "result":"executed", "trace_id":"trace","reason":"core_relay_executed"});
        worker.operation = Some(SHARED_OPERATION.into());
        worker.media = Some(DeviceMedia::test_ready());
        worker.ready_sent = true;
        worker.shared_media_admitted = false;
        worker.live_result(&record);
        worker.shared_media_admitted = true;
        worker.voice_handoff_negotiated = true;
        worker.voice_state = None;
        worker.live_result(&record);
        assert!(worker.media.as_ref().unwrap().recorded_effects.is_empty());
        let event = |seq: u64, record: &Value| json!({"type":"conversation_event","conversation_id":SHARED_CONVERSATION,"seq":seq.to_string(),"event":{"type":"outcome","record":record}});
        let snapshot = json!({"type":"conversation_snapshot","conversation_id":SHARED_CONVERSATION,"seq":"1","state":{"operation_id":SHARED_OPERATION},"history_truncated":false});
        assert!(worker.receive_shared(&snapshot));
        let mut history = event(1, &record);
        history["type"] = json!("conversation_history");
        worker.voice_state = Some(voice_handoff::VoiceState {
            revision: 1,
            role: VoiceRole::Owner,
        });
        assert!(worker.receive_shared(&history));
        assert!(worker.receive_shared(
            &json!({"type":"conversation_ready","conversation_id":SHARED_CONVERSATION,"seq":"1"})
        ));
        worker.voice_state = Some(voice_handoff::VoiceState {
            revision: 2,
            role: VoiceRole::Observer,
        });
        assert!(worker.receive_shared(&event(2, &record)));
        assert!(worker.media.as_ref().unwrap().recorded_effects.is_empty());
        worker.voice_state = Some(voice_handoff::VoiceState {
            revision: 3,
            role: VoiceRole::Owner,
        });
        for (intent, result, reason) in [
            ("query_flight_state", "executed", "core_relay_executed"),
            ("start_mission_timer", "rejected", "core_relay_rejected"),
            ("CHK.LANDING", "rejected", "request_not_sent"),
            ("other", "executed", "device_executed"),
        ] {
            worker.live_result(&json!({"operation_id":SHARED_OPERATION, "intent_id":intent,
                "result":result, "trace_id":"transport", "reason":reason}));
        }
        assert!(worker.media.as_ref().unwrap().recorded_effects.is_empty());
        worker.feedback(Fact::Started);
        worker.feedback(Fact::Ended);
        for (seq, result) in (3..).zip(["queued", "executed", "executed", "rejected", "unknown"]) {
            record["result"] = json!(result);
            assert!(worker.receive_shared(&event(seq, &record)));
            assert!(!worker.receive_shared(&event(seq, &record)));
        }
        worker.media.as_mut().unwrap().fixture_effects_enabled = Some(false);
        record["result"] = json!("executed");
        record["trace_id"] = json!("muted");
        assert!(worker.receive_shared(&event(8, &record)));
        assert!(worker
            .snapshot
            .lock()
            .observed_actions
            .iter()
            .any(|entry| entry.starts_with("muted executed")));
        worker.media.as_mut().unwrap().fixture_effects_enabled = Some(true);
        record["result"] = json!("executed");
        worker.outcomes(std::slice::from_ref(&record));
        worker.outcomes(std::slice::from_ref(&record));
        record["operation_id"] = json!("old");
        worker.live_result(&record);
        assert_eq!(
            worker.media.as_ref().unwrap().recorded_effects,
            [
                PttPushed,
                PttReleased,
                EarconConfirmed,
                EarconConfirmed,
                EarconBlocked
            ]
        );
    }

    #[test]
    fn shared_display_catchup_and_restart_do_not_replay_outcomes() {
        const NEXT: &str = "123456789abcdef0123456789abcdef0";
        let idle = json!({"operation_id": null, "activity": null});
        let transcript = json!({
            "type": "transcript", "operation_id": SHARED_OPERATION,
            "speaker": "rio", "text": "Recovered reply", "final": true
        });
        let outcome = json!({
            "type": "outcome", "record": {
                "operation_id": SHARED_OPERATION, "trace_id": "trace", "intent_id": "intent",
                "result": "unknown", "reason": "unknown"
            }
        });
        let history = [
            json!({"type": "conversation_history", "conversation_id": SHARED_CONVERSATION,
                "seq": "1", "event": transcript}),
            json!({"type": "conversation_history", "conversation_id": SHARED_CONVERSATION,
                "seq": "2", "event": outcome}),
        ];
        let snapshot = json!({"type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION,
            "seq": "2", "state": idle, "history_truncated": false});
        let ready = json!({"type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq": "2"});
        let mut worker = shared_settings_fixture(None);
        assert!(worker.receive_shared(&snapshot));
        assert!(worker.receive_shared(&history[0]));
        worker.disconnect("fixture disconnected during catch-up");
        shared_hello(&mut worker, None);
        let writes = worker.writer.len();
        assert!(worker.receive_shared(&snapshot));
        for event in &history {
            assert!(worker.receive_shared(event));
            assert!(!worker.receive_shared(event));
        }
        assert!(worker.receive_shared(&ready));
        {
            let displayed = worker.snapshot.lock();
            assert!(displayed.authorized);
            assert_eq!(displayed.transcript.len(), 1);
            assert_eq!(displayed.transcript[0].text, "Recovered reply");
            assert_eq!(
                displayed.observed_actions,
                ["trace unknown intent: unknown"]
            );
        }
        let restarted = json!({"type": "conversation_event", "conversation_id": NEXT,
            "seq": "3", "event": {"type": "restarted", "state": idle}});
        assert!(worker.receive_shared(&restarted));
        assert!(!worker.receive_shared(&restarted));
        assert!(!worker.receive_shared(&history[1]));
        assert!(worker.snapshot.lock().transcript.is_empty());
        assert!(worker.snapshot.lock().observed_actions.is_empty());
        assert!(worker.snapshot.lock().authorized);
        assert_eq!(worker.writer.len(), writes);
        assert!(worker.pending.is_empty());
        assert!(worker.media.is_none());
    }

    #[test]
    fn shared_voice_start_never_sends_local_general_prompts() {
        for negotiated in [false, true] {
            let mut worker = shared_settings_fixture(None);
            finish_active_shared_recovery(&mut worker);
            worker.voice_handoff_negotiated = negotiated;
            worker.ready_sent = true;
            worker.prompt_source = Some(Arc::new(|mode| {
                let general = json!({"user_profile": "General"});
                let dcs = json!({"ai_persona": "Cockpit"});
                Ok(Some(if mode.is_none() {
                    json!({"general": general, "dcs": dcs})
                } else {
                    general
                }))
            }));
            let (reply, _result) = oneshot::channel();
            worker.command(Command::Start(reply));
            let start: Value =
                serde_json::from_slice(&worker.writer.back().unwrap().bytes).unwrap();
            assert_eq!(start["type"], "start");
            if negotiated {
                assert_eq!(start["prompt_sets"]["general"], json!({}));
                assert_eq!(start["prompt_sets"]["dcs"]["ai_persona"], "Cockpit");
                assert!(start.get("prompts").is_none());
            } else {
                assert!(start.get("prompts").is_none());
                assert!(start.get("prompt_sets").is_none());
            }
        }
    }

    #[test]
    fn shared_voice_handoff_requires_role_then_correlated_admission() {
        let mut worker = shared_settings_fixture(None);
        let _observation = crate::client_state::Observation::new(&worker.snapshot);
        finish_active_shared_recovery(&mut worker);
        worker.voice_handoff_negotiated = true;
        worker.end_fenced = true;
        worker.end_completed = true;
        worker.v3.recover_end = Some(SHARED_OPERATION.into());
        worker.media = Some(DeviceMedia::test_ready());
        let epoch = worker.snapshot.attachment_epoch();
        let role = |revision, role| {
            json!({
                "type": voice_handoff::STATE, "conversation_id": SHARED_CONVERSATION,
                "voice_revision": revision, "role": role,
            })
        };
        worker.receive(role("1", "observer"));
        let (reply, result) = oneshot::channel();
        worker.command(Command::SelectVoice(
            epoch,
            SHARED_CONVERSATION.into(),
            reply,
        ));
        let (request, _, _) = worker
            .voice_selection
            .as_ref()
            .expect("queued voice selection");
        let request = *request;
        worker.receive(role("2", "owner"));
        assert!(worker.readiness_request.is_none());
        worker.receive(json!({
            "type": voice_handoff::REPLY, "request_id": request,
            "conversation_id": SHARED_CONVERSATION, "voice_revision": "2", "result": "ok",
        }));
        assert!(result.blocking_recv().unwrap().is_ok());
        assert!(worker.readiness_request.is_some());
        assert!(!worker.ready_sent);
        assert!(!worker.end_fenced);
        assert!(worker.v3.recover_end.is_none());
        worker.receive(json!({
            "type":"conversation_event", "conversation_id":SHARED_CONVERSATION, "seq":"2",
            "event":{"type":"state", "state":{"operation_id":null, "activity":null}},
        }));
        assert_eq!(worker.shared_cursor.ready(), Some((SHARED_CONVERSATION, 2)));
    }

    #[test]
    fn shared_voice_return_reopens_media_for_the_same_operation() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for cleanup_fails in [false, true] {
            let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
            let _observation = crate::client_state::Observation::new(&worker.snapshot);
            finish_active_shared_recovery(&mut worker);
            worker.voice_handoff_negotiated = true;
            let role = |revision, role| {
                json!({
                    "type": voice_handoff::STATE, "conversation_id": SHARED_CONVERSATION,
                    "voice_revision": revision, "role": role,
                })
            };
            let epoch = worker.snapshot.attachment_epoch();
            let mut media = DeviceMedia::test_ready();
            media.end();
            worker.media = Some(media);
            worker.receive(role("1", "owner"));
            let ready = worker.readiness_request.unwrap();
            accept_shared_readiness(&mut worker, ready);
            worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
            assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));
            if cleanup_fails {
                let media = worker.media.as_mut().unwrap();
                media
                    .begin_output_test(SHARED_OPERATION, "1", 48_000)
                    .unwrap();
                media.test_fail_output_cleanup();
            }

            worker.receive(role("2", "observer"));
            if cleanup_fails {
                assert!(!worker.snapshot.owns_authorized_attachment(&epoch));
                assert!(worker.media.is_some());
                assert!(!worker.ready_sent);
                continue;
            }
            assert!(worker.snapshot.owns_authorized_attachment(&epoch));
            assert!(worker.snapshot.lock().operation_active);
            assert!(worker.operation.is_none());
            assert!(worker.media.is_none());
            assert_eq!(worker.shared_cursor.ready(), Some((SHARED_CONVERSATION, 1)));

            // A prepared local device has its own new operation policy.
            let mut media = DeviceMedia::test_ready();
            media.end();
            worker.media = Some(media);
            let (reply, result) = oneshot::channel();
            worker.command(Command::SelectVoice(
                epoch.clone(),
                SHARED_CONVERSATION.into(),
                reply,
            ));
            let request = worker.voice_selection.as_ref().unwrap().0;
            worker.receive(role("3", "owner"));
            assert!(worker.readiness_request.is_none());
            worker.receive(json!({
                "type": voice_handoff::REPLY, "request_id": request,
                "conversation_id": SHARED_CONVERSATION, "voice_revision": "3", "result": "ok",
            }));
            assert!(result.blocking_recv().unwrap().is_ok());
            assert!(worker.operation.is_none());
            let ready = worker.readiness_request.unwrap();
            accept_shared_readiness(&mut worker, ready);
            worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
            assert!(worker.snapshot.owns_authorized_attachment(&epoch));
            assert!(worker.shared_media_admitted && worker.ready_sent);
            assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));
            assert_eq!(worker.next_utterance, 6);
        }
    }

    #[test]
    fn shared_restart_is_bound_to_the_displayed_attachment_and_waits_for_the_ordered_event() {
        const NEXT: &str = "123456789abcdef0123456789abcdef0";
        let mut worker = shared_settings_fixture(None);
        let _observation = crate::client_state::Observation::new(&worker.snapshot);
        finish_active_shared_recovery(&mut worker);
        assert!(worker.media.is_none());
        let epoch = worker.snapshot.attachment_epoch();
        let issue = |worker: &mut Worker, epoch: String, conversation: &str| {
            let (reply, result) = oneshot::channel();
            worker.command(Command::RestartConversation(
                epoch,
                conversation.into(),
                reply,
            ));
            result
        };
        let writes = worker.writer.len();
        assert!(
            issue(&mut worker, "retired-epoch".into(), SHARED_CONVERSATION)
                .blocking_recv()
                .unwrap()
                .is_err()
        );
        assert!(issue(&mut worker, epoch.clone(), NEXT)
            .blocking_recv()
            .unwrap()
            .is_err());
        assert_eq!(worker.writer.len(), writes);
        let mut call = issue(&mut worker, epoch.clone(), SHARED_CONVERSATION);
        let (&request_id, _) = worker
            .pending
            .iter()
            .find(|(_, request)| request.restart.is_some())
            .unwrap();
        let queued: Value = serde_json::from_slice(&worker.writer.back().unwrap().bytes).unwrap();
        assert_eq!(
            queued,
            json!({"type":"conversation_restart","request_id":request_id,
            "conversation_id":SHARED_CONVERSATION})
        );
        assert!(issue(&mut worker, epoch.clone(), SHARED_CONVERSATION)
            .blocking_recv()
            .unwrap()
            .is_err());
        assert_eq!(worker.writer.len(), writes + 1);
        assert!(matches!(
            call.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        worker.receive(
            json!({"type":"conversation_event","conversation_id":NEXT,"seq":"2",
            "event":{"type":"restarted","state":{"operation_id":null,"activity":null}}}),
        );
        worker.receive(
            json!({"type":"conversation_restart_reply","request_id":request_id,
            "result":"ok","conversation_id":NEXT,"seq":"2"}),
        );
        assert_eq!(
            call.blocking_recv()
                .unwrap()
                .unwrap()
                .shared_conversation_id
                .as_deref(),
            Some(NEXT)
        );
        assert!(issue(&mut worker, epoch.clone(), SHARED_CONVERSATION)
            .blocking_recv()
            .unwrap()
            .is_err());
        let stale = issue(&mut worker, epoch, NEXT);
        let (&request_id, _) = worker
            .pending
            .iter()
            .find(|(_, request)| request.restart.is_some())
            .unwrap();
        worker.receive(
            json!({"type":"conversation_restart_reply","request_id":request_id,
            "result":"stale","conversation_id":NEXT,"seq":"2"}),
        );
        assert!(stale.blocking_recv().unwrap().is_err());
        assert_eq!(worker.writer.len(), writes + 2);
    }

    #[test]
    fn shared_active_restart_survives_the_server_voice_end_before_acknowledgement() {
        const NEXT: &str = "123456789abcdef0123456789abcdef0";
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        let _observation = crate::client_state::Observation::new(&worker.snapshot);
        finish_active_shared_recovery(&mut worker);
        let media_ready = issue_shared_readiness(&mut worker);
        accept_shared_readiness(&mut worker, media_ready);
        worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
        assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));

        let epoch = worker.snapshot.attachment_epoch();
        let (reply, result) = oneshot::channel();
        worker.command(Command::RestartConversation(
            epoch.clone(),
            SHARED_CONVERSATION.into(),
            reply,
        ));
        let sent = worker.writer.pop_back().unwrap();
        let request_id = sent.request_id.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&sent.bytes).unwrap()["type"],
            "conversation_restart"
        );
        worker.pending.get_mut(&request_id).unwrap().sent = true;

        worker.receive(shared_status(None, "operation_ended"));
        assert!(worker.operation.is_none());
        worker.receive(
            json!({"type": "conversation_event", "conversation_id": NEXT, "seq": "2",
            "event": {"type": "restarted", "state": {"operation_id": null, "activity": null}}}),
        );
        worker.receive(
            json!({"type": "conversation_restart_reply", "conversation_id": NEXT,
            "seq": "2", "request_id": request_id, "result": "ok"}),
        );
        assert_eq!(
            result
                .blocking_recv()
                .unwrap()
                .unwrap()
                .shared_conversation_id
                .as_deref(),
            Some(NEXT)
        );
        assert!(worker.pending.is_empty());
        assert!(worker.retired_requests.is_empty());
        assert!(worker.snapshot.lock().authorized);
        assert_eq!(worker.snapshot.attachment_epoch(), epoch);
        assert!(!worker
            .writer
            .iter()
            .any(|line| line.request_id == Some(request_id)));
    }

    #[test]
    fn restores_general_after_denied_input_without_starting_a_new_operation() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        let _observation = crate::client_state::Observation::new(&worker.snapshot);
        finish_active_shared_recovery(&mut worker);
        let media_ready = issue_shared_readiness(&mut worker);
        accept_shared_readiness(&mut worker, media_ready);
        worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
        worker.base_definition.available = true;
        worker.base_definition.general = true;
        let generation = worker.snapshot.lock().operation_generation;

        worker
            .issue_v3_press(SHARED_OPERATION, 7)
            .expect("queue input admission");
        let press = worker.input.pending().expect("fixture input request");
        worker.pending.get_mut(&press).unwrap().sent = true;
        worker.receive(
            json!({"type":"reply","request_id":press,"result":"not_ready",
            "operation_id":SHARED_OPERATION,"reason":"definition_required"}),
        );
        assert_eq!(
            worker.snapshot.lock().general_definition_required,
            Some(true)
        );
        assert!(worker.base_definition.pending.is_none());

        let epoch = worker.snapshot.attachment_epoch();
        let (reply, mut result) = oneshot::channel();
        worker.command(Command::RestoreGeneral(
            epoch.clone(),
            generation + 1,
            reply,
        ));
        assert!(result.try_recv().unwrap().is_err());
        assert!(worker.base_definition.pending.is_none());

        let (reply, mut result) = oneshot::channel();
        worker.prompt_source = Some(Arc::new(|_| panic!("Restore consulted local prompts")));
        worker.command(Command::RestoreGeneral(epoch, generation, reply));
        let queued = worker.writer.back().expect("explicit registration");
        let id = queued.request_id.unwrap();
        let request = serde_json::from_slice::<Value>(&queued.bytes).unwrap();
        assert_eq!(request["type"], client_base_definition::REQUEST);
        assert_eq!(request["op"], "register");
        assert_eq!(request["definition"]["instructions"], "");
        assert!(request["definition"].get("source_token").is_none());
        worker.pending.get_mut(&id).unwrap().sent = true;
        worker.receive(json!({"type":"base_definition_reply","request_id":id,
            "conversation_id":SHARED_CONVERSATION,"result":"ok",
            "incarnation":"0123456789abcdef0123456789abcdef","revision":"abcdef0123456789abcdef0123456789"}));

        let state = result.try_recv().unwrap().unwrap();
        assert_eq!(state.general_definition_required, None);
        assert_eq!(state.operation_generation, generation);
        assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));
        assert!(!worker
            .pending
            .values()
            .any(|pending| pending.kind == "start"));
        assert!(worker.issue_v3_press(SHARED_OPERATION, 7).is_ok());
    }

    #[test]
    fn queued_base_definition_request_survives_voice_end() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        let _observation = crate::client_state::Observation::new(&worker.snapshot);
        finish_active_shared_recovery(&mut worker);
        let media_ready = issue_shared_readiness(&mut worker);
        accept_shared_readiness(&mut worker, media_ready);
        worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
        worker.base_definition.available = true;

        let (reply, mut result) = oneshot::channel();
        worker.command(Command::BaseDefinition(
            worker.snapshot.attachment_epoch(),
            SHARED_CONVERSATION.into(),
            client_base_definition::Operation::Status,
            reply,
        ));
        let queued = worker
            .writer
            .back()
            .expect("queued base definition request");
        let id = queued.request_id.unwrap();
        assert_eq!(queued.sent, 0);

        worker.receive(shared_status(None, "operation_ended"));
        assert!(worker.operation.is_none());
        assert!(worker.pending.contains_key(&id));
        assert_eq!(worker.writer.pop_back().unwrap().request_id, Some(id));
        worker.pending.get_mut(&id).unwrap().sent = true;

        worker.receive(json!({"type":"base_definition_reply", "request_id":id,
            "conversation_id":SHARED_CONVERSATION,"result":"definition_required"}));
        assert_eq!(
            result.try_recv().unwrap().unwrap()["result"],
            "definition_required"
        );
        assert!(!worker.pending.contains_key(&id));
        assert!(worker.base_definition.pending.is_none());
    }

    #[test]
    fn restart_discards_unsent_base_definition_and_finishes_partial_framing() {
        const NEXT: &str = "123456789abcdef0123456789abcdef0";
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for sent in [0, 3] {
            let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
            let _observation = crate::client_state::Observation::new(&worker.snapshot);
            finish_active_shared_recovery(&mut worker);
            let media_ready = issue_shared_readiness(&mut worker);
            accept_shared_readiness(&mut worker, media_ready);
            worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
            worker.base_definition.available = true;

            let (reply, mut result) = oneshot::channel();
            worker.command(Command::BaseDefinition(
                worker.snapshot.attachment_epoch(),
                SHARED_CONVERSATION.into(),
                client_base_definition::Operation::Register(client_base_definition::Definition {
                    instructions: "Old conversation definition".into(),
                    status_tools: vec![],
                    source_snapshot: None,
                }),
                reply,
            ));
            let queued = worker
                .writer
                .back_mut()
                .expect("queued base definition request");
            let id = queued.request_id.unwrap();
            let size = queued.bytes.len();
            queued.sent = sent;
            worker.control_bytes -= sent;

            worker.receive(shared_status(None, "operation_ended"));
            assert!(worker.operation.is_none());
            assert!(worker.pending.contains_key(&id));
            let before_restart = worker.control_bytes;
            worker.receive(
                json!({"type":"conversation_event", "conversation_id":NEXT, "seq":"2",
                "event":{"type":"restarted", "state":{"operation_id":null, "activity":null}}}),
            );

            let retired_line = worker
                .writer
                .iter()
                .find(|line| line.request_id == Some(id));
            assert_eq!(
                retired_line.map(|line| line.sent),
                (sent > 0).then_some(sent)
            );
            assert_eq!(
                worker.control_bytes,
                before_restart - if sent == 0 { size } else { 0 }
            );
            assert!(!worker.pending.contains_key(&id));
            assert!(worker.base_definition.pending.is_none());
            assert!(matches!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Closed)
            ));
        }
    }

    #[test]
    fn general_attachment_displays_negotiated_activity_speakers() {
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        worker.mode = Some(ConversationMode::General);
        worker.training.negotiate(
            true,
            &json!({"optional_features": [
                client_training::FEATURE,
                client_training::OUTPUT_FEATURE,
                client_training::MODEL_AUDIO_FEATURE
            ]}),
        );
        worker.receive(json!({
            "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "state": {"operation_id": SHARED_OPERATION, "activity": null}, "history_truncated": false
        }));
        for (kind, sequence, role) in [
            ("conversation_history", "1", "instructor"),
            ("conversation_event", "2", "tower"),
        ] {
            if sequence == "2" {
                worker.receive(json!({"type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq":"1"}));
            }
            worker.receive(json!({
                "type": kind, "conversation_id": SHARED_CONVERSATION, "seq": sequence,
                "event": {"type":"transcript","operation_id":SHARED_OPERATION,"speaker":"rio",
                    "speaker_role":role,"text":"Fictional radio dialogue","final":true}
            }));
        }
        let snapshot = worker.snapshot.lock();
        assert_eq!(snapshot.transcript.len(), 2);
        assert_eq!(snapshot.transcript[0].role, TranscriptRole::Instructor);
        assert_eq!(snapshot.transcript[1].role, TranscriptRole::Tower);
        assert_eq!(worker.mode, Some(ConversationMode::General));
    }

    #[test]
    fn shared_observer_projects_primary_end_without_adopting_later_media() {
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        worker.receive(json!({
            "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "state": {"operation_id": SHARED_OPERATION, "activity": null}, "history_truncated": false
        }));
        worker.receive(json!({
            "type": "conversation_history", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "event": {"type": "state", "state": {"operation_id": null, "activity": null}}
        }));
        worker.receive(json!({"type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq": "1"}));
        assert!(
            worker.snapshot.lock().operation_active,
            "historical idle event replaced the snapshot"
        );
        assert!(
            worker.operation.is_none(),
            "observer inherited the primary's operation"
        );
        let (reply, result) = oneshot::channel();
        worker.urgent_end.store(true, Ordering::Release);
        worker.receive(json!({"type": "heartbeat"}));
        worker.command(Command::End(Some(reply)));
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(worker.pending.values().all(|pending| pending.kind != "end"));
        assert!(!worker.end_fenced);
        assert!(
            worker.snapshot.lock().operation_active,
            "observer End replaced shared state"
        );

        // The primary receives its End reply. The observer receives this shared event.
        worker.receive(json!({
            "type": "conversation_event", "conversation_id": SHARED_CONVERSATION, "seq": "2",
            "event": {"type": "state", "state": {"operation_id": null, "activity": null}}
        }));
        assert!(
            !worker.snapshot.lock().operation_active,
            "the primary's End left the observer active"
        );
        assert!(!worker.snapshot.lock().provider_ready);
        assert!(worker.operation.is_none());

        worker.receive(json!({
            "type": "conversation_event", "conversation_id": SHARED_CONVERSATION, "seq": "3",
            "event": {"type": "state", "state": {"operation_id": SHARED_OPERATION, "activity": null}}
        }));
        assert!(worker.snapshot.lock().operation_active);
        assert!(
            worker.operation.is_none(),
            "a shared event acquired local media authority"
        );

        worker.receive(json!({
            "type": "conversation_event", "conversation_id": "123456789abcdef0123456789abcdef0", "seq": "4",
            "event": {"type": "restarted", "state": {"operation_id": null, "activity": null}}
        }));
        assert!(!worker.snapshot.lock().operation_active);
    }

    #[test]
    fn shared_owner_end_acknowledgement_precedes_the_idle_projection() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        finish_active_shared_recovery(&mut worker);
        let readiness = issue_shared_readiness(&mut worker);
        accept_shared_readiness(&mut worker, readiness);
        worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));

        let (reply, result) = oneshot::channel();
        worker.command(Command::End(Some(reply)));
        let request = worker
            .pending
            .iter()
            .find(|(_, item)| item.kind == "end")
            .unwrap()
            .0;
        worker.receive(json!({
            "type": "reply", "request_id": *request, "operation_id": null,
            "result": "ok", "reason": "operation_ended"
        }));
        let acknowledged = result.blocking_recv().unwrap().unwrap();
        assert!(acknowledged.authorized && acknowledged.operation_active);
        assert!(!acknowledged.ptt_pressed && worker.operation.is_none());

        worker.receive(json!({
            "type": "conversation_event", "conversation_id": SHARED_CONVERSATION, "seq": "2",
            "event": {"type": "state", "state": {"operation_id": null, "activity": null}}
        }));
        let idle = worker.snapshot.lock();
        assert!(idle.authorized && !idle.operation_active);
        assert_eq!(
            idle.shared_conversation_id,
            acknowledged.shared_conversation_id
        );
        assert_eq!(idle.operation_generation, acknowledged.operation_generation);
    }

    #[test]
    fn shared_media_owner_recovers_the_operation_after_admission() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        finish_active_shared_recovery(&mut worker);
        let id = issue_shared_readiness(&mut worker);
        let (reply, result) = oneshot::channel();
        worker.urgent_end.store(true, Ordering::Release);
        worker.receive(json!({"type": "heartbeat"}));
        worker.command(Command::End(Some(reply)));
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(!worker.end_fenced);
        assert_eq!(worker.readiness_request, Some(id));
        accept_shared_readiness(&mut worker, id);
        assert!(
            worker.operation.is_none(),
            "media readiness supplied no utterance cursor"
        );
        worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
        assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));
        assert_eq!(worker.next_utterance, 6);
    }

    fn finish_active_shared_recovery(worker: &mut Worker) {
        worker.receive(json!({
            "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "state": {"operation_id": SHARED_OPERATION, "activity": null}, "history_truncated": false
        }));
        worker.receive(json!({"type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq": "1"}));
    }

    fn issue_shared_readiness(worker: &mut Worker) -> i32 {
        let mut media = DeviceMedia::test_ready();
        media.end();
        worker.media = Some(media);
        worker
            .issue("media_ready", json!({"ready": true}), None)
            .unwrap()
    }

    fn accept_shared_readiness(worker: &mut Worker, id: i32) {
        worker.receive(json!({
            "type": "reply", "request_id": id, "operation_id": SHARED_OPERATION,
            "result": "ok", "reason": "media_updated"
        }));
    }

    #[test]
    fn shared_observer_releases_rejected_media_and_keeps_settings() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for route_retires_before_reply in [false, true] {
            let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
            let _observation = crate::client_state::Observation::new(&worker.snapshot);
            finish_active_shared_recovery(&mut worker);
            let id = issue_shared_readiness(&mut worker);
            if route_retires_before_reply {
                assert!(worker.discard_unadmitted_shared_media());
                assert!(worker.snapshot.lock().authorized);
                assert_eq!(worker.readiness_request, Some(id));
            }
            worker.receive(json!({
                "type": "reply", "request_id": id, "operation_id": SHARED_OPERATION,
                "result": "not_ready", "reason": "media_not_ready"
            }));
            assert!(worker.media.is_none());
            assert!(worker.snapshot.lock().operation_active);
            assert!(worker.snapshot.lock().authorized);
            let epoch = worker.snapshot.attachment_epoch();
            let (reply, mut result) = oneshot::channel();
            worker.command(Command::ConfirmationSetting(
                epoch,
                ConfirmationOperation::Get,
                reply,
            ));
            let request = worker
                .pending
                .iter()
                .find(|(_, item)| item.kind == CONFIRMATION_GET)
                .map(|(id, _)| *id)
                .unwrap();
            worker.receive(json!({
                "type": "command_confirmation_default_reply", "request_id": request,
                "result": "ok", "value": false
            }));
            assert!(!result.try_recv().unwrap().unwrap());
        }
    }

    #[test]
    fn shared_admission_revokes_readiness_if_the_prepared_device_retired() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for retired_handle_still_installed in [false, true] {
            let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
            finish_active_shared_recovery(&mut worker);
            let id = issue_shared_readiness(&mut worker);
            if retired_handle_still_installed {
                worker.media.as_mut().unwrap().test_retire_prepared_device();
            } else {
                assert!(worker.discard_unadmitted_shared_media());
            }
            accept_shared_readiness(&mut worker, id);
            worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
            assert!(worker.snapshot.lock().authorized);
            assert!(worker.shared_media_admitted && !worker.ready_sent);
            assert!(worker.media.is_none());
            assert!(worker.operation.is_none());
            assert!(!worker.discard_unadmitted_shared_media());
            let revoke = worker.readiness_request.unwrap();
            assert_eq!(worker.pending[&revoke].requested_ready, Some(false));
        }
    }

    #[test]
    fn shared_reconnect_retries_end_once_instead_of_recovering_media() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(Some(SHARED_OPERATION));
        finish_active_shared_recovery(&mut worker);
        let id = issue_shared_readiness(&mut worker);
        accept_shared_readiness(&mut worker, id);
        worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
        assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));
        worker.command(Command::End(None));
        assert_eq!(worker.v3.recover_end.as_deref(), Some(SHARED_OPERATION));

        for retry in [true, false] {
            worker.disconnect("test reconnect");
            shared_hello(&mut worker, Some(SHARED_OPERATION));
            finish_active_shared_recovery(&mut worker);
            assert!(worker.pending.values().all(|pending| pending.kind != "end"));
            let id = issue_shared_readiness(&mut worker);
            accept_shared_readiness(&mut worker, id);
            worker.receive(shared_status(Some(SHARED_OPERATION), "media_updated"));
            let end = worker
                .writer
                .iter()
                .filter(|line| line.end)
                .collect::<Vec<_>>();
            if retry {
                assert!(worker.operation.is_none());
                assert_eq!(end.len(), 1);
                let command: Value = serde_json::from_slice(&end[0].bytes).unwrap();
                assert_eq!(command["operation_id"], SHARED_OPERATION);
            } else {
                assert!(end.is_empty());
                assert_eq!(worker.operation.as_deref(), Some(SHARED_OPERATION));
            }
        }
    }

    #[test]
    fn shared_stale_end_after_restart_allows_a_new_start() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = shared_settings_fixture(None);
        worker.receive(json!({
            "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "1",
            "state": {"operation_id": null, "activity": null}, "history_truncated": false
        }));
        worker.receive(json!({
            "type": "conversation_ready", "conversation_id": SHARED_CONVERSATION, "seq": "1"
        }));
        let readiness = issue_shared_readiness(&mut worker);
        worker.receive(json!({
            "type": "reply", "request_id": readiness, "operation_id": null,
            "result": "ok", "reason": "media_updated"
        }));
        worker.receive(shared_status(None, "media_updated"));
        let (start, start_result) = begin_shared_owned_start(&mut worker);
        worker.receive(json!({
            "type": "reply", "request_id": start, "operation_id": SHARED_OPERATION,
            "result": "ok", "reason": "operation_started"
        }));
        worker.process_owned_cleanup();
        assert!(start_result.blocking_recv().unwrap().is_ok());
        worker.receive(json!({
            "type": "conversation_event", "conversation_id": SHARED_CONVERSATION, "seq": "2",
            "event": {"type": "state", "state": {"operation_id": SHARED_OPERATION, "activity": null}}
        }));
        let (reply, result) = oneshot::channel();
        worker.command(Command::End(Some(reply)));
        let end = worker
            .pending
            .iter()
            .find(|(_, item)| item.kind == "end")
            .map(|(id, _)| *id)
            .unwrap();
        worker.receive(json!({
            "type": "conversation_event", "conversation_id": "00112233445566778899aabbccddeeff",
            "seq": "3", "event": {"type": "restarted", "state": {"operation_id": null, "activity": null}}
        }));
        worker.receive(json!({
            "type": "reply", "request_id": end, "operation_id": null,
            "result": "stale", "reason": "operation_stale"
        }));
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(!worker.snapshot.lock().operation_active);
        assert!(!worker.end_fenced);
        let (next_start, next_result) = begin_shared_owned_start(&mut worker);
        worker.receive(json!({
            "type": "reply", "request_id": next_start, "operation_id": "102132435465768798a9bacbdcedfe0f",
            "result": "ok", "reason": "operation_started"
        }));
        worker.process_owned_cleanup();
        assert!(next_result.blocking_recv().unwrap().is_ok());
    }

    #[test]
    fn owned_start_keeps_its_token_across_general_registration() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for timing in [
            "before_registration_reply",
            "during_start",
            "after_start_reply",
        ] {
            let mut worker = shared_settings_fixture(None);
            worker.receive(json!({
                "type": "conversation_snapshot", "conversation_id": SHARED_CONVERSATION, "seq": "1",
                "state": {"operation_id": null, "activity": null}, "history_truncated": false
            }));
            worker.receive(json!({"type":"conversation_ready", "conversation_id":SHARED_CONVERSATION, "seq":"1"}));
            let readiness = issue_shared_readiness(&mut worker);
            worker.receive(
                json!({"type":"reply","request_id":readiness,"operation_id":null,
                "result":"ok","reason":"media_updated"}),
            );
            worker.receive(shared_status(None, "media_updated"));
            worker.base_definition.available = true;
            worker.base_definition.general = true;

            let (reserved, token) = oneshot::channel();
            worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserved));
            let token = token.blocking_recv().unwrap().unwrap();
            let (begin, mut began) = oneshot::channel();
            worker.command(Command::OwnedBegin(token.clone(), begin));
            let registration = worker.base_definition.pending.as_ref().unwrap().id;
            assert_eq!(
                worker.owned.lock().find(&token).unwrap().request,
                Some(registration)
            );
            let (cleanup, mut cleaned) = oneshot::channel();
            let mut cleanup = Some(cleanup);
            if timing == "before_registration_reply" {
                worker.owned.lock().find(&token).unwrap().cleanup = cleanup.take();
            }
            worker.receive(json!({"type":"base_definition_reply","request_id":registration,
                "conversation_id":SHARED_CONVERSATION,"result":"ok",
                "incarnation":"0123456789abcdef0123456789abcdef","revision":"abcdef0123456789abcdef0123456789"}));

            if timing == "before_registration_reply" {
                worker.process_owned_cleanup();
                assert!(matches!(
                    began.try_recv(),
                    Ok(Err(_)) | Err(oneshot::error::TryRecvError::Closed)
                ));
                assert!(cleaned.try_recv().unwrap().is_ok());
                assert!(!worker
                    .pending
                    .values()
                    .any(|pending| pending.kind == "start"));
                continue;
            }
            let start = worker
                .pending
                .iter()
                .find(|(_, request)| request.kind == "start")
                .unwrap()
                .0
                .to_owned();
            assert_eq!(
                worker.owned.lock().find(&token).unwrap().request,
                Some(start)
            );
            worker.pending.get_mut(&start).unwrap().sent = true;
            if timing == "during_start" {
                worker.owned.lock().find(&token).unwrap().cleanup = cleanup.take();
                worker.process_owned_cleanup();
                assert!(matches!(
                    cleaned.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ));
                assert!(worker.pending.values().any(|pending| pending.kind == "end"));
            } else {
                worker.receive(
                    json!({"type":"reply","request_id":start,"operation_id":SHARED_OPERATION,
                    "result":"ok","reason":"operation_started"}),
                );
                worker.process_owned_cleanup();
                assert!(began.try_recv().unwrap().is_ok());
                assert_eq!(
                    worker
                        .owned
                        .lock()
                        .find(&token)
                        .unwrap()
                        .operation
                        .as_deref(),
                    Some(SHARED_OPERATION)
                );
                worker.owned.lock().find(&token).unwrap().cleanup = cleanup.take();
                worker.process_owned_cleanup();
                assert!(matches!(
                    cleaned.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ));
                assert!(worker.writer.iter().any(|line| {
                    line.end
                        && serde_json::from_slice::<Value>(&line.bytes).unwrap()["operation_id"]
                            == SHARED_OPERATION
                }));
            }
        }
    }

    fn begin_shared_owned_start(
        worker: &mut Worker,
    ) -> (i32, oneshot::Receiver<Result<(), DesktopCommandError>>) {
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (start, result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token, start));
        let request = worker
            .pending
            .iter()
            .find(|(_, item)| item.kind == "start")
            .map(|(id, _)| *id)
            .unwrap();
        (request, result)
    }

    #[tokio::test]
    async fn verified_instance_reconnects_without_start_or_device_readiness() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (send, commands) = mpsc::sync_channel(1);
        let (end, ends) = mpsc::sync_channel(1);
        let snapshot =
            crate::client::ClientState::transport_fixture(MANAGED_LABEL.into()).snapshot();
        let state = Arc::new(SnapshotSource::new(snapshot));
        let mut worker = Worker::new(
            Endpoint::Managed(PathBuf::from("managed fixture")),
            state.clone(),
            commands,
            ends,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );

        let mut first_epoch = None;
        for attach in 0..2 {
            let socket = TcpStream::connect(address).unwrap();
            let (peer, _) = listener.accept().unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut peer = BufReader::new(peer);
            let verified = worker
                .pin_managed_socket(socket, "same-instance".into())
                .unwrap();
            worker.attach_socket(verified);
            worker.write();
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            let hello: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(hello["type"], "hello");
            assert_eq!(hello["version"], 3);
            let reply = json!({"type":"hello_reply","version":3,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"});
            let reply = native_client::encode_for(Direction::Server, &reply, true).unwrap();
            peer.get_mut().write_all(&reply).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !state.lock().authorized && Instant::now() < deadline {
                worker.read();
                thread::sleep(TICK);
            }
            let snapshot = state.lock().clone();
            assert!(snapshot.authorized);
            assert!(!snapshot.input_ready && !snapshot.output_ready);
            assert!(!snapshot.operation_active);
            assert!(worker.media.is_none());
            assert!(worker.writer.is_empty());
            if attach == 0 {
                first_epoch = Some(state.attachment_epoch());
                assert_voice_admission(&mut worker, &send, &end).await;
            } else {
                assert!(!dispatch_disconnect(
                    &mut worker,
                    first_epoch.take().unwrap()
                ));
                assert!(!worker.stopped.load(Ordering::Acquire));
                assert!(state.lock().authorized);
                let frontend = crate::client::ClientState::transport_fixture(MANAGED_LABEL.into());
                frontend.set_transport_fixture(test_transport(&worker, &send, &end, true));
                let selected = frontend.selected_attachment().unwrap();
                let pending = frontend.managed_recovery();
                let detached = tokio::task::spawn_blocking(move || {
                    frontend.disconnect(selected).unwrap();
                    assert_eq!(
                        frontend.recover_fixture(&pending).message,
                        "The selected Rio connection changed"
                    );
                    frontend
                });
                let command = worker.rx.recv_timeout(Duration::from_secs(1)).unwrap();
                worker.command(command);
                let frontend = detached.await.unwrap();
                assert_eq!(
                    frontend
                        .recover_fixture(&frontend.managed_recovery())
                        .message,
                    "Cannot create endpoint configuration directory"
                );
                assert!(worker.stopped.load(Ordering::Acquire));
                assert!(worker.writer.is_empty());
            }
            worker.disconnect("Fixture closed Frontend");
            line.clear();
            assert_eq!(peer.read_line(&mut line).unwrap(), 0);
        }

        let socket = TcpStream::connect(address).unwrap();
        let (mut replacement, _) = listener.accept().unwrap();
        replacement
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert!(worker
            .pin_managed_socket(socket, "replacement".into())
            .is_err());
        assert_eq!(replacement.read(&mut [0]).unwrap(), 0);
    }

    fn dispatch_disconnect(worker: &mut Worker, epoch: String) -> bool {
        let (reply, result) = mpsc::channel();
        worker.command(Command::DetachSelected {
            epoch,
            deadline: Instant::now() + Duration::from_secs(1),
            reply,
        });
        result.try_recv().unwrap()
    }

    fn test_transport(
        worker: &Worker,
        send: &mpsc::SyncSender<Command>,
        end: &mpsc::SyncSender<Command>,
        verified_voice_route: bool,
    ) -> Arc<ClientTransport> {
        Arc::new(ClientTransport {
            v3: true,
            voice_route: if verified_voice_route {
                WindowsVoiceRoute::Verified
            } else {
                WindowsVoiceRoute::Unverified
            },
            tx: send.clone(),
            end_tx: end.clone(),
            urgent_end: worker.urgent_end.clone(),
            stopped: worker.stopped.clone(),
            join: Mutex::new(None),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: worker.snapshot.clone(),
            owned: worker.owned.clone(),
        })
    }

    #[test]
    fn paired_voice_route_is_eligible_and_plain_v3_is_not() {
        let address = "127.0.0.1:4321".parse().unwrap();
        assert!(supports_verified_voice(&Endpoint::ProtectedV3(
            address,
            PathBuf::from("fixture profile"),
        )));
        assert!(!supports_verified_voice(&Endpoint::TcpV3(address)));
    }

    #[test]
    fn queued_recovery_rejects_a_same_label_successor() {
        let (send, commands) = mpsc::sync_channel(1);
        let (end, ends) = mpsc::sync_channel(1);
        let state = crate::client::ClientState::transport_fixture(MANAGED_LABEL.into());
        let worker = Worker::new(
            Endpoint::Managed(PathBuf::from("managed fixture")),
            Arc::new(SnapshotSource::new(state.snapshot())),
            commands,
            ends,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        state.set_transport_fixture(test_transport(&worker, &send, &end, true));
        let pending = state.managed_recovery();
        state.set_transport_fixture(test_transport(&worker, &send, &end, true));
        assert_eq!(
            state.recover_fixture(&pending).message,
            "The selected Rio connection changed"
        );
        assert_eq!(
            state.recover_fixture(&state.managed_recovery()).message,
            "Cannot create endpoint configuration directory"
        );
        assert!(worker.rx.try_recv().is_err());
    }

    async fn assert_voice_admission(
        worker: &mut Worker,
        send: &mpsc::SyncSender<Command>,
        end: &mpsc::SyncSender<Command>,
    ) {
        for command in [
            "client_owned_effect",
            "client_start",
            "client_ptt",
            "client_character",
        ] {
            assert!(command_allowed(command, true, ApplicationRole::Frontend));
            assert!(!command_allowed(command, false, ApplicationRole::Frontend));
            assert!(!command_allowed(
                command,
                true,
                ApplicationRole::Integration
            ));
        }

        let managed = test_transport(worker, send, end, true);
        let raw = test_transport(worker, send, end, false);
        let state = crate::client::ClientState::transport_fixture(MANAGED_LABEL.into());
        assert!(state.start_attached().await.is_err());
        assert!(state.ptt_attached(true).await.is_err());
        state.set_transport_fixture(raw.clone());
        assert!(state.start_attached().await.is_err());
        assert!(state.ptt_attached(true).await.is_err());
        assert!(worker.rx.try_recv().is_err());
        let old = state.selected_attachment().unwrap();
        state.set_transport_fixture(managed.clone());
        state.disconnect(old).unwrap();
        assert!(!worker.stopped.load(Ordering::Acquire));
        assert!(worker.rx.try_recv().is_err());
        // Device readiness can reject the command only after the worker receives it.
        let (start, ()) = tokio::join!(state.start_attached(), async {
            let command = worker.rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(matches!(command, Command::Start(_)));
            worker.command(command);
        });
        assert!(start.is_err());
        let (ptt, ()) = tokio::join!(state.ptt_attached(true), async {
            let command = worker.rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(matches!(command, Command::Ptt(true, _)));
            worker.command(command);
        });
        assert!(ptt.is_err());

        for effect in ["start", "press"] {
            let request = || {
                serde_json::from_value::<NativeOwnedEffectRequest>(json!({
                    "action": "reserve",
                    "effect": effect
                }))
                .unwrap()
            };
            assert!(dispatch_owned_effect(request(), Some(raw.clone()))
                .await
                .is_err());
            assert!(worker.rx.try_recv().is_err());
            let reserve = dispatch_owned_effect(request(), Some(managed.clone()));
            let run = async {
                let command = worker.rx.recv_timeout(Duration::from_secs(1)).unwrap();
                worker.command(command);
            };
            let (reservation, ()) = tokio::join!(reserve, run);
            let reservation = reservation.unwrap();
            let token = reservation["token"].as_str().unwrap();
            assert!(token.starts_with("native-"));
            let begin = || NativeOwnedEffectRequest::Begin {
                token: token.into(),
            };
            assert!(dispatch_owned_effect(begin(), Some(raw.clone()))
                .await
                .is_err());
            assert!(dispatch_owned_effect(begin(), None).await.is_err());
            assert!(worker.rx.try_recv().is_err());
        }
        assert!(!worker.snapshot.lock().operation_active);
        assert!(worker.media.is_none());
        assert!(worker.writer.is_empty());
    }

    #[test]
    fn windows_timing_only_interruption_keeps_ptt_live_through_worker_poll() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        const OP: &str = "0123456789abcdef0123456789abcdef";
        for cleanup_fails in [false, true] {
            let (_send, commands) = mpsc::sync_channel(1);
            let (_end, ends) = mpsc::sync_channel(1);
            let snapshot =
                crate::client::ClientState::transport_fixture(MANAGED_LABEL.into()).snapshot();
            let mut worker = Worker::new(
                Endpoint::Managed(PathBuf::from("managed fixture")),
                Arc::new(SnapshotSource::new(snapshot)),
                commands,
                ends,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            worker.operation = Some(OP.into());
            let mut media = DeviceMedia::test_ready();
            media.begin_output_test(OP, "1", 48_000).unwrap();
            media.admit_test(OP, "1", 24_000, 1).unwrap();
            media.test_invalidate_output_timing();
            if cleanup_fails {
                media.test_fail_output_cleanup();
            }
            worker.media = Some(media);
            worker.playback.begin(1, Instant::now());
            worker.playback.queued(480);
            worker
                .playback
                .observe(
                    1,
                    crate::media_policy::Progress {
                        cursor: 240,
                        complete: false,
                    },
                    Instant::now(),
                )
                .unwrap();
            worker.input.set_capture_id(1);
            worker.input.admit(1);

            let press = worker.issue_v3_press(OP, 1);
            worker.poll_media();
            if cleanup_fails {
                assert!(press.is_err());
                assert!(worker.input.pressed().is_none());
                assert!(worker.writer.is_empty());
                continue;
            }

            press.unwrap();
            assert_eq!(worker.input.pressed(), Some(1));
            assert!(worker.playback.is_retired(1));
            assert!(worker.media.as_ref().unwrap().is_capturing());
            assert!(worker.input.pending().is_some() && !worker.input.discarding());
            assert_eq!(worker.writer.len(), 1);
            let frame: Value = serde_json::from_slice(&worker.writer[0].bytes).unwrap();
            assert_eq!(frame["type"], "utterance_start");
            assert_eq!(
                frame["interruption"],
                json!({"kind":"position_unavailable","output_id":1})
            );
        }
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
            shared_conversation_id: None,
            shared_voice_role: None,
            shared_activity: None,
            general_definition_required: None,
            recovery: String::new(),
            restart_required: false,
        }))
    }
    #[test]
    fn stop_flag_does_not_authorize_finished_cleanup() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let (release, held) = mpsc::channel();
        let join = thread::spawn(move || {
            held.recv().unwrap();
            true
        });
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(true)),
            join: Mutex::new(Some(join)),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: snapshot(Path::new("unused-test-endpoint")),
            owned: Arc::new(Mutex::new(OwnedEffects::default())),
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
    fn failed_device_cleanup_does_not_confirm_worker_retirement() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let state = snapshot(Path::new("unused-test-endpoint"));
        let (tx, rx) = mpsc::sync_channel(1);
        let (end_tx, end_rx) = mpsc::sync_channel(1);
        let urgent_end = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(true));
        let mut worker = Worker::new(
            PathBuf::new(),
            state.clone(),
            rx,
            end_rx,
            urgent_end.clone(),
            stopped.clone(),
        );
        let mut media = DeviceMedia::test_idle();
        media.new_operation(OP).unwrap();
        media.begin_output_test(OP, "1", 48_000).unwrap();
        media.test_fail_output_cleanup();
        worker.media = Some(media);
        worker.operation = Some(OP.into());
        let failure = Arc::new(AtomicBool::new(false));
        let worker_failure = failure.clone();
        let (release, held) = mpsc::channel();
        let (parked, quarantined) = mpsc::channel();
        let join = thread::spawn(move || {
            run_owned(&mut worker, &worker_failure, || {
                parked.send(()).unwrap();
                held.recv().unwrap();
            })
        });
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end,
            stopped,
            join: Mutex::new(Some(join)),
            cleanup_failed: failure,
            snapshot: state,
            owned: Arc::new(Mutex::new(OwnedEffects::default())),
        };
        quarantined.recv_timeout(Duration::from_secs(3)).unwrap();
        let (reply, _) = oneshot::channel();
        assert!(
            transport.send(Command::Start(reply)).is_err(),
            "quarantined worker cannot accept commands"
        );
        transport.stop();
        assert!(
            !transport.cleanup_complete(),
            "failed device cleanup cannot confirm retirement"
        );
        assert!(
            transport.join.lock().is_some(),
            "failed owner must remain on its thread"
        );
        assert_eq!(
            transport.snapshot().recovery,
            "Native client worker cleanup failed"
        );
        // Seed the projection after the worker parks so only the failed join can clear it.
        {
            let mut snapshot = transport.snapshot.lock();
            snapshot.authorized = true;
            snapshot.output_ready = true;
            snapshot.operation_generation = 7;
            snapshot.restart_required = true;
            snapshot.recovery = "Previous recovery guidance".into();
        }
        let before = transport.snapshot();
        release.send(()).unwrap();
        transport.stop();
        assert!(
            transport.join.lock().is_none(),
            "stop joined the failed worker"
        );
        assert!(!transport.cleanup_complete());
        assert_eq!(
            transport.snapshot(),
            ClientSnapshot {
                authorized: false,
                output_ready: false,
                recovery: "Native client worker cleanup failed".into(),
                ..before
            }
        );
    }

    #[test]
    fn command_capacity_is_distinct_from_disconnected_worker() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            join: Mutex::new(None),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: snapshot(Path::new("unused-test-endpoint")),
            owned: Arc::new(Mutex::new(OwnedEffects::default())),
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

    fn v3_status(mode: &str, cursor: Option<i32>) -> Value {
        let mut status = json!({
            "type":"status", "mode":mode, "operation_id":null, "provider":"unavailable",
            "core":if mode == "dcs" { "ready" } else { "not_applicable" },
            "input_active":false, "output_active":false, "reason":"connected"
        });
        if let Some(next) = cursor {
            status["operation_id"] = json!(OP);
            status["provider"] = json!("ready");
            status["next_utterance_id"] = json!(next);
        }
        status
    }

    #[test]
    fn v3_start_snapshots_local_prompts_for_dcs_only() {
        let address = "127.0.0.1:7202".parse().unwrap();
        for mode in [
            ConversationMode::General,
            ConversationMode::Dcs,
            ConversationMode::Training,
        ] {
            let (_tx, rx) = mpsc::sync_channel(1);
            let (_end_tx, end_rx) = mpsc::sync_channel(1);
            let mut worker = Worker::new(
                Endpoint::TcpV3(address),
                snapshot(Path::new("prompt-fixture")),
                rx,
                end_rx,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            let saved = Arc::new(Mutex::new(Ok(Some("initial"))));
            let reads = Arc::new(AtomicU64::new(0));
            let (source, calls) = (saved.clone(), reads.clone());
            worker.prompt_source = Some(Arc::new(move |mode| {
                let mode = mode.expect("legacy single-mode prompts");
                calls.fetch_add(1, Ordering::Relaxed);
                (*source.lock()).map(|profile| {
                    profile.map(|profile| json!({"user_profile":format!("{mode:?} {profile}")}))
                })
            }));
            worker.mode = Some(mode);
            worker.hello = true;
            worker.ready_sent = true;
            let (reply, _) = oneshot::channel();
            worker.command(Command::Start(reply));
            assert!(worker.writer.is_empty());
            assert_eq!(reads.load(Ordering::Relaxed), 0);

            worker.v3.status_seen = true;
            let (reply, _) = oneshot::channel();
            worker.command(Command::Start(reply));
            let first: Value = serde_json::from_slice(&worker.writer[0].bytes).unwrap();
            *saved.lock() = Ok(Some("replacement"));
            let (reply, _) = oneshot::channel();
            worker.command(Command::Start(reply));
            assert_eq!(worker.writer.len(), 1);

            worker.pending.clear();
            worker.operation = Some(OP.into());
            let (reply, _) = oneshot::channel();
            worker.command(Command::Start(reply));
            assert_eq!(worker.writer.len(), 1);
            worker.operation = None;

            let (reply, _) = oneshot::channel();
            worker.command(Command::Start(reply));
            let second: Value = serde_json::from_slice(&worker.writer[1].bytes).unwrap();
            assert_eq!(first["type"], "start");
            assert_eq!(second["type"], "start");
            if mode != ConversationMode::Dcs {
                assert!(first.get("prompts").is_none());
                assert!(second.get("prompts").is_none());
                assert_eq!(reads.load(Ordering::Relaxed), 0);
            } else {
                assert_eq!(
                    first["prompts"]["user_profile"],
                    format!("{mode:?} initial")
                );
                assert_eq!(
                    second["prompts"]["user_profile"],
                    format!("{mode:?} replacement")
                );
                assert_eq!(reads.load(Ordering::Relaxed), 2);

                worker.pending.clear();
                worker.end_fenced = true;
                worker.end_completed = true;
                *saved.lock() = Err("private storage detail");
                let (reserve, mut reservation) = oneshot::channel();
                worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
                let token = reservation.try_recv().unwrap().unwrap();
                let (reply, mut result) = oneshot::channel();
                worker.command(Command::OwnedBegin(token, reply));
                assert_eq!(
                    result.try_recv().unwrap().unwrap_err().message,
                    "Cannot start: saved conversation prompts could not be loaded"
                );
                assert_eq!(worker.writer.len(), 2);
                assert!(worker.pending.is_empty());
                assert!(worker.owned.lock().start.is_none());
                assert!(worker.end_fenced && worker.end_completed);
                assert_eq!(reads.load(Ordering::Relaxed), 3);

                *saved.lock() = Ok(None);
                let (reserve, mut reservation) = oneshot::channel();
                worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
                let token = reservation.try_recv().unwrap().unwrap();
                let (reply, _result) = oneshot::channel();
                worker.command(Command::OwnedBegin(token, reply));
                let recovered: Value = serde_json::from_slice(&worker.writer[2].bytes).unwrap();
                assert_eq!(recovered["type"], "start");
                assert!(recovered.get("prompts").is_none());
                assert_eq!(reads.load(Ordering::Relaxed), 4);
            }
        }
    }

    #[test]
    fn v3_loopback_recovers_mode_media_and_cursor_then_detaches_without_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for mode in ["general", "dcs", "training"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let state = snapshot(Path::new("tcp-v3-fixture"));
            state.lock().input_ready = false;
            state.lock().output_ready = false;
            let reads = Arc::new(AtomicU64::new(0));
            let calls = reads.clone();
            let transport = ClientTransport::try_spawn(
                Endpoint::TcpV3(address),
                Arc::clone(&state),
                Some(Arc::new(move |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(Some(json!({"user_profile": "Explicit Frontend start"})))
                })),
            )
            .unwrap();
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut peer = BufReader::new(socket);
            let send = |peer: &mut BufReader<std::net::TcpStream>, message: Value| {
                peer.get_mut()
                    .write_all(
                        &native_client::encode_for(Direction::Server, &message, true).unwrap(),
                    )
                    .unwrap();
            };
            let hello = read(&mut peer, "hello");
            assert_eq!(hello["version"], 3);
            send(
                &mut peer,
                json!({"type":"hello_reply","version":3,"mode":mode,"request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
            );
            send(&mut peer, v3_status(mode, Some(7)));
            let ready = read(&mut peer, "media_ready");
            send(
                &mut peer,
                json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":OP,"reason":"media_updated"}),
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            while !state.lock().input_ready {
                assert!(
                    Instant::now() < deadline,
                    "media did not become ready: {}",
                    state.lock().recovery
                );
                thread::sleep(TICK);
            }
            assert!(state.lock().operation_active);
            assert_eq!(reads.load(Ordering::Relaxed), 0);
            assert_eq!(state.lock().core_ready, mode == "dcs");
            let next_utterance = if mode == "general" {
                // Match the unsolicited status from Go Rio's spoken End.
                let mut idle = v3_status(mode, None);
                idle["reason"] = json!("operation_ended");
                send(&mut peer, idle);
                let deadline = Instant::now() + Duration::from_secs(3);
                while state.lock().operation_active {
                    assert!(Instant::now() < deadline, "spoken End did not retire");
                    thread::sleep(TICK);
                }
                {
                    let snapshot = state.lock();
                    assert!(snapshot.service_ready && snapshot.authorized);
                    assert!(snapshot.input_ready && snapshot.output_ready);
                    assert!(!snapshot.provider_ready && !snapshot.ptt_pressed);
                }

                let (start, reply) = oneshot::channel();
                transport.send(Command::Start(start)).unwrap();
                let request = read(&mut peer, "start");
                assert!(request.get("prompts").is_none());
                assert_eq!(reads.load(Ordering::Relaxed), 0);
                send(
                    &mut peer,
                    json!({"type":"reply","request_id":request["request_id"],
                        "result":"ok","operation_id":"fedcba9876543210fedcba9876543210",
                        "reason":"operation_started"}),
                );
                let snapshot = reply.blocking_recv().unwrap().unwrap();
                assert!(snapshot.operation_active && snapshot.provider_ready);
                1
            } else {
                7
            };
            let (reserve, token) = oneshot::channel();
            transport
                .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
                .unwrap();
            let token = token.blocking_recv().unwrap().unwrap();
            let (begin, result) = oneshot::channel();
            transport.send(Command::OwnedBegin(token, begin)).unwrap();
            assert!(
                result.blocking_recv().unwrap().is_ok(),
                "physical press must settle before a grant"
            );
            let press = read(&mut peer, "utterance_start");
            assert_eq!(press["utterance_id"], next_utterance);
            assert_eq!(press["interruption"], json!({"kind":"none"}));
            transport
                .send(Command::InjectSamples(vec![0.25; 960]))
                .unwrap();
            #[cfg(not(target_os = "ios"))]
            {
                transport.close_for_restart();
                assert!(state.lock().restart_required);
            }
            #[cfg(target_os = "ios")]
            transport.retire();
            assert!(transport.cleanup_complete());
            loop {
                let mut line = String::new();
                if peer.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let message: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(message["type"], "heartbeat");
            }
        }
    }

    fn v3_test_worker() -> Worker {
        let endpoint = Endpoint::TcpV3("127.0.0.1:7202".parse().unwrap());
        let (_tx, rx) = mpsc::sync_channel(1);
        let (_end_tx, end_rx) = mpsc::sync_channel(1);
        let mut worker = Worker::new(
            endpoint,
            snapshot(Path::new("v3-test")),
            rx,
            end_rx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        worker.hello = true;
        worker.ready_sent = true;
        worker.mode = Some(ConversationMode::General);
        worker.media = Some(DeviceMedia::test_idle());
        worker.receive(v3_status("general", Some(1)));
        worker
    }

    fn observer_voice_worker() -> Worker {
        let mut worker = v3_test_worker();
        worker.prepare_media_on_attach = false;
        worker.shared_stream = true;
        worker.media = None;
        worker.snapshot.lock().authorized = true;
        worker.receive(json!({"type":"conversation_snapshot","conversation_id":OP,"seq":"1","state":{"operation_id":OP,"activity":null},"history_truncated":false}));
        worker.receive(json!({"type":"conversation_ready","conversation_id":OP,"seq":"1"}));
        worker.voice_handoff_negotiated = true;
        worker.receive(json!({"type":voice_handoff::STATE, "conversation_id":OP,
                                  "voice_revision":"1", "role":"observer"}));
        worker
    }

    #[test]
    fn observer_preparation_selects_only_the_original_authorized_attachment() {
        for retire in [None, Some(false), Some(true)] {
            let mut worker = observer_voice_worker();
            let _observation = crate::client_state::Observation::new(&worker.snapshot);
            assert!(worker.media.is_none());
            let epoch = worker.snapshot.attachment_epoch();
            let (reply, result) = oneshot::channel();
            let before = worker.writer.len();
            worker.select_voice_with_prepare(epoch.clone(), OP.into(), reply, |worker, id| {
                assert_ne!(id, epoch);
                assert!(worker.snapshot.owns_attachment(&id));
                assert!(!worker.snapshot.owns_attachment(&epoch));
                if let Some(replace) = retire {
                    worker.snapshot.lock().revoke_attachment();
                    if replace {
                        worker.snapshot.lock().authorized = true;
                    }
                }
                assert_eq!(worker.snapshot.owns_attachment(&id), retire.is_none());
                worker.prepare_media();
            });
            if retire.is_some() {
                assert!(result.blocking_recv().unwrap().is_err());
                assert!(worker.voice_selection.is_none());
                assert_eq!(worker.writer.len(), before);
            } else {
                assert!(worker.voice_selection.is_some());
                assert_eq!(worker.writer.len(), before + 1);
                let select: Value =
                    serde_json::from_slice(&worker.writer.back().unwrap().bytes).unwrap();
                assert_eq!(select["type"], voice_handoff::SELECT);
                assert_eq!(select["conversation_id"], OP);
                assert_eq!(select["voice_revision"], "1");
            }
        }
    }

    #[test]
    fn stale_voice_selection_preserves_desktop_cleanup_failure() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for stop in [true, false] {
            let mut worker = observer_voice_worker();
            let _observation = crate::client_state::Observation::new(&worker.snapshot);
            worker.endpoint = Endpoint::OwnedGeneral;
            let mut media = DeviceMedia::test_ready();
            media.begin_output_test(OP, "1", 48_000).unwrap();
            media.test_fail_output_cleanup();
            media.end();
            assert!(!media.cleanup_confirmed());
            assert!(!media.is_ready());
            worker.media = Some(media);
            let (reply, result) = oneshot::channel();
            let before = worker.writer.len();
            worker.select_voice_with_prepare(
                worker.snapshot.attachment_epoch(),
                OP.into(),
                reply,
                |worker, id| {
                    assert!(worker.snapshot.owns_attachment(&id));
                    if stop {
                        worker.stopped.store(true, Ordering::Release);
                    } else {
                        worker.snapshot.lock().revoke_attachment();
                    }
                    // A failed preparation leaves the previous media owner in place.
                },
            );
            assert!(result.blocking_recv().unwrap().is_err());
            assert!(worker.voice_selection.is_none());
            assert_eq!(worker.writer.len(), before);
            worker.disconnect("selection retired during preparation");
            assert!(!worker
                .media
                .as_ref()
                .expect("unconfirmed cleanup owner")
                .cleanup_confirmed());
        }
    }

    fn take_v3_wire(worker: &mut Worker) -> Vec<Value> {
        worker.control_bytes = 0;
        worker.media_bytes = 0;
        worker
            .writer
            .drain(..)
            .map(|line| serde_json::from_slice(&line.bytes).unwrap())
            .collect()
    }

    #[test]
    fn ios_v3_foreground_loss_detaches_without_sending_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        let (socket, mut peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        worker.socket = Some(socket.into());

        worker.press_v3().unwrap();
        assert!(worker.media.as_ref().unwrap().is_capturing());
        worker.retire_ios_media();

        let mut byte = [0];
        assert_eq!(peer.read(&mut byte).unwrap(), 0);
        assert!(worker.media.is_none() && worker.input.utterance().is_none());
        let state = worker.snapshot.lock();
        assert!(!state.authorized && !state.operation_active && !state.ptt_pressed);
        assert!(!state.input_ready && !state.output_ready);
    }

    #[test]
    fn ios_v3_rejoin_observes_status_without_acquiring_media_or_replaying_commands() {
        for (mode, cursor) in [("general", Some(7)), ("dcs", Some(7)), ("training", None)] {
            let (_tx, rx) = mpsc::sync_channel(1);
            let (_end_tx, end_rx) = mpsc::sync_channel(1);
            let state = snapshot(Path::new("v3-ios-test"));
            state.lock().input_ready = false;
            state.lock().output_ready = false;
            let mut worker = Worker::new(
                Endpoint::TcpV3("127.0.0.1:7202".parse().unwrap()),
                state,
                rx,
                end_rx,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            );
            worker.prepare_media_on_attach = false;
            let request = worker.issue("hello", json!({"version":3}), None).unwrap();
            assert_eq!(take_v3_wire(&mut worker)[0]["type"], "hello");
            worker.receive(json!({"type":"hello_reply","version":3,"mode":mode,
                "request_id":request,"result":"ok","reason":"version_accepted"}));
            worker.receive(v3_status(mode, cursor));

            assert!(take_v3_wire(&mut worker).is_empty());
            assert!(worker.media.is_none() && !worker.ready_sent);
            assert_eq!(worker.operation.as_deref(), cursor.map(|_| OP));
            assert_eq!(worker.next_utterance, cursor.map_or(0, |id| id - 1));
            let state = worker.snapshot.lock();
            assert!(state.authorized);
            assert_eq!(state.operation_active, cursor.is_some());
            assert!(!state.input_ready && !state.output_ready && !state.ptt_pressed);
        }
    }

    #[test]
    fn v3_matching_repress_flushes_both_segments_once_and_ignores_stale_cleanup() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        let begin = |worker: &mut Worker| {
            let (reserve, token) = oneshot::channel();
            worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reserve));
            let token = token.blocking_recv().unwrap().unwrap();
            let (send, received) = oneshot::channel();
            worker.command(Command::OwnedBegin(token.clone(), send));
            received.blocking_recv().unwrap().unwrap();
            token
        };
        let first = begin(&mut worker);
        let start = take_v3_wire(&mut worker).pop().unwrap();
        worker.command(Command::InjectSamples(vec![0.25; 960]));
        let (clean, cleaned) = oneshot::channel();
        worker.owned.lock().find(&first).unwrap().cleanup = Some(clean);
        worker.process_owned_cleanup();
        cleaned.blocking_recv().unwrap().unwrap();
        let second = begin(&mut worker);
        assert!(worker.owned.lock().find(&first).is_none());
        assert_ne!(first, second);
        worker.command(Command::InjectSamples(vec![-0.25; 960]));
        worker.pump_upload();
        assert!(take_v3_wire(&mut worker).is_empty());
        worker.receive(json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}));
        assert!(worker.snapshot.lock().ptt_pressed);
        let (clean, cleaned) = oneshot::channel();
        worker.owned.lock().find(&second).unwrap().cleanup = Some(clean);
        worker.process_owned_cleanup();
        cleaned.blocking_recv().unwrap().unwrap();
        worker.pump_upload();
        let messages = take_v3_wire(&mut worker);
        let mut samples = Vec::new();
        for frame in &messages[..messages.len() - 1] {
            assert_eq!(frame["type"], "input_audio");
            assert_eq!(frame["utterance_id"], start["utterance_id"]);
            assert_eq!(frame["start_sample"], samples.len());
            let bytes = STANDARD
                .decode(frame["pcm_base64"].as_str().unwrap())
                .unwrap();
            samples.extend(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(i16::from_le_bytes),
            );
        }
        assert_eq!(samples.len(), 1920);
        assert!(samples[..960].iter().all(|sample| *sample > 0));
        assert!(samples[960..].iter().all(|sample| *sample < 0));
        let end = messages.last().unwrap();
        assert_eq!(end["type"], "utterance_end");
        assert_eq!(end["utterance_id"], start["utterance_id"]);
        assert_eq!(end["final_samples"], samples.len());
    }

    #[test]
    fn v3_oversized_pending_capture_aborts_only_the_late_grant() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        worker.press_v3().unwrap();
        let start = take_v3_wire(&mut worker).pop().unwrap();
        let frames = vec![vec![8; 480]; 1000];
        assert!(worker.buffer_v3_input(frames));
        assert!(!worker.buffer_v3_input(vec![vec![8]]));
        worker.pump_upload();
        assert!(take_v3_wire(&mut worker).is_empty());
        worker.receive(json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}));
        worker.pump_upload();
        let messages = take_v3_wire(&mut worker);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["type"], "input_abort");
        assert_eq!(messages[0]["utterance_id"], start["utterance_id"]);
        assert!(!worker.snapshot.lock().ptt_pressed);
    }

    #[test]
    fn v3_end_discards_held_pcm_and_ignores_the_late_grant() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        worker.press_v3().unwrap();
        let start = take_v3_wire(&mut worker).pop().unwrap();
        let request_id = worker.input.pending().unwrap();
        worker.pending.get_mut(&request_id).unwrap().sent = true;
        worker.command(Command::InjectSamples(vec![0.25; 960]));
        worker.pump_upload();
        assert!(take_v3_wire(&mut worker).is_empty());

        worker.end_command(None, false);
        worker.receive(json!({
            "type":"reply","request_id":start["request_id"],
            "result":"ok","operation_id":OP,"reason":"input_admitted"
        }));
        worker.pump_upload();

        let messages = take_v3_wire(&mut worker);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["type"], "end");
        assert_eq!(messages[0]["operation_id"], OP);
        assert!(worker.input.utterance().is_none());
        assert!(!worker.snapshot.lock().ptt_pressed);
    }

    #[test]
    fn v3_recovery_retries_explicit_end_once_for_the_same_operation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        worker.prepare_end();
        worker.end_command(None, false);
        let end = take_v3_wire(&mut worker).pop().unwrap();
        assert_eq!(end["type"], "end");
        assert_eq!(end["operation_id"], OP);

        for retry in [true, false] {
            worker.disconnect("test reconnect");
            worker.hello = true;
            worker.mode = Some(ConversationMode::General);
            worker.media = Some(DeviceMedia::test_idle());
            worker.receive(v3_status("general", Some(9)));
            let messages = take_v3_wire(&mut worker);
            if retry {
                assert_eq!(messages.len(), 1);
                assert_eq!(messages[0]["type"], "end");
                assert_eq!(messages[0]["operation_id"], OP);
            } else {
                assert!(messages.is_empty());
                assert!(worker.snapshot.lock().operation_active);
            }
        }
    }

    #[test]
    fn v3_utterance_completion_can_wait_for_provider_commit() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        worker.decoder = Some(Decoder::new_for(Direction::Server, true).unwrap());
        let request = worker
            .issue(
                "ptt_release",
                json!({"operation_id":OP,"utterance_id":1,"final_samples":480}),
                None,
            )
            .unwrap();
        let wire = take_v3_wire(&mut worker).pop().unwrap();
        assert_eq!(wire["type"], "utterance_end");
        worker.pending.get_mut(&request).unwrap().deadline -= Duration::from_secs(3);
        worker.receive(json!({"type":"heartbeat"}));
        worker.check_deadlines();
        assert!(worker.hello);
        assert!(worker.pending.contains_key(&request));
        worker.receive(json!({
            "type":"reply","request_id":request,"result":"ok",
            "operation_id":OP,"reason":"input_committed"
        }));
        assert!(worker.hello);
        assert!(!worker.pending.contains_key(&request));
    }

    #[test]
    fn v3_end_queries_retained_outcomes_only_in_dcs() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for mode in [
            ConversationMode::General,
            ConversationMode::Training,
            ConversationMode::Dcs,
        ] {
            let mut worker = v3_test_worker();
            worker.mode = Some(mode);
            worker.end_command(None, false);
            let end = take_v3_wire(&mut worker).pop().unwrap();
            worker.receive(json!({
                "type":"reply","request_id":end["request_id"],"result":"ok",
                "operation_id":null,"reason":"operation_ended"
            }));
            let next = take_v3_wire(&mut worker);
            if mode == ConversationMode::Dcs {
                assert_eq!(next[0]["type"], "outcomes");
                assert_eq!(next[0]["operation_id"], OP);
                continue;
            }
            assert!(next.iter().all(|line| line["type"] == "media_ready"));
            for line in next {
                worker.receive(json!({
                    "type":"reply","request_id":line["request_id"],"result":"ok",
                    "operation_id":null,"reason":"media_updated"
                }));
            }
            let (send, mut receive) = oneshot::channel();
            worker.command(Command::Start(send));
            let start = take_v3_wire(&mut worker).pop().unwrap();
            assert_eq!(start["type"], "start");
            let successor = "fedcba9876543210fedcba9876543210";
            worker.receive(json!({
                "type":"reply","request_id":start["request_id"],"result":"ok",
                "operation_id":successor,"reason":"operation_started"
            }));
            assert!(receive.try_recv().unwrap().unwrap().operation_active);
            assert_eq!(worker.operation.as_deref(), Some(successor));
        }
    }

    #[test]
    fn v3_busy_press_preserves_unretired_output() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        worker.press_v3().unwrap();
        let press = take_v3_wire(&mut worker).pop().unwrap();
        assert_eq!(press["interruption"], json!({"kind":"none"}));
        let frame = STANDARD.encode([1u8; 960]);
        worker.receive(json!({
            "type":"output_audio","operation_id":OP,"output_id":1,
            "start_sample":0,"pcm_base64":frame
        }));
        worker.receive(json!({
            "type":"reply","request_id":press["request_id"],"result":"busy",
            "operation_id":OP,"reason":"output_active"
        }));
        worker.receive(json!({
            "type":"output_audio","operation_id":OP,"output_id":1,
            "start_sample":480,"pcm_base64":frame
        }));
        worker.receive(json!({
            "type":"output_done","operation_id":OP,"output_id":1,"final_samples":960
        }));
        let output = worker.playback.active().unwrap();
        assert_eq!(output.count, 960);
        assert!(output.done);
        assert!(worker.media.as_ref().unwrap().is_ready());
        assert!(!worker.snapshot.lock().ptt_pressed);
    }

    #[test]
    fn v3_output_burst_drains_through_the_bounded_device_queue() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        let frame = STANDARD.encode([1u8; 960]);
        let total = crate::media_policy::OUTPUT_CAP + 960;
        for start in (0..total).step_by(480) {
            worker.receive(json!({
                "type":"output_audio","operation_id":OP,"output_id":1,
                "start_sample":start,"pcm_base64":frame,
            }));
        }
        worker.receive(json!({
            "type":"output_done","operation_id":OP,"output_id":1,"final_samples":total,
        }));
        let output = worker.playback.active().unwrap();
        assert_eq!(output.count, crate::media_policy::OUTPUT_CAP);
        assert!(!output.done);
        assert_eq!(worker.playback.buffered_samples(), 960);
        worker.media.as_mut().unwrap().test_drain_output(4_000);
        worker.last_progress = Instant::now() - Duration::from_millis(50);
        worker.poll_media();
        worker.pump_v3_playback();
        let output = worker.playback.active().unwrap();
        assert_eq!(output.count, total);
        assert!(output.done);
        assert!(worker.playback.buffered_samples() == 0);
        assert!(worker.media.as_ref().unwrap().is_ready());
    }

    #[test]
    fn v3_interruption_reports_only_played_audio_and_discards_the_backlog() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        let frame = STANDARD.encode([1u8; 960]);
        let total = crate::media_policy::OUTPUT_CAP + 480;
        for start in (0..total).step_by(480) {
            worker.receive(json!({
                "type":"output_audio","operation_id":OP,"output_id":1,
                "start_sample":start,"pcm_base64":frame,
            }));
        }
        assert_eq!(worker.playback.buffered_samples(), 480);
        worker.media.as_mut().unwrap().test_drain_output(4_000);
        worker.last_progress = Instant::now() - Duration::from_millis(50);
        worker.poll_media();
        let played = worker.playback.active().unwrap().played;
        assert!(played > 0 && played < total);
        take_v3_wire(&mut worker);

        worker.press_v3().unwrap();
        worker.receive(json!({
            "type":"output_audio","operation_id":OP,"output_id":1,
            "start_sample":total,"pcm_base64":frame,
        }));
        let messages = take_v3_wire(&mut worker);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["type"], "utterance_start");
        assert_eq!(
            messages[0]["interruption"],
            json!({"kind":"position_estimated","output_id":1,"played_samples":played})
        );
        assert!(worker.playback.active().is_none());
        assert!(worker.playback.buffered_samples() == 0);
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
    fn detach_closes_remote_socket_without_ending_the_conversation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("detach-fixture"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (reply, result) = oneshot::channel();
        transport.send(Command::Start(reply)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().unwrap().operation_active);

        transport.detach();

        let mut line = String::new();
        while peer.read_line(&mut line).unwrap() != 0 {
            let message: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(message["type"], "heartbeat");
            line.clear();
        }
        assert!(transport.cleanup_complete());
        assert!(!state.lock().operation_active);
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

    // Publication inventory: hello/readiness and outcomes via actual peers;
    // status and media fault/recovery via Worker; cleanup via join failure.
    #[test]
    fn owned_cleanup_before_begin_retires_reservation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (cleanup, done) = oneshot::channel();
        worker.owned.lock().find(&token).unwrap().cleanup = Some(cleanup);
        worker.process_owned_cleanup();
        assert!(done.blocking_recv().unwrap().is_ok());
        let (begin, result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token, begin));
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(worker.input.pending().is_none());
        assert!(!worker.input.holding());
    }

    #[test]
    fn cleanup_ingress_before_begin_claim_prevents_dispatch() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-ingress-race"));
        let transport = Arc::new(ClientTransport::spawn(
            Endpoint::Tcp(listener.local_addr().unwrap()),
            state.clone(),
        ));
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start, result) = oneshot::channel();
        transport.send(Command::Start(start)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let (reserve, result) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let token = result.blocking_recv().unwrap().unwrap();
        let (entered, waiting) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        transport.owned.lock().begin_gate = Some((entered, proceed));
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        resume.send(()).unwrap();
        assert!(done.blocking_recv().unwrap().is_ok());
        assert!(result.blocking_recv().unwrap().is_err());
        let (inspect, media) = oneshot::channel();
        transport.send(Command::InspectMedia(inspect)).unwrap();
        let media = media.blocking_recv().unwrap();
        assert_eq!(media["capturing"], false);
        assert_eq!(media["desired_hold"], false);
        peer.get_mut()
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        loop {
            let mut line = String::new();
            match peer.read_line(&mut line) {
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break
                }
                Ok(0) => panic!("peer closed before admission"),
                Ok(_) => assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap()["type"],
                    "heartbeat"
                ),
                Err(error) => panic!("peer read failed: {error}"),
            }
        }
        peer.get_mut()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (reserve, result) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let token = result.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let press = read(&mut peer, "ptt_press");
        let (entered, waiting) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        transport.owned.lock().reply_gate = Some((entered, proceed));
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        resume.send(()).unwrap();
        assert!(result.blocking_recv().unwrap().is_err());
        let release = read(&mut peer, "ptt_release");
        send(
            &mut peer,
            json!({"type":"reply","request_id":release["request_id"],"result":"invalid","operation_id":null,"reason":"input_invalid"}),
        );
        assert!(done.blocking_recv().unwrap().is_ok());
        let (inspect, media) = oneshot::channel();
        transport.send(Command::InspectMedia(inspect)).unwrap();
        let media = media.blocking_recv().unwrap();
        assert_eq!(media["capturing"], false);
        assert_eq!(transport.owned.lock().capture_admissions, 0);
        // A cleanup call must return while the worker is paused after its claim.
        for reply_claim in [false, true] {
            let other = if reply_claim {
                let (reserve, result) = oneshot::channel();
                transport
                    .send(Command::OwnedReserve(OwnedEffectKind::Start, reserve))
                    .unwrap();
                Some(result.blocking_recv().unwrap().unwrap())
            } else {
                None
            };
            let (reserve, result) = oneshot::channel();
            transport
                .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
                .unwrap();
            let token = result.blocking_recv().unwrap().unwrap();
            let (entered, waiting) = mpsc::channel();
            let (resume, proceed) = mpsc::channel();
            if reply_claim {
                transport.owned.lock().claimed_reply_gate = Some((entered, proceed));
            } else {
                transport.owned.lock().claimed_begin_gate = Some((entered, proceed));
            }
            let (begin, result) = oneshot::channel();
            transport
                .send(Command::OwnedBegin(token.clone(), begin))
                .unwrap();
            let other_done = if reply_claim {
                let press = read(&mut peer, "ptt_press");
                let (pre_entered, pre_waiting) = mpsc::channel();
                let (pre_resume, pre_proceed) = mpsc::channel();
                transport.owned.lock().reply_gate = Some((pre_entered, pre_proceed));
                send(
                    &mut peer,
                    json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
                );
                pre_waiting.recv_timeout(Duration::from_secs(3)).unwrap();
                let (cleanup, done) = oneshot::channel();
                transport.cleanup_owned(other.as_ref().unwrap(), cleanup);
                pre_resume.send(()).unwrap();
                Some(done)
            } else {
                None
            };
            waiting.recv_timeout(Duration::from_secs(3)).unwrap();
            let (cleanup, done) = oneshot::channel();
            let (returned, observed) = mpsc::channel();
            let sender = transport.clone();
            let thread = thread::spawn(move || {
                sender.cleanup_owned(&token, cleanup);
                returned.send(()).unwrap();
            });
            let returned_before_resume = observed.recv_timeout(Duration::from_secs(1)).is_ok();
            resume.send(()).unwrap();
            thread.join().unwrap();
            assert!(
                returned_before_resume,
                "cleanup ingress blocked behind worker work"
            );
            if reply_claim {
                assert!(result.blocking_recv().unwrap().is_ok());
                assert_eq!(transport.owned.lock().capture_admissions, 1);
                let release = read(&mut peer, "ptt_release");
                send(
                    &mut peer,
                    json!({"type":"reply","request_id":release["request_id"],"result":"invalid","operation_id":null,"reason":"input_invalid"}),
                );
            } else {
                assert!(result.blocking_recv().unwrap().is_err());
            }
            assert!(done.blocking_recv().unwrap().is_ok());
            if let Some(other_done) = other_done {
                assert!(other_done.blocking_recv().unwrap().is_ok());
            }
        }
        transport.stop();
    }

    #[test]
    fn cleanup_wins_start_reply_claim_without_false_success() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-start-reply-race"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (reserve, result) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Start, reserve))
            .unwrap();
        let token = result.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let start = read(&mut peer, "start");
        let (entered, waiting) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        transport.owned.lock().reply_gate = Some((entered, proceed));
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        resume.send(()).unwrap();
        assert!(result.blocking_recv().unwrap().is_err());
        let end = read(&mut peer, "end");
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        assert!(done.blocking_recv().unwrap().is_ok());
        assert!(!state.lock().clone().operation_active);
        transport.stop();
    }

    #[test]
    fn worker_unwind_fails_owned_waiters_and_keeps_failure() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, begun) = oneshot::channel();
        worker.command(Command::OwnedBegin(token.clone(), begin));
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: worker.urgent_end.clone(),
            stopped: worker.stopped.clone(),
            join: Mutex::new(None),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: worker.snapshot.clone(),
            owned: worker.owned.clone(),
        };
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        let thread = thread::spawn(move || {
            let _worker = worker;
            panic!("controlled worker unwind");
        });
        assert!(thread.join().is_err());
        assert!(begun.blocking_recv().unwrap().is_err());
        assert!(done.blocking_recv().unwrap().is_err());
        let (again, result) = oneshot::channel();
        transport.cleanup_owned(&token, again);
        assert!(result.blocking_recv().unwrap().is_err());
    }

    #[test]
    fn explicit_end_confirms_queued_owned_press_cleanup() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        worker.write();
        let _ = read(&mut peer, "start");
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, begun) = oneshot::channel();
        worker.command(Command::OwnedBegin(token.clone(), begin));
        worker.write();
        let press = read(&mut peer, "ptt_press");
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        worker.read();
        worker.process_owned_cleanup();
        assert!(begun.blocking_recv().unwrap().is_ok());
        let (cleanup, mut done) = oneshot::channel();
        worker.owned.lock().find(&token).unwrap().cleanup = Some(cleanup);
        worker.command(Command::End(None));
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        worker.write();
        let end = read(&mut peer, "end");
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(done.blocking_recv().unwrap().is_ok());
        assert!(!worker.snapshot.lock().clone().ptt_pressed);
        assert!(worker.operation.is_none());
    }

    #[test]
    fn simultaneous_owned_start_and_press_cleanup_share_confirmed_retirement() {
        const NEXT: &str = "abcdef0123456789abcdef0123456789";
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        worker.local_end();
        let (reserve, start_token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
        let start_token = start_token.blocking_recv().unwrap().unwrap();
        let (begin, begun) = oneshot::channel();
        worker.command(Command::OwnedBegin(start_token.clone(), begin));
        worker.write();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":NEXT,"reason":"operation_started"}),
        );
        worker.read();
        worker.process_owned_cleanup();
        assert!(begun.blocking_recv().unwrap().is_ok());
        let (reserve, press_token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reserve));
        let press_token = press_token.blocking_recv().unwrap().unwrap();
        let (begin, begun) = oneshot::channel();
        worker.command(Command::OwnedBegin(press_token.clone(), begin));
        worker.write();
        let press = read(&mut peer, "ptt_press");
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":NEXT,"reason":"input_admitted"}),
        );
        worker.read();
        worker.process_owned_cleanup();
        assert!(begun.blocking_recv().unwrap().is_ok());
        let (start_cleanup, start_done) = oneshot::channel();
        let (press_cleanup, mut press_done) = oneshot::channel();
        {
            let mut records = worker.owned.lock();
            records.find(&start_token).unwrap().cleanup = Some(start_cleanup);
            records.find(&press_token).unwrap().cleanup = Some(press_cleanup);
        }
        worker.process_owned_cleanup();
        assert!(matches!(
            press_done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        worker.write();
        let end = read(&mut peer, "end");
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        worker.read();
        assert!(press_done.blocking_recv().unwrap().is_ok());
        worker.process_owned_cleanup();
        assert!(start_done.blocking_recv().unwrap().is_ok());
    }

    #[test]
    fn owned_cleanup_admission_is_independent_of_full_command_queue() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Press, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        tx.try_send(Command::Stop).unwrap();
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            join: Mutex::new(None),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: worker.snapshot.clone(),
            owned: worker.owned.clone(),
        };
        assert!(transport.send(Command::Stop).is_err());
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        worker.process_owned_cleanup();
        assert!(done.blocking_recv().unwrap().is_ok());
    }

    #[test]
    fn owned_cleanup_reports_unconfirmed_physical_retirement() {
        const NEXT: &str = "abcdef0123456789abcdef0123456789";
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        worker.local_end();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token.clone(), begin));
        let id = worker.next_request;
        worker.reply(json!({"type":"reply","request_id":id,"result":"ok","operation_id":NEXT,"reason":"operation_started"}));
        worker.process_owned_cleanup();
        assert!(result.blocking_recv().unwrap().is_ok());
        worker
            .media
            .as_mut()
            .unwrap()
            .begin_output_test(NEXT, "1", 48_000)
            .unwrap();
        worker.media.as_mut().unwrap().test_fail_output_cleanup();
        let (cleanup, done) = oneshot::channel();
        worker.owned.lock().find(&token).unwrap().cleanup = Some(cleanup);
        worker.process_owned_cleanup();
        worker.process_owned_cleanup();
        assert!(done.blocking_recv().unwrap().is_err());
        assert!(worker.media.is_some());
        assert!(!worker.media.as_ref().unwrap().is_ready());
        assert!(matches!(
            worker.owned.lock().find(&token).unwrap().phase,
            OwnedPhase::Failed { .. }
        ));
        let (again, result) = oneshot::channel();
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: worker.urgent_end.clone(),
            stopped: worker.stopped.clone(),
            join: Mutex::new(None),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: worker.snapshot.clone(),
            owned: worker.owned.clone(),
        };
        transport.cleanup_owned(&token, again);
        assert!(result.blocking_recv().unwrap().is_err());
    }

    #[test]
    fn pending_owned_cleanup_cannot_escape_quarantined_worker() {
        const NEXT: &str = "abcdef0123456789abcdef0123456789";
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        worker.local_end();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token.clone(), begin));
        worker.write();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":NEXT,"reason":"operation_started"}),
        );
        worker.read();
        worker.process_owned_cleanup();
        assert!(result.blocking_recv().unwrap().is_ok());
        worker
            .media
            .as_mut()
            .unwrap()
            .begin_output_test(NEXT, "1", 48_000)
            .unwrap();
        worker.media.as_mut().unwrap().test_fail_output_cleanup();
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let failure = Arc::new(AtomicBool::new(false));
        let stopped = worker.stopped.clone();
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: worker.urgent_end.clone(),
            stopped: stopped.clone(),
            join: Mutex::new(None),
            cleanup_failed: failure.clone(),
            snapshot: worker.snapshot.clone(),
            owned: worker.owned.clone(),
        };
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        assert!(transport
            .owned
            .lock()
            .find(&token)
            .unwrap()
            .cleanup
            .is_some());
        stopped.store(true, Ordering::Release);
        let (release, held) = mpsc::channel();
        let worker_failure = failure.clone();
        let join = thread::spawn(move || {
            run_owned(&mut worker, &worker_failure, || {
                held.recv().unwrap();
            })
        });
        *transport.join.lock() = Some(join);
        assert!(done.blocking_recv().unwrap().is_err());
        let deadline = Instant::now() + Duration::from_secs(3);
        while !failure.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(!transport.cleanup_complete());
        assert!(transport.join.lock().is_some());
        let (start, _) = oneshot::channel();
        assert!(transport.send(Command::Start(start)).is_err());
        release.send(()).unwrap();
        transport.stop();
    }

    #[test]
    fn owned_begin_cannot_adopt_an_existing_operation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token, begin));
        assert!(result.blocking_recv().unwrap().is_err());
        assert_eq!(worker.operation.as_deref(), Some(OP));
        assert!(worker.snapshot.lock().clone().operation_active);
    }

    fn settled_owned_start_cleanup(rejected: bool) {
        const NEXT: &str = "abcdef0123456789abcdef0123456789";
        let (mut worker, mut peer) = transcript_worker();
        worker.local_end();
        let (reserve, token) = oneshot::channel();
        worker.command(Command::OwnedReserve(OwnedEffectKind::Start, reserve));
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token.clone(), begin));
        worker.write();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":NEXT,"reason":"operation_started"}),
        );
        worker.read();
        worker.process_owned_cleanup();
        assert!(result.blocking_recv().unwrap().is_ok());
        let (duplicate, duplicate_result) = oneshot::channel();
        worker.command(Command::OwnedBegin(token.clone(), duplicate));
        assert!(duplicate_result.blocking_recv().unwrap().is_err());
        let (cleanup, mut done) = oneshot::channel();
        worker.owned.lock().find(&token).unwrap().cleanup = Some(cleanup);
        worker.process_owned_cleanup();
        worker.write();
        let end = read(&mut peer, "end");
        assert_eq!(end["operation_id"], NEXT);
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":if rejected { "not_ready" } else { "ok" },"operation_id":null,"reason":if rejected { "cleanup_unconfirmed" } else { "operation_ended" }}),
        );
        worker.read();
        worker.process_owned_cleanup();
        assert_eq!(done.blocking_recv().unwrap().is_err(), rejected);
        if rejected {
            assert!(matches!(
                worker.owned.lock().find(&token).unwrap().phase,
                OwnedPhase::Failed { .. }
            ));
        }
    }

    #[test]
    fn settled_owned_start_waits_for_exact_end_confirmation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        settled_owned_start_cleanup(false);
        settled_owned_start_cleanup(true);
    }

    fn queued_owned_rotation(kind: OwnedEffectKind, settled: bool, after_auth: bool) {
        const NEXT: &str = "abcdef0123456789abcdef0123456789";
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-owned-rotation"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        if kind == OwnedEffectKind::Press {
            let (start, result) = oneshot::channel();
            transport.send(Command::Start(start)).unwrap();
            let request = read(&mut peer, "start");
            send(
                &mut peer,
                json!({"type":"reply","request_id":request["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
        }
        let (reserve, token) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(kind, reserve))
            .unwrap();
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let request = read(
            &mut peer,
            if kind == OwnedEffectKind::Start {
                "start"
            } else {
                "ptt_press"
            },
        );
        if settled {
            let reason = if kind == OwnedEffectKind::Start {
                "operation_started"
            } else {
                "input_admitted"
            };
            send(
                &mut peer,
                json!({"type":"reply","request_id":request["request_id"],"result":"ok","operation_id":OP,"reason":reason}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
        }
        let (duplicate, rejected) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), duplicate))
            .unwrap();
        assert!(rejected.blocking_recv().unwrap().is_err());
        assert!(transport.owned.lock().find(&token).is_some());
        transport.owned.lock().hold_priority = true;
        let (cleanup, done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        assert!(transport
            .owned
            .lock()
            .find(&token)
            .unwrap()
            .cleanup
            .is_some());
        drop(peer);
        let deadline = Instant::now() + Duration::from_secs(3);
        while state.lock().authorized {
            assert!(Instant::now() < deadline);
            thread::sleep(TICK);
        }
        assert!(done.blocking_recv().unwrap().is_ok());
        assert!(transport.owned.lock().find(&token).is_none());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut successor = BufReader::new(socket);
        let hello = read(&mut successor, "hello");
        let checkpoint = transport.owned.lock().priority_checks;
        if !after_auth {
            transport.owned.lock().hold_priority = false;
            let deadline = Instant::now() + Duration::from_secs(3);
            while transport.owned.lock().priority_checks == checkpoint {
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
            assert!(transport.owned.lock().find(&token).is_none());
        }
        let (inspect, media) = oneshot::channel();
        transport.send(Command::InspectMedia(inspect)).unwrap();
        let authenticating = media.blocking_recv().unwrap();
        assert_eq!(authenticating["capturing"], false);
        assert_eq!(authenticating["desired_hold"], false);
        assert_eq!(authenticating["end_fenced"], false);
        assert_eq!(authenticating["end_in_flight"], false);
        assert!(!state.lock().clone().authorized);
        assert!(!transport.urgent_end.load(Ordering::Acquire));
        successor
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut line = String::new();
        match successor.read_line(&mut line) {
            Ok(0) => panic!("authenticating successor disconnected"),
            Ok(_) => panic!("unexpected authenticating successor frame: {line}"),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(error) => panic!("authenticating successor read: {error}"),
        }
        successor
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        send(
            &mut successor,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut successor, "media_ready");
        send(
            &mut successor,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start, result) = oneshot::channel();
        transport.send(Command::Start(start)).unwrap();
        let start = read(&mut successor, "start");
        send(
            &mut successor,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":NEXT,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let (press, result) = oneshot::channel();
        transport.send(Command::Ptt(true, press)).unwrap();
        let press = read(&mut successor, "ptt_press");
        send(
            &mut successor,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":NEXT,"reason":"input_admitted"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        if after_auth {
            transport.owned.lock().hold_priority = false;
            let deadline = Instant::now() + Duration::from_secs(3);
            while transport.owned.lock().priority_checks == checkpoint {
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
        }
        thread::sleep(TICK * 3);
        assert!(state.lock().authorized);
        assert!(state.lock().clone().operation_active && state.lock().clone().ptt_pressed);
        let (inspect, media) = oneshot::channel();
        transport.send(Command::InspectMedia(inspect)).unwrap();
        let media = media.blocking_recv().unwrap();
        assert_eq!(media["capturing"], true);
        assert_eq!(media["desired_hold"], true);
        assert_eq!(media["end_fenced"], false);
        assert_eq!(media["end_in_flight"], false);
        assert!(transport.owned.lock().find(&token).is_none());
        assert!(!transport.urgent_end.load(Ordering::Acquire));
        successor
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_millis(150);
        while Instant::now() < deadline {
            let mut line = String::new();
            match successor.read_line(&mut line) {
                Ok(0) => panic!("successor disconnected"),
                Ok(_) => assert!(!matches!(
                    serde_json::from_str::<Value>(&line).unwrap()["type"].as_str(),
                    Some("end" | "ptt_release" | "input_audio")
                )),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break
                }
                Err(error) => panic!("successor read failed: {error}"),
            }
        }
        transport.stop();
    }

    #[test]
    fn queued_owned_cleanup_cannot_revoke_a_successor() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for kind in [OwnedEffectKind::Start, OwnedEffectKind::Press] {
            for settled in [false, true] {
                for after_auth in [false, true] {
                    queued_owned_rotation(kind, settled, after_auth);
                }
            }
        }
    }

    #[test]
    fn pending_owned_cleanup_does_not_follow_worker_replacement() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = listener.local_addr().unwrap();
        let old_state = snapshot(Path::new("old-worker"));
        let old = ClientTransport::spawn(Endpoint::Tcp(endpoint), old_state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&old_state);
        let (reserve, token) = oneshot::channel();
        old.send(Command::OwnedReserve(OwnedEffectKind::Start, reserve))
            .unwrap();
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, _result) = oneshot::channel();
        old.send(Command::OwnedBegin(token.clone(), begin)).unwrap();
        read(&mut peer, "start");
        old.owned.lock().hold_priority = true;
        let (cleanup, done) = oneshot::channel();
        old.cleanup_owned(&token, cleanup);
        assert!(old.owned.lock().find(&token).unwrap().cleanup.is_some());
        old.stop();
        assert!(done.blocking_recv().unwrap().is_ok());
        assert!(old.cleanup_complete());
        drop(peer);
        let new_state = snapshot(Path::new("new-worker"));
        let successor = ClientTransport::spawn(Endpoint::Tcp(endpoint), new_state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&new_state);
        let (start, result) = oneshot::channel();
        successor.send(Command::Start(start)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().unwrap().operation_active);
        let (stale, result) = oneshot::channel();
        successor.cleanup_owned(&token, stale);
        assert!(result.blocking_recv().unwrap().is_ok());
        thread::sleep(TICK * 3);
        assert!(new_state.lock().clone().operation_active);
        assert!(!successor.urgent_end.load(Ordering::Acquire));
        successor.stop();
    }

    #[test]
    fn owned_pending_start_cleanup_reaches_matching_peer() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-owned-cleanup"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (reserve, token) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Start, reserve))
            .unwrap();
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let start = read(&mut peer, "start");
        let (duplicate, rejected) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), duplicate))
            .unwrap();
        assert!(rejected.blocking_recv().unwrap().is_err());
        let (entered, held) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        transport.owned.lock().dispatch_gate = Some((entered, release));
        let (worker_entered, worker_held) = mpsc::channel();
        let (worker_resume, worker_release) = mpsc::channel();
        transport
            .send(Command::HoldWorker(worker_entered, worker_release))
            .unwrap();
        worker_held.recv_timeout(Duration::from_secs(3)).unwrap();
        for _ in 0..32 {
            let (reply, _) = oneshot::channel();
            transport.send(Command::Start(reply)).unwrap();
        }
        let (reply, _) = oneshot::channel();
        assert!(transport.send(Command::Start(reply)).is_err());
        let (cleanup, mut done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        worker_resume.send(()).unwrap();
        held.recv_timeout(Duration::from_secs(3)).unwrap();
        let (overlap, overlap_result) = oneshot::channel();
        transport.cleanup_owned(&token, overlap);
        assert!(overlap_result.blocking_recv().unwrap().is_err());
        resume.send(()).unwrap();
        let end = read(&mut peer, "end");
        assert_eq!(end["operation_id"], Value::Null);
        transport.mark_end();
        let (legacy, legacy_result) = oneshot::channel();
        transport.send(Command::End(Some(legacy))).unwrap();
        assert!(legacy_result.blocking_recv().unwrap().is_ok());
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"not_ready","operation_id":null,"reason":"start_cancelled"}),
        );
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(done.blocking_recv().unwrap().is_ok());
        assert!(!state.lock().clone().operation_active);
        assert!(!transport.urgent_end.load(Ordering::Acquire));
        let (new_start, new_result) = oneshot::channel();
        transport.send(Command::Start(new_start)).unwrap();
        let new_start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":new_start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(
            new_result
                .blocking_recv()
                .unwrap()
                .unwrap()
                .operation_active
        );
        let (stale, stale_done) = oneshot::channel();
        transport.cleanup_owned(&token, stale);
        assert!(stale_done.blocking_recv().unwrap().is_ok());
        thread::sleep(TICK * 3);
        assert!(state.lock().clone().operation_active);
        assert!(!transport.urgent_end.load(Ordering::Acquire));
        peer.get_mut()
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let mut line = String::new();
        if peer.read_line(&mut line).is_ok() && !line.is_empty() {
            assert_ne!(serde_json::from_str::<Value>(&line).unwrap()["type"], "end");
        }
        transport.stop();
    }

    #[test]
    fn spawned_worker_settled_owned_start_waits_for_exact_end() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-settled-owned-start"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (reserve, token) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Start, reserve))
            .unwrap();
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let (entered, waiting) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        transport.owned.lock().ending_gate = Some((entered, proceed));
        let (cleanup, mut done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        waiting.recv_timeout(Duration::from_secs(3)).unwrap();
        let (duplicate, mut duplicate_result) = oneshot::channel();
        transport.cleanup_owned(&token, duplicate);
        let error = duplicate_result.try_recv().unwrap().unwrap_err();
        assert!(error.message.contains("already pending"));
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        resume.send(()).unwrap();
        let end = read(&mut peer, "end");
        assert_eq!(end["operation_id"], OP);
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        send(
            &mut peer,
            json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
        );
        assert!(done.blocking_recv().unwrap().is_ok());
        transport.stop();
    }

    fn owned_press_cleanup(
        settled: bool,
        rejected: bool,
        fault: bool,
        recoverable: bool,
        stale: bool,
    ) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-owned-press"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start, result) = oneshot::channel();
        transport.send(Command::Start(start)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let (reserve, token) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let token = token.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let press = read(&mut peer, "ptt_press");
        let mut result = Some(result);
        if settled {
            send(
                &mut peer,
                json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
            );
            assert!(result.take().unwrap().blocking_recv().unwrap().is_ok());
            if rejected {
                transport
                    .send(Command::InjectSamples(vec![0.1; 960]))
                    .unwrap();
                let _audio = read(&mut peer, "input_audio");
            }
        }
        if !settled {
            let (legacy, legacy_result) = oneshot::channel();
            transport.send(Command::Ptt(false, legacy)).unwrap();
            assert!(legacy_result.blocking_recv().unwrap().is_ok());
        }
        if fault {
            let (entered, waiting) = mpsc::channel();
            let (resume, proceed) = mpsc::channel();
            transport.owned.lock().scoped_release_gate = Some((entered, proceed));
            let (cleanup, first) = oneshot::channel();
            transport.cleanup_owned(&token, cleanup);
            waiting.recv_timeout(Duration::from_secs(3)).unwrap();
            let (overlap, duplicate) = oneshot::channel();
            transport.cleanup_owned(&token, overlap);
            let error = duplicate.blocking_recv().unwrap().unwrap_err();
            assert!(error.message.contains("already pending"));
            transport.owned.lock().scoped_release_fault = true;
            resume.send(()).unwrap();
            assert!(first.blocking_recv().unwrap().is_err());
            assert!(matches!(
                transport.owned.lock().find(&token).unwrap().phase,
                OwnedPhase::Failed { .. }
            ));
            let (cleanup, again) = oneshot::channel();
            transport.cleanup_owned(&token, cleanup);
            assert!(again.blocking_recv().unwrap().is_err());
            transport.stop();
            return;
        }
        if recoverable {
            let (entered, waiting) = mpsc::channel();
            let (resume, proceed) = mpsc::channel();
            transport.owned.lock().abort_gate = Some((entered, proceed));
            transport.send(Command::AbortInputForTest).unwrap();
            waiting.recv_timeout(Duration::from_secs(3)).unwrap();
            let (cleanup, mut result) = oneshot::channel();
            transport.cleanup_owned(&token, cleanup);
            resume.send(()).unwrap();
            let abort = read(&mut peer, "input_abort");
            assert!(matches!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            let (duplicate, duplicate_result) = oneshot::channel();
            transport.cleanup_owned(&token, duplicate);
            let error = duplicate_result.blocking_recv().unwrap().unwrap_err();
            assert!(error.message.contains("already pending"));
            if stale {
                send(
                    &mut peer,
                    json!({"type":"reply","request_id":abort["request_id"],"result":"stale","operation_id":null,"reason":"input_stale"}),
                );
                let deadline = Instant::now() + Duration::from_secs(1);
                loop {
                    match result.try_recv() {
                        Ok(value) => {
                            assert!(value.is_err());
                            break;
                        }
                        Err(oneshot::error::TryRecvError::Empty) if Instant::now() < deadline => {
                            thread::sleep(TICK)
                        }
                        other => panic!("cleanup did not fail: {other:?}"),
                    }
                }
                assert!(matches!(
                    transport.owned.lock().find(&token).unwrap().phase,
                    OwnedPhase::Failed { .. }
                ));
            }
            send(
                &mut peer,
                json!({"type":"input_aborted","operation_id":OP,"utterance_id":press["utterance_id"],"reason":"INPUT_TIMEOUT"}),
            );
            if !stale {
                assert!(result.blocking_recv().unwrap().is_ok());
            }
            let readiness = read(&mut peer, "media_ready");
            send(
                &mut peer,
                json!({"type":"reply","request_id":readiness["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
            );
            let deadline = Instant::now() + Duration::from_secs(3);
            while transport.owned.lock().find(&token).is_some() {
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
            thread::sleep(Duration::from_millis(2200));
            assert!(state.lock().clone().service_ready);
            if !stale {
                send(
                    &mut peer,
                    json!({"type":"reply","request_id":abort["request_id"],"result":"stale","operation_id":null,"reason":"input_stale"}),
                );
            }
            let (stale, result) = oneshot::channel();
            transport.cleanup_owned(&token, stale);
            assert!(result.blocking_recv().unwrap().is_ok());
            let (end, result) = oneshot::channel();
            transport.mark_end();
            transport.send(Command::End(Some(end))).unwrap();
            let end = read(&mut peer, "end");
            send(
                &mut peer,
                json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":null,"reason":"operation_ended"}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
            let mut ready = false;
            while !ready {
                let mut line = String::new();
                assert!(peer.read_line(&mut line).unwrap() > 0);
                let frame: Value = serde_json::from_str(&line).unwrap();
                match frame["type"].as_str() {
                    Some("outcomes") => send(
                        &mut peer,
                        json!({"type":"outcomes_snapshot","request_id":frame["request_id"],"operation_id":OP,"retention":"not_retained","records":[]}),
                    ),
                    Some("media_ready") => {
                        send(
                            &mut peer,
                            json!({"type":"reply","request_id":frame["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
                        );
                        ready = true;
                    }
                    Some("heartbeat") => {}
                    other => panic!("unexpected recovery frame {other:?}"),
                }
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            while !state.lock().clone().input_ready {
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
            let (start, result) = oneshot::channel();
            transport.send(Command::Start(start)).unwrap();
            let start = read(&mut peer, "start");
            const NEXT: &str = "abcdef0123456789abcdef0123456789";
            send(
                &mut peer,
                json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":NEXT,"reason":"operation_started"}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
            let (reserve, result) = oneshot::channel();
            transport
                .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
                .unwrap();
            let next = result.blocking_recv().unwrap().unwrap();
            let (begin, result) = oneshot::channel();
            transport.send(Command::OwnedBegin(next, begin)).unwrap();
            let press = read(&mut peer, "ptt_press");
            send(
                &mut peer,
                json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":NEXT,"reason":"input_admitted"}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
            assert!(state.lock().clone().ptt_pressed);
            transport.stop();
            return;
        }
        let (duplicate, duplicate_result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), duplicate))
            .unwrap();
        assert!(duplicate_result.blocking_recv().unwrap().is_err());
        let gate = if settled && !rejected {
            let (entered, waiting) = mpsc::channel();
            let (resume, proceed) = mpsc::channel();
            transport.owned.lock().scoped_release_gate = Some((entered, proceed));
            Some((waiting, resume))
        } else {
            None
        };
        let (cleanup, mut done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        if let Some((waiting, resume)) = gate {
            waiting.recv_timeout(Duration::from_secs(3)).unwrap();
            let (overlap, result) = oneshot::channel();
            transport.cleanup_owned(&token, overlap);
            assert!(result
                .blocking_recv()
                .unwrap()
                .unwrap_err()
                .message
                .contains("already pending"));
            resume.send(()).unwrap();
        }
        if !settled {
            let (legacy, legacy_result) = oneshot::channel();
            transport.send(Command::Ptt(true, legacy)).unwrap();
            assert!(legacy_result.blocking_recv().unwrap().is_ok());
        }
        thread::sleep(TICK * 3);
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        if let Some(result) = result {
            send(
                &mut peer,
                json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
            );
            assert!(result.blocking_recv().unwrap().is_err());
        }
        if !settled {
            let (inspect, media) = oneshot::channel();
            transport.send(Command::InspectMedia(inspect)).unwrap();
            let media = media.blocking_recv().unwrap();
            assert_eq!(media["capturing"], false);
            assert_eq!(media["desired_hold"], false);
        }
        let release = loop {
            let mut line = String::new();
            assert!(peer.read_line(&mut line).unwrap() > 0);
            let value: Value = serde_json::from_str(&line).unwrap();
            match value["type"].as_str() {
                Some("ptt_release") => break value,
                Some("input_audio" | "heartbeat") => {}
                other => panic!("unexpected input frame {other:?}"),
            }
        };
        assert_eq!(release["operation_id"], OP);
        assert_eq!(release["utterance_id"], press["utterance_id"]);
        let (legacy, legacy_result) = oneshot::channel();
        transport.send(Command::Ptt(false, legacy)).unwrap();
        assert!(legacy_result.blocking_recv().unwrap().is_ok());
        assert!(matches!(
            done.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        send(
            &mut peer,
            json!({"type":"reply","request_id":release["request_id"],"result":"invalid","operation_id":null,"reason":"input_invalid"}),
        );
        assert_eq!(done.blocking_recv().unwrap().is_err(), rejected);
        assert!(!state.lock().clone().ptt_pressed);
        if rejected {
            let deadline = Instant::now() + Duration::from_secs(3);
            while transport.owned.lock().find(&token).is_some() {
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
            let (again, result) = oneshot::channel();
            transport.cleanup_owned(&token, again);
            assert!(result.blocking_recv().unwrap().is_ok());
            transport.stop();
            return;
        }
        let (reserve, next_token) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let next_token = next_token.blocking_recv().unwrap().unwrap();
        assert_ne!(next_token, token);
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(next_token, begin))
            .unwrap();
        let next_press = read(&mut peer, "ptt_press");
        assert_ne!(next_press["utterance_id"], press["utterance_id"]);
        send(
            &mut peer,
            json!({"type":"reply","request_id":next_press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let (stale, stale_done) = oneshot::channel();
        transport.cleanup_owned(&token, stale);
        assert!(stale_done.blocking_recv().unwrap().is_ok());
        thread::sleep(TICK * 3);
        assert!(state.lock().clone().ptt_pressed);
        assert!(!transport.urgent_end.load(Ordering::Acquire));
        transport.stop();
    }

    fn peer_abort_retires_owned_press_without_echo(fault: bool, pending: bool) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-peer-abort"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start, result) = oneshot::channel();
        transport.send(Command::Start(start)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let (reserve, result) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let token = result.blocking_recv().unwrap().unwrap();
        let (begin, result) = oneshot::channel();
        transport
            .send(Command::OwnedBegin(token.clone(), begin))
            .unwrap();
        let press = read(&mut peer, "ptt_press");
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(result.blocking_recv().unwrap().is_ok());
        let cleanup_result = if pending {
            let (cleanup, result) = oneshot::channel();
            transport.cleanup_owned(&token, cleanup);
            let release = read(&mut peer, "ptt_release");
            assert_eq!(release["utterance_id"], press["utterance_id"]);
            Some((result, release["request_id"].clone()))
        } else {
            None
        };
        let resume = if fault {
            let (entered, waiting) = mpsc::channel();
            let (resume, proceed) = mpsc::channel();
            transport
                .send(Command::HoldWorker(entered, proceed))
                .unwrap();
            waiting.recv_timeout(Duration::from_secs(3)).unwrap();
            transport.send(Command::FailInput).unwrap();
            Some(resume)
        } else {
            None
        };
        // The peer has already removed this input lease before emitting its event.
        send(
            &mut peer,
            json!({"type":"input_aborted","operation_id":OP,"utterance_id":press["utterance_id"],"reason":"INPUT_TIMEOUT"}),
        );
        if let Some(resume) = resume {
            resume.send(()).unwrap();
        }
        if let Some((result, request_id)) = cleanup_result {
            assert!(result.blocking_recv().unwrap().is_ok());
            // Rio reports input_invalid if the lease retired before this release.
            thread::sleep(Duration::from_millis(2200));
            assert!(state.lock().clone().service_ready);
            send(
                &mut peer,
                json!({"type":"reply","request_id":request_id,"result":"invalid","operation_id":null,"reason":"input_invalid"}),
            );
        }
        if fault {
            let deadline = Instant::now() + Duration::from_secs(3);
            while state.lock().clone().input_ready {
                assert!(Instant::now() < deadline);
                thread::sleep(TICK);
            }
            let (cleanup, result) = oneshot::channel();
            transport.cleanup_owned(&token, cleanup);
            assert!(result.blocking_recv().unwrap().is_err());
            assert!(transport.owned.lock().find(&token).is_some());
            transport.stop();
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while transport.owned.lock().find(&token).is_some() {
            assert!(
                Instant::now() < deadline,
                "peer-confirmed press remained owned"
            );
            thread::sleep(TICK);
        }
        let (cleanup, result) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        assert!(result.blocking_recv().unwrap().is_ok());
        let (reserve, result) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let mut next = result.blocking_recv().unwrap().unwrap();
        let mut press;
        let mut last_release = None;
        for _ in 0..if pending { MAX_CONTROL + 2 } else { 1 } {
            let (begin, result) = oneshot::channel();
            transport
                .send(Command::OwnedBegin(next.clone(), begin))
                .unwrap();
            press = read(&mut peer, "ptt_press");
            send(
                &mut peer,
                json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
            if !pending {
                break;
            }
            let (cleanup, done) = oneshot::channel();
            transport.cleanup_owned(&next, cleanup);
            let release = read(&mut peer, "ptt_release");
            last_release = Some(release["request_id"].clone());
            send(
                &mut peer,
                json!({"type":"input_aborted","operation_id":OP,"utterance_id":press["utterance_id"],"reason":"INPUT_TIMEOUT"}),
            );
            assert!(done.blocking_recv().unwrap().is_ok());
            let (reserve, result) = oneshot::channel();
            transport
                .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
                .unwrap();
            next = result.blocking_recv().unwrap().unwrap();
        }
        if let Some(id) = last_release {
            send(
                &mut peer,
                json!({"type":"reply","request_id":id,"result":"invalid","operation_id":null,"reason":"input_invalid"}),
            );
            let (begin, result) = oneshot::channel();
            transport.send(Command::OwnedBegin(next, begin)).unwrap();
            let press = read(&mut peer, "ptt_press");
            send(
                &mut peer,
                json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
            );
            assert!(result.blocking_recv().unwrap().is_ok());
        }
        transport.stop();
    }

    #[test]
    fn peer_abort_confirms_only_healthy_exact_press_retirement() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        peer_abort_retires_owned_press_without_echo(false, false);
        peer_abort_retires_owned_press_without_echo(false, true);
        peer_abort_retires_owned_press_without_echo(true, false);
    }

    #[test]
    fn stopped_unavailable_media_keeps_cleanup_pending_until_socket_retirement() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        let (cleanup, mut result) = oneshot::channel();
        worker.owned.lock().press = Some(OwnedEffect {
            token: "owned-press".into(),
            attempt: worker.attempt_id.clone(),
            request: Some(1),
            operation: Some(OP.into()),
            utterance: Some(1),
            cleanup: Some(cleanup),
            begin_wait: None,
            phase: OwnedPhase::Active,
            abort_request: None,
        });
        // Exercise the iOS disposition with an idle, synchronously stopped
        // fixture that stays unavailable for reuse.
        worker.owned.lock().stopped_but_unavailable = true;
        worker.command(Command::End(None));
        assert!(matches!(
            result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(!worker.snapshot.lock().input_ready);
        worker.disconnect("foreground retired");
        assert!(matches!(result.try_recv(), Ok(Ok(()))));
        assert!(worker.media.is_none());
    }

    #[test]
    fn shutdown_start_cleanup_waits_for_socket_retirement() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        let (cleanup, mut result) = oneshot::channel();
        worker.owned.lock().start = Some(OwnedEffect {
            token: "owned-start".into(),
            attempt: worker.attempt_id.clone(),
            request: Some(1),
            operation: Some(OP.into()),
            utterance: None,
            cleanup: None,
            begin_wait: None,
            phase: OwnedPhase::Active,
            abort_request: None,
        });
        let (entered, waiting) = mpsc::channel();
        let (resume, proceed) = mpsc::channel();
        worker.owned.lock().retirement_gate = Some((entered, proceed));
        let (tx, _rx) = mpsc::sync_channel(1);
        let (end_tx, _end_rx) = mpsc::sync_channel(1);
        let transport = ClientTransport {
            v3: false,
            tx,
            end_tx,
            urgent_end: worker.urgent_end.clone(),
            stopped: worker.stopped.clone(),
            join: Mutex::new(None),
            cleanup_failed: Arc::new(AtomicBool::new(false)),
            snapshot: worker.snapshot.clone(),
            owned: worker.owned.clone(),
        };
        let join = thread::spawn(move || {
            worker.stopped.store(true, Ordering::Release);
            worker.run();
        });
        assert!(waiting.recv_timeout(Duration::from_secs(3)).unwrap());
        transport.cleanup_owned("owned-start", cleanup);
        assert!(matches!(
            result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let (duplicate, duplicate_result) = oneshot::channel();
        transport.cleanup_owned("owned-start", duplicate);
        let error = duplicate_result.blocking_recv().unwrap().unwrap_err();
        assert!(error.message.contains("already pending"));
        let (unrelated, unrelated_result) = oneshot::channel();
        transport.cleanup_owned("unrelated", unrelated);
        assert!(unrelated_result.blocking_recv().unwrap().is_ok());
        transport.owned.lock().press = Some(OwnedEffect {
            token: "unused".into(),
            attempt: "attempt".into(),
            request: None,
            operation: None,
            utterance: None,
            cleanup: None,
            begin_wait: None,
            phase: OwnedPhase::Reserved,
            abort_request: None,
        });
        for dispatching in [false, true] {
            if dispatching {
                transport.owned.lock().press.as_mut().unwrap().phase = OwnedPhase::Dispatching;
            }
            let (unused, unused_result) = oneshot::channel();
            transport.cleanup_owned("unused", unused);
            let error = unused_result.blocking_recv().unwrap().unwrap_err();
            assert!(error.message.contains("not confirmed"));
        }
        assert!(matches!(
            result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        resume.send(()).unwrap();
        assert!(result.blocking_recv().unwrap().is_ok());
        join.join().unwrap();
        let mut line = String::new();
        assert_eq!(peer.read_line(&mut line).unwrap(), 0);
    }

    #[test]
    fn peer_status_retirement_confirms_pending_abort_without_socket_close() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        let (cleanup, mut result) = oneshot::channel();
        worker.input.admit(1);
        worker.owned.lock().press = Some(OwnedEffect {
            token: "owned".into(),
            attempt: worker.attempt_id.clone(),
            request: Some(1),
            operation: Some(OP.into()),
            utterance: Some(1),
            cleanup: Some(cleanup),
            begin_wait: None,
            phase: OwnedPhase::Active,
            abort_request: None,
        });
        worker.abort_input("held PTT expired");
        worker.receive(json!({"type":"status","mode":"training","core":"not_applicable","provider":"unavailable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}));
        assert!(matches!(result.try_recv(), Ok(Ok(()))));
        assert!(worker.socket.is_some());
    }

    #[test]
    fn local_abort_event_before_reply_keeps_exact_cleanup_pending() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, mut peer) = transcript_worker();
        worker.write();
        read(&mut peer, "start");
        let (cleanup, mut result) = oneshot::channel();
        worker.input.admit(1);
        worker.owned.lock().press = Some(OwnedEffect {
            token: "owned".into(),
            attempt: worker.attempt_id.clone(),
            request: Some(1),
            operation: Some(OP.into()),
            utterance: Some(1),
            cleanup: Some(cleanup),
            begin_wait: None,
            phase: OwnedPhase::Active,
            abort_request: None,
        });
        worker.abort_input("held PTT expired");
        worker.write();
        let abort = read(&mut peer, "input_abort");
        let id = abort["request_id"].as_i64().unwrap() as i32;
        send(
            &mut peer,
            json!({"type":"input_aborted","operation_id":OP,"utterance_id":1,"reason":"INPUT_ABORTED"}),
        );
        worker.read();
        assert!(
            worker.pending.contains_key(&id),
            "exact reply must remain live"
        );
        assert!(matches!(
            result.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        send(
            &mut peer,
            json!({"type":"reply","request_id":id,"result":"ok","operation_id":OP,"reason":"input_aborted"}),
        );
        worker.read();
        assert!(matches!(result.try_recv(), Ok(Ok(()))));
    }

    #[test]
    fn abort_cleanup_waits_for_stream_retirement_on_deadline_and_shutdown() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for shutdown in [false, true] {
            let (mut worker, mut peer) = transcript_worker();
            let (cleanup, mut result) = oneshot::channel();
            worker.input.admit(1);
            worker.owned.lock().press = Some(OwnedEffect {
                token: "owned".into(),
                attempt: worker.attempt_id.clone(),
                request: Some(1),
                operation: Some(OP.into()),
                utterance: Some(1),
                cleanup: Some(cleanup),
                begin_wait: None,
                phase: OwnedPhase::Active,
                abort_request: None,
            });
            worker.abort_input("held PTT expired");
            let id = worker
                .owned
                .lock()
                .press
                .as_ref()
                .unwrap()
                .abort_request
                .unwrap();
            worker.pending.get_mut(&id).unwrap().deadline = Instant::now() - TICK;
            let (entered, waiting) = mpsc::channel();
            let (resume, proceed) = mpsc::channel();
            worker.owned.lock().retirement_gate = Some((entered, proceed));
            let join = thread::spawn(move || {
                if shutdown {
                    worker.stopped.store(true, Ordering::Release);
                    worker.run();
                } else {
                    worker.check_deadlines();
                }
            });
            assert!(waiting.recv_timeout(Duration::from_secs(3)).unwrap());
            assert!(matches!(
                result.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            resume.send(()).unwrap();
            let cleanup = result.blocking_recv().unwrap();
            if shutdown {
                assert!(cleanup.is_ok());
            } else {
                assert!(cleanup.unwrap_err().message.contains("deadline expired"));
            }
            join.join().unwrap();
            let mut line = String::new();
            assert_eq!(peer.read_line(&mut line).unwrap(), 0);
        }
    }

    #[test]
    fn legacy_timeout_does_not_claim_unused_owned_reservation() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let state = snapshot(Path::new("tcp-legacy-timeout-unused-reservation"));
        let transport =
            ClientTransport::spawn(Endpoint::Tcp(listener.local_addr().unwrap()), state.clone());
        let (socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut peer = BufReader::new(socket);
        let hello = read(&mut peer, "hello");
        send(
            &mut peer,
            json!({"type":"hello_reply","version":2,"mode":"general","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        let ready = read(&mut peer, "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"media_updated"}),
        );
        wait_ready(&state);
        let (start, done) = oneshot::channel();
        transport.send(Command::Start(start)).unwrap();
        let start = read(&mut peer, "start");
        send(
            &mut peer,
            json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":OP,"reason":"operation_started"}),
        );
        assert!(done.blocking_recv().unwrap().is_ok());
        let (press, done) = oneshot::channel();
        transport.send(Command::Ptt(true, press)).unwrap();
        let press = read(&mut peer, "ptt_press");
        send(
            &mut peer,
            json!({"type":"reply","request_id":press["request_id"],"result":"ok","operation_id":OP,"reason":"input_admitted"}),
        );
        assert!(done.blocking_recv().unwrap().is_ok());
        let (reserve, done) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        let token = done.blocking_recv().unwrap().unwrap();
        transport.send(Command::AbortInputForTest).unwrap();
        let abort = read(&mut peer, "input_abort");
        send(
            &mut peer,
            json!({"type":"reply","request_id":abort["request_id"],"result":"ok","operation_id":OP,"reason":"input_aborted"}),
        );
        let (cleanup, mut done) = oneshot::channel();
        transport.cleanup_owned(&token, cleanup);
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            match done.try_recv() {
                Ok(value) => {
                    assert!(value.is_ok());
                    break;
                }
                Err(oneshot::error::TryRecvError::Empty) if Instant::now() < deadline => {
                    thread::sleep(TICK)
                }
                other => panic!("unused cleanup did not settle: {other:?}"),
            }
        }
        let (reserve, done) = oneshot::channel();
        transport
            .send(Command::OwnedReserve(OwnedEffectKind::Press, reserve))
            .unwrap();
        assert!(done.blocking_recv().unwrap().is_ok());
        transport.stop();
    }

    #[test]
    fn owned_pending_and_settled_press_release_match_peer() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        owned_press_cleanup(false, false, false, false, false);
        owned_press_cleanup(true, false, false, false, false);
        owned_press_cleanup(true, true, false, false, false);
        owned_press_cleanup(true, false, true, false, false);
        owned_press_cleanup(true, false, false, true, false);
        owned_press_cleanup(true, false, false, true, true);
    }

    #[test]
    fn abort_dispatch_failure_settles_cleanup_and_quarantines_owner() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        worker.input.admit(1);
        let (cleanup, mut result) = oneshot::channel();
        worker.owned.lock().press = Some(OwnedEffect {
            token: "owned".into(),
            attempt: worker.attempt_id.clone(),
            request: Some(1),
            operation: Some(OP.into()),
            utterance: Some(1),
            cleanup: Some(cleanup),
            begin_wait: None,
            phase: OwnedPhase::Active,
            abort_request: None,
        });
        while worker.pending.len() < MAX_CONTROL {
            worker
                .issue("outcomes", json!({"operation_id":OP}), None)
                .unwrap();
        }
        worker.abort_input("held PTT expired");
        assert!(matches!(result.try_recv(), Ok(Err(_))));
        assert!(matches!(
            worker.owned.lock().press.as_ref().unwrap().phase,
            OwnedPhase::Failed { .. }
        ));
        assert!(!worker.pending.values().any(|p| p.kind == "input_abort"));
    }

    #[test]
    fn legacy_peer_abort_keeps_existing_readiness_and_pending_rules() {
        let _media_guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let (mut worker, _peer) = transcript_worker();
        worker.input.admit(1);
        worker.receive(json!({"type":"input_aborted","operation_id":OP,"utterance_id":1,"reason":"INPUT_TIMEOUT"}));
        assert!(!worker.ready_sent);
        assert!(worker
            .pending
            .values()
            .any(|pending| pending.kind == "input_abort"));
        let (mut worker, _peer) = transcript_worker();
        worker.input.request(42);
        worker.next_utterance = 1;
        worker.receive(json!({"type":"input_aborted","operation_id":OP,"utterance_id":1,"reason":"INPUT_TIMEOUT"}));
        assert!(!worker.hello);
        assert!(worker.decoder.is_none());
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
            "training_voice_unavailable",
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
                "training_voice_unavailable" => "RIO_TRAINING_SWIFT_DIR",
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
        assert!(worker.input.pending().is_some());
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
        let request = worker.input.pending().unwrap();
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
            let request = worker.input.pending().unwrap();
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
        let request = worker.input.pending().unwrap();
        send(
            &mut peer,
            json!({"type":"reply","request_id":request,"result":"ok",
            "operation_id":"1123456789abcdef0123456789abcdef","reason":"input_admitted"}),
        );
        worker.read();
        assert!(rx.blocking_recv().unwrap().is_err());
        assert!(worker.socket.is_none());
        assert!(worker.operation.is_none());
        assert!(worker.input.pending().is_none());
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
            ("training_voice_unavailable", "Kokoro"),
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
    fn activity_playback_failure_guidance_uses_native_activity_state() {
        let source = snapshot(Path::new("/private/tmp/unused.sock"));
        let mut snapshot = source.lock();
        let reason = "activity_playback_unavailable";
        assert!(activity_recovery_guidance(reason, &snapshot)
            .unwrap()
            .contains("Activity playback unavailable"));
        snapshot.shared_activity = Some(kiki_desktop_contracts::activity::Snapshot {
            activity_revision: 1,
            state_revision: 2,
            selection: None,
            unavailable_client_activity: Some("flight_training".into()),
            cores: Vec::new(),
        });
        assert!(activity_recovery_guidance(reason, &snapshot)
            .unwrap()
            .contains("Kokoro"));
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
        for (failure, expected) in [
            ("training_voice_unavailable", "Kokoro"),
            ("TRAINING_ROLE_VOICE_UNAVAILABLE", "MLX Audio"),
        ] {
            for reason in [failure, "heartbeat", "provider_changed"] {
                worker.receive(
                    json!({"type":"status","mode":"training","core":"not_applicable",
                    "provider":"unavailable","operation_id":null,"input_active":false,
                    "output_active":false,"reason":reason}),
                );
                assert!(state.lock().recovery.contains(expected));
                assert!(!state.lock().operation_active);
                assert!(!state.lock().ptt_pressed);
            }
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
                    confirmation_reply: None,
                    restart: None,
                    requested_ready: None,
                    empty_release,
                    sent: false,
                    operation_id: None,
                    utterance_id: None,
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
        worker.input.admit(1);
        worker.input.begin_upload(1);
        worker.input.buffer(vec![vec![1; 480]; 64], false).unwrap();
        // Saturate the socket's bounded pending media. Capture must fail
        // explicitly when its next handoff cannot fit; never commit a gap.
        let audio = json!({"type":"input_audio","operation_id":OP,"utterance_id":1,
            "start_sample":0,"pcm_base64":STANDARD.encode([0u8; 960])});
        while worker.queue(audio.clone(), true).is_ok() {}
        worker.pump_upload();
        assert_eq!(worker.input.queued_frames(), 64);
        worker
            .media
            .as_ref()
            .unwrap()
            .test_capture_samples(&[0.25; 480]);
        let deadline = Instant::now() + Duration::from_secs(2);
        while worker.input.pressed().is_some() && Instant::now() < deadline {
            worker.pump_upload();
            thread::sleep(Duration::from_millis(1));
        }
        assert!(worker.input.pressed().is_none());
        assert!(worker.input.utterance().is_none());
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
                confirmation_reply: None,
                restart: None,
                requested_ready: None,
                empty_release: false,
                sent: false,
                operation_id: None,
                utterance_id: None,
            },
        );
        worker.check_deadlines();
        assert!(result.blocking_recv().unwrap().is_err());
        assert!(state.lock().recovery.contains("deadline"));
        assert!(worker.decoder.is_none());
    }

    #[test]
    fn training_start_allows_drain_and_setup_budgets() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        let assert_start_timeout = |worker: &mut Worker, seconds| {
            let before = Instant::now();
            let id = worker.issue("start", json!({}), None).unwrap();
            let after = Instant::now();
            let deadline = worker.pending.remove(&id).unwrap().deadline;
            let timeout = Duration::from_secs(seconds);
            assert!((before + timeout..=after + timeout).contains(&deadline));
        };
        for (mode, seconds) in [
            (ConversationMode::Training, 42),
            (ConversationMode::General, 12),
            (ConversationMode::Dcs, 12),
        ] {
            worker.mode = Some(mode);
            assert_start_timeout(&mut worker, seconds);
        }

        worker.shared_stream = true;
        worker.activities =
            ActivityClient::from_hello(true, &json!({"optional_features":[activity::FEATURE]}));
        worker.receive(
            json!({"type":"conversation_snapshot","conversation_id":OP,"seq":"0",
            "state":{"operation_id":null,"activity":null},"history_truncated":false}),
        );
        worker.receive(json!({"type":"conversation_ready","conversation_id":OP,"seq":"0"}));
        worker.receive(
            json!({"type":"activity_state","conversation_id":OP,"activity_revision":"1",
            "state_revision":"1","selection":{"activity":"flight_training"},"cores":[]}),
        );
        worker.mode = Some(ConversationMode::General);
        assert_start_timeout(&mut worker, 42);

        worker.endpoint = Endpoint::Tcp("127.0.0.1:1".parse().unwrap());
        worker.mode = Some(ConversationMode::Training);
        assert_start_timeout(&mut worker, 12);
    }

    #[test]
    fn shared_start_allows_training_when_activity_selection_is_stale() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        for negotiated in [false, true] {
            let mut worker = v3_test_worker();
            worker.shared_stream = true;
            worker.activities = ActivityClient::from_hello(
                true,
                &json!({"optional_features": if negotiated { vec![activity::FEATURE] } else { vec![] }}),
            );
            worker.mode = Some(ConversationMode::General);
            let issued = Instant::now();
            let id = worker.issue("start", json!({}), None).unwrap();
            let deadline = worker.pending.get(&id).unwrap().deadline;
            assert!(
                deadline >= issued + Duration::from_secs(42),
                "negotiated={negotiated}"
            );
        }
    }

    #[test]
    fn v3_cancelled_pending_start_settles_retired_deadline() {
        let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
        let mut worker = v3_test_worker();
        worker.operation = None;
        let start = worker.issue("start", json!({}), None).unwrap();
        worker.pending.get_mut(&start).unwrap().sent = true;
        worker.command(Command::End(None));
        assert!(worker.retired_requests.contains_key(&start));
        let end = worker
            .pending
            .iter()
            .find_map(|(id, pending)| (pending.kind == "end").then_some(*id))
            .unwrap();
        assert!(worker.v3.recover_end.is_none());
        worker.reply(
            json!({"type":"reply","request_id":start,"result":"not_ready",
            "operation_id":null,"reason":"operation_ended"}),
        );
        worker.reply(json!({"type":"reply","request_id":end,"result":"ok",
            "operation_id":null,"reason":"operation_ended"}));
        assert!(!worker.retired_requests.contains_key(&start));
        assert!(!worker.end_in_flight);
        worker.check_deadlines();
        assert!(worker.hello);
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
        assert!(worker.playback.active().is_some());
        assert!(
            worker.writer.is_empty(),
            "generation done is not playback complete"
        );
        worker.media.as_mut().unwrap().test_drain_output(960);
        worker.last_progress = Instant::now() - Duration::from_millis(100);
        worker.poll_media();
        assert!(worker.playback.active().is_none());
        assert!(worker.playback.is_retired(1));
        let complete: Value = serde_json::from_slice(&worker.writer.back().unwrap().bytes).unwrap();
        assert_eq!(complete["state"], "complete");
        assert_eq!(complete["played_samples"], 480);
        let before = worker.writer.len();
        worker.receive(frame);
        assert_eq!(worker.writer.len(), before);
        assert!(worker.playback.active().is_none());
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
        assert!(worker.playback.is_retired(1));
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
        worker.playback.begin(1, Instant::now());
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
