use super::{open_device_id, safe_device_metadata, sync_device_directory};
use crate::desktop_rio_profile::{PairingError, MAX_PROFILE};
use std::{
    ffi::{c_char, CString},
    fs,
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

extern "C" {
    fn kiki_desktop_pairing_fixture_directory(path: *const c_char) -> bool;
}

pub(in crate::desktop_rio_profile) fn check_directory(path: &Path) -> Result<(), PairingError> {
    let resolved = path.canonicalize().map_err(|_| PairingError::Storage)?;
    if path.as_os_str() != resolved.as_os_str() {
        return Err(PairingError::Storage);
    }
    let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| PairingError::Storage)?;
    // SAFETY: the C string is valid for the duration of the call.
    if !unsafe { kiki_desktop_pairing_fixture_directory(name.as_ptr()) } {
        return Err(PairingError::Storage);
    }
    Ok(())
}

pub(in crate::desktop_rio_profile) fn root() -> Result<PathBuf, PairingError> {
    let root = std::env::var_os("KIKI_RIO_VERIFY_PAIRING_DIR").ok_or(PairingError::Storage)?;
    let root = PathBuf::from(root);
    if root.parent() != Some(Path::new("/private/tmp")) {
        return Err(PairingError::Storage);
    }
    check_directory(&root)?;
    Ok(root)
}

pub(in crate::desktop_rio_profile) fn check_installation(
    folder: &Path,
) -> Result<(), PairingError> {
    let root = root()?;
    if folder.parent() != Some(root.as_path()) {
        return Err(PairingError::Storage);
    }
    check_directory(folder)
}

pub(in crate::desktop_rio_profile) fn device_directory() -> Result<PathBuf, PairingError> {
    let directory = root()?.join("desktop-device-identity");
    check_directory(&directory)?;
    Ok(directory)
}

fn record(folder: &Path, namespace: &str, account: &[u8; 22]) -> Result<PathBuf, PairingError> {
    check_installation(folder)?;
    let account = std::str::from_utf8(account).map_err(|_| PairingError::Storage)?;
    Ok(folder.join(format!("{namespace}.{account}.fixture")))
}

fn open_record(path: &Path) -> Result<Option<fs::File>, PairingError> {
    match open_device_id(path) {
        Ok(file) => {
            let info = file.metadata().map_err(|_| PairingError::Storage)?;
            if !info.is_file() || !safe_device_metadata(&info) {
                return Err(PairingError::Storage);
            }
            Ok(Some(file))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(PairingError::Storage),
    }
}

pub(in crate::desktop_rio_profile) fn load(
    folder: &Path,
    namespace: &str,
    account: &[u8; 22],
) -> Result<Option<Zeroizing<Vec<u8>>>, PairingError> {
    let path = record(folder, namespace, account)?;
    let Some(file) = open_record(&path)? else {
        return Ok(None);
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_PROFILE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PairingError::Storage)?;
    if bytes.is_empty() || bytes.len() > MAX_PROFILE {
        return Err(PairingError::Storage);
    }
    Ok(Some(bytes))
}

pub(in crate::desktop_rio_profile) fn save(
    folder: &Path,
    namespace: &str,
    account: &[u8; 22],
    bytes: &[u8],
    replace: bool,
) -> Result<(), PairingError> {
    let path = record(folder, namespace, account)?;
    if open_record(&path)?.is_some() != replace {
        return Err(PairingError::Storage);
    }
    let mut pending = NamedTempFile::new_in(folder).map_err(|_| PairingError::Storage)?;
    pending
        .write_all(bytes)
        .and_then(|()| pending.as_file().sync_all())
        .map_err(|_| PairingError::Storage)?;
    if replace {
        pending.persist(path)
    } else {
        pending.persist_noclobber(path)
    }
    .map_err(|_| PairingError::Storage)?;
    sync_device_directory(folder).map_err(|_| PairingError::Storage)
}
