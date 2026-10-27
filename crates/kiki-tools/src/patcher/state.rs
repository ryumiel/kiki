use super::markers::MarkerFormat;
use fs2::FileExt;
use kiki_core::paths::AppPaths;
use serde::{Deserialize, Serialize};
use std::fs;
use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub const PATCHER_STATE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DcsPatcherPaths {
    pub root: PathBuf,
    pub installations: PathBuf,
    pub locks: PathBuf,
}

impl DcsPatcherPaths {
    pub fn from_app_paths(app_paths: &AppPaths) -> Self {
        let root = app_paths.dcs_patcher.clone();
        Self {
            installations: root.join("installations"),
            locks: root.join("locks"),
            root,
        }
    }

    pub fn ensure_dirs(&self) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(&self.installations)?;
        fs::create_dir_all(&self.locks)?;
        Ok(())
    }

    pub fn install_id(&self, dcs_root: &Path, branch: &str) -> String {
        install_id(dcs_root, branch)
    }

    pub fn installation_dir(&self, dcs_root: &Path, branch: &str) -> PathBuf {
        self.installations.join(self.install_id(dcs_root, branch))
    }

    pub fn state_file(&self, dcs_root: &Path, branch: &str) -> PathBuf {
        self.installation_dir(dcs_root, branch).join("state.json")
    }

    pub fn backups_dir(&self, dcs_root: &Path, branch: &str) -> PathBuf {
        self.installation_dir(dcs_root, branch).join("backups")
    }

    pub fn lock_file(&self, dcs_root: &Path, branch: &str) -> PathBuf {
        self.locks
            .join(format!("{}.lock", self.install_id(dcs_root, branch)))
    }
}

pub struct InstallLockGuard {
    file: Option<File>,
}

impl Drop for InstallLockGuard {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            drop(file);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransactionState {
    Preparing,
    Committed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagedFileOperation {
    Append,
    Replace,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedFileState {
    pub file_id: String,
    pub target_path: PathBuf,
    pub operation: ManagedFileOperation,
    pub existed_before: bool,
    pub backup_rel_path: Option<PathBuf>,
    pub sha256_before: Option<String>,
    pub sha256_after: Option<String>,
    pub backup_written: bool,
    pub patch_applied: bool,
    #[serde(default)]
    pub marker_format: Option<MarkerFormat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallState {
    pub schema_version: u32,
    pub transaction_state: TransactionState,
    pub install_id: String,
    pub dcs_root: PathBuf,
    pub saved_games: PathBuf,
    pub branch: String,
    pub detected_version: Option<String>,
    pub tool_version: Option<String>,
    pub created_at_unix_seconds: u64,
    pub entries: Vec<ManagedFileState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_update: Option<super::upgrade::UpdateJournal>,
}

impl InstallState {
    pub fn new(dcs_root: PathBuf, saved_games: PathBuf, branch: impl Into<String>) -> Self {
        let branch = branch.into();
        Self {
            schema_version: PATCHER_STATE_SCHEMA_VERSION,
            transaction_state: TransactionState::Preparing,
            install_id: install_id(&dcs_root, &branch),
            dcs_root,
            saved_games,
            branch,
            detected_version: None,
            tool_version: None,
            created_at_unix_seconds: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            entries: Vec::new(),
            pending_update: None,
        }
    }
}

#[derive(Debug, Error)]
pub enum StateStoreError {
    #[error("{action} at {path:?}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{action} at {path:?}")]
    Json {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error(
        "unsupported dcs-patcher state schema version {found} in {path:?}; expected {expected}"
    )]
    UnsupportedSchema {
        path: PathBuf,
        expected: u32,
        found: u32,
    },
}

impl StateStoreError {
    fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    fn json(action: &'static str, path: &Path, source: serde_json::Error) -> Self {
        Self::Json {
            action,
            path: path.to_path_buf(),
            source,
        }
    }
}

pub fn install_id(dcs_root: &Path, branch: &str) -> String {
    let normalized_path = normalize_install_path(dcs_root);
    let normalized_branch = normalize_branch(branch);
    let fingerprint = fnv1a_64_hex(&(normalized_path + "\n" + &normalized_branch));
    format!("{}-{}", normalized_branch, fingerprint)
}

pub fn load_install_state(path: &Path) -> Result<InstallState, StateStoreError> {
    let content = fs::read_to_string(path)
        .map_err(|source| StateStoreError::io("failed to read state file", path, source))?;
    let state: InstallState = serde_json::from_str(&content)
        .map_err(|source| StateStoreError::json("failed to parse state file", path, source))?;
    if state.schema_version != PATCHER_STATE_SCHEMA_VERSION {
        return Err(StateStoreError::UnsupportedSchema {
            path: path.to_path_buf(),
            expected: PATCHER_STATE_SCHEMA_VERSION,
            found: state.schema_version,
        });
    }
    Ok(state)
}

pub fn acquire_install_lock(path: &Path) -> io::Result<InstallLockGuard> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "install lock path has no parent directory",
        )
    })?;
    fs::create_dir_all(parent)?;

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.lock_exclusive()?;

