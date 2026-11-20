//! Windows identity evidence, guarded publication, and writer custody.
//! Handles pin every observed namespace component.
use super::{
    protection, ExclusiveConfigurationRoot, IdentityRecord, StorageError, IDENTITY_ENDPOINT,
    IDENTITY_RECORD_LIMIT,
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    mem::{size_of, MaybeUninit},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FileDispositionInfo, FileIdInfo, FileRenameInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx, GetFinalPathNameByHandleW, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAG_WRITE_THROUGH, FILE_ID_INFO, FILE_RENAME_INFO,
        GETFINALPATHNAMEBYHANDLE_FLAGS,
    },
};

const DIRECTORY: u32 = 0x10;
const REPARSE: u32 = 0x400;
const SHARE_READ: u32 = 1;
const SHARE_WRITE: u32 = 2;
const SHARE_DELETE: u32 = 4;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const CREATE_NEW: u32 = 1;
const OPEN_ALWAYS: u32 = 4;
const STAGE: &str = ".integration-identity.stage";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateDirectoryW(path: *const u16, attributes: *mut std::ffi::c_void) -> i32;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        attributes: *mut std::ffi::c_void,
        disposition: u32,
        flags: u32,
        template: *mut std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
}

fn native_name(path: &Path) -> Vec<u16> {
    let mut name = Vec::new();
    if matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    {
        name.extend(r"\\?\".encode_utf16());
        name.extend(path.as_os_str().encode_wide().map(|unit| {
            if unit == b'/' as u16 {
                b'\\' as u16
            } else {
                unit
            }
        }));
    } else {
        name.extend(path.as_os_str().encode_wide());
    }
    name.push(0);
    name
}

fn create_owned_dir(path: &Path) -> Result<(), StorageError> {
    let name = native_name(path);
    protection::with_user_owner(|attributes| {
        // SAFETY: the path and security attributes remain valid through creation.
        if unsafe { CreateDirectoryW(name.as_ptr(), attributes) } == 0 {
            Err(StorageError::Io(io::Error::last_os_error()))
        } else {
            Ok(())
        }
    })?
}

fn open_owned(
    path: &Path,
    access: u32,
    share: u32,
    disposition: u32,
    flags: u32,
) -> Result<File, StorageError> {
    let name = native_name(path);
    protection::with_user_owner(|attributes| {
        // SAFETY: the path and security attributes remain valid through creation.
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                access,
                share,
                attributes,
                disposition,
                flags | 0x80, // FILE_ATTRIBUTE_NORMAL, as used by OpenOptions.
                std::ptr::null_mut(),
            )
        };
        if raw as isize == -1 {
            Err(StorageError::Io(io::Error::last_os_error()))
        } else {
            // SAFETY: CreateFileW returned a unique owned handle.
            Ok(unsafe { File::from_raw_handle(raw) })
        }
    })?
}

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

fn writable_directory(path: &Path, pinned: &File) -> Result<File, StorageError> {
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ | GENERIC_WRITE)
        .share_mode(SHARE_READ | SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(path)
        .map_err(StorageError::Io)?;
    let info = information(&file)?;
    if info.dwFileAttributes & (REPARSE | DIRECTORY) != DIRECTORY
        || fingerprint(&file)? != fingerprint(pinned)?
        || final_path(&file)? != final_path(pinned)?
    {
        return Err(unsafe_path());
    }
    Ok(file)
}

fn validate_file(file: &File, path: &Path) -> Result<(), StorageError> {
    let info = information(file)?;
    if info.dwFileAttributes & (REPARSE | DIRECTORY) != 0 || info.nNumberOfLinks != 1 {
        return Err(unsafe_path());
    }
    let current = open_with_share(path, false, SHARE_READ | SHARE_WRITE | SHARE_DELETE)?
        .ok_or_else(unsafe_path)?;
    if fingerprint(file)? != fingerprint(&current)? || final_path(file)? != final_path(&current)? {
        return Err(unsafe_path());
    }
    protection::validate_identity_component(path, true)
}

fn stage_open(path: &Path, create: bool) -> Result<Option<File>, StorageError> {
    if create {
        return open_owned(
            path,
            GENERIC_READ | GENERIC_WRITE | DELETE.0,
            SHARE_READ | SHARE_WRITE | SHARE_DELETE,
            CREATE_NEW,
            FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_WRITE_THROUGH.0,
        )
        .map(Some);
    }
    match OpenOptions::new()
        .read(true)
        .write(true)
        .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE.0)
        .share_mode(SHARE_READ | SHARE_WRITE | SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_WRITE_THROUGH.0)
        .open(path)
    {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StorageError::Io(e)),
    }
}

fn migration_stage_open(path: &Path) -> Result<File, StorageError> {
    open_owned(
        path,
        GENERIC_READ | GENERIC_WRITE | DELETE.0,
        SHARE_READ,
        CREATE_NEW,
        FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_WRITE_THROUGH.0,
    )
}

