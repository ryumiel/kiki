//! Connection-scoped Feedback commands. Rio owns records and storage.
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum FeedbackDraft {
    Inspect,
    Submit {
        title: String,
        observation: String,
        expected: Option<String>,
        steps: Option<String>,
        corrects: Option<String>,
    },
    Text {
        conversation: String,
        text: String,
    },
    List {
        cursor: Option<String>,
    },
    Read {
        record_id: String,
    },
    Status,
    VoiceStatus,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FeedbackRecord {
    pub record_id: String,
    pub created_at: String,
    pub title: String,
}

#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FeedbackReply {
    pub connection: String,
    pub host: String,
    pub conversation: String,
    pub result: String,
    pub reason: Option<String>,
    pub record_id: Option<String>,
    pub markdown: Option<String>,
    pub sha256: Option<String>,
    pub items: Vec<FeedbackRecord>,
    pub next_cursor: Option<String>,
    pub sync_status: Option<String>,
    pub uncertain: bool,
    pub form_available: bool,
    pub status_check: bool,
    pub voice: Option<String>,
    pub voice_record: Option<String>,
    pub voice_check: bool,
}
