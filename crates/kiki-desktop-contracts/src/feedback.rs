//! Main-window feedback outbox. Only native code chooses file destinations.
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FeedbackDraft {
    pub record_id: String,
    pub title: String,
    pub observation: String,
    pub expected: String,
    pub reproduction: String,
    pub corrects: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FeedbackRecord {
    pub record_id: String,
    pub path: String,
    pub sha256: String,
    pub bytes: u32,
}
