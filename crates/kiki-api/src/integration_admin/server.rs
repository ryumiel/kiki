use super::{
    endpoint::{BoundEndpoint, Credential, Endpoint},
    projection::Queue,
    wire::{is_scoped_settings_operation, read_frame, validate},
    AdminError, DomainReply, Identity, Limits, Projection, ProjectionOwner, Request,
};
use futures_util::{future::BoxFuture, stream::FuturesUnordered, StreamExt};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{
    io::BufReader,
    sync::{watch, Semaphore},
    task::JoinSet,
};
use uuid::Uuid;

#[cfg(target_os = "macos")]
use super::endpoint::check_peer;
use super::wire::write_frame;

#[derive(Clone, Default)]
struct Completion {
    #[cfg(windows)]
    graceful: Arc<std::sync::atomic::AtomicBool>,
}
impl Completion {
    fn mark_graceful(&self) {
        #[cfg(windows)]
        self.graceful
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

trait AttachmentStream: Send + 'static {
    type Reader: tokio::io::AsyncRead + Unpin + Send + 'static;
    type Writer: tokio::io::AsyncWrite + Unpin + Send + 'static;
    fn completion(&self) -> Completion;
    fn split(self) -> (Self::Reader, Self::Writer);
}
#[cfg(target_os = "macos")]
impl AttachmentStream for tokio::net::UnixStream {
    type Reader = tokio::net::unix::OwnedReadHalf;
    type Writer = tokio::net::unix::OwnedWriteHalf;
    fn completion(&self) -> Completion {
        Completion::default()
    }
    fn split(self) -> (Self::Reader, Self::Writer) {
        self.into_split()
    }
}
#[cfg(windows)]
impl AttachmentStream for super::endpoint::FencedStream {
    type Reader = tokio::io::ReadHalf<Self>;
    type Writer = tokio::io::WriteHalf<Self>;
    fn completion(&self) -> Completion {
        Completion {
            graceful: self.graceful(),
        }
    }
    fn split(self) -> (Self::Reader, Self::Writer) {
        tokio::io::split(self)
    }
}

/// Domain validators and side effects remain in the owning configuration/runtime layer.
/// Implementations return promptly or admit long work with operation_admitted.
pub trait AdminOwner: Send + Sync + 'static {
    fn capabilities(&self) -> Vec<String>;
    fn runtime(&self) -> (Option<String>, bool);
    /// Fence attachment-bound resources synchronously; any cleanup remains owner bounded.
    fn connection_retired(&self, _connection_id: &str) {}
    fn subscription_retired(&self, _identity: &Identity) {}
    fn admit_subscription(&self) -> Result<(), AdminError> {
        Ok(())
    }
    fn admit_subscription_identity(
        &self,
        _identity: &Identity,
        _admission: Uuid,
    ) -> Result<(), AdminError> {
        self.admit_subscription()
    }

    fn retire_subscription_identity(&self, identity: &Identity, _admission: Uuid) {
        self.subscription_retired(identity);
    }

    fn snapshot<'a>(
        &'a self,
        projections: &'a ProjectionOwner,
        domains: Vec<String>,
        identity: Identity,
    ) -> BoxFuture<'a, Result<Vec<Projection>, AdminError>> {
        let result = projections.snapshot(&domains, &identity);
        Box::pin(async move { result })
    }
    fn handle(&self, request: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>>;

    /// Lease context is constructed by the transport from the active subscription.
    fn handle_lease(
        &self,
        _identity: Identity,
        _admission: Uuid,
        _request: Request,
    ) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
        Box::pin(async { Err(AdminError::Rejected("unsupported".into())) })
    }
}
struct ConnectionGuard {
    owner: Arc<dyn AdminOwner>,
    id: String,
}
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.owner.connection_retired(&self.id);
    }
}
struct SubscriptionRetirement {
    admission: Uuid,
    identity: Identity,
    owner: Arc<dyn AdminOwner>,
}
impl Drop for SubscriptionRetirement {
    fn drop(&mut self) {
        self.owner
            .retire_subscription_identity(&self.identity, self.admission);
    }
}
struct Subscription {
    // Fields drop in declaration order: fence the owner before releasing the queue.
    retirement: SubscriptionRetirement,
    queue: Arc<Queue>,
    last_lease_read: Option<tokio::time::Instant>,
}
type PendingResponse = (
    String,
    Value,
    Option<Uuid>,
    Option<super::wire::ReplyContinuation>,
);
pub struct AdminServer {
    endpoint: Endpoint,
    target: String,
    credential: Credential,
    owner: Arc<dyn AdminOwner>,
    projections: ProjectionOwner,
    #[cfg(all(test, windows))]
    response_write_timeout_ms: Option<u64>,
}
impl AdminServer {
    pub fn new(
        endpoint: Endpoint,
        target: String,
        credential: Credential,
        owner: Arc<dyn AdminOwner>,
        projections: ProjectionOwner,
    ) -> Result<Self, AdminError> {
        if target.is_empty() || target.len() > 128 {
            return Err(AdminError::InvalidFrame);
        }
        Ok(Self {
            endpoint,
            target,
            credential,
            owner,
            projections,
            #[cfg(all(test, windows))]
            response_write_timeout_ms: None,
        })
    }
    #[cfg(all(test, windows))]
    pub(super) fn with_response_write_timeout(mut self, timeout_ms: u64) -> Self {
        self.response_write_timeout_ms = Some(timeout_ms);
        self
    }
    pub fn bind(self) -> Result<BoundAdminServer, AdminError> {
        let instance = uuid::Uuid::new_v4().to_string();
        #[cfg(windows)]
        let retirement_signal = super::RetirementSignal::create(&self.target, &instance)?;
        let endpoint = self.endpoint.bind()?;
        Ok(BoundAdminServer {
            server: self,
            endpoint,
            instance,
            #[cfg(windows)]
            retirement_signal,
        })
    }

    pub async fn serve(self, shutdown: watch::Receiver<bool>) -> Result<(), AdminError> {
        self.bind()?.serve(shutdown).await
    }
}

/// A protected listener and the exact incarnation it will advertise.
pub struct BoundAdminServer {
    server: AdminServer,
    endpoint: BoundEndpoint,
    instance: String,
    #[cfg(windows)]
    retirement_signal: super::RetirementSignal,
}
impl BoundAdminServer {
    #[cfg(windows)]
    pub fn retirement_signal(&self) -> super::RetirementSignal {
        self.retirement_signal.clone()
    }

    pub fn instance_id(&self) -> &str {
        &self.instance
    }

    /// Stops attachments before confirming removal of the owned socket.
    pub async fn serve(self, shutdown: watch::Receiver<bool>) -> Result<(), AdminError> {
        self.serve_with_fence(shutdown, || {}).await
    }

