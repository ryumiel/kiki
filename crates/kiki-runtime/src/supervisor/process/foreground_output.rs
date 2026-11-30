use std::net::SocketAddr;

#[cfg(any(windows, target_os = "macos"))]
const LISTENING_PREFIX: &str = "Kiki Rio v3 listening on ";

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
#[ignore = "requires the matching Go CLI; uses a missing synthetic OpenAI auth file"]
async fn supervised_go_uses_the_verified_socket_and_defers_provider_setup() {
    use super::rio_voice::{RioPreferences, RioProvider};
    use super::{owned_rio, ProcessManager, RioForegroundMode};
    use crate::runtime::rio_v3_attachment::Framed;
    use serde_json::json;
    use std::time::Duration;

    let executable =
        std::env::var_os("KIKI_TEST_OWNED_RIO_EXE").expect("provide the matching Go executable");
    let directory = tempfile::tempdir().unwrap();
    let preferences = RioPreferences {
        provider: RioProvider::OpenAi,
        openai_auth_path: Some(directory.path().join("missing-fixture-auth.json")),
    };
    let manager = ProcessManager::new(directory.path().into(), Default::default()).unwrap();
    let start = || {
        let command = owned_rio::command(
            executable.as_ref(),
            RioForegroundMode::General,
            &preferences,
            None,
            None,
        )
        .unwrap();
        manager.start_foreground_locked(command, None).unwrap();
    };
    start();

    tokio::time::timeout(Duration::from_secs(10), async {
        let (stream, instance, retirement) =
            manager.connect_foreground_rio().await.unwrap().into_parts();
        assert!(!instance.is_empty());
        let mut peer = Framed::from_owned_stream(stream, retirement);
        peer.send(&json!({"type":"hello", "request_id":1, "version":3}))
            .await
            .unwrap();
        let hello = peer.read().await.unwrap();
        assert_eq!(hello["type"], "hello_reply");
        assert_eq!(hello["result"], "ok");
        let status = peer.read().await.unwrap();
        assert_eq!(status["type"], "status");
        assert!(status["operation_id"].is_null());
        assert_ne!(status["provider"], "ready");
        peer.send(&json!({"type":"media_ready", "request_id":2, "ready":true}))
            .await
            .unwrap();
        read_reply(&mut peer, 2, "ok").await;
        peer.send(&json!({"type":"start", "request_id":3}))
            .await
            .unwrap();
        let reply = read_reply(&mut peer, 3, "not_ready").await;
        assert_eq!(reply["reason"], "provider_unavailable");
        assert!(reply["operation_id"].is_null());

        manager.stop_rio().unwrap();
        assert_eq!(
            peer.send(&json!({"type":"heartbeat", "request_id":4}))
                .await
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotConnected
        );
        assert!(manager.connect_foreground_rio().await.is_err());
        start();
        let (stream, next_instance, retirement) =
            manager.connect_foreground_rio().await.unwrap().into_parts();
        assert_ne!(instance, next_instance);
        assert_eq!(
            peer.read().await.unwrap_err().kind(),
            std::io::ErrorKind::NotConnected
        );
        let mut next = Framed::from_owned_stream(stream, retirement);
        next.send(&json!({"type":"hello", "request_id":1, "version":3}))
            .await
            .unwrap();
        assert_eq!(next.read().await.unwrap()["result"], "ok");
        {
            let mut owned = manager.rio_process.lock().unwrap();
            let child = &mut owned.as_mut().unwrap().child;
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert!(matches!(
            manager.get_status()[0].state,
            super::ProcessState::Failed(_)
        ));
        assert_eq!(
            next.read().await.unwrap_err().kind(),
            std::io::ErrorKind::NotConnected
        );
        start();
        let (_, recovered_instance, _) =
            manager.connect_foreground_rio().await.unwrap().into_parts();
        assert_ne!(recovered_instance, next_instance);
        manager.stop_rio().unwrap();
    })
    .await
    .unwrap();
}

#[cfg(any(windows, target_os = "macos"))]
async fn read_reply(
    peer: &mut crate::runtime::rio_v3_attachment::Framed,
    request: u32,
    expected: &str,
) -> serde_json::Value {
    loop {
        let reply = peer.read().await.unwrap();
        if reply["type"] == "reply" && reply["request_id"] == request {
            assert_eq!(reply["result"], expected);
            return reply;
        }
    }
}

/// One foreground child owns one observer for its entire lifetime. Only the
/// child's stdout reader feeds it. Closing that stream or retiring the child
/// prevents a late line from making the endpoint available again.
#[derive(Debug, Default, PartialEq, Eq)]
enum ForegroundEndpoint {
    #[default]
    Waiting,
    Listening(SocketAddr),
    Revoked,
}

impl ForegroundEndpoint {
    fn observe_stdout(&mut self, line: &str) {
        let Some(address) = super::owned_rio::parse_listener(line) else {
            return;
        };

        match *self {
            Self::Waiting => *self = Self::Listening(address),
            Self::Listening(current) if current != address => self.revoke(),
            Self::Listening(_) | Self::Revoked => {}
        }
    }

    fn revoke(&mut self) {
        *self = Self::Revoked;
    }
}

#[test]
fn accepts_only_a_numeric_loopback_listener_with_a_port() {
    let mut child = ForegroundEndpoint::default();
    for line in [
        "hello_reply",
        "KIKI_RIO_VOICE unrelated openai ready",
        "Kiki Rio v3 listening on localhost:7202",
        "Kiki Rio v3 listening on 0.0.0.0:7202",
        "Kiki Rio v3 listening on 127.0.0.1:0",
        "Kiki Rio v3 listening on [::]:7202",
        "Kiki Rio v3 listening on [::1]:7202 trailing text",
    ] {
        child.observe_stdout(line);
        assert_eq!(child, ForegroundEndpoint::Waiting, "{line}");
    }

    child.observe_stdout("Kiki Rio v3 listening on [::1]:7202");
    assert_eq!(
        child,
        ForegroundEndpoint::Listening("[::1]:7202".parse().unwrap())
    );
}

#[test]
fn duplicate_address_is_idempotent_and_conflicting_address_revokes() {
    let mut child = ForegroundEndpoint::default();
    let first = "Kiki Rio v3 listening on 127.0.0.1:7202";
    child.observe_stdout(first);
    child.observe_stdout(first);
    assert_eq!(
        child,
        ForegroundEndpoint::Listening("127.0.0.1:7202".parse().unwrap())
    );

    child.observe_stdout("Kiki Rio v3 listening on 127.0.0.1:7203");
    child.observe_stdout(first);
    assert_eq!(child, ForegroundEndpoint::Revoked);
}

#[test]
fn retired_child_cannot_publish_or_overwrite_its_successor() {
    let mut old_child = ForegroundEndpoint::default();
    old_child.revoke();

    let mut new_child = ForegroundEndpoint::default();
    new_child.observe_stdout("Kiki Rio v3 listening on 127.0.0.1:7203");
    old_child.observe_stdout("Kiki Rio v3 listening on 127.0.0.1:7202");
    assert_eq!(old_child, ForegroundEndpoint::Revoked);
    assert_eq!(
        new_child,
        ForegroundEndpoint::Listening("127.0.0.1:7203".parse().unwrap())
    );

    new_child.revoke();
    assert_eq!(new_child, ForegroundEndpoint::Revoked);
}

#[cfg(windows)]
#[test]
fn foreground_stdout_stays_in_the_job_and_excludes_stderr() {
    use super::{windows_child, NetworkConfig, ProcessManager};
    use std::io::Read;
    use std::process::Command;

    let manager =
        ProcessManager::new(std::path::PathBuf::from("."), NetworkConfig::default()).unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "supervisor::process::foreground_output::foreground_stdout_child",
            "--nocapture",
        ])
        .env("KIKI_FOREGROUND_STDOUT_FIXTURE", "1");
    let (mut child, stdout) =
        windows_child::spawn_foreground(&command, manager.job_handle).unwrap();
    child.confirm_job(manager.job_handle).unwrap();
    assert!(!child.has_exited().unwrap());
    child.resume().unwrap();
    child.wait().unwrap();
    assert_eq!(child.exit_code().unwrap(), 0);

    let mut output = String::new();
    stdout.take(4096).read_to_string(&mut output).unwrap();
    assert!(!output.contains("127.0.0.1:7203"));
    let mut endpoint = ForegroundEndpoint::default();
    for line in output.lines() {
        endpoint.observe_stdout(line);
    }
    assert_eq!(
        endpoint,
        ForegroundEndpoint::Listening("127.0.0.1:7202".parse().unwrap())
    );
    endpoint.revoke();
    assert_eq!(endpoint, ForegroundEndpoint::Revoked);
}

