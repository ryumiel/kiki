use super::{PairingError, MAX_PROFILE};
use std::{
    ffi::{c_char, c_int, CStr, CString},
    path::Path,
};
use zeroize::Zeroizing;

// Link both dependencies of the C adapter from the desktop test harness too.
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {}

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn kiki_desktop_pairing_read(
        service: *const c_char,
        account: *const u8,
        out: *mut u8,
        cap: usize,
    ) -> isize;
    fn kiki_desktop_pairing_write(
        service: *const c_char,
        account: *const u8,
        data: *const u8,
        len: usize,
        replace: bool,
    ) -> bool;
}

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
