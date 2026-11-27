use std::process::Command;

#[test]
fn unsupported_direct_intents_report_failure() {
    let catalog = std::env::current_dir()
        .expect("test package directory")
        .join("../../contracts/intents");
    for intent in [
        "COMMS.CARRIER_BOLTER",
        "COMMS.CARRIER_WAVEOFF",
        "COMMS.CARRIER_DECLARE_EMERGENCY",
        "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
    ] {
        for extra in [
            vec![],
            vec!["--unit-id", "42"],
            vec!["--recipient", "Stennis"],
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
                .args(["vaicom", "send-intent", intent])
                .args(&extra)
                .env("INTENT_DEFINITIONS_DIR", &catalog)
                .output()
                .expect("run unsupported command offline");
            assert!(!output.status.success(), "{intent} {extra:?}");
            assert!(String::from_utf8_lossy(&output.stderr).contains("NOT_IMPLEMENTED"));
            assert!(!String::from_utf8_lossy(&output.stdout).contains("Sent"));
        }
    }
}
