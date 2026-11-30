//! The selected destination is configuration, never voice authority.
use std::path::PathBuf;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Endpoint {
    Unix(PathBuf),
    Tcp(std::net::SocketAddr),
    TcpV3(std::net::SocketAddr),
    #[cfg(target_os = "ios")]
    ProtectedV3(std::net::SocketAddr, PathBuf),
}

impl Endpoint {
    #[cfg(target_os = "ios")]
    pub(crate) fn protected_address(value: &str) -> Option<std::net::SocketAddr> {
        let address: std::net::SocketAddr = value
            .strip_prefix("tls+v3://")
            .unwrap_or(value)
            .parse()
            .ok()?;
        (address.port() != 0 && !address.ip().is_unspecified() && !address.ip().is_multicast())
            .then_some(address)
    }

    pub(crate) fn select(
        path: PathBuf,
        configured: Option<&std::ffi::OsStr>,
    ) -> Result<Self, String> {
        let Some(configured) = configured else {
            return Ok(Self::Unix(path));
        };
        let invalid = || {
            let v3 = if cfg!(target_os = "macos") {
                ", or tcp+v3://127.0.0.1:7202 for a v3 loopback listener"
            } else {
                ""
            };
            format!("Invalid KIKI_RIO_CLIENT_ENDPOINT: use tcp://127.0.0.1:7202 or tcp://[::1]:7202 with a numeric address and nonzero port{v3}; omit it for private Unix transport")
        };
        let value = configured.to_str().ok_or_else(invalid)?;
        let (address, v3) = match value.strip_prefix("tcp+v3://") {
            Some(address) if cfg!(target_os = "macos") => (address, true),
            _ => (value.strip_prefix("tcp://").ok_or_else(invalid)?, false),
        };
        let address: std::net::SocketAddr = address.parse().map_err(|_| invalid())?;
        if value.len() > 256
            || address.port() == 0
            || address.ip().is_unspecified()
            || (v3 && !address.ip().is_loopback())
        {
            return Err(invalid());
        }
        Ok(if v3 {
            Self::TcpV3(address)
        } else {
            Self::Tcp(address)
        })
    }

    pub(crate) fn is_v3(&self) -> bool {
        match self {
            Self::TcpV3(_) => true,
            #[cfg(target_os = "ios")]
            Self::ProtectedV3(..) => true,
            _ => false,
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            Self::Unix(path) => path.display().to_string(),
            Self::Tcp(address) => format!("tcp://{address}"),
            Self::TcpV3(address) => format!("tcp+v3://{address}"),
            #[cfg(target_os = "ios")]
            Self::ProtectedV3(address, _) => format!("tls+v3://{address}"),
        }
    }

    pub(crate) fn connect(&self) -> Result<ClientStream, String> {
        let socket = match self {
            #[cfg(target_os = "ios")]
            Self::ProtectedV3(address, folder) => {
                return crate::ios_rio_profile::connect(folder, *address)
                    .map(|stream| ClientStream::Protected(Box::new(stream)))
                    .map_err(|error| error.to_string());
            }
            Self::Unix(path) => {
                super::inspect_endpoint(path)?;
                ClientStream::Unix(std::os::unix::net::UnixStream::connect(path).map_err(|_| {
                    "Rio is unavailable; start the separately configured native Rio service"
                        .to_string()
                })?)
            }
            Self::Tcp(address) | Self::TcpV3(address) => {
                let socket = std::net::TcpStream::connect_timeout(address, std::time::Duration::from_secs(5))
                    .map_err(|_| {
                        if self.is_v3() {
                            format!("Rio v3 is unavailable at {}; check the loopback listener and select Connect / Recover", self.label())
                        } else {
                            format!("Rio is unavailable at tcp://{address}; check the numeric Host endpoint (KIKI_RIO_CLIENT_ENDPOINT on desktop), Rio TCP listener and iOS Settings Local Network permission; explicitly Connect / Recover after restoring access")
                        }
                    })?;
                socket
                    .set_nodelay(true)
                    .map_err(|_| "Cannot configure Rio TCP socket".to_string())?;
                ClientStream::Tcp(socket)
            }
        };
        match &socket {
            ClientStream::Unix(s) => s.set_nonblocking(true),
            ClientStream::Tcp(s) => s.set_nonblocking(true),
            #[cfg(target_os = "ios")]
            ClientStream::Protected(_) => Ok(()),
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
    #[cfg(target_os = "ios")]
    Protected(Box<crate::protected_rio::AuthenticatedStream>),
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
            #[cfg(target_os = "ios")]
            Self::Protected(s) => s.read(bytes),
        }
    }
}
impl std::io::Write for ClientStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Unix(s) => s.write(bytes),
            Self::Tcp(s) => s.write(bytes),
            #[cfg(target_os = "ios")]
            Self::Protected(s) => s.write(bytes),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Unix(s) => s.flush(),
            Self::Tcp(s) => s.flush(),
            #[cfg(target_os = "ios")]
            Self::Protected(s) => s.flush(),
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

    #[test]
    fn v3_requires_macos_and_a_numeric_loopback_endpoint() {
        for address in ["127.0.0.1:7202", "[::1]:7202"] {
            let label = format!("tcp+v3://{address}");
            let selected = Endpoint::select(PathBuf::new(), Some(OsStr::new(&label)));
            if cfg!(target_os = "macos") {
                let endpoint = selected.unwrap();
                assert_eq!(endpoint.label(), label);
                assert!(endpoint.is_v3());
            } else {
                assert!(selected.is_err());
            }
        }
        for address in [
            "192.0.2.1:7202",
            "0.0.0.0:7202",
            "localhost:7202",
            "[::1]:0",
            "[::ffff:127.0.0.1]:7202",
            "127.0.0.1:7202/",
        ] {
            let label = format!("tcp+v3://{address}");
            assert!(
                Endpoint::select(PathBuf::new(), Some(OsStr::new(&label))).is_err(),
                "{label}"
            );
        }
    }
}
