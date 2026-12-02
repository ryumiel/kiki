use std::io;
use std::path::{Component, Path, PathBuf};

pub(crate) const INTEGRATION_ADMIN_ENDPOINT: &str = "runtime/integration-admin/integration.sock";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppMode {
    Dev,
    Installed,
    Custom(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsApp {
    Frontend,
    Integration,
}

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub root: PathBuf,
    pub frontend_settings_root: PathBuf,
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
        let mut paths = if let Some(root) = nonempty_path("KIKI_DATA_DIR") {
            validate_settings_root(&root)?;
            Self::from_root(root.clone(), AppMode::Custom(root))
        } else if let Some(repo) = development_checkout(exe_path)? {
            let mut paths = Self::from_root(development_root(&repo)?, AppMode::Dev);
            let checkout_data = repo.join(".kiki-dev");
            paths.dcs_backups = checkout_data.join("dcs-backups");
            paths.dcs_patcher = checkout_data.join("dcs-patcher");
            paths
        } else {
            Self::from_root(installed_root()?, AppMode::Installed)
        };

        paths.protected_settings_root(SettingsApp::Integration)?;
        if let Some(logs) = Self::log_directory_override() {
            paths.logs = logs;
        }
        if let Some(sessions) = nonempty_path("KIKI_SESSION_DIR") {
            paths.sessions = sessions;
        }
        Ok(paths)
    }

    /// Return the base directory supplied to the app's guarded storage owner.
    /// The owner validates the namespace and chooses its files and lock.
    pub fn protected_settings_root(&self, app: SettingsApp) -> io::Result<&Path> {
        let root = match app {
            SettingsApp::Frontend => &self.frontend_settings_root,
            SettingsApp::Integration => &self.root,
        };
        validate_settings_root(root)?;
        Ok(root)
    }

    pub fn log_directory_override() -> Option<PathBuf> {
        nonempty_path("KIKI_LOG_DIR")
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
        let mut frontend_name = root.file_name().unwrap_or_default().to_os_string();
        frontend_name.push("-frontend");
        Self {
            frontend_settings_root: root.with_file_name(frontend_name),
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

fn validate_settings_root(root: &Path) -> io::Result<()> {
    if !root.is_absolute()
        || root.file_name().is_none()
        || root.components().any(|part| part == Component::ParentDir)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "protected settings require an absolute application directory without parent traversal",
        ));
    }
    #[cfg(windows)]
    if !has_windows_protected_components(root) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "protected settings require a local Windows drive and valid directory names",
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn has_windows_protected_components(root: &Path) -> bool {
    use std::{os::windows::ffi::OsStrExt, path::Prefix};

    let mut components = root.components();
    matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && matches!(components.next(), Some(Component::RootDir))
        && components.all(|component| {
            let Component::Normal(name) = component else {
                return false;
            };
            let units = name.encode_wide();
            let mut last = None;
            for unit in units {
                if matches!(unit, 0 | 47 | 58) {
                    return false;
                }
                last = Some(unit);
            }
            last.is_some_and(|unit| !matches!(unit, 32 | 46))
        })
}

fn nonempty_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

fn development_checkout(exe_path: &Path) -> io::Result<Option<PathBuf>> {
    if std::env::var_os("CARGO").is_some() {
        if let Some(checkout) = nonempty_path("CARGO_MANIFEST_DIR")
            .as_deref()
            .and_then(find_development_checkout)
        {
            return Ok(Some(checkout));
        }
    }
    let built_in_checkout = is_target_build_path(exe_path)
        .then(|| find_development_checkout(exe_path))
        .flatten();
    if built_in_checkout.is_some() {
        return Ok(built_in_checkout);
    }
    if std::env::var("KIKI_DEV").as_deref() == Ok("1") {
        return find_development_checkout(exe_path)
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .as_deref()
                    .and_then(find_development_checkout)
            })
            .map(Some)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "KIKI_DEV requires a checkout")
            });
    }
    Ok(None)
}

fn find_development_checkout(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("kiki-rio/go.mod").is_file())
        .map(Path::to_path_buf)
}

fn development_root(checkout: &Path) -> io::Result<PathBuf> {
    let checkout = std::fs::canonicalize(checkout)?;
    let name = checkout.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "development checkout path must be Unicode",
        )
    })?;
    #[cfg(windows)]
    let normalized = windows_checkout_name(name);
    #[cfg(windows)]
    let name = normalized.as_str();
    let fingerprint = fnv1a_64_hex(name);

    #[cfg(target_os = "macos")]
    {
        let profile = nonempty_path("XDG_DATA_HOME")
            .or_else(|| nonempty_path("HOME"))
            .filter(|profile| profile.is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "unable to resolve an absolute development profile directory",
                )
            })?;
        Ok(darwin_development_root(&profile, &fingerprint))
    }
    #[cfg(not(target_os = "macos"))]
    Ok(installed_root()?
        .with_file_name("kiki-dev")
        .join(fingerprint))
}

