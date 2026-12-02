//! Invoke the existing same-account Rio management client without opening a voice connection.
use serde::Deserialize;
use std::{
    future::Future,
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(15);
const IMPACT: &str = "Stopping Rio ends the conversation for everyone.";
const PROMPT: &str = "Stop this Rio instance? [y/N] ";
const PREVIEW_LIMIT: u64 = 16 * 1024;

#[derive(Deserialize)]
pub(super) struct Ready {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    state: String,
    provider: String,
    roster: String,
    profile: Option<String>,
    pub(super) instance: String,
    pub(super) address: SocketAddr,
}

pub(super) async fn start(binary: &Path) -> io::Result<Ready> {
    succeeded(
        command(binary, "start")
            .args(["-provider", "deterministic"])
            .output(),
    )
    .await?;
    status(binary).await
}

async fn status(binary: &Path) -> io::Result<Ready> {
    let output = succeeded(command(binary, "status").output()).await?;
    standalone_ready(&output.stdout)
}

fn standalone_ready(stdout: &[u8]) -> io::Result<Ready> {
    let ready: Ready = serde_json::from_slice(stdout).map_err(io::Error::other)?;
    if ready.kind != "status"
        || ready.version != 1
        || ready.state != "ready"
        || ready.provider != "deterministic"
        || ready.roster != "standalone"
        || ready.profile.is_some()
        || !ready.address.ip().is_loopback()
        || ready.address.port() == 0
        || !valid_instance(&ready.instance)
    {
        return Err(io::Error::other(
            "Local Rio did not report compatible readiness",
        ));
    }
    Ok(ready)
}

#[derive(Deserialize)]
struct StopStatus {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    state: String,
    instance: String,
}

fn stop_instance(stdout: &[u8]) -> io::Result<String> {
    let status: StopStatus = serde_json::from_slice(stdout).map_err(io::Error::other)?;
    if status.kind != "status"
        || status.version != 1
        || status.state != "ready"
        || !valid_instance(&status.instance)
    {
        return Err(io::Error::other(
            "Local Rio did not identify a ready Stop target",
        ));
    }
    Ok(status.instance)
}

async fn inspect_stop(binary: &Path) -> io::Result<String> {
    let output = succeeded(command(binary, "status").output()).await?;
    stop_instance(&output.stdout)
}

fn valid_instance(instance: &str) -> bool {
    instance.len() == 32
        && instance
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub(super) fn binary_from(executable: &Path) -> io::Result<PathBuf> {
    let name = if cfg!(windows) {
        "kiki-rio.exe"
    } else {
        "kiki-rio"
    };
    let colocated = executable.with_file_name(name);
    if colocated.is_file() {
        return Ok(colocated);
    }
    // The repository's documented development build emits kiki-rio here.
    let checkout = executable.ancestors().skip(1).find(|root| {
        root.join(".git").exists()
            && root.join("Cargo.toml").is_file()
            && root.join("kiki-rio").join("go.mod").is_file()
    });
    if let Some(candidate) = checkout
        .map(|root| root.join("kiki-rio").join(name))
        .filter(|p| p.is_file())
    {
        return Ok(candidate);
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Build Kiki Rio in the project's kiki-rio directory or provide it beside Frontend.",
    ))
}

fn command(binary: &Path, verb: &str) -> Command {
    let mut command = Command::new(binary);
    command
        .arg(verb)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    command
}

async fn succeeded(
    task: impl std::future::Future<Output = io::Result<std::process::Output>>,
) -> io::Result<std::process::Output> {
    let output = bounded(task).await?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "Local Rio command failed ({})",
            output.status
        )));
    }
    Ok(output)
}

pub(super) struct StopPreview {
    child: Child,
    output: BufReader<ChildStdout>,
    pub(super) text: String,
}

impl StopPreview {
    pub(super) async fn open_selected(binary: &Path, selected: Option<&str>) -> io::Result<Self> {
        let (mut preview, instance) =
            bind_stop_preview(selected, || inspect_stop(binary), || Self::open(binary)).await?;
        preview.text = format!("Rio instance: {instance}\n\n{}", preview.text);
        Ok(preview)
    }

    async fn open(binary: &Path) -> io::Result<Self> {
        let mut child = command(binary, "stop")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().ok_or_else(invalid_preview)?;
        let mut output = BufReader::new(stdout);
        let text = bounded(read_preview(&mut output)).await?;
        ensure_waiting(&mut output).await?;
        if child.try_wait()?.is_some() {
            return Err(invalid_preview());
        }
        Ok(Self {
            child,
            output,
            text,
        })
    }

