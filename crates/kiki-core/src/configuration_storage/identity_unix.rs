//! Unix storage for the two fixed Integration identity records.
use super::{
    protection, ExclusiveConfigurationRoot, IdentityRecord, StorageError,
    IDENTITY_RECORD_LIMIT as LIMIT,
};
use std::ffi::{c_char, c_int, c_uint, CString, OsStr};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

const LOCK: &str = ".configuration.lock";
const STAGED_RECORD: &str = ".integration-identity.stage";

// POSIX calls are available in the system libc. Keep the target ABI flags
// local to this small storage adapter instead of adding a package.
#[cfg(target_os = "macos")]
const OPEN_FLAGS: c_int = 0x0100_0000 | 0x100 | 0x4; // CLOEXEC, NOFOLLOW, NONBLOCK
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const OPEN_FLAGS: c_int = 0x80000 | 0x8000 | 0x800;
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "aarch64", target_arch = "arm"))
))]
const OPEN_FLAGS: c_int = 0x80000 | 0x20000 | 0x800;
#[cfg(target_os = "macos")]
const CREATE_PRIVATE: c_int = 1 | 512 | 2048; // WRONLY, CREAT, EXCL
#[cfg(target_os = "linux")]
const CREATE_PRIVATE: c_int = 1 | 64 | 128;
#[cfg(target_os = "macos")]
const CREATE_LOCK: c_int = 2 | 512; // RDWR, CREAT
#[cfg(target_os = "linux")]
const CREATE_LOCK: c_int = 2 | 64;
#[cfg(target_os = "macos")]
const DIRECTORY_ONLY: c_int = 0x0010_0000;
#[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
const DIRECTORY_ONLY: c_int = 0x4000;
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "aarch64", target_arch = "arm"))
))]
const DIRECTORY_ONLY: c_int = 0x10000;
#[cfg(target_os = "macos")]
type Mode = u16;
#[cfg(target_os = "linux")]
type Mode = u32;

unsafe extern "C" {
    fn openat(parent: c_int, name: *const c_char, flags: c_int, ...) -> c_int;
    fn mkdirat(parent: c_int, name: *const c_char, mode: Mode) -> c_int;
    fn renameat(parent: c_int, name: *const c_char, dest: c_int, new: *const c_char) -> c_int;
    fn unlinkat(parent: c_int, name: *const c_char, flags: c_int) -> c_int;
}

#[derive(Debug)]
struct Directory {
    path: PathBuf,
    file: File,
}

/// Open current root and ancestor handles for fixed identity storage.
#[derive(Debug)]
pub(super) struct UnixIdentityRoot {
    chain: Vec<Directory>,
    canonical: PathBuf,
    config: Mutex<Option<Arc<Directory>>>,
}

fn native_name(name: &OsStr) -> Result<CString, StorageError> {
    CString::new(name.as_bytes()).map_err(|_| StorageError::UnsafePath)
}

fn io_result<T>(result: io::Result<T>) -> Result<T, StorageError> {
    result.map_err(StorageError::Io)
}

fn open_name(parent: &File, name: &CString, flags: c_int) -> io::Result<File> {
    // SAFETY: live directory descriptor, NUL-terminated basename and a mode
    // argument for O_CREAT. A successful fd is transferred to File exactly once.
    let fd = unsafe {
        openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            OPEN_FLAGS | flags,
            0o600 as c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn same_object(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino() && a.mode() == b.mode() && a.uid() == b.uid()
}

fn binding(file: &File, path: &Path) -> Result<Metadata, StorageError> {
    let held = io_result(file.metadata())?;
    let named = io_result(fs::symlink_metadata(path))?;
    if named.file_type().is_symlink() || !same_object(&held, &named) {
        return Err(StorageError::UnsafePath);
    }
    Ok(held)
}

impl Directory {
    fn child(&self, name: &OsStr) -> Result<Option<Self>, StorageError> {
        let path = self.path.join(name);
        let file = match open_name(&self.file, &native_name(name)?, DIRECTORY_ONLY) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StorageError::Io(e)),
        };
        if !binding(&file, &path)?.is_dir() {
            return Err(StorageError::UnsafePath);
        }
        Ok(Some(Self { path, file }))
    }

    fn verify(&self) -> Result<(), StorageError> {
        if !binding(&self.file, &self.path)?.is_dir() {
            return Err(StorageError::UnsafePath);
        }
        Ok(())
    }

    fn verify_private(&self) -> Result<(), StorageError> {
        let metadata = binding(&self.file, &self.path)?;
        if !metadata.is_dir() {
            return Err(StorageError::UnsafePath);
        }
        protection::validate_held(&self.path, &metadata, true, false)?;
        self.verify()
    }
}

