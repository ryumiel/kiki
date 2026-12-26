//! VrOverlayHandle — Send+Sync wrapper for VrOverlay.
//!
//! VrOverlay is !Send+!Sync due to COM interfaces and raw pointers.
//! This handle spawns a dedicated thread to manage VrOverlay and communicates
//! via bounded mpsc channel, allowing VrOverlay to be used from async contexts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::health::HealthCache;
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
    HeadsetDemo(crate::headset_demo::HeadsetDemoRequest),
}

fn handle_command(vr_overlay: &mut VrOverlay, command: VrCommand) {
    match command {
        VrCommand::Payload(payload) => vr_overlay.update(payload),
        VrCommand::UpdatePhase(phase) => vr_overlay.update_phase(phase),
        VrCommand::UpdateSettings(settings) => vr_overlay.update_settings(settings),
        VrCommand::HeadsetDemo(request) => vr_overlay.begin_headset_demo(request),
    }
}

/// A bounded command endpoint pinned to one worker, without owning its handle.
#[derive(Clone)]
pub struct HeadsetDemoEndpoint {
    tx: mpsc::SyncSender<VrCommand>,
    stopping: Arc<AtomicBool>,
}

impl HeadsetDemoEndpoint {
    pub fn begin(
        &self,
        request: crate::headset_demo::HeadsetDemoRequest,
    ) -> Result<(), crate::VrWorkerError> {
        if self.stopping.load(Ordering::Acquire) {
            return Err(crate::VrWorkerError::Retiring);
        }
        self.tx
            .try_send(VrCommand::HeadsetDemo(request))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => crate::VrWorkerError::QueueFull,
                mpsc::TrySendError::Disconnected(_) => crate::VrWorkerError::Disconnected,
            })
    }
}