fn remove_stage(file: File, path: &Path) -> Result<(), StorageError> {
    validate_file(&file, path)?;
    let disposition = FILE_DISPOSITION_INFO {
        DeleteFile: true.into(),
    };
    // SAFETY: the held file and correctly sized native input remain live.
    unsafe {
        SetFileInformationByHandle(
            handle(&file),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|e| StorageError::Io(e.into()))?;
    drop(file);
    if open(path, false)?.is_some() {
        return Err(unsafe_path());
    }
    Ok(())
}

struct RenameInfo {
    buffer: Vec<usize>,
    length: u32,
}

impl RenameInfo {
    fn prepare(destination: &Path, replace: bool) -> Result<Self, StorageError> {
        use std::os::windows::ffi::OsStrExt;
        let name: Vec<u16> = destination.as_os_str().encode_wide().collect();
        let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let name_bytes = name
            .len()
            .checked_mul(size_of::<u16>())
            .ok_or_else(unsafe_path)?;
        let length = offset
            .checked_add(name_bytes)
            .and_then(|n| n.checked_add(size_of::<u16>()))
            .ok_or_else(unsafe_path)?;
        let native_length = u32::try_from(length).map_err(|_| unsafe_path())?;
        let name_length = u32::try_from(name_bytes).map_err(|_| unsafe_path())?;
        let mut buffer = vec![0usize; length.div_ceil(size_of::<usize>())];
        let raw = buffer.as_mut_ptr().cast::<u8>();
        let info = raw.cast::<FILE_RENAME_INFO>();
        // SAFETY: the allocation is aligned and sized for the header and UTF-16 tail.
        // Raw field writes avoid forming a reference to the one-element tail field.
        unsafe {
            std::ptr::addr_of_mut!((*info).Anonymous.ReplaceIfExists).write(replace.into());
            std::ptr::addr_of_mut!((*info).RootDirectory).write(HANDLE::default());
            std::ptr::addr_of_mut!((*info).FileNameLength).write(name_length);
            std::ptr::copy_nonoverlapping(name.as_ptr(), raw.add(offset).cast::<u16>(), name.len());
            raw.add(offset + name_bytes).cast::<u16>().write(0);
        }
        Ok(Self {
            buffer,
            length: native_length,
        })
    }

    fn install(&self, file: &File) -> Result<(), StorageError> {
        // SAFETY: the aligned buffer contains the initialized native header and tail.
        unsafe {
            SetFileInformationByHandle(
                handle(file),
                FileRenameInfo,
                self.buffer.as_ptr().cast(),
                self.length,
            )
        }
        .map_err(|e| StorageError::Io(e.into()))
    }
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
    config: Mutex<Option<Arc<File>>>,
    created_parents: Vec<usize>,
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
        let mut created_parents = Vec::new();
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
                    create_owned_dir(&path)?;
                    protection::validate_identity_component(&path, true)?;
                    created_parents.push(handles.len().checked_sub(1).ok_or_else(unsafe_path)?);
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
            config: Mutex::new(config.map(Arc::new)),
            created_parents,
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
        // OPEN_ALWAYS ignores the supplied descriptor when the lock already exists.
        let lock = open_owned(
            &path,
            GENERIC_READ | GENERIC_WRITE,
            SHARE_READ | SHARE_WRITE,
            OPEN_ALWAYS,
            FILE_FLAG_OPEN_REPARSE_POINT.0,
        )?;
        self.verify_lock(&lock)?;
        let writer = ExclusiveConfigurationRoot::from_lock(self.canonical.clone(), lock)?;
        self.verify_custody(&writer)?;
        Ok(writer)
    }

    pub(super) fn probe_existing_writer(
        &self,
    ) -> Result<Option<ExclusiveConfigurationRoot>, StorageError> {
        self.verify()?;
        let path = self.path.join(".configuration.lock");
        let lock = open_owned(
            &path,
            GENERIC_READ | GENERIC_WRITE,
            SHARE_READ | SHARE_WRITE,
            3, // OPEN_EXISTING: discovery never initializes storage.
            FILE_FLAG_OPEN_REPARSE_POINT.0,
        )?;
        self.verify_lock(&lock)?;
        let writer = match ExclusiveConfigurationRoot::from_lock(self.canonical.clone(), lock) {
            Ok(writer) => writer,
            Err(StorageError::Busy) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.verify_custody(&writer)?;
        Ok(Some(writer))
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

    fn config(&self, create: bool) -> Result<Option<Arc<File>>, StorageError> {
        let path = self.path.join("config");
        let mut held = self.config.lock().map_err(|_| unsafe_path())?;
        if let Some(file) = held.as_ref() {
            let current = open(&path, true)?.ok_or_else(unsafe_path)?;
            if fingerprint(&current)? != fingerprint(file)?
                || final_path(&current)? != final_path(file)?
            {
                return Err(unsafe_path());
            }
            protection::validate_identity_component(&path, true)?;
            return Ok(Some(Arc::clone(file)));
        }
        if open(&path, true)?.is_some() {
            return Err(unsafe_path());
        }
        if !create {
            return Ok(None);
        }
        self.verify()?;
        create_owned_dir(&path)?;
        let file = open(&path, true)?.ok_or_else(unsafe_path)?;
        protection::validate_identity_component(&path, true)?;
        let file = Arc::new(file);
        *held = Some(Arc::clone(&file));
        self.verify()?;
        Ok(Some(file))
    }

    fn verify_config(&self) -> Result<bool, StorageError> {
        Ok(self.config(false)?.is_some())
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

    fn writable_directories<'a>(
        &'a self,
        writer: &ExclusiveConfigurationRoot,
        config: &'a File,
    ) -> Result<Vec<(File, &'a File)>, StorageError> {
        self.verify_custody(writer)?;
        self.config(false)?.ok_or_else(unsafe_path)?;
        let mut indices = self.created_parents.clone();
        if self.ancestors.len() > 1 {
            indices.push(self.ancestors.len() - 2);
        }
        indices.push(self.ancestors.len() - 1);
        indices.sort_unstable();
        indices.dedup();
        let mut held = Vec::new();
        for index in indices {
            let pinned = &self.ancestors[index];
            held.push((writable_directory(&final_path(pinned)?, pinned)?, pinned));
        }
        held.push((
            writable_directory(&self.path.join("config"), config)?,
            config,
        ));
        Ok(held)
    }

    fn sync_directories(
        &self,
        writer: &ExclusiveConfigurationRoot,
        held: &[(File, &File)],
    ) -> Result<(), StorageError> {
        self.verify_custody(writer)?;
        self.config(false)?.ok_or_else(unsafe_path)?;
        for (writable, pinned) in held {
            if fingerprint(writable)? != fingerprint(pinned)?
                || final_path(writable)? != final_path(pinned)?
            {
                return Err(unsafe_path());
            }
            writable.sync_all().map_err(StorageError::Io)?;
        }
        self.config(false)?.ok_or_else(unsafe_path)?;
        self.verify_custody(writer)
    }

    fn writable_record(&self, record: IdentityRecord) -> Result<File, StorageError> {
        let path = self.path.join("config").join(record.name());
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(SHARE_READ | SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&path)
            .map_err(StorageError::Io)?;
        validate_file(&file, &path)?;
        if file.metadata().map_err(StorageError::Io)?.len() > IDENTITY_RECORD_LIMIT as u64 {
            return Err(unsafe_path());
        }
        Ok(file)
    }

    pub(super) fn confirm_pair(
        &self,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<(), StorageError> {
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let config = self.config(false)?.ok_or_else(unsafe_path)?;
        let directories = self.writable_directories(writer, &config)?;
        let marker = self.writable_record(IdentityRecord::Marker)?;
        let credential = self.writable_record(IdentityRecord::Credential)?;
        #[cfg(test)]
        if writer.interrupt(11) {
            return Err(StorageError::Io(io::Error::other("injected marker flush")));
        }
        marker.sync_all().map_err(StorageError::Io)?;
        #[cfg(test)]
        if writer.interrupt(12) {
            return Err(StorageError::Io(io::Error::other(
                "injected credential flush",
            )));
        }
        credential.sync_all().map_err(StorageError::Io)?;
        self.sync_directories(writer, &directories)?;
        validate_file(
            &marker,
            &self.path.join("config").join(IdentityRecord::Marker.name()),
        )?;
        validate_file(
            &credential,
            &self
                .path
                .join("config")
                .join(IdentityRecord::Credential.name()),
        )?;
        self.verify_custody(writer)
    }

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
        before_install: impl FnOnce(),
    ) -> Result<(), StorageError> {
        if bytes.len() > IDENTITY_RECORD_LIMIT {
            return Err(unsafe_path());
        }
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let config = self.config(true)?.ok_or_else(unsafe_path)?;
        let directories = self.writable_directories(writer, &config)?;
        self.sync_directories(writer, &directories)?;
        let dir = self.path.join("config");
        let stage_path = dir.join(STAGE);
        let destination = dir.join(record.name());
        if let Some(stale) = stage_open(&stage_path, false)? {
            remove_stage(stale, &stage_path)?;
            self.sync_directories(writer, &directories)?;
        }
        let old = open(&destination, false)?;
        if let Some(file) = &old {
            validate_file(file, &destination)?;
        }
        let mut stage = stage_open(&stage_path, true)?.ok_or_else(unsafe_path)?;
        let result = (|| {
            validate_file(&stage, &stage_path)?;
            stage.write_all(bytes).map_err(StorageError::Io)?;
            stage.sync_all().map_err(StorageError::Io)?;
            before_install();
            self.sync_directories(writer, &directories)?;
            validate_file(&stage, &stage_path)?;
            if let Some(file) = &old {
                validate_file(file, &destination)?;
            }
            #[cfg(test)]
            if writer.interrupt(7) {
                return Err(StorageError::Io(io::Error::other(
                    "injected before install",
                )));
            }
            let canonical_destination = final_path(&config)?.join(record.name());
            RenameInfo::prepare(&canonical_destination, old.is_some())
        })();
        let rename = match result {
            Ok(rename) => rename,
            Err(error) => {
                let _ = remove_stage(stage, &stage_path);
                return Err(error);
            }
        };
        drop(old);
        if let Err(error) = rename.install(&stage) {
            let _ = remove_stage(stage, &stage_path);
            return Err(error);
        }
        #[cfg(test)]
        if writer.interrupt(8) {
            return Err(StorageError::Io(io::Error::other("injected after install")));
        }
        validate_file(&stage, &destination)?;
        let mut reopened =
            open_with_share(&destination, false, SHARE_READ | SHARE_WRITE | SHARE_DELETE)?
                .ok_or_else(unsafe_path)?;
        if fingerprint(&reopened)? != fingerprint(&stage)? {
            return Err(unsafe_path());
        }
        let mut installed = Vec::new();
        (&mut reopened)
            .take((IDENTITY_RECORD_LIMIT + 1) as u64)
            .read_to_end(&mut installed)
            .map_err(StorageError::Io)?;
        if installed != bytes {
            return Err(unsafe_path());
        }
        stage.sync_all().map_err(StorageError::Io)?;
        self.sync_directories(writer, &directories)?;
        validate_file(&stage, &destination)?;
        self.verify_custody(writer)
    }

    fn migration_parent_pins(&self, relative: &Path) -> Result<Option<Vec<File>>, StorageError> {
        let mut path = self.path.clone();
        let mut pins = Vec::new();
        for component in relative.parent().ok_or_else(unsafe_path)?.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(unsafe_path());
            }
            path.push(component.as_os_str());
            let Some(pin) = open(&path, true)? else {
                return Ok(None);
            };
            protection::validate_identity_component(&path, true)?;
            pins.push(pin);
        }
        Ok(Some(pins))
    }

    pub(super) fn replace_guarded(
        &self,
        writer: &ExclusiveConfigurationRoot,
        relative: &Path,
        bytes: &[u8],
    ) -> Result<bool, StorageError> {
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let mut parent = self.path.clone();
        let mut pins = Vec::new();
        let mut config_pin = None;
        for component in relative.parent().ok_or_else(unsafe_path)?.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(unsafe_path());
            }
            parent.push(component.as_os_str());
            if parent == self.path.join("config") {
                config_pin = self.config(true)?;
                continue;
            }
            let pin = match open(&parent, true)? {
                Some(pin) => pin,
                None => {
                    create_owned_dir(&parent)?;
                    open(&parent, true)?.ok_or_else(unsafe_path)?
                }
            };
            protection::validate_identity_component(&parent, true)?;
            pins.push(pin);
        }
        let path = self.path.join(relative);
        if let Some(existing) = open(&path, false)? {
            validate_file(&existing, &path)?;
        }
        self.verify_custody(writer)?;
        let temporary = parent.join(format!(".configuration-{}.tmp", uuid::Uuid::new_v4()));
        let file = migration_stage_open(&temporary)?;
        let result =
            writer.commit_temporary(file, &temporary, &path, bytes, |stage, stage_path| {
                validate_file(stage, stage_path)?;
                self.verify_custody(writer)?;
                if let Some(existing) = open(&path, false)? {
                    validate_file(&existing, &path)?;
                }
                Ok(())
            });
        drop(config_pin);
        result
    }

    pub(super) fn observe_migration_recovery(
        &self,
        writer: &ExclusiveConfigurationRoot,
        relative: &Path,
    ) -> Result<bool, StorageError> {
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let Some(_pins) = self.migration_parent_pins(relative)? else {
            return Ok(false);
        };
        let result = match std::fs::symlink_metadata(self.path.join(relative)) {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(StorageError::Io(e)),
        };
        self.verify_custody(writer)?;
        Ok(result)
    }

    pub(super) fn read_migration_resource(
        &self,
        writer: &ExclusiveConfigurationRoot,
        relative: &Path,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let Some(_pins) = self.migration_parent_pins(relative)? else {
            return Ok(None);
        };
        let path = self.path.join(relative);
        let Some(mut file) = open(&path, false)? else {
            return Ok(None);
        };
        validate_file(&file, &path)?;
        let bytes = Self::migration_bytes(&mut file)?;
        validate_file(&file, &path)?;
        self.verify_custody(writer)?;
        Ok(Some(bytes))
    }

    // The caller selected a fixed migration resource. Pin every parent without
    // delete sharing and retain matching writable handles until confirmation.
    fn migration_directories(&self, relative: &Path) -> Result<Vec<(File, File)>, StorageError> {
        let mut paths = vec![self.path.clone()];
        let parent = relative.parent().ok_or_else(unsafe_path)?;
        let mut path = self.path.clone();
        for component in parent.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(unsafe_path());
            }
            path.push(component.as_os_str());
            paths.push(path.clone());
        }
        let mut directories = Vec::new();
        for path in paths {
            let pinned = open(&path, true)?.ok_or_else(unsafe_path)?;
            protection::validate_identity_component(&path, true)?;
            let writable = writable_directory(&path, &pinned)?;
            directories.push((pinned, writable));
        }
        Ok(directories)
    }

    fn confirm_migration_directories(
        &self,
        writer: &ExclusiveConfigurationRoot,
        directories: &[(File, File)],
    ) -> Result<(), StorageError> {
        self.verify_custody(writer)?;
        for (pinned, writable) in directories {
            if fingerprint(pinned)? != fingerprint(writable)?
                || final_path(pinned)? != final_path(writable)?
            {
                return Err(unsafe_path());
            }
            let path = final_path(pinned)?;
            protection::validate_identity_component(&path, true)?;
            writable.sync_all().map_err(StorageError::Io)?;
            protection::validate_identity_component(&path, true)?;
            if fingerprint(pinned)? != fingerprint(writable)?
                || final_path(pinned)? != final_path(writable)?
            {
                return Err(unsafe_path());
            }
        }
        self.verify_custody(writer)
    }

    fn migration_file(path: &Path) -> Result<Option<File>, StorageError> {
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(StorageError::Io(e)),
        };
        validate_file(&file, path)?;
        Ok(Some(file))
    }

    fn migration_bytes(file: &mut File) -> Result<Vec<u8>, StorageError> {
        file.seek(SeekFrom::Start(0)).map_err(StorageError::Io)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(StorageError::Io)?;
        Ok(bytes)
    }

    fn migration_authority(recovery: &Path) -> Result<PathBuf, StorageError> {
        let name = recovery.file_name().ok_or_else(unsafe_path)?;
        let authority = if name == "settings.legacy-recovery.json" {
            "settings.json"
        } else if name == "ptt-bindings.legacy-recovery.json" {
            "ptt-bindings.json"
        } else {
            return Err(unsafe_path());
        };
        Ok(recovery.with_file_name(authority))
    }

    pub(super) fn retain_migration(
        &self,
        writer: &ExclusiveConfigurationRoot,
        recovery: &Path,
        bytes: &[u8],
    ) -> Result<(), StorageError> {
        self.retain_migration_inner(writer, recovery, bytes, || {})
    }

    fn retain_migration_inner(
        &self,
        writer: &ExclusiveConfigurationRoot,
        recovery: &Path,
        bytes: &[u8],
        before_install: impl FnOnce(),
    ) -> Result<(), StorageError> {
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let directories = self.migration_directories(recovery)?;
        let authority_path = self.path.join(Self::migration_authority(recovery)?);
        let recovery_path = self.path.join(recovery);
        let mut authority = Self::migration_file(&authority_path)?.ok_or_else(unsafe_path)?;
        let original = Self::migration_bytes(&mut authority)?;
        if let Some(mut retained) = Self::migration_file(&recovery_path)? {
            if Self::migration_bytes(&mut retained)? != bytes {
                return Err(unsafe_path());
            }
            #[cfg(test)]
            if writer.interrupt(5) {
                return Err(StorageError::Io(io::Error::other(
                    "injected recovery confirmation",
                )));
            }
            retained.sync_all().map_err(StorageError::Io)?;
            authority.sync_all().map_err(StorageError::Io)?;
            self.confirm_migration_directories(writer, &directories)?;
            validate_file(&retained, &recovery_path)?;
            validate_file(&authority, &authority_path)?;
            if Self::migration_bytes(&mut authority)? != original
                || Self::migration_bytes(&mut retained)? != bytes
            {
                return Err(unsafe_path());
            }
            return Ok(());
        }
        if original != bytes {
            return Err(unsafe_path());
        }
        let parent = recovery_path.parent().ok_or_else(unsafe_path)?;
        let stage_path = parent.join(format!(
            ".configuration-recovery-{}.tmp",
            uuid::Uuid::new_v4()
        ));
        let mut stage = migration_stage_open(&stage_path)?;
        let prepared = (|| {
            validate_file(&stage, &stage_path)?;
            stage.write_all(bytes).map_err(StorageError::Io)?;
            stage.sync_all().map_err(StorageError::Io)?;
            validate_file(&authority, &authority_path)?;
            if Self::migration_bytes(&mut authority)? != bytes {
                return Err(unsafe_path());
            }
            self.confirm_migration_directories(writer, &directories)?;
            #[cfg(test)]
            if writer.interrupt(1) {
                return Err(StorageError::Io(io::Error::other(
                    "injected before recovery install",
                )));
            }
            RenameInfo::prepare(
                &final_path(&directories.last().ok_or_else(unsafe_path)?.0)?
                    .join(recovery.file_name().ok_or_else(unsafe_path)?),
                false,
            )
        })();
        let rename = match prepared {
            Ok(rename) => rename,
            Err(e) => {
                let _ = remove_stage(stage, &stage_path);
                return Err(e);
            }
        };
        before_install();
        if let Err(error) = validate_file(&stage, &stage_path) {
            let _ = remove_stage(stage, &stage_path);
            return Err(error);
        }
        if let Err(e) = rename.install(&stage) {
            let _ = remove_stage(stage, &stage_path);
            // An appearing recovery is evidence to inspect, never overwrite.
            if let Some(mut retained) = Self::migration_file(&recovery_path)? {
                if Self::migration_bytes(&mut retained)? != bytes {
                    return Err(unsafe_path());
                }
                retained.sync_all().map_err(StorageError::Io)?;
                authority.sync_all().map_err(StorageError::Io)?;
                self.confirm_migration_directories(writer, &directories)?;
                validate_file(&retained, &recovery_path)?;
                validate_file(&authority, &authority_path)?;
                if Self::migration_bytes(&mut authority)? != bytes
                    || Self::migration_bytes(&mut retained)? != bytes
                {
                    return Err(unsafe_path());
                }
                return Ok(());
            }
            return Err(e);
        }
        #[cfg(test)]
        if writer.interrupt(2) {
            return Err(StorageError::Io(io::Error::other(
                "injected after recovery install",
            )));
        }
        validate_file(&stage, &recovery_path)?;
        stage.sync_all().map_err(StorageError::Io)?;
        authority.sync_all().map_err(StorageError::Io)?;
        self.confirm_migration_directories(writer, &directories)?;
        validate_file(&stage, &recovery_path)?;
        validate_file(&authority, &authority_path)?;
        let mut installed = open_with_share(
            &recovery_path,
            false,
            SHARE_READ | SHARE_WRITE | SHARE_DELETE,
        )?
        .ok_or_else(unsafe_path)?;
        validate_file(&installed, &recovery_path)?;
        if fingerprint(&installed)? != fingerprint(&stage)?
            || Self::migration_bytes(&mut installed)? != bytes
            || Self::migration_bytes(&mut authority)? != bytes
        {
            return Err(unsafe_path());
        }
        Ok(())
    }

    pub(super) fn replace_migration(
        &self,
        writer: &ExclusiveConfigurationRoot,
        authority: &Path,
        recovery: &Path,
        bytes: &[u8],
    ) -> Result<bool, StorageError> {
        let _operation = writer
            .identity_operation
            .lock()
            .map_err(|_| unsafe_path())?;
        self.verify_custody(writer)?;
        let directories = self.migration_directories(authority)?;
        let authority_path = self.path.join(authority);
        let recovery_path = self.path.join(recovery);
        let mut old = Self::migration_file(&authority_path)?.ok_or_else(unsafe_path)?;
        let mut retained = Self::migration_file(&recovery_path)?.ok_or_else(unsafe_path)?;
        let retained_bytes = Self::migration_bytes(&mut retained)?;
        if Self::migration_bytes(&mut old)? != retained_bytes {
            return Err(unsafe_path());
        }
        retained.sync_all().map_err(StorageError::Io)?;
        old.sync_all().map_err(StorageError::Io)?;
        self.confirm_migration_directories(writer, &directories)?;
        let parent = authority_path.parent().ok_or_else(unsafe_path)?;
        let stage_path = parent.join(format!(".configuration-{}.tmp", uuid::Uuid::new_v4()));
        let mut stage = migration_stage_open(&stage_path)?;
        let prepared = (|| {
            validate_file(&stage, &stage_path)?;
            stage.write_all(bytes).map_err(StorageError::Io)?;
            stage.sync_all().map_err(StorageError::Io)?;
            validate_file(&old, &authority_path)?;
            validate_file(&retained, &recovery_path)?;
            if Self::migration_bytes(&mut old)? != retained_bytes
                || Self::migration_bytes(&mut retained)? != retained_bytes
            {
                return Err(unsafe_path());
            }
            self.confirm_migration_directories(writer, &directories)?;
            #[cfg(test)]
            if writer.interrupt(3) {
                return Err(StorageError::Io(io::Error::other(
                    "injected before authority install",
                )));
            }
            RenameInfo::prepare(
                &final_path(&directories.last().ok_or_else(unsafe_path)?.0)?
                    .join(authority.file_name().ok_or_else(unsafe_path)?),
                true,
            )
        })();
        let rename = match prepared {
            Ok(rename) => rename,
            Err(e) => {
                let _ = remove_stage(stage, &stage_path);
                return Err(e);
            }
        };
        if let Err(error) = validate_file(&stage, &stage_path) {
            let _ = remove_stage(stage, &stage_path);
            return Err(error);
        }
        drop(old);
        if let Err(e) = rename.install(&stage) {
            let _ = remove_stage(stage, &stage_path);
            return Err(e);
        }
        #[cfg(test)]
        if writer.interrupt(4) {
            return Ok(false);
        }
        let confirmed = (|| {
            validate_file(&stage, &authority_path)?;
            if Self::migration_bytes(&mut stage)? != bytes {
                return Err(unsafe_path());
            }
            stage.sync_all().map_err(StorageError::Io)?;
            self.confirm_migration_directories(writer, &directories)?;
            validate_file(&stage, &authority_path)?;
            validate_file(&retained, &recovery_path)?;
            if Self::migration_bytes(&mut retained)? != retained_bytes {
                return Err(unsafe_path());
            }
            Ok(())
        })();
        Ok(confirmed.is_ok())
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
    #[test]
    fn read_only_writer_probe_never_creates_and_respects_custody() {
        let scratch = scratch();
        let path = scratch.path().join("probe");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        assert!(root.probe_existing_writer().unwrap().is_none());
        drop(writer);
        let probe = root.probe_existing_writer().unwrap().unwrap();
        assert!(root.probe_existing_writer().unwrap().is_none());
        drop(probe);
        std::fs::remove_file(path.join(".configuration.lock")).unwrap();
        assert!(root.probe_existing_writer().is_err());
        assert!(!path.join(".configuration.lock").exists());
    }
    use super::*;

    #[test]
    fn publishes_and_reopens_pair() {
        let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let path = temp.path().join("Kiki");
        assert!(super::super::IdentityRoot::inspect(&path)
            .unwrap()
            .is_none());
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"first")
            .unwrap();
        root.publish(&writer, IdentityRecord::Credential, b"secret")
            .unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"second")
            .unwrap();
        root.reconfirm_pair(&writer).unwrap();
        drop(writer);
        drop(root);
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.reconfirm_pair(&writer).unwrap();
        assert_eq!(
            std::fs::read(path.join("config").join(IdentityRecord::Marker.name())).unwrap(),
            b"second"
        );
    }

    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap()
    }

    #[test]
    fn refusals_and_interrupted_retry() {
        use std::sync::atomic::Ordering;
        let temp = scratch();
        let path = temp.path().join("Kiki");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        assert!(root.reconfirm_pair(&writer).is_err());
        assert!(root
            .publish(
                &writer,
                IdentityRecord::Marker,
                &vec![0; IDENTITY_RECORD_LIMIT + 1]
            )
            .is_err());
        assert!(!path.join("config").exists());
        root.publish(&writer, IdentityRecord::Marker, b"old")
            .unwrap();
        assert!(root.reconfirm_pair(&writer).is_err());
        root.publish(&writer, IdentityRecord::Credential, b"secret")
            .unwrap();
        for point in [11, 12] {
            writer.interruption.store(point, Ordering::SeqCst);
            assert!(root.reconfirm_pair(&writer).is_err());
        }
        root.reconfirm_pair(&writer).unwrap();
        let marker_path = path.join("config").join(IdentityRecord::Marker.name());
        let credential_path = path.join("config").join(IdentityRecord::Credential.name());
        let credential_id = fingerprint(&open(&credential_path, false).unwrap().unwrap()).unwrap();
        let old_marker_id = fingerprint(&open(&marker_path, false).unwrap().unwrap()).unwrap();
        writer.interruption.store(7, Ordering::SeqCst);
        assert!(root
            .publish(&writer, IdentityRecord::Marker, b"new")
            .is_err());
        assert_eq!(std::fs::read(&marker_path).unwrap(), b"old");
        drop(writer);
        drop(root);
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.reconfirm_pair(&writer).unwrap();
        assert_eq!(
            old_marker_id,
            fingerprint(&open(&marker_path, false).unwrap().unwrap()).unwrap()
        );
        assert_eq!(
            credential_id,
            fingerprint(&open(&credential_path, false).unwrap().unwrap()).unwrap()
        );
        assert_eq!(std::fs::read(&credential_path).unwrap(), b"secret");
        writer.interruption.store(8, Ordering::SeqCst);
        assert!(root
            .publish(&writer, IdentityRecord::Marker, b"new")
            .is_err());
        assert_eq!(std::fs::read(&marker_path).unwrap(), b"new");
        let marker_id = fingerprint(&open(&marker_path, false).unwrap().unwrap()).unwrap();
        drop(writer);
        drop(root);
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.reconfirm_pair(&writer).unwrap();
        assert_eq!(
            marker_id,
            fingerprint(&open(&marker_path, false).unwrap().unwrap()).unwrap()
        );
        assert_eq!(
            credential_id,
            fingerprint(&open(&credential_path, false).unwrap().unwrap()).unwrap()
        );
        assert_eq!(std::fs::read(&credential_path).unwrap(), b"secret");
        let other = scratch();
        let (_, other_writer) =
            super::super::IdentityRoot::acquire(&other.path().join("Kiki")).unwrap();
        assert!(root
            .publish(&other_writer, IdentityRecord::Marker, b"bad")
            .is_err());
    }

    fn write_owned(path: &Path, bytes: &[u8]) {
        let mut file = open_owned(
            path,
            GENERIC_WRITE,
            SHARE_READ | SHARE_WRITE | SHARE_DELETE,
            CREATE_NEW,
            0,
        )
        .unwrap();
        file.write_all(bytes).unwrap();
    }

    #[test]
    fn ordinary_guarded_saves_reopen_and_reject_hardlinks() {
        let temp = scratch();
        let path = temp.path().join("Kiki");
        create_owned_dir(&path).unwrap();
        create_owned_dir(&path.join("config")).unwrap();
        let settings = Path::new("config/settings.json");
        let aircraft = Path::new("aircraft/F-14/ptt-bindings.json");
        write_owned(&path.join(settings), b"old");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        writer.replace(settings, b"new").unwrap();
        writer.replace(aircraft, b"bindings").unwrap();
        for relative in [settings, aircraft] {
            protection::validate_identity_component(&path.join(relative), true).unwrap();
        }
        for parent in ["aircraft", "aircraft/F-14"] {
            protection::validate_identity_component(&path.join(parent), true).unwrap();
        }
        assert_eq!(writer.read(settings).unwrap().unwrap(), b"new");
        assert_eq!(writer.read(aircraft).unwrap().unwrap(), b"bindings");
        drop(writer);
        drop(root);
        let (_root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        assert_eq!(writer.read(settings).unwrap().unwrap(), b"new");
        assert_eq!(writer.read(aircraft).unwrap().unwrap(), b"bindings");
        let link = path.join("config/linked.json");
        std::fs::hard_link(path.join(settings), &link).unwrap();
        assert!(writer.replace(settings, b"unsafe").is_err());
        assert_eq!(std::fs::read(&link).unwrap(), b"new");
    }

    #[test]
    fn ordinary_settings_save_initializes_config_custody() {
        let temp = scratch();
        let path = temp.path().join("Kiki");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        writer
            .replace(Path::new("config/settings.json"), b"new")
            .unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"marker")
            .unwrap();
        assert_eq!(
            writer
                .read(Path::new("config/settings.json"))
                .unwrap()
                .unwrap(),
            b"new"
        );
    }

    #[test]
    fn migration_retains_and_replaces_guarded_settings() {
        use super::super::RecoveryResource;
        let temp = scratch();
        let path = temp.path().join("Kiki");
        create_owned_dir(&path).unwrap();
        create_owned_dir(&path.join("config")).unwrap();
        write_owned(&path.join("config/settings.json"), b"old");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        writer
            .retain_legacy(RecoveryResource::Settings, b"old")
            .unwrap();
        assert_eq!(
            std::fs::read(path.join("config/settings.legacy-recovery.json")).unwrap(),
            b"old"
        );
        assert!(writer
            .replace_with_durability(Path::new("config/settings.json"), b"new")
            .unwrap());
        assert_eq!(
            std::fs::read(path.join("config/settings.json")).unwrap(),
            b"new"
        );
        let authority = path.join("config/settings.json");
        let recovery = path.join("config/settings.legacy-recovery.json");
        let ids = (
            fingerprint(&open(&authority, false).unwrap().unwrap()).unwrap(),
            fingerprint(&open(&recovery, false).unwrap().unwrap()).unwrap(),
        );
        drop(writer);
        drop(root);
        let (_root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        writer
            .retain_legacy(RecoveryResource::Settings, b"old")
            .unwrap();
        assert_eq!(
            ids,
            (
                fingerprint(&open(&authority, false).unwrap().unwrap()).unwrap(),
                fingerprint(&open(&recovery, false).unwrap().unwrap()).unwrap()
            )
        );
    }

    #[test]
    fn migration_retains_guarded_aircraft() {
        use super::super::RecoveryResource;
        let temp = scratch();
        let path = temp.path().join("Kiki");
        create_owned_dir(&path).unwrap();
        create_owned_dir(&path.join("aircraft")).unwrap();
        create_owned_dir(&path.join("aircraft/F-14")).unwrap();
        write_owned(&path.join("aircraft/F-14/ptt-bindings.json"), b"old");
        let (_root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        writer
            .retain_legacy(RecoveryResource::Aircraft("F-14"), b"old")
            .unwrap();
        assert_eq!(
            std::fs::read(path.join("aircraft/F-14/ptt-bindings.legacy-recovery.json")).unwrap(),
            b"old"
        );
    }

    #[test]
    fn migration_failure_boundaries_preserve_evidence() {
        use super::super::RecoveryResource;
        use std::sync::atomic::Ordering;
        for point in [1, 2, 3, 4, 5] {
            let temp = scratch();
            let path = temp.path().join("Kiki");
            create_owned_dir(&path).unwrap();
            create_owned_dir(&path.join("config")).unwrap();
            let authority = path.join("config/settings.json");
            let recovery = path.join("config/settings.legacy-recovery.json");
            write_owned(&authority, b"old");
            let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
            if point >= 3 {
                writer
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .unwrap();
            }
            writer.interruption.store(point, Ordering::SeqCst);
            match point {
                1 | 2 | 5 => assert!(writer
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .is_err()),
                3 => assert!(writer
                    .replace_with_durability(Path::new("config/settings.json"), b"new")
                    .is_err()),
                4 => assert!(!writer
                    .replace_with_durability(Path::new("config/settings.json"), b"new")
                    .unwrap()),
                _ => unreachable!(),
            }
            assert_eq!(
                std::fs::read(&authority).unwrap(),
                if point == 4 { b"new" } else { b"old" }
            );
            if point == 1 {
                assert!(!recovery.exists());
            } else {
                assert_eq!(std::fs::read(&recovery).unwrap(), b"old");
            }
            if point == 4 {
                let before = (
                    fingerprint(&open(&authority, false).unwrap().unwrap()).unwrap(),
                    fingerprint(&open(&recovery, false).unwrap().unwrap()).unwrap(),
                    std::fs::read(&authority).unwrap(),
                    std::fs::read(&recovery).unwrap(),
                );
                writer.interruption.store(5, Ordering::SeqCst);
                assert!(writer
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .is_err());
                assert_eq!(std::fs::read(&authority).unwrap(), b"new");
                assert_eq!(std::fs::read(&recovery).unwrap(), b"old");
                drop(writer);
                drop(root);
                let (_fresh_root, fresh_writer) =
                    super::super::IdentityRoot::acquire(&path).unwrap();
                fresh_writer
                    .retain_legacy(RecoveryResource::Settings, b"old")
                    .unwrap();
                let after = (
                    fingerprint(&open(&authority, false).unwrap().unwrap()).unwrap(),
                    fingerprint(&open(&recovery, false).unwrap().unwrap()).unwrap(),
                    std::fs::read(&authority).unwrap(),
                    std::fs::read(&recovery).unwrap(),
                );
                assert_eq!(after, before);
                continue;
            }
            writer
                .retain_legacy(RecoveryResource::Settings, b"old")
                .unwrap();
        }
    }

    #[test]
    fn migration_rejects_unsafe_conflicting_and_orphan_recovery() {
        use super::super::RecoveryResource;
        let temp = scratch();
        let path = temp.path().join("Kiki");
        create_owned_dir(&path).unwrap();
        create_owned_dir(&path.join("config")).unwrap();
        let authority = path.join("config/settings.json");
        let recovery = path.join("config/settings.legacy-recovery.json");
        write_owned(&authority, b"old");
        write_owned(&recovery, b"rival");
        let (_root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        assert!(writer
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        assert_eq!(std::fs::read(&recovery).unwrap(), b"rival");
        std::fs::remove_file(&recovery).unwrap();
        std::fs::hard_link(&authority, &recovery).unwrap();
        assert!(writer
            .has_legacy_recovery(RecoveryResource::Settings)
            .unwrap());
        assert!(writer
            .read_legacy_recovery(RecoveryResource::Settings)
            .is_err());
        assert!(writer
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        std::fs::remove_file(&recovery).unwrap();
        write_owned(&recovery, b"old");
        std::fs::remove_file(&authority).unwrap();
        assert!(writer
            .retain_legacy(RecoveryResource::Settings, b"old")
            .is_err());
        assert_eq!(std::fs::read(&recovery).unwrap(), b"old");
    }

    #[test]
    fn migration_handles_deny_concurrent_writes() {
        let temp = scratch();
        let path = temp.path().join("Kiki");
        create_owned_dir(&path).unwrap();
        create_owned_dir(&path.join("config")).unwrap();
        let authority = path.join("config/settings.json");
        write_owned(&authority, b"old");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        let recovery = Path::new("config/settings.legacy-recovery.json");
        root.0
            .retain_migration_inner(&writer, recovery, b"old", || {
                assert!(std::fs::write(&authority, b"changed").is_err());
                let stage = std::fs::read_dir(path.join("config"))
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".configuration-recovery-")
                    })
                    .unwrap();
                assert!(std::fs::write(stage, b"changed").is_err());
            })
            .unwrap();
    }

    #[test]
    fn migration_no_replace_race_preserves_conflicting_evidence() {
        let temp = scratch();
        let path = temp.path().join("Kiki");
        create_owned_dir(&path).unwrap();
        create_owned_dir(&path.join("config")).unwrap();
        write_owned(&path.join("config/settings.json"), b"old");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        let relative = Path::new("config/settings.legacy-recovery.json");
        let recovery = path.join(relative);
        assert!(root
            .0
            .retain_migration_inner(&writer, relative, b"old", || std::fs::write(
                &recovery, b"rival"
            )
            .unwrap())
            .is_err());
        assert_eq!(std::fs::read(recovery).unwrap(), b"rival");
        assert_eq!(
            std::fs::read(path.join("config/settings.json")).unwrap(),
            b"old"
        );
    }

    #[test]
    fn unexpected_config_and_leaf_are_not_adopted() {
        let temp = scratch();
        let path = temp.path().join("Kiki");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        create_owned_dir(&path.join("config")).unwrap();
        assert!(root
            .publish(&writer, IdentityRecord::Marker, b"bad")
            .is_err());
        drop(writer);
        drop(root);
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        let leaf = path.join("config").join(IdentityRecord::Marker.name());
        assert!(root
            .0
            .publish_inner(&writer, IdentityRecord::Marker, b"bad", || std::fs::write(
                &leaf, b"other"
            )
            .unwrap())
            .is_err());
        assert_eq!(std::fs::read(leaf).unwrap(), b"other");
    }

    #[test]
    fn unsafe_leaf_is_refused() {
        let temp = scratch();
        let path = temp.path().join("Kiki");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"old")
            .unwrap();
        root.publish(&writer, IdentityRecord::Credential, b"secret")
            .unwrap();
        let leaf = path.join("config").join(IdentityRecord::Marker.name());
        std::fs::hard_link(&leaf, path.join("config").join("extra")).unwrap();
        assert!(root.reconfirm_pair(&writer).is_err());
        assert!(root
            .publish(&writer, IdentityRecord::Marker, b"new")
            .is_err());
        assert_eq!(std::fs::read(leaf).unwrap(), b"old");
    }

    #[test]
    fn interrupted_child_helper() {
        let Some(path) = std::env::var_os("KIKI_STORAGE_CHILD_ROOT") else {
            return;
        };
        let path = PathBuf::from(path);
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        let ready = path.join("ready");
        let _ = root
            .0
            .publish_inner(&writer, IdentityRecord::Marker, b"staged", || {
                std::fs::write(ready, b"ready").unwrap();
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            });
    }

    #[test]
    fn killed_writer_leaves_reclaimable_stage() {
        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let temp = scratch();
        let path = temp.path().join("Kiki");
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"old")
            .unwrap();
        root.publish(&writer, IdentityRecord::Credential, b"secret")
            .unwrap();
        drop(writer);
        drop(root);
        let mut child = ChildGuard(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "configuration_storage::identity_windows::tests::interrupted_child_helper",
                ])
                .env("KIKI_STORAGE_CHILD_ROOT", &path)
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !path.join("ready").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "child readiness timed out"
            );
            assert!(child.0.try_wait().unwrap().is_none(), "child exited early");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert_eq!(
            std::fs::read(path.join("config").join(IdentityRecord::Marker.name())).unwrap(),
            b"old"
        );
        assert!(path.join("config").join(STAGE).exists());
        let (root, writer) = super::super::IdentityRoot::acquire(&path).unwrap();
        root.publish(&writer, IdentityRecord::Marker, b"new")
            .unwrap();
        root.reconfirm_pair(&writer).unwrap();
        assert!(!path.join("config").join(STAGE).exists());
        assert!(
            matches!(root.read(IdentityRecord::Marker).unwrap(), super::super::IdentityRecordRead::Bytes(bytes) if bytes == b"new")
        );
        assert!(
            matches!(root.read(IdentityRecord::Credential).unwrap(), super::super::IdentityRecordRead::Bytes(bytes) if bytes == b"secret")
        );
        assert_eq!(
            std::fs::read(path.join("config").join(IdentityRecord::Credential.name())).unwrap(),
            b"secret"
        );
    }

    #[test]
    fn rejects_drive_relative_and_parent_traversal() {
        for path in [r"C:relative", r"C:\root\..\outside", r"\\server\share\root"] {
            assert!(WindowsIdentityRoot::open(Path::new(path)).is_err());
        }
    }
}
