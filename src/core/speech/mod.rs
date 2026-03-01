//! Speech recognition backend trait and types.
//!
//! This module defines the core abstraction for speech recognition engines (e.g., Vosk).
//! It provides a trait-based interface that allows pluggable recognition backends,
//! along with all necessary types for audio input, session management, and recognition outcomes.

pub mod addressing_policy;
pub mod dispatch;
pub mod audio_buffer;
pub mod actor;
pub mod callsign;
pub mod command_parser;
pub mod agent_audio_router;
pub mod agent_audio_sender;
pub mod finalizer;
pub mod grammar;
pub mod metrics;
pub mod orchestrator;
pub mod prefix_resolver;
pub mod ptt_dispatcher;
pub mod radio_session;
pub mod recipient_resolver;
pub mod resampler;
pub mod session_state;
pub mod vad;
pub mod vosk_preflight;
pub mod structured_payload;
pub mod universal_resolver;
pub mod worker;
mod circuit_breaker;

#[cfg(test)]
pub(super) mod test_helpers;

#[cfg(test)]
pub mod integration_tests;

use std::fmt;
use async_trait::async_trait;
use uuid::Uuid;

pub use crate::core::routing::RecipientClass;
pub use metrics::AudioHealthSnapshot;
pub use orchestrator::SessionMode;
use crate::core::speech::command_parser::StructuredCommand;

/// Health status reported by a recognition backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendHealthStatus {
    /// Backend is ready to accept sessions.
    Healthy,
    /// Backend cannot accept sessions.
    Unavailable { reason: String },
}

/// Result of the recognition pipeline, indicating what action to take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecognitionResult {
    Dispatched {
        intent_id: String,
        raw_transcript: String,
        session_id: Option<String>,
    },
    DispatchedWithParameter {
        intent_id: String,
        parameter: String,
        session_id: Option<String>,
    },
    /// Result from universal-grammar recognition: recipient class was parsed
    /// from the transcript and the intent was resolved via the command parser.
    DispatchedStructured {
        intent_id: String,
        /// The resolved recipient class (from class keyword or callsign lookup).
        resolved_class: RecipientClass,
        /// The fully parsed structured command (recipient token, sender, cue,
        /// command phrase, and any slot appendices).
        command: StructuredCommand,
        session_id: Option<String>,
    },
    Fallback,
    Error(String),
}

/// Request to send audio to the Agent Service for fallback recognition.
#[derive(Debug, Clone)]
pub struct FallbackRequest {
    pub audio_samples: Vec<i16>,
    pub context: FallbackContext,
}

/// Outcome of starting a recognition session on PTT press.
#[derive(Debug)]
pub enum PttPressOutcome {
    /// Vosk session started for this recipient class.
    SessionStarted { recipient_class: RecipientClass, session_id: String },
    /// Category couldn't be mapped to a RecipientClass.
    UnmappedCategory { category: Option<String> },
    /// Session start failed.
    Error(String),
}

/// Context metadata sent alongside fallback audio to the Agent Service.
///
/// Used when local Vosk recognition fails or is unavailable.
/// Provides session tracking and recipient classification for intent routing.
#[derive(Debug, Clone)]
pub struct FallbackContext {
    /// Unique session identifier for correlating the response.
    pub session_id: String,
    /// Recipient class for intent routing on the Agent side.
    pub recipient_class: RecipientClass,
}

impl fmt::Display for FallbackContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "FallbackContext(session={}, recipient={})",
            self.session_id, self.recipient_class
        )
    }
}

/// Raw audio chunk in mono PCM16 format at 16 kHz sample rate.
///
/// This is the standard input format for speech recognition engines.
/// Timestamps allow the recognizer to track audio timing for timeout detection.
#[derive(Debug, Clone)]
pub struct AudioChunk {
    /// PCM16 samples (mono, 16-bit signed integers)
    pub samples: Vec<i16>,
    /// Elapsed milliseconds since session start (monotonic). Not wall-clock time.
    /// Used internally for partial-result polling and grammar stabilisation timing.
    pub timestamp_ms: u64,
}

/// Configuration for starting a new recognition session.
///
/// Each session is tied to a specific grammar/intent set (via `grammar_id`)
/// and has a unique identifier for tracking and cleanup.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    /// Recipient class determining which grammar/intents to use
    pub grammar_id: RecipientClass,
    /// Unique session identifier (typically UUID or request ID)
    pub session_id: String,
    pub grammar_json: String,
}

