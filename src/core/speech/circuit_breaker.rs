// NOTE: Currently speech-specific. If another subsystem needs circuit-breaker
// semantics (e.g., DCS-BIOS reconnection), consider promoting to
// `src/core/circuit_breaker.rs`. YAGNI for now — only the speech worker uses it.

/// Circuit breaker state for worker restart limiting.
///
/// Tracks the number of restart attempts against a configured maximum.
/// Once the maximum is reached, the circuit breaker is permanently open
/// for the lifetime of the owning instance (no half-open state, no cooldown).
///
/// **Limitation:** The circuit breaker only detects worker death via channel
/// closure. It does not detect worker deadlocks or hangs — a separate
/// watchdog/timeout mechanism is needed for those failure modes.
pub(crate) struct RestartState {
    restart_count: u32,
    max_restarts: u32,
}

impl RestartState {
    pub(crate) fn new(max_restarts: u32) -> Self {
        Self {
            restart_count: 0,
            max_restarts,
        }
    }

    /// Returns `true` if additional restarts are permitted.
    pub(crate) fn can_restart(&self) -> bool {
        self.restart_count < self.max_restarts
    }

    /// Record that a restart was performed. Caller must check `can_restart()`
    /// first — this method does not enforce the limit.
    pub(crate) fn record_restart(&mut self) {
        debug_assert!(
            self.can_restart(),
            "record_restart called with circuit breaker open \
             (count={}, max={})",
            self.restart_count,
            self.max_restarts,
        );
        self.restart_count += 1;
    }

    /// Current restart count (for error messages and diagnostics).
    pub(crate) fn restart_count(&self) -> u32 {
        self.restart_count
    }

    /// Maximum restarts configured (for error messages and diagnostics).
    pub(crate) fn max_restarts(&self) -> u32 {
        self.max_restarts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_state_allows_restarts() {
        let state = RestartState::new(3);
        assert!(state.can_restart());
        assert_eq!(state.restart_count(), 0);
        assert_eq!(state.max_restarts(), 3);
    }

    #[test]
    fn record_restart_increments_count() {
        let mut state = RestartState::new(3);
        state.record_restart();
        assert_eq!(state.restart_count(), 1);
        assert!(state.can_restart());
    }

    #[test]
    fn circuit_breaker_opens_at_max() {
        let mut state = RestartState::new(2);
        state.record_restart();
        assert!(state.can_restart());
        state.record_restart();
        assert!(!state.can_restart());
    }

    #[test]
    fn zero_max_means_never_restartable() {
        let state = RestartState::new(0);
        assert!(!state.can_restart());
    }

    #[test]
    fn single_restart_allowed() {
        let mut state = RestartState::new(1);
        assert!(state.can_restart());
        state.record_restart();
        assert!(!state.can_restart());
    }
}
