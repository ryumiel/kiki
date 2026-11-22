#![cfg(windows)]

use std::{
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[test]
fn shipped_binaries_select_their_expected_roles() {
    let data = tempfile::tempdir().unwrap();
    for (binary, code, diagnostic) in [
        (
            env!("CARGO_BIN_EXE_kiki-desktop"),
            2,
            "select exactly one Integration action",
        ),
        (
            env!("CARGO_BIN_EXE_kiki-integration"),
            2,
            "select exactly one Integration action",
        ),
        (
            env!("CARGO_BIN_EXE_kiki-frontend"),
            1,
            "unsupported desktop launch arguments",
        ),
    ] {
        // Conflicting actions are rejected before either role opens IPC or a window.
        let diagnostics = tempfile::NamedTempFile::new().unwrap();
        let mut child = Command::new(binary)
            .args(["--show", "--hide"])
            .env("KIKI_DATA_DIR", data.path())
            .stderr(diagnostics.reopen().unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                child
                    .kill()
                    .expect("terminate unresponsive desktop process");
                child.wait().unwrap();
                panic!("{binary} did not reject conflicting actions within 10 seconds");
            }
            thread::sleep(Duration::from_millis(10));
        };
        let stderr = std::fs::read_to_string(diagnostics.path()).unwrap();
        assert_eq!(status.code(), Some(code), "{binary}: {stderr}");
        assert!(stderr.contains(diagnostic), "{binary}: {stderr}");
    }
}
