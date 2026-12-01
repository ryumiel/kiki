//! macOS ownership check for a connected foreground Rio socket.

use nix::libc;
use std::{
    io,
    mem::{size_of, size_of_val},
    net::{IpAddr, SocketAddr},
    process::Child,
};

const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
const SOCKINFO_TCP: i32 = 2;
const TSI_S_ESTABLISHED: i32 = 4;

// Darwin's <sys/proc_info.h> socket_fdinfo, including its full protocol union.
// libc exposes the libproc entry points but does not expose this output type.
#[repr(C, align(8))]
struct SocketFdInfo {
    before_protocol: [u8; 180],
    protocol: i32,
    family: i32,
    before_kind: [u8; 68],
    kind: i32,
    reserved: u32,
    foreign_port: i32,
    local_port: i32,
    before_addresses: [u8; 24],
    foreign_address: [u8; 16],
    local_address: [u8; 16],
    before_state: [u8; 16],
    state: i32,
    remainder: [u8; 444],
}

impl SocketFdInfo {
    fn matches(&self, peer: SocketAddr, local: SocketAddr) -> bool {
        if self.protocol != libc::IPPROTO_TCP
            || self.kind != SOCKINFO_TCP
            || self.state != TSI_S_ESTABLISHED
            || u16::from_be(self.local_port as u16) != peer.port()
            || u16::from_be(self.foreign_port as u16) != local.port()
        {
            return false;
        }

        match (peer.ip(), local.ip(), self.family) {
            (IpAddr::V4(peer), IpAddr::V4(local), libc::AF_INET) => {
                self.local_address[12..] == peer.octets()
                    && self.foreign_address[12..] == local.octets()
            }
            (IpAddr::V6(peer), IpAddr::V6(local), libc::AF_INET6) => {
                self.local_address == peer.octets() && self.foreign_address == local.octets()
            }
            _ => false,
        }
    }
}

/// Both observations of the process use the same retained child. The mutable
/// borrow excludes reaping it elsewhere while libproc uses its numeric PID.
pub(super) fn verify_macos_rio_stream(
    child: &mut Child,
    advertised: SocketAddr,
    stream: &tokio::net::TcpStream,
) -> io::Result<bool> {
    let local = stream.local_addr()?;
    let peer = stream.peer_addr()?;
    if peer != advertised {
        return Ok(false);
    }
    verify_macos_rio_tuple(child, local, peer)
}

pub(super) fn verify_macos_rio_tuple(
    child: &mut Child,
    local: SocketAddr,
    peer: SocketAddr,
) -> io::Result<bool> {
    if !local.ip().is_loopback()
        || !peer.ip().is_loopback()
        || [local, peer]
            .into_iter()
            .any(|address| matches!(address, SocketAddr::V6(v6) if v6.scope_id() != 0))
    {
        return Ok(false);
    }

    verify_owned_tcp_tuple(child, local, peer)
}

// Only the supervisor's Integration Core path may call this after matching
// the configured destination and same-host IPv4 endpoints.
pub(super) fn verify_owned_tcp_tuple(
    child: &mut Child,
    local: SocketAddr,
    peer: SocketAddr,
) -> io::Result<bool> {
    if child.try_wait()?.is_some() {
        return Ok(false);
    }

    let pid = i32::try_from(child.id()).map_err(io::Error::other)?;
    let owned = child_has_reverse_tuple(pid, peer, local)?;
    Ok(owned && child.try_wait()?.is_none())
}

