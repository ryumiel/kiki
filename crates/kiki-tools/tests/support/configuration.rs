pub(crate) fn storage_test_directory() -> tempfile::TempDir {
    #[cfg(windows)]
    {
        // The configuration guard also checks the root's ancestors.
        let appdata = std::env::var_os("APPDATA").expect("Windows user APPDATA for storage tests");
        tempfile::tempdir_in(appdata).expect("create isolated configuration test directory")
    }
    #[cfg(not(windows))]
    {
        tempfile::tempdir().expect("create isolated configuration test directory")
    }
}
