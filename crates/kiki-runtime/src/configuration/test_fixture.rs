use tempfile::TempDir;

/// Keep Windows configuration roots under the user's profile. A freshly
/// created directory under the shared temp path still inherits its ancestry.
pub(crate) fn storage_test_directory() -> TempDir {
    #[cfg(windows)]
    {
        let appdata = std::env::var_os("APPDATA").expect("Windows user APPDATA for storage tests");
        tempfile::tempdir_in(appdata).expect("create isolated configuration test directory")
    }
    #[cfg(not(windows))]
    {
        tempfile::tempdir().expect("create isolated configuration test directory")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_test_directories_are_independent_and_cleaned_on_drop() {
        let first = storage_test_directory();
        let second = storage_test_directory();
        let first_path = first.path().to_owned();
        let second_path = second.path().to_owned();
        assert_ne!(first_path, second_path);

        drop(first);
        assert!(!first_path.exists());
        assert!(second_path.is_dir());
        drop(second);
        assert!(!second_path.exists());
    }
}