#[cfg(windows)]
#[test]
fn foreground_stdout_child() {
    use std::io::{Read, Write};

    let Ok(mode) = std::env::var("KIKI_FOREGROUND_STDOUT_FIXTURE") else {
        return;
    };
    if mode == "tcp" || mode == "idle" {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        writeln!(
            std::io::stdout().lock(),
            "{LISTENING_PREFIX}{}",
            listener.local_addr().unwrap()
        )
        .unwrap();
        let (mut socket, _) = listener.accept().unwrap();
        assert_eq!(mode, "tcp");
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut bytes = [0; 6];
        socket.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"hello\n");
        socket.write_all(b"hello_reply\n").unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        return;
    }
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    writeln!(
        std::io::stderr().lock(),
        "Kiki Rio v3 listening on 127.0.0.1:7203"
    )
    .unwrap();
    writeln!(
        std::io::stdout().lock(),
        "Kiki Rio v3 listening on 127.0.0.1:7202"
    )
    .unwrap();
}

#[cfg(windows)]
fn foreground_listener_fixture(
    manager: &super::ProcessManager,
    mode: &str,
) -> (
    super::windows_child::Child,
    std::io::BufReader<std::io::PipeReader>,
    ForegroundEndpoint,
) {
    use std::io::{BufRead, BufReader};
    use std::process::Command;

    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "supervisor::process::foreground_output::foreground_stdout_child",
            "--nocapture",
        ])
        .env("KIKI_FOREGROUND_STDOUT_FIXTURE", mode);
    let (mut child, stdout) =
        super::windows_child::spawn_foreground(&command, manager.job_handle).unwrap();
    child.confirm_job(manager.job_handle).unwrap();
    child.resume().unwrap();
    let mut endpoint = ForegroundEndpoint::default();
    let mut stdout = BufReader::new(stdout);
    for line in (&mut stdout).lines().take(12) {
        endpoint.observe_stdout(&line.unwrap());
        if !matches!(endpoint, ForegroundEndpoint::Waiting) {
            break;
        }
    }
    (child, stdout, endpoint)
}

