//! Speech recognition — re-exported from `kiki-speech` crate.
//!
//! Local modules that depend on `naval-aviation-core` internals remain here
//! until they are extracted to their own crates.

// Re-export everything from kiki-speech at this module path
pub use kiki_speech::*;

// Submodules re-exported from kiki-speech (for `crate::core::speech::X` paths)
pub use kiki_speech::addressing_policy;
pub use kiki_speech::actor;
pub use kiki_speech::agent_audio_router;
pub use kiki_speech::audio_buffer;
pub use kiki_speech::callsign;
pub use kiki_speech::command_parser;
pub use kiki_speech::dispatch;
pub use kiki_speech::finalizer;
pub use kiki_speech::grammar;
pub use kiki_speech::metrics;
pub use kiki_speech::orchestrator;
pub use kiki_speech::prefix_resolver;
pub use kiki_speech::ptt_dispatcher;
pub use kiki_speech::radio_session;
pub use kiki_speech::recipient_resolver;
pub use kiki_speech::resampler;
pub use kiki_speech::session_state;
pub use kiki_speech::structured_payload;
pub use kiki_speech::universal_resolver;
pub use kiki_speech::vad;
pub use kiki_speech::vosk_preflight;
pub use kiki_speech::worker;

// Local modules that stay in naval-aviation-core (adapter dependencies)
pub mod agent_audio_sender;

#[cfg(test)]
pub mod integration_tests;
