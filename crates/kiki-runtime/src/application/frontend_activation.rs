//! Native admission for the dedicated Frontend host.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::create_private_stream;
#[cfg(target_os = "macos")]
mod wire;

#[cfg(target_os = "macos")]
pub use macos::{claim_or_notify, recover_stale, FrontendInstanceGuard, ShowRequest};
#[cfg(windows)]
pub use windows::{claim_or_notify, recover_stale, FrontendInstanceGuard, ShowRequest};

/// Admission must precede construction of the Frontend's product resources.
pub enum FrontendActivationAdmission {
    Primary(FrontendInstanceGuard),
    ActivatedExisting,
    Unproven(FrontendActivationFailure),
}

/// Diagnostics are deliberately independent of private descriptor contents.
#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum FrontendActivationFailure {
    #[error("Frontend activation is unsupported on this host")]
    Unsupported,
    #[error("the Frontend activation namespace is unavailable or unsafe")]
    Namespace,
    #[error("exclusive Frontend custody could not be established")]
    Custody,
    #[error("the existing Frontend did not confirm Show")]
    ShowUnconfirmed,
    #[error("Frontend activation cleanup could not be confirmed")]
    CleanupUnconfirmed,
}

/// This host cannot construct the exclusive guard.
#[cfg(not(any(target_os = "macos", windows)))]
pub struct FrontendInstanceGuard(std::convert::Infallible);

#[cfg(not(any(target_os = "macos", windows)))]
pub async fn claim_or_notify() -> FrontendActivationAdmission {
    FrontendActivationAdmission::Unproven(FrontendActivationFailure::Unsupported)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub async fn recover_stale() -> Result<(), FrontendActivationFailure> {
    Err(FrontendActivationFailure::Unsupported)
}
