use kiki_core::config_registry::NetworkConfig;
use std::{
    io,
    mem::{offset_of, size_of},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    os::windows::io::{AsRawHandle, BorrowedHandle},
};
use windows::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, NO_ERROR, WAIT_TIMEOUT},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCP6TABLE_OWNER_PID, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, MIB_TCP_STATE_ESTAB, TCP_TABLE_CLASS,
        TCP_TABLE_OWNER_PID_CONNECTIONS, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::{AF_INET, AF_INET6},
    System::Threading::{GetProcessId, WaitForSingleObject},
};

#[derive(Debug, PartialEq, Eq)]
pub enum LocalRioPortConflict {
    CoreAudio,
    AddressInUse,
}

pub(super) fn local_rio_port_conflict(
    address: SocketAddr,
    network: Option<&NetworkConfig>,
) -> io::Result<Option<LocalRioPortConflict>> {
    let conflict = match address {
        SocketAddr::V4(address) => {
            let table = table(AF_INET.0.into(), TCP_TABLE_OWNER_PID_LISTENER)?;
            let rows =
                rows::<MIB_TCPROW_OWNER_PID>(&table, offset_of!(MIB_TCPTABLE_OWNER_PID, table))?;
            ipv4_listener_conflict(address, network, rows)
        }
        SocketAddr::V6(address) => {
            let table = table(AF_INET6.0.into(), TCP_TABLE_OWNER_PID_LISTENER)?;
            let rows =
                rows::<MIB_TCP6ROW_OWNER_PID>(&table, offset_of!(MIB_TCP6TABLE_OWNER_PID, table))?;
            ipv6_listener_conflict(address, rows)
        }
    };
    Ok(conflict)
}

fn ipv4_listener_conflict(
    address: SocketAddrV4,
    network: Option<&NetworkConfig>,
    rows: &[MIB_TCPROW_OWNER_PID],
) -> Option<LocalRioPortConflict> {
    let mut listeners = rows.iter().filter_map(|row| {
        let ip = Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes());
        (port(row.dwLocalPort) == address.port() && (ip == *address.ip() || ip.is_unspecified()))
            .then_some((ip, row.dwOwningPid))
    });
    listeners.next().map(|(listener, owner)| {
        let core_audio = network.is_some_and(|network| {
            owner == std::process::id()
                && address.port() == network.audio_ws_port
                && address.port() != network.ws_port
                && address.port() != network.http_port
                && network.bind_host.parse::<Ipv4Addr>().ok() == Some(listener)
        });
        if core_audio && listeners.next().is_none() {
            LocalRioPortConflict::CoreAudio
        } else {
            LocalRioPortConflict::AddressInUse
        }
    })
}

fn ipv6_listener_conflict(
    address: SocketAddrV6,
    rows: &[MIB_TCP6ROW_OWNER_PID],
) -> Option<LocalRioPortConflict> {
    rows.iter()
        .any(|row| {
            let ip = Ipv6Addr::from(row.ucLocalAddr);
            port(row.dwLocalPort) == address.port()
                && (ip.is_unspecified()
                    || (ip == *address.ip() && row.dwLocalScopeId == address.scope_id()))
        })
        .then_some(LocalRioPortConflict::AddressInUse)
}

/// Verify the connected local Rio voice stream against the process retained by
/// the supervisor or previously verified by the native management connection.
pub fn verify_windows_rio_stream(
    process: BorrowedHandle<'_>,
    advertised: SocketAddr,
    stream: &tokio::net::TcpStream,
) -> io::Result<()> {
    let local = stream.local_addr()?;
    let peer = stream.peer_addr()?;
    if peer != advertised {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Rio local endpoint ownership could not be verified",
        ));
    }
    verify_windows_rio_tuple(process, local, peer)
}

pub(crate) fn verify_windows_rio_tuple(
    process: BorrowedHandle<'_>,
    local: SocketAddr,
    peer: SocketAddr,
) -> io::Result<()> {
    if !peer.ip().is_loopback() || !local.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Rio local endpoint ownership could not be verified",
        ));
    }
    verify_owned_tcp_tuple(process, local, peer)
}

