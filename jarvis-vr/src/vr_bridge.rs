//! VR bridge for translating OverlayPayload to VR widgets.
//!
//! Provides a bridge between the Core's overlay events and the VR compositor,
//! translating OverlayPayload variants into VrWidget instances and publishing
//! them to shared memory for consumption by the VR overlay renderer.
//!
//! ## Multi-widget state management
//!
//! Each widget kind (subtitle, comms-card, checklist) occupies a **zone** on
//! the 3×3 anchor grid.  Zones maintain a FIFO stack of active widgets:
//!
//! - **FIFO eviction**: when a zone reaches `max_stack`, the oldest widget is
//!   silently dropped.
//! - **Auto-dismiss**: `tick()` removes widgets whose `Instant::elapsed()` ≥
//!   `dismiss_ms` (0 = sticky / never).
//! - **Full re-render**: every mutation clears the atlas and re-renders all
//!   active widgets, producing a fresh layout descriptor.
//! - **Global cap**: at most [`MAX_WIDGETS`] widgets may exist across all zones.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use naval_aviation_core::contracts::{
    ChecklistStatus, OverlayPayload, OverlaySeverity, OverlayStatus,
};
use vr_compositor::{
    atlas::{Atlas, AtlasError, AtlasRect},
    layout::CylinderConfig,
    protocol::{LayoutDescriptor, WidgetEntry},
    publisher::OverlayPublisher,
    theme::{StyleConfig, ThemePreset},
    widgets::{
        ChecklistStatus as VrChecklistStatus, CommsStatus, Severity, VrWidget,
        WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD, WIDGET_KIND_SUBTITLE,
    },
    zone_layout::{compute_zone_placements, AnchorZone},
};

#[cfg(windows)]
use vr_compositor::shmem::{ShmProducer, DEFAULT_SHM_NAME};

use crate::vr_settings::{VrSettings, ZoneConfig};

/// Hard ceiling matching `protocol::MAX_WIDGETS`.
const MAX_WIDGETS: usize = vr_compositor::protocol::MAX_WIDGETS;

/// Default spacing between stacked widgets (metres).
const ZONE_SPACING_M: f32 = 0.02;

// ── Zone state ──────────────────────────────────────────────────────

/// Per-zone FIFO buffer of `(widget, insertion_time)`.
#[derive(Debug)]
struct ZoneState {
    widgets: VecDeque<(VrWidget, Instant)>,
    zone_cfg: ZoneConfig,
    anchor: AnchorZone,
}

impl ZoneState {
    fn new(zone_cfg: ZoneConfig) -> Self {
        let anchor = AnchorZone::from_settings_str(&zone_cfg.anchor);
        Self {
            widgets: VecDeque::with_capacity(zone_cfg.max_stack as usize),
            zone_cfg,
            anchor,
        }
    }

    /// Push a widget, evicting the oldest if at capacity.
    /// Returns `true` if a widget was evicted.
    fn push(&mut self, widget: VrWidget, now: Instant) -> bool {
        let evicted = if self.widgets.len() >= self.zone_cfg.max_stack as usize {
            self.widgets.pop_front();
            true
        } else {
            false
        };
        self.widgets.push_back((widget, now));
        evicted
    }

    /// Remove widgets whose elapsed time exceeds `dismiss_ms`.
    /// Returns the number of expired widgets removed.
    fn expire(&mut self, now: Instant) -> usize {
        if self.zone_cfg.dismiss_ms == 0 {
            return 0; // sticky — never auto-dismiss
        }
        let ttl = Duration::from_millis(u64::from(self.zone_cfg.dismiss_ms));
        let before = self.widgets.len();
        self.widgets
            .retain(|(_, inserted)| now.duration_since(*inserted) < ttl);
        before - self.widgets.len()
    }

    fn len(&self) -> usize {
        self.widgets.len()
    }

    fn is_enabled(&self) -> bool {
        self.zone_cfg.enabled
    }
}

// ── VrBridge ────────────────────────────────────────────────────────

/// VR bridge that translates OverlayPayload to VR widgets.
pub struct VrBridge {
    publisher: Box<dyn OverlayPublisher>,
    atlas: Atlas,
    cylinder_config: CylinderConfig,
    style: StyleConfig,
    safe_zone_deg: f32,
    last_payload_time: Option<Instant>,

    subtitle_zone: ZoneState,
    comms_zone: ZoneState,
    checklist_zone: ZoneState,
}

