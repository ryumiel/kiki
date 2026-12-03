use super::*;
use crate::integration_rio::native::VERIFICATION_NAMESPACE_ENV;
use std::{ffi::OsStr, process::Output};
use tokio::io::AsyncReadExt;

mod reap;

const ACTION: &str = "KIKI_TEST_RIO_MANAGEMENT_ACTION";
const TEST_NAME: &str =
    "local_rio_service::tests::isolation::bundled_windows_rio_management_isolation";
const READY_PREFIX: &str = "Rio fixture ready: ";
const INVALID_NAMESPACE: &str =
    "Rio verification management namespace must be 32 lowercase hexadecimal characters";

#[tokio::test]
#[ignore = "builds and runs the Windows bundled Go Rio verification fixture"]
async fn bundled_windows_rio_management_isolation() -> io::Result<()> {
    if let Ok(action) = std::env::var(ACTION) {
        return integration_child(&action).await;
    }

    let bundle = tempfile::tempdir()?;
    let rio = bundle.path().join("kiki-rio.exe");
    let harness = std::env::current_exe()?;
    let harness_dir = harness
        .parent()
        .ok_or_else(|| io::Error::other("Integration test executable has no parent directory"))?;
    // The copied test executable still needs the DLLs beside the original.
    let inherited_path = std::env::var_os("PATH").unwrap_or_default();
    let runtime_path = std::env::join_paths(
        std::iter::once(harness_dir.to_path_buf()).chain(std::env::split_paths(&inherited_path)),
    )
    .map_err(io::Error::other)?;
    checked(
        "build bundled Rio fixture",
        timed(
            Duration::from_secs(300),
            Command::new("go")
                .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../kiki-rio"))
                .env("CGO_ENABLED", "0")
                .env("GOOS", "windows")
                .env("GOFLAGS", "")
                .args(["build", "-tags", "kiki_windows_rio_verification", "-o"])
                .arg(&rio)
                .arg("./cmd/kiki-rio")
                .kill_on_drop(true)
                .output(),
        )
        .await?,
    )?;

    let mut a = Fixture::new(&harness, &rio, &runtime_path)?;
    let mut b = Fixture::new(&harness, &rio, &runtime_path)?;
    let result = exercise(&mut a, &mut b).await;
    // Both independent cleanup attempts run even when the exercise fails.
    let (cleanup_a, cleanup_b) = tokio::join!(a.cleanup(), b.cleanup());
    for (context, error) in [
        ("exercise", result.as_ref().err()),
        ("cleanup A", cleanup_a.as_ref().err()),
        ("cleanup B", cleanup_b.as_ref().err()),
    ] {
        if let Some(error) = error {
            eprintln!("Rio fixture {context}: {error}");
        }
    }
    result.and(cleanup_a).and(cleanup_b)
}