#[cfg(windows)]
async fn connect_active_fixture(
    child: &super::windows_child::Child,
    endpoint: &ForegroundEndpoint,
    retirement: tokio::sync::watch::Receiver<bool>,
) -> std::io::Result<VerifiedForegroundStream> {
    use std::io::{Error, ErrorKind};

    let ForegroundEndpoint::Listening(address) = *endpoint else {
        return Err(Error::new(
            ErrorKind::NotConnected,
            "foreground child has no active endpoint",
        ));
    };
    if *retirement.borrow() || child.has_exited()? {
        return Err(Error::new(
            ErrorKind::NotConnected,
            "foreground child has exited",
        ));
    }
    let stream = tokio::net::TcpStream::connect(address).await?;
    super::verify_windows_rio_stream(child.process_handle(), address, &stream)?;
    if *retirement.borrow() {
        return Err(retired_stream());
    }
    Ok(VerifiedForegroundStream { stream, retirement })
}

#[cfg(windows)]
struct VerifiedForegroundStream {
    stream: tokio::net::TcpStream,
    retirement: tokio::sync::watch::Receiver<bool>,
}

#[cfg(windows)]
fn retired_stream() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::NotConnected,
        "foreground Rio has retired",
    )
}

#[cfg(windows)]
impl VerifiedForegroundStream {
    fn try_write(&self, bytes: &[u8]) -> std::io::Result<usize> {
        let retired = self.retirement.borrow();
        if *retired {
            return Err(retired_stream());
        }
        self.stream.try_write(bytes)
    }

    fn try_read(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let retired = self.retirement.borrow();
        if *retired {
            return Err(retired_stream());
        }
        self.stream.try_read(bytes)
    }
}

