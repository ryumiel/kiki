//! Native protection checks for the stable custody namespace. Same-user or
//! administrator tampering is outside this guard; other users must not be able
//! to rename an ancestor or replace a lock/resource entry.
use super::StorageError;
use std::path::Path;

pub(super) fn validate_namespace(root: &Path) -> Result<(), StorageError> {
    for (index, path) in root.ancestors().enumerate() {
        platform::validate(path, index == 0, true)?;
    }
    Ok(())
}

/// Validate the original path, including existing ancestors of a missing root.
pub(super) fn validate_inspection_ancestry(root: &Path) -> Result<(), StorageError> {
    use std::path::{Component, PathBuf};
    let mut path = PathBuf::new();
    let mut missing = false;
    for component in root.components() {
        match component {
            Component::Prefix(prefix) => {
                path.push(prefix.as_os_str());
                continue;
            }
            Component::RootDir => path.push(component.as_os_str()),
            Component::CurDir => continue,
            Component::ParentDir => {
                if missing || !path.pop() {
                    return Err(StorageError::UnsafePath);
                }
                continue;
            }
            Component::Normal(part) => path.push(part),
        }
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => {
                return Err(StorageError::UnsafePath)
            }
            Ok(_) => platform::validate(&path, false, true)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing = true,
            Err(e) => return Err(StorageError::Io(e)),
        }
    }
    if !missing {
        platform::validate(&path, true, true)?;
    }
    Ok(())
}

pub(super) fn validate_existing(path: &Path) -> Result<(), StorageError> {
    platform::validate(path, true, false)
}

