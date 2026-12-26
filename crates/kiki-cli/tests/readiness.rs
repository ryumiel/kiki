//! Exercise no-subcommand startup with real loopback listeners and configuration custody.
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

#[path = "support/configuration.rs"]
mod configuration;

const READY: &str = "Ready. Press Ctrl+C to stop.";
const DEADLINE: Duration = Duration::from_secs(20);

// Cargo's ordinary CARGO_BIN_EXE_kiki-cli links a non-test runtime. Build
// the same binary once with the private runtime cfg, outside the outer
// Cargo invocation's artifact directories and before reserving any ports.
static CLI: LazyLock<PathBuf> = LazyLock::new(|| {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let target = root.join("target/cli-readiness");
    let mut cargo = std::process::Command::new(env!("CARGO"));
    cargo
        .current_dir(root)
        .env("KIKI_BUILD_CLI_READINESS", "1")
        .env("CARGO_TARGET_DIR", &target)
        .env("CARGO_BUILD_BUILD_DIR", &target)
        .args([
            "build",
            "--locked",
            "--offline",
            "--bin",
            "kiki-cli",
            "-p",
            "kiki-cli",
            "--no-default-features",
            "--message-format=json-render-diagnostics",
        ])
        .stderr(Stdio::inherit());
    for (feature, enabled) in [
        ("scenario-yaml", cfg!(feature = "scenario-yaml")),
        ("audio-hardware", cfg!(feature = "audio-hardware")),
        ("gamepad", cfg!(feature = "gamepad")),
        ("vosk-recognition", cfg!(feature = "vosk-recognition")),
    ] {
        if enabled {
            cargo.args(["--features", feature]);
        }
    }
    if !cfg!(debug_assertions) {
        cargo.arg("--release");
    }
    let output = cargo.output().expect("build isolated readiness CLI");
    assert!(
        output.status.success(),
        "readiness build failed: {}",
        output.status
    );
    readiness_executable(&target, &String::from_utf8(output.stdout).unwrap())
});

fn readiness_executable(target: &Path, messages: &str) -> PathBuf {
    let mut isolated = false;
    let mut executable = None;
    for line in messages.lines() {
        let message: serde_json::Value = serde_json::from_str(line).unwrap();
        if message["reason"] == "build-script-executed"
            && message["package_id"]
                .as_str()
                .is_some_and(|id| id.contains("/crates/kiki-runtime#"))
            && message["cfgs"]
                .as_array()
                .is_some_and(|cfgs| cfgs.iter().any(|cfg| cfg == "kiki_cli_readiness"))
        {
            isolated = true;
        }
        if message["reason"] == "compiler-artifact" && message["target"]["name"] == "kiki-cli" {
            executable = message["executable"].as_str().map(PathBuf::from);
        }
    }
    assert!(isolated, "refusing to run CLI without simulator isolation");
    let executable = executable.expect("missing readiness CLI artifact");
    assert!(
        executable.starts_with(target),
        "refusing to run CLI outside the readiness target: {}",
        executable.display()
    );
    executable
}

#[test]
#[should_panic(expected = "refusing to run CLI without simulator isolation")]
fn rejects_unverified_cli_before_launch() {
    readiness_executable(
        Path::new("target/cli-readiness"),
        r#"{"reason":"build-script-executed","package_id":"path+file:///crates/kiki-runtime#0.1.0","cfgs":[]}
{"reason":"compiler-artifact","target":{"name":"kiki-cli"},"executable":"target/cli-readiness/debug/kiki-cli"}"#,
    );
}

#[test]
#[should_panic(expected = "refusing to run CLI outside the readiness target")]
fn rejects_ordinary_cli_before_launch() {
    readiness_executable(
        Path::new("target/cli-readiness"),
        r#"{"reason":"build-script-executed","package_id":"path+file:///crates/kiki-runtime#0.1.0","cfgs":["kiki_cli_readiness"]}
{"reason":"compiler-artifact","target":{"name":"kiki-cli"},"executable":"target/debug/kiki-cli"}"#,
    );
}

struct Fixture {
    root: tempfile::TempDir,
    control: SocketAddr,
    http: SocketAddr,
    audio: SocketAddr,
}

impl Fixture {
    fn reserve() -> (Self, [TcpListener; 3]) {
        LazyLock::force(&CLI);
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
        let mut cli = Command::new(&*CLI);
        cli.kill_on_drop(true)
            .env("KIKI_DATA_DIR", self.root.path().canonicalize().unwrap())
            // Keep Windows Saved Games discovery inside this fixture too.
            .env("USERPROFILE", self.root.path())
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
                    .unwrap_or_else(|| panic!("CLI exited before readiness: {log}"));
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
