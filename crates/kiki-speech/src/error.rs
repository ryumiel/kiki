use std::path::PathBuf;

/// Structured error type for `kiki-speech` operations.
///
/// Covers recognition backend errors, session lifecycle failures,
/// circuit breaker tripping, and grammar I/O. Downstream crates can
/// match on variants to distinguish error categories without parsing strings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SpeechError {
    #[error("model load failed: {0}")]
    ModelLoadFailed(String),

    #[error("recognizer creation failed: {0}")]
    RecognizerCreateFailed(String),

    #[error("session not found: {id}")]
    SessionNotFound { id: u64 },

    #[error("session init failed: {0}")]
    SessionInitFailed(String),

    #[error("invalid grammar: {0}")]
    InvalidGrammar(String),

    #[error("worker offline")]
    WorkerOffline,

    #[error("overloaded")]
    Overloaded,

    #[error("circuit breaker open ({used}/{max} restarts used)")]
    CircuitBreakerOpen { used: u32, max: u32 },

    #[error("channel closed")]
    ChannelClosed,

    #[error("actor offline")]
    ActorOffline,

    #[error("no parameter grammar for intent {intent_id}")]
    NoParameterGrammar { intent_id: String },

    #[error("failed to read {path}: {source}")]
    GrammarIo {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse {path}: {source}")]
    GrammarParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}