fn child_has_reverse_tuple(
    pid: libc::pid_t,
    peer: SocketAddr,
    local: SocketAddr,
) -> io::Result<bool> {
    for file in descriptors(pid)? {
        if file.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
            continue;
        }
        let mut info = std::mem::MaybeUninit::<SocketFdInfo>::uninit();
        // SAFETY: info is aligned writable storage the size of the SDK's
        // socket_fdinfo. Only a complete result is read.
        let count = unsafe {
            libc::proc_pidfdinfo(
                pid,
                file.proc_fd,
                PROC_PIDFDSOCKETINFO,
                info.as_mut_ptr().cast(),
                size_of::<SocketFdInfo>() as libc::c_int,
            )
        };
        if count <= 0 {
            let error = io::Error::last_os_error();
            if matches!(error.raw_os_error(), Some(libc::EBADF | libc::ENOTSOCK)) {
                // The process can close or reuse an FD during enumeration.
                continue;
            }
            return Err(error);
        }
        if count as usize != size_of::<SocketFdInfo>() {
            return Err(io::Error::other("incomplete Darwin socket information"));
        }
        // SAFETY: libproc reports a complete structure containing only integers
        // and byte arrays, including the four addresses/ports used by matches.
        if unsafe { info.assume_init() }.matches(peer, local) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn descriptors(pid: libc::pid_t) -> io::Result<Vec<libc::proc_fdinfo>> {
    const ROW_SIZE: usize = size_of::<libc::proc_fdinfo>();
    const MAX_BYTES: usize = 8 * 1024 * 1024;

    // SAFETY: a null buffer and zero size request the required capacity.
    let estimate =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if estimate <= 0 {
        return Err(io::Error::last_os_error());
    }
    let mut capacity = (estimate as usize).div_ceil(ROW_SIZE).saturating_add(16);
    for _ in 0..3 {
        if capacity > MAX_BYTES / ROW_SIZE {
            break;
        }
        let mut files = vec![
            libc::proc_fdinfo {
                proc_fd: 0,
                proc_fdtype: 0,
            };
            capacity
        ];
        let bytes = size_of_val(files.as_slice());
        // SAFETY: files contains initialized writable rows covering bytes.
        let count = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                files.as_mut_ptr().cast(),
                bytes as libc::c_int,
            )
        };
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        let count = count as usize;
        if count > bytes || !count.is_multiple_of(ROW_SIZE) {
            return Err(io::Error::other("invalid Darwin process descriptor list"));
        }
        if count < bytes {
            files.truncate(count / ROW_SIZE);
            return Ok(files);
        }
        capacity *= 2;
    }
    Err(io::Error::other(
        "Darwin process descriptor list exceeded the verification bound",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_tuple_rejects_each_client_field_mismatch() {
        for (family, server, client, different_client_ip) in [
            (
                libc::AF_INET,
                "127.0.0.1:7410",
                "127.0.0.1:52000",
                "127.0.0.2",
            ),
            (libc::AF_INET6, "[::1]:7410", "[::1]:52000", "::2"),
        ] {
            let server: SocketAddr = server.parse().unwrap();
            let client: SocketAddr = client.parse().unwrap();
            let socket = SocketFdInfo {
                before_protocol: [0; 180],
                protocol: libc::IPPROTO_TCP,
                family,
                before_kind: [0; 68],
                kind: SOCKINFO_TCP,
                reserved: 0,
                foreign_port: i32::from(client.port().to_be()),
                local_port: i32::from(server.port().to_be()),
                before_addresses: [0; 24],
                foreign_address: darwin_address(client.ip()),
                local_address: darwin_address(server.ip()),
                before_state: [0; 16],
                state: TSI_S_ESTABLISHED,
                remainder: [0; 444],
            };
            assert!(socket.matches(server, client), "{family}: exact tuple");
            let wrong_ip = SocketAddr::new(different_client_ip.parse().unwrap(), client.port());
            assert!(!socket.matches(server, wrong_ip), "{family}: client IP");
            let wrong_port = SocketAddr::new(client.ip(), client.port() + 1);
            assert!(!socket.matches(server, wrong_port), "{family}: client port");
        }
    }

    fn darwin_address(ip: IpAddr) -> [u8; 16] {
        match ip {
            IpAddr::V4(ip) => {
                let mut address = [0; 16];
                address[12..].copy_from_slice(&ip.octets());
                address
            }
            IpAddr::V6(ip) => ip.octets(),
        }
    }
}
