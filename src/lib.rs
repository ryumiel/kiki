mod adapters;
pub mod api;
mod core;
pub mod runtime;

// Re-export core domain modules at crate root for backward compatibility
pub use self::core::checklists;
pub use self::core::comms;
pub use self::core::context;
pub use self::core::contracts;
pub use self::core::frequency;
pub use self::core::ingest;
pub use self::core::intents;
pub use self::core::jester;
pub use self::core::logging;
pub use self::core::messages;
pub use self::core::mission;
pub use self::core::overlay;
pub use self::core::paths;
pub use self::core::rules;
pub use self::core::speech;
pub use self::core::tool_bridge;
pub use self::core::transcript;
pub use self::core::subscriptions;
pub use self::core::world_model;

// Re-export config modules for CLI and external consumers
pub use self::core::config_registry;
pub use self::core::dotenv;

// Re-export adapter modules at crate root for backward compatibility
pub use self::adapters::dcs_bios;
pub use self::adapters::dcs_lua;
pub use self::adapters::sim;
pub use self::adapters::transport;
pub use self::adapters::vaicom;

pub use runtime::{CoreRuntime, CoreRuntimeConfig};
