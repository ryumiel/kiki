//! Session metrics for recognition pipeline observability.
//!
//! [`SessionMetrics`] is populated at the end of each recognition session
//! and logged at `info!` level. Future work: emit as a Tauri event for UI display.
//!
//! # Drop Counter Coverage
//!
//! Two independent drop counters track audio loss at different pipeline layers:
//!
//! - `dropped_capture_chunks` — 24 kHz chunks lost at the drain thread `try_send`
//!   boundary (drain thread → speech actor mpsc channel backpressure).  Sourced
//!   from `AudioCapture::dropped_drain_chunks()` via the PTT event loop.
//! - `dropped_chunks` — chunks where `push_audio()` returned an error from the Vosk backend.
//!
//! A third counter, `AudioCapture::dropped_spsc_samples()`, tracks per-sample
//! overflow at the CPAL callback → lock-free SPSC ring boundary.  This is
//! diagnostic only and not included in `SessionMetrics`.  A single buffer
//! underrun at 48 kHz stereo can show as hundreds of increments because it
//! counts individual samples, not callbacks.

use std::time::Duration;

use super::session_state::{ActiveSession, RecognitionStage};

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
    /// Number of 24 kHz chunks lost at the drain thread `try_send` boundary
    /// (drain thread → speech actor mpsc channel backpressure).
    pub dropped_capture_chunks: u32,
    /// Number of 16 kHz chunks lost at the drain thread 16 kHz `try_send` boundary
    /// (direct device→16kHz path for Vosk).
    pub dropped_16k_capture_chunks: u32,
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

/// Intermediate metrics snapshot captured from an [`ActiveSession`] before it
/// is destructured.  Call [`PendingMetrics::finalize`] once the
/// [`SessionOutcome`] is known to produce the final [`SessionMetrics`].
pub(super) struct PendingMetrics {
    session_id: String,
    duration_start: std::time::Instant,
    total_chunks: u32,
    silent_chunks_skipped: u32,
    dropped_chunks: u32,
    dropped_capture_chunks: u32,
    dropped_16k_capture_chunks: u32,
    partial_poll_count: u32,
    grammar_swap_attempted: bool,
    grammar_swap_succeeded: bool,
}

impl PendingMetrics {
    /// Combine the captured session fields with the final outcome to produce
    /// a complete [`SessionMetrics`].
    pub(super) fn finalize(self, outcome: SessionOutcome, timed_out: bool) -> SessionMetrics {
        SessionMetrics {
            session_id: self.session_id,
            duration: self.duration_start.elapsed(),
            outcome,
            total_chunks: self.total_chunks,
            silent_chunks_skipped: self.silent_chunks_skipped,
            dropped_chunks: self.dropped_chunks,
            dropped_capture_chunks: self.dropped_capture_chunks,
            dropped_16k_capture_chunks: self.dropped_16k_capture_chunks,
            partial_poll_count: self.partial_poll_count,
            grammar_swap_attempted: self.grammar_swap_attempted,
            grammar_swap_succeeded: self.grammar_swap_succeeded,
            timed_out,
        }
    }
}

impl SessionMetrics {
    /// Capture all session-derived metrics fields into a [`PendingMetrics`]
    /// snapshot.  Call this *before* destructuring the session so the borrow
    /// is still valid.
    pub(super) fn capture(session: &ActiveSession) -> PendingMetrics {
        PendingMetrics {
            session_id: session.context.session_id.clone(),
            duration_start: session.started_at,
            total_chunks: session.total_chunks,
            silent_chunks_skipped: session.total_silent_chunks,
            dropped_chunks: session.dropped_chunks,
            dropped_capture_chunks: session.dropped_capture_chunks,
            dropped_16k_capture_chunks: session.dropped_16k_capture_chunks,
            partial_poll_count: session.partial_poll_count,
            grammar_swap_attempted: session.swap_attempted,
            grammar_swap_succeeded: matches!(session.stage, RecognitionStage::Parameter { .. }),
        }
    }

    /// Log this metrics snapshot at `info!` level.
    pub(super) fn log(&self) {
        log::info!(
            "[speech::metrics] session={} duration={}ms outcome={:?} chunks={} silent={} dropped={} capture_drops={} capture_drops_16k={} polls={}",
            self.session_id,
            self.duration.as_millis(),
            self.outcome,
            self.total_chunks,
            self.silent_chunks_skipped,
            self.dropped_chunks,
            self.dropped_capture_chunks,
            self.dropped_16k_capture_chunks,
            self.partial_poll_count,
        );
    }
}
