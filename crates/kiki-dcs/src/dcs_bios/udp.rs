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
/// `UNSPECIFIED` when no per-interface join worked. Returns the last
/// OS error when every attempt fails.
pub fn join_multicast_on_all(socket: &UdpSocket, multicast_addr: Ipv4Addr) -> io::Result<()> {
    let interfaces = local_ipv4_addresses();
    let mut joined = false;
    let mut last_err = None;
    for iface in &interfaces {
        match socket.join_multicast_v4(&multicast_addr, iface) {
            Ok(()) => {
                log::info!("Joined multicast {} on {}", multicast_addr, iface);
                joined = true;
            }
            Err(e) => {
                log::debug!("Multicast join on {} failed: {}", iface, e);
                last_err = Some(e);
            }
        }
    }
    if !joined {
        log::warn!(
            "No per-interface multicast join succeeded (tried {} interfaces), falling back to UNSPECIFIED",
            interfaces.len()
        );
        match socket.join_multicast_v4(&multicast_addr, &Ipv4Addr::UNSPECIFIED) {
            Ok(()) => joined = true,
            Err(e) => last_err = Some(e),
        }
    }
    if joined {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "no network interfaces found",
            )
        }))
    }
}

/// Join a multicast group on every available IPv4 interface (async/tokio).
///
/// Same logic as [`join_multicast_on_all`] but for `tokio::net::UdpSocket`.
pub fn join_multicast_on_all_tokio(
    socket: &tokio::net::UdpSocket,
    multicast_addr: Ipv4Addr,
) -> io::Result<()> {
    let interfaces = local_ipv4_addresses();
    let mut joined = false;
    let mut last_err = None;
    for iface in &interfaces {
        match socket.join_multicast_v4(multicast_addr, *iface) {
            Ok(()) => {
                log::info!("Joined multicast {} on {}", multicast_addr, iface);
                joined = true;
            }
            Err(e) => {
                log::debug!("Multicast join on {} failed: {}", iface, e);
                last_err = Some(e);
            }
        }
    }
    if !joined {
        log::warn!(
            "No per-interface multicast join succeeded (tried {} interfaces), falling back to UNSPECIFIED",
            interfaces.len()
        );
        match socket.join_multicast_v4(multicast_addr, Ipv4Addr::UNSPECIFIED) {
            Ok(()) => joined = true,
            Err(e) => last_err = Some(e),
        }
    }
    if joined {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "no network interfaces found",
            )
        }))
    }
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
