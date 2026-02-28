//! Agent audio routing logic extracted from the recognition orchestrator.
//!
//! Encapsulates the agent-fallback guard (`enabled`) and the channel send
//! into a single struct so the orchestrator does not need to manage both
//! the flag and the sender directly.

use log::warn;
use tokio::sync::mpsc;

use crate::core::speech::{FallbackContext, FallbackRequest};

/// Routes failed-recognition audio to the Agent Service fallback channel.
///
/// Owns the `mpsc::Sender<FallbackRequest>` and an `enabled` guard.  When
/// disabled, [`send_if_enabled`](Self::send_if_enabled) is a silent no-op,
/// which keeps conditional checks out of the orchestrator.
pub(super) struct AgentAudioRouter {
    tx: mpsc::Sender<FallbackRequest>,
    enabled: bool,
}

impl AgentAudioRouter {
    pub fn new(tx: mpsc::Sender<FallbackRequest>) -> Self {
        Self { tx, enabled: true }
    }

    /// Control whether the agent service is used as a fallback when local
    /// recognition fails.  Defaults to `true`.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    #[allow(dead_code)]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Send audio to the fallback channel **if** the router is enabled.
    /// No-op when disabled.
    pub fn send_if_enabled(&self, audio_samples: Vec<i16>, context: FallbackContext) {
        if !self.enabled {
            return;
        }
        let request = FallbackRequest {
            audio_samples,
            context,
        };
        if let Err(err) = self.tx.try_send(request) {
            warn!("[speech::orchestrator] agent audio enqueue failed: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::routing::RecipientClass;

    fn make_context() -> FallbackContext {
        FallbackContext {
            session_id: "test-session".to_string(),
            recipient_class: RecipientClass::ATC,
        }
    }

    #[test]
    fn default_enabled() {
        let (tx, _rx) = mpsc::channel(8);
        let router = AgentAudioRouter::new(tx);
        assert!(router.is_enabled());
    }

    #[test]
    fn send_when_enabled_delivers() {
        let (tx, mut rx) = mpsc::channel(8);
        let router = AgentAudioRouter::new(tx);
        router.send_if_enabled(vec![1, 2, 3], make_context());

        let req = rx.try_recv().expect("should receive request");
        assert_eq!(req.audio_samples, vec![1, 2, 3]);
        assert_eq!(req.context.recipient_class, RecipientClass::ATC);
    }

    #[test]
    fn send_when_disabled_is_noop() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut router = AgentAudioRouter::new(tx);
        router.set_enabled(false);
        router.send_if_enabled(vec![1, 2, 3], make_context());

        assert!(
            rx.try_recv().is_err(),
            "disabled router should not deliver"
        );
    }

    #[test]
    fn set_enabled_toggles() {
        let (tx, _rx) = mpsc::channel(8);
        let mut router = AgentAudioRouter::new(tx);
        assert!(router.is_enabled());

        router.set_enabled(false);
        assert!(!router.is_enabled());

        router.set_enabled(true);
        assert!(router.is_enabled());
    }
}
