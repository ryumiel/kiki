//! Windows identity evidence and writer custody. Handles pin every observed component;
//! this module never creates a directory, lock, record, or endpoint.
use super::{
    protection, ExclusiveConfigurationRoot, IdentityRecord, StorageError, IDENTITY_ENDPOINT,
    IDENTITY_RECORD_LIMIT,
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    mem::{size_of, MaybeUninit},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Component, Path, PathBuf, Prefix},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, GETFINALPATHNAMEBYHANDLE_FLAGS,
    },
};

const DIRECTORY: u32 = 0x10;
const REPARSE: u32 = 0x400;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;

fn unsafe_path() -> StorageError {
    StorageError::UnsafePath
}
fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}
fn information(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, StorageError> {
    let mut info = MaybeUninit::uninit();
    // SAFETY: the live file owns a valid handle and the output has the native size.
    unsafe { GetFileInformationByHandle(handle(file), info.as_mut_ptr()) }
        .map_err(|_| unsafe_path())?;
    // SAFETY: successful native call initialized the output.
    Ok(unsafe { info.assume_init() })
}
fn open(path: &Path, directory: bool) -> Result<Option<File>, StorageError> {
    let share = if directory {
        SHARE_READ | SHARE_WRITE
    } else {
        SHARE_READ
    };
    open_with_share(path, directory, share)
}

fn open_shared_file(path: &Path) -> Result<Option<File>, StorageError> {
    open_with_share(path, false, SHARE_READ | SHARE_WRITE)
}

fn open_with_share(path: &Path, directory: bool, share: u32) -> Result<Option<File>, StorageError> {
    let mut opts = OpenOptions::new();
    opts.read(true).share_mode(share).custom_flags(
        FILE_FLAG_OPEN_REPARSE_POINT.0
            | if directory {
                FILE_FLAG_BACKUP_SEMANTICS.0
            } else {
                0
            },
    );
    let file = match opts.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StorageError::Io(e)),
    };
    let info = information(&file)?;
    if info.dwFileAttributes & REPARSE != 0
        || (info.dwFileAttributes & DIRECTORY != 0) != directory
        || (!directory && info.nNumberOfLinks != 1)
    {
        return Err(unsafe_path());
    }
    Ok(Some(file))
}
fn final_path(file: &File) -> Result<PathBuf, StorageError> {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the handle and output slice are valid for this call.
    let n = unsafe {
        GetFinalPathNameByHandleW(handle(file), &mut buffer, GETFINALPATHNAMEBYHANDLE_FLAGS(0))
    } as usize;
    if n == 0 || n >= buffer.len() {
        return Err(unsafe_path());
    }
    buffer.truncate(n);
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)))
}
fn fingerprint(file: &File) -> Result<(u64, [u8; 16]), StorageError> {
    let mut info = MaybeUninit::<FILE_ID_INFO>::uninit();
    // SAFETY: output points to a correctly sized FILE_ID_INFO.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .map_err(|_| unsafe_path())?;
    // SAFETY: successful native call initialized the output.
    let info = unsafe { info.assume_init() };
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn safe_component(name: &std::ffi::OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let units: Vec<_> = name.encode_wide().collect();
    !units.iter().any(|unit| matches!(*unit, 0 | 47 | 58))
        && units.last().is_some_and(|unit| !matches!(*unit, 32 | 46))
}

fn absolute_root(root: &Path) -> Result<PathBuf, StorageError> {
    if root.is_absolute() {
        return Ok(root.to_path_buf());
    }
    if !root
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(unsafe_path());
    }
    Ok(std::env::current_dir()
        .map_err(StorageError::Io)?
        .join(root))
}

#[derive(Debug)]
pub(super) struct WindowsIdentityRoot {
    path: PathBuf,
    canonical: PathBuf,
    fingerprint: (u64, [u8; 16]),
    // Denying delete sharing pins each namespace component until this value drops.
    ancestors: Vec<File>,
    config: Option<File>,
}
impl WindowsIdentityRoot {
    pub(super) fn open(root: &Path) -> Result<Option<Self>, StorageError> {
        Self::open_inner(root, false)
    }

    pub(super) fn ensure_present(root: &Path) -> Result<Self, StorageError> {
        Self::open_inner(root, true)?.ok_or_else(unsafe_path)
    }

