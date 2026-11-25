//! Diagnostics for timed-out Windows desktop test children.

use std::{
    io::{self, Read, Seek, SeekFrom},
    os::windows::{
        io::{AsHandle, AsRawHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use windows::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0},
    System::Threading::{WaitForSingleObject, CREATE_NO_WINDOW},
};

const PROBE_BUDGET: Duration = Duration::from_secs(2);
const STACK_BUDGET: Duration = Duration::from_secs(3);
const OUTPUT_LIMIT: u64 = 12 * 1024;

pub(super) fn before_terminate(
    child: &mut Child,
    profile: &Path,
    build_thread: Option<u32>,
) -> Option<String> {
    match child.try_wait() {
        Ok(None) => {}
        Ok(Some(_)) => return None,
        Err(err) => {
            eprintln!("[native-timeout] child status unavailable: {err}");
            return None;
        }
    }

    let pid = child.id();
    let snapshot = report(
        "before termination",
        &mut process_probe(pid, profile, None),
        PROBE_BUDGET,
    );
    if matches!(child.try_wait(), Ok(None)) {
        report_build_stack(pid, build_thread);
    }
    snapshot.filter(|output| serde_json::from_str::<serde_json::Value>(output).is_ok())
}

pub(super) fn after_terminate(pid: u32, profile: &Path, before: &str) {
    report(
        "after termination",
        &mut process_probe(pid, profile, Some(before)),
        PROBE_BUDGET,
    );
}

fn process_probe(pid: u32, profile: &Path, before: Option<&str>) -> Command {
    let mut shell = Command::new(
        std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:\\Windows".into())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    );
    let script = include_str!("windows_native_timeout.ps1");
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    shell
        .args(["-NoProfile", "-NonInteractive", "-EncodedCommand"])
        .arg(STANDARD.encode(utf16))
        .env("KIKI_NATIVE_PROBE_PID", pid.to_string())
        .env("KIKI_NATIVE_PROBE_PROFILE", profile);
    if let Some(before) = before {
        shell.env("KIKI_NATIVE_PROBE_BEFORE", before);
    } else {
        shell.env_remove("KIKI_NATIVE_PROBE_BEFORE");
    }
    shell
}

fn report_build_stack(pid: u32, build_thread: Option<u32>) {
    let Some(thread) = build_thread else {
        eprintln!("[native-timeout] build thread stack unavailable: no WebView build marker");
        return;
    };
    let Some(mut debugger) = stack_probe(pid, thread) else {
        eprintln!("[native-timeout] build thread stack unavailable: Windows SDK CDB not found");
        return;
    };
    match run_capture(&mut debugger, STACK_BUDGET) {
        Ok(output) => {
            let frames: Vec<_> = output.lines().filter_map(stack_frame).collect();
            if frames.is_empty() {
                eprintln!("[native-timeout] build thread {thread:x} stack unavailable: no readable frames");
            } else {
                eprintln!(
                    "[native-timeout] build thread {thread:x} stack:\n{}",
                    frames.join("\n")
                );
            }
        }
        Err(error) => {
            eprintln!("[native-timeout] build thread {thread:x} stack unavailable: {error}")
        }
    }
}

fn stack_frame(line: &str) -> Option<&str> {
    let frame = line.trim();
    let mut columns = frame.split_whitespace();
    let index = columns.next()?;
    if index.len() != 2 || u8::from_str_radix(index, 16).is_err() {
        return None;
    }
    for _ in 0..2 {
        let address = columns.next()?;
        if !address
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'`')
        {
            return None;
        }
    }
    // CDB can append a local source path after the call site.
    frame.split(" [").next()
}

fn stack_probe(pid: u32, thread: u32) -> Option<Command> {
    let kits = std::path::PathBuf::from(std::env::var_os("ProgramFiles(x86)")?)
        .join("Windows Kits/10/Debuggers/x64/cdb.exe");
    if !kits.is_file() {
        return None;
    }
    let mut debugger = Command::new(kits);
    debugger
        .args(["-pvr", "-p"])
        .arg(pid.to_string())
        // Ignore inherited symbol paths and use only the local directory.
        .args(["-sins", "-y", ".", "-c"])
        .arg(format!("~~[{thread:x}]e kn 20; qd"))
        .current_dir(std::env::current_exe().ok()?.parent()?);
    Some(debugger)
}

fn report(phase: &str, command: &mut Command, budget: Duration) -> Option<String> {
    match run_capture(command, budget) {
        Ok(output) => {
            eprintln!("[native-timeout] {phase}:\n{}", output.trim());
            Some(output)
        }
        Err(error) => {
            eprintln!("[native-timeout] {phase} unavailable: {error}");
            None
        }
    }
}

fn run_capture(command: &mut Command, budget: Duration) -> io::Result<String> {
    // File-backed stdout keeps a stalled probe or an unclosed writer from
    // blocking the test parent. Diagnostic output is bounded independently.
    let mut output = tempfile::tempfile()?;
    let mut probe = command
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(output.try_clone()?)
        .spawn()?;
    let deadline = Instant::now() + budget;
    loop {
        match probe.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(status)) => return Err(io::Error::other(status.to_string())),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            result => {
                // Reap only the probe we spawned, even if polling fails.
                probe.kill()?;
                let handle = HANDLE(probe.as_handle().as_raw_handle());
                // SAFETY: the handle is borrowed from this probe for the wait.
                if unsafe { WaitForSingleObject(handle, 500) } != WAIT_OBJECT_0 {
                    return Err(io::Error::other("diagnostic probe exit not confirmed"));
                }
                return Err(result.err().unwrap_or_else(|| {
                    io::Error::new(io::ErrorKind::TimedOut, "diagnostic budget expired")
                }));
            }
        }
    }
    output.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    output.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > OUTPUT_LIMIT {
        bytes.truncate(OUTPUT_LIMIT as usize);
        bytes.extend_from_slice(b"\n[diagnostic output truncated]\n");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[test]
fn diagnostic_command_times_out_while_its_child_is_live() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "tests::native_output_fixture_child",
            "--nocapture",
        ])
        .env("KIKI_TEST_NATIVE_OUTPUT", "stall");
    let error = run_capture(&mut command, Duration::from_millis(250)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
}

#[test]
fn diagnostic_command_marks_truncated_output() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "tests::native_output_fixture_child",
            "--nocapture",
        ])
        .env("KIKI_TEST_NATIVE_OUTPUT", "stdout-flood");
    let output = run_capture(&mut command, Duration::from_secs(5)).unwrap();
    assert!(output.ends_with("[diagnostic output truncated]\n"));
    assert!(output.len() < 13 * 1024);
}

#[test]
fn stack_capture_keeps_frames_without_local_source_paths() {
    let frame = "00 000000b0`b41fea08 00007fff`f21455aa wry!build+0x14";
    let debugger_line = format!(r"{frame} [C:\checkout\src\main.rs @ 1102]");
    assert_eq!(stack_frame(&debugger_line), Some(frame));
    assert_eq!(stack_frame("ModLoad: C:\\private\\app.exe"), None);
}
