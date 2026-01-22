use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::protocol::{MULTICAST_GROUP, UDP_PORT};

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

        socket.join_multicast_v4(&multicast_addr, &Ipv4Addr::UNSPECIFIED)?;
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
