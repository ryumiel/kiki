use std::{
    collections::HashSet,
    future::poll_fn,
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use kiki_desktop_contracts::activity::{ActivityClient, Operation, SnapshotEffect};
use kiki_desktop_contracts::device_capabilities::{self, DeviceCapabilities};
use kiki_desktop_contracts::shared_conversation::{Cursor, FrameKind};
use kiki_desktop_contracts::voice_handoff::{self, VoiceRole, VoiceState};
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncRead, BufReader, ReadBuf};
use tokio::net::TcpStream;

use crate::supervisor::RioLaunchRetirement;

use crate::audio::DesktopAdmission;
use crate::protected_rio_transport::{
    ActivityRequest, ConversationRef, ConversationRestart, FrameStep, ProtectedRioAlpn,
    ProtectedRioFrame, ProtectedRioIo, ProtectedRioStream, RestartRequest,
};
use crate::runtime::rio_v3_attachment::{Attachment, Framed};

#[cfg(windows)]
use super::voice_trace::VoiceTrace;

/// Validate the feature offer before passing the remaining hello to v3.
pub(super) fn strip_shared_hello_features(reply: &mut Value) -> io::Result<()> {
    let Some(offer) = reply
        .as_object_mut()
        .and_then(|fields| fields.remove("optional_features"))
    else {
        return Ok(());
    };
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid shared Rio optional features",
        )
    };
    let features = offer
        .as_array()
        .filter(|features| features.len() <= 32)
        .ok_or_else(invalid)?;
    let mut unique = HashSet::with_capacity(features.len());
    for feature in features {
        let feature = feature.as_str().ok_or_else(invalid)?;
        let mut bytes = feature.bytes();
        let alphanumeric = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        if feature.len() > 64
            || !bytes.next().is_some_and(alphanumeric)
            || !bytes.all(|byte| alphanumeric(byte) || b"._/-".contains(&byte))
            || !unique.insert(feature)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

pub(super) enum PeerSocket {
    Tcp(Framed),
    Protected(Box<ProtectedFramed>),
}

impl PeerSocket {
    pub(super) fn new_protected(stream: ProtectedRioStream) -> Self {
        Self::Protected(Box::new(ProtectedFramed::new(stream)))
    }

    pub(super) fn new_supervised(
        stream: TcpStream,
        launch: RioLaunchRetirement,
    ) -> io::Result<Self> {
        let mut framed = ProtectedFramed::new(Box::new(SupervisedSharedStream {
            socket: Some(stream),
            launch: launch.clone(),
            submitted: 0,
            pending: Vec::new(),
            contract: supervised_shared_contract()?,
        }));
        framed.launch = Some(launch);
        Ok(Self::Protected(Box::new(framed)))
    }

    pub(super) fn retirement(&self) -> Option<RioLaunchRetirement> {
        match self {
            Self::Tcp(socket) => socket.retirement(),
            Self::Protected(socket) => socket.launch.clone(),
        }
    }

    pub(super) fn is_retired(&self) -> bool {
        match self {
            Self::Tcp(socket) => socket.is_retired(),
            Self::Protected(socket) => socket
                .launch
                .as_ref()
                .is_some_and(|launch| launch.while_active(|| Ok(())).is_err()),
        }
    }

    pub(super) fn try_write_tcp(&self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(socket) => socket.try_write(bytes),
            Self::Protected(_) => Err(io::Error::other("protected Rio needs TLS submission")),
        }
    }

    pub(super) async fn writable(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(socket) => socket.writable().await,
            Self::Protected(socket) => {
                poll_fn(|cx| socket.reader.get_mut().0.poll_write_ready(cx)).await
            }
        }
    }

    pub(super) async fn read(&mut self) -> io::Result<Value> {
        match self {
            Self::Tcp(socket) => socket.read().await,
            Self::Protected(socket) => poll_fn(|cx| socket.poll_read(cx)).await,
        }
    }

    pub(super) async fn read_or_write_ready(&mut self) -> io::Result<Option<Value>> {
        match self {
            Self::Tcp(socket) => socket.read_or_write_ready().await,
            Self::Protected(socket) => {
                poll_fn(|cx| {
                    if let Poll::Ready(result) = socket.poll_read(cx) {
                        return Poll::Ready(result.map(Some));
                    }
                    socket
                        .reader
                        .get_ref()
                        .0
                        .poll_write_ready(cx)
                        .map_ok(|()| None)
                })
                .await
            }
        }
    }

    pub(super) async fn send_handshake(
        &mut self,
        value: &Value,
        admission: Option<&DesktopAdmission>,
    ) -> io::Result<()> {
        let socket = match self {
            Self::Tcp(socket) => return socket.send(value).await,
            Self::Protected(socket) => socket,
        };
        let admission = admission.ok_or_else(|| io::Error::other("missing desktop admission"))?;
        socket.send_control(value, Some(admission)).await
    }

    pub(super) fn protected(&mut self) -> Option<&mut ProtectedFramed> {
        match self {
            Self::Tcp(_) => None,
            Self::Protected(socket) => Some(socket.as_mut()),
        }
    }

    pub(super) fn observes_only(&self) -> bool {
        matches!(self, Self::Protected(socket) if socket.observes_only)
    }
}

impl ProtectedFramed {
    pub(super) async fn send_control(
        &mut self,
        value: &Value,
        admission: Option<&DesktopAdmission>,
    ) -> io::Result<()> {
        let mut frame = ProtectedRioFrame::new(Framed::encode_line(value)?);
        loop {
            if value["type"] == "activity_request" && !self.activity_write_is_current(value) {
                if self.retire(frame) {
                    return Err(io::Error::other("Retired partial Rio activity request"));
                }
                return Ok(());
            }
            let step = match admission {
                Some(admission) => admission
                    .publish(|| self.try_step(&mut frame))
                    .ok_or_else(|| io::Error::other("desktop audio retired"))??,
                None => self.try_step(&mut frame)?,
            };
            match step {
                FrameStep::Submitted => return Ok(()),
                FrameStep::Progress => {}
                FrameStep::WaitForSocket => {
                    poll_fn(|cx| self.reader.get_mut().0.poll_write_ready(cx)).await?;
                }
            }
        }
    }
}

/// Shared framing over the TCP socket verified by the native supervisor.
struct SupervisedSharedStream {
    socket: Option<TcpStream>,
    launch: RioLaunchRetirement,
    submitted: u64,
    pending: Vec<u8>,
    contract: &'static jsonschema::JSONSchema,
}

fn supervised_shared_contract() -> io::Result<&'static jsonschema::JSONSchema> {
    const SHARED: &str =
        include_str!("../../../../../../contracts/rio-shared-conversation-v1.schema.json");
    const VOICE: &str = include_str!("../../../../../../contracts/rio-voice-v3.schema.json");
    static CONTRACT: std::sync::OnceLock<Option<jsonschema::JSONSchema>> =
        std::sync::OnceLock::new();
    CONTRACT
        .get_or_init(|| {
            let mut server: Value = serde_json::from_str(SHARED).ok()?;
            let voice: Value = serde_json::from_str(VOICE).ok()?;
            server["$ref"] = Value::from("#/definitions/server");
            jsonschema::JSONSchema::options()
                .with_document(voice["$id"].as_str()?.to_owned(), voice)
                .compile(&server)
                .ok()
        })
        .as_ref()
        .ok_or_else(|| io::Error::other("cannot load Rio shared server contract"))
}

impl ProtectedRioIo for SupervisedSharedStream {
    fn alpn(&self) -> ProtectedRioAlpn {
        ProtectedRioAlpn::SharedConversation
    }

    fn validate_shared_server_frame(&self, frame: &Value) -> io::Result<()> {
        if self.contract.is_valid(frame) {
            Ok(())
        } else {
            Err(io::Error::from(io::ErrorKind::InvalidData))
        }
    }

    fn poll_read_plain(
        &mut self,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let socket = self.socket.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        self.launch
            .while_active(|| Ok(Pin::new(socket).poll_read(cx, dst)))?
    }

    fn poll_write_ready(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let socket = self.socket.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        self.launch
            .while_active(|| Ok(socket.poll_write_ready(cx)))?
    }

    fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(4096);
        self.pending.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn submitted_bytes(&self) -> u64 {
        self.submitted
    }

    fn try_flush_tls(&mut self) -> io::Result<()> {
        let socket = self.socket.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        if self.pending.is_empty() {
            return Ok(());
        }
        let count = self
            .launch
            .while_active(|| socket.try_write(&self.pending))?;
        if count == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        self.submitted = self.submitted.saturating_add(count as u64);
        self.pending.drain(..count);
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }

    fn abort(&mut self) {
        self.pending.clear();
        self.socket.take();
    }
}

struct PlainReader(ProtectedRioStream);

impl AsyncRead for PlainReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.0.poll_read_plain(cx, dst)
    }
}

