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

/// Fade-in duration: widget ramps from near-zero to full opacity.
const FADE_IN_MS: u64 = 200;

/// Dismiss fade-out duration: widget ramps from full to zero opacity.
const DISMISS_MS: u64 = 100;

// ── Animation state ─────────────────────────────────────────────────

/// Per-widget animation state machine.
#[derive(Debug, Clone)]
enum AnimState {
    /// Fading in from near-zero opacity. Started at `start`.
    FadingIn { start: Instant },
    /// Fully visible.
    Visible,
    /// Fading out before removal. Started at `start`.
    Dismissing { start: Instant },
}

/// A widget slot holding a widget and its animation state.
#[derive(Debug)]
struct WidgetSlot {
    widget: VrWidget,
    /// Time the widget was inserted (used for auto-dismiss TTL).
    inserted_at: Instant,
    state: AnimState,
}

impl WidgetSlot {
    fn new(widget: VrWidget, now: Instant) -> Self {
        Self {
            widget,
            inserted_at: now,
            state: AnimState::FadingIn { start: now },
        }
    }

    /// Current opacity as a `u8` (0–255).
    ///
    /// - `FadingIn`: ramps 1→255 over `FADE_IN_MS`.
    ///   Returns minimum 1 (never 0 — the C++ renderer uses 0 as "skip sentinel").
    /// - `Visible`: returns 255.
    /// - `Dismissing`: ramps 255→0 over `DISMISS_MS`.
    fn opacity_u8(&self, now: Instant) -> u8 {
        match &self.state {
            AnimState::FadingIn { start } => {
                let elapsed = now.duration_since(*start).as_millis() as u64;
                let t = (elapsed as f32 / FADE_IN_MS as f32).clamp(0.0, 1.0);
                // Start at 1/255 (~0.004) so C++ never sees visibility=0.
                let opacity = (1.0 / 255.0) + t * (1.0 - 1.0 / 255.0);
                let v = (opacity * 255.0).round() as u8;
                v.max(1)
            }
            AnimState::Visible => 255,
            AnimState::Dismissing { start } => {
                let elapsed = now.duration_since(*start).as_millis() as u64;
                let t = (elapsed as f32 / DISMISS_MS as f32).clamp(0.0, 1.0);
                let opacity = 1.0 - t;
                (opacity * 255.0).round() as u8
            }
        }
    }

    /// Returns `true` if the dismiss animation has completed and the slot
    /// should be removed.
    fn is_dismiss_complete(&self, now: Instant) -> bool {
        match &self.state {
            AnimState::Dismissing { start } => {
                now.duration_since(*start) >= Duration::from_millis(DISMISS_MS)
            }
            _ => false,
        }
    }

    /// Returns `true` if any animation is still running (opacity != 255 and
    /// not yet removed).
    fn is_animating(&self, now: Instant) -> bool {
        match &self.state {
            AnimState::FadingIn { start } => {
                now.duration_since(*start) < Duration::from_millis(FADE_IN_MS)
            }
            AnimState::Visible => false,
            AnimState::Dismissing { .. } => true,
        }
    }
}

// ── Zone state ──────────────────────────────────────────────────────

