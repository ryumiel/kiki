//! VR overlay wrapper delegating to VrBridge.
//!
//! Provides a high-level interface for VR overlay management,
//! wrapping the VrBridge implementation.

use crate::vr_bridge::VrBridge;
use naval_aviation_core::contracts::OverlayPayload;

pub struct VrOverlay {
    bridge: Option<VrBridge>,
}

impl VrOverlay {
    pub fn new(enabled: bool) -> Self {
        let bridge = if enabled {
            match VrBridge::new() {
                Ok(bridge) => {
                    println!("[VrOverlay] VR bridge initialized successfully");
                    Some(bridge)
                }
                Err(e) => {
                    eprintln!("[VrOverlay] Failed to initialize VR bridge: {}", e);
                    None
                }
            }
        } else {
            None
        };

        Self { bridge }
    }

    pub fn update(&mut self, payload: OverlayPayload) {
        if let Some(bridge) = &mut self.bridge {
            bridge.update(payload);
        }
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
