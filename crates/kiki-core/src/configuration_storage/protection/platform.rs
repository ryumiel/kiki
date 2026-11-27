//! Windows owner/DACL evidence, using the system APIs without a new crate.
//! Unknown ACE formats and unavailable security evidence fail closed.
use super::*;
use std::{
    ffi::c_void,
    fs,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr,
};

type Handle = *mut c_void;
#[link(name = "advapi32")]
unsafe extern "system" {
    fn GetNamedSecurityInfoW(
        name: *const u16,
        kind: u32,
        information: u32,
        owner: *mut Handle,
        group: *mut Handle,
        dacl: *mut Handle,
        sacl: *mut Handle,
        descriptor: *mut Handle,
    ) -> u32;
    fn InitializeSecurityDescriptor(descriptor: Handle, revision: u32) -> i32;
    fn SetSecurityDescriptorOwner(descriptor: Handle, owner: Handle, defaulted: i32) -> i32;
    fn IsValidAcl(acl: Handle) -> i32;
    fn GetAclInformation(acl: Handle, information: Handle, length: u32, class: u32) -> i32;
    fn GetAce(acl: Handle, index: u32, ace: *mut Handle) -> i32;
    fn IsValidSid(sid: Handle) -> i32;
    fn EqualSid(left: Handle, right: Handle) -> i32;
    fn GetLengthSid(sid: Handle) -> u32;
    fn CopySid(length: u32, destination: Handle, source: Handle) -> i32;
    fn CreateWellKnownSid(kind: i32, domain: Handle, sid: Handle, length: *mut u32) -> i32;
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: u32,
        output: Handle,
        length: u32,
        required: *mut u32,
    ) -> i32;
    fn LookupAccountNameW(
        system: *const u16,
        name: *const u16,
        sid: Handle,
        sid_length: *mut u32,
        domain: *mut u16,
        domain_length: *mut u32,
        kind: *mut u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn LocalFree(memory: Handle) -> Handle;
}

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: Handle,
    inherit: i32,
}

// The descriptor deliberately has no DACL: Windows applies the normal
// inherited or token-default DACL while assigning the exact current user owner.
pub(super) fn with_user_owner<T>(f: impl FnOnce(*mut c_void) -> T) -> Result<T, StorageError> {
    let user = Sid::current()?;
    let mut descriptor = [0usize; 5];
    let raw = descriptor.as_mut_ptr().cast();
    // SAFETY: the aligned buffer fits an absolute SECURITY_DESCRIPTOR; the SID
    // and descriptor remain live throughout the creation callback.
    if unsafe { InitializeSecurityDescriptor(raw, 1) } == 0
        || unsafe { SetSecurityDescriptorOwner(raw, user.pointer(), 0) } == 0
    {
        return Err(StorageError::UnsafePath);
    }
    let mut attributes = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: raw,
        inherit: 0,
    };
    Ok(f((&mut attributes as *mut SecurityAttributes).cast()))
}

struct Local(Handle);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: unique security descriptor allocated by the native API.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}
struct Sid([u32; 17]); // SECURITY_MAX_SID_SIZE = 68; DWORD-aligned.
impl Sid {
    fn pointer(&self) -> Handle {
        self.0.as_ptr().cast_mut().cast()
    }
    fn output(&mut self) -> Handle {
        self.0.as_mut_ptr().cast()
    }
    fn well_known(kind: i32) -> Result<Self, StorageError> {
        let mut sid = Self([0; 17]);
        let mut length = 68;
        // SAFETY: bounded aligned output, null domain for well-known local SID.
        if unsafe { CreateWellKnownSid(kind, ptr::null_mut(), sid.output(), &mut length) } == 0 {
            return Err(StorageError::UnsafePath);
        }
        Ok(sid)
    }
    fn current() -> Result<Self, StorageError> {
        let mut raw = ptr::null_mut();
        // SAFETY: valid pseudo process handle and writable output slot.
        if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut raw) } == 0 {
            return Err(StorageError::UnsafePath);
        }
        // SAFETY: successful OpenProcessToken transfers one owned token handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut size = 0;
        // SAFETY: documented size query with null buffer and zero length.
        unsafe {
            GetTokenInformation(token.as_raw_handle(), 1, ptr::null_mut(), 0, &mut size);
        }
        if !(16..=65536).contains(&size) {
            return Err(StorageError::UnsafePath);
        }
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: aligned allocation covers the reported native byte count.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                1,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(StorageError::UnsafePath);
        }
        // SAFETY: successful TokenUser output starts with SID_AND_ATTRIBUTES;
        // its SID pointer is valid while this native output buffer is retained.
        let source = unsafe { ptr::read(buffer.as_ptr().cast::<Handle>()) };
        let mut sid = Self([0; 17]);
        // SAFETY: the token API supplied source; destination has maximum SID size.
        if unsafe { IsValidSid(source) } == 0
            || unsafe { GetLengthSid(source) } > 68
            || unsafe { CopySid(68, sid.output(), source) } == 0
        {
            return Err(StorageError::UnsafePath);
        }
        Ok(sid)
    }
    fn trusted_installer() -> Option<Self> {
        let name: Vec<u16> = "NT SERVICE\\TrustedInstaller"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut sid = Self([0; 17]);
        let mut length = 68;
        let mut domain = [0u16; 256];
        let mut domain_length = 256;
        let mut kind = 0;
        // SAFETY: NUL-terminated local account name and bounded aligned outputs.
        (unsafe {
            LookupAccountNameW(
                ptr::null(),
                name.as_ptr(),
                sid.output(),
                &mut length,
                domain.as_mut_ptr(),
                &mut domain_length,
                &mut kind,
            )
        } != 0)
            .then_some(sid)
    }
    fn matches(&self, other: Handle) -> bool {
        // SAFETY: caller supplies a validated native SID retained by its descriptor.
        unsafe { EqualSid(self.pointer(), other) != 0 }
    }
}

