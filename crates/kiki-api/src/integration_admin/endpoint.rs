use super::AdminError;
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};
use tokio::net::{UnixListener, UnixStream};

// Signatures/constants checked against the installed macOS SDK sys/acl.h.
// SAFETY: These declarations match Darwin SDK sys/acl.h; opaque ACLs never escape this module.
unsafe extern "C" {
    fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut c_void;
    fn acl_get_entry(
        acl: *mut c_void,
        entry_id: libc::c_int,
        entry: *mut *mut c_void,
    ) -> libc::c_int;
    fn acl_get_tag_type(entry: *mut c_void, tag: *mut libc::c_int) -> libc::c_int;
    fn acl_free(object: *mut c_void) -> libc::c_int;
}
struct Acl(*mut c_void);
impl Drop for Acl {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: acl_get_fd_np allocated this non-null ACL; this guard frees it once.
            unsafe {
                acl_free(self.0);
            }
        }
    }
}
fn check_acl(file: &File) -> Result<(), AdminError> {
    // SAFETY: file owns a live fd; ACL_TYPE_EXTENDED is the verified Darwin constant.
    let acl = Acl(unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) });
    // On an existing live descriptor, Darwin filesec_get_property reports ENOENT
    // specifically for absent extended ACL metadata; other errors are not absence.
    // See Apple Libc gen/filesec.c and posix1e/acl_file.c.
    if acl.0.is_null() {
        return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
            Ok(())
        } else {
            Err(AdminError::Security)
        };
    }
    let mut entry = std::ptr::null_mut();
    let mut index = 0;
    loop {
        // SAFETY: ACL remains alive; entry is writable and entry_id follows Darwin iteration.
        let result = unsafe { acl_get_entry(acl.0, index, &mut entry) };
        // Darwin: 0 means found, -1/EINVAL means iteration end on this valid ACL.
        if result != 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL) {
                return Ok(());
            }
            return Err(AdminError::Security);
        }
        let mut tag = 0;
        // SAFETY: successful acl_get_entry returned an entry owned by the still-live ACL.
        if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 || tag != 2 {
            return Err(AdminError::Security);
        }
        index = -1; // ACL_NEXT_ENTRY
    }
}
fn uid() -> u32 {
    // SAFETY: geteuid has no pointer or lifetime preconditions.
    unsafe { libc::geteuid() }
}
fn secure_directory(path: &Path, private: bool) -> Result<File, AdminError> {
    if !path.is_absolute() {
        return Err(AdminError::Security);
    }
    let mut directory = File::open("/")?;
    let mut saw = false;
    for component in path.components() {
        let Component::Normal(name) = component else {
            if component == Component::RootDir {
                continue;
            }
            return Err(AdminError::Security);
        };
        let name = std::ffi::CString::new(name.as_bytes()).map_err(|_| AdminError::Security)?;
        // SAFETY: directory owns the fd, name is NUL-terminated, and no-follow directory flags prevent symlink traversal.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(AdminError::Security);
        }
        // SAFETY: openat returned a new owned descriptor; File takes its sole close responsibility.
        directory = unsafe { File::from_raw_fd(fd) };
        let meta = directory.metadata()?;
        if ![0, uid()].contains(&meta.uid()) || meta.mode() & 0o022 != 0 {
            return Err(AdminError::Security);
        }
        check_acl(&directory)?;
        saw = true;
    }
    let meta = directory.metadata()?;
    if !saw || (private && (meta.uid() != uid() || meta.mode() & 0o077 != 0)) {
        return Err(AdminError::Security);
    }
    Ok(directory)
}
fn secure_root(path: &Path) -> Result<File, AdminError> {
    secure_directory(path, true)
}

/// A separate Integration credential. Debug deliberately never exposes its contents.
pub struct Credential(String);
impl Credential {
    /// Only native owner storage may supply this value; never pass it into UI state.
    pub fn from_native(value: String) -> Result<Self, AdminError> {
        if value.is_empty() || value.chars().count() > 512 {
            return Err(AdminError::Security);
        }
        Ok(Self(value))
    }
    pub fn load(path: &Path) -> Result<Self, AdminError> {
        let parent = path.parent().ok_or(AdminError::Security)?;
        let _root = secure_root(parent)?;
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let file = options.open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o077 != 0 || meta.len() > 2048 {
            return Err(AdminError::Security);
        }
        check_acl(&file)?;
        use std::io::Read;
        let mut bytes = Vec::new();
        file.take(2049).read_to_end(&mut bytes)?;
        Self::from_native(String::from_utf8(bytes).map_err(|_| AdminError::Security)?)
    }
    pub(crate) fn value(&self) -> &str {
        &self.0
    }
    pub(crate) fn matches(&self, other: &str) -> bool {
        // Compare the entire fixed-size credential budget, including length.
        let a = self.0.as_bytes();
        let b = other.as_bytes();
        let mut difference = a.len() ^ b.len();
        for i in 0..2048 {
            difference |=
                usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
        }
        difference == 0
    }
}
/// Explicit native-selected endpoint; no discovery or network fallback.
#[derive(Clone)]
pub struct Endpoint {
    path: PathBuf,
}
impl Endpoint {
    /// Hold a protected ancestor before creating an endpoint directory under it.
    pub fn open_protected_ancestor(path: &Path) -> Result<File, AdminError> {
        secure_directory(path, false)
    }

    pub fn new(root: &Path) -> Result<Self, AdminError> {
        let path = root.join("integration.sock");
        Self::check_path_length(&path)?;
        let _directory = secure_root(root)?;
        Ok(Self { path })
    }

