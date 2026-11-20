//! Local administration, independent of Core–Rio and native media protocols.
//! Domain owners retain validation and mutation custody. Observation starts no devices.
#[cfg(any(target_os = "macos", windows))]
mod client;
#[cfg(target_os = "macos")]
mod endpoint;
#[cfg(windows)]
#[path = "endpoint_windows.rs"]
mod endpoint;
#[cfg(windows)]
mod endpoint_windows_native;
#[cfg(windows)]
pub use endpoint_windows_native::StoppedAdminReservation;
#[cfg(windows)]
pub use endpoint_windows_native::{PeerProcess, RetirementObserver, RetirementSignal};
mod projection;
#[cfg(any(target_os = "macos", windows))]
mod server;
mod wire;

#[cfg(any(target_os = "macos", windows))]
pub use client::{AdminClient, Observation, ObservationStatus};
#[cfg(any(target_os = "macos", windows))]
pub use endpoint::{Credential, Endpoint};
pub use projection::{Identity, Projection, ProjectionOwner};
#[cfg(any(target_os = "macos", windows))]
pub use server::{AdminOwner, AdminServer, BoundAdminServer};
pub use wire::{AdminError, DomainReply, Limits, Request};

/// Local administration has no network fallback or unqualified Unix portability claim.
pub fn supported_host() -> bool {
    cfg!(any(target_os = "macos", windows))
}

#[cfg(any(target_os = "macos", windows))]
fn credential_matches(expected: &str, actual: &str) -> bool {
    let a = expected.as_bytes();
    let b = actual.as_bytes();
    let mut difference = a.len() ^ b.len();
    for i in 0..2048 {
        difference |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    difference == 0
}
