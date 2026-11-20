//! Structured errors for the VR worker command boundary.

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VrWorkerError {
    #[error("VR worker retiring")]
    Retiring,
    #[error("VR worker command queue full")]
    QueueFull,
    #[error("VR worker disconnected")]
    Disconnected,
}
