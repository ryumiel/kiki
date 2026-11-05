use crate::BackupError;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackupMetadata {
    pub version: String,   // DCS version (e.g., "2.9.10.63439")
    pub branch: String,    // Explicit DCS branch, or empty when absent
    pub state: String,     // "original" or "patched"
    pub timestamp: String, // ISO 8601 format
    pub file_count: usize,
    pub total_size_bytes: u64,
    pub source_path: String, // Relative or normalized path
    #[serde(default)]
    pub source_type: String, // "dcs-scripts" | "saved-games" | "f14-module"
}

/// Saves metadata to {dir}/backup_meta.json
pub fn save_metadata(dir: &Path, metadata: &BackupMetadata) -> Result<(), BackupError> {
    let path = dir.join("backup_meta.json");
    let json = serde_json::to_string_pretty(metadata)
        .map_err(|e| BackupError::json("failed to serialize metadata", &path, e))?;

    if !dir.exists() {
        fs::create_dir_all(dir)
            .map_err(|e| BackupError::io("failed to create backup directory", dir, e))?;
    }

    fs::write(&path, json)
        .map_err(|e| BackupError::io("failed to write backup metadata", &path, e))?;

    Ok(())
}

/// Loads metadata from {dir}/backup_meta.json
pub fn load_metadata(dir: &Path) -> Result<BackupMetadata, BackupError> {
    let path = dir.join("backup_meta.json");
    let contents = fs::read_to_string(&path)
        .map_err(|e| BackupError::io("failed to read backup metadata", &path, e))?;

    serde_json::from_str(&contents)
        .map_err(|e| BackupError::json("failed to parse backup metadata", &path, e))
}

/// Walks through all subdirectories in backup_root and collects successfully loaded metadata.
pub fn list_backups(backup_root: &Path) -> Vec<BackupMetadata> {
    let mut backups = Vec::new();

    if !backup_root.exists() || !backup_root.is_dir() {
        return backups;
    }

    for entry in walkdir::WalkDir::new(backup_root)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.file_name() == "backup_meta.json" {
            if let Ok(contents) = fs::read_to_string(entry.path()) {
                if let Ok(metadata) = serde_json::from_str::<BackupMetadata>(&contents) {
                    backups.push(metadata);
                }
            }
        }
    }

    backups
}

/// Helper to get current timestamp in a format close to ISO 8601 without chrono.
pub fn generate_timestamp() -> String {
    match SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(n) => format!("{}Z", n.as_secs()),
        Err(_) => "1970-01-01T00:00:00Z".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn setup_test_dir(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "kiki_test_{}_{}",
            name,
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs()
        ));
        let _ = fs::create_dir_all(&path);
        path
    }

    #[test]
    fn test_metadata_roundtrip() {
        let tmp = setup_test_dir("roundtrip");
        let metadata = BackupMetadata {
            version: "2.9.10.63439".to_string(),
            branch: "openbeta".to_string(),
            state: "original".to_string(),
            timestamp: "2024-02-07T12:00:00Z".to_string(),
            file_count: 10,
            total_size_bytes: 1024,
            source_path: "C:/DCS".to_string(),
            source_type: "dcs-scripts".to_string(),
        };

        save_metadata(&tmp, &metadata).expect("Save should work");
        let loaded = load_metadata(&tmp).expect("Load should work");
        assert_eq!(metadata, loaded);
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn test_list_backups() {
        let tmp = setup_test_dir("list");
        let backup1_dir = tmp.join("backup1");
        let backup2_dir = tmp.join("backup2");

        let meta1 = BackupMetadata {
            version: "1.0.0".to_string(),
            branch: "stable".to_string(),
            state: "original".to_string(),
            timestamp: "2024-01-01T00:00:00Z".to_string(),
            file_count: 5,
            total_size_bytes: 500,
            source_path: "/path/1".to_string(),
            source_type: String::new(),
        };
        let meta2 = BackupMetadata {
            version: "2.0.0".to_string(),
            branch: "beta".to_string(),
            state: "patched".to_string(),
            timestamp: "2024-02-01T00:00:00Z".to_string(),
            file_count: 8,
            total_size_bytes: 800,
            source_path: "/path/2".to_string(),
            source_type: String::new(),
        };

        save_metadata(&backup1_dir, &meta1).unwrap();
        save_metadata(&backup2_dir, &meta2).unwrap();

        let list = list_backups(&tmp);
        assert_eq!(list.len(), 2);
        assert!(list.contains(&meta1));
        assert!(list.contains(&meta2));
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn test_load_metadata_missing() {
        let tmp = setup_test_dir("missing");
        let result = load_metadata(&tmp);
        assert!(matches!(result, Err(BackupError::Io { .. })));
        let _ = fs::remove_dir_all(tmp);
    }
}
