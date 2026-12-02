use super::{PairingError, MAX_PROFILE};
use std::{
    ffi::OsString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    mem::size_of,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{LocalFree, ERROR_ALREADY_EXISTS, HANDLE, HLOCAL},
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
                SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            GetTokenInformation, TokenUser, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{
            CreateDirectoryW, MoveFileExW, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_FLAG_OPEN_REPARSE_POINT, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        },
        System::{
            Com::CoTaskMemFree,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    },
};
use zeroize::{Zeroize, Zeroizing};

fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

struct LocalAllocation(*mut core::ffi::c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        // SAFETY: this guard owns a LocalAlloc allocation returned by Windows.
        unsafe { LocalFree(HLOCAL(self.0)) };
    }
}

fn storage_error(_: windows::core::Error) -> PairingError {
    PairingError::Storage
}

fn current_user_sid() -> Result<String, PairingError> {
    let mut token = HANDLE::default();
    // SAFETY: the process pseudohandle is live and the returned token is owned.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(storage_error)?;
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let raw = HANDLE(token.as_raw_handle());
    let mut bytes = 0;
    // SAFETY: the initial null buffer requests the required size only.
    let _ = unsafe { GetTokenInformation(raw, TokenUser, None, 0, &mut bytes) };
    if !(size_of::<TOKEN_USER>() as u32..=65536).contains(&bytes) {
        return Err(PairingError::Storage);
    }
    let mut data = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    // SAFETY: data is aligned and large enough for TokenUser and its SID.
    unsafe {
        GetTokenInformation(
            raw,
            TokenUser,
            Some(data.as_mut_ptr().cast()),
            bytes,
            &mut bytes,
        )
    }
    .map_err(storage_error)?;
    let user = unsafe { &*data.as_ptr().cast::<TOKEN_USER>() };
    let mut sid = PWSTR::null();
    // SAFETY: the SID is backed by data, and Windows allocates the output.
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid) }.map_err(storage_error)?;
    let _allocation = LocalAllocation(sid.0.cast());
    unsafe { sid.to_string() }.map_err(|_| PairingError::Storage)
}

pub(super) fn device_directory() -> Result<PathBuf, PairingError> {
    // SAFETY: a null token selects the current account. Windows allocates the
    // returned path and specifies CoTaskMemFree as its allocator counterpart.
    let root =
        unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, HANDLE::default()) }
            .map_err(storage_error)?;
    let root = unsafe {
        let path = PathBuf::from(OsString::from_wide(root.as_wide()));
        CoTaskMemFree(Some(root.0.cast()));
        path
    };
    if !root.is_absolute() || !real_directory(&root) {
        return Err(PairingError::Storage);
    }

    let parent = root.join("Kiki");
    if let Err(err) = fs::create_dir(&parent) {
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(PairingError::Storage);
        }
    }
    if !real_directory(&parent) {
        return Err(PairingError::Storage);
    }
    let directory = parent.join("DeviceIdentity");
    create_private_device_directory(&directory)?;
    Ok(directory)
}

fn real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && safe_device_metadata(&metadata))
}

pub(super) fn create_private_device_directory(path: &Path) -> Result<(), PairingError> {
    let sid = current_user_sid()?;
    let sddl = wide(std::ffi::OsStr::new(&format!(
        "O:{sid}D:P(A;OICI;FA;;;{sid})"
    )));
    let mut security = PSECURITY_DESCRIPTOR::default();
    // SAFETY: sddl is NUL terminated and security receives an allocated descriptor.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut security,
            None,
        )
    }
    .map_err(storage_error)?;
    let _security = LocalAllocation(security.0);
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        ..Default::default()
    };
    let name = wide(path.as_os_str());
    // SAFETY: the path, attributes and security descriptor all remain live.
    if let Err(err) = unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attrs)) } {
        if err.code() != ERROR_ALREADY_EXISTS.to_hresult() {
            return Err(PairingError::Storage);
        }
    }
    if !real_directory(path) {
        return Err(PairingError::Storage);
    }
    // Compare the OS-normalized owner and protected DACL, including inherited
    // permissions on new children. Never repair or reuse an unsafe directory.
    let information = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut actual = PSECURITY_DESCRIPTOR::default();
    // SAFETY: name remains live and actual receives an allocated descriptor.
    unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            information,
            None,
            None,
            None,
            None,
            &mut actual,
        )
    }
    .ok()
    .map_err(storage_error)?;
    let _actual = LocalAllocation(actual.0);
    let canonical = |value| {
        let mut output = PWSTR::null();
        // SAFETY: both descriptors are live and the call allocates the result.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                value,
                SDDL_REVISION_1,
                information,
                &mut output,
                None,
            )
        }
        .map_err(storage_error)?;
        let _output = LocalAllocation(output.0.cast());
        unsafe { output.to_string() }.map_err(|_| PairingError::Storage)
    };
    if canonical(actual)? != canonical(security)? {
        return Err(PairingError::Storage);
    }
    Ok(())
}

pub(super) fn safe_device_metadata(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
}

pub(super) fn open_device_id(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
}

pub(super) fn publish_device_id(from: &Path, to: &Path) -> io::Result<()> {
    let from = wide(from.as_os_str());
    let to = wide(to.as_os_str());
    // SAFETY: both paths are NUL terminated and live for the call.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|err| io::Error::from_raw_os_error(err.code().0 & 0xFFFF))
}

pub(super) fn sync_device_directory(_: &Path) -> io::Result<()> {
    // The publishing rename already uses MOVEFILE_WRITE_THROUGH.
    Ok(())
}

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
        let from = wide(temporary.as_os_str());
        let to = wide(destination.as_os_str());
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
    fn device_directory_reopens_only_with_the_private_acl() {
        let parent = tempfile::tempdir().unwrap();
        let protected = parent.path().join("protected");
        create_private_device_directory(&protected).unwrap();
        create_private_device_directory(&protected).unwrap();
        let inherited = parent.path().join("inherited");
        fs::create_dir(&inherited).unwrap();
        assert!(create_private_device_directory(&inherited).is_err());
    }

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
