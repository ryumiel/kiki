use naval_aviation_core::vaicom::live_test::ExpectationsLoader;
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
fn test_binary_help_output() {
    let output = Command::new("cargo")
        .args(["run", "--bin", "vaicom-live-test", "--", "--help"])
        .output()
        .expect("Failed to execute command");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("VAICOM Live Test Utility"));
    assert!(stdout.contains("--batch"));
}
