//! Strict native Integration identity record formats.
use serde::{Deserialize, Serialize};
use uuid::{Uuid, Variant};

pub(super) const RECORD_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum RecordState {
    Pending,
    Committed,
}

impl<'de> Deserialize<'de> for RecordState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "pending" => Ok(Self::Pending),
            "committed" => Ok(Self::Committed),
            _ => Err(serde::de::Error::custom("invalid identity marker state")),
        }
    }
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum CanonicalRoot {
    Unix { bytes_hex: String },
    Windows { utf16le_hex: String },
}

#[derive(PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum RootFingerprint {
    Unix {
        dev_hex: String,
        ino_hex: String,
    },
    Windows {
        volume_hex: String,
        file_id_hex: String,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Marker {
    pub(super) format_version: u8,
    pub(super) state: RecordState,
    pub(super) transaction_id: String,
    pub(super) target_id: String,
    #[serde(deserialize_with = "decode_object")]
    pub(super) canonical_root: CanonicalRoot,
    #[serde(deserialize_with = "decode_object")]
    pub(super) native_root_fingerprint: RootFingerprint,
}

fn decode_object<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Object<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a named identity object")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    deserializer.deserialize_map(Object(std::marker::PhantomData))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CredentialRecord {
    pub(super) format_version: u8,
    pub(super) transaction_id: String,
    pub(super) target_id: String,
    pub(super) secret: String,
}

pub(super) enum Record<T> {
    Absent,
    Malformed,
    Valid(T),
}

pub(super) fn uuid_v4(text: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(text).ok()?;
    (id.get_version_num() == 4 && id.get_variant() == Variant::RFC4122 && id.to_string() == text)
        .then_some(id)
}

pub(super) fn hex(bytes: impl IntoIterator<Item = u8>) -> String {
    use std::fmt::Write as _;
    let mut output = String::new();
    for byte in bytes {
        write!(output, "{byte:02x}").expect("writing a String cannot fail");
    }
    output
}

fn hex_form(value: &str, length: Option<usize>) -> bool {
    !value.is_empty()
        && value.len().is_multiple_of(2)
        && length.is_none_or(|len| value.len() == len)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn valid_marker(record: &Marker) -> bool {
    if record.format_version != 1
        || uuid_v4(&record.transaction_id).is_none()
        || uuid_v4(&record.target_id).is_none()
    {
        return false;
    }
    match (&record.canonical_root, &record.native_root_fingerprint) {
        (CanonicalRoot::Unix { bytes_hex }, RootFingerprint::Unix { dev_hex, ino_hex }) => {
            cfg!(unix)
                && valid_unix_path(bytes_hex)
                && hex_form(dev_hex, Some(16))
                && hex_form(ino_hex, Some(16))
        }
        (
            CanonicalRoot::Windows { utf16le_hex },
            RootFingerprint::Windows {
                volume_hex,
                file_id_hex,
            },
        ) => {
            valid_windows_path(utf16le_hex)
                && hex_form(volume_hex, Some(16))
                && hex_form(file_id_hex, Some(32))
        }
        _ => false,
    }
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if !hex_form(value, None) {
        return None;
    }
    Some(
        (0..value.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&value[i..i + 2], 16).expect("validated hexadecimal byte"))
            .collect(),
    )
}

fn valid_unix_path(text: &str) -> bool {
    let Some(bytes) = decode_hex(text) else {
        return false;
    };
    let Some(tail) = bytes.strip_prefix(b"/") else {
        return false;
    };
    tail.is_empty()
        || tail
            .split(|b| *b == b'/')
            .all(|part| !part.is_empty() && part != b"." && part != b".." && !part.contains(&0))
}

#[cfg(not(windows))]
fn valid_windows_path(_: &str) -> bool {
    false
}

#[cfg(windows)]
fn valid_windows_path(text: &str) -> bool {
    let Some(bytes) = decode_hex(text) else {
        return false;
    };
    if !bytes.len().is_multiple_of(2) {
        return false;
    }
    let wide: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    const BACKSLASH: u16 = b'\\' as u16;
    const DOT: u16 = b'.' as u16;
    const VERBATIM: [u16; 4] = [BACKSLASH, BACKSLASH, b'?' as u16, BACKSLASH];
    let disk = wide.strip_prefix(&VERBATIM).unwrap_or(&wide);
    let [letter, colon, separator, tail @ ..] = disk else {
        return false;
    };
    if !u8::try_from(*letter).is_ok_and(|ch| ch.is_ascii_alphabetic())
        || *colon != b':' as u16
        || *separator != BACKSLASH
    {
        return false;
    }
    tail.is_empty()
        || tail.split(|unit| *unit == BACKSLASH).all(|part| {
            !part.is_empty()
                && part != [DOT]
                && part != [DOT, DOT]
                && !part.iter().any(|unit| matches!(*unit, 0 | 47 | 58))
        })
}

