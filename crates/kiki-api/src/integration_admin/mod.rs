//! Local administration, independent of Core–Rio and native media protocols.
//! Domain owners retain validation and mutation custody. Observation starts no devices.
#[cfg(target_os = "macos")]
mod client;
#[cfg(target_os = "macos")]
mod endpoint;
mod projection;
#[cfg(target_os = "macos")]
mod server;
mod wire;

#[cfg(target_os = "macos")]
pub use client::{AdminClient, Observation, ObservationStatus};
#[cfg(target_os = "macos")]
pub use endpoint::{Credential, Endpoint};
pub use projection::{Identity, Projection, ProjectionOwner};
#[cfg(target_os = "macos")]
pub use server::{AdminOwner, AdminServer, BoundAdminServer};
pub use wire::{AdminError, DomainReply, Limits, Request};

/// Local administration has no network fallback or unqualified Unix portability claim.
pub fn supported_host() -> bool {
    cfg!(target_os = "macos")
}
