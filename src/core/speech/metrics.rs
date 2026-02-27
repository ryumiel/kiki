//! Session metrics for recognition pipeline observability.
//!
//! [`SessionMetrics`] is populated at the end of each recognition session
//! and logged at `info!` level. Future work: emit as a Tauri event for UI display.

use std::time::Duration;

/// Metrics collected during a single recognition session.
///
/// Populated by the orchestrator at the end of `on_ptt_release_async()` and
/// logged at `info!` level via `[speech::metrics]` prefix. All fields reflect
/// the session's complete lifetime.
#[derive(Debug, Clone)]
pub struct SessionMetrics {
    /// Unique session identifier (matches `SessionConfig.session_id`).
    pub session_id: String,
    /// Elapsed time from session start to PTT release.
    pub duration: Duration,
    /// Final outcome classification.
    pub outcome: SessionOutcome,
    /// Total 16 kHz chunks received (voiced + silent).
    pub total_chunks: u32,
    /// Number of 16 kHz chunks skipped by the VAD pre-filter (RMS below threshold).
    pub silent_chunks_skipped: u32,
    /// Number of chunks where `push_audio` returned an error.
    pub dropped_chunks: u32,
    /// Number of times `partial_result` was polled during this session.
    pub partial_poll_count: u32,
    /// Whether a grammar swap was attempted during the session.
    pub grammar_swap_attempted: bool,
    /// Whether a grammar swap succeeded (stage reached `Parameter`).
    pub grammar_swap_succeeded: bool,
    /// Whether the session ended due to actor-level timeout (not PTT release).
    pub timed_out: bool,
}

/// High-level classification of how a recognition session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOutcome {
    /// Intent matched and dispatched (single-stage, per-class grammar).
    Dispatched,
    /// Intent matched and dispatched with a captured parameter (two-stage grammar).
    DispatchedWithParameter,
    /// Intent matched via universal/structured grammar with resolved recipient.
    DispatchedStructured,
    /// No intent matched; session routed to fallback (Agent Service or silent).
    Fallback,
    /// Recognition backend returned an error.
    Error,
    /// Session auto-finalized by actor timeout (20 s limit).
    Timeout,
    /// Every audio chunk was below the VAD silence threshold.
    AllSilence,
}
