use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::thread;

fn read_request(stream: &mut TcpStream) -> (String, serde_json::Value) {
    let mut request = Vec::new();
    let mut buf = [0; 4096];
    let end = loop {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0);
        request.extend_from_slice(&buf[..n]);
        if let Some(index) = request.windows(4).position(|v| v == b"\r\n\r\n") {
            break index + 4;
        }
    };
    let headers = String::from_utf8(request[..end].to_vec()).unwrap();
    let length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    while request.len() - end < length {
        let n = stream.read(&mut buf).unwrap();
        assert!(n > 0);
        request.extend_from_slice(&buf[..n]);
    }
    let body = if length == 0 {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&request[end..end + length]).unwrap()
    };
    (headers, body)
}

fn reply(stream: &mut TcpStream, body: &str) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[test]
fn monitor_displays_stream_telemetry() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (headers, _) = read_request(&mut stream);
        assert!(headers.starts_with("GET /v1/stream?subscribe=telemetry "));
        assert!(headers
            .to_lowercase()
            .contains("authorization: bearer test-token"));
        let frame: serde_json::Value = serde_json::from_str(include_str!(
            "../../../contracts/fixtures/stream-frame-telemetry.json"
        ))
        .unwrap();
        let body = format!(
            "event: telemetry\ndata: {frame}\n\nevent: telemetry\ndata: {{\"payload\":{{}}}}\n\n"
        );
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    });
    let output = Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
        .env("KIKI_IPC_TOKEN", "test-token")
        .env("NO_PROXY", "127.0.0.1")
        .args(["--port", &port.to_string(), "monitor"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Airspeed: 350kt | Alt: 15000ft | AoA: 8.5deg | Phase: Enroute"),
        "{stdout}"
    );
    assert!(stdout.contains("Airspeed: ? | Alt: ? | AoA: ? | Phase: ?"));
}

#[test]
fn cli_lists_and_calls_tools_from_running_core() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        for i in 0..3 {
            let (mut stream, _) = listener.accept().unwrap();
            let (headers, body) = read_request(&mut stream);
            assert!(headers
                .to_lowercase()
                .contains("authorization: bearer test-token"));
            if i < 2 {
                assert!(headers.starts_with("GET /v1/tools "));
                reply(
                    &mut stream,
                    r#"{"tools":[{"id":"query_f14_display_status","readOnly":true}],"binding":{"generation":1}}"#,
                );
            } else {
                assert!(headers.starts_with("POST /v1/tools/call "));
                assert_eq!(
                    body,
                    serde_json::json!({"name":"query_f14_display_status","arguments":{},"binding":{"generation":1}})
                );
                reply(&mut stream, r#"{"tid":{"status":"available"}}"#);
            }
        }
    });
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kiki-cli"))
            .env("KIKI_IPC_TOKEN", "test-token")
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env("NO_PROXY", "")
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(args)
            .output()
            .unwrap()
    };
    let list = run(&["tool", "list"]);
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stderr)
    );
    let list: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(list["tools"][0]["id"], "query_f14_display_status");
    let call = run(&["tool", "call", "query_f14_display_status"]);
    assert!(
        call.status.success(),
        "{}",
        String::from_utf8_lossy(&call.stderr)
    );
    let call: serde_json::Value = serde_json::from_slice(&call.stdout).unwrap();
    assert_eq!(call["tid"]["status"], "available");
    server.join().unwrap();
}