impl UnixIdentityRoot {
    /// Observe without creating directories or acquiring writer custody.
    pub(super) fn open(path: &Path) -> Result<Option<Self>, StorageError> {
        Self::open_inner(path, false)
    }

    /// Create a missing root through its protected parent handles before the
    /// explicit action acquires custody. Publication confirms the bindings.
    pub(super) fn ensure_present(path: &Path) -> Result<Self, StorageError> {
        Self::open_inner(path, true)?.ok_or(StorageError::UnsafePath)
    }

    fn open_inner(path: &Path, create: bool) -> Result<Option<Self>, StorageError> {
        Self::open_inner_after_inspection(path, create, || {})
    }

    fn open_inner_after_inspection(
        path: &Path,
        create: bool,
        after_inspection: impl FnOnce(),
    ) -> Result<Option<Self>, StorageError> {
        let original = if path.is_absolute() {
            path.to_path_buf()
        } else {
            io_result(std::env::current_dir())?.join(path)
        };
        if !original.components().all(|part| match part {
            Component::RootDir | Component::CurDir => true,
            Component::Normal(name) => !name.as_bytes().contains(&0),
            _ => false,
        }) {
            return Err(StorageError::UnsafePath);
        }
        let mut chain = vec![Directory {
            path: PathBuf::from("/"),
            file: io_result(File::open("/"))?,
        }];
        after_inspection();
        for part in original.components() {
            match part {
                Component::RootDir | Component::CurDir => (),
                Component::Normal(name) => {
                    verify_ancestors(&chain)?;
                    let parent = chain.last().unwrap();
                    let child = match parent.child(name)? {
                        Some(child) => child,
                        None if !create => {
                            verify_ancestors(&chain)?;
                            return Ok(None);
                        }
                        None => {
                            verify_ancestors(&chain)?;
                            create_child(parent, name)?;
                            let child = parent.child(name)?.ok_or(StorageError::UnsafePath)?;
                            child.verify_private()?;
                            child
                        }
                    };
                    chain.push(child);
                }
                _ => return Err(StorageError::UnsafePath),
            }
        }
        let canonical = io_result(original.canonicalize())?;
        let root = Self {
            chain,
            canonical,
            config: Mutex::new(None),
        };
        root.verify()?;
        let config = root.directory().child(OsStr::new("config"))?;
        if let Some(config) = &config {
            config.verify_private()?;
        }
        *root.config.lock().map_err(|_| StorageError::UnsafePath)? = config.map(Arc::new);
        root.verify()?;
        Ok(Some(root))
    }

    fn directory(&self) -> &Directory {
        self.chain.last().expect("retained root handle")
    }

    pub(super) fn canonical_path(&self) -> &Path {
        &self.canonical
    }

    pub(super) fn fingerprint(&self) -> Result<(u64, u64), StorageError> {
        self.config(false)?;
        self.verify()?;
        let metadata = io_result(self.directory().file.metadata())?;
        Ok((metadata.dev(), metadata.ino()))
    }

    pub(super) fn verify(&self) -> Result<(), StorageError> {
        verify_ancestors(&self.chain)?;
        let root = self.directory();
        let metadata = binding(&root.file, &root.path)?;
        protection::validate_held(&root.path, &metadata, true, true)?;
        binding(&root.file, &self.canonical)?;
        Ok(())
    }

    // Identity reads share this binding through classification. Only the guarded
    // publisher may advance a confirmed missing config directory to a held one.
    fn config(&self, create: bool) -> Result<Option<Arc<Directory>>, StorageError> {
        let name = OsStr::new("config");
        let mut held = self.config.lock().map_err(|_| StorageError::UnsafePath)?;
        if let Some(config) = held.as_ref() {
            config.verify_private()?;
            return Ok(Some(Arc::clone(config)));
        }
        if self.directory().child(name)?.is_some() {
            return Err(StorageError::UnsafePath);
        }
        if create {
            self.verify()?;
            create_child(self.directory(), name)?;
            let config = self
                .directory()
                .child(name)?
                .ok_or(StorageError::UnsafePath)?;
            config.verify_private()?;
            *held = Some(Arc::new(config));
        }
        self.verify()?;
        Ok(held.clone())
    }

