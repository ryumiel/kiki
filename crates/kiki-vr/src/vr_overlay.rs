//! VR overlay wrapper delegating to VrBridge.
//!
//! Provides a high-level interface for VR overlay management,
//! wrapping the VrBridge implementation.

use std::collections::VecDeque;

use crate::vr_bridge::{VrBridge, VrHealthStatus};
use crate::vr_settings::VrSettings;
use kiki_core::context::{phase_str, FlightPhase};
use kiki_core::contracts::{OverlayPayload, OverlaySeverity};

/// Maximum number of payloads held in the DND queue.
const DND_QUEUE_CAP: usize = 16;

pub struct VrOverlay {
    bridge: Option<VrBridge>,
    settings: VrSettings,
    /// Current flight phase (updated via `update_phase`).
    current_phase: FlightPhase,
    /// Payloads buffered while in a DND phase, replayed on exit.
    dnd_queue: VecDeque<OverlayPayload>,
}

/// Returns `true` if the payload is a warning/error severity that bypasses DND.
fn is_warning_payload(payload: &OverlayPayload) -> bool {
    match payload {
        OverlayPayload::Subtitle { severity, .. } => matches!(
            severity,
            Some(OverlaySeverity::Warning) | Some(OverlaySeverity::Error)
        ),
        _ => false,
    }
}

impl VrOverlay {
    #[cfg(test)]
    pub(crate) fn with_test_bridge(bridge: VrBridge) -> Self {
        Self {
            bridge: Some(bridge),
            settings: VrSettings::default(),
            current_phase: FlightPhase::Startup,
            dnd_queue: VecDeque::new(),
        }
    }
    pub fn begin_headset_demo(&mut self, request: crate::headset_demo::HeadsetDemoRequest) {
        match &mut self.bridge {
            Some(bridge) => bridge.begin_headset_demo(request),
            None => request
                .operation
                .record(crate::headset_demo::DemoStatus::Unavailable),
        }
    }

    pub fn retire_headset_demo(&mut self) -> bool {
        self.bridge
            .as_mut()
            .is_none_or(VrBridge::retire_headset_demo)
    }

    pub(crate) fn retire_worker(&mut self) -> bool {
        self.bridge.as_mut().is_none_or(VrBridge::retire_worker)
    }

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

