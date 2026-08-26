use std::fmt;

pub const MSG_TYPE_AUDIO_DATA: u8 = 0x01;
pub const MSG_TYPE_AUDIO_CAPTURE: u8 = 0x02;

/// 6-byte header + raw PCM16 LE payload. See `docs/arch/overview.md` for wire format.
#[derive(Debug, Clone, PartialEq)]
pub struct BinaryAudioFrame {
    pub msg_type: u8,
    pub sample_rate: u32,
    pub is_final: bool,
    pub payload: Vec<u8>,
}

#[derive(Debug, PartialEq)]
pub enum BinaryAudioError {
    HeaderTooShort { actual: usize },
    InvalidFlags { value: u8 },
}

impl fmt::Display for BinaryAudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BinaryAudioError::HeaderTooShort { actual } => {
                write!(f, "buffer too short for header: {} bytes (need 6)", actual)
            }
            BinaryAudioError::InvalidFlags { value } => {
                write!(f, "invalid flags byte: 0x{:02X}", value)
            }
        }
    }
}

impl std::error::Error for BinaryAudioError {}

const HEADER_SIZE: usize = 6;

pub fn encode(frame: &BinaryAudioFrame) -> Vec<u8> {
    let mut buf = Vec::with_capacity(HEADER_SIZE + frame.payload.len());
    buf.push(frame.msg_type);
    buf.extend_from_slice(&frame.sample_rate.to_le_bytes());
    buf.push(if frame.is_final { 0x01 } else { 0x00 });
    buf.extend_from_slice(&frame.payload);
    buf
}

