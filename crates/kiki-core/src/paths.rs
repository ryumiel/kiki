use std::io;
use std::path::{Path, PathBuf};

pub(crate) const INTEGRATION_ADMIN_ENDPOINT: &str = "runtime/integration-admin/integration.sock";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppMode {
    Dev,
    Installed,
    Custom(PathBuf),
}

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub root: PathBuf,
    pub config: PathBuf,
    pub logs: PathBuf,
    pub dcs_backups: PathBuf,
    pub dcs_patcher: PathBuf,
    pub runtime: PathBuf,
    pub sessions: PathBuf,
    pub mode: AppMode,
}

impl AppPaths {
    pub fn resolve() -> io::Result<Self> {
        let exe_path = std::env::current_exe()?;
        Self::resolve_from_exe(&exe_path)
    }

    fn resolve_from_exe(exe_path: &Path) -> io::Result<Self> {
        if let Ok(custom_root) = std::env::var("KIKI_DATA_DIR") {
            if !custom_root.trim().is_empty() {
                let root = PathBuf::from(custom_root);
                return Ok(Self::from_root(root.clone(), AppMode::Custom(root)));
            }
        }

        if std::env::var("KIKI_DEV").as_deref() == Ok("1") {
            if let Some(repo_root) = find_repo_root_from(exe_path) {
                let root = repo_root.join(".kiki-dev");
                return Ok(Self::from_root(root, AppMode::Dev));
            }
        }

        if is_target_build_path(exe_path) {
            if let Some(repo_root) = find_repo_root_from(exe_path) {
                let root = repo_root.join(".kiki-dev");
                return Ok(Self::from_root(root, AppMode::Dev));
            }
        }

        let root = installed_root()?;
        Ok(Self::from_root(root, AppMode::Installed))
    }

    pub fn ensure_dirs(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        std::fs::create_dir_all(&self.config)?;
        std::fs::create_dir_all(&self.logs)?;
        std::fs::create_dir_all(&self.dcs_backups)?;
        std::fs::create_dir_all(&self.dcs_patcher)?;
        std::fs::create_dir_all(&self.runtime)?;
        std::fs::create_dir_all(&self.sessions)?;
        std::fs::create_dir_all(self.root.join("aircraft"))?;
        Ok(())
    }

    pub fn aircraft_dir(&self, aircraft_id: &str) -> PathBuf {
        self.root.join("aircraft").join(aircraft_id)
    }

    pub fn integration_admin_endpoint(&self) -> PathBuf {
        self.root.join(INTEGRATION_ADMIN_ENDPOINT)
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    pub fn env_file(&self) -> PathBuf {
        self.config.join(".env")
    }

    fn from_root(root: PathBuf, mode: AppMode) -> Self {
        Self {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            root,
            mode,
        }
    }
}

pub fn find_repo_root_from(start: &Path) -> Option<PathBuf> {
    let mut current = if start.is_file() {
        start.parent()
    } else {
        Some(start)
    };

    while let Some(dir) = current {
        if dir.join("Cargo.toml").is_file() {
            return Some(dir.to_path_buf());
        }
        current = dir.parent();
    }

    None
}

fn is_target_build_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('\\', "/").to_lowercase();
    normalized.contains("/target/debug/")
        || normalized.contains("/target/release/")
        || normalized.ends_with("/target/debug")
        || normalized.ends_with("/target/release")
}

