use std::path::PathBuf;

use crate::error::PatcherError;

#[derive(Debug, Clone)]
pub struct DcsInstallation {
    pub root: PathBuf,
    pub saved_games: PathBuf,
    pub version: DcsVersion,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DcsVersion {
    Stable,
    OpenBeta,
    Steam,
}

impl DcsVersion {
    pub fn saved_games_folder_name(&self) -> &'static str {
        match self {
            DcsVersion::Stable => "DCS",
            DcsVersion::OpenBeta => "DCS.openbeta",
            DcsVersion::Steam => "DCS",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PatcherConfig {
    pub dcs: DcsInstallation,
    pub vaicom_source: PathBuf,
    pub dry_run: bool,
    pub verbose: bool,
}

impl PatcherConfig {
    pub fn new(dcs_root: PathBuf, saved_games: PathBuf, vaicom_source: PathBuf) -> Self {
        Self {
            dcs: DcsInstallation {
                root: dcs_root,
                saved_games,
                version: DcsVersion::OpenBeta,
            },
            vaicom_source,
            dry_run: false,
            verbose: false,
        }
    }

    pub fn vaicom_files_path(&self) -> PathBuf {
        self.vaicom_source
            .join("VAICOM")
            .join("Resources")
            .join("Files")
    }

    pub fn validate(&self) -> Result<(), PatcherError> {
        if !self.dcs.root.exists() {
            return Err(PatcherError::MissingDcsRoot {
                path: self.dcs.root.clone(),
            });
        }
        if !self.dcs.saved_games.exists() {
            return Err(PatcherError::MissingSavedGames {
                path: self.dcs.saved_games.clone(),
            });
        }
        let vaicom_files = self.vaicom_files_path();
        if !vaicom_files.exists() {
            return Err(PatcherError::MissingVaicomFiles { path: vaicom_files });
        }
        Ok(())
    }
}

pub fn detect_dcs_installation() -> Option<DcsInstallation> {
    let openbeta_root = PathBuf::from(r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta");
    let stable_root = PathBuf::from(r"C:\Program Files\Eagle Dynamics\DCS World");

    let user_profile = std::env::var("USERPROFILE").ok()?;
    let saved_games_base = PathBuf::from(&user_profile).join("Saved Games");

    if openbeta_root.exists() {
        let saved_games = saved_games_base.join("DCS.openbeta");
        if saved_games.exists() {
            return Some(DcsInstallation {
                root: openbeta_root,
                saved_games,
                version: DcsVersion::OpenBeta,
            });
        }
    }

    if stable_root.exists() {
        let saved_games = saved_games_base.join("DCS");
        if saved_games.exists() {
            return Some(DcsInstallation {
                root: stable_root,
                saved_games,
                version: DcsVersion::Stable,
            });
        }
    }

    None
}

pub fn detect_vaicom_source() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from(r"D:\workspace\VAICOM-Community"),
        PathBuf::from(r"C:\VAICOM-Community"),
        std::env::current_dir()
            .ok()?
            .parent()?
            .join("VAICOM-Community"),
    ];

    for path in candidates {
        let files_path = path.join("VAICOM").join("Resources").join("Files");
        if files_path.exists() {
            return Some(path);
        }
    }

    None
}
