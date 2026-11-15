use super::super::wire::{Descriptor, Identity, DESCRIPTOR_LIMIT};
use super::Failure;
use kiki_core::paths::AppPaths;
use nix::libc;
use std::ffi::{c_void, CStr, CString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use tokio::net::{UnixListener, UnixStream};
use uuid::Uuid;

const LOCK: &CStr = c".owner.lock";
const SOCKET: &CStr = c"activation.sock";
const DESCRIPTOR: &CStr = c"descriptor.json";
const OPEN_SAFE: libc::c_int = libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;

pub(super) struct Namespace {
    chain: Vec<(PathBuf, File)>,
    uid: libc::uid_t,
}

pub(super) enum Claim {
    Held(File),
    Busy,
}

pub(super) struct Captured {
    pub descriptor: Descriptor,
    descriptor_identity: Identity,
    bytes: Vec<u8>,
}

pub(super) struct OwnedPaths {
    ns: Namespace,
    lock: Option<File>,
    endpoint: Option<Identity>,
    descriptor: Option<Identity>,
    stage: Option<(CString, Identity)>,
    // A failed native operation can leave an allocation whose identity was
    // never captured. Never release custody on that uncertainty.
    unconfirmed: bool,
}

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

fn identity(metadata: &fs::Metadata) -> Identity {
    Identity::Darwin {
        dev: metadata.dev() as u32,
        ino: metadata.ino(),
    }
}

fn native(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| denied())
}

fn sys(result: libc::c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn open(parent: libc::c_int, name: &CStr, flags: libc::c_int) -> io::Result<File> {
    // SAFETY: the fd and basename remain live for this call. A returned fd
    // becomes a uniquely owned File.
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            OPEN_SAFE | flags,
            0o600 as libc::c_int,
        )
    };
    sys(fd)?;
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn absolute(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|part| matches!(part, Component::RootDir | Component::Normal(_)))
}

fn local(file: &File) -> io::Result<()> {
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the kernel fills a correctly sized statfs on success.
    sys(unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) })?;
    if unsafe { stat.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(denied());
    }
    Ok(())
}

// Use a positive Darwin file-security query. Missing files, unsupported
// security queries and indeterminate ACLs all fail closed.
fn check_acl(path: &Path, expected: &fs::Metadata) -> io::Result<()> {
    unsafe extern "C" {
        fn filesec_init() -> *mut c_void;
        fn filesec_free(value: *mut c_void);
        fn filesec_query_property(
            value: *mut c_void,
            property: libc::c_int,
            present: *mut libc::c_int,
        ) -> libc::c_int;
        fn filesec_get_property(
            value: *mut c_void,
            property: libc::c_int,
            output: *mut c_void,
        ) -> libc::c_int;
        #[cfg_attr(target_arch = "x86_64", link_name = "lstatx_np$INODE64")]
        fn lstatx_np(
            path: *const libc::c_char,
            stat: *mut libc::stat,
            security: *mut c_void,
        ) -> libc::c_int;
        fn acl_valid(acl: *mut c_void) -> libc::c_int;
        fn acl_get_entry(
            acl: *mut c_void,
            index: libc::c_int,
            entry: *mut *mut c_void,
        ) -> libc::c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_free(acl: *mut c_void) -> libc::c_int;
    }
    struct Security(*mut c_void);
    impl Drop for Security {
        fn drop(&mut self) {
            unsafe { filesec_free(self.0) };
        }
    }
    struct Acl(*mut c_void);
    impl Drop for Acl {
        fn drop(&mut self) {
            unsafe { acl_free(self.0) };
        }
    }
    const FILESEC_ACL: libc::c_int = 5;
    const ACL_EXTENDED_DENY: libc::c_int = 2;
    let path = native(path)?;
    // SAFETY: C API handles are checked and uniquely freed by their wrappers.
    // The stat buffer and property outputs have the native C types.
    unsafe {
        let security = filesec_init();
        if security.is_null() {
            return Err(denied());
        }
        let security = Security(security);
        let mut stat = MaybeUninit::<libc::stat>::uninit();
        sys(lstatx_np(path.as_ptr(), stat.as_mut_ptr(), security.0))?;
        let stat = stat.assume_init();
        if stat.st_dev as u32 != expected.dev() as u32
            || stat.st_ino != expected.ino()
            || stat.st_uid != expected.uid()
            || u32::from(stat.st_mode) != expected.mode()
            // Directory link counts change as unrelated children come and go.
            || (!expected.is_dir() && u64::from(stat.st_nlink) != expected.nlink())
        {
            return Err(denied());
        }
        let mut present = 0;
        sys(filesec_query_property(
            security.0,
            FILESEC_ACL,
            &mut present,
        ))?;
        if present == 0 {
            return Ok(());
        }
        let mut acl: *mut c_void = std::ptr::null_mut();
        sys(filesec_get_property(
            security.0,
            FILESEC_ACL,
            (&mut acl as *mut *mut c_void).cast(),
        ))?;
        if acl.is_null() || acl as usize == 1 {
            return Err(denied());
        }
        let acl = Acl(acl);
        sys(acl_valid(acl.0))?;
        for index in 0..128 {
            let mut entry = std::ptr::null_mut();
            if acl_get_entry(acl.0, index, &mut entry) != 0 {
                return if io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL) {
                    Ok(())
                } else {
                    Err(denied())
                };
            }
            let mut tag = 0;
            sys(acl_get_tag_type(entry, &mut tag))?;
            if tag != ACL_EXTENDED_DENY {
                return Err(denied());
            }
        }
    }
    Err(denied())
}

