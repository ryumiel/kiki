//! Resolves the DCS-BIOS JSON control-definition directory at runtime.
//!
//! Resolution cascade:
//! 1. Explicit `settings_saved_games_path` override (if the resulting directory exists).
//! 2. `USERPROFILE`-based auto-detection (Windows only, when `auto_detect` is `true`).
//! 3. `None` with a `warn!()` when no valid path is found.
//!
//! NOTE: The `USERPROFILE`-based probing (~15 lines) is intentionally parallel to
//! `kiki_tools::patcher::detection::saved_games_base_from_env`. They serve different
//! purposes: this function finds DCS-BIOS JSON definitions for telemetry ingestion,
//! while the patcher function finds the full DCS installation for patching.

use std::path::PathBuf;

use log::warn;

const DCS_BIOS_JSON_SUFFIX: &str = "Scripts/DCS-BIOS/doc/json";

/// Known DCS Saved Games folder names, checked in order.
const DCS_SAVED_GAMES_VARIANTS: &[&str] = &["DCS.openbeta", "DCS"];

/// Resolve the DCS-BIOS JSON directory from user settings or environment.
///
/// # Arguments
/// * `settings_saved_games_path` — explicit override from user config (`DcsSettings.saved_games_path`).
///   When `Some` and the resulting directory exists, this takes priority.
/// * `auto_detect` — when `true` and no explicit path is given, probe `USERPROFILE`-based
///   candidates. When `false`, skip probing entirely.
///
/// # Returns
/// `Some(path)` to a directory containing DCS-BIOS JSON files, or `None` if unresolvable.
pub fn resolve_dcs_bios_dir(
    settings_saved_games_path: Option<&str>,
    auto_detect: bool,
) -> Option<PathBuf> {
    // 1. Explicit settings override — checked first regardless of auto_detect;
    //    returned only if the resulting directory exists.
    if let Some(saved_games) = settings_saved_games_path {
        let candidate = PathBuf::from(saved_games).join(DCS_BIOS_JSON_SUFFIX);
        if candidate.is_dir() {
            log::info!(
                "DCS-BIOS JSON dir resolved from settings: {}",
                candidate.display()
            );
            return Some(candidate);
        }
        warn!(
            "DCS-BIOS JSON dir from settings does not exist: {}",
            candidate.display()
        );
    }

    // 2. Auto-detection gate.
    if !auto_detect {
        if settings_saved_games_path.is_none() {
            warn!("DCS-BIOS auto-detection disabled and no explicit saved-games path configured");
        }
        return None;
    }

    // 3. USERPROFILE-based probing (Windows-only in practice).
    if let Some(user_profile) = std::env::var_os("USERPROFILE") {
        let saved_games_root = PathBuf::from(&user_profile).join("Saved Games");
        for variant in DCS_SAVED_GAMES_VARIANTS {
            let candidate = saved_games_root.join(variant).join(DCS_BIOS_JSON_SUFFIX);
            if candidate.is_dir() {
                log::info!("DCS-BIOS JSON dir auto-detected: {}", candidate.display());
                return Some(candidate);
            }
        }
    }

    warn!(
        "Could not resolve DCS-BIOS JSON directory: \
         no explicit path configured and auto-detection found no candidates"
    );
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// RAII guard that saves and restores an environment variable on drop.
    /// Ensures the variable is restored even if the test panics.
    struct EnvGuard {
        key: &'static str,
        original: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn new(key: &'static str) -> Self {
            let original = std::env::var_os(key);
            Self { key, original }
        }

        fn set(&self, value: impl AsRef<std::ffi::OsStr>) {
            std::env::set_var(self.key, value.as_ref());
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.original {
                Some(val) => std::env::set_var(self.key, val),
                None => std::env::remove_var(self.key),
            }
        }
    }

    /// Helper: create a temp dir tree that looks like a DCS Saved Games with BIOS JSON.
    fn create_fake_bios_dir(base: &std::path::Path) -> PathBuf {
        let json_dir = base.join(DCS_BIOS_JSON_SUFFIX);
        fs::create_dir_all(&json_dir).unwrap();
        json_dir
    }

    #[test]
    fn explicit_path_wins_when_dir_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let expected = create_fake_bios_dir(tmp.path());

        let result = resolve_dcs_bios_dir(Some(tmp.path().to_str().unwrap()), true);
        assert_eq!(result, Some(expected));
    }

    #[test]
    fn explicit_path_wins_even_when_auto_detect_false() {
        let tmp = tempfile::tempdir().unwrap();
        let expected = create_fake_bios_dir(tmp.path());

        let result = resolve_dcs_bios_dir(Some(tmp.path().to_str().unwrap()), false);
        assert_eq!(result, Some(expected));
    }

    #[test]
    fn returns_none_when_explicit_path_missing_and_auto_detect_false() {
        let result = resolve_dcs_bios_dir(None, false);
        assert!(result.is_none());
    }

    #[test]
    #[serial_test::serial]
    fn returns_none_when_explicit_path_dir_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let explicit_missing = tmp.path().join("nonexistent_saved_games_root");

        // Use a temporary USERPROFILE with no DCS structure so auto-detect cannot succeed.
        let guard = EnvGuard::new("USERPROFILE");
        guard.set(tmp.path());

        let result = resolve_dcs_bios_dir(explicit_missing.to_str(), true);

        drop(guard);
        assert!(
            result.is_none(),
            "should return None when explicit path dir does not exist and auto-detect has no DCS structure"
        );
    }

    /// Verify that auto-detect returns None when USERPROFILE points to a directory
    /// with no DCS installation structure.
    #[test]
    #[serial_test::serial]
    fn auto_detect_returns_none_when_no_dcs_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let guard = EnvGuard::new("USERPROFILE");
        guard.set(tmp.path());

        let result = resolve_dcs_bios_dir(None, true);

        drop(guard);
        assert!(
            result.is_none(),
            "should return None when USERPROFILE has no DCS structure"
        );
    }

    /// Verify that auto-detect succeeds when USERPROFILE points to a directory
    /// with a valid DCS Saved Games structure containing DCS-BIOS JSON.
    #[test]
    #[serial_test::serial]
    fn auto_detect_finds_dcs_bios_when_structure_exists() {
        let tmp = tempfile::tempdir().unwrap();
        let dcs_saved = tmp.path().join("Saved Games").join("DCS.openbeta");
        let expected = create_fake_bios_dir(&dcs_saved);

        let guard = EnvGuard::new("USERPROFILE");
        guard.set(tmp.path());

        let result = resolve_dcs_bios_dir(None, true);

        drop(guard);
        assert_eq!(
            result,
            Some(expected),
            "should find DCS-BIOS JSON via USERPROFILE auto-detection"
        );
    }
}
