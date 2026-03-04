#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommsStatus {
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
