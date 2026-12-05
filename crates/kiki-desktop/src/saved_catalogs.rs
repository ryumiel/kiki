//! Reload the two installation-owned saved-command files on a bounded background worker.
use super::{
    saved_program_catalog::{read_catalog, ProgramCatalog},
    saved_shortcut_catalog::ShortcutCatalog,
};
use sha2::{Digest, Sha256};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default, Clone)]
pub(super) struct SavedCatalogs {
    last_device: Option<String>,
    pub(super) programs: Option<Arc<ProgramCatalog>>,
    pub(super) shortcuts: Option<Arc<ShortcutCatalog>>,
}

impl SavedCatalogs {
    pub(super) fn device(&self) -> Option<&str> {
        self.programs
            .as_ref()
            .map(|c| c.device.as_str())
            .or_else(|| self.shortcuts.as_ref().map(|c| c.device.as_str()))
            .or(self.last_device.as_deref())
    }

    pub(super) fn revisions(&self) -> (Option<[u8; 32]>, Option<[u8; 32]>) {
        (
            self.programs.as_ref().map(|c| c.digest),
            self.shortcuts.as_ref().map(|c| c.digest),
        )
    }

    pub(super) fn reload(mut self, root: &Path, shortcuts: bool) -> (Self, bool) {
        let (program_digest, shortcut_digest) = self.revisions();
        let programs = read(
            root.join("commands.json"),
            &self.programs,
            program_digest,
            ProgramCatalog::load_file,
        );
        let program_view = programs.as_ref().unwrap_or(&self.programs);
        let descriptions = program_view
            .as_ref()
            .map(|p| p.descriptions())
            .unwrap_or_default();
        let keys = if shortcuts {
            read(
                root.join("shortcuts.json"),
                &self.shortcuts,
                shortcut_digest,
                |path| ShortcutCatalog::load_file(path, descriptions),
            )
        } else {
            Ok(None)
        };
        let keys_view = keys.as_ref().unwrap_or(&self.shortcuts);
        if let (Some(programs), Some(keys)) = (program_view, keys_view) {
            if programs.device != keys.device
                || descriptions.len() + keys.descriptions().len() > 15
                || descriptions
                    .iter()
                    .any(|p| p["id"].as_str().is_some_and(|id| keys.contains(id)))
            {
                return (self, false);
            }
        }
        self.last_device = self.device().map(str::to_owned);
        let valid = programs.is_ok() && keys.is_ok();
        if let Ok(programs) = programs {
            self.programs = programs;
        }
        if let Ok(keys) = keys {
            self.shortcuts = keys;
        }
        (self, valid)
    }
}

fn read<T>(
    path: PathBuf,
    previous: &Option<Arc<T>>,
    digest: Option<[u8; 32]>,
    load: impl FnOnce(PathBuf) -> Option<T>,
) -> Result<Option<Arc<T>>, ()> {
    match read_catalog(&path) {
        Ok((_guard, bytes)) => {
            if Some(Sha256::digest(bytes).into()) == digest {
                Ok(previous.clone())
            } else {
                load(path).map(|catalog| Some(Arc::new(catalog))).ok_or(())
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}
