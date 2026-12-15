//! `kiki-runtime` — runtime services: CoreRuntime, platform subsystems, and audio pipeline.
//!
//! This crate contains the CoreRuntime (DCS task orchestration), audio capture,
//! PTT handling, speech pipeline wiring, bridge client, process supervision,
//! settings, and the event bus. It compiles without any Tauri dependency so it
//! can be used by both the desktop launcher (Tauri GUI) and headless binary.

pub use kiki_spatial as spatial;
pub mod application;
pub mod audio;
pub mod bridge;
pub mod capabilities;
pub mod configuration;
mod core_tools;
pub mod error;
pub mod event_bus;
pub mod events;
pub mod headless;
mod live_feedback;
#[cfg(any(
    test,
    all(any(windows, target_os = "macos"), feature = "audio-hardware")
))]
pub mod protected_rio_transport;
pub mod ptt;
pub mod rio_audio_sender;
pub mod runtime;
pub mod session_events;
pub mod settings;
pub mod settings_accessor;
pub(crate) mod settings_binding;
pub mod supervisor;
pub mod tool_bridge;
pub mod ux_events;
pub mod wiring;

pub use error::{AudioError, BridgeError, ProcessError, RuntimeError, SettingsError, WiringError};

// -- Re-exports for downstream consumers --
pub use kiki_api::build_unified_state;
pub use kiki_api::integration_admin::AdminError as IntegrationAdminError;
pub use kiki_api::world_model::WorldModel;
// Re-exports so kiki-desktop can name these as `kiki_runtime::...`
// without taking a kiki-api dep (preserves the dep graph
// kiki-desktop → kiki-runtime → kiki-api). See docs/adr/contract-source-of-truth.md
// Decision §3.
pub use crate::events::{ConnectivitySnapshot, FlightContextSnapshot};
pub use kiki_api::{CommsResponseData, SourceStatusResponse};
pub use kiki_core::aircraft::AircraftDefinition;
pub use kiki_core::config_registry;
pub use kiki_core::contracts::{OverlayPayload, OverlaySeverity, CONTRACT_VERSION};
pub use kiki_core::dotenv;
pub use kiki_core::intents::capabilities::CallabilityEntry;
pub use kiki_core::intents::catalog::{IntentCatalog, IntentEntry};
pub use kiki_core::logging;
pub use kiki_core::paths::{AppMode, AppPaths};
pub use kiki_speech::actor::SpeechHandle;
pub use kiki_speech::{RecipientClass, RecognitionResult};

/// Tracks who currently owns the PTT / test session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOwner {
    Idle,
    #[allow(dead_code)]
    Ptt(ptt::PttTxSlot),
    Test(RecipientClass),
}
