// Modules re-exported from kiki-core
pub use kiki_core::checklists;
pub use kiki_core::comms;
pub use kiki_core::config_registry;
pub use kiki_core::context;
pub use kiki_core::context_v2;
pub use kiki_core::contracts;
pub use kiki_core::dotenv;
pub use kiki_core::frequency;
pub use kiki_core::logging;
pub use kiki_core::mission;
pub use kiki_core::overlay;
pub use kiki_core::paths;
pub use kiki_core::rules;
pub use kiki_core::transcript;

// intents: catalog from kiki-core, capabilities stays local
pub mod intents;

// Modules with adapter dependencies (ingest moved to kiki-dcs)
pub mod messages;
pub mod tool_bridge;

// Re-exported from kiki-api
pub use kiki_api::subscriptions;
pub use kiki_api::world_model;

// Speech stays local until kiki-speech extraction
pub mod speech;
