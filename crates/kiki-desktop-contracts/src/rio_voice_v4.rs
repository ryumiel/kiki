//! Payload boundary for the existing client state machines. The hello version
//! is normalized only after checking the peer's wire version. Audio never
//! travels as a text message. Socket ownership stays with each client.
use crate::rio_voice_pcm::{Frame, Kind};
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Value};
use std::{fmt, io, net::SocketAddr};

pub const LIMIT: usize = 65_536;

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// The caller must already own the admitted transport. This URL supplies
/// only the HTTP authority and resource; it never selects or opens a socket.
pub fn resource(peer: SocketAddr, protected: bool) -> io::Result<String> {
    if peer.port() == 0
        || peer.ip().is_unspecified()
        || peer.ip().is_multicast()
        || (!protected && !peer.ip().is_loopback())
        || matches!(peer, SocketAddr::V6(v) if v.scope_id() != 0)
    {
        return Err(invalid());
    }
    let scheme = if protected { "wss" } else { "ws" };
    Ok(format!("{scheme}://{peer}/voice"))
}

pub enum Payload {
    Text(String),
    Binary(Vec<u8>),
}

/// Adapt one already validated local queue entry. The PCM callback reads
/// the existing private queue representation, never a peer text payload.
pub fn outgoing(
    mut value: Value,
    shared: bool,
    samples: impl FnOnce(&str) -> Option<Vec<i16>>,
) -> io::Result<Payload> {
    match value["type"].as_str().ok_or_else(invalid)? {
        "manual_core_auth_begin" | "manual_core_auth_prove" if shared => return Err(invalid()),
        "input_audio" => {
            let number = |key: &str| {
                value[key]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(invalid)
            };
            let frame = Frame {
                kind: Kind::Input,
                operation_id: value["operation_id"].as_str().ok_or_else(invalid)?.into(),
                stream_id: number("utterance_id")?,
                start_sample: number("start_sample")?,
                samples: value["pcm_base64"]
                    .as_str()
                    .and_then(samples)
                    .ok_or_else(invalid)?,
            };
            if frame.start_sample as usize + frame.samples.len() > 480_000 {
                return Err(invalid());
            }
            return frame.encode().map(Payload::Binary).map_err(|_| invalid());
        }
        "hello" => value["version"] = json!(4),
        "output_audio" => return Err(invalid()),
        _ => {}
    }
    let text = value.to_string();
    if text.len() > LIMIT {
        return Err(invalid());
    }
    Ok(Payload::Text(text))
}

pub fn output(bytes: &[u8]) -> io::Result<Frame> {
    let frame = Frame::decode(bytes).map_err(|_| invalid())?;
    if frame.kind != Kind::Output
        || frame.start_sample as usize + frame.samples.len() > i32::MAX as usize
    {
        return Err(invalid());
    }
    Ok(frame)
}

/// Validate the resulting control with the selected shared or plain client
/// schema before dispatch. Message length includes all original whitespace.
pub fn control(text: &str, shared: bool) -> io::Result<Value> {
    // The native shared validator extends the plain control set. Shared v4
    // excludes the manual Core exchange even when its fields are valid.
    checked_control(text, |v| {
        !shared || v["type"] != "manual_core_auth_challenge"
    })
}

/// Apply a wire schema before adapting the hello to the local state machine.
pub fn checked_control(text: &str, accepts: impl FnOnce(&Value) -> bool) -> io::Result<Value> {
    if text.len() > LIMIT {
        return Err(invalid());
    }
    let Unique(mut value) = serde_json::from_str(text).map_err(|_| invalid())?;
    if !accepts(&value) {
        return Err(invalid());
    }
    match value["type"].as_str().ok_or_else(invalid)? {
        "hello_reply" if value["version"] == 4 => value["version"] = json!(3),
        "hello_reply" | "input_audio" | "output_audio" => return Err(invalid()),
        _ => {}
    }
    Ok(value)
}

// serde_json::Value normally keeps the last occurrence of a key. Detect
// duplicates while visiting each map, including nested objects in arrays.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value = Unique;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON with unique keys")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Unique, M::Error> {
                let mut fields = serde_json::Map::new();
                while let Some((key, Unique(value))) = map.next_entry()? {
                    if fields.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate key"));
                    }
                }
                Ok(Unique(Value::Object(fields)))
            }
            fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
                let mut values = Vec::new();
                while let Some(Unique(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(Unique(Value::Array(values)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        d.deserialize_any(Object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_core_authorization_is_plain_only() {
        let challenge =
            json!({"type":"manual_core_auth_challenge","request_id":1,"nonce":"01".repeat(32)})
                .to_string();
        assert!(control(&challenge, false).is_ok());
        assert!(control(&challenge, true).is_err());
        for message in [
            json!({"type":"manual_core_auth_begin","request_id":1}),
            json!({"type":"manual_core_auth_prove","request_id":2,"proof":"01".repeat(32)}),
        ] {
            assert!(outgoing(message.clone(), false, |_| None).is_ok());
            assert!(outgoing(message, true, |_| None).is_err());
        }
    }

    #[test]
    fn strict_text_and_authority() {
        for text in [
            r#"{"type":"output_audio"}"#,
            r#"{"type":"hello_reply","version":3}"#,
            r#"{"type":"status","x":[{"id":1,"\u0069d":2}]}"#,
            "[]",
            "{}{}",
        ] {
            assert!(control(text, false).is_err());
        }
        let mut text = r#"{"type":"transcript","text":"한"}"#.to_string();
        text.push_str(&" ".repeat(LIMIT - text.len()));
        assert!(control(&text, false).is_ok());
        text.push(' ');
        assert!(control(&text, false).is_err());
        assert!(resource("192.0.2.1:99".parse().unwrap(), false).is_err());
        assert_eq!(
            resource("[::1]:99".parse().unwrap(), false).unwrap(),
            "ws://[::1]:99/voice"
        );
    }
}
