pub mod metadata;
pub mod operations;
pub mod version;
pub mod wsl;

pub use metadata::{
    generate_timestamp, list_backups, load_metadata, save_metadata, BackupMetadata,
};
pub use operations::{
    backup_scripts, detect_backup_state, restore_scripts, BackupConfig, BackupResult, BackupState,
    RestoreResult,
};
pub use version::{get_dcs_version, parse_autoupdate_cfg, DcsVersionInfo};
pub use wsl::{is_wsl, windows_to_wsl_path, wsl_to_windows_path};
