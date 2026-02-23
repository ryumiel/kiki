//! PTT dispatch pipeline: recognition result -> tool request -> execution.
//!
//! Encapsulates the business logic that takes a [`RecognitionResult`] from the
//! speech recognition pipeline and routes it through [`CoreRuntime`] as a
//! [`ToolRequest`]. This logic is independent of Tauri/UI concerns and belongs
//! in the core layer.
//!
//! **Status:** Interface-only. The PTT event loop in `ui-desktop` still
//! contains its own inline dispatch logic. A future refactoring step will
//! migrate that logic to use this struct.

use std::sync::Arc;
use tokio::sync::RwLock;

use crate::world_model::{RadioContext, WorldModel};
use crate::CoreRuntime;
use super::orchestrator::RecognitionResult;

/// Encapsulates the "recognition result -> tool request -> dispatch" pipeline.
///
/// Constructed by the PTT event loop, owned by the core layer. Holds
/// references to the runtime (for executing tool requests) and the world model
/// (for validation context).
pub struct PttDispatcher {
    core_runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
}

impl PttDispatcher {
    /// Create a new dispatcher with handles to the runtime and world model.
    pub fn new(
        core_runtime: Arc<RwLock<CoreRuntime>>,
        world_model: Arc<RwLock<WorldModel>>,
    ) -> Self {
        Self {
            core_runtime,
            world_model,
        }
    }

    /// Given a recognition result and radio context, build and dispatch a
    /// [`ToolRequest`](crate::contracts::ToolRequest).
    ///
    /// Returns the dispatch outcome indicating success, ambiguous recipient,
    /// no match, or error.
    ///
    /// # Note
    /// This method is defined but not yet implemented. The event loop in
    /// `ui-desktop/ptt/event_loop.rs` contains the inline logic that will
    /// eventually be migrated here.
    pub async fn dispatch(
        &self,
        _result: RecognitionResult,
        _radio_context: &RadioContext,
    ) -> DispatchOutcome {
        // Future: migrate dispatch logic from ui-desktop/ptt/event_loop.rs
        let _ = (&self.core_runtime, &self.world_model);
        DispatchOutcome::NoMatch
    }
}

/// Outcome of dispatching a recognition result through the tool request pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// Tool request was successfully dispatched and executed.
    Dispatched { intent_id: String },
    /// Recognition matched an intent but multiple recipients are on the
    /// frequency, making routing ambiguous.
    AmbiguousRecipient { candidates: Vec<String> },
    /// No intent matched the recognition result (fallback or empty transcript).
    NoMatch,
    /// An error occurred during dispatch.
    Error(String),
}