#[cfg(windows)]
#[tokio::test]
async fn owned_foreground_socket_passes_hello_without_redial() {
    use std::time::Duration;

    let manager = super::ProcessManager::new(".".into(), super::NetworkConfig::default()).unwrap();
    let (child, _stdout, endpoint) = foreground_listener_fixture(&manager, "tcp");
    let (retire, retirement) = tokio::sync::watch::channel(false);
    let mut stream = connect_active_fixture(&child, &endpoint, retirement)
        .await
        .unwrap();
    assert!(super::verify_windows_rio_stream(
        child.process_handle(),
        stream.stream.local_addr().unwrap(),
        &stream.stream
    )
    .is_err());
    let (mut unrelated, _unrelated_stdout, _) = foreground_listener_fixture(&manager, "idle");
    assert!(!unrelated.has_exited().unwrap());
    assert_eq!(
        super::verify_windows_rio_stream(
            unrelated.process_handle(),
            stream.stream.peer_addr().unwrap(),
            &stream.stream
        )
        .unwrap_err()
        .kind(),
        std::io::ErrorKind::PermissionDenied
    );
    unrelated.kill().unwrap();
    unrelated.wait().unwrap();
    let mut reply = [0; 12];
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut hello = b"hello\n".as_slice();
        while !hello.is_empty() {
            stream.stream.writable().await.unwrap();
            match stream.try_write(hello) {
                Ok(written) if written != 0 => hello = &hello[written..],
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                result => panic!("synthetic hello write failed: {result:?}"),
            }
        }
        let mut remaining = reply.as_mut_slice();
        while !remaining.is_empty() {
            stream.stream.readable().await.unwrap();
            match stream.try_read(remaining) {
                Ok(read) if read != 0 => remaining = &mut remaining[read..],
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                result => panic!("synthetic hello reply read failed: {result:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(&reply, b"hello_reply\n");
    retire.send_replace(true);
    stream.retirement.changed().await.unwrap();
    assert_eq!(
        stream.try_write(b"late").unwrap_err().kind(),
        std::io::ErrorKind::NotConnected
    );
    assert_eq!(
        stream.try_read(&mut [0]).unwrap_err().kind(),
        std::io::ErrorKind::NotConnected
    );
    drop(stream);
    child.wait().unwrap();
    assert_eq!(child.exit_code().unwrap(), 0);
}

#[cfg(windows)]
#[tokio::test]
async fn retired_or_exited_child_cannot_dial_a_reused_port() {
    let manager = super::ProcessManager::new(".".into(), super::NetworkConfig::default()).unwrap();
    let (mut child, _stdout, mut endpoint) = foreground_listener_fixture(&manager, "idle");
    let ForegroundEndpoint::Listening(old_address) = endpoint else {
        panic!("synthetic child did not report its listener");
    };
    child.kill().unwrap();
    child.wait().unwrap();
    let replacement = std::net::TcpListener::bind(old_address).unwrap();
    replacement.set_nonblocking(true).unwrap();
    let (retire, retirement) = tokio::sync::watch::channel(false);
    assert!(
        connect_active_fixture(&child, &endpoint, retirement.clone())
            .await
            .is_err()
    );
    retire.send_replace(true);
    endpoint.revoke();
    assert!(connect_active_fixture(&child, &endpoint, retirement)
        .await
        .is_err());
    assert_eq!(
        replacement.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{ForegroundEndpoint, LISTENING_PREFIX};
    use crate::runtime::rio_v3_attachment::Framed;
    use serde_json::json;
    use std::{
        io::{self, BufRead, BufReader},
        net::SocketAddr,
        path::PathBuf,
        process::{Command, Stdio},
        time::Duration,
    };
    use tokio::net::TcpStream;

    use super::super::{macos_rio_peer::verify_macos_rio_stream, NetworkConfig, ProcessManager};

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn fixture(listen: &str) -> (ProcessManager, ForegroundEndpoint) {
        let binary = PathBuf::from(
            std::env::var_os("KIKI_TEST_MACOS_FOREGROUND_RIO")
                .expect("set KIKI_TEST_MACOS_FOREGROUND_RIO to the built standalone executable"),
        );
        assert!(binary.is_absolute() && binary.is_file());
        let manager = ProcessManager::new(".".into(), NetworkConfig::default()).unwrap();
        let mut command = Command::new(binary);
        command
            .args([
                "--isolated",
                "-provider",
                "deterministic",
                "-listen",
                listen,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        manager
            .spawn_owned_child(command, true, None, false, None)
            .unwrap();
        let stdout = manager
            .rio_process
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .child
            .stdout
            .take()
            .unwrap();
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let line = BufReader::new(stdout)
                .lines()
                .take(12)
                .find_map(|line| match line {
                    Ok(line) if line.starts_with(LISTENING_PREFIX) => Some(Ok(line)),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                })
                .transpose();
            let _ = send.send(line);
        });
        let mut endpoint = ForegroundEndpoint::default();
        endpoint.observe_stdout(&receive.recv_timeout(TIMEOUT).unwrap().unwrap().unwrap());
        (manager, endpoint)
    }

    fn active_address(
        manager: &ProcessManager,
        endpoint: &ForegroundEndpoint,
    ) -> io::Result<SocketAddr> {
        let mut process = manager.rio_process.lock().unwrap();
        let retiring = manager.retiring.lock().unwrap();
        if let (false, ForegroundEndpoint::Listening(address), Some(process)) =
            (*retiring, endpoint, process.as_mut())
        {
            if process.child.try_wait()?.is_none() {
                return Ok(*address);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "foreground Rio endpoint has retired",
        ))
    }

    async fn dial(
        manager: &ProcessManager,
        endpoint: &ForegroundEndpoint,
    ) -> io::Result<TcpStream> {
        let address = active_address(manager, endpoint)?;
        let stream = TcpStream::connect(address).await?;
        tokio::time::timeout(TIMEOUT, async {
            loop {
                if verify(manager, address, &stream)? {
                    return Ok(stream);
                }
                // A completed TCP connect can precede the child's accept.
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?
    }

    fn verify(
        manager: &ProcessManager,
        address: SocketAddr,
        stream: &TcpStream,
    ) -> io::Result<bool> {
        let mut process = manager.rio_process.lock().unwrap();
        let retiring = manager.retiring.lock().unwrap();
        if *retiring {
            return Ok(false);
        }
        match process.as_mut() {
            Some(process) => verify_macos_rio_stream(&mut process.child, address, stream),
            None => Ok(false),
        }
    }

    #[tokio::test]
    #[ignore = "requires a built isolated standalone Rio executable"]
    async fn owned_foreground_socket_passes_hello_without_redial() {
        for listen in ["127.0.0.1:0", "[::1]:0"] {
            let (manager, endpoint) = fixture(listen);
            let stream = dial(&manager, &endpoint).await.unwrap();
            let address = stream.peer_addr().unwrap();
            let wrong_address = stream.local_addr().unwrap();
            assert!(!verify(&manager, wrong_address, &stream).unwrap());

            let (other, other_endpoint) = fixture(listen);
            let other_stream = dial(&other, &other_endpoint).await.unwrap();
            assert!(!verify(&other, address, &stream).unwrap());
            assert!(!verify(&manager, other_stream.peer_addr().unwrap(), &other_stream).unwrap());
            other.begin_retirement();
            assert!(!verify(&other, other_stream.peer_addr().unwrap(), &other_stream).unwrap());
            drop(other_stream);
            other.stop_rio().unwrap();

            let mut wire = Framed::from_stream(stream);
            tokio::time::timeout(TIMEOUT, async {
                wire.send(&json!({"type":"hello","request_id":1,"version":3}))
                    .await
                    .unwrap();
                assert_eq!(wire.read().await.unwrap()["type"], "hello_reply");
            })
            .await
            .unwrap();
            manager.begin_retirement();
            assert!(dial(&manager, &endpoint).await.is_err());
            drop(wire);
            manager.stop_rio().unwrap();
        }
    }

    #[tokio::test]
    #[ignore = "requires a built isolated standalone Rio executable"]
    async fn retired_or_exited_child_cannot_dial_a_reused_port() {
        let (manager, mut endpoint) = fixture("127.0.0.1:0");
        let address = active_address(&manager, &endpoint).unwrap();
        {
            let mut guard = manager.rio_process.lock().unwrap();
            let child = &mut guard.as_mut().unwrap().child;
            child.kill().unwrap();
            child.wait().unwrap();
        }
        let replacement = std::net::TcpListener::bind(address).unwrap();
        replacement.set_nonblocking(true).unwrap();
        assert!(dial(&manager, &endpoint).await.is_err());
        manager.begin_retirement();
        endpoint.revoke();
        assert!(dial(&manager, &endpoint).await.is_err());
        assert_eq!(
            replacement.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        manager.stop_rio().unwrap();
    }

    #[test]
    #[ignore = "requires a built isolated standalone Rio executable"]
    fn retirement_refuses_address_before_dial_while_child_is_live() {
        let (manager, endpoint) = fixture("127.0.0.1:0");
        let address = active_address(&manager, &endpoint).unwrap();

        manager.begin_retirement();
        assert_eq!(endpoint, ForegroundEndpoint::Listening(address));
        {
            let mut process = manager.rio_process.lock().unwrap();
            let child = &mut process.as_mut().unwrap().child;
            assert!(child.try_wait().unwrap().is_none());
        }
        assert_eq!(
            active_address(&manager, &endpoint).unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
        manager.stop_rio().unwrap();
    }
}