impl VrBridge {
    /// Initialize the VR bridge with shared memory, atlas, and layout engine.
    ///
    /// # Errors
    /// Returns an error if shared memory creation or atlas initialization fails.
    #[cfg(windows)]
    pub fn new() -> Result<Self, VrBridgeError> {
        Self::with_settings(&VrSettings::default())
    }

    /// Initialize with explicit [`VrSettings`].
    #[cfg(windows)]
    pub fn with_settings(settings: &VrSettings) -> Result<Self, VrBridgeError> {
        let publisher = Box::new(
            ShmProducer::new(DEFAULT_SHM_NAME).map_err(VrBridgeError::SharedMemory)?,
        );
        let atlas = Atlas::new().map_err(VrBridgeError::Atlas)?;
        Self::with_components(publisher, atlas, settings)
    }

    /// Platform-independent constructor for tests and non-Windows use.
    pub fn with_components(
        publisher: Box<dyn OverlayPublisher>,
        atlas: Atlas,
        settings: &VrSettings,
    ) -> Result<Self, VrBridgeError> {
        let cylinder_config = CylinderConfig {
            radius_m: settings.cylinder_radius_m,
            center_yaw: 0.0,
            vertical_offset_m: settings.cylinder_vertical_offset_m,
        };

        let preset = ThemePreset::from_settings_str(&settings.theme_preset);
        let style = preset.base_config();

        Ok(Self {
            publisher,
            atlas,
            cylinder_config,
            style,
            safe_zone_deg: settings.safe_zone_deg,
            last_payload_time: None,
            subtitle_zone: ZoneState::new(settings.subtitle.clone()),
            comms_zone: ZoneState::new(settings.comms_card.clone()),
            checklist_zone: ZoneState::new(settings.checklist.clone()),
        })
    }

    pub fn update_settings(&mut self, settings: &VrSettings) {
        let start = std::time::Instant::now();

        self.cylinder_config = CylinderConfig {
            radius_m: settings.cylinder_radius_m,
            center_yaw: 0.0,
            vertical_offset_m: settings.cylinder_vertical_offset_m,
        };
        let preset = ThemePreset::from_settings_str(&settings.theme_preset);
        self.style = preset.base_config();
        self.safe_zone_deg = settings.safe_zone_deg;

        self.subtitle_zone = ZoneState::new(settings.subtitle.clone());
        self.comms_zone = ZoneState::new(settings.comms_card.clone());
        self.checklist_zone = ZoneState::new(settings.checklist.clone());

        // When DCS is offline, populate zones with mock data for preview
        if self.is_dcs_offline() {
            let now = Instant::now();
            for payload in crate::mock_data::mock_widgets() {
                let widget = payload_to_widget(payload);
                match &widget {
                    VrWidget::Subtitle { .. } if self.subtitle_zone.is_enabled() => {
                        self.enforce_global_cap();
                        self.subtitle_zone.push(widget, now);
                    }
                    VrWidget::CommsCard { .. } if self.comms_zone.is_enabled() => {
                        self.enforce_global_cap();
                        self.comms_zone.push(widget, now);
                    }
                    VrWidget::Checklist { .. } if self.checklist_zone.is_enabled() => {
                        self.enforce_global_cap();
                        self.checklist_zone.push(widget, now);
                    }
                    _ => {}
                }
            }
        }

        self.full_render();

        log::debug!(
            "[VrBridge] settings update: atlas rebuilt in {}ms",
            start.elapsed().as_millis()
        );
    }

    /// Update the VR overlay with a new payload.
    ///
    /// Translates the payload to a VrWidget, pushes it into the appropriate
    /// zone (with FIFO eviction), then performs a full re-render.
    pub fn update(&mut self, payload: OverlayPayload) {
        self.last_payload_time = Some(Instant::now());
        let widget = payload_to_widget(payload);
        let now = Instant::now();

        // Determine target zone and push
        match &widget {
            VrWidget::Subtitle { .. } => {
                if !self.subtitle_zone.is_enabled() {
                    return;
                }
                self.enforce_global_cap();
                self.subtitle_zone.push(widget, now);
            }
            VrWidget::CommsCard { .. } => {
                if !self.comms_zone.is_enabled() {
                    return;
                }
                self.enforce_global_cap();
                self.comms_zone.push(widget, now);
            }
            VrWidget::Checklist { .. } => {
                if !self.checklist_zone.is_enabled() {
                    return;
                }
                self.enforce_global_cap();
                self.checklist_zone.push(widget, now);
            }
        }

        self.full_render();
    }