pub(super) fn validate(path: &Path, private: bool, namespace: bool) -> Result<(), StorageError> {
    let reject = |reason| {
        let operation = if !namespace {
            "validate private storage entry"
        } else if private {
            "validate storage root"
        } else {
            "validate storage ancestor"
        };
        log::warn!("Configuration storage rejected path {path:?} during {operation}: {reason}");
        StorageError::UnsafePath
    };
    let metadata = fs::symlink_metadata(path).map_err(StorageError::Io)?;
    // Reject junctions and other reparse points as well as symbolic links.
    if metadata.file_attributes() & 0x400 != 0 {
        return Err(reject("reparse points are not allowed"));
    }
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    if name[..name.len() - 1].contains(&0) {
        return Err(reject("invalid Windows path"));
    }
    let mut owner = ptr::null_mut();
    let mut dacl = ptr::null_mut();
    let mut descriptor = Local(ptr::null_mut());
    // SAFETY: NUL-terminated path, SE_FILE_OBJECT, OWNER|DACL information and
    // writable outputs; owner and ACL remain borrowed from descriptor below.
    if unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            1,
            1 | 4,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor.0,
        )
    } != 0
        || descriptor.0.is_null()
        || owner.is_null()
        || dacl.is_null()
    {
        return Err(reject("owner or discretionary ACL unavailable"));
    }
    // SAFETY: pointers came from successful GetNamedSecurityInfoW and are live.
    if unsafe { IsValidSid(owner) } == 0 || unsafe { IsValidAcl(dacl) } == 0 {
        return Err(reject("invalid owner or discretionary ACL"));
    }
    let user = Sid::current()?;
    let system = Sid::well_known(22)?;
    let administrators = Sid::well_known(26)?;
    let installer = Sid::trusted_installer();
    let trusted = |sid| {
        user.matches(sid)
            || system.matches(sid)
            || administrators.matches(sid)
            || installer.as_ref().is_some_and(|i| i.matches(sid))
    };
    if !trusted(owner) {
        return Err(reject("owner is outside the trusted set"));
    }
    #[repr(C)]
    struct AclSize {
        count: u32,
        used: u32,
        free: u32,
    }
    let mut size = AclSize {
        count: 0,
        used: 0,
        free: 0,
    };
    // SAFETY: validated ACL and correctly sized native ACL_SIZE_INFORMATION.
    if unsafe { GetAclInformation(dacl, (&mut size as *mut AclSize).cast(), 12, 2) } == 0
        || size.count > 8192
    {
        return Err(reject("could not inspect discretionary ACL entries"));
    }
    let creator = Sid::well_known(3)?;
    // Ancestors must prevent rename/delete and protection changes. The actual
    // private root also prevents other-user access inherited by secret temporaries.
    const NAMESPACE: u32 =
        0x1000_0000 | 0x4000_0000 | 0x0001_0000 | 0x0004_0000 | 0x0008_0000 | 0x40;
    const PRIVATE: u32 = NAMESPACE | 0x8000_0000 | 0x1 | 0x2 | 0x4 | 0x10 | 0x100;
    for index in 0..size.count {
        let mut ace = ptr::null_mut();
        // SAFETY: index is bounded by the native ACL count; output is live.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 || ace.is_null() {
            return Err(reject("could not read an ACL entry"));
        }
        // SAFETY: a validated ACL entry starts with the four-byte ACE_HEADER.
        let header = unsafe { std::slice::from_raw_parts(ace.cast::<u8>(), 4) };
        let bytes = usize::from(u16::from_ne_bytes([header[2], header[3]]));
        if bytes < 8 {
            return Err(reject("invalid ACL entry size"));
        }
        let inherited_only = header[1] & 8 != 0;
        if !private && inherited_only {
            continue;
        }
        match header[0] {
            1 => continue, // Denial cannot grant access; no reliance on order.
            0 => (),
            _ => return Err(reject("unsupported ACL entry type")),
        }
        // SAFETY: validated ACCESS_ALLOWED_ACE, size checked before mask/SID.
        let mask = unsafe { ptr::read_unaligned(ace.cast::<u8>().add(4).cast::<u32>()) };
        if mask & if private { PRIVATE } else { NAMESPACE } == 0 {
            continue;
        }
        if bytes < 16 {
            return Err(reject("invalid access-allowed ACL entry size"));
        }
        // SAFETY: ACCESS_ALLOWED_ACE SID starts at offset8, validated below.
        let sid = unsafe { ace.cast::<u8>().add(8).cast::<c_void>() };
        // SAFETY: validated ACL guarantees its SID storage is readable; bound
        // the native SID length to this entry before comparing identities.
        if unsafe { IsValidSid(sid) } == 0 || unsafe { GetLengthSid(sid) } as usize > bytes - 8 {
            return Err(reject("invalid ACL entry identity"));
        }
        if !trusted(sid) && !(inherited_only && creator.matches(sid)) {
            return Err(reject("disallowed ACL grant to a non-trusted principal"));
        }
    }
    Ok(())
}

