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
    let overlaps_root = dir.components().count() >= root.components().count()
        && dir
            .components()
            .zip(root.components())
            .all(|(left, right)| {
                left == right
                    || matches!(
                        (left.as_os_str().to_str(), right.as_os_str().to_str()),
                        (Some(left), Some(right)) if left.to_lowercase() == right.to_lowercase()
                    )
            });
    if overlaps_root && !initialized()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "diagnostic output overlaps the Integration directory before identity initialization",
        ));
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos", test))]
fn prospective_directory(path: &Path) -> io::Result<std::path::PathBuf> {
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
                return Ok(directory.join(suffix));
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
