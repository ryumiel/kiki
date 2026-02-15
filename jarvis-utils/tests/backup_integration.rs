use jarvis_utils::backup::{
    backup_scripts, list_backups, restore_scripts, BackupConfig, BackupState,
};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

#[test]
fn test_full_backup_restore_workflow() {
    std::env::set_var("JARVIS_SKIP_DCS_RUNNING_CHECK", "1");

    let dcs_root_tmp = TempDir::new().expect("Failed to create temp dir for DCS root");
    let backup_dir_tmp = TempDir::new().expect("Failed to create temp dir for backups");

    let dcs_root = dcs_root_tmp.path();
    let backup_dir = backup_dir_tmp.path();

    setup_fake_dcs(dcs_root);

    let config = BackupConfig {
        dcs_root: dcs_root.to_path_buf(),
        saved_games: dcs_root.to_path_buf(),
        backup_dir: backup_dir.to_path_buf(),
        state: BackupState::Original,
    };

    let backup_result = backup_scripts(&config).expect("Backup failed");
    assert_eq!(backup_result.file_count, 3);

    let backups = list_backups(backup_dir);
    assert!(!backups.is_empty());

    let found_metadata = &backups[0];
    assert_eq!(found_metadata.version, "2.9.0");
    assert_eq!(found_metadata.branch, "test");

    let scripts_dir = dcs_root.join("Scripts");
    let test_file = scripts_dir.join("test.lua");
    fs::write(&test_file, "patched content").unwrap();

    let restore_result =
        restore_scripts(&backup_result.backup_path, dcs_root).expect("Restore failed");
    assert_eq!(restore_result.file_count, 3);

    let content = fs::read_to_string(&test_file).unwrap();
    assert_eq!(content, "original content");

    let safety_dir = dcs_root
        .parent()
        .unwrap_or(dcs_root)
        .join(".dcs-restore-safety");
    assert!(safety_dir.exists());

    std::env::remove_var("JARVIS_SKIP_DCS_RUNNING_CHECK");
}

fn setup_fake_dcs(root: &Path) {
    let scripts_dir = root.join("Scripts");
    fs::create_dir_all(&scripts_dir).unwrap();

    fs::write(scripts_dir.join("test.lua"), "original content").unwrap();
    fs::write(scripts_dir.join("other.lua"), "other content").unwrap();

    let panel_dir = scripts_dir.join("UI").join("RadioCommandDialogPanel");
    fs::create_dir_all(&panel_dir).unwrap();
    fs::write(
        panel_dir.join("RadioCommandDialogsPanel.lua"),
        "-- Original DCS file",
    )
    .unwrap();

    fs::write(
        root.join("autoupdate.cfg"),
        r#"{"version": "2.9.0", "branch": "test"}"#,
    )
    .unwrap();
}

#[test]
fn test_error_handling_missing_dcs() {
    let dcs_root = Path::new("/non/existent/dcs/path");
    let backup_dir_tmp = TempDir::new().unwrap();

    let config = BackupConfig {
        dcs_root: dcs_root.to_path_buf(),
        saved_games: dcs_root.to_path_buf(),
        backup_dir: backup_dir_tmp.path().to_path_buf(),
        state: BackupState::Original,
    };

    let result = backup_scripts(&config);
    assert!(result.is_err());
}

#[test]
fn test_error_handling_invalid_backup_dir() {
    let dcs_root_tmp = TempDir::new().unwrap();
    setup_fake_dcs(dcs_root_tmp.path());

    let backup_file = dcs_root_tmp.path().join("a_file");
    fs::write(&backup_file, "not a dir").unwrap();

    let config = BackupConfig {
        dcs_root: dcs_root_tmp.path().to_path_buf(),
        saved_games: dcs_root_tmp.path().to_path_buf(),
        backup_dir: backup_file,
        state: BackupState::Original,
    };

    let result = backup_scripts(&config);
    assert!(result.is_err());
}