#[cfg(target_os = "macos")]
pub(super) fn validate_private_recovery(
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<(), StorageError> {
    platform::validate_acl(path, metadata, true)
}

#[cfg(unix)]
pub(super) fn validate_held(
    path: &Path,
    expected: &std::fs::Metadata,
    owned: bool,
    ancestor: bool,
) -> Result<(), StorageError> {
    platform::validate_expected(path, expected, owned, ancestor)
}

#[cfg(windows)]
pub(super) fn validate_identity_component(path: &Path, owned: bool) -> Result<(), StorageError> {
    platform::validate(path, owned, !owned)?;
    if owned {
        platform::validate_identity_owner(path)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn with_user_owner<T>(
    f: impl FnOnce(*mut std::ffi::c_void) -> T,
) -> Result<T, StorageError> {
    platform::with_user_owner(f)
}

#[cfg(windows)]
pub(super) fn validate_identity_owner(path: &Path) -> Result<(), StorageError> {
    platform::validate_identity_owner(path)
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{fs, os::unix::fs::MetadataExt};

    unsafe extern "C" {
        fn geteuid() -> u32;
    }

    pub(super) fn validate(path: &Path, owned: bool, ancestor: bool) -> Result<(), StorageError> {
        let metadata = fs::symlink_metadata(path).map_err(StorageError::Io)?;
        validate_expected(path, &metadata, owned, ancestor)
    }

    pub(super) fn validate_expected(
        path: &Path,
        expected: &fs::Metadata,
        owned: bool,
        ancestor: bool,
    ) -> Result<(), StorageError> {
        let metadata = fs::symlink_metadata(path).map_err(StorageError::Io)?;
        if metadata.dev() != expected.dev()
            || metadata.ino() != expected.ino()
            || metadata.uid() != expected.uid()
            || metadata.mode() != expected.mode()
        {
            return Err(StorageError::UnsafePath);
        }
        // SAFETY: geteuid takes no arguments and returns the process effective UID.
        let uid = unsafe { geteuid() };
        if metadata.file_type().is_symlink()
            || (metadata.uid() != uid && (owned || metadata.uid() != 0))
            || (metadata.mode() & 0o022 != 0
                && !(ancestor && !owned && metadata.mode() & 0o1000 != 0))
        {
            return Err(StorageError::UnsafePath);
        }
        #[cfg(target_os = "macos")]
        validate_acl(path, &metadata, false)?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn validate_acl(
        path: &Path,
        expected: &fs::Metadata,
        private_recovery: bool,
    ) -> Result<(), StorageError> {
        use std::{
            ffi::{c_char, c_int, c_void, CString},
            os::unix::ffi::OsStrExt,
        };
        // Darwin's 64-bit struct stat ABI from sys/stat.h, shared by macOS's
        // supported x86_64 and aarch64 targets. No opaque undersized buffer.
        #[repr(C)]
        struct Stat {
            dev: i32,
            mode: u16,
            nlink: u16,
            ino: u64,
            uid: u32,
            gid: u32,
            rdev: i32,
            times: [[i64; 2]; 4],
            size: i64,
            blocks: i64,
            blksize: i32,
            flags: u32,
            generation: u32,
            spare: i32,
            qspare: [i64; 2],
        }
        const _: () = assert!(std::mem::size_of::<Stat>() == 144);
        unsafe extern "C" {
            fn filesec_init() -> *mut c_void;
            fn filesec_free(security: *mut c_void);
            fn filesec_query_property(
                security: *mut c_void,
                property: c_int,
                present: *mut c_int,
            ) -> c_int;
            fn filesec_get_property(
                security: *mut c_void,
                property: c_int,
                value: *mut c_void,
            ) -> c_int;
            #[cfg_attr(target_arch = "x86_64", link_name = "lstatx_np$INODE64")]
            fn lstatx_np(path: *const c_char, stat: *mut Stat, security: *mut c_void) -> c_int;
            fn acl_valid(acl: *mut c_void) -> c_int;
            fn acl_get_entry(acl: *mut c_void, index: c_int, entry: *mut *mut c_void) -> c_int;
            fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
            fn acl_get_permset_mask_np(entry: *mut c_void, mask: *mut u64) -> c_int;
            fn acl_get_qualifier(entry: *mut c_void) -> *mut c_void;
            fn acl_get_flagset_np(entry: *mut c_void, flags: *mut *mut c_void) -> c_int;
            fn acl_get_flag_np(flags: *mut c_void, flag: u32) -> c_int;
            fn mbr_uid_to_uuid(uid: u32, uuid: *mut u8) -> c_int;
            fn acl_free(acl: *mut c_void) -> c_int;
        }
        struct Security(*mut c_void);
        impl Drop for Security {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: unique filesec_init allocation, no remaining borrow.
                    unsafe {
                        filesec_free(self.0);
                    }
                }
            }
        }
        struct Acl(*mut c_void);
        impl Drop for Acl {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: unique ACL copy returned by filesec_get_property.
                    unsafe {
                        acl_free(self.0);
                    }
                }
            }
        }
        let path =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| StorageError::UnsafePath)?;
        // SAFETY: allocation takes no arguments and is freed exactly once.
        let security = Security(unsafe { filesec_init() });
        if security.0.is_null() {
            return Err(StorageError::UnsafePath);
        }
        let mut stat = std::mem::MaybeUninit::<Stat>::uninit();
        // SAFETY: NUL terminated pathname, correctly sized/aligned native stat,
        // live filesec object. Failure never establishes ACL absence.
        if unsafe { lstatx_np(path.as_ptr(), stat.as_mut_ptr(), security.0) } != 0 {
            return Err(StorageError::UnsafePath);
        }
        // SAFETY: successful lstatx_np initialized the native stat output.
        let stat = unsafe { stat.assume_init() };
        if stat.ino != expected.ino()
            || stat.dev as u64 != expected.dev()
            || stat.uid != expected.uid()
            || u32::from(stat.mode) != expected.mode()
        {
            return Err(StorageError::UnsafePath);
        }
        let mut present = 0;
        // SAFETY: live populated filesec and correctly sized output slot.
        if unsafe { filesec_query_property(security.0, 5, &mut present) } != 0 {
            return Err(StorageError::UnsafePath);
        }
        if present == 0 {
            // Positive native file-security query, not acl_get_file ENOENT.
            // Apple's Libc sys/statx_np.c populates FILESEC_ACL only when an
            // ACL exists; gen/filesec.c exposes that through this query.
            return Ok(());
        }
        let mut acl = Acl(std::ptr::null_mut());
        // SAFETY: property5 returns an owned acl_t copy through this pointer slot.
        if unsafe { filesec_get_property(security.0, 5, (&mut acl.0 as *mut *mut c_void).cast()) }
            != 0
        {
            return Err(StorageError::UnsafePath);
        }
        // SAFETY: successful property retrieval supplied an owned ACL copy.
        if acl.0.is_null() || acl.0 as usize == 1 || unsafe { acl_valid(acl.0) } != 0 {
            return Err(StorageError::UnsafePath);
        }
        // Darwin sys/acl.h rights: add file/subdirectory, delete/delete-child,
        // write attributes/extended attributes/security, change owner. A deny
        // does not justify trusting another user's mutation grant.
        const MUTATE: u64 = (1 << 2)
            | (1 << 4)
            | (1 << 5)
            | (1 << 6)
            | (1 << 8)
            | (1 << 10)
            | (1 << 12)
            | (1 << 13);
        for index in 0..=128 {
            let mut entry = std::ptr::null_mut();
            // SAFETY: valid owned ACL, bounded entry index and valid output slot.
            if unsafe { acl_get_entry(acl.0, index, &mut entry) } != 0 {
                // Darwin reports EINVAL at the end of a valid ACL. Other errors
                // are not accepted as an empty or complete ACL.
                return if std::io::Error::last_os_error().raw_os_error() == Some(22) {
                    Ok(())
                } else {
                    Err(StorageError::UnsafePath)
                };
            }
            let mut tag = 0;
            let mut mask = 0;
            // SAFETY: entry is borrowed from the live validated ACL; outputs are
            // correctly sized native acl_tag_t and acl_permset_mask_t values.
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0
                || unsafe { acl_get_permset_mask_np(entry, &mut mask) } != 0
                || !matches!(tag, 1 | 2)
            {
                return Err(StorageError::UnsafePath);
            }
            if tag == 1 {
                let mut flags = std::ptr::null_mut();
                // SAFETY: borrowed live entry and valid native output slot.
                if unsafe { acl_get_flagset_np(entry, &mut flags) } != 0 {
                    return Err(StorageError::UnsafePath);
                }
                // SAFETY: flags is borrowed from the retained ACL entry.
                let inherits_to_file = unsafe { acl_get_flag_np(flags, 1 << 5) };
                if inherits_to_file < 0 {
                    return Err(StorageError::UnsafePath);
                }
                if mask & MUTATE != 0
                    || ((inherits_to_file == 1 || private_recovery) && mask & (1 << 1) != 0)
                {
                    // Qualifiers and membership identities are native UUIDs.
                    // Only this process user and root are trusted mutation or
                    // private recovery and inherited secret-read principals.
                    // SAFETY: live entry yields a uniquely allocated UUID copy.
                    let qualifier = Acl(unsafe { acl_get_qualifier(entry) });
                    if qualifier.0.is_null() {
                        return Err(StorageError::UnsafePath);
                    }
                    let mut user = [0u8; 16];
                    let mut root = [0u8; 16];
                    // SAFETY: native UID conversion writes exactly uuid_t (16 bytes).
                    if unsafe { mbr_uid_to_uuid(geteuid(), user.as_mut_ptr()) } != 0
                        || unsafe { mbr_uid_to_uuid(0, root.as_mut_ptr()) } != 0
                    {
                        return Err(StorageError::UnsafePath);
                    }
                    // SAFETY: acl_get_qualifier returns a UUID for extended entries.
                    let principal =
                        unsafe { std::slice::from_raw_parts(qualifier.0.cast::<u8>(), 16) };
                    if principal != user && principal != root {
                        return Err(StorageError::UnsafePath);
                    }
                }
            }
        }
        Err(StorageError::UnsafePath)
    }
}

#[cfg(windows)]
#[path = "protection/platform.rs"]
mod platform;

#[cfg(not(any(unix, windows)))]
mod platform {
    use super::*;
    pub(super) fn validate(_: &Path, _: bool, _: bool) -> Result<(), StorageError> {
        Err(StorageError::UnsafePath)
    }
}
