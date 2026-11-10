//! Actual CLI process admission shares the runtime owner's storage boundary.
use kiki_runtime::configuration::{
    ConfigurationDocument, ConfigurationOwner, ConfigurationResource,
};
use std::process::Command;

#[test]
fn cli_offline_commit_contention_and_live_refusal() {
    let root = tempfile::tempdir().unwrap();
    let run = |offline: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kiki-cli"));
        command
            .env("KIKI_DATA_DIR", root.path())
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