struct TurnFocus<T>(std::collections::VecDeque<(String, String, u32, Option<T>)>);
impl<T> TurnFocus<T> {
    fn pin(&mut self, conversation: &str, operation: &str, utterance: u32, value: Option<T>) {
        if self.0.len() >= 8 {
            self.0.pop_front();
        }
        self.0.push_back((
            conversation.to_owned(),
            operation.to_owned(),
            utterance,
            value,
        ));
    }
    fn get(&self, conversation: &str, args: &Value) -> Option<&T> {
        let op = args["operation_id"].as_str()?;
        let u = u32::try_from(args["utterance_id"].as_u64()?).ok()?;
        self.0
            .iter()
            .rev()
            .find(|(c, o, i, _)| c == conversation && o == op && *i == u)?
            .3
            .as_ref()
    }
}
pub(super) struct ProtectedFramed {
    general: Option<kiki_desktop_contracts::general_settings::Channel>,
    pub(super) launch: Option<RioLaunchRetirement>,
    reader: BufReader<PlainReader>,
    incoming: Vec<u8>,
    shared: Option<SharedCatchup>,
    device_capabilities: DeviceCapabilities,
    clock_offset: Option<Option<i32>>,
    spatial_focus: TurnFocus<kiki_spatial::Focus>,
    spatial_published: bool,
    core_relay: Option<crate::protected_rio_transport::VerifiedCoreRelay>,
    observes_only: bool,
    pub(super) media_admitted: bool,
    connection: Arc<()>,
    restart_control: Option<ConversationRestart>,
    pending_restart: Option<(u32, RestartRequest)>,
    feedback: Option<crate::protected_rio_transport::FeedbackSink>,
    feedback_start: Option<(u64, String, i32)>,
    voice_negotiated: bool,
    activities: ActivityClient,
    activity_epoch: String,
    pending_activity: Option<(u32, ActivityRequest)>,
    supervised_activity: Option<u32>,
    activity_list: Option<ActivityList>,
    voice_state: Option<VoiceState>,
    pending_voice: Option<(u32, RestartRequest)>,
    voice_admission: Option<(u32, VoiceState, RestartRequest)>,
    selected_voice: Option<RestartRequest>,
    #[cfg(windows)]
    voice_trace: Option<VoiceTrace>,
}

struct ActivityList {
    id: u32,
    // A user-requested List blocks mutations but does not itself invalidate
    // the last selected Core. Recovery can still revoke this while pending.
    read_only_refresh: bool,
    deadline: tokio::time::Instant,
    request: Option<ActivityRequest>,
}

impl ProtectedFramed {
    pub(super) fn retire_runtime(&mut self) -> bool {
        if let Some(relay) = &mut self.core_relay {
            relay.retire_local();
        }
        let withdraw_readiness = !self.observes_only || self.voice_admission.is_some();
        self.cancel_voice_selection_for_restart();
        self.observe_only();
        withdraw_readiness
    }

    pub(super) fn can_return_to_application(&self) -> bool {
        self.shared() && self.has_voice_handoff() && self.incoming.is_empty()
    }

    pub(super) fn core_retirement_complete(&self) -> bool {
        self.core_relay
            .as_ref()
            .is_none_or(|relay| relay.local_retirement_complete())
    }

    pub(super) fn resume_runtime(
        &mut self,
        source: Option<&super::CoreRelaySource>,
    ) -> io::Result<()> {
        if let Some((relay, source)) = self.core_relay.as_mut().zip(source) {
            relay.replace_local(source())?;
        }
        Ok(())
    }

    pub(super) fn bind_local_core(&mut self, source: super::CoreRelaySource) {
        if self.shared.is_some() && self.core_relay.is_none() {
            self.core_relay = Some(source());
        }
    }

    pub(super) fn new(mut stream: ProtectedRioStream) -> Self {
        let shared =
            (stream.alpn() == ProtectedRioAlpn::SharedConversation).then(SharedCatchup::default);
        let core_relay = shared
            .as_ref()
            .and_then(|_| stream.take_verified_core_relay());
        Self {
            launch: None,
            feedback: stream.feedback_sink(),
            feedback_start: None,
            reader: BufReader::new(PlainReader(stream)),
            incoming: Vec::new(),
            shared,
            device_capabilities: DeviceCapabilities::default(),
            clock_offset: None,
            spatial_focus: TurnFocus(Default::default()),
            spatial_published: false,
            core_relay,
            observes_only: false,
            media_admitted: false,
            connection: Arc::new(()),
            restart_control: None,
            general: None,
            pending_restart: None,
            voice_negotiated: false,
            activities: ActivityClient::default(),
            activity_epoch: uuid::Uuid::new_v4().simple().to_string(),
            pending_activity: None,
            supervised_activity: None,
            activity_list: None,
            voice_state: None,
            pending_voice: None,
            voice_admission: None,
            selected_voice: None,
            #[cfg(windows)]
            voice_trace: VoiceTrace::from_env(),
        }
    }

    #[cfg(windows)]
    pub(super) fn voice_trace(&mut self) -> Option<&mut VoiceTrace> {
        self.voice_trace.as_mut()
    }

    pub(super) fn observe_only(&mut self) {
        self.observes_only = true;
    }

    pub(super) fn enable_restart(&mut self, control: ConversationRestart) {
        self.restart_control = Some(control);
        self.publish_conversation();
        self.publish_activity();
    }