    /// Fence the product before attachment and endpoint cleanup on terminal paths.
    pub async fn serve_with_fence(
        self,
        mut shutdown: watch::Receiver<bool>,
        fence: impl FnOnce(),
    ) -> Result<(), AdminError> {
        let Self {
            server,
            mut endpoint,
            instance,
            #[cfg(windows)]
            retirement_signal,
        } = self;
        #[cfg(windows)]
        let retirement_event = Some(retirement_signal.name().to_owned());
        #[cfg(target_os = "macos")]
        let retirement_event: Option<String> = None;
        let server = Arc::new(server);
        // This is a host resource guard, not a new negotiated protocol setting.
        let permits = Arc::new(Semaphore::new(8));
        let mut attachments = JoinSet::new();
        let readers = Arc::new(Semaphore::new(8));
        let result = loop {
            if *shutdown.borrow() {
                break Ok(());
            }
            tokio::select! {
                biased;
                _=shutdown.changed()=>break Ok(()),
                result=endpoint.accept()=>{
                    let stream = match result {
                        Ok(accepted) => accepted,
                        Err(error) => break Err(error),
                    };
                    #[cfg(windows)]
                    let peer = stream.check_peer();
                    #[cfg(target_os = "macos")]
                    let peer = check_peer(&stream);
                    if peer.is_err() {
                        continue;
                    }
                    if let Ok(permit) = permits.clone().try_acquire_owned() {
                        #[cfg(all(windows, test))]
                        let outcome = server.endpoint.take_outcome_observer();
                        let server = server.clone();
                        let instance = instance.clone();
                        let readers = readers.clone();
                        let retirement_event = retirement_event.clone();
                        attachments.spawn(async move {
                            let _permit = permit;
                            let result = server.attach(stream, instance, readers, retirement_event).await;
                            #[cfg(all(windows, test))]
                            if let Some(outcome) = outcome { let _ = outcome.send(result); }
                            #[cfg(not(all(windows, test)))]
                            let _ = result;
                        });
                    }
                }
                Some(_)=attachments.join_next()=>{}
            }
        };
        fence();
        attachments.abort_all();
        while attachments.join_next().await.is_some() {}
        let _readers = readers
            .acquire_many(8)
            .await
            .map_err(|_| AdminError::Unavailable)?;
        endpoint.retire_confirmed().await?;
        result
    }
}
impl AdminServer {
    async fn attach<S>(
        &self,
        stream: S,
        instance: String,
        readers: Arc<Semaphore>,
        retirement_event: Option<String>,
    ) -> Result<(), AdminError>
    where
        S: AttachmentStream,
    {
        let limits = Limits::default();
        let completion = stream.completion();
        let (reader, mut writer) = stream.split();
        let mut reader = BufReader::new(reader);
        let hello = tokio::time::timeout(
            Duration::from_millis(limits.attachment_timeout_ms),
            read_frame(&mut reader, &limits, true),
        )
        .await
        .map_err(|_| AdminError::Timeout)??;
        let code = if hello["type"] != "hello" {
            Some("invalid_request")
        } else if hello["version"] != 5 {
            Some("version_mismatch")
        } else if hello["target_id"] != self.target {
            Some("target_mismatch")
        } else if !self
            .credential
            .matches(hello["credential"].as_str().unwrap_or_default())
        {
            Some("unauthorized")
        } else {
            None
        };
        if let Some(code) = code {
            write_frame(&mut writer,&json!({"type":"error","request_id":hello["request_id"],"code":code,"message":"attachment rejected","target_id":null,"instance_id":null,"connection_id":null}),&limits,false).await?;
            completion.mark_graceful();
            return Err(AdminError::Rejected(code.into()));
        }
        let connection = uuid::Uuid::new_v4().to_string();
        let _connection = ConnectionGuard {
            owner: self.owner.clone(),
            id: connection.clone(),
        };
        let mut capabilities = self.owner.capabilities();
        capabilities.extend(
            ["subscribe", "unsubscribe", "snapshot"]
                .into_iter()
                .map(str::to_owned),
        );
        capabilities.sort();
        capabilities.dedup();
        let (runtime, ready) = self.owner.runtime();
        write_frame(&mut writer,&json!({"type":"hello_reply","request_id":hello["request_id"],"protocol":"integration-admin","version":5,"target_id":self.target,"instance_id":instance,"connection_id":connection,"retirement_event":retirement_event,"runtime_instance_id":runtime,"runtime_ready":ready,"capabilities":capabilities}),&limits,false).await?;
        let base =
            json!({"target_id":self.target,"instance_id":instance,"connection_id":connection});
        let mut subscription: Option<Subscription> = None;
        let mut pending: FuturesUnordered<BoxFuture<'static, PendingResponse>> =
            FuturesUnordered::new();
        let mut ids = HashSet::new();
        let read_permit = readers
            .try_acquire_owned()
            .map_err(|_| AdminError::Overflow)?;
        let mut reading = super::wire::Reader::start_tracked(reader, true, Some(read_permit));
        loop {
            tokio::select! {
                frame=reading.next()=>{
                    let value = frame?;
                    let request = Request::new(value)?;
                    let v = request.value();
                    let id = v["request_id"]
                        .as_str()
                        .ok_or(AdminError::InvalidFrame)?
                        .to_owned();
                    if v["target_id"] != base["target_id"]
                        || v["instance_id"] != base["instance_id"]
                        || v["connection_id"] != base["connection_id"]
                    {
                        write_frame(
                            &mut writer,
                            &error(&base, &id, "instance_changed"),
                            &limits,
                            false,
                        )
                        .await?;
                        completion.mark_graceful();
                        return Err(AdminError::Unavailable);
                    }
                    if ids.contains(&id) {
                        return Err(AdminError::InvalidFrame);
                    }
                    match request.operation() {
                        "subscribe" => {
                            if subscription.is_some() {
                                write_frame(&mut writer, &error(&base, &id, "busy"), &limits, false).await?;
                                continue;
                            }
                            let identity = Identity {
                                target_id: self.target.clone(),
                                instance_id: instance.clone(),
                                connection_id: connection.clone(),
                                subscription_id: v["subscription_id"]
                                    .as_str()
                                    .ok_or(AdminError::InvalidFrame)?
                                    .into(),
                            };
                            subscription = start_subscription(
                                &self.owner, &self.projections, &mut writer, &limits,
                                &base, &id, identity,
                            ).await?;
                        }
                        "unsubscribe" => {
                            if subscription
                                .as_ref()
                                .is_none_or(|s| v["subscription_id"] != s.retirement.identity.subscription_id)
                            {
                                write_frame(
                                    &mut writer,
                                    &error(&base, &id, "instance_changed"),
                                    &limits,
                                    false,
                                )
                                .await?;
                                continue;
                            }
                            subscription = None;
                            write_frame(
                                &mut writer,
                                &reply(&base, &id, "ack", json!({"operation":"unsubscribe"})),
                                &limits,
                                false,
                            )
                            .await?;
                        }
                        "snapshot" => {
                            let Some(subscribed) = &subscription else {
                                write_frame(
                                    &mut writer,
                                    &error(&base, &id, "unavailable"),
                                    &limits,
                                    false,
                                )
                                .await?;
                                continue;
                            };
                            let identity = &subscribed.retirement.identity;
                            if v["subscription_id"] != identity.subscription_id {
                                return Err(AdminError::InvalidFrame);
                            }
                            let domains: Vec<String> = serde_json::from_value(v["domains"].clone())
                                .map_err(|_| AdminError::InvalidFrame)?;
                            if pending.len() >= limits.max_pending_requests {
                                write_frame(&mut writer, &error(&base, &id, "busy"), &limits, false).await?;
                                continue;
                            }
                            let owner = self.owner.clone();
                            let projections = self.projections.clone();
                            let identity = identity.clone();
                            let base = base.clone();
                            let timeout = limits.request_timeout();
                            ids.insert(id.clone());
                            pending.push(Box::pin(async move {
                                let result = tokio::time::timeout(
                                    timeout,
                                    owner.snapshot(&projections, domains, identity),
                                )
                                .await;
                                let response = match result {
                                    Ok(Ok(values)) => {
                                        reply(&base, &id, "snapshot_reply", json!({"projections":values}))
                                    }
                                    _ => error(&base, &id, "unavailable"),
                                };
                                (id, response, None, None)
                            }));
                        }
                        op if capabilities.iter().any(|c| c == op) => {
                            let lease_authority = if is_scoped_settings_operation(op) {
                                let authority = subscription.as_ref().map(|s| &s.retirement);
                                let Some(authority) = authority.filter(|authority| {
                                    v["subscription_id"] == authority.identity.subscription_id
                                }) else {
                                    write_frame(&mut writer, &error(&base, &id, "unavailable"), &limits, false).await?;
                                    continue;
                                };
                                Some((authority.identity.clone(), authority.admission))
                            } else {
                                None
                            };
                            if pending.len() >= limits.max_pending_requests {
                                write_frame(&mut writer, &error(&base, &id, "busy"), &limits, false).await?;
                                continue;
                            }
                            ids.insert(id.clone());
                            let owner = self.owner.clone();
                            let base = base.clone();
                            let timeout = limits.request_timeout();
                            if op == "lease_read" {
                                let sub = subscription.as_mut().expect("admitted lease read");
                                let now = tokio::time::Instant::now();
                                if sub.last_lease_read.is_some_and(|last| now.duration_since(last) < Duration::from_millis(limits.min_refresh_interval_ms)) {
                                    ids.remove(&id);
                                    write_frame(&mut writer, &error(&base, &id, "busy"), &limits, false).await?;
                                    continue;
                                }
                                sub.last_lease_read = Some(now);
                            }
                            let issued_admission = lease_authority.as_ref().map(|(_, admission)| *admission);
                            let subscription_id = lease_authority.as_ref().map(|(identity, _)| identity.subscription_id.clone());
                            pending.push(Box::pin(async move {
                                let work = match lease_authority {
                                    Some((identity, admission)) => owner.handle_lease(identity, admission, request),
                                    None => owner.handle(request),
                                };
                                let result = tokio::time::timeout(timeout, work).await;
                                let mut continuation = None;
                                let value = match result {
                                    Ok(Ok(mut response)) => {
                                        continuation = response.continuation.take();
                                        if let Some(subscription_id) = subscription_id {
                                            response.payload.insert("subscription_id".into(), subscription_id.into());
                                        }
                                        reply(&base, &id, &response.kind, Value::Object(response.payload))
                                    }
                                    Ok(Err(AdminError::Rejected(code))) => error(&base, &id, &code),
                                    _ => error(&base, &id, "unavailable"),
                                };
                                (id, value, issued_admission, continuation)
                            }));
                        }
                        _ => {
                            write_frame(
                                &mut writer,
                                &error(&base, &id, "unsupported"),
                                &limits,
                                false,
                            )
                            .await?
                        }
                    }
                }
                Some((id,response,issued_admission,continuation))=pending.next()=>{
                    ids.remove(&id);
                    let current_admission = subscription.as_ref().map(|sub| sub.retirement.admission);
                    if issued_admission.is_some() && issued_admission != current_admission {
                        continue;
                    }
                    validate(&response, false)?;
                    // Shorten only fixture response writes. Handshake and handler deadlines
                    // retain the registered limits, including on the replacement connection.
                    #[cfg(all(test, windows))]
                    let limits = Limits {
                        request_timeout_ms: self.response_write_timeout_ms.unwrap_or(limits.request_timeout_ms),
                        ..limits.clone()
                    };
                    write_frame(&mut writer, &response, &limits, false).await?;
                    drop(continuation);
                }
                event=async {match &subscription {Some(s)=>s.queue.next().await,None=>std::future::pending().await}}=>{
                    write_frame(&mut writer,&event?,&limits,false).await?;
                }
            }
        }
    }
}
async fn start_subscription<W: tokio::io::AsyncWrite + Unpin>(
    owner: &Arc<dyn AdminOwner>,
    projections: &ProjectionOwner,
    writer: &mut W,
    limits: &Limits,
    base: &Value,
    id: &str,
    identity: Identity,
) -> Result<Option<Subscription>, AdminError> {
    let retirement_owner = owner.clone();
    let admission = Uuid::new_v4();
    if owner
        .admit_subscription_identity(&identity, admission)
        .is_err()
    {
        write_frame(writer, &error(base, id, "unavailable"), limits, false).await?;
        return Ok(None);
    }
    let retirement = SubscriptionRetirement {
        admission,
        identity,
        owner: retirement_owner,
    };
    let queue = projections.subscribe(retirement.identity.clone())?;
    let subscription = Subscription {
        retirement,
        queue,
        last_lease_read: None,
    };
    write_frame(writer, &json!({"type":"subscription_ready","request_id":id,"identity":subscription.retirement.identity}), limits, false).await?;
    Ok(Some(subscription))
}
pub(crate) fn reply(base: &Value, id: &str, kind: &str, payload: Value) -> Value {
    let mut result = payload.as_object().cloned().unwrap_or_default();
    result.insert("type".into(), kind.into());
    result.insert("request_id".into(), id.into());
    for key in ["target_id", "instance_id", "connection_id"] {
        result.insert(key.into(), base[key].clone());
    }
    Value::Object(result)
}
fn error(base: &Value, id: &str, code: &str) -> Value {
    reply(
        base,
        id,
        "error",
        json!({"code":code,"message":"administration request rejected"}),
    )
}

