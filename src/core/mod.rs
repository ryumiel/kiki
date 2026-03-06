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
pub use kiki_core::routing;
pub use kiki_core::rules;
pub use kiki_core::transcript;

// intents: catalog from kiki-core, capabilities stays local
pub mod intents;

// Modules with adapter dependencies (stay local until kiki-dcs extraction)
pub mod ingest;
pub mod messages;
pub mod subscriptions;
pub mod tool_bridge;
pub mod world_model;

// Speech stays local until kiki-speech extraction
pub mod speech;
