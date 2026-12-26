//! Exclusive configuration custody and single-file commit mechanics.
//! Resource selection, validation and revisions belong to kiki-runtime.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use uuid::Uuid;
mod protection;

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod identity_unix;
#[cfg(windows)]
mod identity_windows;

#[cfg(any(target_os = "macos", target_os = "linux"))]
use identity_unix::UnixIdentityRoot as NativeIdentityRoot;
#[cfg(windows)]
use identity_windows::WindowsIdentityRoot as NativeIdentityRoot;

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
use crate::paths::INTEGRATION_ADMIN_ENDPOINT as IDENTITY_ENDPOINT;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
const IDENTITY_RECORD_LIMIT: usize = 16 * 1024;

/// Fixed identity records under the guarded configuration root.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[derive(Clone, Copy)]
pub enum IdentityRecord {
    Marker,
    Credential,
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
impl IdentityRecord {
    fn name(self) -> &'static str {
        match self {
            Self::Marker => "integration-target.json",
            Self::Credential => "integration-admin.credential",
        }
    }
}

/// Current native filesystem observation. It is scoped to the observed root.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub enum RootFingerprint {
    Unix {
        dev: u64,
        ino: u64,
    },
    Windows {
        volume_serial: u64,
        file_id: [u8; 16],
    },
}

/// Outcome of a bounded, guarded read. Unsafe or inaccessible files return an error.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub enum IdentityRecordRead {
    Absent,
    Bytes(Vec<u8>),
    Oversized,
}

/// Held native directory handles for current-root identity.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[derive(Debug)]
pub struct IdentityRoot(std::sync::Arc<NativeIdentityRoot>);

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
impl IdentityRoot {
    /// Observe without creating storage or acquiring the writer lock.
    pub fn inspect(root: &Path) -> Result<Option<Self>, StorageError> {
        Ok(NativeIdentityRoot::open(root)?.map(|root| Self(std::sync::Arc::new(root))))
    }

    /// Brief read-only discovery exclusion. Never creates a root or lock file.
    #[cfg(windows)]
    pub fn probe_existing_writer(
        &self,
    ) -> Result<Option<ExclusiveConfigurationRoot>, StorageError> {
        let Some(mut writer) = self.0.probe_existing_writer()? else {
            return Ok(None);
        };
        writer.identity_root = Some(Self(self.0.clone()));
        Ok(Some(writer))
    }

    /// Safely prepare the root and acquire its existing configuration writer lock.
    pub fn acquire(root: &Path) -> Result<(Self, ExclusiveConfigurationRoot), StorageError> {
        let root = std::sync::Arc::new(NativeIdentityRoot::ensure_present(root)?);
        let mut writer = root.acquire_writer()?;
        writer.identity_root = Some(Self(root.clone()));
        Ok((Self(root), writer))
    }

    pub fn observe(&self) -> Result<(&Path, RootFingerprint), StorageError> {
        #[cfg(unix)]
        let fingerprint = {
            let (dev, ino) = self.0.fingerprint()?;
            RootFingerprint::Unix { dev, ino }
        };
        #[cfg(windows)]
        let fingerprint = {
            let (volume_serial, file_id) = self.0.fingerprint()?;
            RootFingerprint::Windows {
                volume_serial,
                file_id,
            }
        };
        Ok((self.0.canonical_path(), fingerprint))
    }

    pub fn verify_custody(&self, writer: &ExclusiveConfigurationRoot) -> Result<(), StorageError> {
        self.0.verify_custody(writer)
    }

    pub fn read(&self, record: IdentityRecord) -> Result<IdentityRecordRead, StorageError> {
        Ok(match self.0.read(record)? {
            None => IdentityRecordRead::Absent,
            Some(bytes) if bytes.len() > IDENTITY_RECORD_LIMIT => IdentityRecordRead::Oversized,
            Some(bytes) => IdentityRecordRead::Bytes(bytes),
        })
    }

