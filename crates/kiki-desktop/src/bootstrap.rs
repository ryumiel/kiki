//! Deployment choice is read before constructing any local runtime services.
use crate::{
    client::ClientState,
    error::{DesktopCommandError, DesktopErrorCode},
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager, State};
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../desktop/src/contracts/")]
pub enum DeploymentMode {
    #[default]
    LocalRuntime,
    RioClient,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Config {
    deployment_mode: DeploymentMode,
}

#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../../desktop/src/contracts/")]
pub struct BootstrapSnapshot {
    pub current_mode: Option<DeploymentMode>,
    pub pending_restart_mode: Option<DeploymentMode>,
    pub restart_required: bool,
    pub error: Option<String>,
    pub config_path: String,
}

pub struct BootstrapState {
    pub snapshot: Mutex<BootstrapSnapshot>,
    path: PathBuf,
}

impl BootstrapState {
    pub fn load() -> Self {
        match kiki_core::paths::AppPaths::resolve() {
            Ok(paths) => Self::at(paths.config.join("desktop-client.json")),
            Err(error) => Self::error(
                PathBuf::from("desktop-client.json"),
                format!("cannot resolve Kiki data directory: {error}"),
            ),
        }
    }

    fn error(path: PathBuf, message: String) -> Self {
        Self {
            snapshot: Mutex::new(BootstrapSnapshot {
                current_mode: None,
                pending_restart_mode: None,
                restart_required: false,
                error: Some(format!(
                    "failed to load {}: {message}; check the file and restart Kiki",
                    path.display()
                )),
                config_path: path.display().to_string(),
            }),
            path,
        }
    }

    pub fn at(path: PathBuf) -> Self {
        match read_mode(&path) {
            Ok(mode) => Self {
                snapshot: Mutex::new(BootstrapSnapshot {
                    current_mode: Some(mode),
                    pending_restart_mode: None,
                    restart_required: false,
                    error: None,
                    config_path: path.display().to_string(),
                }),
                path,
            },
            Err(error) => Self::error(path, error.to_string()),
        }
    }

    pub fn mode(&self) -> Option<DeploymentMode> {
        self.snapshot.lock().current_mode
    }

    pub fn save(
        &self,
        mode: DeploymentMode,
        client: Option<&ClientState>,
    ) -> Result<BootstrapSnapshot, DesktopCommandError> {
        let mut snapshot = self.snapshot.lock();
        let current = snapshot.current_mode.ok_or_else(|| {
            DesktopCommandError::state(
                DesktopErrorCode::DeploymentConfig,
                "fix desktop-client.json and restart Kiki before changing mode",
            )
        })?;
        if !snapshot.restart_required && current == mode {
            return Ok(snapshot.clone());
        }
        persist(&self.path, mode).map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::DeploymentConfig,
                format!("could not save {}: {e}", self.path.display()),
            )
        })?;
        if let Some(client) = client {
            client.end();
            client.close_for_restart();
        }
        snapshot.pending_restart_mode = Some(mode);
        snapshot.restart_required = true;
        Ok(snapshot.clone())
    }
}

fn read_mode(path: &Path) -> io::Result<DeploymentMode> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match fs::symlink_metadata(path) {
                Ok(_) => Err(error),
                Err(metadata_error) if metadata_error.kind() == io::ErrorKind::NotFound => {
                    Ok(DeploymentMode::LocalRuntime)
                }
                Err(metadata_error) => Err(metadata_error),
            }
        }
        Err(error) => return Err(error),
    };
    serde_json::from_str::<Config>(&contents)
        .map(|config| config.deployment_mode)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn persist(path: &Path, mode: DeploymentMode) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing config directory"))?;
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(&Config {
        deployment_mode: mode,
    })?;
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let temp = parent.join(format!(
        ".desktop-client-{}-{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let mut created = false;
    let result = (|| {
        use std::io::Write;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        created = true;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[tauri::command]
pub fn get_bootstrap(state: State<'_, BootstrapState>) -> BootstrapSnapshot {
    state.snapshot.lock().clone()
}

#[tauri::command]
pub fn save_deployment_mode(
    mode: DeploymentMode,
    state: State<'_, BootstrapState>,
    app: AppHandle,
) -> Result<BootstrapSnapshot, DesktopCommandError> {
    state.save(mode, app.try_state::<ClientState>().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn path() -> PathBuf {
        std::env::temp_dir()
            .join(format!(
                "kiki-bootstrap-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ))
            .join("config/desktop-client.json")
    }
    #[test]
    fn missing_defaults_and_invalid_values_fail_closed() {
        let path = path();
        assert_eq!(
            BootstrapState::at(path.clone()).mode(),
            Some(DeploymentMode::LocalRuntime)
        );
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for data in [
            "",
            "{}",
            "{\"deployment_mode\":\"other\"}",
            "{\"deployment_mode\":\"rio_client\",\"endpoint\":\"x\"}",
        ] {
            fs::write(&path, data).unwrap();
            assert_eq!(BootstrapState::at(path.clone()).mode(), None);
        }
        fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
    #[test]
    fn unreadable_configuration_is_a_visible_error() {
        let path = path();
        fs::create_dir_all(&path).unwrap();
        let state = BootstrapState::at(path.clone());
        assert_eq!(state.mode(), None);
        assert!(state
            .snapshot
            .lock()
            .error
            .as_ref()
            .unwrap()
            .contains("desktop-client.json"));
        fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn dangling_config_symlink_is_not_treated_as_missing() {
        let path = path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(path.with_extension("missing"), &path).unwrap();
        assert_eq!(BootstrapState::at(path.clone()).mode(), None);
        fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
    #[test]
    fn save_requires_restart_and_reloads_fresh_mode() {
        let path = path();
        let state = BootstrapState::at(path.clone());
        let saved = state.save(DeploymentMode::RioClient, None).unwrap();
        assert_eq!(saved.current_mode, Some(DeploymentMode::LocalRuntime));
        assert!(saved.restart_required);
        assert_eq!(
            BootstrapState::at(path.clone()).mode(),
            Some(DeploymentMode::RioClient)
        );
        fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
    #[test]
    fn failed_save_keeps_running_mode_and_has_no_pending_claim() {
        let target = path();
        let state = BootstrapState::at(target.clone());
        let blocked = target.parent().unwrap();
        fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        fs::write(blocked, "not a directory").unwrap();
        assert!(state.save(DeploymentMode::RioClient, None).is_err());
        assert_eq!(state.mode(), Some(DeploymentMode::LocalRuntime));
        assert!(!state.snapshot.lock().restart_required);
        fs::remove_dir_all(blocked.parent().unwrap()).unwrap();
    }

    #[test]
    fn mode_change_closes_client_and_repeated_launch_reloads_persisted_choice() {
        let path = path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{\"deployment_mode\":\"rio_client\"}").unwrap();
        for _ in 0..3 {
            let state = BootstrapState::at(path.clone());
            assert_eq!(state.mode(), Some(DeploymentMode::RioClient));
            let client = ClientState::ready_fixture("fixture".into(), false);
            client.start().unwrap();
            state
                .save(DeploymentMode::LocalRuntime, Some(&client))
                .unwrap();
            assert!(!client.snapshot().operation_active);
            assert!(client.snapshot().restart_required);
            state
                .save(DeploymentMode::RioClient, Some(&client))
                .unwrap();
            assert!(client.start().is_err());
        }
        fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
}
