//! Export Desktop bindings from the production type declarations without building Tauri.

#[path = "../../kiki-desktop/src/audio_status/contract_types.rs"]
mod audio_status;
#[path = "../../kiki-desktop/src/bootstrap/contract_types.rs"]
mod bootstrap;
#[path = "../../kiki-desktop/src/client/contract_types.rs"]
mod client;
#[path = "../../kiki-desktop/src/contract_exports.rs"]
mod contract_exports;
#[path = "../../kiki-desktop/src/error/contract_types.rs"]
#[allow(dead_code)] // The exporter derives from these variants without constructing them.
mod error;
#[path = "../../kiki-desktop/src/events/contract_types.rs"]
mod events;
#[path = "../../kiki-desktop/src/settings/contract_types.rs"]
mod settings;
