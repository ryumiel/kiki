use std::{
    io,
    mem::{offset_of, size_of},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::windows::io::{AsRawHandle, BorrowedHandle},
};
use windows::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, NO_ERROR, WAIT_TIMEOUT},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, MIB_TCP_STATE_ESTAB, TCP_TABLE_OWNER_PID_CONNECTIONS,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    System::Threading::{GetProcessId, WaitForSingleObject},
};

/// Verify the connected local Rio voice stream against the process retained by
/// the supervisor or previously verified by the native management connection.
pub fn verify_windows_rio_stream(
    process: BorrowedHandle<'_>,
    advertised: SocketAddr,
    stream: &tokio::net::TcpStream,
) -> io::Result<()> {
    let process = HANDLE(process.as_raw_handle());
    let local = stream.local_addr()?;
    let peer = stream.peer_addr()?;
    // SAFETY: The caller's borrowed process handle remains live for both
    // observations. The native APIs report failure for insufficient rights.
    let pid = unsafe { GetProcessId(process) };
    let running = || unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT;
    if pid == 0
        || peer != advertised
        || !peer.ip().is_loopback()
        || !local.ip().is_loopback()
        || !running()
        || !matches(peer, local, pid)?
        || !running()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Rio local endpoint ownership could not be verified",
        ));
    }
    Ok(())
}

fn matches(peer: SocketAddr, local: SocketAddr, pid: u32) -> io::Result<bool> {
    let established = MIB_TCP_STATE_ESTAB.0 as u32;
    match (peer, local) {
        (SocketAddr::V4(peer), SocketAddr::V4(local)) => {
            let table = table(AF_INET.0.into())?;
            let rows =
                rows::<MIB_TCPROW_OWNER_PID>(&table, offset_of!(MIB_TCPTABLE_OWNER_PID, table))?;
            Ok(unique_owner(
                rows.iter().filter_map(|row| {
                    (row.dwState == established
                        && Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()) == *peer.ip()
                        && Ipv4Addr::from(row.dwRemoteAddr.to_ne_bytes()) == *local.ip()
                        && port(row.dwLocalPort) == peer.port()
                        && port(row.dwRemotePort) == local.port())
                    .then_some(row.dwOwningPid)
                }),
                pid,
            ))
        }
        (SocketAddr::V6(peer), SocketAddr::V6(local)) => {
            let table = table(AF_INET6.0.into())?;
            let rows =
                rows::<MIB_TCP6ROW_OWNER_PID>(&table, offset_of!(MIB_TCP6TABLE_OWNER_PID, table))?;
            Ok(unique_owner(
                rows.iter().filter_map(|row| {
                    (row.dwState == established
                        && Ipv6Addr::from(row.ucLocalAddr) == *peer.ip()
                        && Ipv6Addr::from(row.ucRemoteAddr) == *local.ip()
                        && row.dwLocalScopeId == peer.scope_id()
                        && row.dwRemoteScopeId == local.scope_id()
                        && port(row.dwLocalPort) == peer.port()
                        && port(row.dwRemotePort) == local.port())
                    .then_some(row.dwOwningPid)
                }),
                pid,
            ))
        }
        _ => Ok(false),
    }
}

fn unique_owner(mut owners: impl Iterator<Item = u32>, expected: u32) -> bool {
    owners.next() == Some(expected) && owners.next().is_none()
}

fn port(network_order: u32) -> u16 {
    u16::from_be(network_order as u16)
}

fn table(family: u32) -> io::Result<Vec<u32>> {
    let mut bytes = 0;
    let mut table = Vec::<u32>::new();
    for _ in 0..3 {
        let buffer = (!table.is_empty()).then(|| table.as_mut_ptr().cast());
        // SAFETY: the output is null for the size query. Otherwise it points to
        // DWORD-aligned storage covering the supplied writable byte count.
        let result = unsafe {
            GetExtendedTcpTable(
                buffer,
                &mut bytes,
                false,
                family,
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            )
        };
        if result == NO_ERROR.0 {
            return Ok(table);
        }
        if result != ERROR_INSUFFICIENT_BUFFER.0 || !(4..=64 * 1024 * 1024).contains(&bytes) {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
        table.resize((bytes as usize).div_ceil(size_of::<u32>()), 0);
    }
    Err(io::Error::other(
        "TCP connection table size changed repeatedly",
    ))
}

fn rows<T>(table: &[u32], offset: usize) -> io::Result<&[T]> {
    let count = table.first().copied().unwrap_or(0) as usize;
    let bytes = std::mem::size_of_val(table);
    if offset > bytes || count > (bytes - offset) / size_of::<T>() {
        return Err(io::Error::other("invalid TCP connection table"));
    }
    let ptr = table.as_ptr().cast::<u8>().wrapping_add(offset).cast::<T>();
    if !ptr.is_aligned() {
        return Err(io::Error::other("misaligned TCP connection table"));
    }
    // SAFETY: bounds and alignment were checked. Callers use the matching
    // all-integer Windows row layouts and the storage is initialized and live.
    Ok(unsafe { std::slice::from_raw_parts(ptr, count) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn verifies_both_loopback_families_and_rejects_a_different_owner() -> io::Result<()> {
        for address in [
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
        ] {
            let listener = TcpListener::bind(address)?;
            let client = TcpStream::connect(listener.local_addr()?)?;
            let (_server, _) = listener.accept()?;
            let local = client.local_addr()?;
            let peer = client.peer_addr()?;
            assert!(matches(peer, local, std::process::id())?);
            assert!(!matches(peer, local, 0)?);
        }
        Ok(())
    }

    #[test]
    fn refuses_ambiguous_rows_even_if_one_has_the_expected_owner() {
        assert!(!unique_owner([13, 14].into_iter(), 13));
        assert!(!unique_owner([13, 13].into_iter(), 13));
        assert!(!unique_owner([].into_iter(), 13));
    }
}
