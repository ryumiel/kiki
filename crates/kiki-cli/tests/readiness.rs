//! Exercise no-subcommand startup with real loopback listeners and configuration custody.
use std::net::{SocketAddr, TcpListener};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

#[path = "support/configuration.rs"]
mod configuration;

const READY: &str = "Ready. Press Ctrl+C to stop.";
const DEADLINE: Duration = Duration::from_secs(20);

struct Fixture {
    root: tempfile::TempDir,
    control: SocketAddr,
    http: SocketAddr,
    audio: SocketAddr,
}

impl Fixture {
    fn reserve() -> (Self, [TcpListener; 3]) {
        let sockets = std::array::from_fn(|_| TcpListener::bind("127.0.0.1:0").unwrap());
        let fixture = Self {
            root: configuration::storage_test_directory(),
            control: sockets[0].local_addr().unwrap(),
            http: sockets[1].local_addr().unwrap(),
            audio: sockets[2].local_addr().unwrap(),
        };
        (fixture, sockets)
    }

    fn cli(&self) -> Command {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_kiki-cli"));
        cli.kill_on_drop(true)
            .env("KIKI_DATA_DIR", self.root.path().canonicalize().unwrap())
            .env_remove("KIKI_LOG_DIR")
            .env("RUST_LOG", "info")
            .env("CORE_BIND_ADDR", "127.0.0.1")
            .env("CORE_WS_PORT", self.control.port().to_string())
            .env("CORE_HTTP_PORT", self.http.port().to_string())
            .env("CORE_AUDIO_WS_PORT", self.audio.port().to_string());
        cli
    }

    async fn assert_conflict(&self, occupied: TcpListener, endpoint: &str) {
        let output = timeout(DEADLINE, self.cli().output())
            .await
            .expect("CLI stayed alive after a required bind failed")
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(1), "{log}");
        let diagnostic = format!("could not bind the {endpoint} listener");
        assert!(log.contains(&diagnostic), "{log}");
        assert!(!log.contains(READY), "{log}");
        eprintln!("{}: {diagnostic}; no Ready", output.status);
        drop(occupied);
        // Reuse the same data directory and all three ports in a fresh process.
        self.assert_ready(false).await;
    }

    async fn assert_ready(&self, degraded: bool) {
        let mut child = self.cli().stderr(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let audio = if degraded {
            "Dedicated audio IPC disabled."
        } else {
            "Audio WS server listening on"
        };
        let mut log = String::new();
        timeout(DEADLINE, async {
            while !log.contains(READY) || !log.contains(audio) {
                let line = lines
                    .next_line()
                    .await
                    .unwrap()
                    .expect("CLI exited before readiness");
                if line.contains(READY) {
                    for addr in [self.control, self.http] {
                        tokio::net::TcpStream::connect(addr).await.unwrap();
                        eprintln!("Connected to {addr} on Ready");
                    }
                }
                if line.contains(READY) || line.contains(audio) {
                    eprintln!("{line}");
                }
                log.push_str(&line);
                log.push('\n');
            }
        })
        .await
        .unwrap_or_else(|_| panic!("startup timed out: {log}"));
        assert!(child.try_wait().unwrap().is_none(), "{log}");
        child.kill().await.unwrap();
    }
}

#[tokio::test]
async fn occupied_http_releases_control_and_configuration() {
    let (fixture, [control, http, audio]) = Fixture::reserve();
    drop((control, audio));
    fixture.assert_conflict(http, "HTTP").await;
}

#[tokio::test]
async fn occupied_control_releases_configuration() {
    let (fixture, [control, http, audio]) = Fixture::reserve();
    drop((http, audio));
    fixture.assert_conflict(control, "Core control").await;
}

#[tokio::test]
async fn occupied_audio_keeps_core_ready() {
    let (fixture, [control, http, _audio]) = Fixture::reserve();
    drop((control, http));
    fixture.assert_ready(true).await;
}
