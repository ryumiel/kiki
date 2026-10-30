//! Filesystem-only input decision for desktop bootstrap configuration.
use std::{fs, io, path::Path};

pub(super) fn read_config_text(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::symlink_metadata(path) {
            Ok(_) => Err(error),
            Err(metadata_error) if metadata_error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(metadata_error) => Err(metadata_error),
        },
        Err(error) => Err(error),
    }
}