    pub fn endpoint_absent(&self) -> Result<bool, StorageError> {
        self.0.endpoint_absent()
    }

    #[cfg(unix)]
    pub fn is_empty(&self, writer: &ExclusiveConfigurationRoot) -> Result<bool, StorageError> {
        self.0.is_empty(writer)
    }

    /// Check the macOS first-launch namespace while holding Integration writer custody.
    #[cfg(target_os = "macos")]
    pub fn allows_initial_identity(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<bool, StorageError> {
        self.0.allows_initial_identity(writer)
    }

    /// Confirm durable bindings for both records before retrying a pending commit.
    #[cfg(any(unix, windows))]
    pub fn reconfirm_pair(&self, writer: &ExclusiveConfigurationRoot) -> Result<(), StorageError> {
        self.0.confirm_pair(writer)
    }

    /// A failure after rename may leave visible bytes. Advance only after success.
    #[cfg(any(unix, windows))]
    pub fn publish(
        &self,
        writer: &ExclusiveConfigurationRoot,
        record: IdentityRecord,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        self.0.publish(writer, record, bytes)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("configuration is owned by another process")]
    Busy,
    #[error("unsafe configuration path")]
    UnsafePath,
    #[error("configuration storage unavailable")]
    Io(#[source] io::Error),
}

/// Closed set of resources whose already-classified nonsecret bytes may be retained.
pub enum RecoveryResource<'a> {
    Settings,
    Aircraft(&'a str),
}

impl RecoveryResource<'_> {
    fn relative_path(self) -> Result<PathBuf, StorageError> {
        Ok(match self {
            Self::Settings => PathBuf::from("config/settings.legacy-recovery.json"),
            Self::Aircraft(id) => {
                if crate::aircraft::AircraftDefinition::load_by_id(id).is_none_or(|d| d.id != id) {
                    return Err(StorageError::UnsafePath);
                }
                PathBuf::from("aircraft")
                    .join(id)
                    .join("ptt-bindings.legacy-recovery.json")
            }
        })
    }
}

#[cfg(windows)]
fn migration_recovery_for_authority(relative: &Path) -> Option<PathBuf> {
    if relative == Path::new("config/settings.json") {
        return Some(PathBuf::from("config/settings.legacy-recovery.json"));
    }
    let parts: Vec<_> = relative.components().collect();
    if let [Component::Normal(aircraft), Component::Normal(id), Component::Normal(name)] =
        parts.as_slice()
    {
        if *aircraft == "aircraft" && *name == "ptt-bindings.json" {
            return RecoveryResource::Aircraft(id.to_str()?)
                .relative_path()
                .ok();
        }
    }
    None
}

/// The lock file is stable, independent of replaced resource inodes, and never
/// removed on release. Holding this value, not a PID or path, proves custody.
#[derive(Debug)]
pub struct ExclusiveConfigurationRoot {
    root: PathBuf,
    _lock: File,
    #[cfg(windows)]
    identity_operation: std::sync::Mutex<()>,
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    identity_root: Option<IdentityRoot>,
    #[cfg(test)]
    interruption: std::sync::atomic::AtomicU8,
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

#[derive(Debug, Default)]
pub struct PersistedSettings {
    pub authority: Option<Vec<u8>>,
    pub recovery: Option<Vec<u8>>,
}

/// Inspect both fixed names without acquiring custody or creating the root.
pub fn read_persisted_settings(root: &Path) -> Result<PersistedSettings, StorageError> {
    let root = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(StorageError::Io)?
            .join(root)
    };
    protection::validate_inspection_ancestry(&root)?;
    match fs::symlink_metadata(&root) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(PersistedSettings::default()),
        Err(e) => return Err(StorageError::Io(e)),
        Ok(m) if !m.is_dir() || m.file_type().is_symlink() => return Err(StorageError::UnsafePath),
        Ok(_) => (),
    }
    let root = root.canonicalize().map_err(StorageError::Io)?;
    protection::validate_namespace(&root)?;
    let recovery = guarded_path(&root, &RecoveryResource::Settings.relative_path()?)?;
    Ok(PersistedSettings {
        authority: read_regular(&root, Path::new("config/settings.json"))?,
        recovery: open_private_recovery(&recovery)?
            .map(read_bytes)
            .transpose()?,
    })
}