    /// Tick auto-dismiss timers.  Call periodically (e.g. every 250 ms).
    ///
    /// Returns `true` if any widget was removed (and a re-render occurred).
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        let removed = self.subtitle_zone.expire(now)
            + self.comms_zone.expire(now)
            + self.checklist_zone.expire(now);

        if removed > 0 {
            self.full_render();
            true
        } else {
            false
        }
    }

    /// Total number of active widgets across all zones.
    pub fn total_widgets(&self) -> usize {
        self.subtitle_zone.len() + self.comms_zone.len() + self.checklist_zone.len()
    }

    // ── internals ───────────────────────────────────────────────────

    /// Returns `true` when no real DCS payloads have arrived recently.
    ///
    /// "Offline" means either no payload was ever received, or the last
    /// one arrived more than 5 seconds ago.
    fn is_dcs_offline(&self) -> bool {
        match self.last_payload_time {
            None => true,
            Some(t) => t.elapsed() > Duration::from_secs(5),
        }
    }

    /// Enforce the global `MAX_WIDGETS` cap by evicting oldest widgets from
    /// the largest zone until we're under the limit.
    fn enforce_global_cap(&mut self) {
        while self.total_widgets() >= MAX_WIDGETS {
            // Evict from the zone with the most widgets
            let s = self.subtitle_zone.len();
            let c = self.comms_zone.len();
            let k = self.checklist_zone.len();

            if s >= c && s >= k && s > 0 {
                self.subtitle_zone.widgets.pop_front();
            } else if c >= k && c > 0 {
                self.comms_zone.widgets.pop_front();
            } else if k > 0 {
                self.checklist_zone.widgets.pop_front();
            } else {
                break; // All zones exhausted; remaining capacity unused.
            }
        }
    }

    /// Clear the atlas, re-render every active widget, compute zone-based
    /// layout, and publish to shared memory.
    fn full_render(&mut self) {
        self.atlas.clear();

        // Collect widget refs + zone metadata without borrowing &mut self
        let mut render_plan: Vec<(AnchorZone, usize, usize, u8, ZoneConfig)> = Vec::new();
        //                        anchor,   zone_idx, widget_idx, kind, cfg_clone

        let zones: [&ZoneState; 3] = [&self.subtitle_zone, &self.comms_zone, &self.checklist_zone];

        for (zi, zone_state) in zones.iter().enumerate() {
            if !zone_state.is_enabled() {
                continue;
            }
            for (wi, (widget, _)) in zone_state.widgets.iter().enumerate() {
                render_plan.push((
                    zone_state.anchor,
                    zi,
                    wi,
                    widget_kind(widget),
                    zone_state.zone_cfg.clone(),
                ));
            }
        }

        // Render each widget to the atlas
        let mut rendered: Vec<(AnchorZone, AtlasRect, u8, ZoneConfig)> = Vec::new();

        for (anchor, zi, wi, kind, cfg) in &render_plan {
            let zone_ref = match zi {
                0 => &self.subtitle_zone,
                1 => &self.comms_zone,
                _ => &self.checklist_zone,
            };
            let (widget, _) = &zone_ref.widgets[*wi];
            let rect = render_widget_to_atlas(&mut self.atlas, widget, &self.style);
            if rect.is_empty() {
                eprintln!("[VrBridge] Widget rendering failed (atlas full or zero-size)");
                continue;
            }
            rendered.push((*anchor, rect, *kind, cfg.clone()));
        }

        if rendered.is_empty() {
            let atlas_header = self.atlas.header();
            self.publisher
                .write_atlas(self.atlas.pixels(), &atlas_header);
            self.publisher.write_layout(&LayoutDescriptor::default());
            self.publisher.update_heartbeat();
            return;
        }

        let placement_input: Vec<(AnchorZone, f32, f32)> = rendered
            .iter()
            .map(|(anchor, _rect, _kind, cfg)| (*anchor, cfg.width_m, cfg.depth_m))
            .collect();

        let placements = compute_zone_placements(
            &placement_input,
            self.safe_zone_deg,
            &self.cylinder_config,
            ZONE_SPACING_M,
        );

        let atlas_header = self.atlas.header();
        let atlas_width = atlas_header.width as f32;
        let atlas_height = atlas_header.height as f32;

        let mut layout = LayoutDescriptor {
            cylinder_radius_m: self.cylinder_config.radius_m,
            ..Default::default()
        };
        let count = rendered.len().min(MAX_WIDGETS);
        layout.widget_count = count as u32;

        for i in 0..count {
            let (_anchor, rect, kind, cfg) = &rendered[i];
            let placement = &placements[i];

            let uv_rect = [
                rect.x as f32 / atlas_width,
                rect.y as f32 / atlas_height,
                (rect.x + rect.width) as f32 / atlas_width,
                (rect.y + rect.height) as f32 / atlas_height,
            ];

            layout.widgets[i] = WidgetEntry {
                source: 0,
                uv_rect,
                cylinder_placement: [
                    placement.yaw_rad,
                    placement.height_m,
                    placement.width_m,
                    placement.depth_m,
                ],
                slice_count: cfg.slice_count,
                widget_kind: *kind,
                visibility: 1,
                reserved: 0,
            };
        }

        self.publisher
            .write_atlas(self.atlas.pixels(), &atlas_header);
        self.publisher.write_layout(&layout);
        self.publisher.update_heartbeat();
    }
}