async fn exercise(a: &mut Fixture<'_>, b: &mut Fixture<'_>) -> io::Result<()> {
    let first = a.start().await?;
    let sentinel = b.start().await?;
    if first.instance == sentinel.instance || first.address == sentinel.address {
        return Err(io::Error::other(
            "fixtures shared an instance or listener port",
        ));
    }
    eprintln!("Rio A {first:?}, sentinel B {sentinel:?}");

    for (fixture, ready) in [(&*a, &first), (&*b, &sentinel)] {
        let status = fixture.cli(Some(&fixture.namespace), "status").await?;
        let status = serde_json::from_slice(&checked("CLI status", status)?)?;
        ready.require_same(&status)?;
    }

    // Windows named pipes compare names case-insensitively. An uppercase
    // spelling of B's locator must fail even though the OS could open B.
    let uppercase = b.namespace.to_ascii_uppercase();
    let invalid_case = if uppercase != b.namespace {
        uppercase.as_str()
    } else {
        "0123456789ABCDEF0123456789ABCDEF"
    };
    for namespace in [None, Some(""), Some(".."), Some(invalid_case)] {
        checked(
            "Integration rejection",
            a.integration(namespace, "reject", None).await?,
        )?;
        for action in ["status", "start", "stop"] {
            let output = a.cli(namespace, action).await?;
            if output.status.success()
                || String::from_utf8_lossy(&output.stderr).trim() != INVALID_NAMESPACE
                || !output.stdout.is_empty()
            {
                return Err(io::Error::other(format!(
                    "CLI {action} did not reject malformed namespace before management: {output:?}"
                )));
            }
        }
    }
    sentinel.require_same(&b.ready("inspect").await?)?;

    a.stop("stop").await?;
    checked(
        "Integration observes A absent after Stop",
        a.integration(Some(&a.namespace), "absent", None).await?,
    )?;
    let stalled = a
        .integration(Some(&a.namespace), "stalled-start", None)
        .await;
    let retired = reap::staged_rio(&a.rio)?;
    let stalled = stalled?;
    if stalled.status.success()
        || !String::from_utf8_lossy(&stalled.stderr).contains("Local Rio did not respond in time")
        || retired == 0
    {
        return Err(io::Error::other(format!(
            "stalled launcher did not time out with an owned child to reap: {stalled:?}"
        )));
    }
    checked(
        "Integration observes no endpoint after timed-out Start",
        a.integration(Some(&a.namespace), "absent", None).await?,
    )?;
    sentinel.require_same(&b.ready("inspect").await?)
}

#[derive(Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct Identity {
    instance: String,
    address: String,
}

impl Identity {
    fn require_same(&self, actual: &Self) -> io::Result<()> {
        if self == actual {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "Rio instance or address changed: expected {self:?}, observed {actual:?}"
        )))
    }
}

struct Fixture<'a> {
    integration: PathBuf,
    rio: PathBuf,
    runtime_path: &'a OsStr,
    namespace: String,
    instance: Option<String>,
    data: tempfile::TempDir,
}

impl<'a> Fixture<'a> {
    fn new(harness: &Path, sidecar: &Path, runtime_path: &'a OsStr) -> io::Result<Self> {
        let data = tempfile::tempdir()?;
        let integration = data.path().join("kiki-integration-tests.exe");
        let rio = data.path().join("kiki-rio.exe");
        std::fs::copy(harness, &integration)?;
        std::fs::copy(sidecar, &rio)?;
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        Ok(Self {
            integration,
            rio,
            runtime_path,
            namespace: format!("{:032x}", u128::from_be_bytes(bytes)),
            instance: None,
            data,
        })
    }