fn guarded_path(root: &Path, relative: &Path) -> Result<PathBuf, StorageError> {
    if relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(StorageError::UnsafePath);
    }
    let mut path = root.to_path_buf();
    let count = relative.components().count();
    for (index, part) in relative.components().enumerate() {
        path.push(part.as_os_str());
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() || (index + 1 < count && !m.is_dir()) => {
                return Err(StorageError::UnsafePath)
            }
            Ok(_) => protection::validate_existing(&path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(StorageError::Io(e)),
        }
    }
    Ok(path)
}

fn read_regular(root: &Path, relative: &Path) -> Result<Option<Vec<u8>>, StorageError> {
    open_regular(&guarded_path(root, relative)?)?
        .map(read_bytes)
        .transpose()
}

fn open_regular(path: &Path) -> Result<Option<File>, StorageError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StorageError::Io(e)),
        Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
            return Err(StorageError::UnsafePath)
        }
        Ok(_) => (),
    }
    let file = File::open(path).map_err(StorageError::Io)?;
    if !file.metadata().map_err(StorageError::Io)?.is_file() {
        return Err(StorageError::UnsafePath);
    }
    Ok(Some(file))
}

fn read_bytes(mut file: File) -> Result<Vec<u8>, StorageError> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(StorageError::Io)?;
    Ok(bytes)
}

fn open_private_recovery(path: &Path) -> Result<Option<File>, StorageError> {
    let Some(file) = open_regular(path)? else {
        return Ok(None);
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = file.metadata().map_err(StorageError::Io)?;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(StorageError::UnsafePath);
        }
        #[cfg(target_os = "macos")]
        protection::validate_private_recovery(path, &metadata)?;
    }
    Ok(Some(file))
}

pub struct FrontendPreferenceStorage(ExclusiveConfigurationRoot);

impl FrontendPreferenceStorage {
    pub fn read(&self) -> Result<Option<Vec<u8>>, StorageError> {
        self.0.read(Path::new("config/frontend.json"))
    }

