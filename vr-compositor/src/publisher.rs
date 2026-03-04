//! Output sink trait for atlas pixels and layout descriptors.
//!
//! `OverlayPublisher` abstracts the shared-memory output path so that
//! `VrBridge` can be tested with a no-op sink (`NullPublisher`) on any
//! platform, while the real `ShmProducer` is used in production on Windows.

use crate::protocol::{AtlasHeader, LayoutDescriptor};

/// Output sink for atlas pixels and layout descriptors.
///
/// Methods use `&self` (not `&mut self`) to match `ShmProducer`'s
/// interior-mutability pattern (raw pointer ops + atomic triple-buffer).
pub trait OverlayPublisher: Send {
    fn write_atlas(&self, pixels: &[u8], header: &AtlasHeader);
    fn write_layout(&self, layout: &LayoutDescriptor);
    fn update_heartbeat(&self);
    /// Read the consumer heartbeat counter (written by C++ renderer).
    /// Returns 0 if the consumer has never written.
    fn consumer_heartbeat(&self) -> u64 {
        0
    }
}

/// No-op publisher for headless / test use. Always available on all platforms.
pub struct NullPublisher;

impl OverlayPublisher for NullPublisher {
    fn write_atlas(&self, _pixels: &[u8], _header: &AtlasHeader) {}
    fn write_layout(&self, _layout: &LayoutDescriptor) {}
    fn update_heartbeat(&self) {}
}
