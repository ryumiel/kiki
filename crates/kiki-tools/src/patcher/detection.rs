use super::config::{DcsInstallation, DcsVersion};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
struct InstallCandidate {
    root: PathBuf,
    version: DcsVersion,
}

pub fn detect_dcs_installation() -> Option<DcsInstallation> {
    let saved_games_base = saved_games_base_from_env()?;
    let mut candidates = registry_install_candidates();
    candidates.extend(default_install_candidates());
    first_existing_installation(&saved_games_base, &candidates, |path| path.exists())
}

fn saved_games_base_from_env() -> Option<PathBuf> {
    let user_profile = std::env::var("USERPROFILE").ok()?;
    Some(PathBuf::from(user_profile).join("Saved Games"))
}

fn default_install_candidates() -> Vec<InstallCandidate> {
    vec![
        InstallCandidate {
            root: PathBuf::from(r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta"),
            version: DcsVersion::OpenBeta,
        },
        InstallCandidate {
            root: PathBuf::from(r"C:\Program Files\Eagle Dynamics\DCS World"),
            version: DcsVersion::Stable,
        },
    ]
}

#[cfg(windows)]
fn registry_install_candidates() -> Vec<InstallCandidate> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut candidates = Vec::new();

    if let Some(path) =
        read_registry_install_path(&hkcu, r"Software\Eagle Dynamics\DCS World OpenBeta")
    {
        candidates.push(InstallCandidate {
            root: path,
            version: DcsVersion::OpenBeta,
        });
    }

    if let Some(path) = read_registry_install_path(&hkcu, r"Software\Eagle Dynamics\DCS World") {
        candidates.push(InstallCandidate {
            root: path,
            version: DcsVersion::Stable,
        });
    }

    candidates
}

#[cfg(not(windows))]
fn registry_install_candidates() -> Vec<InstallCandidate> {
    Vec::new()
}

#[cfg(windows)]
fn read_registry_install_path(hkcu: &winreg::RegKey, subkey: &str) -> Option<PathBuf> {
    let key = hkcu.open_subkey(subkey).ok()?;
    let path: String = key.get_value("Path").ok()?;
    Some(PathBuf::from(path))
}

fn first_existing_installation<F>(
    saved_games_base: &Path,
    candidates: &[InstallCandidate],
    exists: F,
) -> Option<DcsInstallation>
where
    F: Fn(&Path) -> bool,
{
    for candidate in candidates {
        if !exists(&candidate.root) {
            continue;
        }

        let saved_games = saved_games_base.join(candidate.version.saved_games_folder_name());
        if !exists(&saved_games) {
            continue;
        }

        return Some(DcsInstallation {
            root: candidate.root.clone(),
            saved_games,
            version: candidate.version,
        });
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{
        default_install_candidates, first_existing_installation, saved_games_base_from_env,
    };
    use crate::patcher::DcsVersion;
    use serial_test::serial;
    use std::collections::HashSet;
    use std::env;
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

    fn install_candidate(root: &Path, version: DcsVersion) -> super::InstallCandidate {
        super::InstallCandidate {
            root: root.to_path_buf(),
            version,
        }
    }

    #[test]
    #[serial]
    fn saved_games_base_uses_userprofile() {
        let temp = TempDir::new().unwrap();
        let _user_profile = EnvGuard::set("USERPROFILE", temp.path().to_string_lossy().as_ref());

        let saved_games = saved_games_base_from_env().expect("saved games base should resolve");
        assert_eq!(saved_games, temp.path().join("Saved Games"));
    }

    #[test]
    #[serial]
    fn first_existing_installation_prefers_candidate_order() {
        let temp = TempDir::new().unwrap();
        let saved_games_base = temp.path().join("Saved Games");
        let openbeta_saved_games = saved_games_base.join("DCS.openbeta");
        let stable_saved_games = saved_games_base.join("DCS");
        let stable_root = temp.path().join("stable");
        let openbeta_root = temp.path().join("openbeta");

        let candidates = vec![
            install_candidate(&openbeta_root, DcsVersion::OpenBeta),
            install_candidate(&stable_root, DcsVersion::Stable),
        ];

        let existing: HashSet<PathBuf> = [
            stable_root.clone(),
            openbeta_saved_games,
            stable_saved_games,
        ]
        .into_iter()
        .collect();

        let detected = first_existing_installation(&saved_games_base, &candidates, |path| {
            existing.contains(path)
        })
        .expect("a stable installation should be detected");

        assert_eq!(detected.root, stable_root);
        assert_eq!(detected.version, DcsVersion::Stable);
    }

    #[test]
    #[serial]
    fn default_install_candidates_prefer_openbeta_first() {
        let versions: Vec<DcsVersion> = default_install_candidates()
            .into_iter()
            .map(|candidate| candidate.version)
            .collect();
        assert_eq!(versions, vec![DcsVersion::OpenBeta, DcsVersion::Stable]);
    }
}