fn render_widget_to_atlas(atlas: &mut Atlas, widget: &VrWidget, style: &StyleConfig) -> AtlasRect {
    match widget {
        VrWidget::Subtitle { text, severity } => {
            atlas.render_subtitle_styled(text, *severity, style)
        }
        VrWidget::CommsCard {
            recipient,
            intent,
            status,
            corrected_line,
            blocked_reason,
        } => atlas.render_comms_card_styled(
            recipient,
            intent,
            *status,
            corrected_line.as_deref(),
            blocked_reason.as_deref(),
            style,
        ),
        VrWidget::Checklist {
            title,
            status,
            current_step,
            next_step,
        } => {
            atlas.render_checklist_styled(title, *status, current_step, next_step.as_deref(), style)
        }
    }
}

/// Error type for VR bridge operations.
#[derive(Debug)]
pub enum VrBridgeError {
    SharedMemory(std::io::Error),
    Atlas(AtlasError),
}

impl std::fmt::Display for VrBridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            VrBridgeError::SharedMemory(e) => write!(f, "Shared memory error: {}", e),
            VrBridgeError::Atlas(e) => write!(f, "Atlas error: {:?}", e),
        }
    }
}

impl std::error::Error for VrBridgeError {}

// ── Conversion helpers ──────────────────────────────────────────────

fn payload_to_widget(payload: OverlayPayload) -> VrWidget {
    match payload {
        OverlayPayload::Subtitle { text, severity, .. } => VrWidget::Subtitle {
            text,
            severity: severity.map(severity_to_vr).unwrap_or(Severity::Info),
        },
        OverlayPayload::CommsCard {
            recipient,
            intent,
            status,
            corrected_line,
            blocked_reason,
            ..
        } => VrWidget::CommsCard {
            recipient,
            intent,
            status: status_to_vr(status),
            corrected_line,
            blocked_reason,
        },
        OverlayPayload::Checklist {
            title,
            status,
            current_step,
            next_step,
            ..
        } => VrWidget::Checklist {
            title,
            status: checklist_status_to_vr(status),
            current_step,
            next_step,
        },
    }
}

fn severity_to_vr(severity: OverlaySeverity) -> Severity {
    match severity {
        OverlaySeverity::Info => Severity::Info,
        OverlaySeverity::Warning => Severity::Warning,
        OverlaySeverity::Error => Severity::Error,
    }
}

fn status_to_vr(status: OverlayStatus) -> CommsStatus {
    match status {
        OverlayStatus::Executed => CommsStatus::Executed,
        OverlayStatus::Blocked => CommsStatus::Blocked,
    }
}

fn checklist_status_to_vr(status: ChecklistStatus) -> VrChecklistStatus {
    match status {
        ChecklistStatus::Active => VrChecklistStatus::Active,
        ChecklistStatus::Completed => VrChecklistStatus::Completed,
        ChecklistStatus::Aborted => VrChecklistStatus::Aborted,
    }
}

fn widget_kind(widget: &VrWidget) -> u8 {
    match widget {
        VrWidget::Subtitle { .. } => WIDGET_KIND_SUBTITLE,
        VrWidget::CommsCard { .. } => WIDGET_KIND_COMMS_CARD,
        VrWidget::Checklist { .. } => WIDGET_KIND_CHECKLIST,
    }
}

// ── Tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use vr_compositor::atlas::HeadlessAtlasRenderer;
    use vr_compositor::publisher::NullPublisher;

    /// Create a headless VrBridge for testing (works on all platforms).
    fn test_bridge(settings: &VrSettings) -> VrBridge {
        let atlas = Atlas::with_renderer(Box::new(HeadlessAtlasRenderer))
            .expect("headless atlas should initialize");
        VrBridge::with_components(Box::new(NullPublisher), atlas, settings)
            .expect("test VrBridge creation failed")
    }

    // ── payload → widget conversion ─────────────────────────────────

    #[test]
    fn overlay_payload_subtitle_to_vr_widget() {
        let payload = OverlayPayload::Subtitle {
            version: "1.0".to_string(),
            text: "Test message".to_string(),
            severity: Some(OverlaySeverity::Warning),
            trace_id: None,
        };

        let widget = payload_to_widget(payload);

        match widget {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "Test message");
                assert_eq!(severity, Severity::Warning);
            }
            _ => panic!("Expected Subtitle variant"),
        }
    }

    #[test]
    fn overlay_payload_comms_card_to_vr_widget() {
        let payload = OverlayPayload::CommsCard {
            version: "1.0".to_string(),
            recipient: "Tower".to_string(),
            intent: "request_landing".to_string(),
            status: OverlayStatus::Executed,
            corrected_line: Some("Tower, Tomcat 101, request landing".to_string()),
            blocked_reason: None,
            trace_id: None,
        };

        let widget = payload_to_widget(payload);

        match widget {
            VrWidget::CommsCard {
                recipient,
                intent,
                status,
                corrected_line,
                blocked_reason,
            } => {
                assert_eq!(recipient, "Tower");
                assert_eq!(intent, "request_landing");
                assert_eq!(status, CommsStatus::Executed);
                assert_eq!(
                    corrected_line,
                    Some("Tower, Tomcat 101, request landing".to_string())
                );
                assert_eq!(blocked_reason, None);
            }
            _ => panic!("Expected CommsCard variant"),
        }
    }

    #[test]
    fn overlay_payload_checklist_to_vr_widget() {
        let payload = OverlayPayload::Checklist {
            version: "1.0".to_string(),
            title: "Startup".to_string(),
            status: ChecklistStatus::Active,
            current_step: "Battery switch ON".to_string(),
            next_step: Some("Generator switches ON".to_string()),
            trace_id: None,
        };

        let widget = payload_to_widget(payload);

        match widget {
            VrWidget::Checklist {
                title,
                status,
                current_step,
                next_step,
            } => {
                assert_eq!(title, "Startup");
                assert_eq!(status, VrChecklistStatus::Active);
                assert_eq!(current_step, "Battery switch ON");
                assert_eq!(next_step, Some("Generator switches ON".to_string()));
            }
            _ => panic!("Expected Checklist variant"),
        }
    }

    #[test]
    fn severity_mapping_is_correct() {
        assert_eq!(severity_to_vr(OverlaySeverity::Info), Severity::Info);
        assert_eq!(severity_to_vr(OverlaySeverity::Warning), Severity::Warning);
        assert_eq!(severity_to_vr(OverlaySeverity::Error), Severity::Error);
    }

    #[test]
    fn status_mapping_is_correct() {
        assert_eq!(status_to_vr(OverlayStatus::Executed), CommsStatus::Executed);
        assert_eq!(status_to_vr(OverlayStatus::Blocked), CommsStatus::Blocked);
    }

    #[test]
    fn checklist_status_mapping_is_correct() {
        assert_eq!(
            checklist_status_to_vr(ChecklistStatus::Active),
            VrChecklistStatus::Active
        );
        assert_eq!(
            checklist_status_to_vr(ChecklistStatus::Completed),
            VrChecklistStatus::Completed
        );
        assert_eq!(
            checklist_status_to_vr(ChecklistStatus::Aborted),
            VrChecklistStatus::Aborted
        );
    }

    // ── ZoneState unit tests ────────────────────────────────────────

    fn make_subtitle(text: &str) -> VrWidget {
        VrWidget::Subtitle {
            text: text.to_string(),
            severity: Severity::Info,
        }
    }

    fn make_subtitle_payload(text: &str) -> OverlayPayload {
        OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: text.to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        }
    }

    fn make_comms(recipient: &str) -> VrWidget {
        VrWidget::CommsCard {
            recipient: recipient.to_string(),
            intent: "test".to_string(),
            status: CommsStatus::Executed,
            corrected_line: None,
            blocked_reason: None,
        }
    }

    fn make_checklist(title: &str) -> VrWidget {
        VrWidget::Checklist {
            title: title.to_string(),
            status: VrChecklistStatus::Active,
            current_step: "step".to_string(),
            next_step: None,
        }
    }

    #[test]
    fn zone_fifo_eviction() {
        let cfg = ZoneConfig {
            enabled: true,
            anchor: "bottom-center".to_string(),
            max_stack: 2,
            dismiss_ms: 0,
            width_m: 1.0,
            depth_m: 0.2,
            slice_count: 8,
        };
        let mut zone = ZoneState::new(cfg);
        let now = Instant::now();

        assert!(!zone.push(make_subtitle("a"), now));
        assert!(!zone.push(make_subtitle("b"), now));
        assert_eq!(zone.len(), 2);

        // Third push evicts oldest ("a")
        assert!(zone.push(make_subtitle("c"), now));
        assert_eq!(zone.len(), 2);

        // Verify FIFO order: "b" is front, "c" is back
        match &zone.widgets.front().unwrap().0 {
            VrWidget::Subtitle { text, .. } => assert_eq!(text, "b"),
            _ => panic!("expected subtitle"),
        }
        match &zone.widgets.back().unwrap().0 {
            VrWidget::Subtitle { text, .. } => assert_eq!(text, "c"),
            _ => panic!("expected subtitle"),
        }
    }

    #[test]
    fn zone_auto_dismiss() {
        let cfg = ZoneConfig {
            enabled: true,
            anchor: "bottom-center".to_string(),
            max_stack: 4,
            dismiss_ms: 100, // 100ms TTL
            width_m: 1.0,
            depth_m: 0.2,
            slice_count: 8,
        };
        let mut zone = ZoneState::new(cfg);

        let t0 = Instant::now();
        zone.push(make_subtitle("old"), t0);
        // Simulate 200ms later
        let t1 = t0 + Duration::from_millis(200);
        zone.push(make_subtitle("new"), t1);

        // Expire at t1 — "old" (inserted at t0) has elapsed 200ms > 100ms
        let removed = zone.expire(t1);
        assert_eq!(removed, 1);
        assert_eq!(zone.len(), 1);

        match &zone.widgets.front().unwrap().0 {
            VrWidget::Subtitle { text, .. } => assert_eq!(text, "new"),
            _ => panic!("expected subtitle"),
        }
    }

    #[test]
    fn zone_sticky_never_expires() {
        let cfg = ZoneConfig {
            enabled: true,
            anchor: "middle-right".to_string(),
            max_stack: 1,
            dismiss_ms: 0, // sticky
            width_m: 1.0,
            depth_m: 0.3,
            slice_count: 8,
        };
        let mut zone = ZoneState::new(cfg);
        let t0 = Instant::now();
        zone.push(make_checklist("startup"), t0);

        // Even far in the future, sticky widgets don't expire
        let removed = zone.expire(t0 + Duration::from_secs(3600));
        assert_eq!(removed, 0);
        assert_eq!(zone.len(), 1);
    }

    #[test]
    fn global_max_widgets_enforced() {
        // Test enforce_global_cap logic directly on ZoneState collections.
        let big_cfg = |anchor: &str| ZoneConfig {
            enabled: true,
            anchor: anchor.to_string(),
            max_stack: MAX_WIDGETS as u8,
            dismiss_ms: 0,
            width_m: 0.5,
            depth_m: 0.15,
            slice_count: 8,
        };

        let mut subtitle_zone = ZoneState::new(big_cfg("bottom-center"));
        let mut comms_zone = ZoneState::new(big_cfg("bottom-left"));
        let checklist_zone = ZoneState::new(big_cfg("middle-right"));

        let now = Instant::now();

        // Fill subtitle with 20 widgets
        for i in 0..20 {
            subtitle_zone.push(make_subtitle(&format!("s{i}")), now);
        }
        // Fill comms with 12 widgets → total = 32 = MAX_WIDGETS
        for i in 0..12 {
            comms_zone.push(make_comms(&format!("c{i}")), now);
        }

        let total = subtitle_zone.len() + comms_zone.len() + checklist_zone.len();
        assert_eq!(total, 32);

        // Simulate enforce_global_cap: evict from largest zone
        while subtitle_zone.len() + comms_zone.len() + checklist_zone.len() >= MAX_WIDGETS {
            let s = subtitle_zone.len();
            let c = comms_zone.len();
            let k = checklist_zone.len();

            if s >= c && s >= k && s > 0 {
                subtitle_zone.widgets.pop_front();
            } else if c >= k && c > 0 {
                comms_zone.widgets.pop_front();
            } else {
                break;
            }
        }

        let total_after = subtitle_zone.len() + comms_zone.len() + checklist_zone.len();
        assert!(
            total_after < MAX_WIDGETS,
            "total {total_after} should be < {MAX_WIDGETS}"
        );
        // Evicted from subtitle (largest: 20 > 12)
        assert_eq!(subtitle_zone.len(), 19);
        assert_eq!(comms_zone.len(), 12);
    }

    #[test]
    fn fifo_eviction_preserves_order() {
        let cfg = ZoneConfig {
            enabled: true,
            anchor: "bottom-left".to_string(),
            max_stack: 3,
            dismiss_ms: 0,
            width_m: 0.95,
            depth_m: 0.34,
            slice_count: 8,
        };
        let mut zone = ZoneState::new(cfg);
        let now = Instant::now();

        // Fill to capacity
        zone.push(make_comms("alpha"), now);
        zone.push(make_comms("bravo"), now);
        zone.push(make_comms("charlie"), now);
        assert_eq!(zone.len(), 3);

        // Push 2 more — evicts alpha then bravo
        zone.push(make_comms("delta"), now);
        zone.push(make_comms("echo"), now);
        assert_eq!(zone.len(), 3);

        // Remaining should be: charlie, delta, echo
        let names: Vec<&str> = zone
            .widgets
            .iter()
            .map(|(w, _)| match w {
                VrWidget::CommsCard { recipient, .. } => recipient.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(names, vec!["charlie", "delta", "echo"]);
    }

    #[test]
    fn disabled_zone_skipped() {
        let cfg = ZoneConfig {
            enabled: false,
            anchor: "bottom-center".to_string(),
            max_stack: 2,
            dismiss_ms: 5000,
            width_m: 1.0,
            depth_m: 0.2,
            slice_count: 8,
        };
        let zone = ZoneState::new(cfg);
        assert!(!zone.is_enabled());
    }

    #[test]
    fn auto_dismiss_multiple_expired() {
        let cfg = ZoneConfig {
            enabled: true,
            anchor: "bottom-center".to_string(),
            max_stack: 5,
            dismiss_ms: 50,
            width_m: 1.0,
            depth_m: 0.2,
            slice_count: 8,
        };
        let mut zone = ZoneState::new(cfg);

        let t0 = Instant::now();
        zone.push(make_subtitle("a"), t0);
        zone.push(make_subtitle("b"), t0);
        zone.push(make_subtitle("c"), t0 + Duration::from_millis(100));

        // At t0 + 80ms: a and b expired (80ms > 50ms), c not yet
        let removed = zone.expire(t0 + Duration::from_millis(80));
        assert_eq!(removed, 2);
        assert_eq!(zone.len(), 1);

        match &zone.widgets.front().unwrap().0 {
            VrWidget::Subtitle { text, .. } => assert_eq!(text, "c"),
            _ => panic!("expected subtitle"),
        }
    }

    #[test]
    fn vr_bridge_cylinder_radius_flows_through_layout() {
        // Create VrSettings with a custom cylinder radius
        let settings = VrSettings {
            cylinder_radius_m: 2.5,
            ..VrSettings::default()
        };

        // Create VrBridge with custom settings
        let mut bridge = test_bridge(&settings);

        // Add a subtitle widget to trigger full_render
        let payload = OverlayPayload::Subtitle {
            version: "1.0".to_string(),
            text: "Test radius".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        };
        bridge.update(payload);

        // Verify that the cylinder_radius_m was set correctly in the layout
        // We can't directly inspect the layout after write_layout, but we can verify
        // the bridge's cylinder_config has the correct radius
        assert_eq!(bridge.cylinder_config.radius_m, 2.5);
    }

    #[test]
    fn vr_bridge_default_cylinder_radius() {
        // Create VrBridge with default settings
        let bridge = test_bridge(&VrSettings::default());

        // Verify default radius is 1.5 (from CylinderConfig::default())
        assert_eq!(bridge.cylinder_config.radius_m, 1.5);
    }

    // ── Mock data mode tests ────────────────────────────────────────

    #[test]
    fn update_settings_injects_mock_when_dcs_offline() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);

        // No update() called → last_payload_time is None → DCS offline
        assert!(bridge.is_dcs_offline());
        assert_eq!(bridge.total_widgets(), 0);

        bridge.update_settings(&settings);

        // mock_widgets() returns 3: Subtitle + CommsCard + Checklist
        assert_eq!(bridge.total_widgets(), 3);
        assert_eq!(bridge.subtitle_zone.len(), 1);
        assert_eq!(bridge.comms_zone.len(), 1);
        assert_eq!(bridge.checklist_zone.len(), 1);
    }

    #[test]
    fn update_settings_preserves_publisher() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);

        bridge.update(make_subtitle_payload("mark-online"));
        assert!(!bridge.is_dcs_offline());

        bridge.update_settings(&settings);
        assert_eq!(bridge.total_widgets(), 0);

        // Panics if publisher was dropped by update_settings()
        bridge.update(make_subtitle_payload("post-update"));
        assert_eq!(bridge.total_widgets(), 1);
    }

    #[test]
    fn update_settings_changes_cylinder_radius() {
        let mut settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);
        assert_eq!(bridge.cylinder_config.radius_m, 1.5);

        bridge.update(make_subtitle_payload("mark-online"));

        settings.cylinder_radius_m = 2.5;
        bridge.update_settings(&settings);
        assert_eq!(bridge.cylinder_config.radius_m, 2.5);

        bridge.update(make_subtitle_payload("post-radius"));
        assert_eq!(bridge.total_widgets(), 1);
    }

    #[test]
    fn is_dcs_offline_true_when_no_payloads() {
        let settings = VrSettings::default();
        let bridge = test_bridge(&settings);
        assert!(bridge.is_dcs_offline());
    }

    #[test]
    fn is_dcs_offline_false_after_payload() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);
        assert!(bridge.is_dcs_offline());

        let payload = OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: "Online check".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        };
        bridge.update(payload);
        assert!(!bridge.is_dcs_offline());
    }

    #[test]
    fn update_settings_preserves_real_data_when_dcs_online() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);

        // Send a real payload → marks DCS as online
        let real_payload = OverlayPayload::Subtitle {
            version: "1.0".to_string(),
            text: "Real ATC message".to_string(),
            severity: Some(OverlaySeverity::Warning),
            trace_id: None,
        };
        bridge.update(real_payload);
        assert!(!bridge.is_dcs_offline());
        assert_eq!(bridge.total_widgets(), 1);

        // update_settings rebuilds zones → real data is cleared, no mock injected
        bridge.update_settings(&settings);
        assert_eq!(bridge.total_widgets(), 0);

        // Verify no mock data was injected (zones are empty, not filled with mock)
        assert_eq!(bridge.subtitle_zone.len(), 0);
        assert_eq!(bridge.comms_zone.len(), 0);
        assert_eq!(bridge.checklist_zone.len(), 0);
    }

    // ── 4.3.4: overlay payload → VR widget conversion ───────────────────────

    /// An OverlayPayload::Subtitle sent to VrBridge::update() must produce a
    /// Subtitle widget in the subtitle zone.
    #[test]
    fn test_subtitle_payload_creates_subtitle_widget() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);

        assert_eq!(bridge.total_widgets(), 0);

        let payload = OverlayPayload::Subtitle {
            version: "0.1.0".to_string(),
            text: "[Recognizing] request refuel".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: Some("sess-001".to_string()),
        };
        bridge.update(payload);

        assert_eq!(bridge.total_widgets(), 1);
        assert_eq!(bridge.subtitle_zone.len(), 1);
        assert_eq!(bridge.comms_zone.len(), 0);

        match &bridge.subtitle_zone.widgets.front().unwrap().0 {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "[Recognizing] request refuel");
                assert_eq!(*severity, Severity::Info);
            }
            _ => panic!("expected Subtitle widget"),
        }
    }

    /// An OverlayPayload::Subtitle with Warning severity routes to Warning VR severity.
    #[test]
    fn test_subtitle_payload_warning_severity_creates_widget() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);

        let payload = OverlayPayload::Subtitle {
            version: "0.1.0".to_string(),
            text: "[No Match]".to_string(),
            severity: Some(OverlaySeverity::Warning),
            trace_id: None,
        };
        bridge.update(payload);

        assert_eq!(bridge.subtitle_zone.len(), 1);
        match &bridge.subtitle_zone.widgets.front().unwrap().0 {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "[No Match]");
                assert_eq!(*severity, Severity::Warning);
            }
            _ => panic!("expected Subtitle widget"),
        }
    }

    /// An OverlayPayload::Subtitle with Error severity routes to Error VR severity.
    #[test]
    fn test_subtitle_payload_error_severity_creates_widget() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);

        let payload = OverlayPayload::Subtitle {
            version: "0.1.0".to_string(),
            text: "[Error] mic failure".to_string(),
            severity: Some(OverlaySeverity::Error),
            trace_id: None,
        };
        bridge.update(payload);

        assert_eq!(bridge.subtitle_zone.len(), 1);
        match &bridge.subtitle_zone.widgets.front().unwrap().0 {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "[Error] mic failure");
                assert_eq!(*severity, Severity::Error);
            }
            _ => panic!("expected Subtitle widget"),
        }
    }
}
