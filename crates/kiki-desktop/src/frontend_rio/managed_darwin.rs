//! Verify the managed control peer and the very TCP stream used for v3.
use crate::managed_rio_wire::{self, Ready};
use std::{
    io,
    net::SocketAddr,
    os::fd::{AsRawFd, FromRawFd},
    time::Duration,
};
use tokio::{
    io::BufReader,
    net::{TcpStream, UnixStream},
};

#[link(name = "kiki_darwin_peer", kind = "static")]
unsafe extern "C" {
    fn kiki_rio_control_absent() -> i32;
    fn kiki_rio_open_control(peer: *mut i32) -> i32;
    fn kiki_rio_verify_tcp_peer(tcp: i32, peer: i32) -> i32;
}

pub(crate) fn control_absent() -> bool {
    // SAFETY: the native helper queries the effective account without caller pointers.
    unsafe { kiki_rio_control_absent() != 0 }
}

pub(crate) async fn connect_voice() -> io::Result<(TcpStream, String)> {
    let (mut control, pid) = open_control()?;
    connect_observed(&mut control, pid).await
}

pub(crate) fn open_control() -> io::Result<(BufReader<UnixStream>, i32)> {
    let mut pid = 0;
    // SAFETY: the pointer is writable and a nonnegative result is an owned FD.
    let fd = unsafe { kiki_rio_open_control(&mut pid) };
    if fd < 0 {
        return Err(io::Error::from_raw_os_error(-fd));
    }
    // SAFETY: the verified helper returned a unique, nonblocking Unix socket.
    let stream = unsafe { std::os::unix::net::UnixStream::from_raw_fd(fd) };
    Ok((BufReader::new(UnixStream::from_std(stream)?), pid))
}

async fn connect_observed(
    control: &mut BufReader<UnixStream>,
    pid: i32,
) -> io::Result<(TcpStream, String)> {
    let (before, address) = inspect(control).await?;
    let voice = TcpStream::connect(address).await?;
    if voice.peer_addr()? != address || !voice.local_addr()?.ip().is_loopback() {
        return Err(unverified());
    }
    loop {
        // SAFETY: the file descriptor belongs to the TCP stream kept alive below.
        match unsafe { kiki_rio_verify_tcp_peer(voice.as_raw_fd(), pid) } {
            1 => break,
            0 => tokio::time::sleep(Duration::from_millis(25)).await,
            error => return Err(io::Error::from_raw_os_error(-error)),
        }
    }
    // The original management connection must still answer for the instance
    // and address that were inspected before looking up the TCP peer.
    let (after, current_address) = inspect(control).await?;
    if after.instance != before.instance || current_address != address {
        return Err(unverified());
    }
    Ok((voice, before.instance))
}

async fn inspect(control: &mut BufReader<UnixStream>) -> io::Result<(Ready, SocketAddr)> {
    let (ready, _) = managed_rio_wire::inspect(control).await?;
    let ready = ready.ok_or_else(|| io::Error::other("Managed Rio is not ready"))?;
    let address = ready
        .address
        .parse::<SocketAddr>()
        .map_err(io::Error::other)?;
    Ok((ready, address))
}

fn unverified() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Cannot verify the managed Rio voice peer",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[tokio::test]
    async fn macos_managed_voice_rechecks_the_original_control_instance() {
        const ORIGINAL: &str = "109dba87d71be98cba841038ea4c3108";
        const REPLACED: &str = "209dba87d71be98cba841038ea4c3108";
        for replacement in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let (client, server) = UnixStream::pair().unwrap();
            let fixture = tokio::spawn(async move {
                let mut management = BufReader::new(server);
                let mut voice = None;
                for instance in [ORIGINAL, if replacement { REPLACED } else { ORIGINAL }] {
                    let mut request = String::new();
                    management.read_line(&mut request).await.unwrap();
                    assert_eq!(
                        serde_json::from_str::<Value>(&request).unwrap(),
                        json!({"type":"status","version":1})
                    );
                    let status = json!({"type":"status","version":1,"state":"ready","instance":instance,
                        "address":address,"listen":"127.0.0.1:0","provider":"deterministic","roster":"standalone",
                        "revision":"0","clients":[],"impact":"Stopping Rio ends the conversation for everyone."});
                    management
                        .write_all(format!("{status}\n").as_bytes())
                        .await
                        .unwrap();
                    if voice.is_none() {
                        voice = Some(listener.accept().await.unwrap().0);
                    }
                }
                assert_eq!(voice.unwrap().read(&mut [0]).await.unwrap(), 0);
            });
            let result = tokio::time::timeout(
                Duration::from_secs(3),
                connect_observed(&mut BufReader::new(client), std::process::id() as i32),
            )
            .await
            .unwrap();
            if replacement {
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            } else {
                assert_eq!(result.unwrap().1, ORIGINAL);
            }
            fixture.await.unwrap();
        }
    }
}
