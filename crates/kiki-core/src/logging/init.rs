use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

/// Initialize the logging backend for the application.
///
/// Respects `RUST_LOG` env var for filtering. Defaults to `info` level.
/// Format: `TIMESTAMP [LEVEL] [module::path] message`
///
/// Called once by each binary entry point (Tauri launcher, headless CLI).
pub fn init_logging() {
    let mut logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    let open_error =
        crate::paths::AppPaths::log_directory_override().and_then(|dir| match create_log(&dir) {
            Ok(file) => {
                logger.target(env_logger::Target::Pipe(Box::new(DiagnosticOutput(file))));
                None
            }
            Err(error) => Some((dir, error)),
        });
    logger
        .format(|buf, record| {
            let ts = buf.timestamp_seconds();
            writeln!(
                buf,
                "{} [{}] [{}] {}",
                ts,
                record.level(),
                record.module_path().unwrap_or("unknown"),
                record.args()
            )
        })
        .init();
    if let Some((dir, error)) = open_error {
        log::warn!("Could not open the Kiki diagnostic log in {dir:?}: {error}");
    }
}

fn create_log(dir: &Path) -> io::Result<File> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        use crate::{
            configuration_storage::{IdentityRecord, IdentityRecordRead, IdentityRoot},
            paths::{AppPaths, SettingsApp},
        };

        let paths = AppPaths::resolve()?;
        let root = paths.protected_settings_root(SettingsApp::Integration)?;
        ensure_log_destination(dir, root, || {
            let Some(protected) = IdentityRoot::inspect(root).map_err(io::Error::other)? else {
                return Ok(false);
            };
            let marker = protected
                .read(IdentityRecord::Marker)
                .map_err(io::Error::other)?;
            let IdentityRecordRead::Bytes(marker) = marker else {
                return Ok(false);
            };
            Ok(serde_json::from_slice::<serde_json::Value>(&marker)
                .ok()
                .is_some_and(|marker| marker["state"].as_str() == Some("committed")))
        })?;
    }
    fs::create_dir_all(dir)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(format!("kiki-{}.log", uuid::Uuid::new_v4())))
}

#[cfg(any(windows, target_os = "macos", test))]
fn ensure_log_destination(
    dir: &Path,
    protected_root: &Path,
    initialized: impl FnOnce() -> io::Result<bool>,
) -> io::Result<()> {
    let dir = prospective_directory(dir)?;
    let root = prospective_directory(protected_root)?;
    if overlaps_protected_root(&dir, &root)? && !initialized()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "diagnostic output overlaps the Integration directory before identity initialization",
        ));
    }
    Ok(())
}

#[cfg(all(not(target_os = "macos"), any(windows, test)))]
fn overlaps_protected_root(
    dir: &ProspectiveDirectory,
    root: &ProspectiveDirectory,
) -> io::Result<bool> {
    starts_with_directory(
        &dir.existing.join(&dir.unresolved),
        &root.existing.join(&root.unresolved),
        false,
    )
}

#[cfg(target_os = "macos")]
fn overlaps_protected_root(
    dir: &ProspectiveDirectory,
    root: &ProspectiveDirectory,
) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let protected = fs::metadata(&root.existing)?;
    for ancestor in dir.existing.ancestors() {
        let actual = fs::metadata(ancestor)?;
        if (actual.dev(), actual.ino()) != (protected.dev(), protected.ino()) {
            continue;
        }
        if root.unresolved.as_os_str().is_empty() {
            return Ok(true);
        }
        let suffix = dir
            .existing
            .strip_prefix(ancestor)
            .map_err(io::Error::other)?;
        return starts_with_directory(
            &suffix.join(&dir.unresolved),
            &root.unresolved,
            darwin_case_sensitive(ancestor)?,
        );
    }
    Ok(false)
}

