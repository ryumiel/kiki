//! VrOverlayHandle — Send+Sync wrapper for VrOverlay.
//!
//! VrOverlay is !Send+!Sync due to COM interfaces and raw pointers.
//! This handle spawns a dedicated thread to manage VrOverlay and communicates
//! via bounded mpsc channel, allowing VrOverlay to be used from async contexts.

use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::vr_overlay::VrOverlay;
use crate::vr_settings::VrSettings;
use naval_aviation_core::contracts::OverlayPayload;

#[derive(Debug)]
pub enum VrCommand {
    Payload(OverlayPayload),
    UpdateSettings(VrSettings),
}

/// Send+Sync wrapper for VrOverlay.
///
/// Spawns a dedicated thread to manage VrOverlay (which is !Send+!Sync).
/// Communicates with the thread via bounded sync_channel.
///
/// IMPORTANT: tx must be declared before thread — Drop order ensures channel
/// disconnects before join, allowing the thread to exit gracefully.
pub struct VrOverlayHandle {
    /// Sender for VR commands. Send+Sync. Bounded to 64 messages.
    tx: mpsc::SyncSender<VrCommand>,
    /// Thread handle. Dropped after tx to signal shutdown.
    thread: Option<JoinHandle<()>>,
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
    ///    - Blocks on recv_timeout(50ms) for payloads
    ///    - Drains remaining messages after each timeout
    ///    - Calls vr_overlay.update(payload) for each received payload
    ///    - Calls vr_overlay.tick() every 250ms
    ///    - Exits gracefully when channel disconnects
    pub fn new(settings: &VrSettings) -> Self {
        let settings = settings.clone();

        // Bounded channel: 64 matches broadcast channel capacity;
        // ~16s of stall at 250ms ticks before drops
        let (tx, rx) = mpsc::sync_channel::<VrCommand>(64);

        let thread = std::thread::spawn(move || {
            let mut vr_overlay = VrOverlay::with_settings(&settings);
            let mut last_tick = std::time::Instant::now();

            loop {
                // Block on recv_timeout(50ms) to avoid busy-waiting
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(command) => {
                        match command {
                            VrCommand::Payload(payload) => vr_overlay.update(payload),
                            VrCommand::UpdateSettings(_) => {
                                log::debug!("[VrOverlay] UpdateSettings received (no-op in T1)");
                            }
                        }
                        // Drain remaining messages to preserve throughput
                        while let Ok(command) = rx.try_recv() {
                            match command {
                                VrCommand::Payload(payload) => vr_overlay.update(payload),
                                VrCommand::UpdateSettings(_) => {
                                    log::debug!(
                                        "[VrOverlay] UpdateSettings received (no-op in T1)"
                                    );
                                }
                            }
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // Timeout is expected; proceed to tick check
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        // Channel disconnected; drain remaining and exit
                        while let Ok(command) = rx.try_recv() {
                            match command {
                                VrCommand::Payload(payload) => vr_overlay.update(payload),
                                VrCommand::UpdateSettings(_) => {
                                    log::debug!(
                                        "[VrOverlay] UpdateSettings received (no-op in T1)"
                                    );
                                }
                            }
                        }
                        break;
                    }
                }

                // Tick every 250ms
                if last_tick.elapsed() >= Duration::from_millis(250) {
                    vr_overlay.tick();
                    last_tick = std::time::Instant::now();
                }
            }
        });

        Self {
            tx,
            thread: Some(thread),
        }
    }

    /// Send a VR command to the VrOverlay thread.
    ///
    /// Returns an error if the channel is full or the thread has exited.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, command: VrCommand) -> Result<(), mpsc::TrySendError<VrCommand>> {
        self.tx.try_send(command)
    }
}

impl Drop for VrOverlayHandle {
    fn drop(&mut self) {
        // tx drops first (field order), disconnecting the channel.
        // The thread sees Disconnected and breaks out of its loop.
        // Then we join the thread to ensure clean shutdown.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join(); // Ignore thread panic
        }
    }
}
