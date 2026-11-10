//! Exclusive configuration custody and single-file commit mechanics.
//! Resource selection, validation and revisions belong to kiki-runtime.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;
mod protection;

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("configuration is owned by another process")]
    Busy,
    #[error("unsafe configuration path")]
    UnsafePath,
    #[error("configuration storage unavailable")]
    Io(#[source] io::Error),
}

/// The lock file is stable, independent of replaced resource inodes, and never
/// removed on release. Holding this value, not a PID or path, proves custody.
#[derive(Debug)]
pub struct ExclusiveConfigurationRoot {
    root: PathBuf,
    _lock: File,
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

impl ExclusiveConfigurationRoot {
    pub fn try_acquire(root: &Path) -> Result<Self, StorageError> {
        fs::create_dir_all(root).map_err(StorageError::Io)?;
        if fs::symlink_metadata(root)
            .map_err(StorageError::Io)?
            .file_type()
            .is_symlink()
        {
            return Err(StorageError::UnsafePath);
        }
        let root = root.canonicalize().map_err(StorageError::Io)?;
        protection::validate_namespace(&root)?;
        let path = root.join(".configuration.lock");
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink()) {
            return Err(StorageError::UnsafePath);
        }
        let lock = private_options()
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(StorageError::Io)?;
        protection::validate_existing(&path)?;
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => StorageError::Busy,
            fs::TryLockError::Error(e) => StorageError::Io(e),
        })?;
        Ok(Self { root, _lock: lock })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, relative: &Path) -> Result<PathBuf, StorageError> {
        if relative.as_os_str().is_empty()
            || !relative
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(StorageError::UnsafePath);
        }
        let mut path = self.root.clone();
        for part in relative.components() {
            path.push(part.as_os_str());
            match fs::symlink_metadata(&path) {
                Ok(m) if m.file_type().is_symlink() => return Err(StorageError::UnsafePath),
                Ok(_) => protection::validate_existing(&path)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(StorageError::Io(e)),
            }
        }
        Ok(path)
    }

    pub fn read(&self, relative: &Path) -> Result<Option<Vec<u8>>, StorageError> {
        match fs::read(self.path(relative)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StorageError::Io(e)),
        }
    }

    /// All errors are before replacement. Directory durability diagnostics after
    /// the commit point cannot turn committed bytes into an uncommitted result.
    pub fn replace(&self, relative: &Path, bytes: &[u8]) -> Result<(), StorageError> {
        let path = self.path(relative)?;
        let parent = path.parent().ok_or(StorageError::UnsafePath)?;
        fs::create_dir_all(parent).map_err(StorageError::Io)?;
        self.path(relative)?;
        let temporary = parent.join(format!(".configuration-{}.tmp", Uuid::new_v4()));
        let mut file = private_options()
            .create_new(true)
            .open(&temporary)
            .map_err(StorageError::Io)?;
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, &path)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(&temporary);
            return Err(StorageError::Io(e));
        }
        #[cfg(unix)]
        if File::open(parent).and_then(|f| f.sync_all()).is_err() {
            log::warn!("configuration committed; directory durability not confirmed");
        }
        Ok(())
    }

    /// Recovery is for nonsecret legacy aircraft data only. Exclusive create
    /// prevents overwriting a prior recovery copy.
    pub fn retain_legacy_aircraft(
        &self,
        relative: &Path,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        let path = self.path(relative)?;
        let recovery = path.with_extension("legacy-recovery.json");
        match private_options().create_new(true).open(&recovery) {
            Ok(mut file) => {
                file.write_all(bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(StorageError::Io)?;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                protection::validate_existing(&recovery)?;
                if fs::symlink_metadata(&recovery)
                    .map_err(StorageError::Io)?
                    .file_type()
                    .is_symlink()
                    || fs::read(recovery).map_err(StorageError::Io)? != bytes
                {
                    return Err(StorageError::UnsafePath);
                }
            }
            Err(e) => return Err(StorageError::Io(e)),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_extended_acl_mutation_grants() {
        for grant in [
            "everyone allow add_file,delete_child",
            "everyone allow read,file_inherit,directory_inherit",
        ] {
            let root = tempfile::tempdir().unwrap();
            let result = std::process::Command::new("/bin/chmod")
                .args(["+a", grant])
                .arg(root.path())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(matches!(
                ExclusiveConfigurationRoot::try_acquire(root.path()),
                Err(StorageError::UnsafePath)
            ));
            assert!(!root.path().join(".configuration.lock").exists());
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn permits_current_user_extended_acl() {
        let root = tempfile::tempdir().unwrap();
        let identity = std::process::Command::new("/usr/bin/id")
            .arg("-un")
            .output()
            .unwrap();
        assert!(identity.status.success());
        let user = String::from_utf8(identity.stdout).unwrap();
        let grant = format!("user:{} allow add_file,delete_child", user.trim());
        let result = std::process::Command::new("/bin/chmod")
            .args(["+a", &grant])
            .arg(root.path())
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(ExclusiveConfigurationRoot::try_acquire(root.path()).is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_replaceable_lock_namespaces() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("unsafe");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(
            ExclusiveConfigurationRoot::try_acquire(&root),
            Err(StorageError::UnsafePath)
        ));
        assert!(!root.join(".configuration.lock").exists());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let child = root.join("protected-child");
        fs::create_dir(&child).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(
            ExclusiveConfigurationRoot::try_acquire(&child),
            Err(StorageError::UnsafePath)
        ));
        fs::set_permissions(&root, fs::Permissions::from_mode(0o1777)).unwrap();
        assert!(ExclusiveConfigurationRoot::try_acquire(&child).is_ok());
    }
    #[test]
    fn custody_replacement_and_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let owner = ExclusiveConfigurationRoot::try_acquire(tmp.path()).unwrap();
        assert!(matches!(
            ExclusiveConfigurationRoot::try_acquire(tmp.path()),
            Err(StorageError::Busy)
        ));
        owner
            .replace(Path::new("config/settings.json"), b"old")
            .unwrap();
        assert!(owner.replace(Path::new("../escape"), b"bad").is_err());
        assert_eq!(
            owner
                .read(Path::new("config/settings.json"))
                .unwrap()
                .unwrap(),
            b"old"
        );
        assert!(owner
            .replace(Path::new("config/settings.json/child"), b"invalid")
            .is_err());
        assert_eq!(
            owner
                .read(Path::new("config/settings.json"))
                .unwrap()
                .unwrap(),
            b"old"
        );
        owner
            .replace(Path::new("config/settings.json"), b"new")
            .unwrap();
        drop(owner);
        assert!(ExclusiveConfigurationRoot::try_acquire(tmp.path()).is_ok());
    }
}
