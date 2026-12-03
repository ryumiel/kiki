#[cfg(not(test))]
use super::PairingError;
#[cfg(not(test))]
use super::MAX_PROFILE;
#[cfg(not(test))]
use std::path::PathBuf;
use std::{
    ffi::{c_char, c_int, CStr, CString},
    fs::{File, Metadata},
    io,
    os::{
        fd::FromRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
};
#[cfg(not(test))]
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "desktop_rio_profile_macos_fixture.rs"]
pub(super) mod fixture;
#[cfg(test)]
pub(super) use fixture::{device_directory, load, save};

// The C adapter also supplies Darwin filesystem operations for the test harness.
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {}

#[link(name = "Security", kind = "framework")]
extern "C" {
    #[cfg(not(test))]
    fn kiki_desktop_pairing_read(
        service: *const c_char,
        account: *const u8,
        out: *mut u8,
        cap: usize,
    ) -> isize;
    #[cfg(not(test))]
    fn kiki_desktop_pairing_write(
        service: *const c_char,
        account: *const u8,
        data: *const u8,
        len: usize,
        replace: bool,
    ) -> bool;
}

#[cfg(not(test))]
pub(super) fn load(
    _: &Path,
    namespace: &str,
    account: &[u8; 22],
) -> Result<Option<Zeroizing<Vec<u8>>>, PairingError> {
    let namespace = CString::new(namespace).map_err(|_| PairingError::Storage)?;
    let mut bytes = Zeroizing::new(vec![0; MAX_PROFILE]);
    // SAFETY: all buffers remain live and uniquely writable during the call.
    let size = unsafe {
        kiki_desktop_pairing_read(
            namespace.as_ptr(),
            account.as_ptr(),
            bytes.as_mut_ptr(),
            bytes.len(),
        )
    };
    match size {
        0 => Ok(None),
        size if (1..=MAX_PROFILE as isize).contains(&size) => {
            bytes.truncate(size as usize);
            Ok(Some(bytes))
        }
        _ => Err(PairingError::Storage),
    }
}

#[cfg(not(test))]
pub(super) fn save(
    _: &Path,
    namespace: &str,
    account: &[u8; 22],
    bytes: &[u8],
    replace: bool,
) -> Result<(), PairingError> {
    let namespace = CString::new(namespace).map_err(|_| PairingError::Storage)?;
    // SAFETY: the helper borrows the buffers only during the call.
    if unsafe {
        kiki_desktop_pairing_write(
            namespace.as_ptr(),
            account.as_ptr(),
            bytes.as_ptr(),
            bytes.len(),
            replace,
        )
    } {
        Ok(())
    } else {
        Err(PairingError::Storage)
    }
}

extern "C" {
    fn gethostname(name: *mut c_char, size: usize) -> c_int;
    fn geteuid() -> u32;
    #[cfg(not(test))]
    fn kiki_desktop_device_directory(path: *mut c_char, cap: usize) -> bool;
    fn kiki_desktop_open_device_id(path: *const c_char) -> c_int;
    fn kiki_desktop_publish_device_id(from: *const c_char, to: *const c_char) -> c_int;
    fn kiki_desktop_sync_device_directory(path: *const c_char) -> c_int;
}

#[cfg(not(test))]
pub(super) fn device_directory() -> Result<PathBuf, PairingError> {
    let mut path = [0u8; 4096];
    // SAFETY: the adapter writes a bounded, NUL-terminated path into path.
    if !unsafe { kiki_desktop_device_directory(path.as_mut_ptr().cast(), path.len()) } {
        return Err(PairingError::Storage);
    }
    let bytes = CStr::from_bytes_until_nul(&path).map_err(|_| PairingError::Storage)?;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(bytes.to_bytes())))
}

pub(super) fn safe_device_metadata(metadata: &Metadata) -> bool {
    // SAFETY: geteuid takes no arguments and returns the calling account.
    metadata.uid() == unsafe { geteuid() } && metadata.mode() & 0o077 == 0
}

pub(super) fn open_device_id(path: &Path) -> io::Result<File> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: the C string remains live. The call transfers an owned file descriptor.
    let fd = unsafe { kiki_desktop_open_device_id(path.as_ptr()) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(super) fn publish_device_id(from: &Path, to: &Path) -> io::Result<()> {
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both C strings remain valid for the duration of the call.
    if unsafe { kiki_desktop_publish_device_id(from.as_ptr(), to.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn sync_device_directory(path: &Path) -> io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: the C string remains valid for the duration of the call.
    if unsafe { kiki_desktop_sync_device_directory(path.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn host_name() -> Option<String> {
    let mut name = [0u8; 256];
    // SAFETY: the native call writes at most the supplied buffer size.
    if unsafe { gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return None;
    }
    CStr::from_bytes_until_nul(&name)
        .ok()?
        .to_str()
        .ok()
        .map(String::from)
}
