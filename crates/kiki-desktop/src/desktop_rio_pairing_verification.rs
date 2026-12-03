use super::*;
use serde::Deserialize;
use std::io::{BufRead, Read, Write};

#[derive(Deserialize)]
struct Request {
    role: String,
    installation: String,
    address: SocketAddr,
    action: String,
    code: Option<String>,
}

// The controller launches a fresh process for every operation and passes
// synthetic invitation data on stdin.
#[test]
#[ignore = "run as a child of TestMacOSPairingVerification"]
fn pairing_worker() {
    let mut input = Zeroizing::new(Vec::new());
    io::stdin()
        .lock()
        .take(4096)
        .read_until(b'\n', &mut input)
        .expect("read fixture request");
    let request: Request = serde_json::from_slice(&input).expect("valid fixture request");
    let code = request.code.map(Zeroizing::new);
    assert!(request.address.ip().is_loopback());
    assert!(matches!(
        request.installation.as_str(),
        "desktop-first" | "desktop-second"
    ));
    let role = match request.role.as_str() {
        "frontend" => AppProfile::Frontend,
        "integration" => AppProfile::Integration,
        _ => panic!("unknown desktop fixture role"),
    };

    if request.action == "reject-store" {
        assert!(matches!(
            platform::fixture::root(),
            Err(PairingError::Storage)
        ));
        let folder = std::env::current_dir().expect("fixture probe directory");
        assert!(folder.ends_with("reject-probe"));
        assert_eq!(
            folder.parent().and_then(Path::parent),
            Some(Path::new("/private/tmp"))
        );
        platform::fixture::check_directory(&folder).expect("private fixture probe directory");
        assert!(matches!(
            Profile::open(&folder, role, true),
            Err(PairingError::Storage)
        ));
        assert_eq!(
            fs::read_dir(folder).expect("inspect fixture probe").count(),
            0
        );
        return;
    }
    let folder = platform::fixture::root()
        .expect("valid private fixture root")
        .join(&request.installation);
    if request.action == "enroll" {
        enroll_profile(
            &folder,
            role,
            request.address,
            code.as_deref().expect("invitation for enrollment"),
            &request.installation,
        )
        .expect("desktop fixture enrollment");
        return;
    }
    assert!(code.is_none());

    // Read the stored destination as the desktop's saved-pairing command does.
    let profile = Profile::open(&folder, role, false).expect("reopen desktop installation");
    let saved = profile.load().expect("read desktop record");
    if request.action == "empty" {
        assert!(saved.is_none());
        return;
    }
    let active = saved
        .and_then(|record| record.active)
        .expect("active pairing");
    let address: SocketAddr = active.address.parse().expect("saved fixture address");
    assert_eq!(address, request.address);
    let connected = match role {
        AppProfile::Frontend => connect_frontend(&folder, address),
        AppProfile::Integration => connect(&folder, role, address),
    };
    if request.action == "revoked" {
        assert!(matches!(connected, Err(PairingError::CredentialRejected)));
        return;
    }
    assert_eq!(request.action, "reconnect");
    let (tls, socket, ahead) = connected
        .expect("authenticate with saved desktop pairing")
        .into_integration_parts();
    socket
        .set_nonblocking(false)
        .expect("blocking fixture socket");
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("bound fixture read");
    socket
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("bound fixture write");
    let mut stream = rustls::StreamOwned::new(tls, socket);
    stream
        .write_all(b"{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n")
        .expect("send desktop fixture hello");
    stream.flush().expect("flush desktop fixture hello");
    let mut line = Vec::new();
    io::BufReader::new(io::Cursor::new(ahead).chain(stream))
        .take(4096)
        .read_until(b'\n', &mut line)
        .expect("read desktop fixture hello");
    let reply: serde_json::Value = serde_json::from_slice(&line).expect("valid desktop hello");
    assert_eq!(reply["type"], "hello_reply");
}
