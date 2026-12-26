use crate::audio::AudioSource;
use crate::ux_events::{PttSessionEndPayload, PttSessionState};
use crate::SessionOwner;

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Instant;
use tokio::task::JoinHandle;

use super::PttTxSlot;

#[derive(Default)]
pub(crate) struct PttMutableState {
    pub(crate) active_session: Option<PttSession>,
    // Local TX4 captures audio even though System has no speech grammar.
    pub(super) capture_only: Option<PttClaim>,
    pub(crate) last_error_feedback_at: Option<Instant>,
    pub(crate) last_backpressure_feedback_at: Arc<Mutex<Option<Instant>>>,
    pub(super) retiring_tasks: Option<Vec<JoinHandle<()>>>,
    pub(super) headless_press_admitted: bool,
    pub(super) local_capture: Option<(Option<tokio::sync::oneshot::Sender<()>>, JoinHandle<()>)>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) partial_epoch: Option<(Arc<crate::audio::capture::direct_input::Epochs>, u64)>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) tagged_radio: Option<super::context::PttPressContext>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) tagged_release: Option<(kiki_speech::RecognitionResult, bool)>,
    #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) before_partial: Option<super::tasks::PartialBarrier>,
    #[cfg(test)]
    pub(super) allow_timeout_watcher: Option<tokio::sync::watch::Receiver<bool>>,
}

impl PttMutableState {
    pub(super) fn claimed_channel(&self) -> Option<PttTxSlot> {
        self.active_session
            .as_ref()
            .map(|session| &session.claim)
            .or(self.capture_only.as_ref())
            .map(|claim| claim.channel)
    }

    pub(super) fn retire_session(&mut self, session: PttSession) {
        abort_all_session_tasks(&session);
        if let Some(tasks) = &mut self.retiring_tasks {
            tasks.retain(|task| !task.is_finished());
            tasks.extend([
                session.partials_task,
                session.backpressure_task,
                session.timeout_feedback_task,
            ]);
        }
    }

    pub(super) async fn join_retiring_tasks(mut self) -> bool {
        self.stop_local_capture().await;
        if let Some(session) = self.active_session.take() {
            self.retire_session(session);
        }
        let mut complete = true;
        for task in self.retiring_tasks.into_iter().flatten() {
            if let Err(error) = task.await {
                complete &= error.is_cancelled();
            }
        }
        complete
    }

    pub(super) async fn stop_local_capture(&mut self) {
        self.signal_local_capture_stop();
        if let Some((_, task)) = &mut self.local_capture {
            let _ = task.await;
            self.local_capture = None;
        }
    }

    pub(super) fn signal_local_capture_stop(&mut self) {
        if let Some((stop, _)) = &mut self.local_capture {
            if let Some(stop) = stop.take() {
                let _ = stop.send(());
            }
        }
    }
}

/// Held across asynchronous startup, then by the session until retirement.
/// Dropping a pending press or cancelling the loop also relinquishes the slot.
#[derive(Debug)]
pub(super) struct PttClaim {
    owner: Arc<Mutex<SessionOwner>>,
    pub(super) channel: PttTxSlot,
}

impl PttClaim {
    pub(super) fn acquire(
        owner: &Arc<Mutex<SessionOwner>>,
        channel: PttTxSlot,
    ) -> Result<Self, SessionOwner> {
        let mut current = owner.lock();
        if *current != SessionOwner::Idle {
            return Err(current.clone());
        }
        *current = SessionOwner::Ptt(channel);
        Ok(Self {
            owner: owner.clone(),
            channel,
        })
    }
}

impl Drop for PttClaim {
    fn drop(&mut self) {
        let mut current = self.owner.lock();
        if *current == SessionOwner::Ptt(self.channel) {
            *current = SessionOwner::Idle;
        }
    }
}

#[derive(Debug)]
pub(crate) struct PttSession {
    pub(super) press_binding: Option<kiki_core::mission_context::Binding>,
    pub(crate) session_state: PttSessionState,
    pub(super) claim: PttClaim,
    #[allow(dead_code)]
    pub(crate) ptt_start_ms: u64,
    pub(crate) partials_task: JoinHandle<()>,
    pub(super) partials_open: Option<Arc<Mutex<bool>>>,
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
    if let Some(open) = &session.partials_open {
        *open.lock() = false;
    }
    session.partials_task.abort();
    session.backpressure_task.abort();
    session.timeout_feedback_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    #[tokio::test]
    async fn application_held_ptt_session_tasks_are_joined() {
        let exited = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        struct Exit(Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for Exit {
            fn drop(&mut self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let spawn = || {
            let guard = Exit(exited.clone());
            tokio::spawn(async move {
                let _guard = guard;
                std::future::pending::<()>().await;
            })
        };
        let owner = Arc::new(Mutex::new(SessionOwner::Idle));
        let state = PttMutableState {
            active_session: Some(PttSession {
                press_binding: None,
                session_state: PttSessionState::new("held", "TX1"),
                claim: PttClaim::acquire(&owner, PttTxSlot::TX1).unwrap(),
                ptt_start_ms: 0,
                partials_task: spawn(),
                partials_open: None,
                backpressure_task: spawn(),
                timeout_feedback_task: spawn(),
                terminal_state: Arc::new(Mutex::new(PttSessionTerminalState::Active)),
            }),
            retiring_tasks: Some(Vec::new()),
            ..Default::default()
        };
        assert!(state.join_retiring_tasks().await);
        assert_eq!(*owner.lock(), SessionOwner::Idle);
        assert_eq!(exited.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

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
