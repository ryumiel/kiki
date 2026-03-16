//! `kiki-runtime` — runtime services: CoreRuntime, platform subsystems, and audio pipeline.
//!
//! This crate contains the CoreRuntime (DCS task orchestration), audio capture,
//! PTT handling, speech pipeline wiring, bridge client, process supervision,
//! settings, and the event bus. It compiles without any Tauri dependency so it
//! can be used by both the desktop launcher (Tauri GUI) and headless binary.

pub mod agent_audio_sender;
pub mod audio;
pub mod bridge;
pub mod capabilities;
pub mod error;
pub mod event_bus;
pub mod headless;
pub mod ptt;
pub mod runtime;
pub mod settings;
pub mod supervisor;
pub mod tool_bridge;
pub mod ux_events;
pub mod wiring;

pub use error::{BridgeError, RuntimeError, WiringError};
use kiki_speech::RecipientClass;

/// Tracks who currently owns the PTT / test session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOwner {
    Idle,
    #[allow(dead_code)]
    Ptt(ptt::PttTxSlot),
    Test(RecipientClass),
}