    fn open_inner(root: &Path, create: bool) -> Result<Option<Self>, StorageError> {
        let root = absolute_root(root)?;
        let root = root.as_path();
        let mut components = root.components();
        if !matches!(components.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            || !matches!(components.next(), Some(Component::RootDir))
            || !components.all(|c| matches!(c, Component::Normal(name) if safe_component(name)))
        {
            return Err(unsafe_path());
        }
        let mut path = PathBuf::new();
        let mut handles = Vec::new();
        for component in root.components() {
            path.push(component.as_os_str());
            if matches!(component, Component::Prefix(_)) {
                continue;
            }
            let file = match open(&path, true)? {
                Some(file) => file,
                None if !create => return Ok(None),
                None if !matches!(component, Component::Normal(_)) => return Err(unsafe_path()),
                None => {
                    std::fs::create_dir(&path).map_err(StorageError::Io)?;
                    open(&path, true)?.ok_or_else(unsafe_path)?
                }
            };
            // Protect each pinned ancestor before traversing the next component.
            let resolved = final_path(&file)?;
            if !matches!(resolved.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
            {
                return Err(unsafe_path());
            }
            protection::validate_identity_component(&path, path == root)?;
            handles.push(file);
        }
        let file = handles.last().ok_or_else(unsafe_path)?;
        let canonical = final_path(file)?;
        if !matches!(canonical.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(unsafe_path());
        }
        if root.canonicalize().map_err(StorageError::Io)? != canonical {
            return Err(unsafe_path());
        }
        let fingerprint = fingerprint(file)?;
        let config_path = root.join("config");
        let config = open(&config_path, true)?;
        if config.is_some() {
            protection::validate_identity_component(&config_path, true)?;
        }
        Ok(Some(Self {
            path: root.to_path_buf(),
            canonical,
            fingerprint,
            ancestors: handles,
            config,
        }))
    }
    fn verify(&self) -> Result<(), StorageError> {
        let root = self.ancestors.last().ok_or_else(unsafe_path)?;
        if final_path(root)? != self.canonical || fingerprint(root)? != self.fingerprint {
            return Err(unsafe_path());
        }
        protection::validate_inspection_ancestry(&self.path)?;
        protection::validate_identity_owner(&self.path)
    }

    pub(super) fn acquire_writer(&self) -> Result<ExclusiveConfigurationRoot, StorageError> {
        self.verify()?;
        let path = self.path.join(".configuration.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(SHARE_READ | SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
            .map_err(StorageError::Io)?;
        self.verify_lock(&lock)?;
        let writer = ExclusiveConfigurationRoot::from_lock(self.canonical.clone(), lock)?;
        self.verify_custody(&writer)?;
        Ok(writer)
    }

    fn verify_lock(&self, held: &File) -> Result<(), StorageError> {
        let path = self.path.join(".configuration.lock");
        let info = information(held)?;
        if info.dwFileAttributes & (REPARSE | DIRECTORY) != 0 || info.nNumberOfLinks != 1 {
            return Err(unsafe_path());
        }
        let current = open_shared_file(&path)?.ok_or_else(unsafe_path)?;
        if fingerprint(&current)? != fingerprint(held)? {
            return Err(unsafe_path());
        }
        protection::validate_identity_component(&path, true)
    }

    pub(super) fn verify_custody(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<(), StorageError> {
        if writer.root() != self.canonical {
            return Err(unsafe_path());
        }
        self.verify()?;
        self.verify_lock(&writer._lock)?;
        self.verify()
    }

    pub(super) fn canonical_path(&self) -> &Path {
        &self.canonical
    }

    fn verify_config(&self) -> Result<bool, StorageError> {
        let path = self.path.join("config");
        if self.config.is_some() {
            // Holding this handle without delete sharing keeps the binding live.
            protection::validate_identity_component(&path, true)?;
            return Ok(true);
        }
        if open(&path, true)?.is_some() {
            return Err(unsafe_path());
        }
        Ok(false)
    }

    pub(super) fn fingerprint(&self) -> Result<(u64, [u8; 16]), StorageError> {
        self.verify()?;
        self.verify_config()?;
        Ok(self.fingerprint)
    }

    pub(super) fn endpoint_absent(&self) -> Result<bool, StorageError> {
        self.verify()?;
        let mut path = self.path.clone();
        let mut directories = Vec::new();
        let mut components = Path::new(IDENTITY_ENDPOINT).components();
        let leaf = components.next_back().ok_or_else(unsafe_path)?;
        for component in components {
            path.push(component.as_os_str());
            let Some(directory) = open(&path, true)? else {
                self.verify()?;
                return Ok(true);
            };
            protection::validate_identity_component(&path, true)?;
            directories.push(directory);
        }
        path.push(leaf.as_os_str());
        let absent = open(&path, false)?.is_none();
        self.verify()?;
        drop(directories);
        Ok(absent)
    }

    pub(super) fn read(&self, record: IdentityRecord) -> Result<Option<Vec<u8>>, StorageError> {
        self.verify()?;
        if !self.verify_config()? {
            self.verify()?;
            return Ok(None);
        }
        let record_path = self.path.join("config").join(record.name());
        let Some(mut file) = open(&record_path, false)? else {
            self.verify()?;
            return Ok(None);
        };
        protection::validate_identity_component(&record_path, true)?;
        let mut bytes = Vec::new();
        (&mut file)
            .take((IDENTITY_RECORD_LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(StorageError::Io)?;
        self.verify()?;
        Ok(Some(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_drive_relative_and_parent_traversal() {
        for path in [r"C:relative", r"C:\root\..\outside", r"\\server\share\root"] {
            assert!(WindowsIdentityRoot::open(Path::new(path)).is_err());
        }
    }
}