/// Per-zone FIFO buffer of [`WidgetSlot`] entries.
#[derive(Debug)]
struct ZoneState {
    widgets: VecDeque<WidgetSlot>,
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
        self.widgets.push_back(WidgetSlot::new(widget, now));
        evicted
    }

    /// Transition expired (TTL-elapsed) `Visible` or `FadingIn` widgets to
    /// `Dismissing`, and remove any `Dismissing` widgets whose animation is
    /// complete.
    ///
    /// Returns `(started_dismiss, removed)` counts.
    fn expire(&mut self, now: Instant) -> (usize, usize) {
        if self.zone_cfg.dismiss_ms == 0 {
            return (0, 0); // sticky — never auto-dismiss
        }
        let ttl = Duration::from_millis(u64::from(self.zone_cfg.dismiss_ms));

        let mut started_dismiss = 0usize;
        for slot in &mut self.widgets {
            if matches!(slot.state, AnimState::Visible | AnimState::FadingIn { .. })
                && now.duration_since(slot.inserted_at) >= ttl
            {
                slot.state = AnimState::Dismissing { start: now };
                started_dismiss += 1;
            }
        }

        let before = self.widgets.len();
        self.widgets
            .retain(|slot| !slot.is_dismiss_complete(now));
        let removed = before - self.widgets.len();

        (started_dismiss, removed)
    }

    /// Advance FadingIn → Visible transitions. Returns number transitioned.
    fn advance_fade_in(&mut self, now: Instant) -> usize {
        let mut count = 0usize;
        for slot in &mut self.widgets {
            if let AnimState::FadingIn { start } = slot.state {
                if now.duration_since(start) >= Duration::from_millis(FADE_IN_MS) {
                    slot.state = AnimState::Visible;
                    count += 1;
                }
            }
        }
        count
    }

    /// Returns `true` if any widget in this zone has an active animation.
    fn has_active_animation(&self, now: Instant) -> bool {
        self.widgets.iter().any(|s| s.is_animating(now))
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
    /// Last full layout — used by `update_layout_only()` to patch visibility.
    last_layout: LayoutDescriptor,
    /// Tracks the last-seen consumer heartbeat for change-detection liveness.
    last_consumer_hb: u64,
    /// When the consumer heartbeat was last observed to change.
    consumer_hb_changed_at: Option<Instant>,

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
        let style = preset
            .base_config()
            .with_overrides(&settings.style_overrides.to_style_overrides());

        Ok(Self {
            publisher,
            atlas,
            cylinder_config,
            style,
            safe_zone_deg: settings.safe_zone_deg,
            last_payload_time: None,
            last_layout: LayoutDescriptor::default(),
            last_consumer_hb: 0,
            consumer_hb_changed_at: None,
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
        self.style = preset
            .base_config()
            .with_overrides(&settings.style_overrides.to_style_overrides());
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

    /// Tick auto-dismiss timers and animations.  Call periodically (e.g. every 16–50 ms).
    ///
    /// - Transitions `FadingIn` → `Visible` after `FADE_IN_MS`.
    /// - Transitions TTL-expired widgets to `Dismissing`.
    /// - Removes `Dismissing` widgets whose fade-out is complete, triggering
    ///   a full re-render to rebuild the atlas.
    /// - If only opacity values changed (no structural change), calls the
    ///   cheap `update_layout_only()` instead.
    ///
    /// Returns `true` if any update was published.
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();

        // Advance FadingIn → Visible transitions
        let faded = self.subtitle_zone.advance_fade_in(now)
            + self.comms_zone.advance_fade_in(now)
            + self.checklist_zone.advance_fade_in(now);

        // Expire TTL-elapsed widgets (starts Dismissing) and remove completed dismiss
        let (started_s, removed_s) = self.subtitle_zone.expire(now);
        let (started_c, removed_c) = self.comms_zone.expire(now);
        let (started_k, removed_k) = self.checklist_zone.expire(now);

        let structural_change = removed_s + removed_c + removed_k > 0;
        let anim_change = faded > 0
            || started_s + started_c + started_k > 0
            || self.subtitle_zone.has_active_animation(now)
            || self.comms_zone.has_active_animation(now)
            || self.checklist_zone.has_active_animation(now);

        if structural_change {
            self.full_render();
            true
        } else if anim_change {
            self.update_layout_only(now);
            true
        } else {
            false
        }
    }

    /// Write only the visibility (opacity) bytes of the last layout without
    /// rebuilding the atlas.  Much cheaper than `full_render()`.
    ///
    /// Iterates active widgets in the same order as `full_render()` and
    /// patches each `WidgetEntry::visibility` from the current `AnimState`.
    fn update_layout_only(&mut self, now: Instant) {
        let mut idx = 0usize;
        let zones: [&ZoneState; 3] = [&self.subtitle_zone, &self.comms_zone, &self.checklist_zone];

        for zone in &zones {
            if !zone.is_enabled() {
                continue;
            }
            for slot in &zone.widgets {
                if idx >= MAX_WIDGETS {
                    break;
                }
                let anim_opacity = slot.opacity_u8(now);
                let urgency = severity_to_opacity(widget_severity(&slot.widget));
                let opacity = if anim_opacity == 0 {
                    0
                } else {
                    let final_opacity = (anim_opacity as f32 / 255.0) * urgency;
                    ((final_opacity * 255.0).round() as u8).max(1)
                };
                self.last_layout.widgets[idx].visibility = opacity;
                idx += 1;
            }
        }

        self.publisher.write_layout(&self.last_layout);
        self.publisher.update_heartbeat();
    }

    /// Total number of active widgets across all zones.
    pub fn total_widgets(&self) -> usize {
        self.subtitle_zone.len() + self.comms_zone.len() + self.checklist_zone.len()
    }

    /// Returns the current health status of the VR overlay system.
    ///
    /// - `producer_alive`: true if the Rust producer has sent at least one heartbeat.
    /// - `consumer_alive`: true if the C++ overlay renderer heartbeat has changed
    ///   within the last 5 seconds (change-detection, not just `> 0`).
    pub fn health_status(&mut self) -> VrHealthStatus {
        let consumer_hb = self.publisher.consumer_heartbeat();
        let now = Instant::now();

        // Track when the consumer heartbeat last changed
        if consumer_hb != self.last_consumer_hb {
            self.last_consumer_hb = consumer_hb;
            self.consumer_hb_changed_at = Some(now);
        }

        let consumer_alive = self
            .consumer_hb_changed_at
            .map(|t| t.elapsed() < Duration::from_secs(5))
            .unwrap_or(false);

        VrHealthStatus {
            producer_alive: self.last_payload_time.is_some(),
            consumer_alive,
        }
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

        let now = Instant::now();

        for (zi, zone_state) in zones.iter().enumerate() {
            if !zone_state.is_enabled() {
                continue;
            }
            for (wi, slot) in zone_state.widgets.iter().enumerate() {
                render_plan.push((
                    zone_state.anchor,
                    zi,
                    wi,
                    widget_kind(&slot.widget),
                    zone_state.zone_cfg.clone(),
                ));
            }
        }

        // Render each widget to the atlas
        let mut rendered: Vec<(AnchorZone, AtlasRect, u8, ZoneConfig, u8)> = Vec::new();
        //                                                              opacity_u8

        for (anchor, zi, wi, kind, cfg) in &render_plan {
            let zone_ref = match zi {
                0 => &self.subtitle_zone,
                1 => &self.comms_zone,
                _ => &self.checklist_zone,
            };
            let slot = &zone_ref.widgets[*wi];
            let rect = render_widget_to_atlas(&mut self.atlas, &slot.widget, &self.style);
            let anim_opacity = slot.opacity_u8(now);
            let urgency = severity_to_opacity(widget_severity(&slot.widget));
            // Combine animation fade with urgency: scale anim_opacity by urgency factor.
            // Preserve the visibility=0 skip sentinel: if anim_opacity is 0 (dismiss complete),
            // keep it 0; otherwise apply urgency multiplier and clamp to minimum 1.
            let opacity = if anim_opacity == 0 {
                0
            } else {
                let final_opacity = (anim_opacity as f32 / 255.0) * urgency;
                ((final_opacity * 255.0).round() as u8).max(1)
            };
            if rect.is_empty() {
                eprintln!("[VrBridge] Widget rendering failed (atlas full or zero-size)");
                continue;
            }
            rendered.push((*anchor, rect, *kind, cfg.clone(), opacity));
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
            .map(|(anchor, _rect, _kind, cfg, _opacity)| (*anchor, cfg.width_m, cfg.depth_m))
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
            let (_anchor, rect, kind, cfg, opacity) = &rendered[i];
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
                visibility: *opacity,
                reserved: 0,
            };
        }

        self.last_layout = layout;
        self.publisher
            .write_atlas(self.atlas.pixels(), &atlas_header);
        self.publisher.write_layout(&self.last_layout);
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
            ..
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
            ..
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

/// Health status of the VR overlay system.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VrHealthStatus {
    /// Whether the shared memory producer (Rust side) is active.
    pub producer_alive: bool,
    /// Whether the shared memory consumer (C++ overlay renderer) is alive.
    pub consumer_alive: bool,
}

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
            severity: comms_status_to_severity(&status),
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
            severity: checklist_status_to_severity(&status),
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

/// Derive severity from CommsCard overlay status.
/// Blocked = Warning (attention needed), Executed = Info (routine confirmation).
fn comms_status_to_severity(status: &OverlayStatus) -> Severity {
    match status {
        OverlayStatus::Blocked => Severity::Warning,
        OverlayStatus::Executed => Severity::Info,
    }
}

/// Derive severity from Checklist status.
/// Aborted = Warning (action required), Active/Completed = Info.
fn checklist_status_to_severity(status: &ChecklistStatus) -> Severity {
    match status {
        ChecklistStatus::Aborted => Severity::Warning,
        ChecklistStatus::Active | ChecklistStatus::Completed => Severity::Info,
    }
}

/// Map widget severity to an urgency opacity multiplier.
///
/// This multiplier is applied on top of the animation opacity so urgent
/// widgets stay fully opaque while ambient ones fade to 30%.
///
/// | Severity  | Opacity |
/// |-----------|---------|
/// | Error     | 1.0     |
/// | Warning   | 1.0     |
/// | Info      | 0.5     |
fn severity_to_opacity(severity: Severity) -> f32 {
    match severity {
        Severity::Error | Severity::Warning => 1.0,
        Severity::Info => 0.5,
    }
}

/// Extract severity from any VrWidget variant.
fn widget_severity(widget: &VrWidget) -> Severity {
    match widget {
        VrWidget::Subtitle { severity, .. } => *severity,
        VrWidget::CommsCard { severity, .. } => *severity,
        VrWidget::Checklist { severity, .. } => *severity,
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
                severity: _,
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
                severity: _,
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

    // ── urgency opacity ─────────────────────────────────────────────

    #[test]
    fn severity_to_opacity_error_is_full() {
        assert_eq!(severity_to_opacity(Severity::Error), 1.0);
    }

    #[test]
    fn severity_to_opacity_warning_is_full() {
        assert_eq!(severity_to_opacity(Severity::Warning), 1.0);
    }

    #[test]
    fn severity_to_opacity_info_is_half() {
        assert_eq!(severity_to_opacity(Severity::Info), 0.5);
    }

    #[test]
    fn comms_blocked_maps_to_warning_severity() {
        assert_eq!(comms_status_to_severity(&OverlayStatus::Blocked), Severity::Warning);
    }

    #[test]
    fn comms_executed_maps_to_info_severity() {
        assert_eq!(comms_status_to_severity(&OverlayStatus::Executed), Severity::Info);
    }

    #[test]
    fn checklist_aborted_maps_to_warning_severity() {
        assert_eq!(
            checklist_status_to_severity(&ChecklistStatus::Aborted),
            Severity::Warning
        );
    }

    #[test]
    fn checklist_active_maps_to_info_severity() {
        assert_eq!(
            checklist_status_to_severity(&ChecklistStatus::Active),
            Severity::Info
        );
    }

    #[test]
    fn checklist_completed_maps_to_info_severity() {
        assert_eq!(
            checklist_status_to_severity(&ChecklistStatus::Completed),
            Severity::Info
        );
    }

    #[test]
    fn full_render_info_widget_visibility_is_half_of_anim_opacity() {
        // An Info widget at full animation opacity (255) should get visibility ~128 (50%)
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);
        let payload = OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: "Info subtitle".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        };
        bridge.update(payload);

        // Force the slot to Visible (full anim opacity = 255)
        bridge.subtitle_zone.widgets[0].state = AnimState::Visible;
        bridge.full_render();

        let vis = bridge.last_layout.widgets[0].visibility;
        // 255 * 0.5 = 127.5 -> rounds to 128
        assert_eq!(vis, 128, "Info widget at full anim opacity should have visibility=128, got {vis}");
    }

    #[test]
    fn full_render_warning_widget_visibility_is_full_anim_opacity() {
        // A Warning widget at full animation opacity (255) should stay at 255
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);
        let payload = OverlayPayload::CommsCard {
            version: "1".to_string(),
            recipient: "Tower".to_string(),
            intent: "request_landing".to_string(),
            status: OverlayStatus::Blocked,
            corrected_line: None,
            blocked_reason: Some("Runway occupied".to_string()),
            trace_id: None,
        };
        bridge.update(payload);

        // Force the slot to Visible (full anim opacity = 255)
        bridge.comms_zone.widgets[0].state = AnimState::Visible;
        bridge.full_render();

        let vis = bridge.last_layout.widgets[0].visibility;
        assert_eq!(vis, 255, "Warning widget at full anim opacity should have visibility=255, got {vis}");
    }

    #[test]
    fn update_layout_only_applies_urgency_opacity() {
        // An Info widget in Visible state should get visibility ~128 from update_layout_only
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);
        let payload = OverlayPayload::Subtitle {
            version: "1".to_string(),
            text: "Info subtitle".to_string(),
            severity: Some(OverlaySeverity::Info),
            trace_id: None,
        };
        bridge.update(payload);

        bridge.subtitle_zone.widgets[0].state = AnimState::Visible;
        // Pre-populate last_layout with one widget entry
        bridge.full_render();

        // Now call update_layout_only and check the urgency is applied
        let now = Instant::now();
        bridge.update_layout_only(now);

        let vis = bridge.last_layout.widgets[0].visibility;
        assert_eq!(vis, 128, "update_layout_only Info widget visibility should be 128, got {vis}");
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
            severity: Severity::Info,
            corrected_line: None,
            blocked_reason: None,
        }
    }

    fn make_checklist(title: &str) -> VrWidget {
        VrWidget::Checklist {
            title: title.to_string(),
            status: VrChecklistStatus::Active,
            severity: Severity::Info,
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
        match &zone.widgets.front().unwrap().widget {
            VrWidget::Subtitle { text, .. } => assert_eq!(text, "b"),
            _ => panic!("expected subtitle"),
        }
        match &zone.widgets.back().unwrap().widget {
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

        // Expire at t1 — "old" (inserted at t0) has elapsed 200ms > 100ms → starts Dismissing
        let (started, removed) = zone.expire(t1);
        assert_eq!(started, 1); // one widget started dismissing
        assert_eq!(removed, 0); // not yet removed (fade-out in progress)
        assert_eq!(zone.len(), 2); // still present during fade-out

        // After DISMISS_MS the dismissing widget is removed
        let t2 = t1 + Duration::from_millis(DISMISS_MS + 1);
        let (_, removed2) = zone.expire(t2);
        assert_eq!(removed2, 1);
        assert_eq!(zone.len(), 1);

        match &zone.widgets.front().unwrap().widget {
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
        let (_, removed) = zone.expire(t0 + Duration::from_secs(3600));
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
            .map(|slot| match &slot.widget {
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

        // At t0 + 80ms: a and b TTL-expired (80ms > 50ms) → start Dismissing
        let t_expire = t0 + Duration::from_millis(80);
        let (started, removed) = zone.expire(t_expire);
        assert_eq!(started, 2); // a and b started dismiss animation
        assert_eq!(removed, 0); // not yet removed (fade-out in progress)
        assert_eq!(zone.len(), 3); // all still present during fade-out

        // After DISMISS_MS the dismissing widgets are removed
        let t_done = t_expire + Duration::from_millis(DISMISS_MS + 1);
        let (_, removed2) = zone.expire(t_done);
        assert_eq!(removed2, 2);
        assert_eq!(zone.len(), 1);

        match &zone.widgets.front().unwrap().widget {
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

        match &bridge.subtitle_zone.widgets.front().unwrap().widget {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "[Recognizing] request refuel");
                assert_eq!(severity, &Severity::Info);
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
        match &bridge.subtitle_zone.widgets.front().unwrap().widget {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "[No Match]");
                assert_eq!(severity, &Severity::Warning);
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
        match &bridge.subtitle_zone.widgets.front().unwrap().widget {
            VrWidget::Subtitle { text, severity } => {
                assert_eq!(text, "[Error] mic failure");
                assert_eq!(severity, &Severity::Error);
            }
            _ => panic!("expected Subtitle widget"),
        }
    }

    // ── style override integration tests ────────────────────────

    #[test]
    fn style_overrides_applied_in_with_components() {
        use crate::vr_settings::StyleOverridesConfig;
        let settings = VrSettings {
            style_overrides: StyleOverridesConfig {
                subtitle_font_size: Some(42.0),
                ..Default::default()
            },
            ..VrSettings::default()
        };
        let bridge = test_bridge(&settings);
        assert_eq!(bridge.style.subtitle_font_size, 42.0);
    }

    #[test]
    fn style_overrides_applied_in_update_settings() {
        use crate::vr_settings::StyleOverridesConfig;
        let mut bridge = test_bridge(&VrSettings::default());
        // Default subtitle font size from Dark preset
        assert_eq!(bridge.style.subtitle_font_size, 34.0);

        let new_settings = VrSettings {
            style_overrides: StyleOverridesConfig {
                subtitle_font_size: Some(50.0),
                ..Default::default()
            },
            ..VrSettings::default()
        };
        bridge.update_settings(&new_settings);
        assert_eq!(bridge.style.subtitle_font_size, 50.0);
    }

    #[test]
    fn style_overrides_no_overrides_uses_theme_defaults() {
        let settings = VrSettings {
            theme_preset: "dark".to_string(),
            style_overrides: Default::default(),
            ..VrSettings::default()
        };
        let bridge = test_bridge(&settings);
        // Dark preset subtitle font size is 34.0
        assert_eq!(bridge.style.subtitle_font_size, 34.0);
    }

    // -- Animation tests -------------------------------------------------------

    /// At t=0 a FadingIn widget must have opacity >= 1 (never 0, because the
    /// C++ renderer uses visibility==0 as a "skip rendering" sentinel).
    #[test]
    fn fading_in_opacity_never_zero_at_t0() {
        let now = Instant::now();
        let slot = WidgetSlot::new(make_subtitle("fade-test"), now);
        let opacity = slot.opacity_u8(now);
        assert!(
            opacity >= 1,
            "FadingIn opacity at t=0 must be >= 1 (got {opacity})"
        );
    }

    /// At t=200ms (FADE_IN_MS elapsed) the fade-in must have reached full opacity (255).
    #[test]
    fn fading_in_opacity_is_255_at_200ms() {
        let t0 = Instant::now();
        let slot = WidgetSlot::new(make_subtitle("fade-test"), t0);
        let at_200ms = t0 + Duration::from_millis(FADE_IN_MS);
        let opacity = slot.opacity_u8(at_200ms);
        assert_eq!(opacity, 255, "FadingIn opacity at t=200ms must be 255");
    }

    /// After full_render(), the cached layout's visibility byte must be >= 1
    /// for a freshly-added widget (which is in FadingIn state at t=0).
    #[test]
    fn widget_entry_visibility_nonzero_at_t0() {
        let settings = VrSettings::default();
        let mut bridge = test_bridge(&settings);
        bridge.update(make_subtitle_payload("anim-test"));

        // last_layout is populated by full_render() inside update()
        let vis = bridge.last_layout.widgets[0].visibility;
        assert!(vis >= 1, "WidgetEntry.visibility must be >= 1 at t=0 (got {vis})");
    }

    /// update_layout_only() must write the layout without calling write_atlas.
    #[test]
    fn update_layout_only_writes_visibility_without_atlas() {
        use std::sync::{Arc, Mutex};

        struct RecordingPublisher {
            atlas_calls: Arc<Mutex<usize>>,
            layout_calls: Arc<Mutex<usize>>,
        }
        impl OverlayPublisher for RecordingPublisher {
            fn write_atlas(&self, _p: &[u8], _h: &vr_compositor::protocol::AtlasHeader) {
                *self.atlas_calls.lock().unwrap() += 1;
            }
            fn write_layout(&self, _l: &LayoutDescriptor) {
                *self.layout_calls.lock().unwrap() += 1;
            }
            fn update_heartbeat(&self) {}
        }

        let atlas_calls = Arc::new(Mutex::new(0usize));
        let layout_calls = Arc::new(Mutex::new(0usize));
        let atlas = Atlas::with_renderer(Box::new(HeadlessAtlasRenderer))
            .expect("headless atlas");
        let pub_ = Box::new(RecordingPublisher {
            atlas_calls: atlas_calls.clone(),
            layout_calls: layout_calls.clone(),
        });
        let settings = VrSettings::default();
        let mut bridge =
            VrBridge::with_components(pub_, atlas, &settings).expect("bridge creation");

        bridge.update(make_subtitle_payload("opacity-test"));
        let atlas_before = *atlas_calls.lock().unwrap();
        let layout_before = *layout_calls.lock().unwrap();

        let now = Instant::now();
        bridge.update_layout_only(now);

        assert_eq!(
            *atlas_calls.lock().unwrap(),
            atlas_before,
            "update_layout_only() must NOT call write_atlas"
        );
        assert!(
            *layout_calls.lock().unwrap() > layout_before,
            "update_layout_only() must call write_layout"
        );
    }

    /// Dismissing state ramps from 255 to 0 over DISMISS_MS.
    #[test]
    fn dismissing_opacity_ramps_from_255_to_0() {
        let t0 = Instant::now();
        let mut slot = WidgetSlot::new(make_subtitle("dismiss-test"), t0);
        slot.state = AnimState::Dismissing { start: t0 };

        assert_eq!(slot.opacity_u8(t0), 255, "at start opacity should be 255");

        let at_half = t0 + Duration::from_millis(DISMISS_MS / 2);
        let mid = slot.opacity_u8(at_half);
        assert!(
            mid > 100 && mid < 155,
            "at half dismiss, expected ~127, got {mid}"
        );

        let at_end = t0 + Duration::from_millis(DISMISS_MS);
        assert_eq!(slot.opacity_u8(at_end), 0, "at DISMISS_MS opacity should be 0");
    }

    /// tick() transitions TTL-expired Visible widgets to Dismissing (not immediately removed).
    #[test]
    fn tick_transitions_expired_to_dismissing_not_immediate_remove() {
        let cfg = ZoneConfig {
            enabled: true,
            anchor: "bottom-center".to_string(),
            max_stack: 2,
            dismiss_ms: 50,
            width_m: 1.0,
            depth_m: 0.2,
            slice_count: 8,
        };
        let mut zone = ZoneState::new(cfg);

        // Insert widget far enough in the past that TTL has elapsed
        let t0 = Instant::now();
        zone.push(make_subtitle("expire-me"), t0 - Duration::from_millis(100));
        zone.widgets.front_mut().unwrap().state = AnimState::Visible;

        // First expire: TTL elapsed, widget starts Dismissing
        let (started, removed) = zone.expire(t0);
        assert_eq!(started, 1, "one widget should start dismissing");
        assert_eq!(removed, 0, "widget not removed yet (fade-out in progress)");
        assert_eq!(zone.len(), 1, "widget still present during dismiss");

        match &zone.widgets.front().unwrap().state {
            AnimState::Dismissing { .. } => {}
            other => panic!("expected Dismissing, got {:?}", other),
        }

        // After DISMISS_MS: widget is fully dismissed and removed
        let (_, removed2) = zone.expire(t0 + Duration::from_millis(DISMISS_MS + 1));
        assert_eq!(removed2, 1, "widget removed after dismiss animation");
        assert_eq!(zone.len(), 0);
    }
}
