use super::{
    wire::{is_mutation, is_scoped_settings_operation, read_frame, write_frame, Reader},
    AdminError, Credential, Endpoint, Identity, Limits, Projection,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::BufReader,
    sync::{mpsc, oneshot, watch},
    time::Instant,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservationStatus {
    Hydrating,
    Current,
    Stale,
    Unavailable,
}
#[derive(Clone, Debug)]
pub struct Observation {
    pub status: ObservationStatus,
    pub projections: BTreeMap<String, Projection>,
    /// A snapshot never proves the continuity/completeness of retained history.
    pub history_gap: bool,
    pub last_error: Option<String>,
}
struct Command {
    kind: String,
    payload: Value,
    reply: oneshot::Sender<Result<Value, AdminError>>,
    _bytes: tokio::sync::OwnedSemaphorePermit,
}
struct PendingRequest {
    reply: oneshot::Sender<Result<Value, AdminError>>,
    mutation: bool,
    deadline: Instant,
    kind: String,
    subscription_id: Option<String>,
}
#[derive(Clone)]
pub struct AdminClient {
    #[cfg(windows)]
    peer_process: super::PeerProcess,
    commands: mpsc::Sender<Command>,
    observation: watch::Receiver<Observation>,
    budget: Arc<tokio::sync::Semaphore>,
    attachment: Value,
    ready: watch::Receiver<Option<Identity>>,
    close_requested: watch::Sender<bool>,
    close_result: watch::Receiver<Option<bool>>,
}
impl AdminClient {
    pub async fn connect(
        endpoint: &Endpoint,
        target: &str,
        credential: &Credential,
        domains: Vec<String>,
    ) -> Result<Self, AdminError> {
        Self::connect_inner(endpoint, target, credential, domains, true).await
    }
    /// Authenticated one-shot commands without subscription/settings admission.
    #[cfg(windows)]
    pub async fn connect_commands(
        endpoint: &Endpoint,
        target: &str,
        credential: &Credential,
    ) -> Result<Self, AdminError> {
        Self::connect_inner(endpoint, target, credential, vec![], false).await
    }
    async fn connect_inner(
        endpoint: &Endpoint,
        target: &str,
        credential: &Credential,
        domains: Vec<String>,
        observing: bool,
    ) -> Result<Self, AdminError> {
        let limits = Limits::default();
        #[cfg(target_os = "macos")]
        let connecting = endpoint.connect();
        #[cfg(windows)]
        let connecting = endpoint.connect_observed();
        let connected = tokio::time::timeout(
            Duration::from_millis(limits.attachment_timeout_ms),
            connecting,
        )
        .await
        .map_err(|_| AdminError::Timeout)??;
        #[cfg(windows)]
        let (stream, peer_process) = connected;
        #[cfg(target_os = "macos")]
        let stream = connected;
        #[cfg(all(windows, test))]
        let native_handle = {
            use std::os::windows::io::AsRawHandle;
            stream.as_raw_handle() as usize
        };
        #[cfg(target_os = "macos")]
        let (reader, mut writer) = stream.into_split();
        #[cfg(windows)]
        let (reader, mut writer) = tokio::io::split(stream);
        let mut reader = BufReader::new(reader);
        write_frame(&mut writer,&json!({"type":"hello","request_id":"hello","protocol":"integration-admin","version":5,"role":"frontend","target_id":target,"credential":credential.value()}),&limits,true).await?;
        let hello = tokio::time::timeout(
            Duration::from_millis(limits.attachment_timeout_ms),
            read_frame(&mut reader, &limits, false),
        )
        .await
        .map_err(|_| AdminError::Timeout)?;
        #[cfg(windows)]
        let hello = hello.map_err(|error| match error {
            AdminError::Unavailable => AdminError::InvalidFrame,
            other => other,
        })?;
        #[cfg(not(windows))]
        let hello = hello?;
        if hello["type"] == "error" {
            return Err(AdminError::Rejected(
                hello["code"].as_str().unwrap_or("invalid_request").into(),
            ));
        }
        if hello["type"] != "hello_reply"
            || hello["version"] != 5
            || hello["request_id"] != "hello"
            || hello["target_id"] != target
        {
            return Err(AdminError::InvalidFrame);
        }
        #[cfg(all(windows, test))]
        endpoint.confirm_attached(native_handle);
        let identity = Identity {
            target_id: target.into(),
            instance_id: hello["instance_id"]
                .as_str()
                .ok_or(AdminError::InvalidFrame)?
                .into(),
            connection_id: hello["connection_id"]
                .as_str()
                .ok_or(AdminError::InvalidFrame)?
                .into(),
            subscription_id: uuid::Uuid::new_v4().to_string(),
        };
        let initial = Observation {
            status: ObservationStatus::Hydrating,
            projections: BTreeMap::new(),
            history_gap: true,
            last_error: None,
        };
        let (state, observation) = watch::channel(initial);
        let (commands, receiver) = mpsc::channel(limits.max_pending_requests);
        let (ready, ready_observation) = watch::channel(None);
        let (close_requested, close) = watch::channel(false);
        let (finished, close_result) = watch::channel(None);
        let client = Self {
            #[cfg(windows)]
            peer_process,
            commands,
            observation,
            attachment: hello,
            ready: ready_observation,
            close_requested,
            close_result,
            budget: Arc::new(tokio::sync::Semaphore::new(limits.max_queued_bytes)),
        };
        let mut coordinator = Coordinator {
            observing,
            identity,
            domains,
            observation: state,
            commands: receiver,
            pending: HashMap::new(),
            buffer: Vec::new(),
            buffer_bytes: 0,
            hydrating: false,
            dirty: false,
            refreshes: 0,
            refresh_at: None,
            snapshot_id: None,
            limits,
            subscription_ready: false,
            ready,
            close,
        };
        tokio::spawn(async move {
            let mut reader = Reader::start(reader, false);
            let result = coordinator.run(&mut reader, &mut writer).await;
            coordinator.ready.send_replace(None);
            let retired = if result.is_ok() && *coordinator.close.borrow() {
                coordinator.unsubscribe(&mut reader, &mut writer).await
            } else {
                false
            };
            drop(writer);
            reader.stop().await;
            coordinator.observation.send_modify(|s| {
                s.status = ObservationStatus::Unavailable;
                s.last_error = result.as_ref().err().map(ToString::to_string);
            });
            for (_, pending) in coordinator.pending.drain() {
                let _ = pending.reply.send(Err(if pending.mutation {
                    AdminError::OutcomeUnknown
                } else {
                    AdminError::Unavailable
                }));
            }
            if let Err(error) = result {
                log::debug!("Integration administration attachment retired: {error}");
            }
            finished.send_replace(Some(retired));
        });
        Ok(client)
    }
    /// Schema-admitted hello reply: readiness/capabilities at attachment, not a live runtime guarantee.
    pub fn attachment(&self) -> &Value {
        &self.attachment
    }
    #[cfg(windows)]
    pub fn peer_process(&self) -> super::PeerProcess {
        self.peer_process.clone()
    }
    /// Admit a passive cleanup observer before submitting a waiting Quit.
    #[cfg(windows)]
    pub fn retirement_observer(&self) -> Result<super::RetirementObserver, AdminError> {
        let text = |key: &str| {
            self.attachment[key]
                .as_str()
                .ok_or(AdminError::InvalidFrame)
        };
        super::RetirementObserver::open(
            text("target_id")?,
            text("instance_id")?,
            text("retirement_event")?,
        )
    }
    pub fn observation(&self) -> watch::Receiver<Observation> {
        self.observation.clone()
    }
    /// Wait for the exact identity confirmed by subscription admission.
    pub async fn ready_identity(&self) -> Result<Identity, AdminError> {
        let mut ready = self.ready.clone();
        let identity = ready
            .wait_for(Option::is_some)
            .await
            .map_err(|_| AdminError::Unavailable)?
            .clone()
            .ok_or(AdminError::Unavailable)?;
        if *self.close_requested.borrow() {
            return Err(AdminError::Unavailable);
        }
        Ok(identity)
    }

    /// Fence new requests immediately and confirm only subscription retirement.
    pub fn close(&self) -> impl std::future::Future<Output = Result<(), AdminError>> + Send {
        let retirement = self.begin_retirement();
        async move {
            if retirement.await == Some(true) {
                Ok(())
            } else {
                Err(AdminError::CleanupUnconfirmed)
            }
        }
    }

    /// A receipt follows local socket and reader shutdown. Its value describes
    /// unsubscribe confirmation only. No receipt means local retirement is unproven.
    pub fn begin_retirement(&self) -> impl std::future::Future<Output = Option<bool>> + Send {
        self.close_requested.send_replace(true);
        let mut result = self.close_result.clone();
        async move { *result.wait_for(Option::is_some).await.ok()? }
    }

    /// One explicit submission only. Failure never triggers reconnect or replay.
    pub async fn request(&self, kind: &str, payload: Value) -> Result<Value, AdminError> {
        if *self.close_requested.borrow() {
            return Err(AdminError::Unavailable);
        }
        if matches!(kind, "hello" | "subscribe" | "unsubscribe" | "snapshot") {
            return Err(AdminError::InvalidFrame);
        }
        let size = serde_json::to_vec(&payload)
            .map_err(|_| AdminError::InvalidFrame)?
            .len()
            .checked_add(1024)
            .ok_or(AdminError::Overflow)?;
        if size > Limits::default().max_frame_bytes_including_lf {
            return Err(AdminError::Overflow);
        }
        let bytes = self
            .budget
            .clone()
            .try_acquire_many_owned(size as u32)
            .map_err(|_| AdminError::Overflow)?;
        let (reply, result) = oneshot::channel();
        self.commands
            .try_send(Command {
                kind: kind.into(),
                payload,
                reply,
                _bytes: bytes,
            })
            .map_err(|_| AdminError::Overflow)?;
        result.await.map_err(|_| AdminError::Unavailable)?
    }
}
struct Coordinator {
    observing: bool,
    identity: Identity,
    domains: Vec<String>,
    observation: watch::Sender<Observation>,
    commands: mpsc::Receiver<Command>,
    pending: HashMap<String, PendingRequest>,
    buffer: Vec<Projection>,
    buffer_bytes: usize,
    hydrating: bool,
    dirty: bool,
    refreshes: usize,
    refresh_at: Option<Instant>,
    snapshot_id: Option<String>,
    limits: Limits,
    subscription_ready: bool,
    ready: watch::Sender<Option<Identity>>,
    close: watch::Receiver<bool>,
}
impl Coordinator {
    fn envelope(&self, kind: &str, id: &str, payload: Value) -> Value {
        let base = json!({"target_id":self.identity.target_id,"instance_id":self.identity.instance_id,"connection_id":self.identity.connection_id});
        super::server::reply(&base, id, kind, payload)
    }
    fn matches(&self, value: &Value) -> bool {
        value["target_id"] == self.identity.target_id
            && value["instance_id"] == self.identity.instance_id
            && value["connection_id"] == self.identity.connection_id
    }
    async fn run<W: tokio::io::AsyncWrite + Unpin>(
        &mut self,
        reader: &mut Reader,
        writer: &mut W,
    ) -> Result<(), AdminError> {
        if self.observing {
            write_frame(
                writer,
                &self.envelope(
                    "subscribe",
                    "subscribe",
                    json!({"subscription_id":self.identity.subscription_id}),
                ),
                &self.limits,
                true,
            )
            .await?;
        } else {
            self.subscription_ready = true;
            self.ready.send_replace(Some(self.identity.clone()));
        }
        let subscription_deadline = Instant::now() + self.limits.request_timeout();
        let mut tick = tokio::time::interval(Duration::from_millis(25));
        loop {
            if *self.close.borrow() {
                return Ok(());
            }
            tokio::select! {
                _ = self.close.changed() => {
                    return Ok(());
                }
                frame=reader.next()=>{
                    let frame = frame?;
                    match frame["type"].as_str().ok_or(AdminError::InvalidFrame)? {
                        "subscription_ready" => {
                            let identity: Identity = serde_json::from_value(frame["identity"].clone())
                                .map_err(|_| AdminError::InvalidFrame)?;
                            if self.subscription_ready
                                || identity != self.identity
                                || frame["request_id"] != "subscribe"
                            {
                                return Err(AdminError::InvalidFrame);
                            }
                            self.subscription_ready = true;
                            self.ready.send_replace(Some(identity));
                            self.refresh_at = Some(Instant::now());
                        }
                        "state_changed" => {
                            let projection: Projection = serde_json::from_value(frame["projection"].clone())
                                .map_err(|_| AdminError::InvalidFrame)?;
                            if projection.identity != self.identity {
                                continue;
                            }
                            if !self.subscription_ready {
                                return Err(AdminError::InvalidFrame);
                            }
                            if !self.domains.contains(&projection.domain) {
                                continue;
                            }
                            if self.hydrating || self.refresh_at.is_some() {
                                self.buffer_bytes += serde_json::to_vec(&projection)
                                    .map_err(|_| AdminError::InvalidFrame)?
                                    .len();
                                self.buffer.push(projection);
                                if self.buffer.len() > self.limits.max_hydration_frames
                                    || self.buffer_bytes > self.limits.max_hydration_bytes
                                {
                                    return Err(AdminError::Overflow);
                                }
                            } else {
                                self.apply(projection, false)?;
                            }
                        }
                        "invalidated" => {
                            let identity: Identity = serde_json::from_value(frame["identity"].clone())
                                .map_err(|_| AdminError::InvalidFrame)?;
                            if identity != self.identity {
                                continue;
                            }
                            if self.domains.iter().any(|d| frame["domain"] == *d) {
                                self.invalidate();
                            }
                        }
                        _ => {
                            if !self.matches(&frame) {
                                return Err(AdminError::InvalidFrame);
                            }
                            let id = frame["request_id"]
                                .as_str()
                                .ok_or(AdminError::InvalidFrame)?.to_owned();
                            if id == "subscribe" && frame["type"] == "error" {
                                return Err(AdminError::Rejected(
                                    frame["code"].as_str().unwrap_or("unavailable").into(),
                                ));
                            }
                            if self.snapshot_id.as_deref() == Some(id.as_str()) {
                                self.snapshot_id = None;
                                self.refresh_at = None;
                                if frame["type"] != "snapshot_reply" {
                                    self.hydrating = false;
                                    self.recover_failed();
                                    continue;
                                }
                                let projections: Vec<Projection> =
                                    serde_json::from_value(frame["projections"].clone())
                                        .map_err(|_| AdminError::InvalidFrame)?;
                                if projections.len() != self.domains.len()
                                    || self.domains.iter().any(|d| {
                                        projections
                                            .iter()
                                            .filter(|p| &p.domain == d && p.identity == self.identity)
                                            .count()
                                            != 1
                                    })
                                {
                                    return Err(AdminError::InvalidFrame);
                                }
                                for p in projections {
                                    self.apply(p, true)?;
                                }
                                let buffered = std::mem::take(&mut self.buffer);
                                self.buffer_bytes = 0;
                                for p in buffered {
                                    self.apply(p, false)?;
                                }
                                self.hydrating = false;
                                if self.dirty {
                                    self.dirty = false;
                                    self.schedule_refresh();
                                } else {
                                    self.observation
                                        .send_modify(|s| s.status = ObservationStatus::Current);
                                    self.refreshes = 0;
                                }
                            } else if let Some(pending) = self.pending.get(&id) {
                                if let Some(subscription_id) = &pending.subscription_id {
                                    let live = self.ready.borrow().as_ref().is_some_and(|identity| &identity.subscription_id == subscription_id);
                                    if !live {
                                        let pending = self.pending.remove(&id).ok_or(AdminError::InvalidFrame)?;
                                        let error = if pending.mutation { AdminError::OutcomeUnknown } else { AdminError::Unavailable };
                                        let _ = pending.reply.send(Err(error));
                                        continue;
                                    }
                                    if frame["type"] != "error" && frame["subscription_id"] != *subscription_id {
                                        return Err(AdminError::InvalidFrame);
                                    }
                                }
                                if frame["type"]=="ack" && frame["operation"]!=pending.kind {return Err(AdminError::InvalidFrame);}
                            let result = if frame["type"] == "error" {
                                    if pending.mutation && frame["code"] == "unavailable" {
                                        Err(AdminError::OutcomeUnknown)
                                    } else {
                                        Err(AdminError::Rejected(
                                            frame["code"].as_str().unwrap_or("unavailable").into(),
                                        ))
                                    }
                                } else if expected_reply(
                                    &pending.kind,
                                    frame["type"].as_str().unwrap_or_default(),
                                ) {
                                    Ok(frame)
                                } else {
                                    return Err(AdminError::InvalidFrame);
                                };
                                // Only release correlation after all semantic checks.
                                // Rejection above leaves it for attachment retirement,
                                // which must classify an admitted mutation as unknown.
                                let pending=self.pending.remove(&id).ok_or(AdminError::InvalidFrame)?;
                                let _ = pending.reply.send(result);
                            }
                            // Timed-out correlation IDs are retired. Replies cannot update state.
                        }
                    }
                }
                command=self.commands.recv()=>{
                    let Some(command) = command else {
                        return Ok(());
                    };
                    if *self.close.borrow() {
                        let _ = command.reply.send(Err(AdminError::Unavailable));
                        return Ok(());
                    }
                    if self.pending.len() >= self.limits.max_pending_requests {
                        let _ = command.reply.send(Err(AdminError::Overflow));
                        continue;
                    }
                    let id = uuid::Uuid::new_v4().to_string();
                    let value = self.envelope(&command.kind, &id, command.payload);
                    if super::wire::validate(&value, true).is_err() {
                        let _ = command.reply.send(Err(AdminError::InvalidFrame));
                        continue;
                    }
                    let mutation = is_mutation(&command.kind);
                    let subscription_id = is_scoped_settings_operation(&command.kind)
                        .then(|| value["subscription_id"].as_str().expect("validated scoped request").to_owned());
                    if let Some(subscription_id) = &subscription_id {
                        if self.ready.borrow().as_ref().is_none_or(|identity| &identity.subscription_id != subscription_id) {
                            let _ = command.reply.send(Err(AdminError::Unavailable));
                            continue;
                        }
                    }
                    // Register before write: partial writes also make mutation outcomes unknown.
                    self.pending.insert(
                        id,
                        PendingRequest {
                            reply: command.reply,
                            mutation,
                            deadline: Instant::now() + self.limits.request_timeout(),
                            kind: command.kind,
                            subscription_id,
                        },
                    );
                    write_frame(writer, &value, &self.limits, true).await?;
                }
                _=tick.tick()=>{
                    let now = Instant::now();
                    if !self.subscription_ready && now >= subscription_deadline {
                        return Err(AdminError::Timeout);
                    }
                    let expired: Vec<String> = self
                        .pending
                        .iter()
                        .filter(|(_, p)| p.deadline <= now)
                        .map(|(id, _)| id.clone())
                        .collect();
                    for id in expired {
                        if let Some(p) = self.pending.remove(&id) {
                            let _ = p.reply.send(Err(if p.mutation {
                                AdminError::OutcomeUnknown
                            } else {
                                AdminError::Timeout
                            }));
                        }
                    }
                    if self.hydrating && self.refresh_at.is_some_and(|deadline| deadline <= now) {
                        self.snapshot_id = None;
                        self.hydrating = false;
                        self.recover_failed();
                    }
                    if !self.hydrating && self.refresh_at.is_some_and(|time| time <= now) {
                        self.refresh_at = None;
                        self.hydrating = true;
                        self.refreshes += 1;
                        let id = uuid::Uuid::new_v4().to_string();
                        self.snapshot_id = Some(id.clone());
                        self.refresh_at = Some(now + self.limits.request_timeout());
                        write_frame(
                            writer,
                            &self.envelope(
                                "snapshot",
                                &id,
                                json!({"subscription_id":self.identity.subscription_id,"domains":self.domains}),
                            ),
                            &self.limits,
                            true,
                        )
                        .await?;
                    }
                }
            }
        }
    }
    async fn unsubscribe<W: tokio::io::AsyncWrite + Unpin>(
        &self,
        reader: &mut Reader,
        writer: &mut W,
    ) -> bool {
        if !self.observing {
            return true;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let request = self.envelope(
            "unsubscribe",
            &id,
            json!({"subscription_id":self.identity.subscription_id}),
        );
        let retirement = async {
            write_frame(writer, &request, &self.limits, true).await?;
            loop {
                let reply = reader.next().await?;
                if reply["request_id"] == id {
                    return Ok::<_, AdminError>(
                        self.matches(&reply)
                            && reply["type"] == "ack"
                            && reply["operation"] == "unsubscribe",
                    );
                }
            }
        };
        matches!(
            tokio::time::timeout(self.limits.request_timeout(), retirement).await,
            Ok(Ok(true))
        )
    }

    fn apply(&mut self, p: Projection, snapshot: bool) -> Result<(), AdminError> {
        if p.identity != self.identity {
            return Ok(());
        }
        let old = self
            .observation
            .borrow()
            .projections
            .get(&p.domain)
            .cloned();
        if let Some(old) = old {
            if p.revision <= old.revision {
                return Ok(());
            }
            if !snapshot && p.runtime_instance_id != old.runtime_instance_id {
                self.invalidate();
                return Ok(());
            }
        }
        self.observation.send_modify(|s| {
            s.projections.insert(p.domain.clone(), p);
        });
        Ok(())
    }
    fn invalidate(&mut self) {
        self.observation
            .send_modify(|s| s.status = ObservationStatus::Stale);
        if self.hydrating {
            self.dirty = true;
        } else if self.refresh_at.is_none() {
            self.schedule_refresh();
        }
    }
    fn schedule_refresh(&mut self) {
        self.observation
            .send_modify(|s| s.status = ObservationStatus::Stale);
        if self.refreshes >= self.limits.max_consecutive_refreshes {
            self.refresh_at = None;
            return;
        }
        self.refresh_at =
            Some(Instant::now() + Duration::from_millis(self.limits.min_refresh_interval_ms));
    }
    fn recover_failed(&mut self) {
        self.buffer.clear();
        self.buffer_bytes = 0;
        self.dirty = false;
        self.schedule_refresh();
    }
}
fn expected_reply(op: &str, reply: &str) -> bool {
    if is_mutation(op) && reply == "operation_admitted" {
        return true;
    }
    matches!(
        (op, reply),
        ("history", "history_reply")
            | ("settings_read", "settings_reply")
            | ("settings_update", "mutation_reply" | "operation_admitted")
            | (
                "credential_status" | "credential_replace" | "credential_remove",
                "credential_reply"
            )
            | ("settings_choices", "settings_choices_reply")
            | ("lease_read", "lease_status_reply")
            | ("lease_acquire" | "lease_renew", "lease_reply")
            | ("lease_release", "lease_release_ack")
            | ("show" | "hide" | "quit", "ack")
            | ("lifecycle_status", "lifecycle_status_reply")
    )
}

#[cfg(test)]
mod lifecycle_reply_tests {
    #[test]
    fn lifecycle_replies_require_the_requested_semantics() {
        assert!(super::expected_reply("hide", "ack"));
        assert!(super::expected_reply("quit", "ack"));
        assert!(super::expected_reply(
            "lifecycle_status",
            "lifecycle_status_reply"
        ));
        assert!(!super::expected_reply("lifecycle_status", "ack"));
        assert!(!super::expected_reply(
            "lifecycle_status",
            "operation_admitted"
        ));
    }
}
