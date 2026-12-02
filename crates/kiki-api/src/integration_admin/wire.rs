use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::LazyLock;
#[cfg(any(test, target_os = "macos", windows))]
use std::time::Duration;
#[cfg(any(test, target_os = "macos", windows))]
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("local administration unavailable")]
    Unavailable,
    #[error("local endpoint security check failed")]
    Security,
    #[error(
        "local administration endpoint path is too long; select a shorter protected KIKI_DATA_DIR"
    )]
    EndpointPathLength,
    #[error("administration endpoint cleanup could not be confirmed")]
    CleanupUnconfirmed,
    #[error("invalid administration frame")]
    InvalidFrame,
    #[error("administration attachment overflow")]
    Overflow,
    #[error("administration request timed out")]
    Timeout,
    #[error("command outcome unknown; explicit user reconciliation required")]
    OutcomeUnknown,
    #[error("administration request rejected: {0}")]
    Rejected(String),
    #[error("administration I/O failure")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Deserialize)]
pub struct Limits {
    pub max_frame_bytes_including_lf: usize,
    pub max_pending_requests: usize,
    pub max_queued_frames: usize,
    pub max_queued_bytes: usize,
    pub attachment_timeout_ms: u64,
    pub request_timeout_ms: u64,
    pub max_hydration_frames: usize,
    pub max_hydration_bytes: usize,
    pub max_consecutive_refreshes: usize,
    pub min_refresh_interval_ms: u64,
    pub temporary_lease_ms: u64,
    pub max_lease_acquisition_ms: u64,
    pub cleanup_timeout_ms: u64,
    pub max_retained_operations: usize,
}
impl Default for Limits {
    fn default() -> Self {
        let profile: Value = serde_json::from_str(include_str!(
            "../../../../contracts/integration-admin-profile.json"
        ))
        .expect("registered profile");
        serde_json::from_value(profile["limits"].clone()).expect("registered limits")
    }
}
impl Limits {
    #[cfg(any(test, target_os = "macos", windows))]
    pub(crate) fn request_timeout(&self) -> Duration {
        Duration::from_millis(self.request_timeout_ms)
    }
}
static CLIENT: LazyLock<jsonschema::JSONSchema> = LazyLock::new(|| validator("client"));
static SERVER: LazyLock<jsonschema::JSONSchema> = LazyLock::new(|| validator("server"));
fn validator(direction: &str) -> jsonschema::JSONSchema {
    let mut schema: Value = serde_json::from_str(include_str!(
        "../../../../contracts/integration-admin.schema.json"
    ))
    .expect("registered schema");
    schema["oneOf"] = json!([{ "$ref": format!("#/$defs/{direction}") }]);
    jsonschema::JSONSchema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .compile(&schema)
        .expect("registered schema compiles")
}
pub(crate) fn validate(value: &Value, client: bool) -> Result<(), AdminError> {
    let schema = if client { &*CLIENT } else { &*SERVER };
    if schema.is_valid(value) {
        Ok(())
    } else {
        Err(AdminError::InvalidFrame)
    }
}
/// Schema-admitted envelope. No caller-selected invoke/path can reach a domain owner.
#[derive(Clone)]
pub struct Request(Value);
impl Request {
    #[cfg(any(test, target_os = "macos", windows))]
    pub(crate) fn new(value: Value) -> Result<Self, AdminError> {
        validate(&value, true)?;
        Ok(Self(value))
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
    pub fn operation(&self) -> &str {
        self.0["type"].as_str().expect("validated operation")
    }
    pub fn is_mutation(&self) -> bool {
        is_mutation(self.operation())
    }
}
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn is_scoped_settings_operation(operation: &str) -> bool {
    matches!(
        operation,
        "settings_choices" | "lease_read" | "lease_acquire" | "lease_renew" | "lease_release"
    )
}

pub(crate) fn is_mutation(op: &str) -> bool {
    !matches!(
        op,
        "hello"
            | "subscribe"
            | "unsubscribe"
            | "snapshot"
            | "history"
            | "settings_read"
            | "settings_choices"
            | "lease_read"
            | "credential_status"
            | "lifecycle_status"
    )
}
/// Owner's domain result; the transport supplies correlation and attachment identity.
pub struct DomainReply {
    pub kind: String,
    pub payload: serde_json::Map<String, Value>,
    pub(crate) continuation: Option<ReplyContinuation>,
}
/// Owned admission survives failed writes and attachment cancellation. The
/// transport keeps this through its bounded reply attempt, then releases it.
pub(crate) struct ReplyContinuation(Option<Box<dyn FnOnce() + Send>>);
impl Drop for ReplyContinuation {
    fn drop(&mut self) {
        if let Some(continue_owned) = self.0.take() {
            continue_owned();
        }
    }
}
impl DomainReply {
    pub fn new(kind: &str, payload: serde_json::Map<String, Value>) -> Self {
        Self {
            kind: kind.into(),
            payload,
            continuation: None,
        }
    }
    pub fn after_delivery(mut self, continue_owned: impl FnOnce() + Send + 'static) -> Self {
        self.continuation = Some(ReplyContinuation(Some(Box::new(continue_owned))));
        self
    }
}
#[cfg(any(test, target_os = "macos", windows))]
pub(crate) async fn read_frame<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    limits: &Limits,
    client: bool,
) -> Result<Value, AdminError> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Err(AdminError::Unavailable);
        }
        let end = available.iter().position(|b| *b == b'\n');
        let count = end.map_or(available.len(), |n| n + 1);
        if bytes.len() + count > limits.max_frame_bytes_including_lf {
            return Err(AdminError::Overflow);
        }
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if end.is_some() {
            break;
        }
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| AdminError::InvalidFrame)?;
    let value: Value = serde_json::from_str(text).map_err(|_| AdminError::InvalidFrame)?;
    validate(&value, client)?;
    Ok(value)
}
#[cfg(any(test, target_os = "macos", windows))]
pub(crate) async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
    limits: &Limits,
    client: bool,
) -> Result<(), AdminError> {
    validate(value, client)?;
    let mut bytes = serde_json::to_vec(value).map_err(|_| AdminError::InvalidFrame)?;
    bytes.push(b'\n');
    if bytes.len() > limits.max_frame_bytes_including_lf {
        return Err(AdminError::Overflow);
    }
    tokio::time::timeout(limits.request_timeout(), writer.write_all(&bytes))
        .await
        .map_err(|_| AdminError::Timeout)??;
    Ok(())
}

