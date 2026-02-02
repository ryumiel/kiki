use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptsStatus {
    pub vaicom_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DcsInfo {
    pub installed: bool,
    pub install_path: Option<String>,
    pub version: Option<String>,
    pub branch: Option<String>,
    pub scripts_status: ScriptsStatus,
}

#[derive(Debug, Clone, Deserialize)]
struct AutoupdateCfg {
    version: Option<String>,
    branch: Option<String>,
}

const DCS_PATHS: &[&str] = &[
    r"C:\Program Files\Eagle Dynamics\DCS World",
    r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta",
    r"D:\DCS World",
    r"D:\DCS World OpenBeta",
];

fn get_dcs_saved_games_dir() -> Option<PathBuf> {
    if let Ok(user_profile) = std::env::var("USERPROFILE") {
        let saved_games = PathBuf::from(user_profile).join("Saved Games");
        if saved_games.exists() {
            let dcs = saved_games.join("DCS");
            let dcs_ob = saved_games.join("DCS.openbeta");

            if dcs_ob.exists() {
                return Some(dcs_ob);
            } else if dcs.exists() {
                return Some(dcs);
            }
        }
    }
    None
}

#[tauri::command]
pub fn get_dcs_saved_games_path() -> Result<Option<String>, String> {
    Ok(get_dcs_saved_games_dir().map(|p| p.to_string_lossy().to_string()))
}

fn check_vaicom_status(install_path: &str) -> ScriptsStatus {
    let path = Path::new(install_path)
        .join("Scripts")
        .join("UI")
        .join("RadioCommandDialogPanel")
        .join("RadioCommandDialogsPanel.lua");

    let vaicom_installed = if path.exists() {
        if let Ok(content) = fs::read_to_string(path) {
            content.contains("VAICOM")
        } else {
            false
        }
    } else {
        false
    };

    ScriptsStatus { vaicom_installed }
}

#[tauri::command]
pub fn detect_dcs() -> Result<DcsInfo, String> {
    for path_str in DCS_PATHS {
        let path = Path::new(path_str);
        let autoupdate_path = path.join("autoupdate.cfg");

        if autoupdate_path.exists() {
            let mut info = DcsInfo {
                installed: true,
                install_path: Some(path_str.to_string()),
                version: None,
                branch: None,
                scripts_status: check_vaicom_status(path_str),
            };

            if let Ok(content) = fs::read_to_string(autoupdate_path) {
                if let Ok(cfg) = serde_json::from_str::<AutoupdateCfg>(&content) {
                    info.version = cfg.version;
                    info.branch = cfg.branch;
                }
            }

            return Ok(info);
        }
    }

    Ok(DcsInfo {
        installed: false,
        install_path: None,
        version: None,
        branch: None,
        scripts_status: ScriptsStatus {
            vaicom_installed: false,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dcs_info_default() {
        let info = DcsInfo {
            installed: false,
            install_path: None,
            version: None,
            branch: None,
            scripts_status: ScriptsStatus {
                vaicom_installed: false,
            },
        };
        assert!(!info.installed);
    }

    #[test]
    fn test_scripts_status_serialization() {
        let status = ScriptsStatus {
            vaicom_installed: true,
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("true"));
    }
}
