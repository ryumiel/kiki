//! VAICOM Lua Patcher Module
//!
//! This module provides functionality to apply and revert VAICOM Lua patches
//! to a DCS World installation, enabling kiki to communicate
//! with DCS without requiring the VAICOM Pro App to be running.
//!
//! # Background
//!
//! VAICOM Pro App dynamically patches DCS core Lua scripts at runtime and
//! reverts them when it exits. This patcher applies those patches persistently,
//! allowing kiki to be tested independently.

mod backup;
mod config;
mod detection;
mod lua_files;
mod markers;
mod operations;
mod plan;
mod state;
mod status;

pub use backup::{capture_plan_backups, validate_captured_backups, BackupStoreError};
pub use config::{DcsInstallation, DcsVersion, PatcherConfig};
pub use detection::{
    detect_dcs_installation, detect_vaicom_source, vaicom_source_search_candidates,
};
pub use lua_files::{LuaFile, LuaFileType, CORE_LUA_FILES};
pub use markers::MarkerFormat;
pub use operations::{
    is_dcs_running, ApplyMode, ApplyPreflight, PatchOperation, PatchResult, PendingFileAction,
    PendingWritePlan, RevertPreflight, RevertSafety, ScopeSelection,
};
pub use plan::{branch_key, PatchPlan, PatchScope, PlannedPatchFile};
pub use state::{
    install_id, load_install_state, write_install_state_atomic, DcsPatcherPaths, InstallState,
    ManagedFileOperation, ManagedFileState, StateStoreError, TransactionState,
    PATCHER_STATE_SCHEMA_VERSION,
};
pub use status::{
    PatchFileDiagnostic, PatchFileState, PatchScopeReport, PatchStatus, PatchStatusReport,
};
