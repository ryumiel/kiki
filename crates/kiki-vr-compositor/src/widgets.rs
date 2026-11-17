use crate::atlas::{AtlasError, AtlasRenderer};
use crate::theme::StyleConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Shape indicator used for accessibility colour-independent coding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeIndicator {
    Circle,
    Triangle,
    XMark,
}

/// Map a severity level to its accessibility shape.
pub fn severity_to_shape(severity: Severity) -> ShapeIndicator {
    match severity {
        Severity::Info => ShapeIndicator::Circle,
        Severity::Warning => ShapeIndicator::Triangle,
        Severity::Error => ShapeIndicator::XMark,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommsStatus {
    Queued,
    Executed,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecklistStatus {
    Active,
    Completed,
    Aborted,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetKind {
    Subtitle = 0,
    CommsCard = 1,
    Checklist = 2,
}

pub const WIDGET_KIND_SUBTITLE: u8 = WidgetKind::Subtitle as u8;
pub const WIDGET_KIND_COMMS_CARD: u8 = WidgetKind::CommsCard as u8;
pub const WIDGET_KIND_CHECKLIST: u8 = WidgetKind::Checklist as u8;

// ── WidgetRenderer trait ────────────────────────────────────────────

/// Object-safe trait for rendering VR overlay widgets.
///
/// Each widget type implements this to provide its own sizing and rendering
/// logic. The trait is object-safe so `Box<dyn WidgetRenderer>` can be used
/// in `WidgetSlot`.
pub trait WidgetRenderer: Send + std::fmt::Debug {
    /// Human-readable kind name (e.g. "subtitle", "comms_card", "checklist").
    fn kind(&self) -> &str;

    /// SHM protocol kind ID: Subtitle=0, CommsCard=1, Checklist=2.
    fn kind_id(&self) -> u8;

    /// Heuristic sizing given the current style config.
    fn measure(&self, config: &StyleConfig) -> (u32, u32);

    /// Render the widget into a BGRA pixel buffer of the given dimensions.
    fn render(
        &self,
        width: u32,
        height: u32,
        config: &StyleConfig,
        renderer: &dyn AtlasRenderer,
    ) -> Result<Vec<u8>, AtlasError>;

    /// The severity / urgency level of this widget.
    fn severity(&self) -> Severity;

    /// Downcast support for concrete type access in tests and extensions.
    fn as_any(&self) -> &dyn std::any::Any;
}

// ── Concrete widget types ───────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleWidget {
    pub text: String,
    pub sev: Severity,
}

impl WidgetRenderer for SubtitleWidget {
    fn kind(&self) -> &str {
        "subtitle"
    }
    fn kind_id(&self) -> u8 {
        WIDGET_KIND_SUBTITLE
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn measure(&self, config: &StyleConfig) -> (u32, u32) {
        let text_len = self.text.chars().count() as u32;
        let char_width = (config.subtitle_font_size * 0.41).ceil() as u32;
        let base_width = ((config.subtitle_padding * 2.0).ceil() as u32).saturating_add(324);
        let shape_extra = if config.shape_coding_enabled {
            config.shape_size + config.shape_padding
        } else {
            0
        };
        let width = base_width
            .saturating_add(text_len.saturating_mul(char_width))
            .saturating_add(shape_extra)
            .min(config.subtitle_max_width);
        let height =
            (config.subtitle_font_size + 16.0 + config.subtitle_padding * 2.0).ceil() as u32;
        let height = (height as f32 * config.line_height_factor).ceil() as u32;
        (width, height)
    }
    fn render(
        &self,
        width: u32,
        height: u32,
        config: &StyleConfig,
        renderer: &dyn AtlasRenderer,
    ) -> Result<Vec<u8>, AtlasError> {
        renderer.render_subtitle_styled(width, height, &self.text, self.sev, config)
    }
    fn severity(&self) -> Severity {
        self.sev
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommsCardWidget {
    pub recipient: String,
    pub intent: String,
    pub status: CommsStatus,
    pub sev: Severity,
    pub corrected_line: Option<String>,
    pub blocked_reason: Option<String>,
}

impl WidgetRenderer for CommsCardWidget {
    fn kind(&self) -> &str {
        "comms_card"
    }
    fn kind_id(&self) -> u8 {
        WIDGET_KIND_COMMS_CARD
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn measure(&self, config: &StyleConfig) -> (u32, u32) {
        let line_h = (config.body_font_size + 16.0) * config.line_height_factor;
        let title_h = (config.title_font_size + 16.0) * config.line_height_factor;
        let label_h = (config.label_font_size + 18.0) * config.line_height_factor;
        let mut height = config.card_padding * 2.0 + title_h + line_h;
        if self.corrected_line.is_some() {
            height += line_h;
        }
        if self.blocked_reason.is_some() {
            height += label_h;
        }
        let height = height.ceil() as u32;
        let width = config.card_max_width;
        (width, height)
    }
    fn render(
        &self,
        width: u32,
        height: u32,
        config: &StyleConfig,
        renderer: &dyn AtlasRenderer,
    ) -> Result<Vec<u8>, AtlasError> {
        renderer.render_comms_card_styled(
            width,
            height,
            &self.recipient,
            &self.intent,
            self.status,
            self.corrected_line.as_deref(),
            self.blocked_reason.as_deref(),
            config,
        )
    }
    fn severity(&self) -> Severity {
        self.sev
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecklistWidget {
    pub title: String,
    pub status: ChecklistStatus,
    pub sev: Severity,
    pub current_step: String,
    pub next_step: Option<String>,
}

impl WidgetRenderer for ChecklistWidget {
    fn kind(&self) -> &str {
        "checklist"
    }
    fn kind_id(&self) -> u8 {
        WIDGET_KIND_CHECKLIST
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn measure(&self, config: &StyleConfig) -> (u32, u32) {
        let width = config.checklist_max_width;
        let title_h = (config.title_font_size + 16.0) * config.line_height_factor;
        let step_h = (config.body_font_size + 16.0) * config.line_height_factor;
        let gap = 16.0 * config.line_height_factor;
        let mut height = config.checklist_padding * 2.0 + title_h + gap + step_h;
        if self.next_step.is_some() {
            height += step_h;
        }
        let height = height.ceil() as u32;
        (width, height)
    }
    fn render(
        &self,
        width: u32,
        height: u32,
        config: &StyleConfig,
        renderer: &dyn AtlasRenderer,
    ) -> Result<Vec<u8>, AtlasError> {
        renderer.render_checklist_styled(
            width,
            height,
            &self.title,
            self.status,
            &self.current_step,
            self.next_step.as_deref(),
            config,
        )
    }
    fn severity(&self) -> Severity {
        self.sev
    }
}

// ── Deprecated VrWidget alias ───────────────────────────────────────

/// Legacy enum kept as a deprecated alias during the WidgetRenderer migration.
/// New code should use `Box<dyn WidgetRenderer>` directly.
#[deprecated(note = "Use Box<dyn WidgetRenderer> instead")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VrWidget {
    Subtitle {
        text: String,
        severity: Severity,
    },
    CommsCard {
        recipient: String,
        intent: String,
        status: CommsStatus,
        severity: Severity,
        corrected_line: Option<String>,
        blocked_reason: Option<String>,
    },
    Checklist {
        title: String,
        status: ChecklistStatus,
        severity: Severity,
        current_step: String,
        next_step: Option<String>,
    },
}

#[allow(deprecated)]
impl VrWidget {
    /// Convert the legacy enum into a trait-object widget.
    pub fn into_boxed(self) -> Box<dyn WidgetRenderer> {
        match self {
            VrWidget::Subtitle { text, severity } => Box::new(SubtitleWidget {
                text,
                sev: severity,
            }),
            VrWidget::CommsCard {
                recipient,
                intent,
                status,
                severity,
                corrected_line,
                blocked_reason,
            } => Box::new(CommsCardWidget {
                recipient,
                intent,
                status,
                sev: severity,
                corrected_line,
                blocked_reason,
            }),
            VrWidget::Checklist {
                title,
                status,
                severity,
                current_step,
                next_step,
            } => Box::new(ChecklistWidget {
                title,
                status,
                sev: severity,
                current_step,
                next_step,
            }),
        }
    }
}

pub mod style {
    pub const FONT_FAMILY: &str = "Segoe UI";

    pub const SUBTITLE_FONT_SIZE: f32 = 34.0;
    pub const TITLE_FONT_SIZE: f32 = 30.0;
    pub const BODY_FONT_SIZE: f32 = 24.0;
    pub const LABEL_FONT_SIZE: f32 = 20.0;

    pub const SUBTITLE_PADDING: f32 = 18.0;
    pub const CARD_PADDING: f32 = 20.0;
    pub const CHECKLIST_PADDING: f32 = 20.0;

    pub const SUBTITLE_MAX_WIDTH: u32 = 1500;
    pub const CARD_MAX_WIDTH: u32 = 920;
    pub const CHECKLIST_MAX_WIDTH: u32 = 920;

    pub const BACKGROUND_PANEL: [f32; 4] = [0.04, 0.06, 0.09, 0.94];
    pub const BACKGROUND_PANEL_ALT: [f32; 4] = [0.07, 0.10, 0.14, 0.95];

    pub const TEXT_PRIMARY: [f32; 4] = [0.92, 0.95, 0.99, 1.0];
    pub const TEXT_MUTED: [f32; 4] = [0.66, 0.74, 0.84, 1.0];
    pub const TEXT_INFO: [f32; 4] = [0.74, 0.90, 1.0, 1.0];
    pub const TEXT_WARNING: [f32; 4] = [1.0, 0.78, 0.40, 1.0];
    pub const TEXT_ERROR: [f32; 4] = [1.0, 0.42, 0.42, 1.0];
    pub const TEXT_EXECUTED: [f32; 4] = [0.55, 1.0, 0.68, 1.0];
    pub const TEXT_BLOCKED: [f32; 4] = [1.0, 0.53, 0.53, 1.0];
}