#[cfg(windows)]
fn windows_checkout_name(name: &str) -> String {
    let name = name.replace('\\', "/").to_lowercase();
    if let Some(unc) = name.strip_prefix("//?/unc/") {
        format!("//{unc}")
    } else {
        name.strip_prefix("//?/").unwrap_or(&name).to_owned()
    }
}

#[cfg(any(target_os = "macos", test))]
fn darwin_development_root(profile: &Path, fingerprint: &str) -> PathBuf {
    // Keep the private administration socket within Darwin's native pathname budget.
    profile.join(format!(".kd-{fingerprint}"))
}

/// A stable fingerprint for path names, independent of the process hash seed.
pub fn fnv1a_64_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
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
    let root = nonempty_path("APPDATA").map(|base| base.join("Kiki"));
    #[cfg(unix)]
    let root = nonempty_path("XDG_DATA_HOME")
        .map(|base| base.join("kiki"))
        .or_else(|| nonempty_path("HOME").map(|base| base.join(".local/share/kiki")));

    root.filter(|path| path.is_absolute()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "unable to resolve an absolute per-user application directory",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{development_root, AppMode, AppPaths, SettingsApp};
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

    fn mark_development_checkout(root: &std::path::Path) {
        std::fs::create_dir_all(root.join("kiki-rio")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[workspace]").unwrap();
        std::fs::write(root.join("kiki-rio/go.mod"), "module example.test/kiki-rio").unwrap();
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
    fn rejects_raw_custom_root_before_normalizing_away_parent_components() {
        let temp = tempfile::tempdir().unwrap();
        let neighbor = temp.path().join("protected");
        std::fs::create_dir(&neighbor).unwrap();
        let marker = neighbor.join("existing");
        std::fs::write(&marker, "untouched").unwrap();
        let traversal = temp.path().join("missing").join("..").join("protected");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", traversal.to_str().unwrap());
        assert_eq!(
            AppPaths::resolve().unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert_eq!(std::fs::read_to_string(marker).unwrap(), "untouched");
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn rejects_drive_relative_custom_root() {
        let _custom = EnvGuard::set("KIKI_DATA_DIR", r"C:relative-fixture");
        assert_eq!(
            AppPaths::resolve().unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[cfg(windows)]
    #[test]
    #[serial]
    fn rejects_custom_roots_without_a_local_application_directory() {
        for root in [
            r"\fixture",
            "C:\\",
            r"\\server\share\fixture",
            r"C:\fixture.",
        ] {
            let _custom = EnvGuard::set("KIKI_DATA_DIR", root);
            assert_eq!(
                AppPaths::resolve().unwrap_err().kind(),
                std::io::ErrorKind::InvalidInput,
                "{root}"
            );
        }
    }

    #[test]
    #[serial]
    fn cargo_run_resolves_checkout_with_external_target_dir() {
        let _custom = EnvGuard::remove("KIKI_DATA_DIR");
        let _dev = EnvGuard::remove("KIKI_DEV");
        let _cargo = EnvGuard::set("CARGO", "cargo");
        let repo = tempfile::tempdir().unwrap();
        let manifest = repo.path().join("crates/kiki-integration");
        std::fs::create_dir_all(&manifest).unwrap();
        mark_development_checkout(repo.path());
        let _manifest = EnvGuard::set("CARGO_MANIFEST_DIR", manifest.to_str().unwrap());
        let external = tempfile::tempdir().unwrap();
        let exe = external.path().join("debug/kiki-integration");
        let resolved = AppPaths::resolve_from_exe(&exe).unwrap();
        assert_eq!(resolved.mode, AppMode::Dev);
        assert_eq!(resolved.root, development_root(repo.path()).unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_non_unicode_checkout_before_fingerprinting() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let temp = tempfile::tempdir().unwrap();
        let alias = temp.path().join(OsStr::from_bytes(b"bad-\xff"));
        std::fs::create_dir(&alias).unwrap();
        assert_eq!(
            development_root(&alias).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn darwin_default_development_socket_fits_a_long_home() {
        let profile = std::path::Path::new("/Users/developer-with-long-home-name");
        let root = super::darwin_development_root(profile, "0123456789abcdef");
        let endpoint = root.join(super::INTEGRATION_ADMIN_ENDPOINT);
        assert!(endpoint.as_os_str().len() < 104, "{endpoint:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_checkout_name_matches_verbatim_and_normal_spellings() {
        assert_eq!(
            super::windows_checkout_name(r"\\?\D:\Source\Kiki"),
            "d:/source/kiki"
        );
        assert_eq!(
            super::windows_checkout_name(r"D:\Source\Kiki"),
            "d:/source/kiki"
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn development_uses_the_same_fingerprint_through_a_checkout_alias() {
        let temp = tempfile::tempdir().unwrap();
        let checkout = temp.path().join("checkout");
        std::fs::create_dir(&checkout).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&checkout, &alias).unwrap();
        assert_eq!(
            development_root(&alias).unwrap(),
            development_root(&checkout).unwrap()
        );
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
        let _cargo = EnvGuard::remove("CARGO");
        let _custom = EnvGuard::remove("KIKI_DATA_DIR");
        let _dev = EnvGuard::set("KIKI_DEV", "1");

        // A fresh CARGO_TARGET_DIR may put this test binary outside the repo.
        // Supply the repo/executable precondition instead of relying on its location.
        let repo = tempfile::tempdir().expect("fixture repo should be allocated");
        mark_development_checkout(repo.path());
        let member = repo.path().join("crates/fixture");
        let bin = member.join("bin");
        std::fs::create_dir_all(&bin).expect("fixture bin directory should be created");
        std::fs::write(member.join("Cargo.toml"), "[package]\nname = \"fixture\"\n")
            .expect("fixture manifest should be written");
        let exe = bin.join("kiki-core-test");
        std::fs::write(&exe, "fixture executable").expect("fixture executable should be written");

        let resolved = AppPaths::resolve_from_exe(&exe).expect("resolve should work");
        assert_eq!(resolved.root, development_root(repo.path()).unwrap());
        assert_eq!(resolved.mode, AppMode::Dev);
        let _installed_mode = EnvGuard::remove("KIKI_DEV");
        let installed = AppPaths::resolve_from_exe(&repo.path().join("installed.exe")).unwrap();
        for app in [SettingsApp::Frontend, SettingsApp::Integration] {
            let development = resolved.protected_settings_root(app).unwrap();
            assert!(development.is_absolute());
            assert_ne!(development, installed.protected_settings_root(app).unwrap());
        }
        assert_ne!(
            resolved.integration_admin_endpoint(),
            installed.integration_admin_endpoint()
        );
        assert_ne!(
            resolved
                .protected_settings_root(SettingsApp::Frontend)
                .unwrap(),
            resolved
                .protected_settings_root(SettingsApp::Integration)
                .unwrap()
        );
        assert_eq!(
            resolved.dcs_backups,
            repo.path().join(".kiki-dev/dcs-backups")
        );
    }

    #[test]
    #[serial]
    fn resolves_platform_installed_fallback() {
        let _cargo = EnvGuard::remove("CARGO");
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
        let _cargo = EnvGuard::remove("CARGO");
        let _custom = EnvGuard::remove("KIKI_DATA_DIR");
        let _dev = EnvGuard::remove("KIKI_DEV");

        let repo = tempfile::tempdir().unwrap();
        mark_development_checkout(repo.path());
        let member = repo.path().join("crates/fixture");
        let target = member.join("target/debug");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(member.join("Cargo.toml"), "[package]\nname = \"fixture\"\n").unwrap();
        let fake_exe = target.join("naval-aviation-core");

        let resolved = AppPaths::resolve_from_exe(&fake_exe).expect("resolve should work");
        assert_eq!(resolved.mode, AppMode::Dev);
        assert_eq!(resolved.root, development_root(repo.path()).unwrap());
    }

    #[test]
    #[serial]
    fn output_overrides_are_independent_of_the_protected_namespace() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("integration");
        let logs = tmp.path().join("logs");
        let sessions = tmp.path().join("sessions");
        let _custom = EnvGuard::set("KIKI_DATA_DIR", root.to_str().unwrap());
        let _logs = EnvGuard::set("KIKI_LOG_DIR", logs.to_str().unwrap());
        let _sessions = EnvGuard::set("KIKI_SESSION_DIR", sessions.to_str().unwrap());

        let original = AppPaths::resolve().unwrap();
        assert_eq!(original.logs, logs);
        assert_eq!(original.sessions, sessions);
        assert_eq!(original.runtime, root.join("runtime"));
        assert_eq!(original.dcs_backups, root.join("dcs-backups"));

        for (variable, change_logs) in [("KIKI_LOG_DIR", true), ("KIKI_SESSION_DIR", false)] {
            let replacement = tmp.path().join(variable);
            let _override = EnvGuard::set(variable, replacement.to_str().unwrap());
            let reopened = AppPaths::resolve().unwrap();
            assert_eq!(
                reopened.logs,
                if change_logs { &replacement } else { &logs }.as_path()
            );
            assert_eq!(
                reopened.sessions,
                if change_logs { &sessions } else { &replacement }.as_path()
            );
            for app in [SettingsApp::Frontend, SettingsApp::Integration] {
                assert_eq!(
                    reopened.protected_settings_root(app).unwrap(),
                    original.protected_settings_root(app).unwrap()
                );
            }
            assert_eq!(
                reopened.integration_admin_endpoint(),
                original.integration_admin_endpoint()
            );
        }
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