pub(super) fn valid_credential(record: &CredentialRecord) -> bool {
    record.format_version == 1
        && uuid_v4(&record.target_id).is_some()
        && uuid_v4(&record.transaction_id).is_some()
        && record
            .secret
            .split_once('.')
            .is_some_and(|(a, b)| uuid_v4(a).is_some() && uuid_v4(b).is_some())
}

pub(super) fn decode<T: for<'de> Deserialize<'de>>(
    bytes: Option<Vec<u8>>,
    valid: impl Fn(&T) -> bool,
) -> Record<T> {
    let Some(bytes) = bytes else {
        return Record::Absent;
    };
    if bytes.len() > RECORD_LIMIT
        || bytes
            .iter()
            .copied()
            .find(|&b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            != Some(b'{')
    {
        return Record::Malformed;
    }
    match serde_json::from_slice(&bytes) {
        Ok(value) if valid(&value) => Record::Valid(value),
        _ => Record::Malformed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn unix_marker_requires_strict_objects_and_current_host_tags() {
        let target = Uuid::new_v4();
        let transaction = Uuid::new_v4();
        let marker = serde_json::json!({
            "format_version": 1,
            "state": "pending",
            "target_id": target.to_string(),
            "transaction_id": transaction.to_string(),
            "canonical_root": {"kind": "unix", "bytes_hex": "2fff"},
            "native_root_fingerprint": {
                "kind": "unix", "dev_hex": "0000000000000001", "ino_hex": "0000000000000002"
            }
        });
        let classify = |value: &serde_json::Value| {
            decode(Some(serde_json::to_vec(value).unwrap()), valid_marker)
        };
        assert!(matches!(classify(&marker), Record::Valid(_)));
        for bad_root in [
            serde_json::json!(["unix", "2fff"]),
            serde_json::json!({"kind": "windows", "utf16le_hex": "43003a005c00"}),
            serde_json::json!({"kind": "unix", "bytes_hex": "2f2e2e"}),
            serde_json::json!({"kind": "unix", "bytes_hex": "2fFF"}),
            serde_json::json!({"kind": "unix", "bytes_hex": "2fff", "extra": true}),
        ] {
            let mut bad = marker.clone();
            bad["canonical_root"] = bad_root;
            assert!(matches!(classify(&bad), Record::Malformed));
        }
        let mut bad = marker.clone();
        bad["state"] = serde_json::json!(0);
        assert!(matches!(classify(&bad), Record::Malformed));
    }

    #[test]
    fn absence_and_oversized_records_are_distinct() {
        assert!(matches!(decode(None, valid_marker), Record::Absent));
        assert!(matches!(
            decode(Some(vec![b' '; RECORD_LIMIT + 1]), valid_marker),
            Record::Malformed
        ));
    }

    #[test]
    fn credential_decode_refuses_duplicates_unknown_fields_and_noncanonical_ids() {
        let id = Uuid::new_v4();
        let transaction = Uuid::new_v4();
        let secret = format!("{}.{}", Uuid::new_v4(), Uuid::new_v4());
        let exact = format!(
            r#"{{"format_version":1,"transaction_id":"{transaction}","target_id":"{id}","secret":"{secret}"}}"#
        );
        assert!(matches!(
            decode(Some(exact.clone().into_bytes()), valid_credential),
            Record::Valid(_)
        ));
        for bad in [
            exact.replace(
                "\"format_version\":1",
                "\"format_version\":1,\"format_version\":1",
            ),
            exact.replace("\"format_version\":1", "\"format_version\":1,\"unknown\":1"),
            exact.replace(&id.to_string(), &id.to_string().to_uppercase()),
        ] {
            assert!(matches!(
                decode(Some(bad.into_bytes()), valid_credential),
                Record::Malformed
            ));
        }
    }
}