/// Send+Sync wrapper for VrOverlay.
///
/// Spawns a dedicated thread to manage VrOverlay (which is !Send+!Sync).
/// Communicates with the thread via bounded sync_channel.
pub struct VrOverlayHandle {
    /// Sender for VR commands. Send+Sync. Bounded to 64 messages.
    tx: Mutex<Option<mpsc::SyncSender<VrCommand>>>,
    stopping: Arc<AtomicBool>,
    /// Thread handle. Joined after disconnecting the command channel.
    thread: Option<JoinHandle<()>>,
    /// Latest health status, written by VR thread on each tick.
    health: Arc<Mutex<HealthCache>>,
}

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
            tx: Mutex::new(Some(tx)),
            stopping: Arc::new(AtomicBool::new(false)),
            thread: None,
            health: Arc::new(Mutex::new(HealthCache::default())),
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
        Self::spawn_worker(
            phase_rx,
            None,
            || true,
            {
                let settings = settings.clone();
                move || VrOverlay::with_settings(&settings)
            },
            |_| {},
        )
    }

    /// Wait for application admission before constructing the native overlay.
    /// Dropping the start sender or requesting stop cancels pending construction.
    /// The predicate checks current application admission at native entry and
    /// before processing work. It must release any owner lock before returning.
    pub fn new_gated(
        settings: &VrSettings,
        phase_rx: Option<tokio::sync::watch::Receiver<FlightPhase>>,
        start: mpsc::Receiver<()>,
        admits_work: impl Fn() -> bool + Send + 'static,
    ) -> Self {
        let settings = settings.clone();
        Self::spawn_worker(
            phase_rx,
            Some(start),
            admits_work,
            move || VrOverlay::with_settings(&settings),
            |_| {},
        )
    }

    /// Construct the normal gated worker and hold its thread at exit for a test.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn new_gated_with_exit_barrier(
        settings: &VrSettings,
        phase_rx: Option<tokio::sync::watch::Receiver<FlightPhase>>,
        start: mpsc::Receiver<()>,
        admits_work: impl Fn() -> bool + Send + 'static,
        before_exit: impl FnOnce() + Send + 'static,
    ) -> Self {
        let settings = settings.clone();
        Self::spawn_worker(
            phase_rx,
            Some(start),
            admits_work,
            move || VrOverlay::with_settings(&settings),
            move |_| before_exit(),
        )
    }

    fn spawn_worker(
        phase_rx: Option<tokio::sync::watch::Receiver<FlightPhase>>,
        start: Option<mpsc::Receiver<()>>,
        admits_work: impl Fn() -> bool + Send + 'static,
        construct: impl FnOnce() -> VrOverlay + Send + 'static,
        before_exit: impl FnOnce(&mpsc::Receiver<VrCommand>) + Send + 'static,
    ) -> Self {
        // Bounded channel: 64 matches broadcast channel capacity;
        // ~16s of stall at 250ms ticks before drops
        let (tx, rx) = mpsc::sync_channel::<VrCommand>(64);

        let health = Arc::new(Mutex::new(HealthCache::default()));
        let health_writer = Arc::clone(&health);

        let stopping = Arc::new(AtomicBool::new(false));
        let worker_stopping = stopping.clone();
        let thread = std::thread::spawn(move || {
            let gated = start.is_some();
            let retired = || worker_stopping.load(Ordering::Acquire) || (gated && !admits_work());
            if let Some(start) = start {
                loop {
                    if worker_stopping.load(Ordering::Acquire) {
                        before_exit(&rx);
                        return;
                    }
                    match start.recv_timeout(Duration::from_millis(50)) {
                        Ok(()) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            before_exit(&rx);
                            return;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                if retired() {
                    before_exit(&rx);
                    return;
                }
            }
            let mut vr_overlay = construct();
            let mut last_tick = std::time::Instant::now();
            let mut last_phase: Option<FlightPhase> = None;

            while !retired() {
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
                        if retired() {
                            break;
                        }
                        handle_command(&mut vr_overlay, command);
                        // Drain remaining messages to preserve throughput
                        while !retired() {
                            let Ok(command) = rx.try_recv() else { break };
                            handle_command(&mut vr_overlay, command);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // Timeout is expected; proceed to tick check
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        // Channel disconnected; drain remaining and exit
                        while !retired() {
                            let Ok(command) = rx.try_recv() else { break };
                            handle_command(&mut vr_overlay, command);
                        }
                        break;
                    }
                }

                // Tick every 250ms; update health status
                if !retired() && last_tick.elapsed() >= Duration::from_millis(250) {
                    vr_overlay.tick();
                    last_tick = std::time::Instant::now();

                    // Update shared health status
                    let status = vr_overlay.health_status();
                    if let Ok(mut guard) = health_writer.lock() {
                        guard.observe(status, Instant::now());
                    }
                }
            }
            // Consumers can keep the mapping open after the producer exits.
            while !vr_overlay.retire_worker() {
                std::thread::sleep(Duration::from_millis(50));
            }
            drop(vr_overlay);
            before_exit(&rx);
        });

        Self {
            tx: Mutex::new(Some(tx)),
            stopping,
            thread: Some(thread),
            health,
        }
    }

    pub fn headset_demo_endpoint(&self) -> Option<HeadsetDemoEndpoint> {
        if self.stopping.load(Ordering::Acquire) {
            return None;
        }
        self.tx.lock().ok()?.as_ref().map(|tx| HeadsetDemoEndpoint {
            tx: tx.clone(),
            stopping: self.stopping.clone(),
        })
    }

    /// Returns the latest health status of the VR overlay system.
    ///
    /// Reads from shared memory written by the VR thread on each tick (~250ms).
    pub fn health_status(&self) -> VrHealthStatus {
        self.health
            .lock()
            .map(|g| g.status_at(Instant::now()))
            .unwrap_or_default()
    }

    /// Send a VR command to the VrOverlay thread.
    ///
    /// Returns an error if the channel is full or the thread has exited.
    /// Logs a warning on Full or Disconnected so callers may safely discard the result.
    #[allow(clippy::result_large_err)]
    pub fn send(&self, command: VrCommand) -> Result<(), mpsc::TrySendError<VrCommand>> {
        let result = match self.tx.lock().expect("VR command sender lock").as_ref() {
            Some(tx) => tx.try_send(command),
            None => Err(mpsc::TrySendError::Disconnected(command)),
        };
        if let Err(ref e) = result {
            match e {
                mpsc::TrySendError::Full(_) => {
                    log::warn!(
                        "[VrOverlay] Channel full (capacity: 64). Dropping command. \
                         This may indicate the VR overlay thread is stalled."
                    );
                }
                mpsc::TrySendError::Disconnected(_) => {
                    log::warn!("[VrOverlay] Channel disconnected. VR overlay is retiring or its worker has exited.");
                }
            }
        }
        result
    }
}

