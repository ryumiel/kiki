use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;
use winreg::enums::*;
use winreg::RegKey;

#[derive(Serialize)]
struct ElevatedResult {
    success: bool,
    message: String,
}

#[derive(Debug, Error)]
enum ElevatedError {
    #[error("failed to get DCS {branch} path from registry")]
    RegistryPath {
        branch: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("DCS installation not found (registry or default paths)")]
    DcsNotFound,
    #[error("USERPROFILE environment variable not set")]
    UserProfileNotSet,
    #[error("{kind} not found at {path:?}")]
    MissingPath { kind: &'static str, path: PathBuf },
    #[error("{action} at {path:?}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl ElevatedError {
    fn missing_path(kind: &'static str, path: impl Into<PathBuf>) -> Self {
        Self::MissingPath {
            kind,
            path: path.into(),
        }
    }

    fn io(action: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    let (success, message) = match args.get(1).map(|s| s.as_str()) {
        Some("--install") => match install_vaicom() {
            Ok(msg) => (true, msg),
            Err(err) => (false, err.to_string()),
        },
        Some("--restore") => match restore_scripts() {
            Ok(msg) => (true, msg),
            Err(err) => (false, err.to_string()),
        },
        _ => (
            false,
            "Usage: kiki-elevated-helper --install|--restore".to_string(),
        ),
    };

    let elevated_result = ElevatedResult {
        success,
        message: message.clone(),
    };

    let temp_dir = std::env::temp_dir();
    let result_path = temp_dir.join("kiki-elevated-result.json");

    if let Ok(json) = serde_json::to_string_pretty(&elevated_result) {
        let _ = fs::write(&result_path, json);
    }

    if !success {
        eprintln!("{}", message);
        std::process::exit(1);
    }

    println!("{}", message);
    std::process::exit(0);
}

fn get_dcs_paths() -> Result<(PathBuf, PathBuf), ElevatedError> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    let (install_path_str, saved_games_name) =
        if let Ok(key) = hkcu.open_subkey(r"Software\Eagle Dynamics\DCS World OpenBeta") {
            let path: String =
                key.get_value("Path")
                    .map_err(|source| ElevatedError::RegistryPath {
                        branch: "OpenBeta",
                        source,
                    })?;
            (path, "DCS.openbeta")
        } else if let Ok(key) = hkcu.open_subkey(r"Software\Eagle Dynamics\DCS World") {
            let path: String =
                key.get_value("Path")
                    .map_err(|source| ElevatedError::RegistryPath {
                        branch: "Stable",
                        source,
                    })?;
            (path, "DCS")
        } else {
            let default_ob = r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta";
            let default_stable = r"C:\Program Files\Eagle Dynamics\DCS World";

            if Path::new(default_ob).exists() {
                (default_ob.to_string(), "DCS.openbeta")
            } else if Path::new(default_stable).exists() {
                (default_stable.to_string(), "DCS")
            } else {
                return Err(ElevatedError::DcsNotFound);
            }
        };

    let install_path = PathBuf::from(install_path_str);
    let user_profile =
        std::env::var("USERPROFILE").map_err(|_| ElevatedError::UserProfileNotSet)?;
    let saved_games_path = PathBuf::from(user_profile)
        .join("Saved Games")
        .join(saved_games_name);

    Ok((install_path, saved_games_path))
}

fn install_vaicom() -> Result<String, ElevatedError> {
    let (dcs_install, dcs_saved_games) = get_dcs_paths()?;

    let source_file =
        dcs_install.join(r"Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua");
    let target_dir = dcs_saved_games.join(r"Scripts\UI\RadioCommandDialogPanel");
    let target_file = target_dir.join("RadioCommandDialogsPanel.lua");
    let backup_file = target_dir.join("RadioCommandDialogsPanel.lua.bak");

    let patch_rel = r"third_party\VAICOM-Community\VAICOM\Resources\Files\Append.Core.RadioCommandDialogsPanel.lua";
    let patch_file = {
        // CWD-relative (development: cargo run from workspace root)
        let cwd_candidate = PathBuf::from(patch_rel);
        if cwd_candidate.exists() {
            cwd_candidate
        } else {
            // Exe-relative (production: patch files bundled alongside the binary)
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join(patch_rel)))
                .unwrap_or(cwd_candidate)
        }
    };

    if !source_file.exists() {
        return Err(ElevatedError::missing_path("DCS source file", source_file));
    }

    if !patch_file.exists() {
        return Err(ElevatedError::missing_path("VAICOM patch file", patch_file));
    }

    fs::create_dir_all(&target_dir)
        .map_err(|source| ElevatedError::io("failed to create directory", &target_dir, source))?;

    if target_file.exists() {
        fs::copy(&target_file, &backup_file)
            .map_err(|source| ElevatedError::io("failed to create backup", &backup_file, source))?;
    }

    let source_content = fs::read_to_string(&source_file)
        .map_err(|source| ElevatedError::io("failed to read DCS source", &source_file, source))?;
    let patch_content = fs::read_to_string(&patch_file)
        .map_err(|source| ElevatedError::io("failed to read VAICOM patch", &patch_file, source))?;

    let patched_content = format!(
        "{}\r\n\r\n-- VAICOM PRO Patch --\r\n{}",
        source_content, patch_content
    );

    fs::write(&target_file, patched_content).map_err(|source| {
        ElevatedError::io("failed to write patched file", &target_file, source)
    })?;

    Ok(format!("Installed VAICOM patch to {:?}", target_file))
}

fn restore_scripts() -> Result<String, ElevatedError> {
    let (_, dcs_saved_games) = get_dcs_paths()?;
    let target_file =
        dcs_saved_games.join(r"Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua");
    let backup_file = dcs_saved_games
        .join(r"Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua.bak");

    if backup_file.exists() {
        fs::copy(&backup_file, &target_file).map_err(|source| {
            ElevatedError::io("failed to restore from backup", &target_file, source)
        })?;
        fs::remove_file(&backup_file).ok();
        Ok("Restored original file from backup".to_string())
    } else if target_file.exists() {
        fs::remove_file(&target_file).map_err(|source| {
            ElevatedError::io("failed to remove patched file", &target_file, source)
        })?;
        Ok("Removed patched file (no backup found, defaulting to vanilla)".to_string())
    } else {
        Ok("No changes found to restore".to_string())
    }
}
