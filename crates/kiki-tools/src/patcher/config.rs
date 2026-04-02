use std::path::PathBuf;

use crate::error::PatcherError;

#[derive(Debug, Clone)]
pub struct DcsInstallation {
    pub root: PathBuf,
    pub saved_games: PathBuf,
    pub version: DcsVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    pub vaicom_source: Option<PathBuf>,
    pub dry_run: bool,
    pub verbose: bool,
}

impl PatcherConfig {
    pub fn new(dcs_root: PathBuf, saved_games: PathBuf, vaicom_source: Option<PathBuf>) -> Self {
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

    pub fn vaicom_files_path(&self) -> Option<PathBuf> {
        self.vaicom_source
            .as_ref()
            .map(|source| source.join("VAICOM").join("Resources").join("Files"))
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
        if let Some(ref vaicom_files) = self.vaicom_files_path() {
            if !vaicom_files.exists() {
                return Err(PatcherError::InvalidVaicomOverride {
                    path: vaicom_files.clone(),
                });
            }
        }
        Ok(())
    }
}