impl VrOverlayHandle {
    /// Close command admission and wake the worker. Safe to call repeatedly.
    pub fn request_stop(&self) {
        self.stopping.store(true, Ordering::Release);
        drop(self.tx.lock().expect("VR command sender lock").take());
    }

    /// Stop the worker and wait for its native thread to finish.
    pub fn join(mut self) -> std::thread::Result<()> {
        self.stop_and_join()
    }

    fn stop_and_join(&mut self) -> std::thread::Result<()> {
        // Drop runs before field destruction, so disconnect before joining.
        self.request_stop();
        match self.thread.take() {
            Some(thread) => thread.join(),
            None => Ok(()),
        }
    }
}

impl Drop for VrOverlayHandle {
    fn drop(&mut self) {
        if self.stop_and_join().is_err() {
            log::warn!("[VrOverlay] Worker panicked during shutdown");
        }
    }
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[test]
    fn worker_shutdown_clears_subtitle_for_consumer_holding_mapping() {
        use kiki_vr_compositor::{
            atlas::{Atlas, HeadlessAtlasRenderer},
            shmem::{ShmConsumer, ShmProducer},
        };

        let name = format!("Local\\KikiVrShutdown_{}", std::process::id());
        let producer = ShmProducer::new(&name).unwrap();
        let mut consumer = ShmConsumer::open_openxr(&name).unwrap();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            None,
            || true,
            move || {
                let bridge = crate::vr_bridge::VrBridge::with_components(
                    Box::new(producer),
                    Atlas::with_renderer(Box::new(HeadlessAtlasRenderer)).unwrap(),
                    &VrSettings::default(),
                )
                .unwrap();
                VrOverlay::with_test_bridge(bridge)
            },
            |_| {},
        );
        handle
            .send(VrCommand::Payload(OverlayPayload::Subtitle {
                version: "1".into(),
                text: "Ready".into(),
                severity: None,
                trace_id: None,
            }))
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(frame) = consumer.acquire_latest_frame() {
                let layout = frame.snapshot().unwrap().layout;
                if layout.widget_count == 1 && layout.widgets[0].visibility > 0 {
                    break;
                }
            }
            assert!(Instant::now() < deadline, "waiting for visible subtitle");
            std::thread::sleep(Duration::from_millis(10));
        }

        // Keep the mapping open, but release the frame reservation before joining.
        handle.join().unwrap();
        let after = consumer.acquire_latest_frame().unwrap().snapshot().unwrap();
        assert_eq!(after.layout.widget_count, 0);
    }

    #[test]
    fn rejected_demo_submissions_report_typed_causes_and_retire_queued_receipts() {
        use crate::headset_demo::*;
        struct Gate;
        impl DemoPublicationGate for Gate {
            fn publish(&self, _: &mut dyn FnMut() -> bool) -> bool {
                panic!("rejected requests must not publish");
            }
        }
        for expected in [
            crate::VrWorkerError::Retiring,
            crate::VrWorkerError::QueueFull,
            crate::VrWorkerError::Disconnected,
        ] {
            let (tx, rx) = mpsc::sync_channel(1);
            let receiver = (expected != crate::VrWorkerError::Disconnected).then_some(rx);
            if expected == crate::VrWorkerError::QueueFull {
                tx.try_send(VrCommand::UpdateSettings(VrSettings::default()))
                    .unwrap();
            }
            let endpoint = HeadsetDemoEndpoint {
                tx,
                stopping: Arc::new(AtomicBool::new(expected == crate::VrWorkerError::Retiring)),
            };
            let operation = HeadsetDemoOperation::new(Arc::new(Gate));
            assert_eq!(
                endpoint.begin(HeadsetDemoRequest {
                    settings: VrSettings::default(),
                    operation: operation.clone(),
                }),
                Err(expected)
            );
            assert_eq!(operation.status(), DemoStatus::Removed);
            if let Some(receiver) = receiver {
                if expected == crate::VrWorkerError::QueueFull {
                    assert!(matches!(
                        receiver.try_recv(),
                        Ok(VrCommand::UpdateSettings(_))
                    ));
                }
                assert!(receiver.try_recv().is_err());
            }
        }
    }

    #[test]
    fn headset_demo_quit_waits_for_failed_removal_publication_without_retaining_handle() {
        use crate::headset_demo::*;
        use kiki_vr_compositor::{
            atlas::{Atlas, HeadlessAtlasRenderer},
            protocol::{AtlasHeader, LayoutDescriptor},
            publisher::OverlayPublisher,
        };
        struct Gate;
        impl DemoPublicationGate for Gate {
            fn publish(&self, commit: &mut dyn FnMut() -> bool) -> bool {
                commit()
            }
        }
        struct Publisher(Arc<AtomicBool>);
        impl OverlayPublisher for Publisher {
            fn write_atlas(&self, _: &[u8], _: &AtlasHeader) {}
            fn write_layout(&self, _: &LayoutDescriptor) -> bool {
                self.0.load(Ordering::Acquire)
            }
            fn update_heartbeat(&self) {}
        }
        let writable = Arc::new(AtomicBool::new(true));
        let worker_writable = writable.clone();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            None,
            || true,
            move || {
                let bridge = crate::vr_bridge::VrBridge::with_components(
                    Box::new(Publisher(worker_writable)),
                    Atlas::with_renderer(Box::new(HeadlessAtlasRenderer)).unwrap(),
                    &VrSettings::default(),
                )
                .unwrap();
                VrOverlay::with_test_bridge(bridge)
            },
            |_| {},
        );
        let endpoint = handle.headset_demo_endpoint().unwrap();
        let operation = HeadsetDemoOperation::new(Arc::new(Gate));
        endpoint
            .begin(HeadsetDemoRequest {
                settings: VrSettings::default(),
                operation: operation.clone(),
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while operation.status() == DemoStatus::Queued && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(operation.status(), DemoStatus::Published);
        writable.store(false, Ordering::Release);
        handle.request_stop();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!handle.thread.as_ref().unwrap().is_finished());
        assert_eq!(operation.status(), DemoStatus::Published);
        writable.store(true, Ordering::Release);
        assert!(handle.join().is_ok());
        assert_eq!(operation.status(), DemoStatus::Removed);
        // The endpoint did not keep the handle or revive a replacement worker.
        let late = HeadsetDemoOperation::new(Arc::new(Gate));
        assert!(endpoint
            .begin(HeadsetDemoRequest {
                settings: VrSettings::default(),
                operation: late.clone()
            })
            .is_err());
        assert_eq!(late.status(), DemoStatus::Removed);
    }

    #[test]
    fn dropping_start_signal_skips_native_construction() {
        let (start, gate) = mpsc::channel();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            Some(gate),
            || true,
            || panic!("native construction was not admitted"),
            |_| {},
        );
        drop(start);
        let deadline = Instant::now() + Duration::from_secs(2);
        let worker = handle.thread.as_ref().unwrap();
        while !worker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            worker.is_finished(),
            "dropping the gate must wake the worker"
        );
        assert!(handle.join().is_ok());
    }

    #[test]
    fn stop_before_start_skips_native_construction() {
        let (start, gate) = mpsc::channel();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            Some(gate),
            || true,
            || panic!("retirement won before startup"),
            |_| {},
        );
        handle.request_stop();
        let _ = start.send(());
        assert!(handle.join().is_ok());
    }

    #[test]
    fn queued_start_rechecks_application_admission() {
        let (start, gate) = mpsc::channel();
        start.send(()).unwrap();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            Some(gate),
            || false,
            || panic!("stale startup token admitted native construction"),
            |_| {},
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let worker = handle.thread.as_ref().unwrap();
        while !worker.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(worker.is_finished());
        assert!(handle.join().is_ok());
    }

    #[test]
    fn retired_startup_leaves_queued_commands_unprocessed() {
        let (start, gate) = mpsc::channel();
        let (entered, constructing) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            Some(gate),
            || true,
            move || {
                entered.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(5)).unwrap();
                VrOverlay::default()
            },
            |commands| {
                assert!(matches!(
                    commands.try_recv(),
                    Ok(VrCommand::UpdatePhase(FlightPhase::Enroute))
                ));
            },
        );
        start.send(()).unwrap();
        constructing.recv_timeout(Duration::from_secs(2)).unwrap();
        handle
            .send(VrCommand::UpdatePhase(FlightPhase::Enroute))
            .unwrap();
        handle.request_stop();
        release.send(()).unwrap();
        assert!(handle.join().is_ok());
    }

    #[test]
    fn gated_worker_join_waits_for_native_completion() {
        let (start, gate) = mpsc::channel();
        let (constructed, construction) = mpsc::channel();
        let (exiting, exit_entered) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let handle = VrOverlayHandle::spawn_worker(
            None,
            Some(gate),
            || true,
            move || {
                constructed.send(()).unwrap();
                VrOverlay::default()
            },
            move |_| {
                exiting.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(5)).unwrap();
            },
        );
        assert!(matches!(
            construction.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        start.send(()).unwrap();
        construction.recv_timeout(Duration::from_secs(2)).unwrap();
        handle.request_stop();
        handle.request_stop();
        let (joined, completion) = mpsc::channel();
        let joiner = std::thread::spawn(move || joined.send(handle.join().is_ok()).unwrap());
        exit_entered.recv_timeout(Duration::from_secs(2)).unwrap();
        let pending = completion.recv_timeout(Duration::from_millis(50));
        release.send(()).unwrap();
        assert!(matches!(pending, Err(mpsc::RecvTimeoutError::Timeout)));
        assert!(completion.recv_timeout(Duration::from_secs(2)).unwrap());
        joiner.join().unwrap();
    }

    #[test]
    fn stop_rejects_new_commands_and_join_reports_worker_panic() {
        let (tx, rx) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(1)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            std::panic::panic_any("worker failure");
        });
        let handle = VrOverlayHandle {
            tx: Mutex::new(Some(tx)),
            stopping: Arc::new(AtomicBool::new(false)),
            thread: Some(thread),
            health: Arc::new(Mutex::new(HealthCache::default())),
        };

        handle.request_stop();
        handle.request_stop();
        let command = VrCommand::UpdateSettings(VrSettings::default());
        assert!(matches!(
            handle.send(command),
            Err(mpsc::TrySendError::Disconnected(_))
        ));
        let error = handle.join().unwrap_err();
        assert_eq!(error.downcast_ref::<&str>(), Some(&"worker failure"));
    }

    #[test]
    fn drop_disconnects_command_channel_before_joining() {
        let (tx, rx) = mpsc::sync_channel(1);
        let (result_tx, result_rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            // A timeout lets the test fail against a join-before-disconnect
            // implementation without deadlocking the test runner.
            let result = rx.recv_timeout(Duration::from_secs(1));
            result_tx.send(result).unwrap();
        });
        let handle = VrOverlayHandle {
            tx: Mutex::new(Some(tx)),
            stopping: Arc::new(AtomicBool::new(false)),
            thread: Some(thread),
            health: Arc::new(Mutex::new(HealthCache::default())),
        };

        drop(handle);

        assert!(matches!(
            result_rx.try_recv().unwrap(),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}