// Only the supervisor's Integration Core path may call this after matching
// the configured destination and same-host IPv4 endpoints.
pub(super) fn verify_owned_tcp_tuple(
    process: BorrowedHandle<'_>,
    local: SocketAddr,
    peer: SocketAddr,
) -> io::Result<()> {
    let process = HANDLE(process.as_raw_handle());
    // SAFETY: The caller's borrowed process handle remains live for both
    // observations. The native APIs report failure for insufficient rights.
    let pid = unsafe { GetProcessId(process) };
    let running = || unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT;
    if pid == 0 || !running() || !matches(peer, local, pid)? || !running() {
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
            let table = table(AF_INET.0.into(), TCP_TABLE_OWNER_PID_CONNECTIONS)?;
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
            let table = table(AF_INET6.0.into(), TCP_TABLE_OWNER_PID_CONNECTIONS)?;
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

fn table(family: u32, class: TCP_TABLE_CLASS) -> io::Result<Vec<u32>> {
    let mut bytes = 0;
    let mut table = Vec::<u32>::new();
    for _ in 0..3 {
        let buffer = (!table.is_empty()).then(|| table.as_mut_ptr().cast());
        // SAFETY: the output is null for the size query. Otherwise it points to
        // DWORD-aligned storage covering the supplied writable byte count.
        let result = unsafe { GetExtendedTcpTable(buffer, &mut bytes, false, family, class, 0) };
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::os::windows::io::AsHandle;
    use std::process::{Command, Stdio};

    #[test]
    fn identifies_only_a_live_listener_matching_the_core_audio_settings() -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let requested = listener.local_addr()?;
        let mut network = NetworkConfig {
            audio_ws_port: requested.port(),
            ..NetworkConfig::default()
        };
        assert_eq!(
            local_rio_port_conflict(requested, Some(&network))?,
            Some(LocalRioPortConflict::CoreAudio)
        );
        network.bind_host = "127.0.0.2".into();
        assert_eq!(
            local_rio_port_conflict(requested, Some(&network))?,
            Some(LocalRioPortConflict::AddressInUse)
        );
        assert_eq!(
            local_rio_port_conflict(requested, None)?,
            Some(LocalRioPortConflict::AddressInUse)
        );
        let different_address = SocketAddr::from(([127, 0, 0, 2], requested.port()));
        assert_eq!(
            local_rio_port_conflict(different_address, Some(&network))?,
            None
        );
        Ok(())
    }

    #[test]
    fn only_a_single_matching_core_audio_row_gets_the_exception() {
        use LocalRioPortConflict::{AddressInUse, CoreAudio};

        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 12345);
        let mut network = NetworkConfig {
            audio_ws_port: address.port(),
            ..NetworkConfig::default()
        };
        let exact = MIB_TCPROW_OWNER_PID {
            dwLocalAddr: u32::from_ne_bytes(address.ip().octets()),
            dwLocalPort: address.port().to_be().into(),
            dwOwningPid: std::process::id(),
            ..Default::default()
        };
        let wildcard = MIB_TCPROW_OWNER_PID {
            dwLocalAddr: 0,
            ..exact
        };
        let other_port = MIB_TCPROW_OWNER_PID {
            dwLocalPort: (address.port() + 1).to_be().into(),
            ..wildcard
        };
        let other_address = MIB_TCPROW_OWNER_PID {
            dwLocalAddr: u32::from_ne_bytes([127, 0, 0, 2]),
            ..exact
        };
        let other_owner = MIB_TCPROW_OWNER_PID {
            dwOwningPid: exact.dwOwningPid ^ 1,
            ..exact
        };
        let conflict =
            |rows: &[MIB_TCPROW_OWNER_PID]| ipv4_listener_conflict(address, Some(&network), rows);
        assert_eq!(conflict(&[other_port, other_address]), None);
        assert_eq!(
            conflict(&[other_address, exact, other_port]),
            Some(CoreAudio)
        );
        assert_eq!(conflict(&[wildcard]), Some(AddressInUse));
        assert_eq!(conflict(&[other_owner]), Some(AddressInUse));
        assert_eq!(conflict(&[exact, wildcard]), Some(AddressInUse));
        assert_eq!(conflict(&[exact, exact]), Some(AddressInUse));

        network.ws_port = address.port();
        assert_eq!(
            ipv4_listener_conflict(address, Some(&network), &[exact]),
            Some(AddressInUse)
        );
        network.ws_port = NetworkConfig::default().ws_port;
        network.http_port = address.port();
        assert_eq!(
            ipv4_listener_conflict(address, Some(&network), &[exact]),
            Some(AddressInUse)
        );
    }

    #[test]
    fn ipv6_listener_requires_matching_scope_unless_wildcard() {
        let address = SocketAddrV6::new("fe80::1".parse().unwrap(), 12345, 0, 7);
        let exact = MIB_TCP6ROW_OWNER_PID {
            ucLocalAddr: address.ip().octets(),
            dwLocalScopeId: address.scope_id(),
            dwLocalPort: address.port().to_be().into(),
            ..Default::default()
        };
        let wildcard = MIB_TCP6ROW_OWNER_PID {
            ucLocalAddr: Ipv6Addr::UNSPECIFIED.octets(),
            dwLocalScopeId: 0,
            ..exact
        };
        let conflict = |row| ipv6_listener_conflict(address, &[row]);
        assert_eq!(conflict(exact), Some(LocalRioPortConflict::AddressInUse));
        assert_eq!(conflict(wildcard), Some(LocalRioPortConflict::AddressInUse));
        assert_eq!(
            conflict(MIB_TCP6ROW_OWNER_PID {
                dwLocalScopeId: 8,
                ..exact
            }),
            None
        );
        assert_eq!(
            conflict(MIB_TCP6ROW_OWNER_PID {
                ucLocalAddr: Ipv6Addr::LOCALHOST.octets(),
                ..exact
            }),
            None
        );
        assert_eq!(
            conflict(MIB_TCP6ROW_OWNER_PID {
                dwLocalPort: (address.port() + 1).to_be().into(),
                ..wildcard
            }),
            None
        );
    }

    #[test]
    #[ignore = "opens a listener on all IPv4 interfaces; see kiki-runtime/tests/README.md"]
    fn windows_reports_ipv4_wildcard_listener() -> io::Result<()> {
        let wildcard = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        let local = SocketAddr::from((Ipv4Addr::LOCALHOST, wildcard.local_addr()?.port()));
        let table = table(AF_INET.0.into(), TCP_TABLE_OWNER_PID_LISTENER)?;
        let rows = rows::<MIB_TCPROW_OWNER_PID>(&table, offset_of!(MIB_TCPTABLE_OWNER_PID, table))?;
        assert!(rows.iter().any(|row| row.dwLocalAddr == 0
            && port(row.dwLocalPort) == local.port()
            && row.dwOwningPid == std::process::id()));
        assert_eq!(
            local_rio_port_conflict(local, None)?,
            Some(LocalRioPortConflict::AddressInUse)
        );
        Ok(())
    }

    #[test]
    fn recognizes_ipv6_loopback_listener() -> io::Result<()> {
        let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0))?;
        assert_eq!(
            local_rio_port_conflict(v6.local_addr()?, None)?,
            Some(LocalRioPortConflict::AddressInUse)
        );
        Ok(())
    }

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

    #[tokio::test]
    async fn rejects_reused_port_while_original_owner_is_alive() -> io::Result<()> {
        let mut original = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "supervisor::process::windows_rio_peer::tests::port_release_child",
                "--nocapture",
            ])
            .env("KIKI_TEST_WINDOWS_RIO_PORT_RELEASE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut control = original.stdin.take().unwrap();
        let mut output = BufReader::new(original.stdout.take().unwrap());
        let address = fixture_output(&mut output, "listener=")?
            .parse::<SocketAddr>()
            .map_err(io::Error::other)?;

        control.write_all(b"r")?;
        fixture_output(&mut output, "released=")?;
        assert!(original.try_wait()?.is_none());
        let replacement = tokio::net::TcpListener::bind(address).await?;
        let stream = tokio::net::TcpStream::connect(address).await?;
        let (replacement_stream, _) = replacement.accept().await?;

        let error = verify_windows_rio_stream(original.as_handle(), address, &stream).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(original.try_wait()?.is_none());
        assert_eq!(
            replacement_stream.try_read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );

        drop(control);
        assert!(original.wait()?.success());
        Ok(())
    }

    #[test]
    fn port_release_child() -> io::Result<()> {
        if std::env::var_os("KIKI_TEST_WINDOWS_RIO_PORT_RELEASE").is_none() {
            return Ok(());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let mut output = io::stdout().lock();
        let mut control = io::stdin().lock();
        writeln!(output, "listener={}", listener.local_addr()?)?;
        output.flush()?;
        control.read_exact(&mut [0])?;
        drop(listener);
        writeln!(output, "released=")?;
        output.flush()?;
        assert_eq!(control.read(&mut [0])?, 0);
        Ok(())
    }

    fn fixture_output(output: &mut impl BufRead, prefix: &str) -> io::Result<String> {
        for line in output.lines().take(12) {
            if let Some(value) = line?.strip_prefix(prefix) {
                return Ok(value.to_owned());
            }
        }
        Err(io::Error::other(format!(
            "missing fixture output: {prefix}"
        )))
    }
}