    pub(super) async fn confirm(mut self) -> io::Result<()> {
        // This is the only affirmative write. The CLI can only submit it
        // using its original native connection, identity and roster revision.
        bounded(async {
            ensure_waiting(&mut self.output).await?;
            if self.child.try_wait()?.is_some() {
                return Err(invalid_preview());
            }
            let mut input = self.child.stdin.take().ok_or_else(invalid_preview)?;
            input.write_all(b"y\n").await?;
            drop(input);
            let mut receipt = Vec::new();
            let expected = b"Rio stopped.\n";
            (&mut self.output)
                .take(expected.len() as u64 + 1)
                .read_to_end(&mut receipt)
                .await?;
            if receipt != expected || !self.child.wait().await?.success() {
                return Err(io::Error::other("Local Rio Stop was not confirmed"));
            }
            Ok(())
        })
        .await
    }
}

async fn bind_stop_preview<T, Inspect, Open>(
    selected: Option<&str>,
    mut inspect: impl FnMut() -> Inspect,
    open: impl FnOnce() -> Open,
) -> io::Result<(T, String)>
where
    Inspect: Future<Output = io::Result<String>>,
    Open: Future<Output = io::Result<T>>,
{
    let original = inspect().await?;
    if selected.is_some_and(|instance| instance != original) {
        return Err(changed_instance());
    }
    let preview = open().await?;
    // The account lease gives each service one unique instance for its
    // lifetime. Seeing the same instance on both sides of the CLI's held
    // preview excludes a replacement. The CLI still confirms that same stream.
    if inspect().await? != original {
        return Err(changed_instance());
    }
    Ok((preview, original))
}

fn changed_instance() -> io::Error {
    io::Error::other("Managed Rio changed. Select Connect / Recover before stopping it.")
}

async fn read_preview(output: &mut (impl AsyncBufReadExt + Unpin)) -> io::Result<String> {
    let mut summary = String::new();
    let mut limit = output.take(PREVIEW_LIMIT);
    limit.read_line(&mut summary).await?;
    limit.read_line(&mut summary).await?;
    while limit.fill_buf().await?.first() == Some(&b' ') {
        limit.read_line(&mut summary).await?;
    }
    let mut prompt = [0; PROMPT.len()];
    limit.read_exact(&mut prompt).await?;
    if prompt != PROMPT.as_bytes() {
        return Err(invalid_preview());
    }
    let (impact, roster) = summary.split_once('\n').ok_or_else(invalid_preview)?;
    if impact != IMPACT || !valid_roster(roster) {
        return Err(invalid_preview());
    }
    Ok(format!("{summary}\nStop this Rio instance?"))
}

async fn ensure_waiting(output: &mut (impl AsyncBufReadExt + Unpin)) -> io::Result<()> {
    // Poll stdout before advancing. A compatible child writes no more bytes
    // until answered, and keeps stdout open. Reject buffered data, immediately
    // available data and early EOF. The child still validates its held preview.
    tokio::select! {
        biased;
        data = output.fill_buf() => {
            data?;
            Err(invalid_preview())
        }
        () = std::future::ready(()) => Ok(()),
    }
}

fn valid_roster(roster: &str) -> bool {
    if roster == "Connected clients: none\n" {
        return true;
    }
    let Some(rows) = roster.strip_prefix("Connected clients:\n") else {
        return false;
    };
    let mut ids = std::collections::HashSet::new();
    for row in rows.split_terminator('\n') {
        let Some((label, id)) = row
            .strip_prefix("  ")
            .and_then(|row| row.strip_suffix(')'))
            .and_then(|row| row.rsplit_once(" ("))
        else {
            return false;
        };
        if !(1..=128).contains(&label.chars().count())
            || label
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
            || !id
                .parse::<u64>()
                .is_ok_and(|number| number.to_string() == id)
            || !ids.insert(id)
            || ids.len() > 16
        {
            return false;
        }
    }
    !ids.is_empty()
}

fn invalid_preview() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Local Rio did not produce a complete supported Stop preview",
    )
}

async fn bounded<T>(task: impl std::future::Future<Output = io::Result<T>>) -> io::Result<T> {
    timeout(WAIT, task)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Local Rio did not respond in time"))?
}

#[cfg(test)]
mod tests;
