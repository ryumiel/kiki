use kiki_tools::live_test::expectations::ExpectationsLoader;
use std::fs;
use std::process::Command;

#[test]
fn test_expectations_loader_integration() {
    let yaml = r#"
metadata:
  name: "Integration Test"
expected_theatre: "Caucasus"
expected_player_callsign: "Enfield 1-1"
expected_recipients: ["Texaco"]
expected_radio_freq: 265.0
command_tests:
  - name: "Refuel Request"
    intent: "COMMS.TANKER_REQUEST_REFUEL"
    recipient: "Texaco"
    expected_result: "Executed"
"#;
    let expectations = ExpectationsLoader::load_from_str(yaml).expect("Should load valid YAML");
    assert_eq!(expectations.metadata.name, "Integration Test");
    assert_eq!(expectations.expected_theatre, "Caucasus");
    assert_eq!(expectations.command_tests.len(), 1);
}

#[test]
fn test_expectations_loader_from_file() {
    let yaml = r#"
metadata:
  name: "File Load Test"
expected_theatre: "Nevada"
expected_player_callsign: "Springfield 1-1"
expected_recipients: ["Nellis"]
expected_radio_freq: 251.0
command_tests: []
"#;
    let file_path = "integration_test_expectations.yaml";
    fs::write(file_path, yaml).expect("Should write test file");

    let result = ExpectationsLoader::load_from_file(file_path);
    let _ = fs::remove_file(file_path);

    let expectations = result.expect("Should load from file");
    assert_eq!(expectations.metadata.name, "File Load Test");
    assert_eq!(expectations.expected_theatre, "Nevada");
}

#[test]
fn unsupported_direct_intents_report_failure_in_both_clis() {
    let catalog = std::env::current_dir()
        .expect("test package directory")
        .join("../../contracts/intents");
    for intent in [
        "COMMS.CARRIER_BOLTER",
        "COMMS.CARRIER_WAVEOFF",
        "COMMS.CARRIER_DECLARE_EMERGENCY",
        "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
    ] {
        for (binary, args) in [
            (
                env!("CARGO_BIN_EXE_kiki-cli"),
                vec!["vaicom", "send-intent", intent],
            ),
            (
                env!("CARGO_BIN_EXE_kiki-cli"),
                vec!["vaicom", "send-intent", intent, "--unit-id", "42"],
            ),
            (
                env!("CARGO_BIN_EXE_kiki-cli"),
                vec!["vaicom", "send-intent", intent, "--recipient", "Stennis"],
            ),
            (
                env!("CARGO_BIN_EXE_vaicom-live-test"),
                vec!["--send-intent", intent],
            ),
        ] {
            let output = Command::new(binary)
                .args(args)
                .env("INTENT_DEFINITIONS_DIR", &catalog)
                .output()
                .expect("run unsupported command offline");
            assert!(!output.status.success(), "{binary}: {intent}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("NOT_IMPLEMENTED"));
            assert!(!String::from_utf8_lossy(&output.stdout).contains("Sent"));
        }
    }
}

#[test]
fn test_binary_help_output() {
    let output = Command::new(env!("CARGO_BIN_EXE_vaicom-live-test"))
        .arg("--help")
        .output()
        .expect("Failed to execute command");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("VAICOM Live Test Utility"));
    assert!(stdout.contains("--batch"));
}
