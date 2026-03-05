//! `jarvis-platform` — runtime services extracted from the Tauri launcher.
//!
//! This crate contains audio capture, PTT handling, speech pipeline wiring,
//! bridge client, process supervision, settings, and the event bus.
//! It compiles without any Tauri dependency so it can be used by both
//! the `launcher` (Tauri GUI) and `jarvis-headless` (headless binary).

pub mod event_bus;

// Stub modules — populated in Step 2 (module moves).
pub mod audio;
pub mod bridge;
pub mod ptt;
pub mod supervisor;
