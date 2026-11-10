use super::{
    endpoint::{check_peer, Credential, Endpoint},
    projection::Queue,
    wire::{read_frame, validate, write_frame},
    AdminError, DomainReply, Identity, Limits, Projection, ProjectionOwner, Request,
};
use futures_util::{future::BoxFuture, stream::FuturesUnordered, StreamExt};
use serde_json::{json, Value};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{
    io::BufReader,
    net::UnixStream,
    sync::{watch, Semaphore},
    task::JoinSet,
};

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
struct Subscription {
    identity: Identity,
    queue: Arc<Queue>,
    owner: Arc<dyn AdminOwner>,
}
impl Drop for Subscription {
    fn drop(&mut self) {
        self.owner.subscription_retired(&self.identity);
    }
}
pub struct AdminServer {
    endpoint: Endpoint,
    target: String,
    credential: Credential,
    owner: Arc<dyn AdminOwner>,
    projections: ProjectionOwner,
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
        })
    }
    pub async fn serve(self, mut shutdown: watch::Receiver<bool>) -> Result<(), AdminError> {
        let bound = self.endpoint.bind()?;
        let server = Arc::new(self);
        let instance = uuid::Uuid::new_v4().to_string();
        // This is a host resource guard, not a new negotiated protocol setting.
        let permits = Arc::new(Semaphore::new(8));
        let mut attachments = JoinSet::new();
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                result=bound.listener.accept()=>{
                    let (stream, _) = result?;
                    if check_peer(&stream).is_err() {
                        continue;
                    }
                    if let Ok(permit) = permits.clone().try_acquire_owned() {
                        let server = server.clone();
                        let instance = instance.clone();
                        attachments.spawn(async move {
                            let _permit = permit;
                            let _ = server.attach(stream, instance).await;
                        });
                    }
                }
                _=shutdown.changed()=>break,
                Some(_)=attachments.join_next()=>{}
            }
        }
        attachments.abort_all();
        while attachments.join_next().await.is_some() {}
        drop(bound);
        Ok(())
    }
    async fn attach(&self, stream: UnixStream, instance: String) -> Result<(), AdminError> {
        let limits = Limits::default();
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);
        let hello = tokio::time::timeout(
            Duration::from_millis(limits.attachment_timeout_ms),
            read_frame(&mut reader, &limits, true),
        )
        .await
        .map_err(|_| AdminError::Timeout)??;
        let code = if hello["type"] != "hello" {
            Some("invalid_request")
        } else if hello["version"] != 1 {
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
        write_frame(&mut writer,&json!({"type":"hello_reply","request_id":hello["request_id"],"protocol":"integration-admin","version":1,"target_id":self.target,"instance_id":instance,"connection_id":connection,"runtime_instance_id":runtime,"runtime_ready":ready,"capabilities":capabilities}),&limits,false).await?;
        let base =
            json!({"target_id":self.target,"instance_id":instance,"connection_id":connection});
        let mut subscription: Option<Subscription> = None;
        let mut pending: FuturesUnordered<BoxFuture<'static, (String, Value)>> =
            FuturesUnordered::new();
        let mut ids = HashSet::new();
        let mut reading = super::wire::Reader::start(reader, true);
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
                            if self.owner.admit_subscription().is_err() {
                                write_frame(
                                    &mut writer,
                                    &error(&base, &id, "unavailable"),
                                    &limits,
                                    false,
                                )
                                .await?;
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
                            let queue = self.projections.subscribe(identity.clone())?;
                            write_frame(
                                &mut writer,
                                &json!({"type":"subscription_ready","request_id":id,"identity":identity}),
                                &limits,
                                false,
                            )
                            .await?;
                            subscription = Some(Subscription {
                                identity,
                                queue,
                                owner: self.owner.clone(),
                            });
                        }
                        "unsubscribe" => {
                            if subscription
                                .as_ref()
                                .is_none_or(|s| v["subscription_id"] != s.identity.subscription_id)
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
                            let identity = &subscribed.identity;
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
                                (id, response)
                            }));
                        }
                        op if capabilities.iter().any(|c| c == op) => {
                            if pending.len() >= limits.max_pending_requests {
                                write_frame(&mut writer, &error(&base, &id, "busy"), &limits, false).await?;
                                continue;
                            }
                            ids.insert(id.clone());
                            let owner = self.owner.clone();
                            let base = base.clone();
                            let timeout = limits.request_timeout();
                            pending.push(Box::pin(async move {
                                let result = tokio::time::timeout(timeout, owner.handle(request)).await;
                                let value = match result {
                                    Ok(Ok(response)) => {
                                        reply(&base, &id, &response.kind, Value::Object(response.payload))
                                    }
                                    Ok(Err(AdminError::Rejected(code))) => error(&base, &id, &code),
                                    _ => error(&base, &id, "unavailable"),
                                };
                                (id, value)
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
                Some((id,response))=pending.next()=>{
                    ids.remove(&id);
                    validate(&response, false)?;
                    write_frame(&mut writer, &response, &limits, false).await?;
                }
                event=async {match &subscription {Some(s)=>s.queue.next().await,None=>std::future::pending().await}}=>{
                    write_frame(&mut writer,&event?,&limits,false).await?;
                }
            }
        }
    }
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