    fn command(&self, binary: &Path, namespace: Option<&str>) -> Command {
        let mut command = Command::new(binary);
        command
            .current_dir(self.data.path())
            .env_clear()
            .env("PATH", self.runtime_path)
            .env("TEMP", self.data.path())
            .env("TMP", self.data.path())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        for name in ["SystemRoot", "SystemDrive", "WINDIR"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(namespace) = namespace {
            command.env(VERIFICATION_NAMESPACE_ENV, namespace);
        }
        command
    }

    async fn integration(
        &self,
        namespace: Option<&str>,
        action: &str,
        expected: Option<&str>,
    ) -> io::Result<Output> {
        let mut command = self.command(&self.integration, namespace);
        command
            .args(["--ignored", "--exact", TEST_NAME, "--nocapture"])
            .env(ACTION, action);
        if let Some(instance) = expected {
            command.env("KIKI_TEST_RIO_MANAGEMENT_INSTANCE", instance);
        }
        if action == "stalled-start" {
            command.env("KIKI_RIO_TEST_HOLD_VERIFICATION_START", "1");
        }
        child_output(command, Duration::from_secs(40)).await
    }

    async fn cli(&self, namespace: Option<&str>, action: &str) -> io::Result<Output> {
        // Malformed Stop probes inherit closed stdin. An unexpected preview
        // fails the output assertions without authorizing any retirement.
        let mut command = self.command(&self.rio, namespace);
        command.arg(action);
        child_output(command, Duration::from_secs(25)).await
    }

    async fn start(&mut self) -> io::Result<Identity> {
        let ready = self.ready("start").await?;
        self.instance = Some(ready.instance.clone());
        Ok(ready)
    }

    async fn ready(&self, action: &str) -> io::Result<Identity> {
        let stdout = checked(
            action,
            self.integration(Some(&self.namespace), action, None)
                .await?,
        )?;
        let stdout = String::from_utf8_lossy(&stdout);
        let json = stdout
            .lines()
            .find_map(|line| line.strip_prefix(READY_PREFIX))
            .ok_or_else(|| {
                io::Error::other(format!("Integration omitted the ready instance: {stdout}"))
            })?;
        Ok(serde_json::from_str(json)?)
    }

    async fn stop(&self, action: &str) -> io::Result<()> {
        checked(
            action,
            self.integration(Some(&self.namespace), action, self.instance.as_deref())
                .await?,
        )?;
        Ok(())
    }

    async fn cleanup(&self) -> io::Result<()> {
        let result = self.stop("cleanup").await;
        let reaped = reap::staged_rio(&self.rio);
        result.and(reaped.map(|_| ()))
    }
}

async fn child_output(mut command: Command, timeout: Duration) -> io::Result<Output> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout = child.stdout.take().expect("configured stdout pipe");
    let mut stderr = child.stderr.take().expect("configured stderr pipe");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let result = timed(timeout, async {
        tokio::try_join!(
            child.wait(),
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut err)
        )
    })
    .await;
    if result.is_err() {
        // Quiesce the Integration parent before searching for any
        // surviving process from its uniquely staged Rio executable.
        child.kill().await?;
    }
    let (status, _, _) = result?;
    Ok(Output {
        status,
        stdout: out,
        stderr: err,
    })
}

async fn integration_child(action: &str) -> io::Result<()> {
    let closing = Mutex::new(false);
    let start = || ensure_running(None, &closing, |_| None);
    match action {
        "start" | "stalled-start" | "inspect" => {
            let ready = if action == "inspect" {
                inspect_ready(false).await?
            } else {
                start()
                    .await
                    .map_err(|error| io::Error::other(format!("{error:?}")))?
            };
            let identity = Identity {
                instance: ready.instance,
                address: ready.address,
            };
            println!("{READY_PREFIX}{}", serde_json::to_string(&identity)?);
        }
        "absent" => {
            if !matches!(connect().await?, LocalListener::Absent(_)) {
                return Err(io::Error::other("Rio A still responded after Stop"));
            }
        }
        "stop" | "cleanup" => {
            let expected = std::env::var_os("KIKI_TEST_RIO_MANAGEMENT_INSTANCE");
            let preview = match preview_stop(None).await {
                Err(error) if error.kind() == io::ErrorKind::NotFound && action == "cleanup" => {
                    return Ok(())
                }
                result => result?,
            };
            if expected
                .as_deref()
                .is_some_and(|expected| OsStr::new(&preview.ready.instance) != expected)
            {
                return Err(io::Error::other(
                    "refusing to stop a different Rio instance",
                ));
            }
            preview.confirm().await?;
        }
        "reject" => {
            for outcome in [
                inspect_ready(false).await.map(|_| ()),
                preview_stop(None).await.map(|_| ()),
            ] {
                rejected(outcome)?;
            }
            rejected(start().await.map(|_| ()).map_err(|error| match error {
                StartError::Other(error) => error,
                StartError::PortConflict { .. } => io::Error::other("unexpected Rio port conflict"),
            }))?;
        }
        _ => return Err(io::Error::other("unknown Integration fixture action")),
    }
    Ok(())
}

fn rejected(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error)
            if error.kind() == io::ErrorKind::InvalidInput
                && error.to_string() == INVALID_NAMESPACE =>
        {
            Ok(())
        }
        result => Err(io::Error::other(format!(
            "Integration did not reject the namespace: {result:?}"
        ))),
    }
}

fn checked(action: &str, output: Output) -> io::Result<Vec<u8>> {
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{action} failed ({}):\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        )));
    }
    Ok(output.stdout)
}
