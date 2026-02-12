//! VR bridge for translating OverlayPayload to VR widgets.
//!
//! Provides a bridge between the Core's overlay events and the VR compositor,
//! translating OverlayPayload variants into VrWidget instances and publishing
//! them to shared memory for consumption by the VR overlay renderer.

use naval_aviation_core::contracts::{
    ChecklistStatus, OverlayPayload, OverlaySeverity, OverlayStatus,
};
use vr_compositor::{
    atlas::{Atlas, AtlasError, AtlasRect},
    layout::{compute_layout, CylinderConfig, LayoutWidget},
    protocol::{LayoutDescriptor, WidgetEntry},
    shmem::{ShmProducer, DEFAULT_SHM_NAME},
    widgets::{
        ChecklistStatus as VrChecklistStatus, CommsStatus, Severity, VrWidget,
        WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD, WIDGET_KIND_SUBTITLE,
    },
};

/// VR bridge that translates OverlayPayload to VR widgets.
pub struct VrBridge {
    producer: ShmProducer,
    atlas: Atlas,
    cylinder_config: CylinderConfig,
}

impl VrBridge {
    /// Initialize the VR bridge with shared memory, atlas, and layout engine.
    ///
    /// # Errors
    /// Returns an error if shared memory creation or atlas initialization fails.
    pub fn new() -> Result<Self, VrBridgeError> {
        let producer = ShmProducer::new(DEFAULT_SHM_NAME).map_err(VrBridgeError::SharedMemory)?;
        let atlas = Atlas::new().map_err(VrBridgeError::Atlas)?;
        let cylinder_config = CylinderConfig::default();

        Ok(Self {
            producer,
            atlas,
            cylinder_config,
        })
    }

    /// Update the VR overlay with a new payload.
    ///
    /// Translates the payload to a VrWidget, renders it to the atlas,
    /// computes layout, and publishes to shared memory.
    pub fn update(&mut self, payload: OverlayPayload) {
        let widget = payload_to_widget(payload);

        self.atlas.clear();
        let rect = self.render_widget(&widget);

        if rect.is_empty() {
            eprintln!("[VrBridge] Widget rendering failed (atlas full or zero-size)");
            return;
        }

        let atlas_header = self.atlas.header();
        self.producer
            .write_atlas(self.atlas.pixels(), &atlas_header);

        let layout = self.compute_layout(&widget, rect);
        self.producer.write_layout(&layout);

        self.producer.update_heartbeat();
    }

    fn render_widget(&mut self, widget: &VrWidget) -> AtlasRect {
        match widget {
            VrWidget::Subtitle { text, severity } => self.atlas.render_subtitle(text, *severity),
            VrWidget::CommsCard {
                recipient,
                intent,
                status,
                corrected_line,
                blocked_reason,
            } => self.atlas.render_comms_card(
                recipient,
                intent,
                *status,
                corrected_line.as_deref(),
                blocked_reason.as_deref(),
            ),
            VrWidget::Checklist {
                title,
                status,
                current_step,
                next_step,
            } => self
                .atlas
                .render_checklist(title, *status, current_step, next_step.as_deref()),
        }
    }

    fn compute_layout(&self, widget: &VrWidget, rect: AtlasRect) -> LayoutDescriptor {
        let atlas_width = self.atlas.header().width as f32;
        let atlas_height = self.atlas.header().height as f32;

        let uv_rect = [
            rect.x as f32 / atlas_width,
            rect.y as f32 / atlas_height,
            (rect.x + rect.width) as f32 / atlas_width,
            (rect.y + rect.height) as f32 / atlas_height,
        ];

        const PIXEL_TO_METER: f32 = 0.001;
        let width_m = rect.width as f32 * PIXEL_TO_METER;
        let depth_m = rect.height as f32 * PIXEL_TO_METER;

        let layout_widgets = [LayoutWidget { width_m, depth_m }];
        let placements = compute_layout(&layout_widgets, &self.cylinder_config);

        let mut layout = LayoutDescriptor::default();
        if let Some(placement) = placements.first() {
            layout.widget_count = 1;
            layout.widgets[0] = WidgetEntry {
                source: 0,
                uv_rect,
                cylinder_placement: [
                    placement.yaw_rad,
                    placement.height_m,
                    placement.width_m,
                    placement.depth_m,
                ],
                slice_count: 8,
                widget_kind: widget_kind(widget),
                visibility: 1,
                reserved: 0,
            };
        }

        layout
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
