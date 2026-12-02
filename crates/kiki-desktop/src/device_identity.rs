//! Routing identity shared by the desktop roles within one OS account.
use super::{platform, protected_rio, PairingError};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};

pub(super) fn load_or_create() -> Result<[u8; 16], PairingError> {
    #[cfg(all(test, windows))]
    if let Some(directory) = FILE_AUDIO_DIRECTORY.get() {
        return load_or_create_in(directory);
    }
    load_or_create_in(&platform::device_directory()?)
}

#[cfg(all(test, windows))]
static FILE_AUDIO_DIRECTORY: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

#[cfg(all(test, windows))]
pub(super) fn isolate_file_audio_identity(directory: std::path::PathBuf) -> Result<(), PairingError> {
    platform::create_private_device_directory(&directory)?;
    FILE_AUDIO_DIRECTORY
        .set(directory)
        .map_err(|_| PairingError::Storage)
}

fn load_or_create_in(directory: &Path) -> Result<[u8; 16], PairingError> {
    let id_path = directory.join("v1");
    if let Some(id) = read_id(&id_path).map_err(|_| PairingError::Storage)? {
        platform::sync_device_directory(directory).map_err(|_| PairingError::Storage)?;
        return Ok(id);
    }

    let id = protected_rio::random::<16>()?;
    let nonce = u128::from_le_bytes(protected_rio::random()?);
    let pending = directory.join(format!("v1-{nonce:032x}.pending"));
    let mut file = OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        file.mode(0o600);
    }
    let mut file = file.open(&pending).map_err(|_| PairingError::Storage)?;
    let written = file.write_all(&id).and_then(|()| file.sync_all());
    drop(file);
    let published = written.and_then(|()| platform::publish_device_id(&pending, &id_path));
    if published.is_err() {
        fs::remove_file(&pending).map_err(|_| PairingError::Storage)?;
    }
    match published {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(PairingError::Storage),
    }
    // Open the published file even after winning. A competing process must
    // return the same value and must never use its discarded candidate.
    platform::sync_device_directory(directory).map_err(|_| PairingError::Storage)?;
    read_id(&id_path)
        .map_err(|_| PairingError::Storage)?
        .ok_or(PairingError::Storage)
}

fn read_id(path: &Path) -> io::Result<Option<[u8; 16]>> {
    let mut file = match platform::open_device_id(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || !platform::safe_device_metadata(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let mut id = [0; 16];
    file.read_exact(&mut id)?;
    if file.read(&mut [0; 1])? != 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Barrier, thread};

    #[test]
    fn concurrent_creators_read_one_published_value() {
        let directory = tempfile::tempdir().unwrap();
        let ready = Barrier::new(8);
        let values: Vec<_> = thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        ready.wait();
                        load_or_create_in(directory.path()).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect()
        });
        assert!(values.iter().all(|value| *value == values[0]));
        assert_eq!(fs::read(directory.path().join("v1")).unwrap(), values[0]);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn malformed_storage_is_never_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("v1");
        fs::write(&path, [42; 15]).unwrap();
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert!(load_or_create_in(directory.path()).is_err());
        assert_eq!(fs::read(path).unwrap(), [42; 15]);
    }
}