        Self {
            bridge,
            settings: VrSettings::default(),
            current_phase: FlightPhase::Startup,
            dnd_queue: VecDeque::new(),
        }
    }

    /// Create a VrOverlay from persisted VR settings.
    ///
    /// Enables the bridge only if at least one widget zone is enabled.
    pub fn with_settings(settings: &VrSettings) -> Self {
        let enabled =
            settings.subtitle.enabled || settings.comms_card.enabled || settings.checklist.enabled;

        if !enabled {
            return Self {
                bridge: None,
                settings: settings.clone(),
                current_phase: FlightPhase::Startup,
                dnd_queue: VecDeque::new(),
            };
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

        Self {
            bridge,
            settings: settings.clone(),
            current_phase: FlightPhase::Startup,
            dnd_queue: VecDeque::new(),
        }
    }

    /// Update the current flight phase.
    ///
    /// When transitioning *out* of a DND phase, queued payloads are replayed
    /// in order. When transitioning *into* a DND phase, future non-warning
    /// payloads will be queued rather than displayed.
    pub fn update_phase(&mut self, new_phase: FlightPhase) {
        let was_dnd = self.settings.is_dnd_phase(self.current_phase_str());
        let will_be_dnd = self.settings.is_dnd_phase(phase_str(new_phase));

        self.current_phase = new_phase;

        if was_dnd && !will_be_dnd {
            // Exiting DND — replay queued payloads
            let queued: Vec<OverlayPayload> = self.dnd_queue.drain(..).collect();
            for payload in queued {
                if let Some(bridge) = &mut self.bridge {
                    bridge.update(payload);
                }
            }
        } else if !was_dnd && will_be_dnd {
            // Entering DND — clear any stale queue from previous DND
            self.dnd_queue.clear();
        }
    }

    /// Dispatch a payload, suppressing non-warnings during DND phases.
    pub fn update(&mut self, payload: OverlayPayload) {
        let in_dnd = self.settings.is_dnd_phase(self.current_phase_str());

        // A terminal warning can bypass DND before its wait reaches the
        // bridge. Retire queued copies too, even if settings changed mid-phase.
        let mut clear_wait = false;
        if let OverlayPayload::Subtitle {
            trace_id: Some(key),
            text,
            ..
        } = &payload
        {
            if key.starts_with("rio-wait:") {
                clear_wait = text.is_empty();
                if clear_wait || is_warning_payload(&payload) {
                    self.dnd_queue.retain(|queued| {
                        !matches!(queued,
                        OverlayPayload::Subtitle { trace_id: Some(id), .. } if id == key)
                    });
                }
            }
        }
        if in_dnd && !clear_wait && !is_warning_payload(&payload) {
            // Queue with overflow: drop oldest when at capacity
            if self.dnd_queue.len() >= DND_QUEUE_CAP {
                self.dnd_queue.pop_front();
                log::debug!("[VrOverlay] DND queue full; dropping oldest payload");
            }
            self.dnd_queue.push_back(payload);
        } else if let Some(bridge) = &mut self.bridge {
            bridge.update(payload);
        }
    }

    pub fn update_settings(&mut self, settings: VrSettings) {
        self.settings = settings.clone();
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

    /// Returns health status of the VR overlay system.
    pub fn health_status(&mut self) -> VrHealthStatus {
        match &mut self.bridge {
            Some(bridge) => bridge.health_status(),
            None => VrHealthStatus::default(),
        }
    }

    fn current_phase_str(&self) -> &str {
        phase_str(self.current_phase)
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

#[cfg(test)]
mod dnd_tests {
    use super::*;
    use kiki_core::contracts::{OverlayPayload, OverlaySeverity};

    fn make_info_payload(text: &str) -> OverlayPayload {
        OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: text.to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        }
    }

    fn make_warning_payload(text: &str) -> OverlayPayload {
        OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: text.to_string(),
            severity: Some(OverlaySeverity::Warning),
            trace_id: None,
        }
    }

    /// Build a VrOverlay with bridge disabled but DND configured.
    fn make_overlay_with_dnd(dnd_phases: Vec<String>) -> VrOverlay {
        let settings = VrSettings {
            dnd_phases,
            ..VrSettings::default()
        };
        VrOverlay {
            bridge: None,
            settings,
            current_phase: FlightPhase::Startup,
            dnd_queue: VecDeque::new(),
        }
    }

    #[test]
    fn radio_delivery_dnd_clears_visible_wait_and_never_replays_after_warning() {
        use kiki_vr_compositor::atlas::{Atlas, HeadlessAtlasRenderer};
        use kiki_vr_compositor::publisher::NullPublisher;
        let mut overlay = make_overlay_with_dnd(vec!["Approach".into()]);
        overlay.settings.subtitle.max_stack = 3;
        overlay.settings.subtitle.dismiss_ms = 0;
        let atlas = Atlas::with_renderer(Box::new(HeadlessAtlasRenderer)).unwrap();
        overlay.bridge = Some(
            VrBridge::with_components(Box::new(NullPublisher), atlas, &overlay.settings).unwrap(),
        );
        let radio = |text: &str, severity| OverlayPayload::Subtitle {
            version: "1".into(),
            text: text.into(),
            severity: Some(severity),
            trace_id: Some("rio-wait:old".into()),
        };
        overlay.update(radio("Processing", OverlaySeverity::Info));
        assert_eq!(overlay.bridge.as_ref().unwrap().total_widgets(), 1);
        overlay.update_phase(FlightPhase::Approach);
        overlay.update(radio("", OverlaySeverity::Info));
        assert_eq!(overlay.bridge.as_ref().unwrap().total_widgets(), 0);
        overlay.update(radio("Processing", OverlaySeverity::Info));
        overlay.update(radio("Failed", OverlaySeverity::Warning));
        assert_eq!(overlay.bridge.as_ref().unwrap().total_widgets(), 1);
        overlay.update_phase(FlightPhase::Enroute);
        assert_eq!(overlay.bridge.as_ref().unwrap().total_widgets(), 1);
    }

    #[test]
    fn radio_delivery_dnd_discards_only_terminated_waits_without_replaying_clears() {
        let radio = |id: &str, text: &str, severity| OverlayPayload::Subtitle {
            version: "1".into(),
            text: text.into(),
            severity: Some(severity),
            trace_id: Some(format!("rio-wait:{id}")),
        };
        for terminal in [
            radio("old", "Failed", OverlaySeverity::Warning),
            radio("old", "", OverlaySeverity::Info),
        ] {
            let mut overlay = make_overlay_with_dnd(vec!["Approach".into()]);
            overlay.update_phase(FlightPhase::Approach);
            overlay.update(make_info_payload("First"));
            overlay.update(radio("old", "Processing", OverlaySeverity::Info));
            overlay.update(radio("old", "Delayed", OverlaySeverity::Info));
            overlay.update(radio("new", "New", OverlaySeverity::Info));
            overlay.update(terminal);
            assert_eq!(overlay.dnd_queue.len(), 2);
            for i in 2..DND_QUEUE_CAP {
                overlay.update(make_info_payload(&i.to_string()));
            }
            overlay.update(radio("old", "", OverlaySeverity::Info));
            let texts: Vec<_> = overlay
                .dnd_queue
                .iter()
                .map(|payload| {
                    let OverlayPayload::Subtitle { text, .. } = payload else {
                        panic!("subtitle")
                    };
                    text.as_str()
                })
                .collect();
            assert_eq!(texts.len(), DND_QUEUE_CAP);
            assert_eq!(&texts[..2], &["First", "New"]);
            assert!(!texts.contains(&"Processing") && !texts.contains(&"Delayed"));
            overlay.update_phase(FlightPhase::Enroute);
            assert!(overlay.dnd_queue.is_empty());
        }
    }

    #[test]
    fn dnd_queues_non_warning_during_approach() {
        let mut overlay = make_overlay_with_dnd(vec!["Approach".to_string()]);
        overlay.update_phase(FlightPhase::Approach);

        overlay.update(make_info_payload("queued message"));
        assert_eq!(overlay.dnd_queue.len(), 1);
    }

    #[test]
    fn warnings_bypass_dnd_queue() {
        let mut overlay = make_overlay_with_dnd(vec!["Approach".to_string()]);
        overlay.update_phase(FlightPhase::Approach);

        overlay.update(make_warning_payload("urgent warning"));
        // Warning bypasses queue — queue stays empty
        assert_eq!(overlay.dnd_queue.len(), 0);
    }

    #[test]
    fn queue_replays_on_phase_exit() {
        let mut overlay = make_overlay_with_dnd(vec!["Approach".to_string()]);
        overlay.update_phase(FlightPhase::Approach);
        overlay.update(make_info_payload("msg1"));
        overlay.update(make_info_payload("msg2"));
        assert_eq!(overlay.dnd_queue.len(), 2);

        // Transition out of DND phase — queue should drain
        overlay.update_phase(FlightPhase::Enroute);
        assert_eq!(overlay.dnd_queue.len(), 0);
    }

    #[test]
    fn overflow_drops_oldest() {
        let mut overlay = make_overlay_with_dnd(vec!["Approach".to_string()]);
        overlay.update_phase(FlightPhase::Approach);

        // Fill beyond cap
        for i in 0..=DND_QUEUE_CAP {
            overlay.update(make_info_payload(&format!("msg{i}")));
        }
        // Queue stays at cap
        assert_eq!(overlay.dnd_queue.len(), DND_QUEUE_CAP);
        // Oldest (msg0) was dropped; front is now msg1
        if let Some(OverlayPayload::Subtitle { text, .. }) = overlay.dnd_queue.front() {
            assert_eq!(text, "msg1");
        } else {
            panic!("unexpected front payload");
        }
    }

    #[test]
    fn non_dnd_phase_passes_through() {
        let mut overlay = make_overlay_with_dnd(vec!["Approach".to_string()]);
        // Startup is not a DND phase
        overlay.update(make_info_payload("pass-through"));
        assert_eq!(overlay.dnd_queue.len(), 0);
    }

    #[test]
    fn entering_dnd_clears_stale_queue() {
        let mut overlay =
            make_overlay_with_dnd(vec!["Approach".to_string(), "Landing".to_string()]);
        // Manually put something stale in queue (simulating leftover)
        overlay.dnd_queue.push_back(make_info_payload("stale"));

        // Entering DND from non-DND clears queue
        overlay.update_phase(FlightPhase::Approach);
        assert_eq!(overlay.dnd_queue.len(), 0);
    }
}
