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

use serde::{Deserialize, Serialize};

use super::session_state::{ActiveSession, RecognitionStage};

#[cfg(test)]
mod tests {
    use super::AudioHealthSnapshot;
    use super::{SessionMetrics, SessionOutcome, LATENCY_BUDGET_MS, LATENCY_CRITICAL_MS};
    use std::time::Duration;

    #[test]
    fn audio_health_snapshot_default_is_inactive() {
        let s = AudioHealthSnapshot::default();
        assert!(!s.capture_active);
        assert!(s.device_name.is_none());
        assert_eq!(s.rms_level, 0.0);
        assert!(!s.ptt_active);
        assert_eq!(s.dropped_spsc_samples, 0);
        assert_eq!(s.dropped_drain_chunks, 0);
        assert_eq!(s.dropped_drain_chunks_16k, 0);
        assert!(!s.error_flag);
        assert!(s.last_error.is_none());
    }

    #[test]
    fn session_metrics_log_with_finalization_duration() {
        let m = SessionMetrics {
            session_id: "test-fin-1".to_string(),
            duration: Duration::from_millis(1500),
            outcome: SessionOutcome::Dispatched,
            total_chunks: 24,
            silent_chunks_skipped: 2,
            dropped_chunks: 0,
            dropped_capture_chunks: 0,
            dropped_16k_capture_chunks: 0,
            partial_poll_count: 5,
            grammar_swap_attempted: false,
            grammar_swap_succeeded: false,
            timed_out: false,
            finalization_duration: Some(Duration::from_millis(42)),
        };
        m.log(); // should not panic; log line includes "finalize=42ms"
    }

    #[test]
    fn session_metrics_log_without_finalization_duration() {
        let m = SessionMetrics {
            session_id: "test-fin-2".to_string(),
            duration: Duration::from_millis(1000),
            outcome: SessionOutcome::AllSilence,
            total_chunks: 10,
            silent_chunks_skipped: 10,
            dropped_chunks: 0,
            dropped_capture_chunks: 0,
            dropped_16k_capture_chunks: 0,
            partial_poll_count: 0,
            grammar_swap_attempted: false,
            grammar_swap_succeeded: false,
            timed_out: false,
            finalization_duration: None,
        };
        m.log(); // should not panic; no "finalize=" in log line
    }

    #[test]
    fn latency_budget_constants_are_ordered() {
        assert!(
            LATENCY_BUDGET_MS < LATENCY_CRITICAL_MS,
            "budget ({LATENCY_BUDGET_MS}ms) must be less than critical ({LATENCY_CRITICAL_MS}ms)"
        );
    }
}

/// Point-in-time snapshot of audio capture health for UI / debug surfaces.
///
/// Returned by [`AudioCapture::health_snapshot()`] and serialised into
/// `UnifiedStateResponse.audio` so the frontend can display capture status
/// without polling separate endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AudioHealthSnapshot {
    /// Whether the CPAL capture stream is currently open.
    pub capture_active: bool,
    /// Name of the currently selected input device, if any.
    pub device_name: Option<String>,
    /// Current RMS audio level (0.0–1.0 float stored as bit-cast u32).
    pub rms_level: f32,
    /// Whether PTT is pressed.
    pub ptt_active: bool,
    /// Per-sample overflow at the CPAL → SPSC ring boundary (diagnostic only).
    pub dropped_spsc_samples: u64,
    /// Chunks lost at the drain thread → speech actor mpsc boundary (24 kHz).
    pub dropped_drain_chunks: u64,
    /// Chunks lost at the drain thread → speech actor mpsc boundary (16 kHz).
    pub dropped_drain_chunks_16k: u64,
    /// Whether a capture error has been recorded.
    pub error_flag: bool,
    /// Last error message, if any.
    pub last_error: Option<String>,
}

/// Latency budget — `release_to_completion_ms` at or below this is normal.
/// The `latencyBudgetExceeded` payload field fires at > this value.
pub const LATENCY_BUDGET_MS: u64 = 200;
/// Critical threshold — exceeding this triggers an error-level log.
pub const LATENCY_CRITICAL_MS: u64 = 500;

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
    /// Time spent in SessionFinalizer (end_session + intent resolution).
    /// Measured from after metrics capture to after finalization completes.
    pub finalization_duration: Option<Duration>,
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
    pub(super) fn finalize(
        self,
        outcome: SessionOutcome,
        timed_out: bool,
        finalization_duration: Option<Duration>,
    ) -> SessionMetrics {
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
            finalization_duration,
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
        let finalize_str = self
            .finalization_duration
            .map(|d| format!(" finalize={}ms", d.as_millis()))
            .unwrap_or_default();
        log::info!(
            "[speech::metrics] session={} duration={}ms{} outcome={:?} chunks={} silent={} dropped={} capture_drops={} capture_drops_16k={} polls={}",
            self.session_id,
            self.duration.as_millis(),
            finalize_str,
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