/// Opaque handle to an active recognition session.
///
/// Used to identify which session audio chunks belong to and which session to end.
/// Internally may represent a Vosk session ID, thread handle, or other backend-specific state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SessionHandle(pub u64);

impl SessionHandle {
    /// Create a new session handle from a u64 ID.
    pub fn new(id: u64) -> Self {
        SessionHandle(id)
    }

    /// Create a session handle from a UUID.
    pub fn from_uuid(uuid: Uuid) -> Self {
        // Use the first 8 bytes of the UUID as a u64
        let bytes = uuid.as_bytes();
        let id = u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        SessionHandle(id)
    }
}

/// Outcome of a speech recognition session.
///
/// Represents the final result after audio has been processed.
/// Can be a recognized intent, unknown speech, timeout, resource exhaustion, or error.
#[derive(Debug, Clone, PartialEq)]
pub enum RecognitionOutcome {
    /// Successfully recognized an intent.
    Intent {
        /// Intent identifier (e.g., "COMMS.TANKER_REQUEST_REFUEL")
        id: String,
        /// Confidence score (0.0 to 1.0)
        confidence: f32,
        /// Raw transcribed text from the recognizer
        raw_text: String,
    },
    /// Audio was processed but no intent matched.
    Unknown {
        /// Raw transcribed text (if available)
        raw_text: String,
    },
    /// Session exceeded time limit without producing output.
    Timeout,
    /// Recognizer is overloaded and cannot process more sessions.
    Overloaded,
    /// Unrecoverable error during recognition.
    Error(String),
}

impl fmt::Display for RecognitionOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecognitionOutcome::Intent {
                id,
                confidence,
                raw_text,
            } => write!(
                f,
                "Intent({}, confidence={:.2}, text=\"{}\")",
                id, confidence, raw_text
            ),
            RecognitionOutcome::Unknown { raw_text } => {
                write!(f, "Unknown(\"{}\")", raw_text)
            }
            RecognitionOutcome::Timeout => write!(f, "Timeout"),
            RecognitionOutcome::Overloaded => write!(f, "Overloaded"),
            RecognitionOutcome::Error(msg) => write!(f, "Error({})", msg),
        }
    }
}

/// Trait for pluggable speech recognition backends.
///
/// Implementations (e.g., VoskInProcess, VoskRemote) handle the actual recognition logic.
/// The trait uses simple `Result<T, String>` for error handling to keep the interface lightweight.
///
/// # Lifecycle
/// 1. Call `start_session()` to initialize a session with a specific grammar
/// 2. Call `push_audio()` one or more times to feed audio chunks
/// 3. Optionally call `swap_grammar()` once to transition to a parameter-capture grammar
/// 4. Call `end_session()` to finalize and get the recognition result
///
/// # Thread Safety
/// Implementations must be `Send + 'static` to work across async boundaries.
#[async_trait]
pub trait RecognizerBackend: Send + Sync + 'static {
    /// Start a new recognition session.
    ///
    /// # Arguments
    /// * `config` - Session configuration (grammar, session ID)
    ///
    /// # Returns
    /// * `Ok(SessionHandle)` - Opaque handle for subsequent audio pushes
    /// * `Err(String)` - Error message if session cannot be created
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, String>;

    /// Push an audio chunk to an active session.
    ///
    /// # Non-Blocking Contract
    ///
    /// Implementations **must** be non-blocking. This method is called from the
    /// speech actor's single-threaded tokio runtime — any blocking (I/O, locks,
    /// heavy computation) stalls the entire recognition pipeline including
    /// partial-result polling and PTT release handling.
    ///
    /// If the implementation needs to perform blocking work, it must offload to
    /// a dedicated thread (e.g., via `std::sync::mpsc` or a ring buffer).
    ///
    /// # Arguments
    /// * `session` - Handle from `start_session()`
    /// * `chunk` - Audio data (mono PCM16 @ 16 kHz)
    ///
    /// # Returns
    /// * `Ok(())` - Audio accepted
    /// * `Err(String)` - Error (e.g., session not found, buffer full)
    fn push_audio(&self, session: &SessionHandle, chunk: &AudioChunk) -> Result<(), String>;

    /// Swap the active grammar mid-session for two-stage parameterized recognition.
    ///
    /// Called after the intent trigger phrase is recognized (stage 1) to switch to a
    /// parameter-capture grammar (stage 2, e.g., a frequency or heading value).
    /// Audio pushed after this call is matched against the new grammar.
    ///
    /// # Arguments
    /// * `session` - Handle from `start_session()`
    /// * `grammar_json` - Vosk-format JSON grammar string for the parameter stage
    ///
    /// # Returns
    /// * `Ok(())` - Grammar swapped successfully
    /// * `Err(String)` - Error (e.g., session not found, backend does not support swap)
    async fn swap_grammar(&self, session: &SessionHandle, grammar_json: &str)
        -> Result<(), String>;

    /// Get the current partial (in-progress) recognition result for a session.
    ///
    /// Returns the best hypothesis so far without ending the session.
    /// Used by the orchestrator to detect trigger phrases mid-utterance for
    /// two-stage parameterized recognition.
    ///
    /// # Arguments
    /// * `session` - Handle from `start_session()`
    ///
    /// # Returns
    /// * `Ok(String)` - Current partial transcript (empty if nothing recognised yet)
    /// * `Err(String)` - Error (e.g., session not found)
    async fn partial_result(&self, session: &SessionHandle) -> Result<String, String>;

    /// End a session and retrieve the recognition result.
    ///
    /// # Arguments
    /// * `session` - Handle from `start_session()`
    ///
    /// # Returns
    /// * `Ok(RecognitionOutcome)` - Final recognition result
    /// * `Err(String)` - Error (e.g., session not found)
    async fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String>;

    /// Probe backend readiness.
    ///
    /// Returns [`BackendHealthStatus::Healthy`] if the backend can accept
    /// sessions, or [`BackendHealthStatus::Unavailable`] with a reason if not.
    ///
    /// The default implementation returns `Healthy`, so mock backends inherit
    /// it with no changes.
    async fn health_check(&self) -> BackendHealthStatus {
        BackendHealthStatus::Healthy
    }
}