    Ok(InstallLockGuard { file: Some(file) })
}

pub fn write_install_state_atomic(
    path: &Path,
    state: &InstallState,
) -> Result<(), StateStoreError> {
    let json = serde_json::to_string_pretty(state)
        .map_err(|source| StateStoreError::json("failed to serialize state", path, source))?;
    write_file_atomic(path, json.as_bytes()).map_err(|source| {
        StateStoreError::io("failed to write state file atomically", path, source)
    })
}

pub(crate) fn write_file_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    fs::create_dir_all(parent)?;

    let temp_path = temp_state_path(path);
    write_temp_state_file(&temp_path, contents)?;

    if let Err(source) = replace_file_atomic(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(source);
    }

    persist_parent_directory(parent)?;
    Ok(())
}

fn temp_state_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| "state.json".into());
    name.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    path.with_file_name(name)
}

fn normalize_install_path(path: &Path) -> String {
    let mut normalized = path.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = normalized.strip_prefix("//?/") {
        normalized = stripped.to_string();
    }
    normalized = collapse_duplicate_separators(&normalized);
    while normalized.ends_with('/') {
        normalized.pop();
    }
    normalized.to_lowercase()
}

fn normalize_branch(branch: &str) -> String {
    let mut out = String::new();
    for ch in branch.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
        }
    }
    if out.is_empty() {
        "unknown".to_string()
    } else {
        out
    }
}

fn fnv1a_64_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn write_temp_state_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(unix)]
fn persist_parent_directory(parent: &Path) -> io::Result<()> {
    File::open(parent)?.sync_all()
}

#[cfg(windows)]
fn persist_parent_directory(_parent: &Path) -> io::Result<()> {
    // Windows does not offer a straightforward std-only directory sync path.
    // We still materially improve durability by syncing the temp file and
    // using MoveFileExW with WRITE_THROUGH for the replace step.
    Ok(())
}

fn collapse_duplicate_separators(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut previous_was_slash = false;
    for ch in value.chars() {
        if ch == '/' {
            if !previous_was_slash {
                out.push(ch);
            }
            previous_was_slash = true;
        } else {
            out.push(ch);
            previous_was_slash = false;
        }
    }
    out
}

