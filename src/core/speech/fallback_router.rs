//! Fallback routing logic extracted from the recognition orchestrator.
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
pub(super) struct FallbackRouter {
    tx: mpsc::Sender<FallbackRequest>,
    enabled: bool,
}

impl FallbackRouter {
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
            warn!("[speech::orchestrator] fallback enqueue failed: {err}");
        }
    }
}
