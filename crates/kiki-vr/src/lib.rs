pub mod error;
pub mod headset_demo;
#[cfg_attr(not(windows), allow(dead_code))]
mod health;
pub mod mock_data;
pub mod vr_profiles;
pub mod vr_settings;

#[cfg(windows)]
pub mod handle;
pub mod vr_bridge;
#[cfg(windows)]
pub mod vr_overlay;

pub use error::VrWorkerError;
pub use vr_bridge::VrHealthStatus;
pub use vr_profiles::{ActiveProfile, ProfileId, ProfileInfo, ProfileStore};
pub use vr_settings::{StyleOverridesConfig, VrSettings, ZoneConfig};

#[cfg(windows)]
pub use handle::VrOverlayHandle;
#[cfg(windows)]
pub use vr_overlay::VrOverlay;
