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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApplicationRole {
    Frontend,
    Integration,
}

impl ApplicationRole {
    pub(crate) fn from_target(target: &str) -> Option<Self> {
        match target {
            "kiki-frontend" => Some(Self::Frontend),
            "kiki-integration" | "kiki-desktop" => Some(Self::Integration),
            _ => None,
        }
    }

    pub(crate) fn presentation(self) -> (&'static str, &'static str) {
        match self {
            Self::Frontend => ("com.kiki.desktop", "Kiki"),
            Self::Integration => ("com.kiki.integration", "Kiki Integration"),
        }
    }

    pub(crate) fn mode(self) -> DeploymentMode {
        match self {
            Self::Frontend => DeploymentMode::RioClient,
            Self::Integration => DeploymentMode::LocalRuntime,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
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
    fixed: bool,
}

impl BootstrapState {
    pub(crate) fn fixed(role: ApplicationRole, paths: &kiki_core::paths::AppPaths) -> Self {
        let path = match role {
            ApplicationRole::Frontend => paths.config.join("frontend.json"),
            ApplicationRole::Integration => paths.settings_file(),
        };
        Self {
            snapshot: Mutex::new(BootstrapSnapshot {
                current_mode: Some(role.mode()),
                pending_restart_mode: None,
                restart_required: false,
                error: None,
                config_path: path.display().to_string(),
            }),
            path,
            fixed: true,
        }
    }

    #[cfg(test)]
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
            fixed: false,
        }
    }

    #[cfg(test)]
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
                fixed: false,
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
        if self.fixed {
            return Err(DesktopCommandError::state(
                DesktopErrorCode::DeploymentConfig,
                "Application role is fixed by the launch target",
            ));
        }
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

#[cfg(test)]
fn read_mode(path: &Path) -> io::Result<DeploymentMode> {
    let contents = match crate::bootstrap_file::read_config_text(path)? {
        Some(contents) => contents,
        None => return Ok(DeploymentMode::LocalRuntime),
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
    struct Fixture {
        root: tempfile::TempDir,
        path: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::Builder::new()
                .prefix("kiki-bootstrap-")
                .tempdir()
                .unwrap();
            let path = root.path().join("config/desktop-client.json");
            Self { root, path }
        }
    }

    #[test]
    fn missing_defaults_and_invalid_values_fail_closed() {
        let fixture = Fixture::new();
        let path = fixture.path.clone();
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
    }
    #[test]
    fn unreadable_configuration_is_a_visible_error() {
        let fixture = Fixture::new();
        let path = fixture.path.clone();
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
    }
    #[cfg(unix)]
    #[test]
    fn dangling_config_symlink_is_not_treated_as_missing() {
        let fixture = Fixture::new();
        let path = fixture.path.clone();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(path.with_extension("missing"), &path).unwrap();
        assert_eq!(BootstrapState::at(path.clone()).mode(), None);
    }
    #[test]
    fn save_requires_restart_and_reloads_fresh_mode() {
        let fixture = Fixture::new();
        let path = fixture.path.clone();
        let state = BootstrapState::at(path.clone());
        let saved = state.save(DeploymentMode::RioClient, None).unwrap();
        assert_eq!(saved.current_mode, Some(DeploymentMode::LocalRuntime));
        assert!(saved.restart_required);
        assert_eq!(
            BootstrapState::at(path.clone()).mode(),
            Some(DeploymentMode::RioClient)
        );
    }
    #[test]
    fn failed_save_keeps_running_mode_and_has_no_pending_claim() {
        let fixture = Fixture::new();
        let target = fixture.path.clone();
        let state = BootstrapState::at(target.clone());
        let blocked = target.parent().unwrap();
        fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        fs::write(blocked, "not a directory").unwrap();
        assert!(state.save(DeploymentMode::RioClient, None).is_err());
        assert_eq!(state.mode(), Some(DeploymentMode::LocalRuntime));
        assert!(!state.snapshot.lock().restart_required);
    }

    #[test]
    fn mode_change_closes_client_and_repeated_launch_reloads_persisted_choice() {
        let fixture = Fixture::new();
        let path = fixture.path.clone();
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
    }

    #[test]
    fn parallel_fixtures_preserve_siblings_during_cleanup() {
        use std::sync::{Arc, Barrier};

        const WORKERS: usize = 16;
        let start = Arc::new(Barrier::new(WORKERS));
        let mut fixtures = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..WORKERS)
                .map(|index| {
                    let start = Arc::clone(&start);
                    scope.spawn(move || {
                        start.wait();
                        let fixture = Fixture::new();
                        let state = BootstrapState::at(fixture.path.clone());
                        if index % 2 == 0 {
                            state.save(DeploymentMode::RioClient, None).unwrap();
                        } else {
                            fs::write(fixture.path.parent().unwrap(), "not a directory").unwrap();
                            assert!(state.save(DeploymentMode::RioClient, None).is_err());
                            assert_eq!(state.mode(), Some(DeploymentMode::LocalRuntime));
                            assert!(!state.snapshot.lock().restart_required);
                        }
                        fixture
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect::<Vec<_>>()
        });
        let roots: Vec<_> = fixtures
            .iter()
            .map(|fixture| fixture.root.path().to_path_buf())
            .collect();
        let unique: std::collections::HashSet<_> = roots.iter().collect();
        assert_eq!(unique.len(), WORKERS);

        let first = fixtures.remove(0);
        first.root.close().unwrap();
        assert!(!roots[0].exists());
        for (index, fixture) in fixtures.into_iter().enumerate() {
            assert!(fixture.root.path().is_dir());
            if (index + 1) % 2 == 0 {
                assert_eq!(
                    BootstrapState::at(fixture.path.clone()).mode(),
                    Some(DeploymentMode::RioClient)
                );
            } else {
                assert_eq!(
                    fs::read_to_string(fixture.path.parent().unwrap()).unwrap(),
                    "not a directory"
                );
            }
            fixture.root.close().unwrap();
        }
        assert!(roots.iter().all(|root| !root.exists()));
    }
}
