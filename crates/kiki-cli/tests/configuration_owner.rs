//! Actual CLI process admission shares the runtime owner's storage boundary.
use kiki_runtime::configuration::{
    ConfigurationDocument, ConfigurationOwner, ConfigurationResource,
};
use std::process::Command;

#[path = "support/configuration.rs"]
mod configuration_test_fixture;

use configuration_test_fixture::storage_test_directory;

#[test]
fn cli_offline_commit_contention_and_live_refusal() {
    let root = storage_test_directory();
    let run = |offline: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiki-cli"));
        command
            .env("KIKI_DATA_DIR", root.path().canonicalize().unwrap())
            .args(["config", "set"]);
        if offline {
            command.arg("--offline");
        }
        command.args(["audio.rio-volume", "0.4"]).output().unwrap()
    };
    let saved = run(true);
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    assert!(String::from_utf8_lossy(&saved.stdout)
        .contains("Saved audio.rio-volume; application: restart_required"));
    let path = root.path().join("config/settings.json");
    let bytes = std::fs::read(&path).unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
    let ConfigurationDocument::RuntimeSettings(settings) = snapshot.document else {
        panic!("settings expected")
    };
    assert_eq!(settings.audio.rio_volume, 0.4);
    assert!(
        !run(true).status.success(),
        "offline CLI must not bypass a live owner"
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    drop(owner);
    assert!(
        !run(false).status.success(),
        "live CLI must not silently switch to offline writes"
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn persisted_cli_reads_during_writer_custody_and_keeps_env_independent() {
    let root = storage_test_directory();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(config.join(".env"), "XAI_API_KEY=private-value\n").unwrap();
    let owner = ConfigurationOwner::open(root.path()).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
            .env("KIKI_DATA_DIR", root.path().canonicalize().unwrap())
            .args(args)
            .output()
            .unwrap()
    };
    let missing = run(&["config", "get", "audio.rio-volume"]);
    assert!(
        missing.status.success(),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
    assert!(String::from_utf8_lossy(&missing.stderr).contains("defaults"));
    let legacy = br#"{"version":2,"audio":{"input_volume":0.6,"output_volume":0.8},"ptt":{"enabled":true},"dcs":{"auto_detect":true},"services":{"auto_start":true,"start_on_boot":false}}"#;
    std::fs::write(config.join("settings.json"), legacy).unwrap();
    for args in [
        &["config", "get", "audio.input-volume"][..],
        &["config", "list"],
    ] {
        let output = run(args);
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.contains("has ended"), "{diagnostic}");
        assert!(diagnostic.contains("initialization"), "{diagnostic}");
        if args[1] == "get" {
            assert!(!output.status.success());
        } else {
            assert!(String::from_utf8_lossy(&output.stdout).contains("(unavailable)"));
        }
    }
    assert_eq!(std::fs::read(config.join("settings.json")).unwrap(), legacy);
    let mut current: serde_json::Value = serde_json::from_slice(legacy).unwrap();
    current["version"] = 3.into();
    let current = serde_json::to_vec(&current).unwrap();
    std::fs::write(config.join("settings.json"), &current).unwrap();
    let read = run(&["config", "get", "audio.input-volume"]);
    assert!(
        read.status.success(),
        "{}",
        String::from_utf8_lossy(&read.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&read.stdout).trim(), "0.6");
    let valid_list = run(&["config", "list"]);
    assert!(valid_list.status.success());
    let list_text = String::from_utf8_lossy(&valid_list.stdout);
    let row = list_text
        .lines()
        .find(|line| line.starts_with("audio.input-volume "))
        .unwrap();
    assert_eq!(row.split_whitespace().last(), Some("0.6"));
    assert_eq!(
        std::fs::read(config.join("settings.json")).unwrap(),
        current
    );
    assert!(!config.join("settings.legacy-recovery.json").exists());
    std::fs::write(config.join("settings.json"), b"invalid").unwrap();
    let list = run(&["config", "list"]);
    assert!(list.status.success());
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(stdout.contains("(unavailable)"));
    assert!(stdout.contains("(configured)"));
    assert!(!stdout.contains("private-value"));
    let failed = run(&["config", "get", "audio.rio-volume"]);
    assert!(!failed.status.success());
    let diagnostic = String::from_utf8_lossy(&failed.stderr);
    assert!(diagnostic.contains("persisted settings unavailable"));
    assert!(!diagnostic.contains("rejected edit"));
    assert!(!diagnostic.contains("invalid"));
    let mut newer: serde_json::Value = serde_json::from_slice(legacy).unwrap();
    newer["version"] = 999.into();
    std::fs::write(
        config.join("settings.json"),
        serde_json::to_vec(&newer).unwrap(),
    )
    .unwrap();
    let newer = run(&["config", "get", "audio.rio-volume"]);
    assert!(!newer.status.success());
    assert!(String::from_utf8_lossy(&newer.stderr).contains("persisted settings unavailable"));
    assert_eq!(
        std::fs::read(config.join(".env")).unwrap(),
        b"XAI_API_KEY=private-value\n"
    );
    drop(owner);
}

#[test]
fn startup_and_offline_edits_refuse_unsupported_corrupt_or_pending_settings() {
    let root = storage_test_directory();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    let authority = config.join("settings.json");
    let recovery = config.join("settings.legacy-recovery.json");
    // A regression that gets as far as listener startup must fail promptly.
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port();
    for (input, diagnostic) in [
        (Some(r#"{"version":1}"#), "initialization"),
        (Some(r#"{"version":2}"#), "initialization"),
        (Some("{}"), "initialization"),
        (Some("{broken"), "invalid_request"),
        (None, "recovery_required"),
    ] {
        let path = if let Some(input) = input {
            std::fs::write(&authority, input).unwrap();
            &authority
        } else {
            std::fs::remove_file(&authority).unwrap();
            std::fs::write(&recovery, b"{}").unwrap();
            &recovery
        };
        let bytes = std::fs::read(path).unwrap();
        for args in [
            &[][..],
            &["config", "set", "--offline", "audio.rio-volume", "0.4"],
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
                .env("KIKI_DATA_DIR", root.path().canonicalize().unwrap())
                .env("CORE_BIND_ADDR", "127.0.0.1")
                .env("CORE_HTTP_PORT", port.to_string())
                .args(args)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success());
            assert!(stderr.contains(diagnostic), "{args:?}: {stderr}");
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            assert_eq!(authority.exists(), input.is_some());
            assert_eq!(recovery.exists(), input.is_none());
        }
    }
}

#[test]
fn persisted_cli_missing_root_is_pure() {
    let temp = storage_test_directory();
    let root = temp.path().canonicalize().unwrap().join("missing");
    let output = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
        .env("KIKI_DATA_DIR", &root)
        .args(["config", "get", "audio.rio-volume"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!root.exists());
}

#[cfg(unix)]
#[test]
fn fifo_settings_is_rejected_promptly() {
    use std::time::{Duration, Instant};
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    std::fs::create_dir(&config).unwrap();
    let path = config.join("settings.json");
    assert!(Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
        .env("KIKI_DATA_DIR", root.path().canonicalize().unwrap())
        .args(["config", "get", "audio.rio-volume"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(!status.success());
            break;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("FIFO read blocked");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!config.join("settings.legacy-recovery.json").exists());
    use std::os::unix::fs::FileTypeExt;
    assert!(std::fs::symlink_metadata(path)
        .unwrap()
        .file_type()
        .is_fifo());
}