    fn publish_conversation(&self) {
        if let Some((control, (id, _))) = self.restart_control.as_ref().zip(
            self.shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready()),
        ) {
            control.publish(Some(ConversationRef {
                general: self.general.as_ref().map(|g| g.editor.clone()),
                connection: Arc::clone(&self.connection),
                id: id.to_owned(),
                voice: self.voice_state,
            }));
        }
    }

    fn publish_activity(&self) {
        if let (Some(control), Some((conversation, _))) = (
            &self.restart_control,
            self.shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready()),
        ) {
            control.publish_activity(
                &self.connection,
                &self.activity_epoch,
                conversation,
                self.activities
                    .snapshot()
                    .filter(|_| !self.activities.awaiting_list()),
            );
        }
    }

    pub(super) fn activity_control(&self) -> Option<ConversationRestart> {
        self.restart_control.clone()
    }

    pub(super) fn change_activity(
        &mut self,
        request: ActivityRequest,
        attachment: &mut Attachment,
    ) {
        if self.pending_activity.is_none()
            && self.activity_list.is_none()
            && self.owns_activity(&request)
        {
            if matches!(request.operation, Operation::List) {
                self.queue_activity_list(attachment, Some(request));
                return;
            }
            if let Some(id) = attachment.reserve_capability_request() {
                let frame = match &request.operation {
                    Operation::Start {
                        activity,
                        activity_revision,
                        target,
                    } if self.activities.owns_revision(activity_revision) => self.activities.start(
                        id,
                        activity.clone(),
                        target.as_ref().map(|target| target.borrowed()),
                    ),
                    Operation::End {
                        activity,
                        activity_revision,
                    } if self.activities.owns_revision(activity_revision) => {
                        self.activities.end(id, activity.clone())
                    }
                    _ => None,
                };
                if let Some(frame) = frame {
                    attachment.queue_activity(frame);
                    self.pending_activity = Some((id, request));
                    return;
                }
            }
        }
        let _ = request.result.send(Err(io::Error::other(
            "The displayed Rio activity changed or is unavailable",
        )));
    }

    fn owns_activity(&self, request: &ActivityRequest) -> bool {
        self.shared
            .as_ref()
            .and_then(|shared| shared.cursor.ready())
            .is_some_and(|(conversation, _)| request.owns(&self.connection, conversation))
    }

    fn matches_activity_mutation(&self, message: &Value) -> bool {
        self.pending_activity.as_ref().is_some_and(|(id, request)| {
            message["request_id"] == *id && self.owns_activity(request)
        })
    }

    fn matches_activity_list(&self, message: &Value) -> bool {
        self.activity_list
            .as_ref()
            .is_some_and(|list| message["request_id"] == list.id)
            && self
                .shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready())
                .is_some_and(|(conversation, _)| message["conversation_id"] == conversation)
    }

    pub(super) fn queue_supervised_activity(&mut self, attachment: &mut Attachment) {
        if self.launch.is_none() || self.supervised_activity.is_some() {
            return;
        }
        let frame = self.core_relay.as_ref().and_then(|relay| {
            let id = attachment.reserve_capability_request()?;
            relay
                .select_supervised_activity(&self.activities, id)
                .map(|frame| (id, frame))
        });
        if let Some((id, frame)) = frame {
            self.supervised_activity = Some(id);
            attachment.queue_activity(frame);
        }
    }

    pub(super) fn activity_write_is_current(&mut self, message: &Value) -> bool {
        if self
            .supervised_activity
            .is_some_and(|id| message["request_id"] == id)
        {
            let current = message["activity_revision"]
                .as_str()
                .is_some_and(|revision| self.activities.owns_revision(revision));
            if !current {
                self.supervised_activity = None;
            }
            return current;
        }
        self.matches_activity_mutation(message) || self.matches_activity_list(message)
    }

    fn recover_activity(&mut self) {
        if let Some(list) = &mut self.activity_list {
            list.read_only_refresh = false;
        }
        self.activities.require_list();
        self.publish_activity();
    }

    fn queue_activity_list(
        &mut self,
        attachment: &mut Attachment,
        request: Option<ActivityRequest>,
    ) {
        let read_only_refresh = request.is_some() && !self.activities.awaiting_list();
        self.recover_activity();
        let entry = attachment
            .reserve_capability_request()
            .and_then(|id| self.activities.list(id).map(|frame| (id, frame)));
        if let Some((id, frame)) = entry {
            attachment.queue_activity(frame);
            self.activity_list = Some(ActivityList {
                id,
                read_only_refresh,
                request,
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            });
        } else if let Some(request) = request {
            let _ = request.result.send(Err(io::Error::other(
                "Rio activity recovery could not be queued",
            )));
        }
    }

    pub(super) fn maintain_activity(&mut self, attachment: &mut Attachment) -> io::Result<()> {
        if self
            .pending_activity
            .as_ref()
            .is_some_and(|(_, request)| !self.owns_activity(request))
        {
            let (id, request) = self
                .pending_activity
                .take()
                .expect("retired activity mutation");
            attachment.cancel_queued_activity(id);
            if self
                .shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready())
                .is_some_and(|(conversation, _)| request.targets(&self.connection, conversation))
            {
                self.recover_activity();
            }
        }
        if self
            .activity_list
            .as_ref()
            .is_some_and(|list| list.deadline <= tokio::time::Instant::now())
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Rio did not confirm activity list recovery",
            ));
        }
        if self.activities.awaiting_list()
            && self.activity_list.is_none()
            && self.pending_activity.is_none()
        {
            self.queue_activity_list(attachment, None);
            if self.activity_list.is_none() {
                return Err(io::Error::other(
                    "Rio activity recovery could not be queued",
                ));
            }
        }
        Ok(())
    }

    fn finish_activity(&mut self, message: &Value) -> io::Result<()> {
        if self
            .supervised_activity
            .is_some_and(|id| message["request_id"] == id)
        {
            self.supervised_activity = None;
            return Ok(());
        }
        if self.matches_activity_list(message) {
            if message["result"] != "ok" {
                return Err(io::Error::other("Rio rejected activity list recovery"));
            }
            self.activities.receive_list_reply(message);
            return Ok(());
        }
        if !self.matches_activity_mutation(message) {
            return Ok(());
        }
        let (_, request) = self
            .pending_activity
            .take()
            .expect("matching activity reply");
        let revisions = message["activity_revision"]
            .as_str()
            .and_then(|value| value.parse::<u64>().ok())
            .zip(
                message["state_revision"]
                    .as_str()
                    .and_then(|value| value.parse::<u64>().ok()),
            );
        let result = self
            .activities
            .snapshot()
            .filter(|snapshot| {
                !self.activities.awaiting_list()
                    && message["result"] == "ok"
                    && revisions.is_some_and(|(activity, state)| {
                        snapshot.activity_revision >= activity && snapshot.state_revision >= state
                    })
            })
            .cloned()
            .ok_or_else(|| io::Error::other("Rio did not confirm a current activity state"));
        if message["result"] == "stale" || (message["result"] == "ok" && result.is_err()) {
            self.recover_activity();
        }
        let _ = request.result.send(result);
        Ok(())
    }

    pub(super) fn restart(
        &mut self,
        request: RestartRequest,
        queue: impl FnOnce(&str) -> Option<u32>,
    ) {
        if request.result.is_closed() {
            return;
        }
        let owns_target = Arc::ptr_eq(&request.target.connection, &self.connection)
            && self
                .shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready())
                .is_some_and(|(id, _)| id == request.target.id);
        if owns_target && self.pending_restart.is_none() {
            if let Some(id) = queue(&request.target.id) {
                self.pending_restart = Some((id, request));
                return;
            }
        }
        let _ = request.result.send(Err(io::Error::other(
            "The displayed Rio conversation cannot be restarted",
        )));
    }

    pub(super) fn take_cancelled_restart(&mut self) -> Option<u32> {
        self.pending_restart
            .as_ref()
            .is_some_and(|(_, request)| request.result.is_closed())
            .then(|| self.pending_restart.take().expect("cancelled restart").0)
    }

    pub(super) fn select_voice(
        &mut self,
        request: RestartRequest,
        queue: impl FnOnce(&str, u64) -> io::Result<u32>,
    ) {
        if !request.result.is_closed()
            && self.owns_voice_conversation(&request)
            && self.pending_voice.is_none()
            && self.voice_admission.is_none()
        {
            if let Some(state) = self
                .voice_state
                .filter(|state| Some(*state) == request.target.voice)
            {
                if state.role == VoiceRole::Owner && !self.observes_only {
                    let _ = request.result.send(Ok(()));
                    return;
                }
                match queue(&request.target.id, state.revision) {
                    Ok(id) => self.pending_voice = Some((id, request)),
                    Err(error) => {
                        let _ = request.result.send(Err(error));
                    }
                }
                return;
            }
        }
        let _ = request.result.send(Err(io::Error::other(
            "The displayed voice selection is unavailable",
        )));
    }

    fn owns_voice_conversation(&self, request: &RestartRequest) -> bool {
        Arc::ptr_eq(&request.target.connection, &self.connection)
            && self
                .shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready())
                .is_some_and(|(id, _)| id == request.target.id)
    }

    pub(super) fn voice_selection_id(&self) -> Option<u32> {
        self.pending_voice.as_ref().map(|(id, _)| *id)
    }

    pub(super) fn voice_selection_is_current(&self, frame: &Value) -> bool {
        self.pending_voice.as_ref().is_some_and(|(_, request)| {
            !request.result.is_closed()
                && self.owns_voice_conversation(request)
                && self.voice_state == request.target.voice
                && frame["conversation_id"] == request.target.id
                && frame["voice_revision"]
                    .as_str()
                    .and_then(|value| value.parse().ok())
                    == request.target.voice.map(|state| state.revision)
        })
    }

    pub(super) fn cancel_voice_selection(&mut self, reason: &str) {
        if let Some((_, request)) = self.pending_voice.take() {
            let _ = request
                .result
                .send(Err(io::Error::other(reason.to_owned())));
        }
    }

    pub(super) fn take_selected_voice(&mut self) -> Option<RestartRequest> {
        self.selected_voice.take()
    }

    pub(super) fn has_pending_voice_selection(&self) -> bool {
        self.pending_voice.is_some()
    }

    pub(super) fn take_cancelled_voice_selection(&mut self) -> Option<u32> {
        self.pending_voice
            .as_ref()
            .is_some_and(|(_, request)| request.result.is_closed())
            .then(|| {
                self.pending_voice
                    .take()
                    .expect("cancelled voice selection")
                    .0
            })
    }

    pub(super) fn expect_voice_admission(&mut self, id: u32, request: RestartRequest) {
        self.voice_admission = Some((id, self.voice_state.expect("selected voice role"), request));
    }

    pub(super) fn voice_admission_id(&self) -> Option<u32> {
        self.voice_admission.as_ref().map(|(id, _, _)| *id)
    }

    fn voice_admission_is_current(&self) -> bool {
        self.voice_admission
            .as_ref()
            .is_some_and(|(_, selected, request)| {
                self.voice_state == Some(*selected)
                    && selected.role == VoiceRole::Owner
                    && self.owns_voice_conversation(request)
            })
    }

    pub(super) fn can_publish_voice_admission(&self) -> bool {
        self.voice_admission_is_current()
            && self
                .voice_admission
                .as_ref()
                .is_some_and(|(_, _, request)| !request.result.is_closed())
    }

    pub(super) fn take_cancelled_voice_admission(&mut self) -> Option<u32> {
        if self
            .voice_admission
            .as_ref()
            .is_some_and(|(_, _, request)| request.result.is_closed())
        {
            self.voice_admission.take().map(|(id, _, _)| id)
        } else {
            None
        }
    }

    pub(super) fn cancel_voice_admission(&mut self, reason: &str) -> Option<u32> {
        let (id, _, request) = self.voice_admission.take()?;
        let _ = request
            .result
            .send(Err(io::Error::other(reason.to_owned())));
        Some(id)
    }

    pub(super) fn cancel_voice_selection_for_restart(&mut self) -> Option<u32> {
        let reason = "The shared conversation restarted before voice was admitted";
        let pending = self.pending_voice.take().map(|(_, request)| request);
        if let Some(request) = pending.or_else(|| self.selected_voice.take()) {
            let _ = request.result.send(Err(io::Error::other(reason)));
        }
        self.cancel_voice_admission(reason)
    }

    pub(super) fn confirm_voice_admission(
        &mut self,
        message: &Value,
        local_media_ready: bool,
    ) -> Option<bool> {
        let (id, _, _) = self.voice_admission.as_ref()?;
        if message["type"] != "reply" || message["request_id"] != *id {
            return None;
        }
        let ready =
            message["result"] == "ok" && local_media_ready && self.voice_admission_is_current();
        let (_, _, requested) = self
            .voice_admission
            .take()
            .expect("matched media admission");
        let accepted = if ready {
            requested.result.send(Ok(())).is_ok()
        } else {
            let _ = requested
                .result
                .send(Err(io::Error::other("Rio did not admit local voice")));
            false
        };
        self.observes_only = !accepted;
        self.media_admitted = accepted;
        #[cfg(windows)]
        if let Some(trace) = self.voice_trace() {
            trace.media_ack(message, accepted);
        }
        Some(accepted)
    }

    pub(super) fn shared(&self) -> bool {
        self.shared.is_some()
    }

    pub(super) fn dispatch_general(&mut self, attachment: &mut Attachment) {
        if self
            .shared
            .as_ref()
            .and_then(|s| s.cursor.ready())
            .is_none()
        {
            return;
        }
        if let Some(channel) = &mut self.general {
            channel.dispatch(|kind, mut frame| {
                let id = attachment.reserve_capability_request()?;
                frame["request_id"] = serde_json::json!(id);
                frame["type"] = serde_json::json!(kind);
                attachment.queue_activity(frame);
                Some(id)
            });
        }
    }

    pub(super) fn offer_feedback(&mut self, standalone: bool, features: &mut Vec<&'static str>) {
        if standalone && self.shared() && self.feedback.is_some() {
            features.push("feedback-outbox/1");
        } else {
            self.feedback = None;
        }
    }

    pub(super) fn world_submitted(&mut self, frame: &Value) {
        if let Some(relay) = &mut self.core_relay {
            relay.world_submitted(frame);
        }
    }

    pub(super) fn prepare_input(
        &mut self,
        prepared: bool,
    ) -> impl FnOnce() -> io::Result<Vec<Value>> + '_ {
        let selection_known = !self.activities.awaiting_list()
            || self
                .activity_list
                .as_ref()
                .is_some_and(|list| list.read_only_refresh);
        let ready = self.shared_cursor().is_some() && selection_known;
        let commit = self.core_relay.as_mut().and_then(|relay| {
            if ready && relay.publishes_selected_core(&self.activities) {
                Some(relay.prepare_input(prepared))
            } else {
                relay.retire_input();
                None
            }
        });
        move || commit.map_or_else(|| Ok(Vec::new()), |commit| commit())
    }

    pub(super) fn completion_tail(&self) -> bool {
        self.core_relay
            .as_ref()
            .is_some_and(|relay| relay.completion_tail())
    }

    pub(super) fn retire_input(&mut self) {
        if let Some(relay) = &mut self.core_relay {
            relay.retire_input();
        }
    }

    pub(super) fn feedback_started(&mut self, frame: &Value) {
        if self.feedback.is_some() && frame["type"] == "utterance_start" {
            if let (Some(request), Some(op), Some(id)) = (
                frame["request_id"].as_u64(),
                frame["operation_id"].as_str(),
                frame["utterance_id"].as_i64(),
            ) {
                self.feedback_start = Some((request, op.to_owned(), id as i32));
            }
        }
    }

    pub(super) fn negotiate_capabilities(&mut self, reply: &Value) {
        if self.shared() && self.launch.is_none() {
            self.general = kiki_desktop_contracts::general_settings::Channel::negotiated(
                self.reader.get_ref().0.settings_identity(),
                reply,
            );
        }
        if !reply["optional_features"]
            .as_array()
            .is_some_and(|list| list.iter().any(|id| id == "feedback-outbox/1"))
        {
            self.feedback = None;
        }
        self.device_capabilities.negotiate(self.shared(), reply);
        self.voice_negotiated = voice_handoff::negotiated(self.shared(), reply);
        self.activities = ActivityClient::from_hello(self.shared(), reply);
    }

    pub(super) fn offers_core_relay(&self) -> bool {
        self.core_relay.is_some()
    }

    pub(super) fn confirm_core_relay(&mut self, hello: &Value) -> io::Result<()> {
        use crate::protected_rio_transport::verified_core_relay::{
            ACTIVITY_FEATURE, FEATURE, NOTICE_FEATURE, RECORDS_FEATURE,
        };
        let offered = |feature: &str| {
            hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|id| id == feature))
        };
        let negotiated = offered(FEATURE);
        if negotiated && self.core_relay.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Rio advertised a Core relay without a local grant",
            ));
        }
        if !negotiated {
            if self.core_relay.is_some() && !offered(kiki_desktop_contracts::activity::FEATURE) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "upgrade_required: scoped-relay/1",
                ));
            }
            self.core_relay = None;
        } else if let Some(relay) = self.core_relay.as_mut() {
            if ![
                ACTIVITY_FEATURE,
                kiki_desktop_contracts::activity::MODULE_FEATURE,
                NOTICE_FEATURE,
                RECORDS_FEATURE,
            ]
            .into_iter()
            .all(offered)
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Rio does not support client-owned Core relay records. Update Rio.",
                ));
            }
            relay.negotiate_activity_definition(hello);
        }
        Ok(())
    }

    pub(super) fn refresh_core_relay(
        &mut self,
        observation_capacity: bool,
        reserve: impl FnOnce() -> Option<u32>,
    ) -> io::Result<Option<Value>> {
        let Some((relay, (conversation, _))) = self.core_relay.as_mut().zip(
            self.shared
                .as_ref()
                .and_then(|shared| shared.cursor.ready()),
        ) else {
            return Ok(None);
        };
        relay.refresh_with_observation_capacity(conversation, observation_capacity, reserve)
    }

    pub(super) fn reject_expired_core_read(
        &mut self,
        message: &Value,
    ) -> io::Result<Option<Value>> {
        self.reader
            .get_ref()
            .0
            .validate_shared_server_frame(message)?;
        let (relay, (conversation, _)) = self
            .core_relay
            .as_mut()
            .zip(
                self.shared
                    .as_ref()
                    .and_then(|shared| shared.cursor.ready()),
            )
            .ok_or(io::ErrorKind::InvalidData)?;
        relay.reject_expired_read(conversation, message)
    }

    fn owns_live_feedback(&self) -> bool {
        self.media_admitted
            && !self.observes_only
            && (!self.voice_negotiated
                || self
                    .voice_state
                    .is_some_and(|state| state.role == VoiceRole::Owner))
    }

    pub(super) fn receive_core_relay(&mut self, message: &Value) -> io::Result<Option<Value>> {
        let local = self.owns_live_feedback();
        self.reader
            .get_ref()
            .0
            .validate_shared_server_frame(message)?;
        let (relay, (conversation, _)) = self
            .core_relay
            .as_mut()
            .zip(
                self.shared
                    .as_ref()
                    .and_then(|shared| shared.cursor.ready()),
            )
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Core relay is unavailable on this attachment",
                )
            })?;
        // Rio verifies the generation origin before enqueueing the call and
        // serializes voice handoffs on this connection. Never infer ownership
        // from a provider, trace, or shared conversation identifier.
        crate::live_feedback::RELAY_OWNER.sync_scope(local, || relay.receive(conversation, message))
    }

    pub(super) fn has_device_capabilities(&self) -> bool {
        self.device_capabilities.negotiated()
    }

    pub(super) fn has_voice_handoff(&self) -> bool {
        self.voice_negotiated
    }

    pub(super) fn needs_clock_publication(&mut self) -> bool {
        if !self.has_device_capabilities() {
            return false;
        }
        let offset = self
            .reader
            .get_ref()
            .0
            .device_clock()
            .map(|sample| sample.offset().local_minus_utc());
        self.observe_clock_offset(offset);
        self.device_capabilities.needs_publication()
    }

    pub(super) fn pin_spatial_focus(&mut self, operation: &str, utterance: u32) {
        if !kiki_spatial::enabled() {
            return;
        }
        if let Some((id, _)) = self
            .shared
            .as_ref()
            .and_then(|shared| shared.cursor.ready())
        {
            self.spatial_focus
                .pin(id, operation, utterance, kiki_spatial::pin());
        }
    }

    fn device_catalog(&self) -> Value {
        let mut catalog = device_capabilities::clock_catalog(self.clock_offset.flatten());
        if self.spatial_published {
            catalog["capabilities"].as_array_mut().unwrap().push(serde_json::json!({
                "id":device_capabilities::SPATIAL,"readOnly":true,
                "tool":{"type":"function","name":"read_selected_object","description":"Read the object selected when the user pressed to speak. Distinguish current, last_seen and unavailable. Positions are in the local OpenXR reference space in meters.",
                "parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}
            }));
        }
        catalog
    }

    fn observe_clock_offset(&mut self, offset: Option<i32>) {
        let spatial = kiki_spatial::enabled();
        if self.clock_offset != Some(offset) || self.spatial_published != spatial {
            if !spatial {
                self.spatial_focus.0.clear();
            }
            self.spatial_published = spatial;
            self.clock_offset = Some(offset);
            self.device_capabilities
                .set_local_catalog(&self.device_catalog());
        }
    }

    pub(super) fn publish_device_clock(&mut self, request: u32) -> Value {
        self.needs_clock_publication();
        self.device_capabilities.expect_publication(request);
        let mut message = self.device_catalog();
        message["type"] = serde_json::json!("capability_publish_v2");
        message["request_id"] = serde_json::json!(request);
        message
    }

    pub(super) fn receive_device_capability(
        &mut self,
        message: &Value,
    ) -> io::Result<Option<Value>> {
        if !self.device_capabilities.negotiated() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unnegotiated Rio capability frame",
            ));
        }
        self.reader
            .get_ref()
            .0
            .validate_shared_server_frame(message)?;
        let sample = self.reader.get_ref().0.device_clock();
        self.observe_clock_offset(sample.as_ref().map(|s| s.offset().local_minus_utc()));
        let conversation = self
            .shared
            .as_ref()
            .and_then(|shared| shared.cursor.ready())
            .map(|(id, _)| id);
        if kiki_spatial::enabled() && message["capability_id"] == device_capabilities::SPATIAL {
            if let Some(id) = conversation {
                let focus = self.spatial_focus.get(id, &message["arguments"]);
                return Ok(self
                    .device_capabilities
                    .receive_spatial(message, id, || kiki_spatial::answer(focus)));
            }
            return Ok(None);
        }
        Ok(self.device_capabilities.receive(message, conversation, || {
            sample.map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        }))
    }

    pub(super) fn waiting_for_catchup(&self) -> bool {
        self.shared.as_ref().is_some_and(|shared| {
            shared.cursor.ready().is_none() || (self.voice_negotiated && self.voice_state.is_none())
        })
    }

    /// Handles shared envelopes before passing ordinary v3 voice frames to Attachment.
    pub(super) fn accept_shared(&mut self, message: &Value) -> io::Result<bool> {
        let Some(shared) = &mut self.shared else {
            return Ok(false);
        };
        match message["type"].as_str() {
            Some(kiki_desktop_contracts::general_settings::REPLY) => {
                self.reader
                    .get_ref()
                    .0
                    .validate_shared_server_frame(message)?;
                if let Some(channel) = &mut self.general {
                    channel.receive(message);
                }
                Ok(true)
            }
            Some("reply")
                if self
                    .feedback_start
                    .as_ref()
                    .is_some_and(|(request, _, _)| message["request_id"] == *request) =>
            {
                // The turn number belongs to this installation only after admission.
                super::validate_server(message).map_err(io::Error::other)?;
                if let (Some(sink), Some((_, op, id))) =
                    (&self.feedback, self.feedback_start.take())
                {
                    if message["result"] == "ok"
                        && message["reason"] == "input_admitted"
                        && message["operation_id"] == op
                    {
                        sink(&op, id, None);
                    }
                }
                Ok(false)
            }
            Some("feedback_voice_result") => {
                let sink = self
                    .feedback
                    .as_ref()
                    .ok_or_else(|| io::Error::other("Unnegotiated Rio feedback result"))?;
                self.reader
                    .get_ref()
                    .0
                    .validate_shared_server_frame(message)?;
                let (Some(op), Some(id)) = (
                    message["operation_id"].as_str(),
                    message["utterance_id"].as_i64(),
                ) else {
                    return Err(io::Error::other("Invalid Rio feedback result"));
                };
                sink(op, id as i32, Some(message));
                Ok(true)
            }
            Some("activity_state" | "activity_reply") => {
                if !self.activities.enabled() || shared.cursor.ready().is_none() {
                    return Err(io::Error::other(
                        "Rio activity received before negotiated recovery",
                    ));
                }
                self.reader
                    .get_ref()
                    .0
                    .validate_shared_server_frame(message)?;
                if shared
                    .cursor
                    .ready()
                    .is_some_and(|(id, _)| message["conversation_id"] == id)
                {
                    if message["type"] == "activity_state" {
                        match self.activities.receive_state(message) {
                            SnapshotEffect::Applied => {
                                self.publish_activity();
                                if !self.activities.awaiting_list() {
                                    if let Some(request) =
                                        self.activity_list.take().and_then(|list| list.request)
                                    {
                                        let result = self.activities.snapshot().cloned().ok_or_else(||
                                            io::Error::other("Rio activity list did not provide a current snapshot"));
                                        let _ = request.result.send(result);
                                    }
                                }
                            }
                            SnapshotEffect::Ignored => {}
                            SnapshotEffect::ListRequired => self.recover_activity(),
                        }
                    } else {
                        self.finish_activity(message)?;
                    }
                }
                Ok(true)
            }
            Some(voice_handoff::STATE | voice_handoff::REPLY) => {
                if !self.voice_negotiated {
                    return Err(io::Error::other("Unnegotiated Rio voice handoff frame"));
                }
                self.reader
                    .get_ref()
                    .0
                    .validate_shared_server_frame(message)?;
                let (id, _) = shared.cursor.ready().ok_or_else(|| {
                    io::Error::other("Rio voice handoff before conversation recovery")
                })?;
                if message["type"] == voice_handoff::STATE {
                    let next = voice_handoff::role(message, id, self.voice_state)
                        .ok_or_else(|| io::Error::other("Invalid Rio voice role"))?;
                    if next.role != VoiceRole::Owner {
                        self.observes_only = true;
                    }
                    self.voice_state = Some(next);
                    self.publish_conversation();
                    #[cfg(windows)]
                    if let Some(trace) = self.voice_trace() {
                        trace.role(next);
                    }
                } else if self
                    .pending_voice
                    .as_ref()
                    .is_some_and(|(request, _)| message["request_id"] == *request)
                {
                    let (_, request) = self.pending_voice.take().expect("matched voice selection");
                    let confirmed = message["result"] == "ok"
                        && message["conversation_id"] == id
                        && id == request.target.id
                        && self.voice_state.is_some_and(|state| {
                            state.role == VoiceRole::Owner
                                && request.target.voice.is_some_and(|old| {
                                    state.revision > old.revision
                                        || (old.role == VoiceRole::Owner && state == old)
                                })
                                && message["voice_revision"]
                                    .as_str()
                                    .and_then(|value| value.parse().ok())
                                    == Some(state.revision)
                        });
                    #[cfg(windows)]
                    if let Some(trace) = &mut self.voice_trace {
                        trace.selection(confirmed);
                    }
                    if confirmed {
                        self.selected_voice = Some(request);
                    } else {
                        let _ = request
                            .result
                            .send(Err(io::Error::other(voice_handoff::failure(message))));
                    }
                }
                Ok(true)
            }
            Some("status") => {
                shared.status_seen = true;
                Ok(false)
            }
            Some(
                "conversation_snapshot"
                | "conversation_history"
                | "conversation_ready"
                | "conversation_event"
                | "conversation_restart_reply",
            ) => {
                self.reader
                    .get_ref()
                    .0
                    .validate_shared_server_frame(message)?;
                if message["type"] == "conversation_restart_reply" {
                    if self
                        .pending_restart
                        .as_ref()
                        .is_some_and(|(id, _)| message["request_id"] == *id)
                    {
                        let (_, request) =
                            self.pending_restart.take().expect("matching restart reply");
                        let seq = message["seq"]
                            .as_str()
                            .and_then(|seq| seq.parse::<u64>().ok());
                        let confirmed = message["result"] == "ok"
                            && shared.cursor.ready().is_some_and(|(id, last)| {
                                id != request.target.id
                                    && message["conversation_id"] == id
                                    && seq.is_some_and(|reply| reply <= last)
                            });
                        let _ = request.result.send(if confirmed {
                            Ok(())
                        } else {
                            Err(io::Error::other(
                                "Rio did not confirm the restart of the displayed conversation",
                            ))
                        });
                    }
                } else if matches!(
                    shared.accept(message)?,
                    FrameKind::Ready | FrameKind::Restart
                ) {
                    self.activities.sync_conversation(&shared.cursor);
                    if !self.activities.awaiting_list() {
                        self.activity_list = None;
                    }
                    self.publish_activity();
                    self.publish_conversation();
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(super) fn shared_cursor(&self) -> Option<(&str, u64)> {
        self.shared.as_ref()?.cursor.ready()
    }

    fn poll_read(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<Value>> {
        loop {
            let reader = Pin::new(&mut self.reader);
            let available = std::task::ready!(reader.poll_fill_buf(cx))?;
            if available.is_empty() {
                return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
            }
            let newline = available.iter().position(|byte| *byte == b'\n');
            let count = newline.map_or(available.len(), |index| index + 1);
            if self.incoming.len() + count > 65_536 {
                return Poll::Ready(Err(io::Error::other("line too large")));
            }
            self.incoming.extend_from_slice(&available[..count]);
            Pin::new(&mut self.reader).consume(count);
            if newline.is_some() {
                let result = serde_json::from_slice(&self.incoming).map_err(io::Error::other);
                self.incoming.clear();
                return Poll::Ready(result);
            }
        }
    }

    pub(super) fn try_step(&mut self, frame: &mut ProtectedRioFrame) -> io::Result<FrameStep> {
        frame.try_step(self.reader.get_mut().0.as_mut())
    }

    pub(super) fn retire(&mut self, frame: ProtectedRioFrame) -> bool {
        frame.retire(self.reader.get_mut().0.as_mut())
    }

    pub(super) fn abort(&mut self) {
        self.general = None;
        self.core_relay = None;
        if let Some(control) = self.restart_control.take() {
            control.withdraw(&self.connection);
        }
        self.pending_restart = None;
        self.pending_activity = None;
        self.activity_list = None;
        self.pending_voice = None;
        self.selected_voice = None;
        self.voice_admission = None;
        self.reader.get_mut().0.abort();
    }
}

impl Drop for ProtectedFramed {
    fn drop(&mut self) {
        self.abort();
    }
}

#[derive(Default)]
struct SharedCatchup {
    status_seen: bool,
    cursor: Cursor,
}

impl SharedCatchup {
    fn accept(&mut self, message: &Value) -> io::Result<FrameKind> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid shared Rio sequence");
        if !self.status_seen {
            return Err(invalid());
        }
        let conversation = message["conversation_id"].as_str().ok_or_else(invalid)?;
        let sequence = message["seq"]
            .as_str()
            .and_then(|seq| seq.parse::<u64>().ok())
            .ok_or_else(invalid)?;
        let kind = FrameKind::from_wire(
            message["type"].as_str().unwrap_or_default(),
            message["event"]["type"].as_str(),
        )
        .ok_or_else(invalid)?;
        self.cursor
            .accept(kind, conversation, sequence)
            .map_err(|_| invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_spatial_call_uses_exact_capture_even_after_rejected_press() {
        let mut table = TurnFocus(Default::default());
        let a = json!({"operation_id":"op","utterance_id":1});
        let b = json!({"operation_id":"op","utterance_id":2});
        table.pin("c", "op", 1, Some(11));
        table.pin("c", "op", 2, Some(22));
        assert_eq!(table.get("c", &b), Some(&22));
        assert_eq!(table.get("c", &a), Some(&11));
        table.pin("c", "op", 2, None);
        assert_eq!(table.get("c", &b), None);
        assert_eq!(table.get("c", &a), Some(&11));
        assert_eq!(table.get("other", &a), None);
        for i in 3..12 {
            table.pin("c", "op", i, None);
        }
        assert_eq!(table.get("c", &a), None);
    }
    use crate::protected_rio_transport::ProtectedRioIo;
    use serde_json::json;

    #[derive(Default)]
    struct EnvelopeFixture(Option<crate::protected_rio_transport::VerifiedCoreRelay>);

    impl ProtectedRioIo for EnvelopeFixture {
        fn alpn(&self) -> ProtectedRioAlpn {
            ProtectedRioAlpn::SharedConversation
        }
        fn take_verified_core_relay(
            &mut self,
        ) -> Option<crate::protected_rio_transport::VerifiedCoreRelay> {
            self.0.take()
        }
        fn validate_shared_server_frame(&self, _: &Value) -> io::Result<()> {
            Ok(())
        }
        fn poll_read_plain(
            &mut self,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            unreachable!("test supplies parsed frames")
        }
        fn poll_write_ready(&self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            unreachable!("test applies direct writer admission")
        }
        fn try_queue_plain(&mut self, _: &[u8]) -> io::Result<usize> {
            unreachable!("test applies direct writer admission")
        }
        fn try_flush_tls(&mut self) -> io::Result<()> {
            unreachable!("test applies direct writer admission")
        }
        fn abort(&mut self) {}
    }

    #[tokio::test]
    async fn integration_activity_controls_fence_offline_end_and_reconnect() {
        use kiki_desktop_contracts::activity::{Activity, Selection};

        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        const CORE: &str = "123456789abcdef0123456789abcdef0";
        let control = ConversationRestart::default();
        let peer = |negotiated| {
            let mut peer = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
            let features = if negotiated {
                vec![kiki_desktop_contracts::activity::FEATURE]
            } else {
                vec![]
            };
            peer.negotiate_capabilities(&json!({ "optional_features":features }));
            peer.enable_restart(control.clone());
            peer.accept_shared(&json!({"type":"status"})).unwrap();
            for kind in ["conversation_snapshot", "conversation_ready"] {
                peer.accept_shared(&json!({"type":kind,"conversation_id":CONVERSATION,"seq":"0"}))
                    .unwrap();
            }
            peer
        };
        let activity = |revision: &str, state: &str, selection: Value, ready: bool| {
            let cores = if ready {
                json!([{"activity":"dcs","core_ref": CORE, "name":"Fixture Core", "availability":"unavailable"}])
            } else {
                json!([])
            };
            json!({"type":"activity_state", "conversation_id":CONVERSATION, "activity_revision": revision,
                "state_revision":state, "selection":selection, "cores":cores})
        };
        let initial = activity("0", "0", Value::Null, true);
        let mut unauthorized = peer(false);
        assert!(unauthorized.accept_shared(&initial).is_err());
        assert!(control.activity().is_none());
        assert!(control
            .change_activity("invalid", CONVERSATION, Operation::List)
            .await
            .is_err());
        drop(unauthorized);

        let mut authorized = peer(true);
        authorized.accept_shared(&initial).unwrap();
        let (epoch, _, _) = control.activity().unwrap();
        let start = {
            let control = control.clone();
            let epoch = epoch.clone();
            tokio::spawn(async move {
                control
                    .change_activity(
                        &epoch,
                        CONVERSATION,
                        Operation::Start {
                            activity: Activity::Dcs,
                            activity_revision: "0".into(),
                            target: None,
                        },
                    )
                    .await
            })
        };
        let mut attachment = Attachment::after_handshake(1);
        authorized.change_activity(control.receive_activity().await.unwrap(), &mut attachment);
        let frame = attachment.outgoing_front().unwrap();
        assert_eq!(frame["op"], "start");
        assert_eq!(frame["activity_revision"], "0");
        assert!(authorized.activity_write_is_current(frame));
        let id = frame["request_id"].clone();
        attachment.acknowledge_write();
        authorized
            .accept_shared(&activity(
                "1",
                "1",
                json!({"activity":"dcs","core_ref":CORE,"availability":"unavailable"}),
                true,
            ))
            .unwrap();
        authorized.accept_shared(&json!({"type":"activity_reply","request_id":id,
            "conversation_id":CONVERSATION,"result":"ok","activity_revision":"1","state_revision":"1"})).unwrap();
        assert!(matches!(
            start.await.unwrap().unwrap().selection,
            Some(Selection::Module { .. })
        ));

        authorized
            .accept_shared(&activity(
                "1",
                "2",
                json!({"activity":"dcs","core_ref":CORE,"availability":"offline"}),
                false,
            ))
            .unwrap();
        let end = {
            let control = control.clone();
            let epoch = epoch.clone();
            tokio::spawn(async move {
                control
                    .change_activity(
                        &epoch,
                        CONVERSATION,
                        Operation::End {
                            activity: Activity::Dcs,
                            activity_revision: "1".into(),
                        },
                    )
                    .await
            })
        };
        authorized.change_activity(control.receive_activity().await.unwrap(), &mut attachment);
        let frame = attachment.outgoing_front().unwrap();
        assert_eq!(frame["op"], "end");
        assert_eq!(frame["activity_revision"], "1");
        let id = frame["request_id"].clone();
        attachment.acknowledge_write();
        authorized
            .accept_shared(&activity("2", "3", Value::Null, false))
            .unwrap();
        authorized.accept_shared(&json!({"type":"activity_reply","request_id":id,
            "conversation_id":CONVERSATION,"result":"ok","activity_revision":"2","state_revision":"3"})).unwrap();
        assert!(end.await.unwrap().unwrap().selection.is_none());

        drop(authorized);
        let mut replacement = peer(true);
        replacement
            .accept_shared(&activity("2", "4", Value::Null, true))
            .unwrap();
        let (replacement_epoch, _, state) = control.activity().unwrap();
        assert_ne!(replacement_epoch, epoch);
        assert!(state.selection.is_none());
        assert!(control
            .change_activity(
                &epoch,
                CONVERSATION,
                Operation::End {
                    activity: Activity::Dcs,
                    activity_revision: "2".into(),
                }
            )
            .await
            .is_err());
        assert!(attachment.outgoing_front().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn parked_integration_ends_offline_and_recovers_missing_state_without_replay() {
        use super::super::Peer;
        use crate::runtime::{AudioAbortReason, AudioPlaybackSink, AudioTerminal};
        use kiki_desktop_contracts::activity::Activity;
        use std::time::Duration;
        use tokio::sync::{mpsc, oneshot};

        struct Wire {
            incoming: mpsc::UnboundedReceiver<Vec<u8>>,
            outgoing: mpsc::UnboundedSender<Value>,
        }

        impl ProtectedRioIo for Wire {
            fn alpn(&self) -> ProtectedRioAlpn {
                ProtectedRioAlpn::SharedConversation
            }
            fn validate_shared_server_frame(&self, _: &Value) -> io::Result<()> {
                Ok(())
            }
            fn poll_read_plain(
                &mut self,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                if let Some(bytes) = std::task::ready!(self.incoming.poll_recv(cx)) {
                    buf.put_slice(&bytes);
                }
                Poll::Ready(Ok(()))
            }
            fn poll_write_ready(&self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
            fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let message = serde_json::from_slice(bytes).map_err(io::Error::other)?;
                self.outgoing.send(message).map_err(io::Error::other)?;
                Ok(bytes.len())
            }
            fn try_flush_tls(&mut self) -> io::Result<()> {
                Ok(())
            }
            fn abort(&mut self) {}
        }
        struct SilentSink;
        impl AudioPlaybackSink for SilentSink {
            fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
                unreachable!("fixture never opens audio")
            }
            fn write_samples(&self, _: u64, _: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
                unreachable!("fixture never writes audio")
            }
            fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
                unreachable!("fixture never opens audio")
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

        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        const CORE: &str = "123456789abcdef0123456789abcdef0";
        let (server, incoming) = mpsc::unbounded_channel();
        let (outgoing, mut requests) = mpsc::unbounded_channel();
        let control = ConversationRestart::default();
        let mut socket = ProtectedFramed::new(Box::new(Wire { incoming, outgoing }));
        socket.negotiate_capabilities(&json!({
            "optional_features": [kiki_desktop_contracts::activity::FEATURE, voice_handoff::FEATURE]
        }));
        socket.enable_restart(control.clone());
        socket.accept_shared(&json!({"type":"status"})).unwrap();
        for kind in ["conversation_snapshot", "conversation_ready"] {
            socket
                .accept_shared(&json!({"type":kind,"conversation_id":CONVERSATION,"seq":"0"}))
                .unwrap();
        }
        socket.accept_shared(&json!({
            "type":"activity_state","conversation_id":CONVERSATION,"activity_revision":"1","state_revision":"2",
            "selection":{"activity":"dcs","core_ref":CORE,"availability":"offline"},"cores":[]
        })).unwrap();
        let (epoch, _, _) = control.activity().unwrap();
        let peer = Peer {
            socket: PeerSocket::Protected(Box::new(socket)),
            instance: None,
            attachment: Attachment::after_handshake(1),
            mode: "general".into(),
            delivery: None,
            last_output_id: 0,
            lease: None,
            capture: None,
            voice_media: None,
            partial: None,
            protected_write: None,
            test_write_limit: None,
            closed: false,
            sink: Arc::new(SilentSink),
            operation_floor: 0,
            held_grant: None,
            pending_media_withdrawal: None,
            first_status_operation: None,
            unsettled_end: None,
        };
        let (claim, parked) = oneshot::channel();
        let owner = tokio::spawn(peer.wait_for_runtime(parked));
        let request_end = |epoch: String| {
            let control = control.clone();
            tokio::spawn(async move {
                control
                    .change_activity(
                        &epoch,
                        CONVERSATION,
                        Operation::End {
                            activity: Activity::Dcs,
                            activity_revision: "1".into(),
                        },
                    )
                    .await
            })
        };
        let send = |message: Value| {
            let frame = Framed::encode_line(&message).unwrap();
            server.send(frame).unwrap();
        };
        let ended = request_end(epoch.clone());
        let on_wire = tokio::time::timeout(Duration::from_secs(2), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(on_wire["op"], "end");
        assert_eq!(on_wire["activity_revision"], "1");
        // Rio applied End but the state for that reply was lost. Prove that
        // the parked peer sends List and keeps controls fenced meanwhile.
        send(
            json!({"type":"activity_reply","request_id":on_wire["request_id"],
            "conversation_id":CONVERSATION,"result":"ok","activity_revision":"2","state_revision":"3"}),
        );
        let list = tokio::time::timeout(Duration::from_secs(2), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(list["op"], "list");
        assert_ne!(list["request_id"], on_wire["request_id"]);
        assert!(ended.await.unwrap().is_err());
        assert!(control.activity().is_none());
        assert!(request_end(epoch).await.unwrap().is_err());
        send(
            json!({"type":"activity_reply","request_id":list["request_id"],
            "conversation_id":CONVERSATION,"result":"ok","activity_revision":"2","state_revision":"3"}),
        );
        send(
            json!({"type":"activity_state","conversation_id":CONVERSATION,
            "activity_revision":"2","state_revision":"3","selection":null,"cores":[]}),
        );
        tokio::time::timeout(Duration::from_secs(2), async {
            while control.activity().is_none() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::advance(Duration::from_secs(6)).await;
        assert!(control.activity().unwrap().2.selection.is_none());
        assert!(requests.try_recv().is_err());
        let (reclaimed, runtime) = oneshot::channel();
        claim.send(reclaimed).ok().unwrap();
        let mut successor = runtime.await.unwrap();
        successor.apply_parked_control(&json!({"type":"activity_state","conversation_id":CONVERSATION,
            "activity_revision":"2","state_revision":"4","selection":null,
            "cores":[{"activity":"dcs","core_ref":CORE,"name":"Replacement Core","availability":"unavailable"}]})).await.unwrap();
        let (_, _, snapshot) = control.activity().unwrap();
        assert!(snapshot.selection.is_none());
        assert_eq!(snapshot.cores.len(), 1);
        owner.await.unwrap();
    }

    #[test]
    fn old_only_rio_keeps_shared_conversation_without_publication() {
        use crate::protected_rio_transport::verified_core_relay::relay_fixture;
        let mut peer = ProtectedFramed::new(Box::new(EnvelopeFixture(Some(relay_fixture(
            "core",
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        )))));
        assert!(peer.offers_core_relay());
        // An old server selects only the intersection with this publisher's offer.
        let selected = json!({"optional_features":["activity-selection/1"]});
        assert_eq!(
            peer.confirm_core_relay(&selected).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        let selected = json!({"optional_features":[kiki_desktop_contracts::activity::FEATURE]});
        peer.confirm_core_relay(&selected).unwrap();
        peer.negotiate_capabilities(&selected);
        peer.accept_shared(&json!({"type":"status"})).unwrap();
        for kind in ["conversation_snapshot", "conversation_ready"] {
            assert!(peer.accept_shared(&json!({"type":kind,"conversation_id":"0123456789abcdef0123456789abcdef","seq":"0"})).unwrap());
        }
        assert!(peer.activities.enabled());
        assert!(!peer.needs_clock_publication());
        assert!(peer
            .refresh_core_relay(true, || panic!("unexpected publication"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn shared_core_relay_requires_grant_and_submits_only_after_publish_reply() {
        use crate::protected_rio_transport::verified_core_relay::{
            relay_fixture, ACTIVITY_FEATURE, FEATURE, NOTICE_FEATURE, RECORDS_FEATURE,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        use kiki_desktop_contracts::activity::MODULE_FEATURE;

        let hello = json!({"optional_features":[FEATURE, MODULE_FEATURE, ACTIVITY_FEATURE, NOTICE_FEATURE, RECORDS_FEATURE]});
        let mut ungranted = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
        assert!(!ungranted.offers_core_relay());
        assert!(ungranted.confirm_core_relay(&hello).is_err());
        let writes = Arc::new(AtomicUsize::new(0));
        let mut peer = ProtectedFramed::new(Box::new(EnvelopeFixture(Some(relay_fixture(
            "original",
            writes.clone(),
        )))));
        assert!(peer.offers_core_relay());
        let old = json!({"optional_features":[FEATURE, MODULE_FEATURE, ACTIVITY_FEATURE, NOTICE_FEATURE]});
        assert_eq!(
            peer.confirm_core_relay(&old).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        peer.confirm_core_relay(&hello).unwrap();
        assert!(peer.refresh_core_relay(true, || Some(4)).unwrap().is_none());
        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        peer.accept_shared(&json!({"type":"status"})).unwrap();
        for kind in ["conversation_snapshot", "conversation_ready"] {
            peer.accept_shared(&json!({"type":kind,"conversation_id":CONVERSATION,"seq":"0"}))
                .unwrap();
        }
        let publication = peer.refresh_core_relay(true, || Some(4)).unwrap().unwrap();
        assert_eq!(publication["source_instance_id"], "original");
        let definition = &publication["activity_definition"];
        assert_eq!(definition["activity_id"], "dcs");
        let revision = definition["definition_revision"].as_str().unwrap();
        assert_eq!(revision.len(), 32);
        assert!(uuid::Uuid::parse_str(revision).is_ok());
        let instructions = definition["instructions"].as_str().unwrap();
        assert!(instructions.chars().count() <= 2048);
        assert!(instructions.contains("Use a fresh authorized query"));
        assert!(instructions.contains("An earlier instruction does not authorize an action"));
        assert!(instructions.contains("Use the simulator clock for mission or unspecified time."));
        assert!(
            instructions.contains("If a source is unavailable, say the readings are unavailable.")
        );
        let call = json!({"type":"core_relay_invoke","conversation_id":CONVERSATION,"publication_id":"p1",
            "provider_id":"provider","capability_id":"flight_state","read_only":true,"arguments":{},"call_id":"1"});
        assert_eq!(
            peer.receive_core_relay(&call).unwrap().unwrap()["result"],
            "rejected"
        );
        peer.receive_core_relay(
            &json!({"type":"core_relay_publish_reply","request_id":4,"provider_id":"provider",
            "publication_id":"p1","result":"ok"}),
        )
        .unwrap();
        assert_eq!(
            peer.receive_core_relay(&call).unwrap().unwrap()["result"],
            "executed"
        );
        assert_eq!(
            peer.receive_core_relay(&call).unwrap().unwrap()["result"],
            "rejected"
        );
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        peer.abort();
        assert!(peer.receive_core_relay(&call).is_err());
    }

    #[test]
    fn shared_device_clock_keeps_capability_frames_out_of_the_conversation_cursor() {
        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        const PROVIDER: &str = "22222222222222222222222222222222";
        const REVISION: &str = "33333333333333333333333333333333";
        let mut peer = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
        peer.negotiate_capabilities(&json!({"optional_features": [device_capabilities::FEATURE]}));
        peer.accept_shared(&json!({"type": "status"})).unwrap();
        for kind in ["conversation_snapshot", "conversation_ready"] {
            assert!(peer
                .accept_shared(&json!({
                    "type": kind, "conversation_id": CONVERSATION, "seq": "0"
                }))
                .unwrap());
        }
        let publication = peer.publish_device_clock(3);
        peer.receive_device_capability(&json!({
            "type": "capability_publish_reply", "request_id": 3, "result": "ok",
            "provider_id": PROVIDER, "publication_id": REVISION
        }))
        .unwrap();
        peer.receive_device_capability(&json!({
            "type": "capability_availability", "conversation_id": CONVERSATION,
            "providers": [{"provider_id": PROVIDER, "capabilities": publication["capabilities"]}]
        }))
        .unwrap();
        let invoke = json!({
            "type": "capability_invoke", "conversation_id": CONVERSATION,
            "provider_id": PROVIDER, "publication_id": REVISION, "capability_id": "read_device_clock",
            "read_only": true, "arguments": {}, "call_id": "7"
        });
        let lower = chrono::Utc::now().timestamp_millis();
        let result = peer.receive_device_capability(&invoke).unwrap().unwrap();
        let upper = chrono::Utc::now().timestamp_millis();
        assert_eq!(result["call_id"], "7");
        assert_eq!(result["provider_id"], PROVIDER);
        assert!(peer.receive_device_capability(&invoke).unwrap().is_none());
        let clock =
            chrono::DateTime::parse_from_rfc3339(result["output"]["local_time"].as_str().unwrap())
                .unwrap();
        assert!((lower..=upper).contains(&clock.timestamp_millis()));
        assert!(peer
            .accept_shared(&json!({
                "type": "conversation_event", "conversation_id": CONVERSATION, "seq": "1",
                "event": {"type": "state"}
            }))
            .unwrap());
    }

    #[test]
    fn feedback_private_voice_requires_negotiation_and_local_input() {
        let mut socket = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
        for kind in ["status", "conversation_snapshot", "conversation_ready"] {
            socket.accept_shared(&json!({"type":kind,"conversation_id":"0123456789abcdef0123456789abcdef","seq":"0"})).unwrap();
        }
        let result = json!({"type":"feedback_voice_result","operation_id":"123456789abcdef0123456789abcdef0","utterance_id":7,"result":"ignored"});
        assert!(socket.accept_shared(&result).is_err());
        let (send, events) = std::sync::mpsc::channel();
        socket.feedback = Some(Arc::new(move |op, id, reply| {
            send.send((op.to_owned(), id, reply.cloned())).unwrap()
        }));
        let mut features = vec![];
        socket.offer_feedback(true, &mut features);
        assert_eq!(features, ["feedback-outbox/1"]);
        socket.negotiate_capabilities(&json!({"optional_features":features}));
        let mut start = json!({"type":"utterance_start","request_id":2,"operation_id":result["operation_id"],"utterance_id":7});
        socket.feedback_started(&start);
        assert!(events.try_recv().is_err());
        assert!(!socket.accept_shared(&json!({"type":"reply","request_id":2,"operation_id":result["operation_id"],"result":"not_ready","reason":"media_not_ready"})).unwrap());
        assert!(events.try_recv().is_err());
        start["request_id"] = json!(3);
        socket.feedback_started(&start);
        assert!(!socket.accept_shared(&json!({"type":"reply","request_id":3,"operation_id":result["operation_id"],"result":"ok","reason":"input_admitted"})).unwrap());
        assert!(socket.accept_shared(&result).unwrap());
        let op = result["operation_id"].as_str().unwrap().to_owned();
        assert_eq!(events.try_recv().unwrap(), (op.clone(), 7, None));
        assert_eq!(events.try_recv().unwrap(), (op, 7, Some(result.clone())));
        socket.negotiate_capabilities(&json!({}));
        socket.feedback_started(&start);
        assert!(events.try_recv().is_err());
        assert!(socket.accept_shared(&result).is_err());
    }

    #[tokio::test]
    async fn shared_voice_handoff_keeps_integration_observing_until_media_admission() {
        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        let control = ConversationRestart::default();
        let mut socket = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
        socket.negotiate_capabilities(&json!({"optional_features":[voice_handoff::FEATURE]}));
        socket.enable_restart(control.clone());
        for kind in ["status", "conversation_snapshot", "conversation_ready"] {
            socket
                .accept_shared(&json!({
                    "type": kind, "conversation_id": CONVERSATION, "seq":"2",
                }))
                .unwrap();
        }
        assert!(socket.waiting_for_catchup());
        let state = |revision, role| {
            json!({
                "type": voice_handoff::STATE, "conversation_id": CONVERSATION,
                "voice_revision": revision, "role": role,
            })
        };
        assert!(!socket.owns_live_feedback());
        socket.media_admitted = true;
        assert!(!socket.owns_live_feedback());
        socket.accept_shared(&state("4", "observer")).unwrap();
        assert!(!socket.owns_live_feedback());
        let finished = control.select_voice().unwrap();
        socket.select_voice(control.receive().await.unwrap(), |id, revision| {
            assert_eq!((id, revision), (CONVERSATION, 4));
            Ok(3)
        });
        socket.accept_shared(&state("5", "owner")).unwrap();
        assert!(socket.observes_only);
        socket
            .accept_shared(&json!({
                "type": voice_handoff::REPLY, "request_id":3, "result":"ok",
                "conversation_id": CONVERSATION, "voice_revision":"5",
            }))
            .unwrap();
        let request = socket.take_selected_voice().expect("correlated selection");
        socket.expect_voice_admission(4, request);
        assert!(socket.observes_only);
        assert_eq!(
            socket.confirm_voice_admission(
                &json!({"type":"reply", "request_id":4, "result":"ok"}),
                true
            ),
            Some(true)
        );
        assert!(!socket.observes_only);
        assert!(finished.await.is_ok());
        assert!(socket.owns_live_feedback());
        socket
            .accept_shared(&json!({
                "type":"conversation_event", "conversation_id":CONVERSATION, "seq":"3",
                "event":{"type":"state"},
            }))
            .unwrap();
    }

    #[tokio::test]
    async fn shared_observer_restart_requires_the_same_socket_and_ordered_result() {
        const OLD: &str = "0123456789abcdef0123456789abcdef";
        const NEW: &str = "11111111111111111111111111111111";
        let control = ConversationRestart::default();
        let mut observer = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
        observer.observe_only();
        observer.enable_restart(control.clone());
        assert!(control.restart_conversation().is_err());
        observer.accept_shared(&json!({"type": "status"})).unwrap();
        observer
            .accept_shared(&json!({
                "type": "conversation_snapshot", "conversation_id": OLD, "seq": "2"
            }))
            .unwrap();
        // History is consumed here before the runtime can dispatch media or commands.
        for (seq, event_type) in [("0", "state"), ("2", "outcome")] {
            assert!(observer
                .accept_shared(&json!({
                    "type": "conversation_history", "conversation_id": OLD, "seq": seq,
                    "event": {"type": event_type}
                }))
                .unwrap());
            assert!(observer.waiting_for_catchup());
        }
        assert!(control.restart_conversation().is_err());
        observer
            .accept_shared(&json!({
                "type": "conversation_ready", "conversation_id": OLD, "seq": "2"
            }))
            .unwrap();

        let waiting = control.restart_conversation().unwrap();
        let request = control.receive().await.unwrap();
        let mut attachment = crate::runtime::rio_v3_attachment::Attachment::after_handshake(1);
        observer.restart(request, |conversation| {
            attachment.queue_conversation_restart(conversation)
        });
        assert_eq!(
            attachment.outgoing_front(),
            Some(&json!({
                "type": "conversation_restart", "request_id": 3, "conversation_id": OLD
            }))
        );
        attachment.acknowledge_write();
        let duplicate = control.restart_conversation().unwrap();
        observer.restart(control.receive().await.unwrap(), |_| {
            panic!("duplicate write")
        });
        assert!(duplicate.await.is_err());
        observer
            .accept_shared(&json!({
                "type": "conversation_event", "conversation_id": NEW, "seq": "3",
                "event": {"type": "restarted"}
            }))
            .unwrap();
        observer
            .accept_shared(&json!({
                "type": "conversation_restart_reply", "request_id": 3,
                "conversation_id": NEW, "seq": "3", "result": "ok"
            }))
            .unwrap();
        waiting.await.unwrap();
        assert!(attachment.outgoing_front().is_none());

        let replaced = control.restart_conversation().unwrap();
        let request = control.receive().await.unwrap();
        observer.abort();
        assert!(control.restart_conversation().is_err());
        let mut replacement = ProtectedFramed::new(Box::new(EnvelopeFixture::default()));
        replacement.restart(request, |_| {
            panic!("restart moved to the replacement socket")
        });
        assert!(replaced.await.is_err());
    }

    #[test]
    fn protected_rio_shared_history_requires_catchup_before_live_events() {
        const CONVERSATION: &str = "0123456789abcdef0123456789abcdef";
        const NEXT: &str = "11111111111111111111111111111111";
        let message = |kind, conversation, sequence, event| {
            json!({
                "type": kind, "conversation_id": conversation, "seq": sequence,
                "event": {"type": event}
            })
        };
        let mut catchup = SharedCatchup::default();
        let snapshot = json!({
            "type":"conversation_snapshot", "conversation_id":CONVERSATION, "seq":"3",
            "state":{"operation_id":null,"activity":null}, "history_truncated":false
        });
        assert!(catchup.accept(&snapshot).is_err());
        catchup.status_seen = true;
        catchup.accept(&snapshot).unwrap();
        let history = message("conversation_history", CONVERSATION, "2", "transcript");
        catchup.accept(&history).unwrap();
        assert!(catchup.accept(&history).is_err());
        let live = message("conversation_event", CONVERSATION, "4", "state");
        assert!(catchup.accept(&live).is_err());
        catchup
            .accept(&message("conversation_ready", CONVERSATION, "3", ""))
            .unwrap();
        catchup.accept(&live).unwrap();
        assert!(catchup.accept(&live).is_err());
        catchup
            .accept(&message("conversation_event", NEXT, "5", "restarted"))
            .unwrap();
        assert!(catchup
            .accept(&message("conversation_event", CONVERSATION, "6", "state"))
            .is_err());
        catchup
            .accept(&message("conversation_event", NEXT, "6", "state"))
            .unwrap();
    }
}
