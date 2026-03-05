//! Process supervisor — managed child process lifecycle.
//!
//! Populated in Step 2 (module moves).

/// Snapshot of a supervised process.
/// Placeholder — replaced when `supervisor/process.rs` moves in Step 2.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProcessStatus {
    pub name: String,
    pub state: String,
}
