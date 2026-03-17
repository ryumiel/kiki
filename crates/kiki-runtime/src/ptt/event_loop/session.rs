use crate::audio::AudioSource;
use crate::ux_events::{PttSessionEndPayload, PttSessionState};

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;
use tokio::task::JoinHandle;

use super::PttTxSlot;

#[derive(Default)]
pub(crate) struct PttMutableState {
    pub(crate) active_session: Option<PttSession>,
    pub(crate) last_error_feedback_at: Option<Instant>,
    pub(crate) last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>>,
}

#[derive(Debug)]
pub(crate) struct PttSession {
    pub(crate) session_state: PttSessionState,
    #[allow(dead_code)]
    pub(crate) channel: PttTxSlot,
    #[allow(dead_code)]
    pub(crate) ptt_start_ms: u64,
    pub(crate) partials_task: JoinHandle<()>,
    pub(crate) backpressure_task: JoinHandle<()>,
    pub(crate) timeout_feedback_task: JoinHandle<()>,
    pub(crate) terminal_state: Arc<Mutex<PttSessionTerminalState>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PttSessionTerminalState {
    Active,
    TimedOut,
    Released { had_error: bool, timed_out: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TimeoutTransitionOutcome {
    MarkedTimedOut,
    AlreadyTerminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReleaseTransitionOutcome {
    NewlyReleased { had_error: bool, timed_out: bool },
    AlreadyReleased { had_error: bool, timed_out: bool },
}

/// Marks timeout exactly-once for the owning event-loop module.
///
/// Visibility is intentionally limited to `super` so only sibling lifecycle
/// modules and colocated tests can drive terminal transitions.
pub(super) fn try_mark_timeout(
    terminal_state: &Arc<Mutex<PttSessionTerminalState>>,
) -> TimeoutTransitionOutcome {
    let mut state = terminal_state.lock();
    match *state {
        PttSessionTerminalState::Active => {
            *state = PttSessionTerminalState::TimedOut;
            TimeoutTransitionOutcome::MarkedTimedOut
        }
        PttSessionTerminalState::TimedOut | PttSessionTerminalState::Released { .. } => {
            TimeoutTransitionOutcome::AlreadyTerminal
        }
    }
}

pub(super) fn mark_released(
    terminal_state: &Arc<Mutex<PttSessionTerminalState>>,
    had_error: bool,
) -> ReleaseTransitionOutcome {
    let mut state = terminal_state.lock();
    match *state {
        PttSessionTerminalState::Active => {
            *state = PttSessionTerminalState::Released {
                had_error,
                timed_out: false,
            };
            ReleaseTransitionOutcome::NewlyReleased {
                had_error,
                timed_out: false,
            }
        }
        PttSessionTerminalState::TimedOut => {
            *state = PttSessionTerminalState::Released {
                had_error,
                timed_out: true,
            };
            ReleaseTransitionOutcome::NewlyReleased {
                had_error,
                timed_out: true,
            }
        }
        PttSessionTerminalState::Released {
            had_error,
            timed_out,
        } => ReleaseTransitionOutcome::AlreadyReleased {
            had_error,
            timed_out,
        },
    }
}

pub(super) fn derive_end_event_payload(
    session: &PttSession,
    ptt_end_ms: u64,
    audio_capture: &Arc<dyn AudioSource>,
    total_release_ms: Option<u64>,
) -> PttSessionEndPayload {
    let timed_out = is_timed_out(&session.terminal_state);
    let mut payload = PttSessionEndPayload::new(
        &session.session_state.session_id,
        &session.session_state.channel,
        ptt_end_ms,
        timed_out,
        Some(audio_capture.dropped_drain_chunks()),
        Some(audio_capture.dropped_drain_chunks_16k()),
    );
    if let Some(ms) = total_release_ms {
        payload = payload.with_latency(ms);
    }
    payload
}

pub(super) fn is_timed_out(terminal_state: &Arc<Mutex<PttSessionTerminalState>>) -> bool {
    matches!(
        *terminal_state.lock(),
        PttSessionTerminalState::TimedOut
            | PttSessionTerminalState::Released {
                timed_out: true,
                ..
            }
    )
}

pub(super) fn abort_all_session_tasks(session: &PttSession) {
    session.partials_task.abort();
    session.backpressure_task.abort();
    session.timeout_feedback_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    #[test]
    fn timeout_transition_is_exactly_once() {
        let terminal_state = Arc::new(Mutex::new(PttSessionTerminalState::Active));
        assert!(matches!(
            try_mark_timeout(&terminal_state),
            TimeoutTransitionOutcome::MarkedTimedOut
        ));
        assert!(matches!(
            try_mark_timeout(&terminal_state),
            TimeoutTransitionOutcome::AlreadyTerminal
        ));
    }

    #[test]
    fn release_after_timeout_preserves_timed_out_flag() {
        let terminal_state = Arc::new(Mutex::new(PttSessionTerminalState::Active));
        let _ = try_mark_timeout(&terminal_state);

        let first_release = mark_released(&terminal_state, false);
        assert!(matches!(
            first_release,
            ReleaseTransitionOutcome::NewlyReleased {
                had_error: false,
                timed_out: true
            }
        ));

        let second_release = mark_released(&terminal_state, true);
        assert!(matches!(
            second_release,
            ReleaseTransitionOutcome::AlreadyReleased {
                had_error: false,
                timed_out: true
            }
        ));
    }

    #[test]
    fn release_from_active_then_late_timeout_stays_terminal() {
        let terminal_state = Arc::new(Mutex::new(PttSessionTerminalState::Active));

        let release = mark_released(&terminal_state, true);
        assert!(matches!(
            release,
            ReleaseTransitionOutcome::NewlyReleased {
                had_error: true,
                timed_out: false
            }
        ));

        let late_timeout = try_mark_timeout(&terminal_state);
        assert!(matches!(
            late_timeout,
            TimeoutTransitionOutcome::AlreadyTerminal
        ));

        assert!(matches!(
            *terminal_state.lock(),
            PttSessionTerminalState::Released {
                had_error: true,
                timed_out: false
            }
        ));
    }
}
