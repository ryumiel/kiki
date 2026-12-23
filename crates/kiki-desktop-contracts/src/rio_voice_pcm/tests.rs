use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Wire {
    hex: String,
    #[serde(default)]
    append_zero_samples: usize,
}

impl Wire {
    fn bytes(&self) -> Vec<u8> {
        let hex = format!("{}{}", self.hex, "0000".repeat(self.append_zero_samples));
        assert_eq!(hex.len() % 2, 0);
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }
}

#[derive(Deserialize)]
struct Valid {
    #[serde(flatten)]
    wire: Wire,
    kind: String,
    operation_id: String,
    stream_id: u32,
    start_sample: u32,
    samples: Vec<i16>,
}

#[derive(Deserialize)]
struct Vectors {
    pcm: Vec<Valid>,
    invalid_pcm: Vec<Wire>,
    invalid_operation_ids: Vec<String>,
    session: Vec<Wire>,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!(
        "../../../../contracts/fixtures/rio-voice-v4.json"
    ))
    .unwrap()
}

#[test]
fn common_bytes_in_both_directions() {
    let valid = vectors().pcm;
    assert_eq!(valid.len(), 3);
    for v in valid {
        let bytes = v.wire.bytes();
        let mut samples = v.samples;
        samples.resize(samples.len() + v.wire.append_zero_samples, 0);
        let expected = Frame {
            kind: match v.kind.as_str() {
                "input" => Kind::Input,
                "output" => Kind::Output,
                other => panic!("unknown fixture kind {other}"),
            },
            operation_id: v.operation_id,
            stream_id: v.stream_id,
            start_sample: v.start_sample,
            samples,
        };
        assert_eq!(expected.encode().unwrap(), bytes);
        assert_eq!(Frame::decode(&bytes).unwrap(), expected);
    }
}

#[test]
fn reject_malformed_messages_and_ids() {
    let v = vectors();
    assert_eq!(v.invalid_pcm.len(), 8);
    for wire in v.invalid_pcm {
        assert!(Frame::decode(&wire.bytes()).is_err(), "{}", wire.hex);
    }
    let mut frame = Frame::decode(&v.pcm[0].wire.bytes()).unwrap();
    assert_eq!(v.invalid_operation_ids.len(), 3);
    for id in v.invalid_operation_ids {
        frame.operation_id = id;
        assert_eq!(frame.encode(), Err(Error::OperationId));
    }
}

#[test]
fn encoding_limits() {
    let mut frame = Frame::decode(&vectors().pcm[0].wire.bytes()).unwrap();
    frame.start_sample = i32::MAX as u32;
    assert_eq!(Frame::decode(&frame.encode().unwrap()).unwrap(), frame);
    frame.start_sample += 1;
    assert_eq!(frame.encode(), Err(Error::Offset));
    frame.start_sample = 0;
    for id in [0, 1 << 31] {
        frame.stream_id = id;
        assert_eq!(frame.encode(), Err(Error::StreamId));
    }
    frame.stream_id = 1;
    for count in [0, 481] {
        frame.samples.resize(count, 0);
        assert_eq!(frame.encode(), Err(Error::Payload));
    }
}

#[test]
fn session_cases_are_well_formed() {
    let cases = vectors().session;
    assert_eq!(cases.len(), 7);
    for wire in cases {
        let bytes = wire.bytes();
        assert_eq!(Frame::decode(&bytes).unwrap().encode().unwrap(), bytes);
    }
}
