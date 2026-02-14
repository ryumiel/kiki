//! VrOverlayHandle — Send+Sync wrapper for VrOverlay.
//!
//! VrOverlay is !Send+!Sync due to COM interfaces and raw pointers.
//! This handle spawns a dedicated thread to manage VrOverlay and communicates
//! via mpsc channel, allowing VrOverlay to be used from async contexts.

use std::sync::mpsc;
use std::thread::JoinHandle;

use crate::vr_overlay::VrOverlay;
use crate::vr_settings::VrSettings;
use naval_aviation_core::contracts::OverlayPayload;

/// Send+Sync wrapper for VrOverlay.
///
/// Spawns a dedicated thread to manage VrOverlay (which is !Send+!Sync).
/// Communicates with the thread via mpsc channel.
pub struct VrOverlayHandle {
    /// Sender for overlay payloads. Send+Sync.
    tx: mpsc::Sender<OverlayPayload>,
    /// Thread handle. Send (but not Sync, which is fine — we don't share it).
    _thread: JoinHandle<()>,
}

// Verify Send+Sync at compile time.
// VrOverlayHandle is Send because:
// - mpsc::Sender<T> is Send if T is Send (OverlayPayload is Send)
// - JoinHandle<T> is Send if T is Send (T=() is Send)
//
// VrOverlayHandle is Sync because:
// - mpsc::Sender<T> is Sync if T is Send (OverlayPayload is Send)
// - JoinHandle<T> is not Sync, but we don't need Sync for this wrapper
//   (we only move the handle, never share it across threads)
#[cfg(test)]
mod send_sync_check {
    use super::*;

    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}

    #[test]
    fn vr_overlay_handle_is_send() {
        assert_send::<VrOverlayHandle>();
    }

    #[test]
    fn vr_overlay_handle_is_sync() {
        assert_sync::<VrOverlayHandle>();
    }
}

impl VrOverlayHandle {
    /// Create a new VrOverlayHandle from VrSettings.
    ///
    /// Spawns a dedicated thread that:
    /// 1. Creates VrOverlay inside the thread (never crosses Send boundary)
    /// 2. Runs a loop that:
    ///    - Receives payloads via mpsc channel
    ///    - Calls vr_overlay.update(payload) for each received payload
    ///    - Calls vr_overlay.tick() every 250ms
    ///    - Sleeps 50ms between iterations
    pub fn new(settings: &VrSettings) -> Self {
        let settings = settings.clone();

        let (tx, rx) = mpsc::channel::<OverlayPayload>();

        let thread = std::thread::spawn(move || {
            let mut vr_overlay = VrOverlay::with_settings(&settings);
            let mut last_tick = std::time::Instant::now();

            loop {
                // Process all pending payloads
                while let Ok(payload) = rx.try_recv() {
                    vr_overlay.update(payload);
                }

                // Tick every 250ms
                if last_tick.elapsed() >= std::time::Duration::from_millis(250) {
                    vr_overlay.tick();
                    last_tick = std::time::Instant::now();
                }

                // Sleep to avoid busy-waiting
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        });

        Self {
            tx,
            _thread: thread,
        }
    }

    /// Send an overlay payload to the VrOverlay thread.
    ///
    /// Returns an error if the thread has panicked or exited.
    pub fn send(&self, payload: OverlayPayload) -> Result<(), mpsc::SendError<OverlayPayload>> {
        self.tx.send(payload)
    }
}

// TODO: shutdown support — currently relies on process exit.
// When the handle is dropped, the thread continues running indefinitely.
// A future enhancement could add a shutdown channel to gracefully terminate the thread.