impl Namespace {
    pub fn resolve(create: bool) -> io::Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").ok_or_else(denied)?);
        if !absolute(&home) || home == Path::new("/") {
            return Err(denied());
        }
        let path = home.join("Library/Application Support/Kiki/FrontendActivation/v1");
        let root = AppPaths::resolve()?.root;
        Self::outside_data_root(&path, &root)?;
        let ns = Self::open(&path, &home, create)?;
        Self::outside_data_root(&path, &root)?;
        Ok(ns)
    }

    fn outside_data_root(path: &Path, root: &Path) -> io::Result<()> {
        if !absolute(root) || path.starts_with(root) {
            return Err(denied());
        }
        // Compare native identities as well, including symlink and volume case
        // aliases. A missing data root cannot currently contain the namespace.
        let root = match fs::metadata(root) {
            Ok(root) => root,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for ancestor in path.ancestors() {
            match fs::metadata(ancestor) {
                Ok(metadata) if identity(&metadata) == identity(&root) => return Err(denied()),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn open(path: &Path, home: &Path, create: bool) -> io::Result<Self> {
        if !absolute(path) || !path.starts_with(home) || path == home {
            return Err(denied());
        }
        let uid = unsafe { libc::geteuid() };
        let root = open(libc::AT_FDCWD, c"/", libc::O_RDONLY | libc::O_DIRECTORY)?;
        let mut chain = vec![(PathBuf::from("/"), root)];
        for part in path.components().skip(1) {
            let parent = chain.last().expect("root directory");
            let child_path = parent.0.join(part.as_os_str());
            let basename = native(Path::new(part.as_os_str()))?;
            Self::check_directory(parent, uid, false, false)?;
            let opened = open(
                parent.1.as_raw_fd(),
                &basename,
                libc::O_RDONLY | libc::O_DIRECTORY,
            );
            let child = match opened {
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        && create
                        && parent.0.starts_with(home) =>
                {
                    let result =
                        unsafe { libc::mkdirat(parent.1.as_raw_fd(), basename.as_ptr(), 0o700) };
                    if let Err(e) = sys(result) {
                        if e.kind() != io::ErrorKind::AlreadyExists {
                            return Err(e);
                        }
                    }
                    open(
                        parent.1.as_raw_fd(),
                        &basename,
                        libc::O_RDONLY | libc::O_DIRECTORY,
                    )?
                }
                other => other?,
            };
            let entry = (child_path, child);
            Self::check_directory(&entry, uid, entry.0.starts_with(home), entry.0 == path)?;
            chain.push(entry);
        }
        let ns = Self { chain, uid };
        ns.confirm_directory()?;
        Ok(ns)
    }

    fn check_directory(
        entry: &(PathBuf, File),
        uid: u32,
        owned: bool,
        private: bool,
    ) -> io::Result<()> {
        let held = entry.1.metadata()?;
        let named = fs::symlink_metadata(&entry.0)?;
        if !named.is_dir()
            || identity(&held) != identity(&named)
            || named.mode() & 0o022 != 0
            || (named.uid() != uid && (owned || named.uid() != 0))
            || (private && named.mode() & 0o077 != 0)
        {
            return Err(denied());
        }
        local(&entry.1)?;
        check_acl(&entry.0, &named)
    }

    fn confirm_directory(&self) -> io::Result<Identity> {
        for entry in &self.chain {
            Self::check_directory(
                entry,
                self.uid,
                entry.0 == self.directory().0,
                entry.0 == self.directory().0,
            )?;
        }
        Ok(identity(&self.directory().1.metadata()?))
    }

    fn directory(&self) -> &(PathBuf, File) {
        self.chain.last().expect("validated directory")
    }

    fn fd(&self) -> libc::c_int {
        self.directory().1.as_raw_fd()
    }

    fn path(&self, leaf: &CStr) -> PathBuf {
        self.directory()
            .0
            .join(std::ffi::OsStr::from_bytes(leaf.to_bytes()))
    }

    pub fn socket_path(&self) -> PathBuf {
        self.path(SOCKET)
    }

    fn validate_path(&self, leaf: &CStr, socket: bool) -> io::Result<fs::Metadata> {
        let path = self.path(leaf);
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.uid() != self.uid
            || metadata.nlink() != 1
            || if socket {
                !metadata.file_type().is_socket()
            } else {
                !metadata.is_file() || metadata.mode() & 0o077 != 0
            }
        {
            return Err(denied());
        }
        check_acl(&path, &metadata)?;
        Ok(metadata)
    }

    fn check_file(&self, leaf: &CStr, file: &File) -> io::Result<Identity> {
        let expected = identity(&file.metadata()?);
        if identity(&self.validate_path(leaf, false)?) != expected {
            return Err(denied());
        }
        Ok(expected)
    }

    pub fn claim(&self, create: bool) -> io::Result<Claim> {
        self.confirm_directory()?;
        let flags = libc::O_RDWR | if create { libc::O_CREAT } else { 0 };
        let file = match open(self.fd(), LOCK, flags) {
            Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
                // Darwin can return ENOENT from O_CREAT when another cold
                // launcher is publishing the same lock name.
                self.confirm_directory()?;
                open(self.fd(), LOCK, libc::O_RDWR)?
            }
            result => result?,
        };
        self.check_file(LOCK, &file)?;
        let result = sys(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) });
        self.confirm_directory()?;
        self.check_file(LOCK, &file)?;
        match result {
            Ok(()) => Ok(Claim::Held(file)),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(Claim::Busy),
            Err(e) => Err(e),
        }
    }

    pub fn capture(&self) -> io::Result<Captured> {
        let directory = self.confirm_directory()?;
        let file = open(self.fd(), DESCRIPTOR, libc::O_RDONLY)?;
        let descriptor_identity = self.check_file(DESCRIPTOR, &file)?;
        let mut bytes = Vec::new();
        (&file)
            .take((DESCRIPTOR_LIMIT + 1) as u64)
            .read_to_end(&mut bytes)?;
        let descriptor = Descriptor::decode(&bytes).ok_or(io::ErrorKind::InvalidData)?;
        // A published descriptor without its endpoint is inconsistent.
        let endpoint = self.validate_path(SOCKET, true).map_err(|_| denied())?;
        if descriptor.directory_identity != directory
            || descriptor.endpoint_identity != identity(&endpoint)
            || self.check_file(DESCRIPTOR, &file)? != descriptor_identity
        {
            return Err(denied());
        }
        Ok(Captured {
            descriptor,
            descriptor_identity,
            bytes,
        })
    }

    pub fn confirm(&self, captured: &Captured) -> io::Result<()> {
        let current = self.capture()?;
        if current.descriptor_identity != captured.descriptor_identity
            || current.bytes != captured.bytes
        {
            return Err(denied());
        }
        Ok(())
    }

    pub fn check_peer(&self, stream: &UnixStream) -> io::Result<()> {
        if same_user(stream) {
            Ok(())
        } else {
            Err(denied())
        }
    }

    pub fn remove_captured(&self, lock: &File, capture: &Captured) -> io::Result<()> {
        self.remove(lock, SOCKET, true, capture.descriptor.endpoint_identity)?;
        self.remove(lock, DESCRIPTOR, false, capture.descriptor_identity)
    }

    fn remove(&self, lock: &File, leaf: &CStr, socket: bool, expected: Identity) -> io::Result<()> {
        self.confirm_directory()?;
        self.check_file(LOCK, lock)?;
        if identity(&self.validate_path(leaf, socket)?) != expected {
            return Err(denied());
        }
        let mut stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: the directory fd and basename remain live, and the kernel
        // fills a native stat buffer on success without following a symlink.
        sys(unsafe {
            libc::fstatat(
                self.fd(),
                leaf.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        let stat = unsafe { stat.assume_init() };
        let bound = Identity::Darwin {
            dev: stat.st_dev as u32,
            ino: stat.st_ino,
        };
        if bound != expected {
            return Err(denied());
        }
        // SAFETY: deletion is relative to the validated, still-open directory.
        sys(unsafe { libc::unlinkat(self.fd(), leaf.as_ptr(), 0) })
    }
}

pub(super) fn same_user(stream: &UnixStream) -> bool {
    stream
        .peer_cred()
        .is_ok_and(|peer| peer.uid() == unsafe { libc::geteuid() })
}

impl OwnedPaths {
    pub fn publish(ns: Namespace, lock: File) -> Result<(Self, UnixListener, Descriptor), Failure> {
        let mut owned = Self {
            ns,
            lock: Some(lock),
            endpoint: None,
            descriptor: None,
            stage: None,
            unconfirmed: false,
        };
        match owned.start() {
            Ok((listener, descriptor)) => Ok((owned, listener, descriptor)),
            Err(_) if owned.cleanup().is_err() => Err(Failure::CleanupUnconfirmed),
            Err(error) => {
                log::debug!(
                    "Frontend activation publication refused ({:?})",
                    error.raw_os_error()
                );
                Err(Failure::Custody)
            }
        }
    }

    fn start(&mut self) -> io::Result<(UnixListener, Descriptor)> {
        let directory = self.ns.confirm_directory()?;
        for leaf in [DESCRIPTOR, SOCKET] {
            match fs::symlink_metadata(self.ns.path(leaf)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(denied()),
            }
        }
        let listener = match std::os::unix::net::UnixListener::bind(self.ns.socket_path()) {
            Ok(listener) => listener,
            Err(error) => {
                // The bind/listen sequence may have left a name before
                // reporting failure. Release the lock only if it is absent.
                self.unconfirmed = self.ns.confirm_directory().is_err()
                    || !matches!(
                        fs::symlink_metadata(self.ns.socket_path()),
                        Err(e) if e.kind() == io::ErrorKind::NotFound
                    );
                return Err(error);
            }
        };
        self.unconfirmed = true;
        if self.ns.confirm_directory()? != directory {
            return Err(denied());
        }
        let endpoint = identity(&self.ns.validate_path(SOCKET, true)?);
        self.endpoint = Some(endpoint);
        self.unconfirmed = false;
        listener.set_nonblocking(true)?;
        let listener = UnixListener::from_std(listener)?;
        let descriptor = Descriptor::new(directory, endpoint);
        let stage = CString::new(format!(".descriptor-{}", Uuid::new_v4())).expect("UUID basename");
        let mut file = open(
            self.ns.fd(),
            &stage,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
        )?;
        self.unconfirmed = true;
        let id = self.ns.check_file(&stage, &file)?;
        self.stage = Some((stage, id));
        self.unconfirmed = false;
        serde_json::to_writer(&mut file, &descriptor)?;
        file.flush()?;
        self.ns.confirm_directory()?;
        self.ns
            .check_file(LOCK, self.lock.as_ref().expect("held lock"))?;
        if identity(&self.ns.validate_path(SOCKET, true)?) != endpoint {
            return Err(denied());
        }
        let (stage, _) = self.stage.as_ref().expect("captured stage");
        // SAFETY: both basenames are relative to the protected live fd.
        sys(unsafe {
            libc::renameatx_np(
                self.ns.fd(),
                stage.as_ptr(),
                self.ns.fd(),
                DESCRIPTOR.as_ptr(),
                libc::RENAME_EXCL,
            )
        })?;
        self.stage = None;
        self.descriptor = Some(id);
        if self.ns.capture()?.descriptor_identity != id {
            return Err(denied());
        }
        Ok((listener, descriptor))
    }

    pub fn cleanup(&mut self) -> io::Result<()> {
        let lock = self.lock.as_ref().expect("held lock");
        // Attempt each proven allocation even when another path has changed.
        let mut clean = !self.unconfirmed;
        if let Some(endpoint) = self.endpoint.take() {
            clean &= self.ns.remove(lock, SOCKET, true, endpoint).is_ok();
        }
        if let Some(descriptor) = self.descriptor.take() {
            clean &= self.ns.remove(lock, DESCRIPTOR, false, descriptor).is_ok();
        }
        if let Some((stage, id)) = self.stage.take() {
            clean &= self.ns.remove(lock, &stage, false, id).is_ok();
        }
        if clean {
            self.lock.take();
            Ok(())
        } else {
            Err(denied())
        }
    }
}

impl Drop for OwnedPaths {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            // Quarantine until process exit when orderly cleanup was not
            // proven, including a dropped or cancelled shutdown.
            std::mem::forget(lock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_acl_binding_survives_child_creation() {
        let dir = tempfile::tempdir().unwrap();
        let observed = fs::symlink_metadata(dir.path()).unwrap();
        fs::create_dir(dir.path().join("child")).unwrap();
        check_acl(dir.path(), &observed).unwrap();
    }
}
