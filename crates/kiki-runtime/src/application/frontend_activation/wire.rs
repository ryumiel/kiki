use serde::{Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use uuid::Uuid;

pub(super) const DESCRIPTOR_LIMIT: usize = 2048;
const FRAME_LIMIT: usize = 1024;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Identity {
    Darwin { dev: u32, ino: u64 },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Descriptor {
    pub format_version: u32,
    pub process_nonce: String,
    pub credential: String,
    pub directory_identity: Identity,
    pub endpoint_identity: Identity,
}

impl Descriptor {
    pub fn new(directory_identity: Identity, endpoint_identity: Identity) -> Self {
        Self {
            format_version: 1,
            process_nonce: id(),
            credential: format!("{}.{}", id(), id()),
            directory_identity,
            endpoint_identity,
        }
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > DESCRIPTOR_LIMIT {
            return None;
        }
        let value: Self = serde_json::from_slice(bytes).ok()?;
        (value.format_version == 1
            && valid_id(&value.process_nonce)
            && value
                .credential
                .split_once('.')
                .is_some_and(|(a, b)| valid_id(a) && valid_id(b)))
        .then_some(value)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
enum Protocol {
    #[serde(rename = "frontend-activation-v1")]
    Activation,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Show {
    Show,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ResultType {
    Result,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Status {
    Shown,
    Unavailable,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    protocol: Protocol,
    #[serde(rename = "type")]
    kind: Show,
    request_id: String,
    process_nonce: String,
    credential: String,
}

impl Request {
    pub fn new(descriptor: &Descriptor) -> Self {
        Self {
            protocol: Protocol::Activation,
            kind: Show::Show,
            request_id: id(),
            process_nonce: descriptor.process_nonce.clone(),
            credential: descriptor.credential.clone(),
        }
    }

    pub fn authenticates(&self, descriptor: &Descriptor) -> bool {
        // Length is public and fixed by the format. Fold every credential byte.
        let a = self.credential.as_bytes();
        let b = descriptor.credential.as_bytes();
        let matches =
            a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0;
        matches && valid_id(&self.request_id) && self.process_nonce == descriptor.process_nonce
    }

    pub fn reply(&self, status: Status) -> Reply {
        Reply {
            protocol: Protocol::Activation,
            kind: ResultType::Result,
            request_id: self.request_id.clone(),
            process_nonce: self.process_nonce.clone(),
            status,
        }
    }

    pub fn confirms(&self, reply: Reply) -> bool {
        reply.request_id == self.request_id
            && reply.process_nonce == self.process_nonce
            && reply.status == Status::Shown
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply {
    protocol: Protocol,
    #[serde(rename = "type")]
    kind: ResultType,
    request_id: String,
    process_nonce: String,
    status: Status,
}

fn id() -> String {
    Uuid::new_v4().to_string()
}

fn valid_id(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|uuid| {
        uuid.get_version_num() == 4
            && uuid.get_variant() == uuid::Variant::RFC4122
            && uuid.as_hyphenated().to_string() == value
    })
}

pub(super) async fn read_frame<T: serde::de::DeserializeOwned>(
    stream: &mut UnixStream,
) -> Option<T> {
    let mut frame = [0; FRAME_LIMIT];
    let mut used = 0;
    while used < frame.len() {
        let n = stream.read(&mut frame[used..]).await.ok()?;
        if n == 0 {
            return None;
        }
        if let Some(lf) = frame[used..used + n].iter().position(|b| *b == b'\n') {
            return serde_json::from_slice(&frame[..used + lf]).ok();
        }
        used += n;
    }
    None
}

pub(super) async fn write_frame(stream: &mut UnixStream, value: &impl Serialize) -> io::Result<()> {
    stream.write_all(&encode_frame(value)?).await
}

pub(super) fn encode_frame(value: &impl Serialize) -> io::Result<Vec<u8>> {
    let mut frame = serde_json::to_vec(value)?;
    if frame.len() >= FRAME_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    frame.push(b'\n');
    Ok(frame)
}
