//! Std-only test crate for the actual private production module. This does not
//! compile Tauri or execute BootstrapState's parsing/projection/persistence.
#[path = "../crates/kiki-desktop/src/bootstrap_file.rs"]
mod bootstrap_file;

#[cfg(test)]
mod tests {
    use super::bootstrap_file::read_config_text;
    use std::{
        fs, io,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "kiki-bootstrap-file-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("cannot allocate bootstrap fixture: {error}"),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn missing_path_is_absent() {
        let fixture = Fixture::new();
        assert_eq!(
            read_config_text(&fixture.path().join("missing/config.json")).unwrap(),
            None
        );
    }

    #[test]
    fn existing_text_is_preserved() {
        let fixture = Fixture::new();
        let path = fixture.path().join("config.json");
        for contents in ["", "{\"deployment_mode\":\"rio_client\"}", "text: 항공"] {
            fs::write(&path, contents).unwrap();
            assert_eq!(read_config_text(&path).unwrap(), Some(contents.to_owned()));
        }
    }

    #[test]
    fn unreadable_path_is_error() {
        let fixture = Fixture::new();
        assert!(read_config_text(fixture.path()).is_err());
    }

    #[test]
    fn invalid_utf8_is_error() {
        let fixture = Fixture::new();
        let path = fixture.path().join("config.json");
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(
            read_config_text(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_is_error() {
        let fixture = Fixture::new();
        let path = fixture.path().join("config.json");
        std::os::unix::fs::symlink(fixture.path().join("missing"), &path).unwrap();
        assert_eq!(
            read_config_text(&path).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