    pub(super) fn read(&self, record: IdentityRecord) -> Result<Option<Vec<u8>>, StorageError> {
        self.verify()?;
        let Some(config) = self.config(false)? else {
            self.verify()?;
            return Ok(None);
        };
        let path = config.path.join(record.name());
        let Some(file) = open_record(&config, record)? else {
            config.verify_private()?;
            self.verify()?;
            return Ok(None);
        };
        let mut bytes = Vec::new();
        io_result((&file).take((LIMIT + 1) as u64).read_to_end(&mut bytes))?;
        // One extra byte distinguishes malformed oversized contents from a
        // protected but unsafe-to-open file without reading it unboundedly.
        validate_record(&file, &path)?;
        config.verify_private()?;
        self.verify()?;
        Ok(Some(bytes))
    }

    pub(super) fn endpoint_absent(&self) -> Result<bool, StorageError> {
        self.verify()?;
        let relative = Path::new(super::IDENTITY_ENDPOINT);
        let mut components = relative.components();
        let leaf = components.next_back().ok_or(StorageError::UnsafePath)?;
        let mut parent = self.directory();
        let mut directories: Vec<Directory> = Vec::new();
        for part in components {
            let Component::Normal(name) = part else {
                return Err(StorageError::UnsafePath);
            };
            let Some(child) = parent.child(name)? else {
                for directory in &directories {
                    directory.verify_private()?;
                }
                self.verify()?;
                return Ok(true);
            };
            child.verify_private()?;
            directories.push(child);
            parent = directories.last().unwrap();
        }
        let Component::Normal(leaf) = leaf else {
            return Err(StorageError::UnsafePath);
        };
        let absent = match fs::symlink_metadata(parent.path.join(leaf)) {
            Ok(_) => false,
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(e) => return Err(StorageError::Io(e)),
        };
        for dir in &directories {
            dir.verify_private()?;
        }
        self.verify()?;
        Ok(absent)
    }

