use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;

#[test]
fn standalone_commands_report_core_conflict() {
    for (command, alternative) in [
        ("status", "kiki status"),
        ("recipients", "kiki recipients"),
        ("presets", "kiki status"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let n = stream.read(&mut request).unwrap();
            assert!(request[..n].starts_with(b"GET /health "));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let output = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
            .args(["vaicom", command])
            .env("CORE_HTTP_PORT", port.to_string())
            .env("CORE_BIND_ADDR", "127.0.0.1")
            .env("NO_PROXY", "127.0.0.1")
            .output()
            .unwrap();
        server.join().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{command}: {stderr}");
        assert!(
            stderr.contains(&format!(
                "The standalone `vaicom {command}` command is unavailable while Core is running."
            )),
            "{stderr}"
        );
        assert!(stderr.contains(alternative), "{stderr}");
        assert!(
            stderr.contains("Or stop the Core/launcher first"),
            "{stderr}"
        );
        assert!(stderr.contains("Core conflict"), "{stderr}");
        assert!(!stderr.contains("33492"), "{stderr}");
    }
}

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
