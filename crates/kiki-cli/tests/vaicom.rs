use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn standalone_commands_report_core_conflict() {
    for (command, alternative) in [
        ("status", "kiki status"),
        ("recipients", "kiki recipients"),
        ("presets", "kiki status"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(connection) => break connection,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "health probe was not received");
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(err) => panic!("health listener failed: {err}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = [0; 1024];
            let n = stream.read(&mut request).unwrap();
            assert!(request[..n].starts_with(b"GET /health "));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let mut child = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
            .args(["vaicom", command])
            .env("CORE_HTTP_PORT", port.to_string())
            .env("CORE_BIND_ADDR", "127.0.0.1")
            .env("NO_PROXY", "127.0.0.1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("{command} did not exit");
            }
            thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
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
        assert!(!stderr.contains("cannot bind port 33492"), "{stderr}");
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
