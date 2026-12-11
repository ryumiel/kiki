//! Main-window commands and private projections for the Markdown inspector.
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct MarkdownSource {
    pub alias: String,
    pub repository: String,
    pub branch: String,
    pub path: String,
}

#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MarkdownInspectorAction {
    Grant { source: MarkdownSource },
    Refresh,
    Summarize,
    Inspect,
    Revoke,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct MarkdownSnapshot {
    pub alias: String,
    pub branch: String,
    pub path: String,
    pub commit: String,
    pub blob: String,
    pub observed_at: String,
    pub bytes: u32,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct MarkdownResult {
    pub snapshot: MarkdownSnapshot,
    pub status: PrivateTaskStatus,
    pub dispatch: Option<PrivateTaskDispatch>,
    pub old_snapshot: bool,
    pub text: Option<String>,
}

#[derive(Default, Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct MarkdownInspectorView {
    pub snapshot: Option<MarkdownSnapshot>,
    pub result: Option<MarkdownResult>,
    pub revocation: Option<String>,
    pub revoking: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PrivateTaskStatus {
    Pending,
    Completed,
    Cancelled,
    Timeout,
    Failed,
    Busy,
    Unsupported,
    Expired,
    Unknown,
    Conflict,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PrivateTaskDispatch {
    Unclaimed,
    Claimed,
}
