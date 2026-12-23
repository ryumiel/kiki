//! The selected destination is configuration, never voice authority.
#[cfg(any(windows, target_os = "macos"))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(any(windows, target_os = "macos"))]
pub(crate) const MANAGED_LABEL: &str = "managed://local-rio";
#[cfg(any(windows, target_os = "macos"))]
pub(crate) const OWNED_GENERAL_LABEL: &str = "owned://general-rio";

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Endpoint {
    #[cfg(any(windows, target_os = "macos"))]
    Managed(PathBuf),
    #[cfg(any(windows, target_os = "macos"))]
    OwnedGeneral,
    TcpV4(std::net::SocketAddr),
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    ProtectedV4(std::net::SocketAddr, PathBuf),
}

impl Endpoint {
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    pub(crate) fn protected_address(value: &str) -> Option<std::net::SocketAddr> {
        let address: std::net::SocketAddr = value
            .strip_prefix("wss://")
            .map_or(Some(value), |v| v.strip_suffix("/voice"))?
            .parse()
            .ok()?;
        (!value.contains('%')
            && address.port() != 0
            && !address.ip().is_unspecified()
            && !address.ip().is_multicast())
        .then_some(address)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn local(path: PathBuf) -> Self {
        Self::Managed(path)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn select_frontend_local(default: &Path, requested: &str) -> Option<Self> {
        (requested == MANAGED_LABEL || default.to_string_lossy() == requested)
            .then(|| Self::local(default.to_path_buf()))
    }

    pub(crate) fn select(value: &std::ffi::OsStr) -> Result<Self, String> {
        let invalid = || {
            let hint = if cfg!(target_os = "macos") {
                " or specify ws://127.0.0.1:7202/voice for a numeric loopback listener"
            } else {
                ""
            };
            format!("Invalid KIKI_RIO_CLIENT_ENDPOINT: tcp:// is no longer supported. Unset it for managed Rio{hint}.")
        };
        let value = value.to_str().ok_or_else(invalid)?;
        if !cfg!(target_os = "macos") || value.len() > 256 || value.contains('%') {
            return Err(invalid());
        }
        let address: std::net::SocketAddr = value
            .strip_prefix("ws://")
            .and_then(|s| s.strip_suffix("/voice"))
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        if address.port() == 0 || !address.ip().is_loopback() {
            return Err(invalid());
        }
        Ok(Self::TcpV4(address))
    }
    pub(crate) fn is_owned_general(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        {
            matches!(self, Self::OwnedGeneral)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            false
        }
    }

    pub(crate) fn label(&self) -> String {
        match self {
            #[cfg(any(windows, target_os = "macos"))]
            Self::Managed(_) => MANAGED_LABEL.into(),
            #[cfg(any(windows, target_os = "macos"))]
            Self::OwnedGeneral => OWNED_GENERAL_LABEL.into(),
            Self::TcpV4(address) => format!("ws://{address}/voice"),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            Self::ProtectedV4(address, _) => format!("wss://{address}/voice"),
        }
    }

    pub(crate) fn connect(&self) -> Result<ClientStream, String> {
        match self {
            #[cfg(target_os = "ios")]
            Self::ProtectedV4(address, folder) => crate::ios_rio_profile::connect(folder, *address)
                .map(|stream| ClientStream::Protected(Box::new(stream)))
                .map_err(|error| error.to_string()),
            #[cfg(any(windows, target_os = "macos"))]
            Self::ProtectedV4(address, folder) => {
                crate::desktop_rio_profile::connect_frontend(folder, *address)
                    .map(|stream| ClientStream::Protected(Box::new(stream)))
                    .map_err(|error| error.to_string())
            }
            #[cfg(any(windows, target_os = "macos"))]
            Self::Managed(_) => Err("Managed Rio requires a verified voice socket".into()),
            #[cfg(any(windows, target_os = "macos"))]
            Self::OwnedGeneral => Err("Run General Rio to attach a new owned connection".into()),
            Self::TcpV4(address) => {
                let socket = std::net::TcpStream::connect_timeout(
                    address,
                    std::time::Duration::from_secs(5),
                )
                .map_err(|_| {
                    format!(
                        "Rio v4 is unavailable at {}; check the loopback listener and select Connect / Recover",
                        self.label()
                    )
                })?;
                socket
                    .set_nodelay(true)
                    .map_err(|_| "Cannot configure Rio TCP socket".to_string())?;
                socket
                    .set_nonblocking(true)
                    .map_err(|_| "Cannot configure Rio client socket".to_string())?;
                Ok(ClientStream::Tcp(socket))
            }
        }
    }
}

pub(crate) enum ClientStream {
    #[cfg_attr(not(test), allow(dead_code))]
    Voice(Box<super::voice_v4::Voice>),
    Tcp(std::net::TcpStream),
    #[cfg(any(windows, target_os = "macos"))]
    OwnedGeneral(
        std::net::TcpStream,
        kiki_runtime::supervisor::process::RioLaunchRetirement,
    ),
    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    Protected(Box<crate::protected_rio::AuthenticatedStream>),
}

impl ClientStream {
    pub(super) fn transport(&self) -> &Self {
        match self {
            Self::Voice(ws) => ws.transport(),
            stream => stream,
        }
    }
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn general_retirement(
        &self,
    ) -> Option<&kiki_runtime::supervisor::process::RioLaunchRetirement> {
        match self.transport() {
            Self::OwnedGeneral(_, retirement) => Some(retirement),
            _ => None,
        }
    }

    pub(crate) fn shared_conversation(&self) -> bool {
        match self.transport() {
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            Self::Protected(stream) => stream.shared_conversation(),
            #[cfg(any(windows, target_os = "macos"))]
            Self::OwnedGeneral(..) => true,
            _ => false,
        }
    }
}

impl std::io::Read for ClientStream {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Voice(_) => Err(std::io::ErrorKind::Unsupported.into()),
            Self::Tcp(s) => s.read(bytes),
            #[cfg(any(windows, target_os = "macos"))]
            Self::OwnedGeneral(s, retirement) => retirement.while_active(|| s.read(bytes)),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            Self::Protected(s) => s.read(bytes),
        }
    }
}
impl std::io::Write for ClientStream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Voice(_) => Err(std::io::ErrorKind::Unsupported.into()),
            Self::Tcp(s) => s.write(bytes),
            #[cfg(any(windows, target_os = "macos"))]
            Self::OwnedGeneral(s, retirement) => retirement.while_active(|| s.write(bytes)),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            Self::Protected(s) => s.write(bytes),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Voice(_) => Err(std::io::ErrorKind::Unsupported.into()),
            Self::Tcp(s) => s.flush(),
            #[cfg(any(windows, target_os = "macos"))]
            Self::OwnedGeneral(s, retirement) => retirement.while_active(|| s.flush()),
            #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
            Self::Protected(s) => s.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn frontend_recovers_the_default_local_target_without_rediscovering_remote_targets() {
        let local = Path::new("/private/tmp/runtime/rio-client/control.sock");
        let default = local.to_string_lossy();
        assert_eq!(
            Endpoint::local(local.to_path_buf()),
            Endpoint::Managed(local.to_path_buf())
        );
        for saved in [default.as_ref(), MANAGED_LABEL] {
            assert_eq!(
                Endpoint::select_frontend_local(local, saved),
                Some(Endpoint::Managed(local.to_path_buf()))
            );
        }
        let remote = "tcp://192.0.2.1:7202";
        assert!(Endpoint::select_frontend_local(local, remote).is_none());
        assert!(Endpoint::select(OsStr::new(remote)).is_err());
    }

    #[test]
    fn rejects_legacy_tcp_even_on_loopback() {
        for address in ["127.0.0.1:7202", "[::1]:7202", "192.0.2.1:7202"] {
            let target = format!("tcp://{address}");
            assert!(Endpoint::select(OsStr::new(&target))
                .unwrap_err()
                .contains("tcp:// is no longer supported"));
            assert!(Endpoint::protected_address(&target).is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_endpoint_is_invalid_instead_of_absent() {
        use std::os::unix::ffi::OsStrExt;
        assert!(Endpoint::select(OsStr::from_bytes(b"tcp://\xff:7202")).is_err());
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
            let result = Endpoint::select(OsStr::new(value));
            assert!(
                result.unwrap_err().contains("KIKI_RIO_CLIENT_ENDPOINT"),
                "{value}"
            );
        }
    }

    #[test]
    fn v4_requires_macos_and_a_numeric_loopback_endpoint() {
        for invalid in [
            "tcp+v3://127.0.0.1:7202",
            "ws://127.0.0.1:7202",
            "ws://127.0.0.1:7202/audio",
            "ws://127.0.0.1:7202/voice?x",
            "ws://127.0.0.1:7202/voice#x",
            "ws://[::1%2]:7202/voice",
        ] {
            assert!(Endpoint::select(OsStr::new(invalid)).is_err(), "{invalid}");
        }
        for address in ["127.0.0.1:7202", "[::1]:7202"] {
            let label = format!("ws://{address}/voice");
            let selected = Endpoint::select(OsStr::new(&label));
            if cfg!(target_os = "macos") {
                let endpoint = selected.unwrap();
                assert_eq!(endpoint.label(), label);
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
            let label = format!("ws://{address}/voice");
            assert!(Endpoint::select(OsStr::new(&label)).is_err(), "{label}");
        }
    }

    #[cfg(any(windows, target_os = "macos", target_os = "ios"))]
    #[test]
    fn protected_voice_requires_a_numeric_authority_and_exact_resource() {
        assert_eq!(
            Endpoint::protected_address("wss://[::1]:7202/voice"),
            Some("[::1]:7202".parse().unwrap())
        );
        for invalid in [
            "tls+v3://127.0.0.1:7202",
            "wss://127.0.0.1:7202",
            "wss://127.0.0.1:7202/voice/",
            "wss://127.0.0.1:7202/voice?x",
            "wss://127.0.0.1:7202/voice#x",
            "wss://localhost:7202/voice",
            "wss://user@127.0.0.1:7202/voice",
            "wss://224.0.0.1:7202/voice",
            "wss://[::1%2]:7202/voice",
        ] {
            assert_eq!(Endpoint::protected_address(invalid), None, "{invalid}");
        }
    }
}
