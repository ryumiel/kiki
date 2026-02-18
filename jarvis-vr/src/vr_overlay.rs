//! VR overlay wrapper delegating to VrBridge.
//!
//! Provides a high-level interface for VR overlay management,
//! wrapping the VrBridge implementation.

use crate::vr_bridge::VrBridge;
use crate::vr_settings::VrSettings;
use naval_aviation_core::contracts::OverlayPayload;

pub struct VrOverlay {
    bridge: Option<VrBridge>,
}

impl VrOverlay {
    pub fn new(enabled: bool) -> Self {
        let bridge = if enabled {
            match VrBridge::new() {
                Ok(bridge) => {
                    log::info!("[VrOverlay] VR bridge initialized successfully");
                    Some(bridge)
                }
                Err(e) => {
                    log::error!("[VrOverlay] Failed to initialize VR bridge: {}", e);
                    None
                }
            }
        } else {
            None
        };

        Self { bridge }
    }

    /// Create a VrOverlay from persisted VR settings.
    ///
    /// Enables the bridge only if at least one widget zone is enabled.
    pub fn with_settings(settings: &VrSettings) -> Self {
        let enabled =
            settings.subtitle.enabled || settings.comms_card.enabled || settings.checklist.enabled;

        if !enabled {
            return Self { bridge: None };
        }

        let bridge = match VrBridge::with_settings(settings) {
            Ok(bridge) => {
                log::info!("[VrOverlay] VR bridge initialized from settings");
                Some(bridge)
            }
            Err(e) => {
                log::error!("[VrOverlay] Failed to initialize VR bridge: {}", e);
                None
            }
        };

        Self { bridge }
    }

    pub fn update(&mut self, payload: OverlayPayload) {
        if let Some(bridge) = &mut self.bridge {
            bridge.update(payload);
        }
    }

    pub fn update_settings(&mut self, settings: VrSettings) {
        if let Some(bridge) = &mut self.bridge {
            bridge.update_settings(&settings);
        }
    }

    /// Tick auto-dismiss timers. Returns `true` if any widget expired.
    pub fn tick(&mut self) -> bool {
        self.bridge.as_mut().is_some_and(|b| b.tick())
    }

    pub fn is_enabled(&self) -> bool {
        self.bridge.is_some()
    }
}

impl Default for VrOverlay {
    fn default() -> Self {
        Self::new(false)
    }
}

// Send+Sync Validation Result (Task 3):
// VrOverlay is NOT Send+Sync due to:
// - Atlas contains IWICImagingFactory (COM interface with NonNull<c_void>) - !Send
// - ShmProducer contains *mut ShmBlock and HANDLE - !Sync
// Decision: Task 2 will use dedicated thread + mpsc channel architecture.
// See .sisyphus/notepads/vr-wiring-completion/decisions.md for details.

#[cfg(test)]
mod send_sync_check {
    // Compile-time assertions removed after validation completed.
    // Uncommenting these will fail compilation, proving !Send + !Sync:
    //
    // fn assert_send<T: Send>() {}
    // fn assert_sync<T: Sync>() {}
    //
    // #[test]
    // #[cfg(windows)]
    // fn vr_overlay_is_send_and_sync() {
    //     assert_send::<super::VrOverlay>();
    //     assert_sync::<super::VrOverlay>();
    // }
}