#[cfg(any(target_os = "macos", windows))]
pub(crate) struct Reader {
    frames: tokio::sync::mpsc::Receiver<(
        Result<Value, AdminError>,
        Option<tokio::sync::OwnedSemaphorePermit>,
    )>,
    task: tokio::task::JoinHandle<()>,
}
#[cfg(any(target_os = "macos", windows))]
impl Reader {
    pub(crate) fn start<R: tokio::io::AsyncRead + Send + Unpin + 'static>(
        reader: R,
        client: bool,
    ) -> Self {
        Self::start_tracked(reader, client, None)
    }

    pub(crate) fn start_tracked<R: tokio::io::AsyncRead + Send + Unpin + 'static>(
        reader: R,
        client: bool,
        live: Option<tokio::sync::OwnedSemaphorePermit>,
    ) -> Self {
        let limits = Limits::default();
        let (tx, frames) = tokio::sync::mpsc::channel(limits.max_queued_frames);
        let budget = std::sync::Arc::new(tokio::sync::Semaphore::new(limits.max_queued_bytes));
        let task = tokio::spawn(async move {
            let _live = live;
            let mut reader = tokio::io::BufReader::new(reader);
            loop {
                let value = read_frame(&mut reader, &limits, client).await;
                let size = value
                    .as_ref()
                    .ok()
                    .and_then(|v| serde_json::to_vec(v).ok())
                    .map_or(0, |b| b.len() + 1);
                let permit = if size == 0 {
                    None
                } else {
                    match budget.clone().try_acquire_many_owned(size as u32) {
                        Ok(p) => Some(p),
                        Err(_) => {
                            let _ = tx.send((Err(AdminError::Overflow), None)).await;
                            return;
                        }
                    }
                };
                let failed = value.is_err();
                if tx.try_send((value, permit)).is_err() {
                    return;
                }
                if failed {
                    return;
                }
            }
        });
        Self { frames, task }
    }
    pub(crate) async fn stop(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }

    pub(crate) async fn next(&mut self) -> Result<Value, AdminError> {
        self.frames.recv().await.ok_or(AdminError::Unavailable)?.0
    }
}
#[cfg(any(target_os = "macos", windows))]
impl Drop for Reader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lifecycle_status_is_read_only_and_rejects_private_or_unknown_fields() {
        let request = serde_json::json!({"type":"lifecycle_status","request_id":"r",
            "target_id":"t","instance_id":"i","connection_id":"c"});
        assert!(super::validate(&request, true).is_ok());
        assert!(!super::is_mutation("lifecycle_status"));
        let mut reply = request.clone();
        reply["type"] = serde_json::json!("lifecycle_status_reply");
        for (key, value) in [
            ("process_id", serde_json::json!(42)),
            ("runtime_instance_id", serde_json::Value::Null),
            ("runtime_state", serde_json::json!("starting")),
            ("presentation_state", serde_json::json!("hidden")),
            ("retirement_state", serde_json::json!("not_requested")),
        ] {
            reply[key] = value;
        }
        assert!(super::validate(&reply, false).is_ok());
        reply["credential"] = serde_json::json!("must-not-appear");
        assert!(super::validate(&reply, false).is_err());
        reply.as_object_mut().unwrap().remove("credential");
        reply["runtime_state"] = serde_json::json!("probably_ready");
        assert!(super::validate(&reply, false).is_err());
    }

    #[test]
    fn admitted_continuation_survives_dropped_reply_exactly_once() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let completed = Arc::new(AtomicUsize::new(0));
        let target = completed.clone();
        let reply =
            super::DomainReply::new("ack", serde_json::Map::new()).after_delivery(move || {
                target.fetch_add(1, Ordering::SeqCst);
            });
        assert_eq!(completed.load(Ordering::SeqCst), 0);
        drop(reply);
        assert_eq!(completed.load(Ordering::SeqCst), 1);
    }
    use super::*;
    #[tokio::test]
    async fn bounded_framing_preserves_fragmented_messages_and_rejects_wrong_direction() {
        let value = json!({"type":"hello","request_id":"r","protocol":"integration-admin","version":5,"role":"frontend","target_id":"target","credential":"credential"});
        assert!(Request::new(value.clone()).is_ok());
        assert!(validate(&value, false).is_err());
        let mut wrong = value.clone();
        wrong["unknown"] = true.into();
        assert!(validate(&wrong, true).is_err());
        let (mut writer, reader) = tokio::io::duplex(16);
        let expected = value.clone();
        let task = tokio::spawn(async move {
            write_frame(&mut writer, &value, &Limits::default(), true)
                .await
                .unwrap();
        });
        assert_eq!(
            read_frame(
                &mut tokio::io::BufReader::new(reader),
                &Limits::default(),
                true
            )
            .await
            .unwrap(),
            expected
        );
        task.await.unwrap();
    }
    #[test]
    fn v1_hello_parses_for_rejection_but_v1_hello_reply_is_inadmissible() {
        let hello = json!({
            "type": "hello",
            "request_id": "r",
            "protocol": "integration-admin",
            "version": 1,
            "role": "frontend",
            "target_id": "target",
            "credential": "credential"
        });
        assert!(validate(&hello, true).is_ok());
        let mut reply = json!({
            "type": "hello_reply",
            "request_id": "r",
            "protocol": "integration-admin",
            "version": 5,
            "target_id": "target",
            "instance_id": "instance",
            "connection_id": "connection",
            "runtime_instance_id": null,
            "runtime_ready": false,
            "retirement_event": null,
            "capabilities": []
        });
        assert!(validate(&reply, false).is_ok());
        reply["version"] = json!(1);
        assert!(validate(&reply, false).is_err());
    }

    #[test]
    fn lease_release_requires_scope_and_has_a_distinct_acknowledgment() {
        let mut frame = json!({
            "type": "lease_release",
            "request_id": "r",
            "target_id": "target",
            "instance_id": "instance",
            "connection_id": "connection",
            "subscription_id": "subscription",
            "lease_id": "lease"
        });
        assert!(validate(&frame, true).is_ok());
        let mut unscoped = frame.clone();
        unscoped.as_object_mut().unwrap().remove("subscription_id");
        assert!(validate(&unscoped, true).is_err());
        frame["type"] = json!("lease_release_ack");
        assert!(validate(&frame, false).is_ok());
        frame["cleanup"] = json!("confirmed");
        assert!(validate(&frame, false).is_err());
    }

    #[test]
    fn draft_2020_conditional_operation_projection_is_enforced() {
        let frame = json!({"type":"state_changed","projection":{"identity":{"target_id":"t","instance_id":"i","connection_id":"c","subscription_id":"s"},"domain":"operations","runtime_instance_id":null,"revision":0,"state":{"anything":true}}});
        assert!(validate(&frame, false).is_err());
        let mut valid = frame;
        valid["projection"]["state"] = json!({"operations":[],"availability":"unknown"});
        assert!(validate(&valid, false).is_ok());
    }
}
