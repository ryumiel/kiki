//! The selected destination is configuration, never voice authority.
use std::path::PathBuf;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Unix(PathBuf),
    Tcp(std::net::SocketAddr),
}

impl Endpoint {
    pub(crate) fn select(
        path: PathBuf,
        configured: Option<&std::ffi::OsStr>,
    ) -> Result<Self, String> {
        let Some(configured) = configured else {
            return Ok(Self::Unix(path));
        };
        let invalid = || {
            "Invalid KIKI_RIO_CLIENT_ENDPOINT: use tcp://127.0.0.1:7202 or tcp://[::1]:7202 with a numeric address and nonzero port; omit it for private Unix transport".to_string()
        };
        let value = configured.to_str().ok_or_else(invalid)?;
        let address = value.strip_prefix("tcp://").ok_or_else(invalid)?;
        let address: std::net::SocketAddr = address.parse().map_err(|_| invalid())?;
        if value.len() > 256 || address.port() == 0 || address.ip().is_unspecified() {
            return Err(invalid());
        }
        Ok(Self::Tcp(address))
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Unix(path) => path.display().to_string(),
            Self::Tcp(address) => format!("tcp://{address}"),
        }
    }

    pub(crate) fn connect(&self) -> Result<ClientStream, String> {
        let socket = match self {
            Self::Unix(path) => {
                super::inspect_endpoint(path)?;
                ClientStream::Unix(std::os::unix::net::UnixStream::connect(path).map_err(|_| {
                    "Rio is unavailable; start the separately configured native Rio service"
                        .to_string()
                })?)
            }
            Self::Tcp(address) => {
                let socket = std::net::TcpStream::connect_timeout(address, std::time::Duration::from_secs(5))
                    .map_err(|_| format!("Rio is unavailable at tcp://{address}; check the numeric Host endpoint (KIKI_RIO_CLIENT_ENDPOINT on desktop), Rio TCP listener and iOS Settings Local Network permission; explicitly Connect / Recover after restoring access"))?;
                socket
                    .set_nodelay(true)
                    .map_err(|_| "Cannot configure Rio TCP socket".to_string())?;
                ClientStream::Tcp(socket)
            }
        };
        match &socket {
            ClientStream::Unix(s) => s.set_nonblocking(true),
            ClientStream::Tcp(s) => s.set_nonblocking(true),
        }
        .map_err(|_| "Cannot configure Rio client socket".to_string())?;
        Ok(socket)
    }
}

impl From<PathBuf> for Endpoint {
    fn from(path: PathBuf) -> Self {
        Self::Unix(path)
    }
}

pub(crate) enum ClientStream {
    Unix(std::os::unix::net::UnixStream),
    Tcp(std::net::TcpStream),
}

#[cfg(test)]
impl From<std::os::unix::net::UnixStream> for ClientStream {
    fn from(stream: std::os::unix::net::UnixStream) -> Self {
        Self::Unix(stream)
    }
}

impl std::io::Read for ClientStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Unix(s) => s.read(bytes),
            Self::Tcp(s) => s.read(bytes),
        }
    }
}
impl std::io::Write for ClientStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Unix(s) => s.write(bytes),
            Self::Tcp(s) => s.write(bytes),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Unix(s) => s.flush(),
            Self::Tcp(s) => s.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn explicit_tcp_accepts_numeric_addresses_and_absence_preserves_unix() {
        let path = PathBuf::from("/private/tmp/runtime/rio-client/control.sock");
        assert_eq!(
            Endpoint::select(path.clone(), None).unwrap(),
            Endpoint::Unix(path.clone())
        );
        for address in ["127.0.0.1:7202", "[::1]:7202", "192.0.2.1:7202"] {
            assert_eq!(
                Endpoint::select(path.clone(), Some(OsStr::new(&format!("tcp://{address}"))))
                    .unwrap(),
                Endpoint::Tcp(address.parse().unwrap())
            );
        }
    }

    #[test]
    fn non_utf8_endpoint_is_invalid_instead_of_absent() {
        use std::os::unix::ffi::OsStrExt;
        assert!(
            Endpoint::select(PathBuf::new(), Some(OsStr::from_bytes(b"tcp://\xff:7202"))).is_err()
        );
    }

    #[test]
    fn explicit_endpoint_rejects_each_invalid_dimension() {
        for value in [
            "",
            "http://127.0.0.1:7202",
            "tcp://localhost:7202",
            "tcp://127.0.0.1",
            "tcp://127.0.0.1:0",
            "tcp://0.0.0.0:7202",
            "tcp://[::]:7202",
            "tcp://127.0.0.1:7202/",
            "tcp://127.0.0.1:7202?x",
            "tcp://user@127.0.0.1:7202",
            "tcp://::1:7202",
            "tcp://127.0.0.1:7202#x",
            "/private/tmp/control.sock",
        ] {
            let result = Endpoint::select(PathBuf::new(), Some(OsStr::new(value)));
            assert!(
                result.unwrap_err().contains("KIKI_RIO_CLIENT_ENDPOINT"),
                "{value}"
            );
        }
    }
}
