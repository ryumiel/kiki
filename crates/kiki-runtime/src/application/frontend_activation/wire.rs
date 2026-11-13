use serde::de::{value::MapAccessDeserializer, DeserializeOwned, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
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
    #[serde(deserialize_with = "object")]
    pub directory_identity: Identity,
    #[serde(deserialize_with = "object")]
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
        let value: Self = decode_object(bytes)?;
        (value.format_version == 1
            && valid_id(&value.process_nonce)
            && value
                .credential
                .split_once('.')
                .is_some_and(|(a, b)| valid_id(a) && valid_id(b)))
        .then_some(value)
    }
}

const PROTOCOL: &str = "frontend-activation-v1";

#[derive(Clone, Copy)]
pub(super) enum Status {
    Shown,
    Unavailable,
}

impl Status {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Shown => "shown",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    protocol: String,
    #[serde(rename = "type")]
    kind: String,
    request_id: String,
    process_nonce: String,
    credential: String,
}

impl Request {
    pub fn new(descriptor: &Descriptor) -> Self {
        Self {
            protocol: PROTOCOL.into(),
            kind: "show".into(),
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
        self.protocol == PROTOCOL
            && self.kind == "show"
            && matches
            && valid_id(&self.request_id)
            && self.process_nonce == descriptor.process_nonce
    }

    pub fn reply(&self, status: Status) -> Reply {
        Reply {
            protocol: PROTOCOL.into(),
            kind: "result".into(),
            request_id: self.request_id.clone(),
            process_nonce: self.process_nonce.clone(),
            status: status.as_str().into(),
        }
    }

    pub fn confirms(&self, reply: Reply) -> bool {
        reply.protocol == PROTOCOL
            && reply.kind == "result"
            && reply.request_id == self.request_id
            && reply.process_nonce == self.process_nonce
            && reply.status == Status::Shown.as_str()
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply {
    protocol: String,
    #[serde(rename = "type")]
    kind: String,
    request_id: String,
    process_nonce: String,
    status: String,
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

// Serde's ordinary named-struct visitor can also accept positional arrays.
// Require maps at every schema object boundary without losing duplicate keys.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(decoder: D) -> Result<T, D::Error> {
    struct Object<T>(std::marker::PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, format: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            format.write_str("an activation object")
        }

        fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<T, M::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    decoder.deserialize_map(Object(std::marker::PhantomData))
}

fn decode_object<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = object(&mut decoder).ok()?;
    decoder.end().ok()?;
    Some(value)
}

pub(super) async fn read_frame<T: DeserializeOwned>(stream: &mut UnixStream) -> Option<T> {
    let mut frame = [0; FRAME_LIMIT];
    let mut used = 0;
    while used < frame.len() {
        let n = stream.read(&mut frame[used..]).await.ok()?;
        if n == 0 {
            return None;
        }
        if let Some(lf) = frame[used..used + n].iter().position(|b| *b == b'\n') {
            return decode_object(&frame[..used + lf]);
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn activation_discriminators_require_literal_strings() {
        let identity = Identity::Darwin { dev: 1, ino: 2 };
        let descriptor = Descriptor::new(identity, identity);
        let request = Request::new(&descriptor);
        let reply = request.reply(Status::Shown);

        for field in ["protocol", "type"] {
            let mut message = serde_json::to_value(&request).unwrap();
            let literal = message[field].as_str().unwrap().to_owned();
            message[field] = json!({ (literal): null });
            assert!(decode_object::<Request>(&serde_json::to_vec(&message).unwrap()).is_none());
        }
        for field in ["protocol", "type", "status"] {
            let mut message = serde_json::to_value(&reply).unwrap();
            let literal = message[field].as_str().unwrap().to_owned();
            message[field] = json!({ (literal): null });
            assert!(decode_object::<Reply>(&serde_json::to_vec(&message).unwrap()).is_none());
        }
    }

    #[test]
    fn activation_contract_rejects_positional_json_and_nested_nonobjects() {
        let identity = Identity::Darwin { dev: 1, ino: 2 };
        let descriptor = Descriptor::new(identity, identity);
        let request = Request::new(&descriptor);
        let reply = request.reply(Status::Shown);

        assert!(Descriptor::decode(&serde_json::to_vec(&descriptor).unwrap()).is_some());
        assert!(decode_object::<Request>(&serde_json::to_vec(&request).unwrap()).is_some());
        assert!(decode_object::<Reply>(&serde_json::to_vec(&reply).unwrap()).is_some());

        let positional_descriptor = json!([
            descriptor.format_version,
            descriptor.process_nonce,
            descriptor.credential,
            descriptor.directory_identity,
            descriptor.endpoint_identity
        ]);
        let positional_request = json!([
            "frontend-activation-v1",
            "show",
            request.request_id,
            request.process_nonce,
            request.credential
        ]);
        let positional_reply = json!([
            "frontend-activation-v1",
            "result",
            reply.request_id,
            reply.process_nonce,
            reply.status
        ]);
        assert!(Descriptor::decode(&serde_json::to_vec(&positional_descriptor).unwrap()).is_none());
        assert!(
            decode_object::<Request>(&serde_json::to_vec(&positional_request).unwrap()).is_none()
        );
        assert!(decode_object::<Reply>(&serde_json::to_vec(&positional_reply).unwrap()).is_none());

        let mut nested = serde_json::to_value(&descriptor).unwrap();
        nested["endpoint_identity"] = json!(["darwin", 1, 2]);
        assert!(Descriptor::decode(&serde_json::to_vec(&nested).unwrap()).is_none());
    }
}