    pub fn replace(&self, bytes: &[u8]) -> Result<(), StorageError> {
        self.0.replace(Path::new("config/frontend.json"), bytes)
    }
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
        Self::from_lock(root, lock)
    }

    pub fn read_frontend_preferences(root: &Path) -> Result<Option<Vec<u8>>, StorageError> {
        let root = if root.is_absolute() {
            root.to_owned()
        } else {
            std::env::current_dir()
                .map_err(StorageError::Io)?
                .join(root)
        };
        protection::validate_inspection_ancestry(&root)?;
        read_regular(&root, Path::new("config/frontend.json"))
    }

    /// Frontend owns only its preference file and a separate lock namespace.
    pub fn frontend_preferences(root: &Path) -> Result<FrontendPreferenceStorage, StorageError> {
        let root = if root.is_absolute() {
            root.to_owned()
        } else {
            std::env::current_dir()
                .map_err(StorageError::Io)?
                .join(root)
        };
        protection::validate_inspection_ancestry(&root)?;
        fs::create_dir_all(&root).map_err(StorageError::Io)?;
        let root = root.canonicalize().map_err(StorageError::Io)?;
        protection::validate_namespace(&root)?;
        let config = guarded_path(&root, Path::new("config/frontend.json"))?;
        fs::create_dir_all(config.parent().ok_or(StorageError::UnsafePath)?)
            .map_err(StorageError::Io)?;
        let lock_path = guarded_path(&root, Path::new("config/.frontend-preferences.lock"))?;
        if fs::symlink_metadata(&lock_path).is_ok_and(|metadata| !metadata.is_file()) {
            return Err(StorageError::UnsafePath);
        }
        let lock = private_options()
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(StorageError::Io)?;
        protection::validate_existing(&lock_path)?;
        Ok(FrontendPreferenceStorage(Self::from_lock(root, lock)?))
    }

    fn from_lock(root: PathBuf, lock: File) -> Result<Self, StorageError> {
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => StorageError::Busy,
            fs::TryLockError::Error(e) => StorageError::Io(e),
        })?;
        Ok(Self {
            root,
            _lock: lock,
            #[cfg(windows)]
            identity_operation: std::sync::Mutex::new(()),
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            identity_root: None,
            #[cfg(test)]
            interruption: std::sync::atomic::AtomicU8::new(0),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, relative: &Path) -> Result<PathBuf, StorageError> {
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        if let Some(root) = &self.identity_root {
            root.verify_custody(self)?;
        }
        guarded_path(&self.root, relative)
    }

    pub fn read(&self, relative: &Path) -> Result<Option<Vec<u8>>, StorageError> {
        #[cfg(windows)]
        if let Some(root) = &self.identity_root {
            if migration_recovery_for_authority(relative).is_some()
                || relative == Path::new("config/rio-provider.json")
                || relative == Path::new(crate::conversation_prompts::INTEGRATION_PATH)
            {
                return root.0.read_migration_resource(self, relative);
            }
        }
        open_regular(&self.path(relative)?)?
            .map(read_bytes)
            .transpose()
    }

    /// All errors are before replacement. Directory durability diagnostics after
    /// the commit point cannot turn committed bytes into an uncommitted result.
    pub fn replace(&self, relative: &Path, bytes: &[u8]) -> Result<(), StorageError> {
        #[cfg(windows)]
        if let Some(root) = &self.identity_root {
            if migration_recovery_for_authority(relative).is_some()
                || relative == Path::new("config/rio-provider.json")
                || relative == Path::new(crate::conversation_prompts::INTEGRATION_PATH)
            {
                return root.0.replace_guarded(self, relative, bytes).map(|_| ());
            }
        }
        self.replace_generic(relative, bytes).map(|_| ())
    }

    /// Returns whether parent durability was confirmed after the commit point.
    pub fn replace_with_durability(
        &self,
        relative: &Path,
        bytes: &[u8],
    ) -> Result<bool, StorageError> {
        #[cfg(windows)]
        if let Some(root) = &self.identity_root {
            if let Some(recovery) = migration_recovery_for_authority(relative) {
                return root.0.replace_migration(self, relative, &recovery, bytes);
            }
        }
        self.replace_generic(relative, bytes)
    }

    fn replace_generic(&self, relative: &Path, bytes: &[u8]) -> Result<bool, StorageError> {
        let path = self.path(relative)?;
        let parent = path.parent().ok_or(StorageError::UnsafePath)?;
        fs::create_dir_all(parent).map_err(StorageError::Io)?;
        self.path(relative)?;
        let temporary = parent.join(format!(".configuration-{}.tmp", Uuid::new_v4()));
        let file = private_options()
            .create_new(true)
            .open(&temporary)
            .map_err(StorageError::Io)?;
        self.commit_temporary(file, &temporary, &path, bytes, |_, _| Ok(()))
    }

    fn commit_temporary(
        &self,
        mut file: File,
        temporary: &Path,
        path: &Path,
        bytes: &[u8],
        mut validate: impl FnMut(&File, &Path) -> Result<(), StorageError>,
    ) -> Result<bool, StorageError> {
        let parent = path.parent().ok_or(StorageError::UnsafePath)?;
        let result = (|| {
            validate(&file, temporary)?;
            file.write_all(bytes).map_err(StorageError::Io)?;
            file.sync_all().map_err(StorageError::Io)?;
            #[cfg(test)]
            if self.interrupt(3) {
                return Err(StorageError::Io(io::Error::other(
                    "injected before replace",
                )));
            }
            validate(&file, temporary)?;
            drop(file);
            fs::rename(temporary, path).map_err(StorageError::Io)
        })();
        if let Err(e) = result {
            let _ = fs::remove_file(temporary);
            return Err(e);
        }
        #[cfg(test)]
        let interrupted = self.interrupt(4);
        #[cfg(not(test))]
        let interrupted = false;
        let durable = !interrupted && sync_directory(parent).is_ok();
        #[cfg(unix)]
        if !durable {
            log::warn!("configuration committed; directory durability not confirmed");
        }
        Ok(durable)
    }

    #[cfg(test)]
    fn interrupt(&self, point: u8) -> bool {
        self.interruption
            .compare_exchange(
                point,
                0,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_ok()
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
                    || self
                        .read(&relative.with_extension("legacy-recovery.json"))?
                        .as_deref()
                        != Some(bytes)
                {
                    return Err(StorageError::UnsafePath);
                }
            }
            Err(e) => return Err(StorageError::Io(e)),
        }
        Ok(())
    }

    /// Observe a fixed recovery name for a repair report without opening the leaf.
    pub fn has_legacy_recovery(
        &self,
        resource: RecoveryResource<'_>,
    ) -> Result<bool, StorageError> {
        let relative = resource.relative_path()?;
        #[cfg(windows)]
        if let Some(root) = &self.identity_root {
            return root.0.observe_migration_recovery(self, &relative);
        }
        let parent = self.path(relative.parent().ok_or(StorageError::UnsafePath)?)?;
        let name = relative.file_name().ok_or(StorageError::UnsafePath)?;
        match fs::symlink_metadata(parent.join(name)) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(StorageError::Io(error)),
        }
    }

    /// Read an existing recovery file through the same guards as a retention retry.
    pub fn read_legacy_recovery(
        &self,
        resource: RecoveryResource<'_>,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let relative = resource.relative_path()?;
        #[cfg(windows)]
        if let Some(root) = &self.identity_root {
            return root.0.read_migration_resource(self, &relative);
        }
        open_private_recovery(&self.path(&relative)?)?
            .map(read_bytes)
            .transpose()
    }

    /// Publish classified nonsecret bytes without replacing any existing evidence.
    pub fn retain_legacy(
        &self,
        resource: RecoveryResource<'_>,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        let relative = resource.relative_path()?;
        #[cfg(windows)]
        if let Some(root) = &self.identity_root {
            return root.0.retain_migration(self, &relative, bytes);
        }
        let path = self.path(&relative)?;
        let parent = path.parent().ok_or(StorageError::UnsafePath)?;
        // The authoritative legacy input already exists, so its parent must exist.
        let check_existing = || -> Result<(), StorageError> {
            let mut file =
                open_private_recovery(&self.path(&relative)?)?.ok_or(StorageError::UnsafePath)?;
            let mut retained = Vec::new();
            file.read_to_end(&mut retained).map_err(StorageError::Io)?;
            if retained != bytes {
                return Err(StorageError::UnsafePath);
            }
            #[cfg(test)]
            if self.interrupt(5) {
                return Err(StorageError::Io(io::Error::other(
                    "injected recovery sync failure",
                )));
            }
            file.sync_all().map_err(StorageError::Io)?;
            sync_directory(parent)
        };
        if path.exists() {
            return check_existing();
        }
        let temporary = parent.join(format!(".configuration-recovery-{}.tmp", Uuid::new_v4()));
        let mut file = private_options()
            .create_new(true)
            .open(&temporary)
            .map_err(StorageError::Io)?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(StorageError::Io)?;
        drop(file);
        #[cfg(test)]
        if self.interrupt(1) {
            return Err(StorageError::Io(io::Error::other(
                "injected before publication",
            )));
        }
        match fs::hard_link(&temporary, &path) {
            Ok(()) => {
                #[cfg(test)]
                if self.interrupt(2) {
                    return Err(StorageError::Io(io::Error::other(
                        "injected after publication",
                    )));
                }
                sync_directory(parent)?;
                // Debris removal is optional; never delete a published recovery.
                let _ = fs::remove_file(&temporary);
                Ok(())
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => check_existing(),
            Err(e) => Err(StorageError::Io(e)),
        }
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> Result<(), StorageError> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(StorageError::Io)
}
#[cfg(not(unix))]
fn sync_directory(_: &Path) -> Result<(), StorageError> {
    Err(StorageError::UnsafePath)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn persisted_inspection_rejects_symlink_ancestors_even_with_missing_tail() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let actual = base.join("actual");
        fs::create_dir(&actual).unwrap();
        fs::create_dir(actual.join("child")).unwrap();
        let link = base.join("link");
        symlink(&actual, &link).unwrap();
        assert!(matches!(
            read_persisted_settings(&link),
            Err(StorageError::UnsafePath)
        ));
        for suffix in ["/", "/.", "/../actual"] {
            let path = PathBuf::from(format!("{}{}", link.display(), suffix));
            assert!(
                matches!(
                    read_persisted_settings(&path),
                    Err(StorageError::UnsafePath)
                ),
                "{}",
                path.display()
            );
        }
        assert!(matches!(
            read_persisted_settings(&link.join("child")),
            Err(StorageError::UnsafePath)
        ));
        assert!(matches!(
            read_persisted_settings(&link.join("missing")),
            Err(StorageError::UnsafePath)
        ));
        assert!(read_persisted_settings(&actual)
            .unwrap()
            .authority
            .is_none());
        assert!(read_persisted_settings(&base.join("missing/tail"))
            .unwrap()
            .authority
            .is_none());
    }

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
    fn ordinary_settings_accept_direct_read_only_acl() {
        let root = tempfile::tempdir().unwrap();
        let owner = ExclusiveConfigurationRoot::try_acquire(root.path()).unwrap();
        let relative = Path::new("config/settings.json");
        owner.replace(relative, b"old").unwrap();
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(root.path().join(relative))
            .status()
            .unwrap()
            .success());

        assert_eq!(
            owner.read(relative).unwrap().as_deref(),
            Some(b"old".as_slice())
        );
        owner.replace(relative, b"new").unwrap();
        assert_eq!(
            owner.read(relative).unwrap().as_deref(),
            Some(b"new".as_slice())
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_recovery_with_other_user_read_acl() {
        let root = tempfile::tempdir().unwrap();
        let owner = ExclusiveConfigurationRoot::try_acquire(root.path()).unwrap();
        owner
            .replace(Path::new("config/settings.json"), b"old")
            .unwrap();
        let recovery = root.path().join("config/settings.legacy-recovery.json");
        fs::write(&recovery, b"old").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&recovery, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&recovery)
            .status()
            .unwrap()
            .success());
        assert!(owner
            .read_legacy_recovery(RecoveryResource::Settings)
            .is_err());
        assert!(owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        assert_eq!(fs::read(recovery).unwrap(), b"old");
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
    #[cfg(unix)]
    #[test]
    fn recovery_is_private_non_overwriting_and_retryable() {
        let tmp = tempfile::tempdir().unwrap();
        let owner = ExclusiveConfigurationRoot::try_acquire(tmp.path()).unwrap();
        owner
            .replace(Path::new("config/settings.json"), b"original")
            .unwrap();
        owner
            .retain_legacy(RecoveryResource::Settings, b"original")
            .unwrap();
        owner
            .retain_legacy(RecoveryResource::Settings, b"original")
            .unwrap();
        assert!(owner
            .retain_legacy(RecoveryResource::Settings, b"different")
            .is_err());
        assert_eq!(
            fs::read(tmp.path().join("config/settings.legacy-recovery.json")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(tmp.path().join("config/settings.json")).unwrap(),
            b"original"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(tmp.path().join("config/settings.legacy-recovery.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn matching_read_only_recovery_can_be_retried() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let owner = ExclusiveConfigurationRoot::try_acquire(tmp.path()).unwrap();
        let authority = Path::new("config/settings.json");
        owner.replace(authority, b"old").unwrap();
        let recovery = tmp.path().join("config/settings.legacy-recovery.json");
        fs::write(&recovery, b"old").unwrap();
        fs::set_permissions(&recovery, fs::Permissions::from_mode(0o400)).unwrap();
        owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .unwrap();
        assert_eq!(owner.read(authority).unwrap().unwrap(), b"old");
        assert_eq!(
            fs::metadata(&recovery).unwrap().permissions().mode() & 0o777,
            0o400
        );
        assert_eq!(fs::read(recovery).unwrap(), b"old");
    }
    #[cfg(unix)]
    #[test]
    fn matching_recovery_sync_failure_blocks_retry() {
        use std::sync::atomic::Ordering;
        let tmp = tempfile::tempdir().unwrap();
        let owner = ExclusiveConfigurationRoot::try_acquire(tmp.path()).unwrap();
        let authority = Path::new("config/settings.json");
        owner.replace(authority, b"old").unwrap();
        owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .unwrap();
        owner.interruption.store(5, Ordering::SeqCst);
        assert!(owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        assert_eq!(owner.read(authority).unwrap().unwrap(), b"old");
        assert_eq!(
            fs::read(tmp.path().join("config/settings.legacy-recovery.json")).unwrap(),
            b"old"
        );
        owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn interruption_reports_publication_and_replacement_boundaries() {
        use std::sync::atomic::Ordering;
        for point in 1..=4 {
            let tmp = tempfile::tempdir().unwrap();
            let owner = ExclusiveConfigurationRoot::try_acquire(tmp.path()).unwrap();
            let authority = Path::new("config/settings.json");
            owner.replace(authority, b"old").unwrap();
            owner.interruption.store(point, Ordering::SeqCst);
            if point <= 2 {
                assert!(owner
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .is_err());
                assert_eq!(owner.read(authority).unwrap().unwrap(), b"old");
                owner
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .unwrap();
            } else {
                owner
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .unwrap();
                let result = owner.replace_with_durability(authority, b"new");
                if point == 3 {
                    assert!(result.is_err());
                    assert_eq!(owner.read(authority).unwrap().unwrap(), b"old");
                } else {
                    assert!(!result.unwrap());
                    assert_eq!(owner.read(authority).unwrap().unwrap(), b"new");
                }
            }
            assert_eq!(
                fs::read(tmp.path().join("config/settings.legacy-recovery.json")).unwrap(),
                b"old"
            );
        }
    }
    #[cfg(windows)]
    fn private_test_directory() -> tempfile::TempDir {
        // Windows TEMP can grant other accounts access to newly created directories.
        tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn unsupported_directory_durability_blocks_recovery() {
        let tmp = private_test_directory();
        let owner = ExclusiveConfigurationRoot::try_acquire(tmp.path()).unwrap();
        let authority = Path::new("config/settings.json");
        owner.replace(authority, b"old").unwrap();
        assert!(owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        assert_eq!(owner.read(authority).unwrap().unwrap(), b"old");
        let recovery = tmp.path().join("config/settings.legacy-recovery.json");
        if recovery.exists() {
            assert_eq!(fs::read(recovery).unwrap(), b"old");
        }
        assert!(owner
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        assert_eq!(owner.read(authority).unwrap().unwrap(), b"old");
    }
    #[test]
    fn custody_replacement_and_failure() {
        #[cfg(windows)]
        let tmp = private_test_directory();
        #[cfg(not(windows))]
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