    /// Validates the final native pathname before attempting bind or connect.
    pub fn check_path_length(path: &Path) -> Result<(), AdminError> {
        // SAFETY: a zero-filled sockaddr_un is valid; only its array capacity is used.
        let address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if path.as_os_str().as_bytes().len() >= address.sun_path.len() {
            return Err(AdminError::EndpointPathLength);
        }
        Ok(())
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn bind(&self) -> Result<BoundEndpoint, AdminError> {
        let directory = secure_root(self.path.parent().ok_or(AdminError::Security)?)?;
        // Bind is exclusive. Existing sockets/files are never unlinked as stale.
        let listener = match UnixListener::bind(&self.path) {
            Ok(listener) => listener,
            Err(error) => {
                let proven_absent = match std::fs::symlink_metadata(&self.path) {
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                    Ok(_) => false,
                };
                return Err(if proven_absent {
                    error.into()
                } else {
                    AdminError::CleanupUnconfirmed
                });
            }
        };
        let meta =
            std::fs::symlink_metadata(&self.path).map_err(|_| AdminError::CleanupUnconfirmed)?;
        let mut bound = BoundEndpoint {
            listener,
            path: self.path.clone(),
            dev: meta.dev(),
            ino: meta.ino(),
            directory,
            retired: false,
        };
        let protected = (|| {
            bound.verify()?;
            std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600))?;
            if bound.verify()?.mode() & 0o077 != 0 {
                return Err(AdminError::Security);
            }
            Ok(())
        })();
        if let Err(error) = protected {
            bound.retire().map_err(|_| AdminError::CleanupUnconfirmed)?;
            return Err(error);
        }
        Ok(bound)
    }
    pub(crate) async fn connect(&self) -> Result<UnixStream, AdminError> {
        let _root = secure_root(self.path.parent().ok_or(AdminError::Security)?)?;
        let before = std::fs::symlink_metadata(&self.path)?;
        use std::os::unix::fs::FileTypeExt;
        if !before.file_type().is_socket() || before.uid() != uid() || before.mode() & 0o077 != 0 {
            return Err(AdminError::Security);
        }
        let stream = UnixStream::connect(&self.path).await?;
        check_peer(&stream)?;
        let after = std::fs::symlink_metadata(&self.path)?;
        if before.dev() != after.dev() || before.ino() != after.ino() {
            return Err(AdminError::Security);
        }
        Ok(stream)
    }
}
pub(crate) fn check_peer(stream: &UnixStream) -> Result<(), AdminError> {
    if stream.peer_cred().map_err(|_| AdminError::Security)?.uid() != uid() {
        return Err(AdminError::Security);
    }
    Ok(())
}
pub(crate) struct BoundEndpoint {
    pub listener: UnixListener,
    path: PathBuf,
    dev: u64,
    ino: u64,
    directory: File,
    retired: bool,
}
impl BoundEndpoint {
    pub(crate) async fn accept(&mut self) -> Result<UnixStream, AdminError> {
        Ok(self.listener.accept().await?.0)
    }

    fn verify(&self) -> Result<std::fs::Metadata, AdminError> {
        use std::os::unix::fs::FileTypeExt;

        let directory = secure_root(self.path.parent().ok_or(AdminError::Security)?)?;
        let current = directory.metadata()?;
        let owned = self.directory.metadata()?;
        let socket = std::fs::symlink_metadata(&self.path)?;
        if (current.dev(), current.ino()) != (owned.dev(), owned.ino())
            || (socket.dev(), socket.ino()) != (self.dev, self.ino)
            || !socket.file_type().is_socket()
            || socket.uid() != uid()
        {
            return Err(AdminError::Security);
        }
        Ok(socket)
    }

    pub(crate) async fn retire_confirmed(&mut self) -> Result<(), AdminError> {
        self.retire()
    }

    pub(crate) fn retire(&mut self) -> Result<(), AdminError> {
        if self.retired {
            return Ok(());
        }
        self.verify()?;
        // SAFETY: the directory descriptor is pinned and the fixed leaf is NUL-terminated.
        let result =
            unsafe { libc::unlinkat(self.directory.as_raw_fd(), c"integration.sock".as_ptr(), 0) };
        if result != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        self.retired = true;
        Ok(())
    }
}

impl Drop for BoundEndpoint {
    fn drop(&mut self) {
        let _ = self.retire();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        use std::os::unix::fs::DirBuilderExt;
        let root = PathBuf::from(std::env::var("HOME").unwrap())
            .join(format!(".kiki-endpoint-{}", uuid::Uuid::new_v4().simple()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        root
    }
    #[tokio::test]
    async fn cleanup_removes_only_the_socket_identity_it_created() {
        let root = root();
        let endpoint = Endpoint::new(&root).unwrap();
        let bound = endpoint.bind().unwrap();
        let retained = root.join("retained.sock");
        std::fs::rename(endpoint.path(), &retained).unwrap();
        let replacement = std::os::unix::net::UnixListener::bind(endpoint.path()).unwrap();
        drop(bound);
        assert!(endpoint.path().exists());
        drop(replacement);
        std::fs::remove_file(endpoint.path()).unwrap();
        std::fs::remove_file(retained).unwrap();
        let bound = endpoint.bind().unwrap();
        drop(bound);
        assert!(!endpoint.path().exists());
        std::fs::remove_dir(root).unwrap();
    }
}
