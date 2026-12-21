use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::protocol::{MULTICAST_GROUP, UDP_PORT};

/// Returns all non-loopback IPv4 addresses on the local machine.
///
/// Used to join multicast groups on every interface so that DCS-BIOS
/// packets arrive regardless of which adapter the OS routing table
/// prefers (e.g. when a VPN adapter has the lowest metric).
pub(crate) fn local_ipv4_addresses() -> Vec<Ipv4Addr> {
    match if_addrs::get_if_addrs() {
        Ok(ifaces) => ifaces
            .into_iter()
            .filter_map(|iface| match iface.ip() {
                std::net::IpAddr::V4(v4) if !v4.is_loopback() => Some(v4),
                _ => None,
            })
            .collect(),
        Err(e) => {
            log::warn!("Failed to enumerate network interfaces: {e}");
            vec![]
        }
    }
}

/// Join a multicast group on every available IPv4 interface.
///
/// Returns `Ok` if at least one join succeeded. Falls back to
/// `UNSPECIFIED` when no per-interface join worked, including when
/// discovery found no interfaces. Returns the fallback error if it fails.
pub fn join_multicast_on_all(socket: &UdpSocket, multicast_addr: Ipv4Addr) -> io::Result<()> {
    join_on_interfaces(multicast_addr, &local_ipv4_addresses(), |iface| {
        socket.join_multicast_v4(&multicast_addr, &iface)
    })
}

/// Join a multicast group on every available IPv4 interface (async/tokio).
///
/// Same logic as [`join_multicast_on_all`] but for `tokio::net::UdpSocket`.
pub fn join_multicast_on_all_tokio(
    socket: &tokio::net::UdpSocket,
    multicast_addr: Ipv4Addr,
) -> io::Result<()> {
    join_on_interfaces(multicast_addr, &local_ipv4_addresses(), |iface| {
        socket.join_multicast_v4(multicast_addr, iface)
    })
}

fn join_on_interfaces(
    multicast_addr: Ipv4Addr,
    interfaces: &[Ipv4Addr],
    mut join: impl FnMut(Ipv4Addr) -> io::Result<()>,
) -> io::Result<()> {
    let mut joined = false;
    for &iface in interfaces {
        match join(iface) {
            Ok(()) => {
                log::info!("Joined multicast {} on {}", multicast_addr, iface);
                joined = true;
            }
            Err(e) => {
                log::debug!("Multicast join on {} failed: {}", iface, e);
            }
        }
    }
    if joined {
        return Ok(());
    }

    log::warn!(
        "No per-interface multicast join succeeded (tried {} interfaces), falling back to UNSPECIFIED",
        interfaces.len()
    );
    join(Ipv4Addr::UNSPECIFIED)
}

pub struct UdpListener {
    receiver: Receiver<Vec<u8>>,
    _handle: JoinHandle<()>,
    stop_sender: Sender<()>,
}

impl UdpListener {
    pub fn start() -> io::Result<Self> {
        Self::start_with_config(MULTICAST_GROUP, UDP_PORT)
    }

    pub fn start_with_config(multicast_group: &str, port: u16) -> io::Result<Self> {
        let multicast_addr: Ipv4Addr = multicast_group
            .parse()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;

        let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port);
        let socket = UdpSocket::bind(bind_addr)?;

        join_multicast_on_all(&socket, multicast_addr)?;
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;

        let (data_sender, data_receiver) = mpsc::channel();
        let (stop_sender, stop_receiver) = mpsc::channel();

        let handle = thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match stop_receiver.try_recv() {
                    Ok(()) | Err(TryRecvError::Disconnected) => break,
                    Err(TryRecvError::Empty) => {}
                }

                match socket.recv_from(&mut buf) {
                    Ok((len, _)) => {
                        let packet = buf[..len].to_vec();
                        if data_sender.send(packet).is_err() {
                            break;
                        }
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(ref e) if e.kind() == io::ErrorKind::TimedOut => continue,
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            receiver: data_receiver,
            _handle: handle,
            stop_sender,
        })
    }

    pub fn try_recv(&self) -> Option<Vec<u8>> {
        self.receiver.try_recv().ok()
    }

    pub fn recv_all(&self) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while let Some(packet) = self.try_recv() {
            packets.push(packet);
        }
        packets
    }

    pub fn stop(self) {
        let _ = self.stop_sender.send(());
    }
}

impl Drop for UdpListener {
    fn drop(&mut self) {
        let _ = self.stop_sender.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUP: Ipv4Addr = Ipv4Addr::new(239, 1, 2, 3);
    const A: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
    const B: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 2);
    const C: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 3);

    #[test]
    fn empty_list_tries_only_the_fallback() {
        let mut calls = Vec::new();
        join_on_interfaces(GROUP, &[], |iface| {
            calls.push(iface);
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, [Ipv4Addr::UNSPECIFIED]);
    }

    #[test]
    fn success_continues_through_remaining_interfaces_and_skips_fallback() {
        let mut calls = Vec::new();
        join_on_interfaces(GROUP, &[A, B, C], |iface| {
            calls.push(iface);
            if iface == B {
                Ok(())
            } else {
                Err(io::ErrorKind::AddrNotAvailable.into())
            }
        })
        .unwrap();
        assert_eq!(calls, [A, B, C]);
    }

    #[test]
    fn fallback_can_succeed_after_all_interfaces_fail() {
        let mut calls = Vec::new();
        join_on_interfaces(GROUP, &[A, B], |iface| {
            calls.push(iface);
            if iface == Ipv4Addr::UNSPECIFIED {
                Ok(())
            } else {
                Err(io::ErrorKind::AddrNotAvailable.into())
            }
        })
        .unwrap();
        assert_eq!(calls, [A, B, Ipv4Addr::UNSPECIFIED]);
    }

    #[test]
    fn failed_fallback_preserves_its_os_error() {
        let mut calls = Vec::new();
        let error = join_on_interfaces(GROUP, &[A, B], |iface| {
            calls.push(iface);
            if iface == Ipv4Addr::UNSPECIFIED {
                Err(io::Error::from_raw_os_error(1234))
            } else {
                Err(io::ErrorKind::AddrNotAvailable.into())
            }
        })
        .unwrap_err();
        assert_eq!(calls, [A, B, Ipv4Addr::UNSPECIFIED]);
        assert_eq!(error.raw_os_error(), Some(1234));
    }
}
