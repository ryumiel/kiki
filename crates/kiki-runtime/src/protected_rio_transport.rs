//! Desktop Integration's in-process boundary for an already verified Rio stream.

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
use std::{future::Future, pin::Pin, sync::Arc};
use std::{
    io,
    task::{Context, Poll},
};

use tokio::io::ReadBuf;

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
use crate::audio::DesktopAdmission;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtectedRioAlpn {
    VoiceV3,
    SharedConversation,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtectedRioConnectError {
    #[error("Protected Rio identity changed")]
    IdentityChanged,
    #[error("Protected Rio rejected the saved pairing")]
    CredentialRejected,
    #[error("This Rio pairing needs a fresh code. Request a code from Rio and pair this installation again.")]
    ReenrollmentRequired,
    #[error("The selected Integration pairing is unavailable")]
    ProfileUnavailable,
    #[error("Protected Rio connection failed: {0}")]
    Transport(#[source] io::Error),
}

/// An installation-private callback bound by Desktop to the authenticated Rio.
/// None marks a Rio-admitted utterance. Some carries its validated private reply.
pub type FeedbackSink = std::sync::Arc<dyn Fn(&str, i32, Option<&serde_json::Value>) + Send + Sync>;

/// Owns a verified connection and the complete unread v3 byte stream.
pub trait ProtectedRioIo: Send {
    fn settings_identity(&self) -> Option<String> {
        None
    }

    fn alpn(&self) -> ProtectedRioAlpn;

    fn feedback_sink(&self) -> Option<FeedbackSink> {
        None
    }

    /// Observe the installation's local clock availability independently of Core.
    fn device_clock(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        Some(chrono::Local::now().fixed_offset())
    }

    /// Supply a relay only when the protected connection has an explicit
    /// grant and the local Integration owner vouches for the runtime source.
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    fn take_verified_core_relay(&mut self) -> Option<VerifiedCoreRelay> {
        None
    }

    /// Validates a parsed Shared conversation envelope without I/O or mutation.
    fn validate_shared_server_frame(&self, frame: &serde_json::Value) -> io::Result<()>;

    /// Reads application bytes without submitting output to the socket.
    fn poll_read_plain(
        &mut self,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>>;

    /// Waits for socket readiness without submitting output.
    fn poll_write_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>>;

    /// Stages application bytes for the current frame without touching the socket.
    fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize>;

    /// Cumulative socket bytes submitted during flush, including partial
    /// writes that leave more data pending. Legacy writers may report zero.
    fn submitted_bytes(&self) -> u64 {
        0
    }

    /// Attempts bounded socket submission. Success means all staged output is submitted.
    fn try_flush_tls(&mut self) -> io::Result<()>;

    /// Discards staged output and closes the owned socket without flushing.
    fn abort(&mut self);
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub use verified_core_relay::VerifiedCoreRelay;

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[path = "application/integration/verified_core_relay.rs"]
pub(crate) mod verified_core_relay;

pub type ProtectedRioStream = Box<dyn ProtectedRioIo>;

/// Authority for this protected dial's Desktop generation.
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[derive(Clone)]
pub struct ProtectedRioConnectAdmission(Arc<DesktopAdmission>);

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl ProtectedRioConnectAdmission {
    pub(crate) fn new(admission: Arc<DesktopAdmission>) -> Self {
        Self(admission)
    }

    /// Runs an admission decision or one nonblocking socket submission.
    /// Profile access, readiness and other waits must happen outside this call.
    pub fn authorize<T>(&self, operation: impl FnOnce() -> T) -> Option<T> {
        self.0.publish(operation)
    }

    /// Wakes credential work waiting on socket readiness when the gate closes.
    pub async fn retired(&self) {
        self.0.closed().await;
    }
}

/// Controls a real admission gate in Desktop's cross-crate lifecycle fixtures.
#[cfg(all(
    windows,
    feature = "audio-hardware",
    feature = "desktop-lifecycle-test"
))]
pub fn protected_rio_connect_admission_fixture() -> (ProtectedRioConnectAdmission, impl FnOnce()) {
    let admission = Arc::new(DesktopAdmission::default());
    (
        ProtectedRioConnectAdmission::new(Arc::clone(&admission)),
        move || {
            admission.close();
        },
    )
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub type ProtectedRioConnector = Arc<
    dyn Fn(
            ProtectedRioConnectAdmission,
        ) -> Pin<
            Box<dyn Future<Output = Result<ProtectedRioStream, ProtectedRioConnectError>> + Send>,
        > + Send
        + Sync,
>;

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[derive(Clone)]
pub struct ConversationRestart {
    current: Arc<parking_lot::Mutex<Option<ConversationRef>>>,
    queue: tokio::sync::mpsc::Sender<RestartRequest>,
    inbox: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<RestartRequest>>>,
    activity: Arc<parking_lot::Mutex<Option<ActivityTarget>>>,
    activity_queue: tokio::sync::mpsc::Sender<ActivityRequest>,
    activity_inbox: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<ActivityRequest>>>,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[derive(Clone)]
struct ActivityTarget {
    connection: Arc<()>,
    epoch: String,
    conversation: String,
    snapshot: kiki_desktop_contracts::activity::Snapshot,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) struct ActivityRequest {
    target: ActivityTarget,
    pub(crate) operation: kiki_desktop_contracts::activity::Operation,
    pub(crate) result:
        tokio::sync::oneshot::Sender<io::Result<kiki_desktop_contracts::activity::Snapshot>>,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl ActivityRequest {
    pub(crate) fn owns(&self, connection: &Arc<()>, conversation: &str) -> bool {
        !self.result.is_closed() && self.targets(connection, conversation)
    }

    pub(crate) fn targets(&self, connection: &Arc<()>, conversation: &str) -> bool {
        Arc::ptr_eq(connection, &self.target.connection) && conversation == self.target.conversation
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[derive(Clone)]
pub(crate) struct ConversationRef {
    pub(crate) general: Option<kiki_desktop_contracts::general_settings::Editor>,
    pub(crate) connection: Arc<()>,
    pub(crate) id: String,
    pub(crate) voice: Option<kiki_desktop_contracts::voice_handoff::VoiceState>,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) struct RestartRequest {
    pub(crate) target: ConversationRef,
    pub(crate) select_voice: bool,
    pub(crate) result: tokio::sync::oneshot::Sender<io::Result<()>>,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl Default for ConversationRestart {
    fn default() -> Self {
        let (queue, inbox) = tokio::sync::mpsc::channel(1);
        let (activity_queue, activity_inbox) = tokio::sync::mpsc::channel(1);
        Self {
            current: Arc::default(),
            queue,
            inbox: Arc::new(tokio::sync::Mutex::new(inbox)),
            activity: Arc::default(),
            activity_queue,
            activity_inbox: Arc::new(tokio::sync::Mutex::new(activity_inbox)),
        }
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl ConversationRestart {
    pub fn general_editor(&self) -> Option<kiki_desktop_contracts::general_settings::Editor> {
        self.current.lock().as_ref()?.general.clone()
    }

    /// Capture the displayed conversation and socket at the user's menu action.
    pub fn restart_conversation(&self) -> io::Result<impl Future<Output = io::Result<()>>> {
        self.request(false)
    }

    pub fn select_voice(&self) -> io::Result<impl Future<Output = io::Result<()>>> {
        self.request(true)
    }

    fn request(&self, select_voice: bool) -> io::Result<impl Future<Output = io::Result<()>>> {
        let target = self
            .current
            .lock()
            .clone()
            .ok_or_else(|| io::Error::other("Connect to a shared Rio conversation"))?;
        if select_voice && target.voice.is_none() {
            return Err(io::Error::other(
                "This Rio connection does not support voice handoff",
            ));
        }
        let (result, mut completed) = tokio::sync::oneshot::channel();
        self.queue
            .try_send(RestartRequest {
                target,
                select_voice,
                result,
            })
            .map_err(|_| io::Error::other("Rio is already handling a conversation request"))?;
        Ok(async move {
            let deadline = std::time::Duration::from_secs(5);
            let response = if select_voice {
                match tokio::time::timeout(deadline, &mut completed).await {
                    Ok(result) => result.ok(),
                    Err(_) => resolve_expired_voice_selection(&mut completed),
                }
            } else {
                tokio::time::timeout(deadline, completed)
                    .await
                    .ok()
                    .and_then(Result::ok)
            };
            response
                .ok_or_else(|| io::Error::other("Rio did not confirm the conversation request"))?
        })
    }

    pub fn activity(&self) -> Option<(String, String, kiki_desktop_contracts::activity::Snapshot)> {
        self.activity.lock().as_ref().map(|target| {
            (
                target.epoch.clone(),
                target.conversation.clone(),
                target.snapshot.clone(),
            )
        })
    }

    pub async fn change_activity(
        &self,
        epoch: &str,
        conversation: &str,
        operation: kiki_desktop_contracts::activity::Operation,
    ) -> io::Result<kiki_desktop_contracts::activity::Snapshot> {
        let target = self
            .activity
            .lock()
            .as_ref()
            .filter(|target| target.epoch == epoch && target.conversation == conversation)
            .cloned()
            .ok_or_else(|| io::Error::other("The displayed Rio activity is no longer available"))?;
        let (result, completed) = tokio::sync::oneshot::channel();
        self.activity_queue
            .try_send(ActivityRequest {
                target,
                operation,
                result,
            })
            .map_err(|_| io::Error::other("Rio is already handling an activity request"))?;
        tokio::time::timeout(std::time::Duration::from_secs(5), completed)
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| io::Error::other("Rio did not confirm the activity request"))?
    }

    pub(crate) fn publish_activity(
        &self,
        connection: &Arc<()>,
        epoch: &str,
        conversation: &str,
        snapshot: Option<&kiki_desktop_contracts::activity::Snapshot>,
    ) {
        let mut activity = self.activity.lock();
        if let Some(snapshot) = snapshot {
            *activity = Some(ActivityTarget {
                connection: connection.clone(),
                epoch: epoch.into(),
                conversation: conversation.into(),
                snapshot: snapshot.clone(),
            });
        } else if activity
            .as_ref()
            .is_some_and(|target| Arc::ptr_eq(connection, &target.connection))
        {
            *activity = None;
        }
    }

    pub(crate) async fn receive_activity(&self) -> Option<ActivityRequest> {
        self.activity_inbox.lock().await.recv().await
    }

    pub(crate) fn publish(&self, current: Option<ConversationRef>) {
        *self.current.lock() = current;
    }

    pub(crate) fn withdraw(&self, connection: &Arc<()>) {
        self.publish_activity(connection, "", "", None);
        let mut current = self.current.lock();
        if current
            .as_ref()
            .is_some_and(|target| Arc::ptr_eq(&target.connection, connection))
        {
            *current = None;
        }
    }

    pub(crate) async fn receive(&self) -> Option<RestartRequest> {
        self.inbox.lock().await.recv().await
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
fn resolve_expired_voice_selection(
    completed: &mut tokio::sync::oneshot::Receiver<io::Result<()>>,
) -> Option<io::Result<()>> {
    // The sender uses send success to decide whether it can keep voice.
    // Closing first decides which side won without discarding a sent result.
    completed.close();
    completed.try_recv().ok()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum FrameStep {
    Progress,
    WaitForSocket,
    Submitted,
}

/// Tracks one frame until every accepted application byte has been submitted.
pub(crate) struct ProtectedRioFrame {
    bytes: Vec<u8>,
    accepted: usize,
    submitted: u64,
    needs_flush: bool,
}

impl ProtectedRioFrame {
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            accepted: 0,
            submitted: 0,
            needs_flush: false,
        }
    }

    /// Returns whether retiring this frame closed the connection.
    pub(crate) fn retire(self, stream: &mut dyn ProtectedRioIo) -> bool {
        if !self.started() {
            return false;
        }
        stream.abort();
        true
    }

    /// Positive socket progress only. TLS plaintext can still be pending.
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn submitted_bytes(&self) -> u64 {
        self.submitted
    }

    pub(crate) fn started(&self) -> bool {
        self.accepted != 0
    }

    /// The caller must obtain a fresh write permit for each step, including flush.
    pub(crate) fn try_step(&mut self, stream: &mut dyn ProtectedRioIo) -> io::Result<FrameStep> {
        if self.needs_flush {
            let before = stream.submitted_bytes();
            let result = stream.try_flush_tls();
            self.submitted = self
                .submitted
                .saturating_add(stream.submitted_bytes().saturating_sub(before));
            match result {
                Ok(()) => self.needs_flush = false,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(FrameStep::WaitForSocket);
                }
                Err(error) => return Err(error),
            }
        } else if self.accepted < self.bytes.len() {
            let pending = &self.bytes[self.accepted..];
            match stream.try_queue_plain(pending) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) if n <= pending.len() => {
                    self.accepted += n;
                    self.needs_flush = true;
                }
                Ok(_) => return Err(io::Error::other("invalid protected Rio write length")),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.needs_flush = true;
                }
                Err(error) => return Err(error),
            }
        }

        if self.accepted == self.bytes.len() && !self.needs_flush {
            Ok(FrameStep::Submitted)
        } else {
            Ok(FrameStep::Progress)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[test]
    fn voice_selection_expiry_keeps_only_a_result_sent_before_close() {
        let mut context = Context::from_waker(std::task::Waker::noop());

        let (result, mut completed) = tokio::sync::oneshot::channel();
        assert!(Pin::new(&mut completed).poll(&mut context).is_pending());
        // The send races with expiry after the timeout saw Pending.
        result.send(Ok(())).unwrap();
        assert!(resolve_expired_voice_selection(&mut completed)
            .expect("send already won")
            .is_ok());

        let (result, mut completed) = tokio::sync::oneshot::channel();
        assert!(Pin::new(&mut completed).poll(&mut context).is_pending());
        assert!(resolve_expired_voice_selection(&mut completed).is_none());
        assert!(result.send(Ok(())).is_err());
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    #[tokio::test(start_paused = true)]
    async fn expired_voice_selection_closes_the_actual_request_channel() {
        use kiki_desktop_contracts::voice_handoff::{VoiceRole, VoiceState};

        let control = ConversationRestart::default();
        control.publish(Some(ConversationRef {
            general: None,
            connection: Arc::new(()),
            id: "0123456789abcdef0123456789abcdef".into(),
            voice: Some(VoiceState {
                revision: 1,
                role: VoiceRole::Observer,
            }),
        }));
        let finished = control.select_voice().unwrap();
        let request = control.receive().await.unwrap();
        assert!(request.select_voice);
        assert!(finished.await.is_err());
        assert!(request.result.send(Ok(())).is_err());
    }

    #[derive(Default)]
    struct Stream {
        plaintext_limit: Option<usize>,
        pending_tls: Vec<u8>,
        submitted: Vec<u8>,
        write_blocked: bool,
        closed: bool,
    }

    impl ProtectedRioIo for Stream {
        fn alpn(&self) -> ProtectedRioAlpn {
            ProtectedRioAlpn::VoiceV3
        }

        fn validate_shared_server_frame(&self, _: &serde_json::Value) -> io::Result<()> {
            unreachable!("the writer fixture uses ordinary voice v3")
        }

        fn poll_read_plain(
            &mut self,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Pending
        }

        fn poll_write_ready(&self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            if self.write_blocked {
                Poll::Pending
            } else {
                Poll::Ready(Ok(()))
            }
        }

        fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert!(!self.closed);
            let count = self.plaintext_limit.unwrap_or(bytes.len()).min(bytes.len());
            self.pending_tls.extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn try_flush_tls(&mut self) -> io::Result<()> {
            assert!(!self.closed);
            if self.write_blocked {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.submitted.append(&mut self.pending_tls);
            Ok(())
        }

        fn abort(&mut self) {
            self.closed = true;
            self.pending_tls.clear();
        }
    }

    #[test]
    fn commits_only_after_the_final_ciphertext_flush() {
        let mut stream = Stream {
            plaintext_limit: Some(2),
            ..Stream::default()
        };
        let mut frame = ProtectedRioFrame::new(b"pcm\n".to_vec());
        assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Progress);
        assert!(stream.submitted.is_empty());
        assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Progress);
        assert_eq!(stream.submitted, b"pc");
        assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Progress);
        stream.write_blocked = true;
        assert_eq!(
            frame.try_step(&mut stream).unwrap(),
            FrameStep::WaitForSocket
        );
        assert_eq!(stream.submitted, b"pc");
        stream.write_blocked = false;
        assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Submitted);
        assert_eq!(stream.submitted, b"pcm\n");
    }

    #[test]
    fn retires_before_submission_or_aborts_a_started_frame() {
        let mut untouched = Stream::default();
        assert!(!ProtectedRioFrame::new(b"pcm\n".to_vec()).retire(&mut untouched));
        assert!(!untouched.closed);

        for (limit, expected_before_close) in [(Some(2), &b"pc"[..]), (None, &b""[..])] {
            let mut stream = Stream {
                plaintext_limit: limit,
                ..Stream::default()
            };
            let mut frame = ProtectedRioFrame::new(b"pcm\n".to_vec());
            assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Progress);
            if limit.is_some() {
                assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Progress);
                assert_eq!(frame.try_step(&mut stream).unwrap(), FrameStep::Progress);
            }
            stream.write_blocked = true;
            assert_eq!(
                frame.try_step(&mut stream).unwrap(),
                FrameStep::WaitForSocket
            );
            assert!(frame.retire(&mut stream));
            assert!(stream.closed);
            assert!(stream.pending_tls.is_empty());
            assert_eq!(stream.submitted, expected_before_close);

            let mut fresh = Stream::default();
            let mut hello = ProtectedRioFrame::new(b"hello\n".to_vec());
            assert_eq!(hello.try_step(&mut fresh).unwrap(), FrameStep::Progress);
            assert_eq!(hello.try_step(&mut fresh).unwrap(), FrameStep::Submitted);
            assert_eq!(fresh.submitted, b"hello\n");
        }
    }
}