/// Resolve the Vosk model directory path.
///
/// Returns the resolved path as a `String`. If the configured path is absolute
/// or already exists relative to the CWD it is used directly; otherwise it is
/// joined with `workspace_path`.
pub fn resolve_model_path(workspace_path: &std::path::Path) -> String {
    let model_rel = crate::config_registry::resolve_vosk_model_path();
    if std::path::Path::new(&model_rel).is_absolute() || std::path::Path::new(&model_rel).exists() {
        model_rel
    } else {
        workspace_path.join(&model_rel).to_string_lossy().to_string()
    }
}

/// Create the default speech recognition backend.
///
/// With the `vosk-recognition` feature enabled, creates a `VoskInProcess` backend
/// using the resolved model path. Without the feature, creates the same `VoskInProcess`
/// which has a built-in stub worker that returns `RecognitionOutcome::Unknown`.
pub fn create_default_backend(workspace_path: &std::path::Path) -> Box<dyn RecognizerBackend> {
    let model_path = resolve_model_path(workspace_path);
    Box::new(worker::VoskInProcess::new(model_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_recipient_class_display() {
        assert_eq!(RecipientClass::ATC.to_string(), "ATC");
        assert_eq!(RecipientClass::Carrier.to_string(), "Carrier");
        assert_eq!(RecipientClass::AWACS.to_string(), "AWACS");
        assert_eq!(RecipientClass::Tanker.to_string(), "Tanker");
        assert_eq!(RecipientClass::Flight.to_string(), "Flight");
        assert_eq!(RecipientClass::GroundCrew.to_string(), "GroundCrew");
        assert_eq!(RecipientClass::Jester.to_string(), "Jester");
        assert_eq!(RecipientClass::JTAC.to_string(), "JTAC");
    }

    #[test]
    fn test_session_handle_new() {
        let handle = SessionHandle::new(42);
        assert_eq!(handle.0, 42);
    }

    #[test]
    fn test_session_handle_from_uuid() {
        let uuid = Uuid::new_v4();
        let handle = SessionHandle::from_uuid(uuid);
        // Just verify it doesn't panic and produces a valid handle
        assert_eq!(handle, SessionHandle(handle.0));
    }

    #[test]
    fn test_recognition_outcome_display() {
        let intent = RecognitionOutcome::Intent {
            id: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
            confidence: 0.95,
            raw_text: "request refuel".to_string(),
        };
        assert!(intent.to_string().contains("COMMS.TANKER_REQUEST_REFUEL"));
        assert!(intent.to_string().contains("0.95"));

        let unknown = RecognitionOutcome::Unknown {
            raw_text: "unclear".to_string(),
        };
        assert!(unknown.to_string().contains("Unknown"));

        let timeout = RecognitionOutcome::Timeout;
        assert_eq!(timeout.to_string(), "Timeout");

        let overloaded = RecognitionOutcome::Overloaded;
        assert_eq!(overloaded.to_string(), "Overloaded");

        let error = RecognitionOutcome::Error("test error".to_string());
        assert!(error.to_string().contains("Error"));
    }

    #[test]
    fn test_audio_chunk_creation() {
        let chunk = AudioChunk {
            samples: vec![0, 100, -100, 32767],
            timestamp_ms: 1000,
        };
        assert_eq!(chunk.samples.len(), 4);
        assert_eq!(chunk.timestamp_ms, 1000);
    }

    #[test]
    fn test_session_config_creation() {
        let config = SessionConfig {
            grammar_id: RecipientClass::ATC,
            session_id: "test-session-123".to_string(),
            grammar_json: "[\"request takeoff\",\"[unk]\"]".to_string(),
        };
        assert_eq!(config.grammar_id, RecipientClass::ATC);
        assert_eq!(config.session_id, "test-session-123");
        assert!(config.grammar_json.contains("request takeoff"));
    }

    #[test]
    fn test_recipient_class_all_eight_variants() {
        let all = [
            RecipientClass::ATC,
            RecipientClass::Carrier,
            RecipientClass::AWACS,
            RecipientClass::Tanker,
            RecipientClass::Flight,
            RecipientClass::GroundCrew,
            RecipientClass::Jester,
            RecipientClass::JTAC,
        ];
        assert_eq!(all.len(), 8, "exactly 8 recipient classes must exist");
        let unique: std::collections::HashSet<RecipientClass> = all.iter().copied().collect();
        assert_eq!(unique.len(), 8);
    }

    #[test]
    fn test_recipient_class_hash_usable_in_hashmap() {
        let mut map = std::collections::HashMap::new();
        map.insert(RecipientClass::ATC, "atc_grammar");
        map.insert(RecipientClass::Carrier, "carrier_grammar");
        assert_eq!(map.get(&RecipientClass::ATC), Some(&"atc_grammar"));
        assert_eq!(map.get(&RecipientClass::Carrier), Some(&"carrier_grammar"));
        assert_eq!(map.get(&RecipientClass::JTAC), None);
    }

    #[test]
    fn test_recognition_outcome_all_five_variants_constructable() {
        let intent = RecognitionOutcome::Intent {
            id: "TEST.INTENT".to_string(),
            confidence: 0.85,
            raw_text: "test phrase".to_string(),
        };
        let unknown = RecognitionOutcome::Unknown {
            raw_text: "garbled".to_string(),
        };
        let timeout = RecognitionOutcome::Timeout;
        let overloaded = RecognitionOutcome::Overloaded;
        let error = RecognitionOutcome::Error("something broke".to_string());

        assert_ne!(intent, unknown);
        assert_ne!(timeout, overloaded);
        assert_ne!(
            RecognitionOutcome::Error("a".to_string()),
            RecognitionOutcome::Error("b".to_string())
        );
        assert!(!format!("{:?}", error).is_empty());
    }

    #[test]
    fn test_recognition_outcome_intent_display_includes_all_fields() {
        let intent = RecognitionOutcome::Intent {
            id: "COMMS.ATC_INBOUND".to_string(),
            confidence: 0.77,
            raw_text: "inbound for landing".to_string(),
        };
        let display = intent.to_string();
        assert!(display.contains("COMMS.ATC_INBOUND"));
        assert!(display.contains("0.77"));
        assert!(display.contains("inbound for landing"));
    }

    #[test]
    fn test_session_handle_partial_eq() {
        let a = SessionHandle::new(42);
        let b = SessionHandle::new(42);
        let c = SessionHandle::new(99);
        assert_eq!(a, b, "same id should be equal");
        assert_ne!(a, c, "different id should not be equal");
    }

    #[test]
    fn test_session_handle_from_uuid_deterministic() {
        let uuid = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
        let h1 = SessionHandle::from_uuid(uuid);
        let h2 = SessionHandle::from_uuid(uuid);
        assert_eq!(h1, h2, "same UUID should produce same handle");
    }

    #[test]
    fn test_from_category_canonical() {
        assert_eq!(RecipientClass::from_category("ATC"), Some(RecipientClass::ATC));
        assert_eq!(RecipientClass::from_category("Carrier"), Some(RecipientClass::Carrier));
        assert_eq!(RecipientClass::from_category("AWACS"), Some(RecipientClass::AWACS));
        assert_eq!(RecipientClass::from_category("Tanker"), Some(RecipientClass::Tanker));
        assert_eq!(RecipientClass::from_category("Flight"), Some(RecipientClass::Flight));
        assert_eq!(RecipientClass::from_category("GroundCrew"), Some(RecipientClass::GroundCrew));
        assert_eq!(RecipientClass::from_category("Jester"), Some(RecipientClass::Jester));
        assert_eq!(RecipientClass::from_category("JTAC"), Some(RecipientClass::JTAC));
    }

    #[test]
    fn test_from_category_aliases() {
        assert_eq!(RecipientClass::from_category("Wingman"), Some(RecipientClass::Flight));
        assert_eq!(RecipientClass::from_category("Ground"), Some(RecipientClass::GroundCrew));
        assert_eq!(RecipientClass::from_category("Crew"), Some(RecipientClass::GroundCrew));
        assert_eq!(RecipientClass::from_category("Jtac"), Some(RecipientClass::JTAC));
    }

    #[test]
    fn test_from_category_unknown_returns_none() {
        assert_eq!(RecipientClass::from_category("Unknown"), None);
        assert_eq!(RecipientClass::from_category(""), None);
    }

    #[test]
    fn test_from_category_case_insensitive() {
        assert_eq!(RecipientClass::from_category("atc"), Some(RecipientClass::ATC));
        assert_eq!(RecipientClass::from_category("ATC"), Some(RecipientClass::ATC));
        assert_eq!(RecipientClass::from_category("Atc"), Some(RecipientClass::ATC));
        assert_eq!(RecipientClass::from_category("FLIGHT"), Some(RecipientClass::Flight));
        assert_eq!(RecipientClass::from_category("flight"), Some(RecipientClass::Flight));
        assert_eq!(RecipientClass::from_category("jtac"), Some(RecipientClass::JTAC));
        assert_eq!(RecipientClass::from_category("Jtac"), Some(RecipientClass::JTAC));
        assert_eq!(RecipientClass::from_category("JTAC"), Some(RecipientClass::JTAC));
    }

    #[test]
    fn test_session_handle_copy_semantics() {
        let original = SessionHandle::new(7);
        let copied = original;
        assert_eq!(original, copied);
        assert_eq!(original.0, 7);
    }

    #[test]
    fn test_audio_chunk_empty_samples() {
        let chunk = AudioChunk {
            samples: vec![],
            timestamp_ms: 0,
        };
        assert!(chunk.samples.is_empty());
        assert_eq!(chunk.timestamp_ms, 0);
    }

    #[test]
    fn test_audio_chunk_max_amplitude_samples() {
        let chunk = AudioChunk {
            samples: vec![i16::MIN, i16::MAX],
            timestamp_ms: u64::MAX,
        };
        assert_eq!(chunk.samples[0], i16::MIN);
        assert_eq!(chunk.samples[1], i16::MAX);
        assert_eq!(chunk.timestamp_ms, u64::MAX);
    }

    #[test]
    fn test_session_config_all_fields() {
        let config = SessionConfig {
            grammar_id: RecipientClass::Carrier,
            session_id: "uuid-session-456".to_string(),
            grammar_json: "[\"request landing\",\"[unk]\"]".to_string(),
        };
        assert_eq!(config.grammar_id, RecipientClass::Carrier);
        assert_eq!(config.session_id, "uuid-session-456");
        assert!(config.grammar_json.contains("[unk]"));
        let cloned = config.clone();
        assert_eq!(cloned.grammar_id, config.grammar_id);
    }

    #[test]
    #[ignore = "Requires vosk-model-small-en-us-0.15 downloaded to VOSK_MODEL_PATH env var"]
    #[cfg(feature = "vosk-recognition")]
    fn vosk_smoke() {
        use std::env;
        use log::info;
        use vosk::{Model, Recognizer};

        let model_path = match env::var("VOSK_MODEL_PATH") {
            Ok(path) => path,
            Err(_) => {
                info!(
                    "Skipping vosk_smoke: set VOSK_MODEL_PATH to vosk-model-small-en-us-0.15"
                );
                return;
            }
        };

        let model = Model::new(&model_path).expect("failed to load Vosk model");
        let grammar = ["request landing", "request takeoff", "[unk]"];
        let mut recognizer = Recognizer::new_with_grammar(&model, 16_000.0, &grammar)
            .expect("failed to create recognizer");

        let silence = vec![0i16; 16_000];
        let _ = recognizer.accept_waveform(&silence);
        let result = recognizer.final_result();
        let text = result
            .single()
            .expect("missing single recognition result")
            .text
            .to_string();

        // Silence input produces empty or "[unk]" — both are valid Vosk responses
        let normalized = text.trim();
        assert!(
            normalized.is_empty() || normalized == "[unk]",
            "expected empty or [unk] for silence input, got: {:?}",
            text
        );
    }
}