/// Require the private identity object itself to be owned by the current user.
pub(super) fn validate_identity_owner(path: &Path) -> Result<(), StorageError> {
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    if name[..name.len() - 1].contains(&0) {
        return Err(StorageError::UnsafePath);
    }
    let mut owner = ptr::null_mut();
    let mut descriptor = Local(ptr::null_mut());
    // SAFETY: the name is NUL-terminated and outputs remain valid while the
    // security descriptor is retained. The caller pins the observed object.
    if unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            1,
            1,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor.0,
        )
    } != 0
        || descriptor.0.is_null()
        || owner.is_null()
        || unsafe { IsValidSid(owner) } == 0
        || !Sid::current()?.matches(owner)
    {
        return Err(StorageError::UnsafePath);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut Handle,
            length: *mut u32,
        ) -> i32;
        fn GetSecurityDescriptorDacl(
            descriptor: Handle,
            present: *mut i32,
            dacl: *mut Handle,
            defaulted: *mut i32,
        ) -> i32;
        fn SetNamedSecurityInfoW(
            name: *const u16,
            kind: u32,
            information: u32,
            owner: Handle,
            group: Handle,
            dacl: Handle,
            sacl: Handle,
        ) -> u32;
    }
    fn set_protected_dacl(path: &Path, dacl: Handle) {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: this test changes only its disposable directory and the
        // caller retains the native descriptor that owns the DACL.
        assert_eq!(
            unsafe {
                SetNamedSecurityInfoW(
                    path.as_ptr(),
                    1,
                    0x8000_0004,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    dacl,
                    ptr::null_mut(),
                )
            },
            0
        );
    }

    fn preserve_child_dacl(child: &Path) {
        let name: Vec<u16> = child.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut dacl = ptr::null_mut();
        let mut descriptor = Local(ptr::null_mut());
        // SAFETY: NUL-terminated fixture path and writable native outputs.
        assert_eq!(
            unsafe {
                GetNamedSecurityInfoW(
                    name.as_ptr(),
                    1,
                    4,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut dacl,
                    ptr::null_mut(),
                    &mut descriptor.0,
                )
            },
            0
        );
        assert!(!dacl.is_null());
        set_protected_dacl(child, dacl);
    }

    #[test]
    fn rejects_other_user_writable_dacl() {
        let _ = env_logger::builder().is_test(true).try_init();
        let ancestor = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let ancestor_path = ancestor.path().canonicalize().unwrap();
        let child = ancestor_path.join("configuration");
        fs::create_dir(&child).unwrap();
        super::super::validate_namespace(&child).unwrap();
        // Keep the child valid when Windows propagates a parent ACL change.
        preserve_child_dacl(&child);

        let text: Vec<u16> = "D:P(A;;FA;;;WD)".encode_utf16().chain(Some(0)).collect();
        let mut descriptor = Local(ptr::null_mut());
        // SAFETY: fixed NUL-terminated SDDL and writable native allocation output.
        assert_ne!(
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    text.as_ptr(),
                    1,
                    &mut descriptor.0,
                    ptr::null_mut(),
                )
            },
            0
        );
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = ptr::null_mut();
        // SAFETY: successful conversion retained by Local; outputs are valid slots.
        assert_ne!(
            unsafe {
                GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut dacl, &mut defaulted)
            },
            0
        );
        assert_ne!(present, 0);
        set_protected_dacl(&ancestor_path, dacl);
        validate(&child, true, true).expect("child itself stays private");
        for rejected in [&ancestor_path, &child] {
            assert!(
                matches!(
                    super::super::super::ExclusiveConfigurationRoot::try_acquire(rejected),
                    Err(StorageError::UnsafePath)
                ),
                "rejection must be classified as unsafe path at {rejected:?}"
            );
            assert!(!rejected.join(".configuration.lock").exists());
        }
    }
}
