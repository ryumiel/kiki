//! `jarvis-platform` — runtime services extracted from the Tauri launcher.
//!
//! This crate contains audio capture, PTT handling, speech pipeline wiring,
//! bridge client, process supervision, settings, and the event bus.
//! It compiles without any Tauri dependency so it can be used by both
//! the `launcher` (Tauri GUI) and `jarvis-headless` (headless binary).

pub mod audio;
pub mod bridge;
pub mod event_bus;
pub mod ptt;
pub mod settings;
pub mod supervisor;
pub mod ux_events;
pub mod headless;
pub mod wiring;

use naval_aviation_core::speech::RecipientClass;

/// Tracks who currently owns the PTT / test session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOwner {
    Idle,
    #[allow(dead_code)]
    Ptt(ptt::PttTxSlot),
    Test(RecipientClass),
}
