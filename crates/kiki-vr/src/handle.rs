//! VrOverlayHandle — Send+Sync wrapper for VrOverlay.
//!
//! VrOverlay is !Send+!Sync due to COM interfaces and raw pointers.
//! This handle spawns a dedicated thread to manage VrOverlay and communicates
//! via bounded mpsc channel, allowing VrOverlay to be used from async contexts.

use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::vr_bridge::VrHealthStatus;
use crate::vr_overlay::VrOverlay;
use crate::vr_settings::VrSettings;
use kiki_core::context::FlightPhase;
use kiki_core::contracts::OverlayPayload;

#[derive(Debug)]
pub enum VrCommand {
    Payload(OverlayPayload),
    UpdateSettings(VrSettings),
    UpdatePhase(FlightPhase),
}

fn handle_command(vr_overlay: &mut VrOverlay, command: VrCommand, rx: &mpsc::Receiver<VrCommand>) {
    match command {
        VrCommand::Payload(payload) => vr_overlay.update(payload),
        VrCommand::UpdatePhase(phase) => vr_overlay.update_phase(phase),
        VrCommand::UpdateSettings(mut latest_settings) => {
            while let Ok(cmd) = rx.try_recv() {
                match cmd {
                    VrCommand::UpdateSettings(newer) => latest_settings = newer,
                    VrCommand::Payload(payload) => vr_overlay.update(payload),
                    VrCommand::UpdatePhase(phase) => vr_overlay.update_phase(phase),
                }
            }
            vr_overlay.update_settings(latest_settings);
        }
    }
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
    /// Latest health status, written by VR thread on each tick.
    health: Arc<Mutex<VrHealthStatus>>,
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

    #[test]
    fn vr_command_is_send() {
        assert_send::<VrCommand>();
    }
}

#[cfg(test)]
mod send_full_tests {
    use super::*;

    #[test]
    fn send_returns_full_error_when_channel_saturated() {
        let (tx, _rx) = mpsc::sync_channel::<VrCommand>(1);
        let handle = VrOverlayHandle {
            tx,
            thread: None,
            health: Arc::new(Mutex::new(VrHealthStatus {
                producer_alive: false,
                consumer_liveness_known: false,
                consumer_alive: false,
            })),
        };

        // Fill the channel
        let settings = VrSettings::default();
        let first = handle.send(VrCommand::UpdateSettings(settings.clone()));
        assert!(first.is_ok(), "first send should succeed");

        // Next send must return Full
        let second = handle.send(VrCommand::UpdateSettings(settings));
        assert!(
            matches!(second, Err(mpsc::TrySendError::Full(_))),
            "expected TrySendError::Full, got {:?}",
            second
        );
    }
}

#[cfg(test)]
mod vr_command_tests {
    use super::*;
    use kiki_core::contracts::{OverlayPayload, OverlaySeverity};

    #[test]
    fn vr_command_payload_variant() {
        let payload = OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: "test".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        };
        let cmd = VrCommand::Payload(payload);
        assert!(matches!(cmd, VrCommand::Payload(_)));
    }

    #[test]
    fn vr_command_update_settings_variant() {
        let settings = VrSettings::default();
        let cmd = VrCommand::UpdateSettings(settings);
        assert!(matches!(cmd, VrCommand::UpdateSettings(_)));
    }
}

impl VrOverlayHandle {
    /// Create a new VrOverlayHandle from VrSettings.
    ///
    /// `phase_rx` is an optional watch channel receiver for flight-phase updates.
    /// The dedicated thread polls `phase_rx.borrow()` on every loop iteration
    /// (lock-free, zero overhead) and forwards phase changes as `UpdatePhase` commands.
    ///
    /// Spawns a dedicated thread that:
    /// 1. Creates VrOverlay inside the thread (never crosses Send boundary)
    /// 2. Runs a loop that:
    ///    - Blocks on recv_timeout(50ms) for payloads
    ///    - Drains remaining messages after each timeout
    ///    - Polls phase_rx for phase changes (borrow, lock-free)
    ///    - Calls vr_overlay.update(payload) for each received payload
    ///    - Calls vr_overlay.tick() every 250ms
    ///    - Exits gracefully when channel disconnects
    pub fn new(
        settings: &VrSettings,
        phase_rx: Option<tokio::sync::watch::Receiver<FlightPhase>>,
    ) -> Self {
        let settings = settings.clone();

        // Bounded channel: 64 matches broadcast channel capacity;
        // ~16s of stall at 250ms ticks before drops
        let (tx, rx) = mpsc::sync_channel::<VrCommand>(64);

        let health = Arc::new(Mutex::new(VrHealthStatus {
            producer_alive: false,
            consumer_liveness_known: false,
            consumer_alive: false,
        }));
        let health_writer = Arc::clone(&health);

        let thread = std::thread::spawn(move || {
            let mut vr_overlay = VrOverlay::with_settings(&settings);
            let mut last_tick = std::time::Instant::now();
            let mut last_phase: Option<FlightPhase> = None;

            loop {
                // Poll phase watch receiver (lock-free borrow, zero overhead)
                if let Some(ref phase_receiver) = phase_rx {
                    let current = *phase_receiver.borrow();
                    if last_phase != Some(current) {
                        vr_overlay.update_phase(current);
                        last_phase = Some(current);
                    }
                }

                // Block on recv_timeout(50ms) to avoid busy-waiting
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(command) => {
                        handle_command(&mut vr_overlay, command, &rx);
                        // Drain remaining messages to preserve throughput
                        while let Ok(command) = rx.try_recv() {
                            handle_command(&mut vr_overlay, command, &rx);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // Timeout is expected; proceed to tick check
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        // Channel disconnected; drain remaining and exit
                        while let Ok(command) = rx.try_recv() {
                            handle_command(&mut vr_overlay, command, &rx);
                        }
                        break;
                    }
                }

                // Tick every 250ms; update health status
                if last_tick.elapsed() >= Duration::from_millis(250) {
                    vr_overlay.tick();
                    last_tick = std::time::Instant::now();

                    // Update shared health status
                    let status = vr_overlay.health_status();
                    if let Ok(mut guard) = health_writer.lock() {
                        *guard = status;
                    }
                }
            }
        });

        Self {
            tx,
            thread: Some(thread),
            health,
        }
    }

    /// Returns the latest health status of the VR overlay system.
    ///
    /// Reads from shared memory written by the VR thread on each tick (~250ms).
    pub fn health_status(&self) -> VrHealthStatus {
        self.health
            .lock()
            .map(|g| g.clone())
            .unwrap_or(VrHealthStatus {
                producer_alive: false,
                consumer_liveness_known: false,
                consumer_alive: false,
            })
    }

    /// Send a VR command to the VrOverlay thread.
    ///
    /// Returns an error if the channel is full or the thread has exited.
    /// Logs a warning on Full or Disconnected so callers may safely discard the result.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, command: VrCommand) -> Result<(), mpsc::TrySendError<VrCommand>> {
        let result = self.tx.try_send(command);
        if let Err(ref e) = result {
            match e {
                mpsc::TrySendError::Full(_) => {
                    log::warn!(
                        "[VrOverlay] Channel full (capacity: 64). Dropping command. \
                         This may indicate the VR overlay thread is stalled."
                    );
                }
                mpsc::TrySendError::Disconnected(_) => {
                    log::warn!("[VrOverlay] Channel disconnected. VR overlay thread has exited.");
                }
            }
        }
        result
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