#[cfg(any(windows, target_os = "macos", test))]
fn starts_with_directory(dir: &Path, root: &Path, case_sensitive: bool) -> io::Result<bool> {
    if dir.components().count() < root.components().count() {
        return Ok(false);
    }
    for (left, right) in dir.components().zip(root.components()) {
        if !same_directory_name(left.as_os_str(), right.as_os_str(), case_sensitive)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(target_os = "macos")]
fn darwin_case_sensitive(ancestor: &Path) -> io::Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let path = CString::new(ancestor.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: the NUL-terminated path remains live for the filesystem query.
    // Unknown case behavior retains the conservative case-insensitive comparison.
    Ok(unsafe { libc::pathconf(path.as_ptr(), libc::_PC_CASE_SENSITIVE) } > 0)
}

#[cfg(any(windows, target_os = "macos", test))]
fn same_directory_name(
    left: &std::ffi::OsStr,
    right: &std::ffi::OsStr,
    case_sensitive: bool,
) -> io::Result<bool> {
    if left == right {
        return Ok(true);
    }
    let (Some(left), Some(right)) = (left.to_str(), right.to_str()) else {
        return Ok(false);
    };
    #[cfg(target_os = "macos")]
    {
        darwin_names_match(left, right, case_sensitive)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(!case_sensitive && left.to_lowercase() == right.to_lowercase())
    }
}

#[cfg(target_os = "macos")]
fn darwin_names_match(left: &str, right: &str, case_sensitive: bool) -> io::Result<bool> {
    use std::{ffi::c_void, ptr};

    type Reference = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    const CASE_INSENSITIVE: usize = 1;
    const NONLITERAL: usize = 16;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            allocator: Reference,
            bytes: *const u8,
            count: isize,
            encoding: u32,
            external_representation: u8,
        ) -> Reference;
        fn CFStringCompare(left: Reference, right: Reference, options: usize) -> isize;
        fn CFRelease(value: Reference);
    }

    struct Name(Reference);
    impl Name {
        fn new(value: &str) -> io::Result<Self> {
            let len = isize::try_from(value.len()).map_err(io::Error::other)?;
            // SAFETY: CoreFoundation copies the live UTF-8 bytes into a retained string.
            let name =
                unsafe { CFStringCreateWithBytes(ptr::null(), value.as_ptr(), len, UTF8, 0) };
            if name.is_null() {
                return Err(io::Error::other(
                    "could not compare diagnostic directory names",
                ));
            }
            Ok(Self(name))
        }
    }
    impl Drop for Name {
        fn drop(&mut self) {
            // SAFETY: Name owns one retained reference.
            unsafe { CFRelease(self.0) }
        }
    }

    if left.is_ascii() && right.is_ascii() {
        return Ok(left == right || (!case_sensitive && left.eq_ignore_ascii_case(right)));
    }
    let left = Name::new(left)?;
    let right = Name::new(right)?;
    let options = NONLITERAL | if case_sensitive { 0 } else { CASE_INSENSITIVE };
    // SAFETY: both retained strings remain live. Nonliteral comparison accounts
    // for canonically equivalent Unicode names even when the directory is absent.
    Ok(unsafe { CFStringCompare(left.0, right.0, options) } == 0)
}

#[cfg(any(windows, target_os = "macos", test))]
struct ProspectiveDirectory {
    existing: std::path::PathBuf,
    unresolved: std::path::PathBuf,
}

#[cfg(any(windows, target_os = "macos", test))]
fn prospective_directory(path: &Path) -> io::Result<ProspectiveDirectory> {
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        match fs::canonicalize(ancestor) {
            Ok(directory) => {
                let suffix = absolute.strip_prefix(ancestor).map_err(io::Error::other)?;
                if suffix
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "cannot resolve a destination through a missing parent",
                    ));
                }
                return Ok(ProspectiveDirectory {
                    existing: directory,
                    unresolved: suffix.to_path_buf(),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "cannot resolve an existing output ancestor",
    ))
}

struct DiagnosticOutput(File);

impl Write for DiagnosticOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = io::stderr().write_all(bytes);
        self.0.write_all(bytes)?;
        result.map(|()| bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = io::stderr().flush();
        self.0.flush()?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::ensure_log_destination;
    use std::io;

    #[test]
    fn logs_cannot_populate_a_missing_protected_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("integration");
        let logs = root.join("logs");
        let error = ensure_log_destination(&logs, &root, || Ok(false)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!root.exists());
        ensure_log_destination(&root, &root, || Ok(false)).unwrap_err();
        ensure_log_destination(&logs, &root, || Ok(true)).unwrap();
        ensure_log_destination(&temp.path().join("diagnostics"), &root, || {
            panic!("external output must not inspect Integration storage")
        })
        .unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn logs_reject_equivalent_unicode_names_for_a_missing_protected_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("intégration");
        let alias = temp.path().join("inte\u{301}gration");
        let error = ensure_log_destination(&alias.join("logs"), &root, || Ok(false)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!root.exists());
        assert!(!alias.exists());
        ensure_log_destination(&temp.path().join("diagnóstics"), &root, || {
            panic!("external output must not inspect Integration storage")
        })
        .unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn darwin_name_comparison_respects_the_volume_case_rule() {
        let protected = "Intégration";
        let same_case = "Inte\u{301}gration";
        let different_case = "inte\u{301}gration";
        assert!(super::darwin_names_match(protected, same_case, true).unwrap());
        assert!(!super::darwin_names_match(protected, different_case, true).unwrap());
        assert!(super::darwin_names_match(protected, different_case, false).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn logs_follow_an_existing_alias_for_the_overlap_decision_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("integration");
        std::fs::create_dir(&root).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let error = ensure_log_destination(&alias.join("logs"), &root, || Ok(false)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(!root.join("logs").exists());
    }
}