    pub(super) fn acquire_writer(&self) -> Result<ExclusiveConfigurationRoot, StorageError> {
        self.verify()?;
        let name = native_name(OsStr::new(LOCK))?;
        let path = self.canonical.join(LOCK);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_file() => return Err(StorageError::UnsafePath),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(StorageError::Io(error)),
        }
        let lock = io_result(open_name(&self.directory().file, &name, CREATE_LOCK))?;
        validate_record(&lock, &path)?;
        let writer = ExclusiveConfigurationRoot::from_lock(self.canonical.clone(), lock)?;
        self.verify_custody(&writer)?;
        Ok(writer)
    }

    pub(super) fn verify_custody(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<(), StorageError> {
        self.verify()?;
        if writer.root() != self.canonical_path() {
            return Err(StorageError::UnsafePath);
        }
        let lock = self.canonical_path().join(LOCK);
        let observed = binding(&writer._lock, &lock)?;
        protection::validate_held(&lock, &observed, true, false)?;
        if !observed.is_file() || observed.nlink() != 1 {
            return Err(StorageError::UnsafePath);
        }
        Ok(())
    }

    pub(super) fn is_empty(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<bool, StorageError> {
        self.verify_custody(writer)?;
        let empty = empty_directory(self.directory(), true, 0)?;
        self.verify_custody(writer)?;
        Ok(empty)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn allows_initial_identity(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<bool, StorageError> {
        self.verify_custody(writer)?;
        let directory = self.directory();
        let before = binding(&directory.file, &directory.path)?;
        let config = self.config(false)?;
        for entry in io_result(fs::read_dir(&directory.path))? {
            let name = io_result(entry)?.file_name();
            if name == LOCK || (name == "config" && config.is_some()) {
                continue;
            }
            if name == "config" {
                return Err(StorageError::UnsafePath);
            }
            let Some(child) = directory.child(&name)? else {
                return Err(StorageError::UnsafePath);
            };
            if !empty_directory(&child, false, 1)? {
                return Ok(false);
            }
        }
        if let Some(config) = config {
            if !frontend_only_config(&config)? {
                return Ok(false);
            }
        }
        confirm_unchanged(directory, &before)?;
        self.verify_custody(writer)?;
        Ok(true)
    }

    fn sync_parent_bindings(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<(), StorageError> {
        self.verify_custody(writer)?;
        // Each held directory confirms the name of the next one. Include the
        // root itself for config. Retry even when a previous rename is visible.
        for directory in &self.chain {
            #[cfg(test)]
            {
                let path = self.directory().path.as_path();
                if (directory.path == path && writer.interrupt(5))
                    || (Some(directory.path.as_path()) == path.parent() && writer.interrupt(6))
                    || (Some(directory.path.as_path()) == path.parent().and_then(Path::parent)
                        && writer.interrupt(10))
                {
                    return Err(injected_barrier());
                }
            }
            io_result(directory.file.sync_all())?;
        }
        self.verify_custody(writer)
    }

    /// Reconfirm the already present pending records before a resumed commit.
    pub(super) fn confirm_pair(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<(), StorageError> {
        self.verify_custody(writer)?;
        let config = self.config(false)?.ok_or(StorageError::UnsafePath)?;
        let marker =
            open_record(&config, IdentityRecord::Marker)?.ok_or(StorageError::UnsafePath)?;
        let credential =
            open_record(&config, IdentityRecord::Credential)?.ok_or(StorageError::UnsafePath)?;
        self.sync_parent_bindings(writer)?;
        io_result(marker.sync_all())?;
        io_result(credential.sync_all())?;
        config.verify_private()?;
        #[cfg(test)]
        if writer.interrupt(9) {
            return Err(injected_barrier());
        }
        io_result(config.file.sync_all())?;
        validate_record(&marker, &config.path.join(IdentityRecord::Marker.name()))?;
        validate_record(
            &credential,
            &config.path.join(IdentityRecord::Credential.name()),
        )?;
        config.verify_private()?;
        self.verify_custody(writer)
    }

    /// Confirm binding durability before replacing one of the fixed records.
    /// Any error must stop the caller, even if replacement was already visible.
    pub(super) fn publish(
        &self,
        writer: &ExclusiveConfigurationRoot,
        record: IdentityRecord,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        self.publish_inner(writer, record, bytes, || {})
    }

    fn publish_inner(
        &self,
        writer: &ExclusiveConfigurationRoot,
        record: IdentityRecord,
        bytes: &[u8],
        before_replace: impl FnOnce(),
    ) -> Result<(), StorageError> {
        if bytes.len() > LIMIT {
            return Err(StorageError::UnsafePath);
        }
        self.verify_custody(writer)?;
        let config = self.config(true)?.ok_or(StorageError::UnsafePath)?;
        self.verify_custody(writer)?;
        config.verify_private()?;
        self.sync_parent_bindings(writer)?;
        let _ = open_record(&config, record)?;
        // A crashed transaction can leave this private stage. Under the writer
        // lock, prove its binding before removal and confirm the removal.
        let temp_name = native_name(OsStr::new(STAGED_RECORD))?;
        let temp_path = config.path.join(STAGED_RECORD);
        if let Some(staged) = open_private_file(&config, STAGED_RECORD)? {
            self.verify_custody(writer)?;
            config.verify_private()?;
            validate_record(&staged, &temp_path)?;
            unlink_stage(&config, &temp_name, &staged)?;
            io_result(config.file.sync_all())?;
        }
        config.verify_private()?;
        let leaf_name = native_name(OsStr::new(record.name()))?;
        let mut file = io_result(open_name(&config.file, &temp_name, CREATE_PRIVATE))?;
        let installed = (|| {
            validate_record(&file, &temp_path)?;
            io_result(file.write_all(bytes))?;
            io_result(file.sync_all())?;
            before_replace();
            self.verify_custody(writer)?;
            config.verify_private()?;
            validate_record(&file, &temp_path)?;
            #[cfg(test)]
            if writer.interrupt(7) {
                return Err(injected_barrier());
            }
            // SAFETY: both names are fixed relative to the same held directory.
            if unsafe {
                renameat(
                    config.file.as_raw_fd(),
                    temp_name.as_ptr(),
                    config.file.as_raw_fd(),
                    leaf_name.as_ptr(),
                )
            } != 0
            {
                return Err(StorageError::Io(io::Error::last_os_error()));
            }
            Ok(())
        })();
        if let Err(error) = installed {
            let _ = unlink_stage(&config, &temp_name, &file);
            return Err(error);
        }
        #[cfg(test)]
        if writer.interrupt(8) {
            return Err(injected_barrier());
        }
        io_result(config.file.sync_all())?;
        validate_record(&file, &config.path.join(record.name()))?;
        config.verify_private()?;
        self.verify_custody(writer)
    }
}

fn verify_ancestors(chain: &[Directory]) -> Result<(), StorageError> {
    for directory in chain {
        let metadata = binding(&directory.file, &directory.path)?;
        if !metadata.is_dir() {
            return Err(StorageError::UnsafePath);
        }
        protection::validate_held(&directory.path, &metadata, false, true)?;
        directory.verify()?;
    }
    Ok(())
}

fn create_child(parent: &Directory, name: &OsStr) -> Result<(), StorageError> {
    let name = native_name(name)?;
    // SAFETY: live directory handle and a NUL-terminated basename.
    if unsafe { mkdirat(parent.file.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        return Err(StorageError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

fn open_record(config: &Directory, record: IdentityRecord) -> Result<Option<File>, StorageError> {
    open_private_file(config, record.name())
}

fn open_private_file(config: &Directory, name: &str) -> Result<Option<File>, StorageError> {
    let path = config.path.join(name);
    let expected = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => Some(metadata),
        Ok(_) => return Err(StorageError::UnsafePath),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(StorageError::Io(e)),
    };
    let file = match open_name(&config.file, &native_name(OsStr::new(name))?, 0) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound && expected.is_none() => {
            return Ok(None)
        }
        Err(error) => return Err(StorageError::Io(error)),
    };
    validate_record(&file, &path)?;
    let actual = io_result(file.metadata())?;
    if !expected.is_some_and(|expected| same_object(&expected, &actual)) {
        return Err(StorageError::UnsafePath);
    }
    Ok(Some(file))
}

fn unlink_stage(config: &Directory, name: &CString, held: &File) -> Result<(), StorageError> {
    let current = io_result(open_name(&config.file, name, 0))?;
    if !same_object(
        &io_result(held.metadata())?,
        &io_result(current.metadata())?,
    ) {
        return Err(StorageError::UnsafePath);
    }
    // SAFETY: live directory descriptor and a fixed, validated stage name.
    if unsafe { unlinkat(config.file.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(StorageError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
fn injected_barrier() -> StorageError {
    StorageError::Io(io::Error::other("injected identity publication failure"))
}

fn validate_record(file: &File, path: &Path) -> Result<(), StorageError> {
    let meta = binding(file, path)?;
    protection::validate_held(path, &meta, true, false)?;
    #[cfg(target_os = "macos")]
    protection::validate_private_recovery(path, &meta)?;
    if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn confirm_unchanged(directory: &Directory, before: &Metadata) -> Result<(), StorageError> {
    let after = binding(&directory.file, &directory.path)?;
    if !same_version(before, &after) {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn same_version(before: &Metadata, after: &Metadata) -> bool {
    same_object(before, after)
        && before.nlink() == after.nlink()
        && before.len() == after.len()
        && (before.mtime(), before.mtime_nsec()) == (after.mtime(), after.mtime_nsec())
        && (before.ctime(), before.ctime_nsec()) == (after.ctime(), after.ctime_nsec())
}

#[cfg(target_os = "macos")]
fn frontend_only_config(config: &Directory) -> Result<bool, StorageError> {
    // Limit admission reads, including when a file grows after it is opened.
    const PREFERENCES_LIMIT: u64 = 1024 * 1024;
    let before = binding(&config.file, &config.path)?;
    let mut observed = Vec::new();
    for entry in io_result(fs::read_dir(&config.path))? {
        let name = io_result(entry)?.file_name();
        let limit = match name.to_str() {
            Some("frontend.json") => PREFERENCES_LIMIT,
            Some(".frontend-preferences.lock") => 0,
            _ => {
                let Some(child) = config.child(&name)? else {
                    return Err(StorageError::UnsafePath);
                };
                if !empty_directory(&child, false, 2)? {
                    return Ok(false);
                }
                continue;
            }
        };
        let path = config.path.join(&name);
        let file = io_result(open_name(&config.file, &native_name(&name)?, 0))?;
        validate_record(&file, &path)?;
        let metadata = binding(&file, &path)?;
        let mut bytes = Vec::new();
        io_result((&file).take(limit + 1).read_to_end(&mut bytes))?;
        if bytes.len() as u64 > limit {
            return Ok(false);
        }
        if limit != 0 && crate::frontend_preferences::decode(Some(&bytes)).is_err() {
            return Ok(false);
        }
        observed.push((file, path, metadata));
    }
    for (file, path, metadata) in observed {
        validate_record(&file, &path)?;
        if !same_version(&metadata, &binding(&file, &path)?) {
            return Err(StorageError::UnsafePath);
        }
    }
    confirm_unchanged(config, &before)?;
    config.verify_private()?;
    Ok(true)
}

fn empty_directory(directory: &Directory, root: bool, depth: usize) -> Result<bool, StorageError> {
    if depth >= 128 {
        return Err(StorageError::UnsafePath);
    }
    directory.verify_private()?;
    for entry in io_result(fs::read_dir(&directory.path))? {
        let entry = io_result(entry)?;
        if root && entry.file_name() == LOCK {
            continue;
        }
        if !io_result(entry.file_type())?.is_dir() {
            return Ok(false);
        }
        let child = directory
            .child(&entry.file_name())?
            .ok_or(StorageError::UnsafePath)?;
        child.verify_private()?;
        if !empty_directory(&child, false, depth + 1)? {
            return Ok(false);
        }
    }
    directory.verify_private()?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::Ordering;

    #[test]
    fn inspect_is_nonallocating_and_records_are_guarded() {
        let temporary = tempfile::tempdir().unwrap();
        let base = temporary.path().canonicalize().unwrap();
        let path = base.join("missing");
        assert!(UnixIdentityRoot::open(&path).unwrap().is_none());
        assert!(!path.exists());
        UnixIdentityRoot::ensure_present(&path).unwrap();
        let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
        assert!(root.read(IdentityRecord::Marker).unwrap().is_none());
        assert!(fs::read_dir(&path).unwrap().next().is_none());
        let writer = ExclusiveConfigurationRoot::try_acquire(&path).unwrap();
        assert!(root.is_empty(&writer).unwrap());
        root.publish(&writer, IdentityRecord::Marker, b"marker")
            .unwrap();
        assert_eq!(
            root.read(IdentityRecord::Marker).unwrap().unwrap(),
            b"marker"
        );
        let marker = path.join("config/integration-target.json");
        let alias = path.join("config/link");
        fs::hard_link(&marker, &alias).unwrap();
        assert!(root.read(IdentityRecord::Marker).is_err());
        fs::remove_file(&alias).unwrap();
        fs::write(&marker, vec![0; LIMIT + 8]).unwrap();
        assert_eq!(
            root.read(IdentityRecord::Marker).unwrap().unwrap().len(),
            LIMIT + 1
        );
        fs::rename(&marker, &alias).unwrap();
        symlink(&alias, &marker).unwrap();
        assert!(root.read(IdentityRecord::Marker).is_err());
        assert!(!root.is_empty(&writer).unwrap());
    }

    #[test]
    fn unsafe_intermediate_appearing_after_inspection_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        for create in [false, true] {
            let temporary = tempfile::tempdir().unwrap();
            let intermediate = temporary.path().canonicalize().unwrap().join("late");
            let path = intermediate.join("root");
            let result = UnixIdentityRoot::open_inner_after_inspection(&path, create, || {
                fs::create_dir(&intermediate).unwrap();
                fs::set_permissions(&intermediate, fs::Permissions::from_mode(0o777)).unwrap();
            });
            assert!(result.is_err());
            assert!(!path.exists());
        }
    }

    #[test]
    fn invalid_suffix_refuses_before_absence_or_creation() {
        let temporary = tempfile::tempdir().unwrap();
        let parent = temporary.path().canonicalize().unwrap();
        let missing = parent.join("missing");
        let path = missing.join("../root");
        assert!(UnixIdentityRoot::open(&path).is_err());
        assert!(UnixIdentityRoot::ensure_present(&path).is_err());
        assert!(!missing.exists());
    }

    #[test]
    fn replacing_config_between_record_reads_cannot_combine_absences() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap();
        let config = path.join("config");
        fs::create_dir(&config).unwrap();
        fs::write(config.join(IdentityRecord::Credential.name()), b"old").unwrap();
        let (root, _writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        assert!(matches!(
            root.read(IdentityRecord::Marker).unwrap(),
            super::super::IdentityRecordRead::Absent
        ));
        fs::rename(&config, path.join("displaced")).unwrap();
        fs::create_dir(&config).unwrap();
        fs::write(config.join(IdentityRecord::Marker.name()), b"new").unwrap();
        assert!(root.read(IdentityRecord::Credential).is_err());
        assert!(root.observe().is_err());
    }

    #[test]
    fn publication_after_reopen_removes_interrupted_private_stage() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap();
        let config = path.join("config");
        fs::create_dir(&config).unwrap();
        let stage = config.join(STAGED_RECORD);
        use std::os::unix::fs::OpenOptionsExt;
        let mut staged = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage)
            .unwrap();
        staged.write_all(b"interrupted credential").unwrap();
        staged.sync_all().unwrap();
        drop(staged);

        let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
        let writer = root.acquire_writer().unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"fresh marker")
            .unwrap();
        root.publish(&writer, IdentityRecord::Credential, b"fresh credential")
            .unwrap();
        assert!(!stage.exists());
        assert_eq!(fs::read_dir(config).unwrap().count(), 2);
    }

    #[test]
    fn replacing_config_during_publish_refuses_and_removes_staged_bytes() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap();
        let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
        let writer = root.acquire_writer().unwrap();
        let config = path.join("config");
        let displaced = path.join("displaced");
        let result = root.publish_inner(&writer, IdentityRecord::Credential, b"private", || {
            fs::rename(&config, &displaced).unwrap();
            fs::create_dir(&config).unwrap();
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(config).unwrap().count(), 0);
        assert_eq!(fs::read_dir(displaced).unwrap().count(), 0);
    }

    #[test]
    fn replacing_root_invalidates_the_held_writer_and_absence_observations() {
        let temporary = tempfile::tempdir().unwrap();
        let parent = temporary.path().canonicalize().unwrap();
        let path = parent.join("root");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        fs::rename(&path, parent.join("displaced")).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(root.read(IdentityRecord::Marker).is_err());
        assert!(root.endpoint_absent().is_err());
        assert!(writer.read(Path::new("config/settings.json")).is_err());
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }

    #[test]
    fn surviving_config_needs_parent_confirmation_again() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap().join("new/root");
        assert!(!path.exists());
        for point in [10, 10, 6, 6, 5, 5] {
            let writer = ExclusiveConfigurationRoot::try_acquire(&path).unwrap();
            let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
            writer.interruption.store(point, Ordering::SeqCst);
            assert!(root
                .publish(&writer, IdentityRecord::Marker, b"pending")
                .is_err());
            assert!(path.join("config").is_dir());
            assert!(root.read(IdentityRecord::Marker).unwrap().is_none());
            assert!(root.read(IdentityRecord::Credential).unwrap().is_none());
        }
        let writer = ExclusiveConfigurationRoot::try_acquire(&path).unwrap();
        let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"pending")
            .unwrap();
        assert_eq!(
            root.read(IdentityRecord::Marker).unwrap().unwrap(),
            b"pending"
        );
    }
    #[test]
    fn failed_leaf_barriers_keep_pending_pair_recoverable() {
        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path().canonicalize().unwrap();
        let writer = ExclusiveConfigurationRoot::try_acquire(&path).unwrap();
        let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
        writer.interruption.store(7, Ordering::SeqCst);
        assert!(root
            .publish(&writer, IdentityRecord::Marker, b"pending")
            .is_err());
        assert!(root.read(IdentityRecord::Marker).unwrap().is_none());
        root.publish(&writer, IdentityRecord::Marker, b"pending")
            .unwrap();
        writer.interruption.store(8, Ordering::SeqCst);
        assert!(root
            .publish(&writer, IdentityRecord::Credential, b"credential")
            .is_err());
        drop(writer);
        drop(root);

        let writer = ExclusiveConfigurationRoot::try_acquire(&path).unwrap();
        let root = UnixIdentityRoot::open(&path).unwrap().unwrap();
        assert_eq!(
            root.read(IdentityRecord::Credential).unwrap().unwrap(),
            b"credential"
        );
        writer.interruption.store(9, Ordering::SeqCst);
        assert!(root.confirm_pair(&writer).is_err());
        assert_eq!(
            root.read(IdentityRecord::Marker).unwrap().unwrap(),
            b"pending"
        );
        root.confirm_pair(&writer).unwrap();
    }
}
