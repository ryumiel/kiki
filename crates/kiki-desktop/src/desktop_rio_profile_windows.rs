use super::{PairingError, MAX_PROFILE};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{LocalFree, HLOCAL},
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
        Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    },
};
use zeroize::{Zeroize, Zeroizing};

fn path(folder: &Path, account: &[u8; 22]) -> Result<PathBuf, PairingError> {
    let account = std::str::from_utf8(account).map_err(|_| PairingError::Storage)?;
    if !account
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(PairingError::Storage);
    }
    Ok(folder.join(format!("desktop-{account}.dpapi")))
}

fn crypt(
    data: &[u8],
    namespace: &str,
    account: &[u8; 22],
    protect: bool,
) -> Result<Zeroizing<Vec<u8>>, PairingError> {
    let entropy = [namespace.as_bytes(), account.as_slice()].concat();
    let blob = |value: &[u8]| CRYPT_INTEGER_BLOB {
        cbData: value.len() as u32,
        pbData: value.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    let input = blob(data);
    let entropy = blob(&entropy);
    // SAFETY: inputs remain live for the call; DPAPI exclusively returns its
    // LocalAlloc-owned output. No machine-wide flag is passed.
    let result = unsafe {
        if protect {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    result.map_err(|_| PairingError::Storage)?;
    if output.pbData.is_null() {
        return Err(PairingError::Storage);
    }
    // SAFETY: successful DPAPI output is initialized to cbData bytes and
    // exclusively owned. Copy only bounded output and erase it before freeing.
    let value = unsafe {
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let limit = if protect {
            MAX_PROFILE * 2
        } else {
            MAX_PROFILE
        };
        let value = (bytes.len() <= limit).then(|| Zeroizing::new(bytes.to_vec()));
        bytes.zeroize();
        let _ = LocalFree(HLOCAL(output.pbData.cast()));
        value
    };
    value.ok_or(PairingError::Storage)
}

pub(super) fn load(
    folder: &Path,
    namespace: &str,
    account: &[u8; 22],
) -> Result<Option<Zeroizing<Vec<u8>>>, PairingError> {
    let file = match fs::File::open(path(folder, account)?) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PairingError::Storage),
    };
    let mut bytes = Vec::new();
    const LIMIT: usize = MAX_PROFILE * 2;
    file.take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| PairingError::Storage)?;
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err(PairingError::Storage);
    }
    crypt(&bytes, namespace, account, false).map(Some)
}

pub(super) fn save(
    folder: &Path,
    namespace: &str,
    account: &[u8; 22],
    bytes: &[u8],
    replace: bool,
) -> Result<(), PairingError> {
    use std::os::windows::ffi::OsStrExt;
    let destination = path(folder, account)?;
    let nonce = crate::protected_rio::random()?;
    let temporary = folder.join(format!(
        "desktop-pairing-{}.pending",
        u64::from_le_bytes(nonce)
    ));
    let encrypted = crypt(bytes, namespace, account, true)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| PairingError::Storage)?;
    let result = file.write_all(&encrypted).and_then(|()| file.sync_all());
    drop(file);
    let result = result.map_err(|_| PairingError::Storage).and_then(|()| {
        let wide = |path: &Path| {
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        };
        let from = wide(&temporary);
        let to = wide(&destination);
        let flags = if replace {
            MOVEFILE_WRITE_THROUGH | MOVEFILE_REPLACE_EXISTING
        } else {
            MOVEFILE_WRITE_THROUGH
        };
        // SAFETY: both strings are NUL terminated and remain live during the call.
        unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }
            .map_err(|_| PairingError::Storage)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_pairing_profile_uses_bound_dpapi_and_atomic_replace() {
        let folder = tempfile::tempdir().unwrap();
        let account = b"AAAAAAAAAAAAAAAAAAAAAA";
        let first = b"first synthetic credential record";
        let next = b"next synthetic credential record";
        save(folder.path(), "frontend", account, first, false).unwrap();
        assert!(save(folder.path(), "frontend", account, next, false).is_err());
        let blob = fs::read(path(folder.path(), account).unwrap()).unwrap();
        assert!(!blob.windows(first.len()).any(|window| window == first));
        assert!(load(folder.path(), "integration", account).is_err());
        assert_eq!(
            &**load(folder.path(), "frontend", account).unwrap().unwrap(),
            first
        );
        save(folder.path(), "frontend", account, next, true).unwrap();
        assert_eq!(
            &**load(folder.path(), "frontend", account).unwrap().unwrap(),
            next
        );
    }
}