#[cfg(windows)]
fn replace_file_atomic(source: &Path, target: &Path) -> io::Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

    unsafe extern "system" {
        fn MoveFileExW(
            lpExistingFileName: *const u16,
            lpNewFileName: *const u16,
            dwFlags: u32,
        ) -> i32;
    }

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let source_wide = wide(source.as_os_str());
    let target_wide = wide(target.as_os_str());
    // SAFETY: both UTF-16 buffers are NUL-terminated, remain alive for the
    // duration of the call, and point to immutable memory. `MoveFileExW` does
    // not retain those pointers after returning.
    let result = unsafe {
        MoveFileExW(
            source_wide.as_ptr(),
            target_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file_atomic(source: &Path, target: &Path) -> io::Result<()> {
    fs::rename(source, target)
}

#[cfg(test)]
mod tests {
    use super::{
        acquire_install_lock, install_id, load_install_state, write_install_state_atomic,
        DcsPatcherPaths, InstallState, ManagedFileOperation, ManagedFileState, TransactionState,
        PATCHER_STATE_SCHEMA_VERSION,
    };
    use fs2::FileExt;
    use kiki_core::paths::AppPaths;
    use serial_test::serial;
    use std::env;
    use std::fs::OpenOptions;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;

    struct EnvGuard {
        key: &'static str,
        old: Option<String>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let old = env::var(key).ok();
            env::set_var(key, value);
            Self { key, old }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.old {
                env::set_var(self.key, value);
            } else {
                env::remove_var(self.key);
            }
        }
    }

    #[test]
    #[serial]
    fn install_id_is_stable_and_ascii() {
        let first = install_id(
            Path::new(r"\\?\C:\Program Files\Eagle Dynamics\DCS World OpenBeta\\"),
            "OpenBeta",
        );
        let second = install_id(
            Path::new(r"c:/program files/eagle dynamics/dcs world openbeta"),
            "open beta",
        );

        assert_eq!(first, second);
        assert!(first.starts_with("openbeta-"));
        assert!(first
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'));
    }

    #[test]
    #[serial]
    fn patcher_paths_resolve_install_scoped_locations() {
        let temp = TempDir::new().unwrap();
        let _custom = EnvGuard::set("KIKI_DATA_DIR", temp.path().to_string_lossy().as_ref());
        let app_paths = AppPaths::resolve().unwrap();
        let patcher_paths = DcsPatcherPaths::from_app_paths(&app_paths);

        patcher_paths.ensure_dirs().unwrap();

        let dcs_root = Path::new(r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta");
        let installation_dir = patcher_paths.installation_dir(dcs_root, "openbeta");

        assert_eq!(patcher_paths.root, app_paths.dcs_patcher);
        assert_eq!(
            installation_dir.parent(),
            Some(patcher_paths.installations.as_path())
        );
        assert_eq!(
            patcher_paths.state_file(dcs_root, "openbeta"),
            installation_dir.join("state.json")
        );
        assert_eq!(
            patcher_paths.backups_dir(dcs_root, "openbeta"),
            installation_dir.join("backups")
        );
        assert_eq!(
            patcher_paths.lock_file(dcs_root, "openbeta"),
            patcher_paths.locks.join(format!(
                "{}.lock",
                patcher_paths.install_id(dcs_root, "openbeta")
            ))
        );
    }

    #[test]
    #[serial]
    fn install_state_atomic_roundtrip_and_overwrite() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("state.json");

        let mut state = InstallState::new(
            PathBuf::from(r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta"),
            PathBuf::from(r"C:\Users\Pilot\Saved Games\DCS.openbeta"),
            "openbeta",
        );
        state.detected_version = Some("2.9.10".to_string());
        state.entries.push(ManagedFileState {
            file_id: "RadioCommandDialogsPanel".to_string(),
            target_path: PathBuf::from(
                r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua",
            ),
            operation: ManagedFileOperation::Append,
            existed_before: true,
            backup_rel_path: Some(PathBuf::from(
                "backups/00-RadioCommandDialogsPanel.lua",
            )),
            sha256_before: Some("before".to_string()),
            sha256_after: Some("after".to_string()),
            backup_written: true,
            patch_applied: false,
            marker_format: None,
        });
        state.entries.push(ManagedFileState {
            file_id: "VAICOMPRO.export".to_string(),
            target_path: PathBuf::from(
                r"C:\Users\Pilot\Saved Games\DCS.openbeta\Scripts\VAICOMPRO\VAICOMPRO.export.lua",
            ),
            operation: ManagedFileOperation::Replace,
            existed_before: false,
            backup_rel_path: None,
            sha256_before: None,
            sha256_after: Some("after-export".to_string()),
            backup_written: false,
            patch_applied: false,
            marker_format: None,
        });

        write_install_state_atomic(&path, &state).unwrap();
        let loaded = load_install_state(&path).unwrap();
        assert_eq!(loaded.schema_version, PATCHER_STATE_SCHEMA_VERSION);
        assert_eq!(loaded, state);

        state.transaction_state = TransactionState::Committed;
        state.entries[0].patch_applied = true;
        write_install_state_atomic(&path, &state).unwrap();

        let updated = load_install_state(&path).unwrap();
        assert_eq!(updated.transaction_state, TransactionState::Committed);
        assert!(updated.entries[0].patch_applied);
        assert_eq!(updated, state);
    }

    #[test]
    #[serial]
    fn install_lock_is_exclusive() {
        let temp = TempDir::new().unwrap();
        let lock_path = temp.path().join("patch.lock");

        let guard = acquire_install_lock(&lock_path).unwrap();
        let second = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();

        assert!(second.try_lock_exclusive().is_err());

        drop(guard);
        assert!(lock_path.exists());
        second.unlock().ok();
    }
}