/// Resolve the intent definitions directory path.
///
/// Resolution order:
/// 1. `INTENT_DEFINITIONS_DIR` env var (if set and points to an existing directory)
/// 2. `find_repo_root_from(current_exe)` + `/contracts/intents`
/// 3. `find_repo_root_from(current_dir)` + `/contracts/intents`
/// 4. Relative `contracts/intents/` fallback
pub fn resolve_intent_definitions_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("INTENT_DEFINITIONS_DIR") {
        let path = PathBuf::from(&dir);
        if path.is_dir() {
            return path;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(root) = find_repo_root_from(&exe) {
            let candidate = root.join("contracts").join("intents");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(root) = find_repo_root_from(&cwd) {
            let candidate = root.join("contracts").join("intents");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    PathBuf::from("contracts/intents")
}

fn installed_root() -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
        Ok(PathBuf::from(app_data).join("Kiki"))
    }

    #[cfg(unix)]
    {
        if let Ok(xdg_data_home) = std::env::var("XDG_DATA_HOME") {
            if !xdg_data_home.trim().is_empty() {
                return Ok(PathBuf::from(xdg_data_home).join("kiki"));
            }
        }

        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return Ok(PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("kiki"));
            }
        }

        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Unable to resolve installed data directory: HOME is not set",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{AppMode, AppPaths};
    use serial_test::serial;
    use std::env;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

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

        fn remove(key: &'static str) -> Self {
            let old = env::var(key).ok();
            env::remove_var(key);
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

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let mut path = env::temp_dir();
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should move forward")
            .as_nanos();
        path.push(format!("kiki-paths-{prefix}-{stamp}"));
        path
    }

    #[test]
    #[serial]
    fn resolves_custom_dir_from_kiki_data_dir() {
        let custom_root = unique_temp_dir("custom");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", custom_root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let resolved = AppPaths::resolve().expect("resolve should work");
        assert_eq!(resolved.root, custom_root);
        assert_eq!(resolved.mode, AppMode::Custom(custom_root));
    }

    #[test]
    #[serial]
    fn kiki_data_dir_takes_priority_over_kiki_dev() {
        let custom_root = unique_temp_dir("priority");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", custom_root.to_string_lossy().as_ref());
        let _dev = EnvGuard::set("KIKI_DEV", "1");

        let resolved = AppPaths::resolve().expect("resolve should work");
        assert_eq!(resolved.root, custom_root);
        assert_eq!(resolved.mode, AppMode::Custom(custom_root));
    }

    #[test]
    #[serial]
    fn resolves_dev_dir_when_kiki_dev_is_set() {
        let _custom = EnvGuard::remove("KIKI_DATA_DIR");
        let _dev = EnvGuard::set("KIKI_DEV", "1");

        // A fresh CARGO_TARGET_DIR may put this test binary outside the repo.
        // Supply the repo/executable precondition instead of relying on its location.
        let repo = tempfile::tempdir().expect("fixture repo should be allocated");
        std::fs::write(
            repo.path().join("Cargo.toml"),
            "[package]\nname = \"fixture\"\n",
        )
        .expect("fixture manifest should be written");
        let bin = repo.path().join("bin");
        std::fs::create_dir(&bin).expect("fixture bin directory should be created");
        let exe = bin.join("kiki-core-test");
        std::fs::write(&exe, "fixture executable").expect("fixture executable should be written");

        let resolved = AppPaths::resolve_from_exe(&exe).expect("resolve should work");
        assert!(resolved.root.ends_with(".kiki-dev"));
        assert_eq!(resolved.root, repo.path().join(".kiki-dev"));
        assert_eq!(resolved.mode, AppMode::Dev);
    }

    #[test]
    #[serial]
    fn resolves_platform_installed_fallback() {
        let _custom = EnvGuard::remove("KIKI_DATA_DIR");
        let _dev = EnvGuard::remove("KIKI_DEV");

        let fake_exe = PathBuf::from("/opt/kiki/bin/naval-aviation-core");
        let resolved = AppPaths::resolve_from_exe(&fake_exe).expect("resolve should work");
        let path_str = resolved.root.to_string_lossy().to_lowercase();

        #[cfg(unix)]
        assert!(
            path_str.contains("/kiki") || path_str.contains("/.local/share/kiki"),
            "Expected XDG/HOME fallback path, got: {path_str}"
        );

        #[cfg(windows)]
        assert!(
            path_str.contains("kiki"),
            "Expected APPDATA fallback path, got: {path_str}"
        );

        assert_eq!(resolved.mode, AppMode::Installed);
    }

    #[test]
    #[serial]
    fn resolves_dev_dir_when_exe_is_in_target_tree() {
        let _custom = EnvGuard::remove("KIKI_DATA_DIR");
        let _dev = EnvGuard::remove("KIKI_DEV");

        let repo_root = unique_temp_dir("repo-root");
        std::fs::create_dir_all(repo_root.join("target").join("debug")).unwrap();
        std::fs::write(repo_root.join("Cargo.toml"), "[package]\nname = \"tmp\"\n").unwrap();

        let fake_exe = repo_root
            .join("target")
            .join("debug")
            .join("naval-aviation-core");

        let resolved = AppPaths::resolve_from_exe(&fake_exe).expect("resolve should work");
        assert_eq!(resolved.mode, AppMode::Dev);
        assert_eq!(resolved.root, repo_root.join(".kiki-dev"));
    }

    #[test]
    #[serial]
    fn ensure_dirs_creates_required_subdirectories() {
        let root = unique_temp_dir("ensure");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let resolved = AppPaths::resolve().expect("resolve should work");
        resolved
            .ensure_dirs()
            .expect("ensure_dirs should create all folders");

        assert!(resolved.config.exists());
        assert!(resolved.logs.exists());
        assert!(resolved.dcs_backups.exists());
        assert!(resolved.dcs_patcher.exists());
        assert!(resolved.runtime.exists());
        assert!(resolved.sessions.exists());
    }

    #[test]
    #[serial]
    fn dcs_patcher_dir_is_under_root() {
        let root = unique_temp_dir("patcher-dir");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let resolved = AppPaths::resolve().expect("resolve should work");
        assert_eq!(resolved.dcs_patcher, resolved.root.join("dcs-patcher"));
    }

    #[test]
    #[serial]
    fn settings_file_is_under_config_directory() {
        let root = unique_temp_dir("settings");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let resolved = AppPaths::resolve().expect("resolve should work");
        assert_eq!(
            resolved.settings_file(),
            resolved.config.join("settings.json")
        );
    }

    #[test]
    #[serial]
    fn aircraft_dir_returns_correct_path() {
        let root = unique_temp_dir("aircraft");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let resolved = AppPaths::resolve().expect("resolve should work");
        assert_eq!(
            resolved.aircraft_dir("F-14"),
            resolved.root.join("aircraft").join("F-14")
        );
    }

    #[test]
    #[serial]
    fn ensure_dirs_creates_aircraft_base_directory() {
        let root = unique_temp_dir("aircraft-ensure");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_string_lossy().as_ref());
        let _dev = EnvGuard::remove("KIKI_DEV");

        let resolved = AppPaths::resolve().expect("resolve should work");
        resolved
            .ensure_dirs()
            .expect("ensure_dirs should create all folders");

        assert!(resolved.root.join("aircraft").exists());
    }
}