pub fn decode(data: &[u8]) -> Result<BinaryAudioFrame, BinaryAudioError> {
    if data.len() < HEADER_SIZE {
        return Err(BinaryAudioError::HeaderTooShort { actual: data.len() });
    }

    let msg_type = data[0];
    let sample_rate = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
    let flags = data[5];

    if flags & !0x01 != 0 {
        return Err(BinaryAudioError::InvalidFlags { value: flags });
    }

    let is_final = flags & 0x01 != 0;
    let payload = data[HEADER_SIZE..].to_vec();

    Ok(BinaryAudioFrame {
        msg_type,
        sample_rate,
        is_final,
        payload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_audio_data_frame() {
        // PCM16 samples: i16::MIN (-32768) and i16::MAX (32767)
        // LE bytes: [-32768] = [0x00, 0x80], [32767] = [0xFF, 0x7F]
        let payload = vec![0x00, 0x80, 0xFF, 0x7F];

        let frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_DATA,
            sample_rate: 24000,
            is_final: false,
            payload,
        };

        let encoded = encode(&frame);

        // Expected: 6-byte header + 4-byte payload
        assert_eq!(encoded.len(), 10);
        // msg_type
        assert_eq!(encoded[0], 0x01);
        // sample_rate 24000 = 0x5DC0 in LE: [0xC0, 0x5D, 0x00, 0x00]
        assert_eq!(&encoded[1..5], &[0xC0, 0x5D, 0x00, 0x00]);
        // flags: is_final=false → 0x00
        assert_eq!(encoded[5], 0x00);
        // payload
        assert_eq!(&encoded[6..], &[0x00, 0x80, 0xFF, 0x7F]);
    }

    #[test]
    fn test_decode_audio_data_frame() {
        // Hand-crafted binary buffer: audio_data, 24000 Hz, not final, 4 bytes payload
        let buffer: Vec<u8> = vec![
            0x01, // msg_type = audio_data
            0xC0, 0x5D, 0x00, 0x00, // sample_rate = 24000 LE
            0x00, // flags = 0 (not final)
            0x00, 0x80, 0xFF, 0x7F, // payload: i16::MIN, i16::MAX LE
        ];

        let frame = decode(&buffer).expect("should decode valid frame");

        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_DATA);
        assert_eq!(frame.sample_rate, 24000);
        assert!(!frame.is_final);
        assert_eq!(frame.payload, vec![0x00, 0x80, 0xFF, 0x7F]);
    }

    #[test]
    fn test_decode_audio_data_final_empty() {
        // Frame with is_final=true and 0-byte payload (PTT release)
        let buffer: Vec<u8> = vec![
            0x01, // msg_type = audio_data
            0xC0, 0x5D, 0x00, 0x00, // sample_rate = 24000 LE
            0x01, // flags = 1 (is_final)
                  // no payload bytes
        ];

        let frame = decode(&buffer).expect("should decode final frame with empty payload");

        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_DATA);
        assert_eq!(frame.sample_rate, 24000);
        assert!(frame.is_final);
        assert!(frame.payload.is_empty());
    }

    #[test]
    fn test_decode_invalid_header_too_short() {
        // Buffer with only 5 bytes — less than the 6-byte header
        let buffer: Vec<u8> = vec![0x01, 0xC0, 0x5D, 0x00, 0x00];

        let result = decode(&buffer);
        assert!(result.is_err());

        match result.unwrap_err() {
            BinaryAudioError::HeaderTooShort { actual } => {
                assert_eq!(actual, 5);
            }
            other => panic!("expected HeaderTooShort, got: {:?}", other),
        }
    }

    #[test]
    fn test_encode_audio_capture_frame() {
        let payload = vec![0x10, 0x20, 0x30, 0x40];

        let frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_CAPTURE,
            sample_rate: 24000,
            is_final: true,
            payload,
        };

        let encoded = encode(&frame);

        assert_eq!(encoded.len(), 10);
        // msg_type = audio_capture
        assert_eq!(encoded[0], 0x02);
        // sample_rate LE
        assert_eq!(&encoded[1..5], &[0xC0, 0x5D, 0x00, 0x00]);
        // flags: is_final=true → 0x01
        assert_eq!(encoded[5], 0x01);
        // payload
        assert_eq!(&encoded[6..], &[0x10, 0x20, 0x30, 0x40]);
    }

    #[test]
    fn test_roundtrip_encode_decode() {
        // Byte-level verification: encode [i16::MIN, i16::MAX] → decode → exact same values
        let original_samples: Vec<i16> = vec![i16::MIN, i16::MAX];
        let payload: Vec<u8> = original_samples
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();

        let frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_DATA,
            sample_rate: 24000,
            is_final: false,
            payload,
        };

        let encoded = encode(&frame);
        let decoded = decode(&encoded).expect("roundtrip decode should succeed");

        assert_eq!(decoded, frame);

        // Verify exact sample recovery
        let recovered_samples: Vec<i16> = decoded
            .payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        assert_eq!(recovered_samples, original_samples);
    }

    #[test]
    fn test_empty_buffer_returns_error() {
        let result = decode(&[]);
        assert!(result.is_err());
        match result.unwrap_err() {
            BinaryAudioError::HeaderTooShort { actual } => {
                assert_eq!(actual, 0);
            }
            other => panic!("expected HeaderTooShort, got: {:?}", other),
        }
    }

    // ========== INTEGRATION TESTS ==========

    #[test]
    fn test_binary_audio_roundtrip_byte_exact() {
        // Integration test: Verify byte-exact roundtrip for edge-case samples
        let samples: Vec<i16> = vec![i16::MIN, 0, i16::MAX];
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();

        let frame = BinaryAudioFrame {
            msg_type: MSG_TYPE_AUDIO_DATA,
            sample_rate: 24000,
            is_final: false,
            payload: bytes.clone(),
        };

        let encoded = encode(&frame);
        let decoded = decode(&encoded).expect("decode should succeed");

        // Byte-exact payload verification
        assert_eq!(decoded.payload, bytes);
        assert_eq!(decoded.msg_type, MSG_TYPE_AUDIO_DATA);
        assert_eq!(decoded.sample_rate, 24000);
        assert!(!decoded.is_final);

        // Verify exact sample recovery
        let recovered_samples: Vec<i16> = decoded
            .payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();
        assert_eq!(recovered_samples, samples);
    }

    // ========== WIRE CONTRACT FIXTURE TESTS ==========

    /// MSG_TYPE_AUDIO_CAPTURE must not equal 0x7B ('{') or 0x5B ('[').
    /// The TS receiver's isJsonBuffer() routes frames whose first byte is 0x7B or 0x5B
    /// to the JSON parser, which would silently misroute binary audio frames.
    #[test]
    fn test_msg_type_audio_capture_is_dispatch_safe() {
        // Use const block as clippy::assertions_on_constants requires for compile-time values.
        const {
            assert!(
                MSG_TYPE_AUDIO_CAPTURE != 0x7B && MSG_TYPE_AUDIO_CAPTURE != 0x5B,
                "MSG_TYPE_AUDIO_CAPTURE must not equal 0x7B or 0x5B \
             the TS receiver uses isJsonBuffer() which checks the first byte against these values \
             and would silently misroute binary frames to the JSON parser"
            )
        };
    }

    fn fixtures_dir() -> String {
        format!("{}/../../contracts/fixtures", env!("CARGO_MANIFEST_DIR"))
    }

    #[test]
    fn test_fixture_data_frame_4samples_matches_committed() {
        let path = format!("{}/data-frame-4samples.bin", fixtures_dir());
        let committed =
            std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read fixture {path}: {e}"));

        // Decode the committed bytes
        let frame =
            decode(&committed).unwrap_or_else(|e| panic!("failed to decode fixture {path}: {e}"));

        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_CAPTURE, "msgType mismatch");
        assert_eq!(frame.sample_rate, 24000, "sampleRate mismatch");
        assert!(!frame.is_final, "isFinal should be false");
        assert_eq!(frame.payload.len(), 8, "payloadLength mismatch");

        // Verify exact sample values: [i16::MIN, 0, i16::MAX, 42]
        let samples: Vec<i16> = frame
            .payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(
            samples,
            vec![i16::MIN, 0, i16::MAX, 42],
            "sample values mismatch"
        );

        // Re-encode and assert byte-for-byte equality with committed fixture
        let reencoded = encode(&frame);
        assert_eq!(
            reencoded, committed,
            "re-encoded bytes differ from committed fixture — wire format has drifted"
        );
    }

    #[test]
    fn test_fixture_data_frame_empty_matches_committed() {
        let path = format!("{}/data-frame-empty.bin", fixtures_dir());
        let committed =
            std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read fixture {path}: {e}"));

        let frame =
            decode(&committed).unwrap_or_else(|e| panic!("failed to decode fixture {path}: {e}"));

        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_CAPTURE, "msgType mismatch");
        assert_eq!(frame.sample_rate, 24000, "sampleRate mismatch");
        assert!(!frame.is_final, "isFinal should be false");
        assert!(frame.payload.is_empty(), "payload should be empty");

        let reencoded = encode(&frame);
        assert_eq!(
            reencoded, committed,
            "re-encoded bytes differ from committed fixture — wire format has drifted"
        );
    }

    #[test]
    fn test_fixture_sentinel_frame_matches_committed() {
        let path = format!("{}/sentinel-frame.bin", fixtures_dir());
        let committed =
            std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read fixture {path}: {e}"));

        let frame =
            decode(&committed).unwrap_or_else(|e| panic!("failed to decode fixture {path}: {e}"));

        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_CAPTURE, "msgType mismatch");
        assert_eq!(frame.sample_rate, 24000, "sampleRate mismatch");
        assert!(frame.is_final, "isFinal should be true");
        assert!(frame.payload.is_empty(), "sentinel payload should be empty");

        let reencoded = encode(&frame);
        assert_eq!(
            reencoded, committed,
            "re-encoded bytes differ from committed fixture — wire format has drifted"
        );
    }

    #[test]
    fn test_fixture_data_frame_single_sample_matches_committed() {
        let path = format!("{}/data-frame-single-sample.bin", fixtures_dir());
        let committed =
            std::fs::read(&path).unwrap_or_else(|e| panic!("failed to read fixture {path}: {e}"));

        let frame =
            decode(&committed).unwrap_or_else(|e| panic!("failed to decode fixture {path}: {e}"));

        assert_eq!(frame.msg_type, MSG_TYPE_AUDIO_CAPTURE, "msgType mismatch");
        assert_eq!(frame.sample_rate, 24000, "sampleRate mismatch");
        assert!(!frame.is_final, "isFinal should be false");
        assert_eq!(
            frame.payload.len(),
            2,
            "payloadLength should be 2 bytes for 1 sample"
        );

        let samples: Vec<i16> = frame
            .payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(samples, vec![12345_i16], "sample value mismatch");

        let reencoded = encode(&frame);
        assert_eq!(
            reencoded, committed,
            "re-encoded bytes differ from committed fixture — wire format has drifted"
        );
    }

    #[test]
    fn test_fixture_metadata_json_matches_committed() {
        let path = format!("{}/fallback-metadata.json", fixtures_dir());
        let committed = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read fixture {path}: {e}"));

        // Expected exact bytes from build_metadata_json() with fixed test values.
        // This is the exact compact JSON format emitted by build_metadata_json() in rio_audio_sender.rs:
        //   format!(r#"{{"type":"fallback_audio","session_id":"{}","recipient_class":"{}"}}"#, ...)
        let expected = r#"{"type":"fallback_audio","session_id":"550e8400-e29b-41d4-a716-446655440000","recipient_class":"Tanker"}"#;

        assert_eq!(
            committed.trim(),
            expected,
            "fallback-metadata.json content differs from expected wire format"
        );

        // Also verify it parses as valid JSON with correct field values
        let parsed: serde_json::Value =
            serde_json::from_str(&committed).expect("fallback-metadata.json must be valid JSON");
        assert_eq!(parsed["type"], "fallback_audio");
        assert_eq!(parsed["session_id"], "550e8400-e29b-41d4-a716-446655440000");
        assert_eq!(parsed["recipient_class"], "Tanker");
    }

    #[test]
    fn test_json_tool_request_still_works_after_binary_audio() {
        // Regression test: Ensure JSON serialization unaffected by binary audio changes
        use serde::{Deserialize, Serialize};

        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        struct MockToolRequest {
            intent: String,
            context_id: String,
            args: serde_json::Value,
        }

        let original = MockToolRequest {
            intent: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            context_id: "test-context-123".to_string(),
            args: serde_json::json!({ "frequency": "251.0" }),
        };

        // Serialize to JSON
        let json_str = serde_json::to_string(&original).expect("serialize should succeed");

        // Deserialize back
        let deserialized: MockToolRequest =
            serde_json::from_str(&json_str).expect("deserialize should succeed");

        // Assert all fields intact
        assert_eq!(deserialized, original);
        assert_eq!(deserialized.intent, "COMMS.TANKER_REQUEST_REFUEL");
        assert_eq!(deserialized.context_id, "test-context-123");
        assert_eq!(deserialized.args["frequency"], "251.0");
    }
}
