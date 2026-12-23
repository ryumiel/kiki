//! Shared Rust declarations for the native Desktop and TypeScript boundary.

pub mod activity;
pub mod audio_status;
pub mod bootstrap;
pub mod client;
pub mod configuration;
pub mod device_capabilities;
pub mod error;
pub mod events;
pub mod general_settings;
pub mod markdown_inspector;
pub mod presentation;
pub mod ptt;
pub mod rio_voice;
pub mod rio_voice_pcm;
pub mod rio_voice_v4;
pub mod settings;
pub mod settings_session;
pub mod shared_conversation;
pub mod telemetry;
pub mod voice_handoff;

#[cfg(all(test, feature = "typegen"))]
extern crate self as kiki_desktop_contracts;
#[cfg(all(test, feature = "typegen"))]
mod contract_exports;
