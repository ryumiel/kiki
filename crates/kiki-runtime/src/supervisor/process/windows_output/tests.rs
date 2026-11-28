use super::*;
use crate::supervisor::process::STOP_WAIT;
use std::io::Write;
use std::os::windows::io::BorrowedHandle;

#[test]
fn wrong_client_pid_discards_status_before_delivery() {
    let mut expected = Command::new("cmd")
        .args(["/D", "/Q"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut command = Command::new("unused");
    let output = PendingOutput::bind(&mut command).unwrap();
    let status_name = command
        .get_envs()
        .find(|(key, _)| key == &"KIKI_MANAGED_RIO_STATUS_PIPE")
        .unwrap()
        .1
        .unwrap();
    // SAFETY: the std child retains the source process handle.
    let process = unsafe { BorrowedHandle::borrow_raw(expected.as_raw_handle()) }
        .try_clone_to_owned()
        .unwrap();
    let (send, observed) = std::sync::mpsc::channel();
    let _cancel = output
        .start(
            process,
            expected.id(),
            |_| {},
            move |line| {
                let _ = send.send(line.map(str::to_owned));
            },
        )
        .unwrap();
    let mut peer = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(status_name)
        .unwrap();
    let _ = writeln!(peer, "untrusted status");
    let result = observed.recv_timeout(STOP_WAIT);
    drop(peer);
    drop(expected.stdin.take());
    expected.kill().ok();
    expected.wait().unwrap();
    assert_eq!(result.unwrap(), None);
}
