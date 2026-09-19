//! Output sink trait for atlas pixels and layout descriptors.
//!
//! `OverlayPublisher` abstracts the shared-memory output path so that
//! `VrBridge` can be tested with a no-op sink (`NullPublisher`) on any
//! platform, while the real `ShmProducer` is used in production on Windows.

use crate::protocol::{AtlasHeader, LayoutDescriptor};

/// Output sink for atlas pixels and layout descriptors.
///
/// Methods use `&self` (not `&mut self`) to match `ShmProducer`'s
/// interior-mutability pattern over the shared-memory mapping.
///
/// The v4 SHM implementation stages atlas writes and publishes a coherent
/// consumer-visible frame when `write_layout()` is called.
pub trait OverlayPublisher: Send {
    fn write_atlas(&self, pixels: &[u8], header: &AtlasHeader);
    /// Returns true only after a coherent consumer-visible frame is committed.
    fn write_layout(&self, layout: &LayoutDescriptor) -> bool;
    fn update_heartbeat(&self);
    /// Compatibility hook for older health-reporting call sites.
    ///
    /// Protocol v4 does not expose consumer liveness in shared memory. The
    /// default implementation therefore returns `0`/`INVALID_FRAME_REF`, and
    /// callers must not treat this as a heartbeat signal.
    fn consumer_heartbeat(&self) -> u64 {
        0
    }
}

/// No-op publisher for headless / test use. Always available on all platforms.
pub struct NullPublisher;

impl OverlayPublisher for NullPublisher {
    fn write_atlas(&self, _pixels: &[u8], _header: &AtlasHeader) {}
    fn write_layout(&self, _layout: &LayoutDescriptor) -> bool {
        false
    }
    fn update_heartbeat(&self) {}
}