#[cfg(all(test, any(target_os = "macos", windows)))]
mod test_support {
    use super::*;
    pub(super) async fn bounded<T, U>(
        future: impl std::future::Future<Output = T>,
        task: &mut tokio::task::JoinHandle<U>,
    ) -> T {
        match tokio::time::timeout(Duration::from_secs(5), future).await {
            Ok(value) => value,
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("test interaction timed out; owned task aborted and awaited");
            }
        }
    }

    pub(super) async fn finish<T>(
        task: &mut tokio::task::JoinHandle<T>,
    ) -> Result<T, tokio::task::JoinError> {
        match tokio::time::timeout(Duration::from_secs(5), &mut *task).await {
            Ok(result) => result,
            Err(_) => {
                task.abort();
                let _ = task.await;
                panic!("owned test task timed out; aborted and awaited");
            }
        }
    }

    pub(super) fn lease_acquire_payload(correlation: &str, subscription: &str) -> Value {
        json!({
            "subscription_id": subscription, "acquire_request_id": correlation,
            "kind": "capture_test",
            "parameters": {"input":{"id":"device","generation":"generation"}}
        })
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::test_support::*;
    use super::*;
    use std::sync::Mutex;
    use tokio::io::BufReader;
    use tokio::net::UnixStream;

    #[derive(Default)]
    struct Owner {
        admissions: Mutex<usize>,
        retired: Mutex<Vec<Identity>>,
        reject: bool,
        order: Mutex<Vec<String>>,
        queue: Mutex<Option<std::sync::Weak<Queue>>>,
        queue_alive_at_retirement: Mutex<bool>,
    }
    impl AdminOwner for Owner {
        fn capabilities(&self) -> Vec<String> {
            vec![]
        }
        fn runtime(&self) -> (Option<String>, bool) {
            (None, false)
        }
        fn admit_subscription(&self) -> Result<(), AdminError> {
            *self.admissions.lock().unwrap() += 1;
            if self.reject {
                Err(AdminError::Unavailable)
            } else {
                Ok(())
            }
        }
        fn subscription_retired(&self, identity: &Identity) {
            self.retired.lock().unwrap().push(identity.clone());
            if let Some(queue) = self.queue.lock().unwrap().as_ref() {
                *self.queue_alive_at_retirement.lock().unwrap() = queue.upgrade().is_some();
            }
            self.order
                .lock()
                .unwrap()
                .push(format!("subscription:{}", identity.subscription_id));
        }
        fn connection_retired(&self, _: &str) {
            self.order.lock().unwrap().push("connection".into());
        }
        fn handle(&self, _: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            Box::pin(async { Err(AdminError::Unavailable) })
        }
    }

    #[derive(Default)]
    struct LeasePeer {
        receipts: Mutex<std::collections::HashMap<Uuid, Value>>,
        acquired: std::sync::atomic::AtomicUsize,
        entered: tokio::sync::Notify,
        parked: Mutex<Vec<tokio::sync::oneshot::Sender<()>>>,
        finished: tokio::sync::Notify,
        completed: std::sync::atomic::AtomicUsize,
    }

    impl AdminOwner for LeasePeer {
        fn capabilities(&self) -> Vec<String> {
            vec!["lease_acquire".into(), "lease_read".into()]
        }

        fn runtime(&self) -> (Option<String>, bool) {
            (None, false)
        }

        fn handle(&self, _: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            Box::pin(async { Err(AdminError::Unavailable) })
        }

        fn handle_lease(
            &self,
            _: Identity,
            admission: Uuid,
            request: Request,
        ) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            use std::sync::atomic::Ordering::SeqCst;
            Box::pin(async move {
                if request.operation() == "lease_read" {
                    let leases = self.receipts.lock().unwrap().get(&admission).cloned();
                    return Ok(DomainReply::new(
                        "lease_status_reply",
                        json!({"revision": 1, "leases": leases.into_iter().collect::<Vec<_>>()})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ));
                }

                let id = request.value()["acquire_request_id"].as_str().unwrap();
                let receipt = json!({
                    "lease_id": id, "acquire_request_id": id, "kind": "capture_test",
                    "remaining_ms": 30000, "maximum_remaining_ms": 300000
                });
                let mut status = receipt.clone();
                status["state"] = json!("starting");
                status["outcome"] = json!("pending");
                status["reason"] = Value::Null;
                status["cleanup"] = json!("not_started");
                status["result"] = Value::Null;
                self.receipts.lock().unwrap().insert(admission, status);

                let (release, resume) = tokio::sync::oneshot::channel();
                self.parked.lock().unwrap().push(release);
                self.acquired.fetch_add(1, SeqCst);
                self.entered.notify_one();
                // The first test never releases an admitted reply; the server
                // request timeout cannot undo its owner-side effect.
                let _ = resume.await;
                self.completed.fetch_add(1, SeqCst);
                self.finished.notify_one();
                if id == "old-error" {
                    Err(AdminError::Rejected("invalid_request".into()))
                } else {
                    let mut receipt = receipt;
                    receipt["admission"] = json!("accepted");
                    Ok(DomainReply::new(
                        "lease_reply",
                        receipt.as_object().unwrap().clone(),
                    ))
                }
            })
        }
    }

    struct ProtectedLeaseRoot(std::path::PathBuf);

    impl ProtectedLeaseRoot {
        fn new() -> Self {
            use std::os::unix::fs::DirBuilderExt;

            let home = std::env::var_os("HOME").expect("native home");
            let suffix = Uuid::new_v4().simple().to_string();
            let path = std::path::PathBuf::from(home).join(format!(".k591-{}", &suffix[..10]));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&path)
                .unwrap();
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for ProtectedLeaseRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[tokio::test]
    async fn lost_admitted_lease_reply_reconciles_by_correlation_without_replay() {
        use crate::integration_admin::AdminClient;
        use std::sync::atomic::Ordering::SeqCst;

        let root = ProtectedLeaseRoot::new();
        let endpoint = Endpoint::new(root.path()).unwrap();
        let owner = Arc::new(LeasePeer::default());
        let credential = || Credential::from_native("credential".into()).unwrap();
        let server = AdminServer::new(
            endpoint.clone(),
            "target".into(),
            credential(),
            owner.clone(),
            ProjectionOwner::new(),
        )
        .unwrap()
        .bind()
        .unwrap();
        let (stop, shutdown) = watch::channel(false);
        let mut task = tokio::spawn(server.serve(shutdown));
        let client = bounded(
            AdminClient::connect(&endpoint, "target", &credential(), vec![]),
            &mut task,
        )
        .await
        .unwrap();
        let identity = bounded(client.ready_identity(), &mut task).await.unwrap();
        let result = tokio::time::timeout(
            Limits::default().request_timeout() + Duration::from_secs(5),
            client.request(
                "lease_acquire",
                lease_acquire_payload("lost", &identity.subscription_id),
            ),
        )
        .await
        .unwrap();
        assert!(matches!(result, Err(AdminError::OutcomeUnknown)));
        let status = bounded(
            client.request(
                "lease_read",
                json!({
                    "subscription_id": identity.subscription_id, "lease_id": null
                }),
            ),
            &mut task,
        )
        .await
        .unwrap();
        assert_eq!(status["leases"].as_array().unwrap().len(), 1);
        assert_eq!(status["leases"][0]["acquire_request_id"], "lost");
        assert_eq!(owner.acquired.load(SeqCst), 1);
        bounded(client.close(), &mut task).await.unwrap();
        stop.send_replace(true);
        finish(&mut task).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn reused_subscription_name_fences_pending_success_and_error_replies() {
        use std::sync::atomic::Ordering::SeqCst;

        let root = ProtectedLeaseRoot::new();
        let owner = Arc::new(LeasePeer::default());
        let server = AdminServer::new(
            Endpoint::new(root.path()).unwrap(),
            "target".into(),
            Credential::from_native("credential".into()).unwrap(),
            owner.clone(),
            ProjectionOwner::new(),
        )
        .unwrap();
        let (client, stream) = UnixStream::pair().unwrap();
        let mut task = tokio::spawn(async move {
            server
                .attach(stream, "instance".into(), Arc::new(Semaphore::new(1)), None)
                .await
        });
        let (read, mut write) = client.into_split();
        let mut read = BufReader::new(read);
        let limits = Limits::default();
        write_frame(
            &mut write,
            &json!({
                "type":"hello","request_id":"hello","protocol":"integration-admin",
                "version":5,"role":"frontend","target_id":"target","credential":"credential"
            }),
            &limits,
            true,
        )
        .await
        .unwrap();
        let hello = bounded(read_frame(&mut read, &limits, false), &mut task)
            .await
            .unwrap();
        let identity = json!({
            "target_id":"target","instance_id":"instance","connection_id":hello["connection_id"],
            "subscription_id":"same-name"
        });
        let frame = |kind: &str, id: &str, mut fields: Value| {
            fields
                .as_object_mut()
                .unwrap()
                .extend(identity.as_object().unwrap().clone());
            fields["type"] = json!(kind);
            fields["request_id"] = json!(id);
            fields
        };
        let subscribe = frame("subscribe", "old", json!({}));
        write_frame(&mut write, &subscribe, &limits, true)
            .await
            .unwrap();
        assert_eq!(
            bounded(read_frame(&mut read, &limits, false), &mut task)
                .await
                .unwrap()["type"],
            "subscription_ready"
        );
        for (index, id) in ["old-success", "old-error"].into_iter().enumerate() {
            write_frame(
                &mut write,
                &frame("lease_acquire", id, lease_acquire_payload(id, "same-name")),
                &limits,
                true,
            )
            .await
            .unwrap();
            bounded(
                async {
                    while owner.acquired.load(SeqCst) <= index {
                        owner.entered.notified().await;
                    }
                },
                &mut task,
            )
            .await;
        }
        write_frame(
            &mut write,
            &frame("unsubscribe", "retire", json!({})),
            &limits,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            bounded(read_frame(&mut read, &limits, false), &mut task)
                .await
                .unwrap()["request_id"],
            "retire"
        );
        write_frame(
            &mut write,
            &frame("subscribe", "new", json!({})),
            &limits,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            bounded(read_frame(&mut read, &limits, false), &mut task)
                .await
                .unwrap()["request_id"],
            "new"
        );
        for release in owner.parked.lock().unwrap().drain(..) {
            release.send(()).unwrap();
        }
        bounded(
            async {
                while owner.completed.load(SeqCst) < 2 {
                    owner.finished.notified().await;
                }
            },
            &mut task,
        )
        .await;
        write_frame(
            &mut write,
            &frame("lease_read", "current", json!({"lease_id":null})),
            &limits,
            true,
        )
        .await
        .unwrap();
        let current = bounded(read_frame(&mut read, &limits, false), &mut task)
            .await
            .unwrap();
        assert_eq!(current["request_id"], "current");
        assert_eq!(current["leases"], json!([]));
        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            read_frame(&mut read, &limits, false)
        )
        .await
        .is_err());
        drop(write);
        drop(read);
        assert!(matches!(
            finish(&mut task).await.unwrap(),
            Err(AdminError::Unavailable)
        ));
    }

    #[tokio::test]
    async fn registration_failure_retires_admitted_subscription() {
        use std::os::unix::fs::DirBuilderExt;
        let root = std::path::PathBuf::from(std::env::var("HOME").unwrap())
            .join(format!(".kiki-retirement-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let endpoint = Endpoint::new(&root).unwrap();
        std::fs::remove_dir(&root).unwrap();
        let projections = ProjectionOwner::new();
        for n in 0..=256 {
            projections
                .publish(
                    "devices",
                    Some(format!("runtime-{n}")),
                    json!({"count":n}).as_object().unwrap().clone(),
                )
                .unwrap();
        }
        assert!(matches!(
            projections.publish(
                "devices",
                Some("last".into()),
                json!({"count":0}).as_object().unwrap().clone()
            ),
            Err(AdminError::Unavailable)
        ));
        let owner = Arc::new(Owner::default());
        let server = AdminServer::new(
            endpoint,
            "target".into(),
            Credential::from_native("credential".into()).unwrap(),
            owner.clone(),
            projections,
        )
        .unwrap();
        let (client, stream) = UnixStream::pair().unwrap();
        let mut task = tokio::spawn(async move {
            server
                .attach(stream, "instance".into(), Arc::new(Semaphore::new(1)), None)
                .await
        });
        let (reader, mut writer) = client.into_split();
        let mut reader = BufReader::new(reader);
        let limits = Limits::default();
        write_frame(&mut writer, &json!({"type":"hello","request_id":"hello","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"credential"}), &limits, true).await.unwrap();
        let hello = bounded(read_frame(&mut reader, &limits, false), &mut task)
            .await
            .unwrap();
        let identity = Identity {
            target_id: "target".into(),
            instance_id: "instance".into(),
            connection_id: hello["connection_id"].as_str().unwrap().into(),
            subscription_id: "sub".into(),
        };
        write_frame(&mut writer, &json!({"type":"subscribe","request_id":"request","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":identity.subscription_id}), &limits, true).await.unwrap();
        assert!(matches!(
            finish(&mut task).await.unwrap(),
            Err(AdminError::Unavailable)
        ));
        assert_eq!(*owner.admissions.lock().unwrap(), 1);
        assert_eq!(*owner.retired.lock().unwrap(), vec![identity]);
    }
    struct ObservedWriter {
        observed: Option<tokio::sync::oneshot::Sender<()>>,
        fail: bool,
    }
    impl tokio::io::AsyncWrite for ObservedWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if let Some(tx) = self.observed.take() {
                let _ = tx.send(());
            }
            if self.fail {
                std::task::Poll::Ready(Err(std::io::Error::other("writer failure")))
            } else {
                std::task::Poll::Pending
            }
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }
    fn test_identity() -> Identity {
        Identity {
            target_id: "target".into(),
            instance_id: "instance".into(),
            connection_id: "connection".into(),
            subscription_id: "sub".into(),
        }
    }
    #[tokio::test]
    async fn readiness_failure_and_cancellation_retire_admission() {
        for fail in [false, true] {
            let owner = Arc::new(Owner::default());
            let callback: Arc<dyn AdminOwner> = owner.clone();
            let identity = test_identity();
            let expected = identity.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let mut task = tokio::spawn(async move {
                let mut writer = ObservedWriter {
                    observed: Some(tx),
                    fail,
                };
                start_subscription(&callback, &ProjectionOwner::new(), &mut writer, &Limits::default(), &json!({"target_id":"target","instance_id":"instance","connection_id":"connection"}), "request", identity).await
            });
            bounded(rx, &mut task).await.unwrap();
            if fail {
                assert!(matches!(
                    finish(&mut task).await.unwrap(),
                    Err(AdminError::Io(_))
                ));
            } else {
                assert!(owner.retired.lock().unwrap().is_empty());
                task.abort();
                assert!(matches!(finish(&mut task).await, Err(e) if e.is_cancelled()));
            }
            assert_eq!(*owner.admissions.lock().unwrap(), 1);
            assert_eq!(*owner.retired.lock().unwrap(), vec![expected]);
        }
    }
    #[tokio::test]
    async fn readiness_promotes_only_after_write_and_preserves_queued_events() {
        let owner = Arc::new(Owner::default());
        let callback: Arc<dyn AdminOwner> = owner.clone();
        let projections = ProjectionOwner::new();
        let identity = test_identity();
        let (mut writer, reader) = tokio::io::duplex(1);
        let (started, observed) = tokio::sync::oneshot::channel();
        let producer = projections.clone();
        let expected = identity.clone();
        let mut task = tokio::spawn(async move {
            let _ = started.send(());
            start_subscription(&callback, &producer, &mut writer, &Limits::default(), &json!({"target_id":"target","instance_id":"instance","connection_id":"connection"}), "request", identity).await
        });
        bounded(observed, &mut task).await.unwrap();
        // The one-byte pipe keeps the readiness frame pending until the reader drains it.
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        assert!(owner.retired.lock().unwrap().is_empty());
        projections
            .publish(
                "devices",
                None,
                json!({"count":1}).as_object().unwrap().clone(),
            )
            .unwrap();
        let mut reader = BufReader::new(reader);
        let ready = bounded(
            read_frame(&mut reader, &Limits::default(), false),
            &mut task,
        )
        .await
        .unwrap();
        assert_eq!(ready["type"], "subscription_ready");
        assert_eq!(ready["identity"], serde_json::to_value(&expected).unwrap());
        let subscription = finish(&mut task).await.unwrap().unwrap().unwrap();
        assert!(owner.retired.lock().unwrap().is_empty());
        let event = tokio::time::timeout(Duration::from_secs(5), subscription.queue.next())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            event["projection"]["identity"],
            serde_json::to_value(&expected).unwrap()
        );
        *owner.queue.lock().unwrap() = Some(Arc::downgrade(&subscription.queue));
        drop(subscription);
        assert!(*owner.queue_alive_at_retirement.lock().unwrap());
        assert_eq!(*owner.retired.lock().unwrap(), vec![expected]);
    }
    #[tokio::test]
    async fn readiness_timeout_retires_and_rejection_does_not() {
        let owner = Arc::new(Owner::default());
        let callback: Arc<dyn AdminOwner> = owner.clone();
        let expected = test_identity();
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        let mut writer = ObservedWriter {
            observed: Some(tx),
            fail: false,
        };
        let limits = Limits {
            request_timeout_ms: 10,
            ..Limits::default()
        };
        let result = start_subscription(
            &callback,
            &ProjectionOwner::new(),
            &mut writer,
            &limits,
            &json!({"target_id":"target","instance_id":"instance","connection_id":"connection"}),
            "request",
            expected.clone(),
        )
        .await;
        rx.try_recv().expect("readiness writer was polled");
        assert!(matches!(result, Err(AdminError::Timeout)));
        assert_eq!(*owner.retired.lock().unwrap(), vec![expected]);

        let rejected = Arc::new(Owner {
            reject: true,
            ..Owner::default()
        });
        let callback: Arc<dyn AdminOwner> = rejected.clone();
        let (mut writer, _reader) = tokio::io::duplex(4096);
        let result = start_subscription(
            &callback,
            &ProjectionOwner::new(),
            &mut writer,
            &Limits::default(),
            &json!({"target_id":"target","instance_id":"instance","connection_id":"connection"}),
            "request",
            test_identity(),
        )
        .await
        .unwrap();
        assert!(result.is_none());
        assert_eq!(*rejected.admissions.lock().unwrap(), 1);
        assert!(rejected.retired.lock().unwrap().is_empty());
    }
    #[tokio::test]
    async fn attachment_terminal_paths_retire_once_before_connection() {
        use std::os::unix::fs::DirBuilderExt;
        for mode in ["unsubscribe", "disconnect", "shutdown"] {
            let root = std::path::PathBuf::from(std::env::var("HOME").unwrap())
                .join(format!(".kiki-retirement-{}", uuid::Uuid::new_v4()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&root)
                .unwrap();
            let endpoint = Endpoint::new(&root).unwrap();
            std::fs::remove_dir(&root).unwrap();
            let owner = Arc::new(Owner::default());
            let server = AdminServer::new(
                endpoint,
                "target".into(),
                Credential::from_native("credential".into()).unwrap(),
                owner.clone(),
                ProjectionOwner::new(),
            )
            .unwrap();
            let (client, stream) = UnixStream::pair().unwrap();
            let mut task = tokio::spawn(async move {
                server
                    .attach(stream, "instance".into(), Arc::new(Semaphore::new(1)), None)
                    .await
            });
            let (reader, mut writer) = client.into_split();
            let mut reader = BufReader::new(reader);
            let limits = Limits::default();
            write_frame(&mut writer, &json!({"type":"hello","request_id":"hello","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"credential"}), &limits, true).await.unwrap();
            let hello = bounded(read_frame(&mut reader, &limits, false), &mut task)
                .await
                .unwrap();
            let identity = Identity {
                target_id: "target".into(),
                instance_id: "instance".into(),
                connection_id: hello["connection_id"].as_str().unwrap().into(),
                subscription_id: "sub".into(),
            };
            write_frame(&mut writer, &json!({"type":"subscribe","request_id":"subscribe","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":identity.subscription_id}), &limits, true).await.unwrap();
            assert_eq!(
                bounded(read_frame(&mut reader, &limits, false), &mut task)
                    .await
                    .unwrap()["type"],
                "subscription_ready"
            );
            assert!(owner.retired.lock().unwrap().is_empty());
            if mode == "unsubscribe" {
                write_frame(&mut writer, &json!({"type":"subscribe","request_id":"busy","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":"other"}), &limits, true).await.unwrap();
                assert_eq!(
                    bounded(read_frame(&mut reader, &limits, false), &mut task)
                        .await
                        .unwrap()["code"],
                    "busy"
                );
                write_frame(&mut writer, &json!({"type":"unsubscribe","request_id":"wrong","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":"other"}), &limits, true).await.unwrap();
                assert_eq!(
                    bounded(read_frame(&mut reader, &limits, false), &mut task)
                        .await
                        .unwrap()["code"],
                    "instance_changed"
                );
                assert!(owner.retired.lock().unwrap().is_empty());
                write_frame(&mut writer, &json!({"type":"unsubscribe","request_id":"unsubscribe","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":identity.subscription_id}), &limits, true).await.unwrap();
                assert_eq!(
                    bounded(read_frame(&mut reader, &limits, false), &mut task)
                        .await
                        .unwrap()["type"],
                    "ack"
                );
                assert_eq!(*owner.retired.lock().unwrap(), vec![identity.clone()]);
                write_frame(&mut writer, &json!({"type":"subscribe","request_id":"second","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":"second"}), &limits, true).await.unwrap();
                assert_eq!(
                    bounded(read_frame(&mut reader, &limits, false), &mut task)
                        .await
                        .unwrap()["type"],
                    "subscription_ready"
                );
            }
            if mode == "shutdown" {
                task.abort();
            } else {
                drop(writer);
                drop(reader);
            }
            let result = finish(&mut task).await;
            if mode == "shutdown" {
                assert!(matches!(result, Err(e) if e.is_cancelled()));
            } else {
                assert!(matches!(result.unwrap(), Err(AdminError::Unavailable)));
            }
            let mut expected = vec![identity.clone()];
            let mut order = vec!["subscription:sub", "connection"];
            if mode == "unsubscribe" {
                expected.push(Identity {
                    subscription_id: "second".into(),
                    ..identity
                });
                order = vec!["subscription:sub", "subscription:second", "connection"];
            }
            assert_eq!(*owner.admissions.lock().unwrap(), expected.len());
            assert_eq!(*owner.retired.lock().unwrap(), expected);
            assert_eq!(*owner.order.lock().unwrap(), order);
        }
    }
    #[tokio::test]
    async fn server_shutdown_retires_subscription_before_connection() {
        use std::os::unix::fs::DirBuilderExt;
        let root = std::path::PathBuf::from(std::env::var("HOME").unwrap())
            .join(format!(".kiki-retirement-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let endpoint = Endpoint::new(&root).unwrap();
        let owner = Arc::new(Owner::default());
        let server = AdminServer::new(
            endpoint.clone(),
            "target".into(),
            Credential::from_native("credential".into()).unwrap(),
            owner.clone(),
            ProjectionOwner::new(),
        )
        .unwrap();
        let (shutdown, receiver) = watch::channel(false);
        let mut task = tokio::spawn(server.serve(receiver));
        let client = bounded(
            async {
                loop {
                    if let Ok(client) = endpoint.connect().await {
                        break client;
                    }
                    tokio::task::yield_now().await;
                }
            },
            &mut task,
        )
        .await;
        let (reader, mut writer) = client.into_split();
        let mut reader = BufReader::new(reader);
        let limits = Limits::default();
        write_frame(&mut writer, &json!({"type":"hello","request_id":"hello","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"credential"}), &limits, true).await.unwrap();
        let hello = bounded(read_frame(&mut reader, &limits, false), &mut task)
            .await
            .unwrap();
        let identity = Identity {
            target_id: "target".into(),
            instance_id: hello["instance_id"].as_str().unwrap().into(),
            connection_id: hello["connection_id"].as_str().unwrap().into(),
            subscription_id: "sub".into(),
        };
        write_frame(&mut writer, &json!({"type":"subscribe","request_id":"subscribe","target_id":identity.target_id,"instance_id":identity.instance_id,"connection_id":identity.connection_id,"subscription_id":identity.subscription_id}), &limits, true).await.unwrap();
        assert_eq!(
            bounded(read_frame(&mut reader, &limits, false), &mut task)
                .await
                .unwrap()["type"],
            "subscription_ready"
        );
        assert!(owner.retired.lock().unwrap().is_empty());
        shutdown.send(true).unwrap();
        finish(&mut task).await.unwrap().unwrap();
        assert_eq!(*owner.retired.lock().unwrap(), vec![identity]);
        assert_eq!(
            *owner.order.lock().unwrap(),
            vec!["subscription:sub", "connection"]
        );
        std::fs::remove_dir(root).unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_lease_tests {
    use super::test_support::*;
    use super::*;
    use std::sync::Mutex;
    use tokio::io::BufReader;
    #[derive(Default)]
    struct LeasePeer {
        receipts: Mutex<std::collections::HashMap<Uuid, Value>>,
        acquired: std::sync::atomic::AtomicUsize,
        retired: std::sync::atomic::AtomicUsize,
        connections_retired: std::sync::atomic::AtomicUsize,
        entered: tokio::sync::Notify,
        parked: Mutex<Vec<tokio::sync::oneshot::Sender<()>>>,
        finished: tokio::sync::Notify,
        completed: std::sync::atomic::AtomicUsize,
    }

    impl AdminOwner for LeasePeer {
        fn capabilities(&self) -> Vec<String> {
            vec!["lease_acquire".into(), "lease_read".into()]
        }

        fn runtime(&self) -> (Option<String>, bool) {
            (None, false)
        }

        fn handle(&self, _: Request) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            Box::pin(async { Err(AdminError::Unavailable) })
        }

        fn connection_retired(&self, _: &str) {
            self.connections_retired
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn retire_subscription_identity(&self, _: &Identity, _: Uuid) {
            self.retired
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }

        fn handle_lease(
            &self,
            _: Identity,
            admission: Uuid,
            request: Request,
        ) -> BoxFuture<'_, Result<DomainReply, AdminError>> {
            use std::sync::atomic::Ordering::SeqCst;
            Box::pin(async move {
                if request.operation() == "lease_read" {
                    let leases = self.receipts.lock().unwrap().get(&admission).cloned();
                    return Ok(DomainReply::new(
                        "lease_status_reply",
                        json!({"revision": 1, "leases": leases.into_iter().collect::<Vec<_>>()})
                            .as_object()
                            .unwrap()
                            .clone(),
                    ));
                }

                let id = request.value()["acquire_request_id"].as_str().unwrap();
                let receipt = json!({
                    "lease_id": id, "acquire_request_id": id, "kind": "capture_test",
                    "remaining_ms": 30000, "maximum_remaining_ms": 300000
                });
                let mut status = receipt.clone();
                status["state"] = json!("starting");
                status["outcome"] = json!("pending");
                status["reason"] = Value::Null;
                status["cleanup"] = json!("not_started");
                status["result"] = Value::Null;
                self.receipts.lock().unwrap().insert(admission, status);

                let (release, resume) = tokio::sync::oneshot::channel();
                self.parked.lock().unwrap().push(release);
                self.acquired.fetch_add(1, SeqCst);
                self.entered.notify_one();
                // The first test never releases an admitted reply; the server
                // request timeout cannot undo its owner-side effect.
                let _ = resume.await;
                self.completed.fetch_add(1, SeqCst);
                self.finished.notify_one();
                if id == "old-error" {
                    Err(AdminError::Rejected("invalid_request".into()))
                } else {
                    let mut receipt = receipt;
                    receipt["admission"] = json!("accepted");
                    Ok(DomainReply::new(
                        "lease_reply",
                        receipt.as_object().unwrap().clone(),
                    ))
                }
            })
        }
    }

    #[tokio::test]
    async fn reused_subscription_name_fences_pending_success_and_error_replies() {
        use std::sync::atomic::Ordering::SeqCst;

        let root = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-lease-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let endpoint = Endpoint::new(&root).unwrap();
        let mut bound = endpoint.bind().unwrap();
        let owner = Arc::new(LeasePeer::default());
        let server = AdminServer::new(
            endpoint.clone(),
            "target".into(),
            Credential::from_native("credential".into()).unwrap(),
            owner.clone(),
            ProjectionOwner::new(),
        )
        .unwrap();
        let (client, stream) = tokio::join!(endpoint.connect(), bound.accept());
        let client = client.unwrap();
        let stream = stream.unwrap();
        let mut task = tokio::spawn(async move {
            server
                .attach(stream, "instance".into(), Arc::new(Semaphore::new(1)), None)
                .await
        });
        let (read, mut write) = tokio::io::split(client);
        let mut read = BufReader::new(read);
        let limits = Limits::default();
        write_frame(
            &mut write,
            &json!({
                "type":"hello","request_id":"hello","protocol":"integration-admin",
                "version":5,"role":"frontend","target_id":"target","credential":"credential"
            }),
            &limits,
            true,
        )
        .await
        .unwrap();
        let hello = bounded(read_frame(&mut read, &limits, false), &mut task)
            .await
            .unwrap();
        let identity = json!({
            "target_id":"target","instance_id":"instance","connection_id":hello["connection_id"],
            "subscription_id":"same-name"
        });
        let frame = |kind: &str, id: &str, mut fields: Value| {
            fields
                .as_object_mut()
                .unwrap()
                .extend(identity.as_object().unwrap().clone());
            fields["type"] = json!(kind);
            fields["request_id"] = json!(id);
            fields
        };
        let subscribe = frame("subscribe", "old", json!({}));
        write_frame(&mut write, &subscribe, &limits, true)
            .await
            .unwrap();
        assert_eq!(
            bounded(read_frame(&mut read, &limits, false), &mut task)
                .await
                .unwrap()["type"],
            "subscription_ready"
        );
        for (index, id) in ["old-success", "old-error"].into_iter().enumerate() {
            write_frame(
                &mut write,
                &frame("lease_acquire", id, lease_acquire_payload(id, "same-name")),
                &limits,
                true,
            )
            .await
            .unwrap();
            bounded(
                async {
                    while owner.acquired.load(SeqCst) <= index {
                        owner.entered.notified().await;
                    }
                },
                &mut task,
            )
            .await;
        }
        write_frame(
            &mut write,
            &frame("unsubscribe", "retire", json!({})),
            &limits,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            bounded(read_frame(&mut read, &limits, false), &mut task)
                .await
                .unwrap()["request_id"],
            "retire"
        );
        assert_eq!(owner.retired.load(SeqCst), 1);
        write_frame(
            &mut write,
            &frame("subscribe", "new", json!({})),
            &limits,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            bounded(read_frame(&mut read, &limits, false), &mut task)
                .await
                .unwrap()["request_id"],
            "new"
        );
        for release in owner.parked.lock().unwrap().drain(..) {
            release.send(()).unwrap();
        }
        bounded(
            async {
                while owner.completed.load(SeqCst) < 2 {
                    owner.finished.notified().await;
                }
            },
            &mut task,
        )
        .await;
        write_frame(
            &mut write,
            &frame("lease_read", "current", json!({"lease_id":null})),
            &limits,
            true,
        )
        .await
        .unwrap();
        let current = bounded(read_frame(&mut read, &limits, false), &mut task)
            .await
            .unwrap();
        assert_eq!(current["request_id"], "current");
        assert_eq!(current["leases"], json!([]));
        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            read_frame(&mut read, &limits, false)
        )
        .await
        .is_err());
        drop(write);
        drop(read);
        assert!(matches!(
            finish(&mut task).await.unwrap(),
            Err(AdminError::Unavailable)
        ));
        let (client, stream) = tokio::join!(endpoint.connect(), bound.accept());
        drop(client.unwrap());
        drop(stream.unwrap());
        bound.retire_confirmed().await.unwrap();
        drop(bound);
        drop(endpoint);
        std::fs::remove_dir(root).unwrap();
    }
    #[tokio::test]
    async fn disconnected_lease_work_is_fenced_before_reconnect() {
        use crate::integration_admin::AdminClient;
        use std::sync::atomic::Ordering::SeqCst;
        let root = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
            .join(format!(".kiki-lease-disconnect-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let endpoint = Endpoint::new(&root).unwrap();
        let owner = Arc::new(LeasePeer::default());
        let credential = || Credential::from_native("credential".into()).unwrap();
        let server = AdminServer::new(
            endpoint.clone(),
            "target".into(),
            credential(),
            owner.clone(),
            ProjectionOwner::new(),
        )
        .unwrap()
        .bind()
        .unwrap();
        let (stop, shutdown) = watch::channel(false);
        let mut task = tokio::spawn(server.serve(shutdown));
        let client = bounded(
            AdminClient::connect(&endpoint, "target", &credential(), vec![]),
            &mut task,
        )
        .await
        .unwrap();
        let identity = bounded(client.ready_identity(), &mut task).await.unwrap();
        let request_client = client.clone();
        let request = tokio::spawn(async move {
            request_client
                .request(
                    "lease_acquire",
                    lease_acquire_payload("parked", &identity.subscription_id),
                )
                .await
        });
        bounded(
            async {
                while owner.acquired.load(SeqCst) == 0 {
                    owner.entered.notified().await;
                }
            },
            &mut task,
        )
        .await;
        bounded(client.close(), &mut task).await.unwrap();
        bounded(
            async {
                while owner.connections_retired.load(SeqCst) == 0 {
                    tokio::task::yield_now().await;
                }
            },
            &mut task,
        )
        .await;
        assert_eq!(owner.retired.load(SeqCst), 1);
        assert!(owner
            .parked
            .lock()
            .unwrap()
            .pop()
            .unwrap()
            .send(())
            .is_err());
        assert!(request.await.unwrap().is_err());
        let next = bounded(
            AdminClient::connect(&endpoint, "target", &credential(), vec![]),
            &mut task,
        )
        .await
        .unwrap();
        bounded(next.ready_identity(), &mut task).await.unwrap();
        bounded(next.close(), &mut task).await.unwrap();
        stop.send_replace(true);
        finish(&mut task).await.unwrap().unwrap();
        drop(endpoint);
        std::fs::remove_dir(root).unwrap();
    }
}
