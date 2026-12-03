//! Result of observing a host-local Rio control endpoint.
use std::io;

pub(crate) enum LocalListener<T> {
    Connected(T),
    Absent(io::Error),
}

impl<T> LocalListener<T> {
    /// Classify only endpoint lookup and connect. Once connected, peer and
    /// protocol checks propagate their original errors.
    pub(crate) fn observe(open: io::Result<T>) -> io::Result<Self> {
        match open {
            Ok(connection) => Ok(Self::Connected(connection)),
            Err(error) if listener_absent(&error) => Ok(Self::Absent(error)),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn require(self) -> io::Result<T> {
        match self {
            Self::Connected(connection) => Ok(connection),
            Self::Absent(error) => Err(error),
        }
    }
}

#[cfg(windows)]
fn listener_absent(error: &io::Error) -> bool {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32)
}

#[cfg(target_os = "macos")]
fn listener_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
    )
}
