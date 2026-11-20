//! Temporary, publication-confirmed contribution to the existing VR producer.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

/// The application fences the actual commit with its Settings lease.
pub trait DemoPublicationGate: Send + Sync {
    fn publish(&self, commit: &mut dyn FnMut() -> bool) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoStatus {
    Queued,
    Published,
    Unavailable,
    Removed,
}

/// Pinned operation receipt; it never owns the worker or resolves a successor.
pub struct HeadsetDemoOperation {
    cancelled: AtomicBool,
    status: Mutex<DemoStatus>,
    gate: Arc<dyn DemoPublicationGate>,
}

impl std::fmt::Debug for HeadsetDemoOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadsetDemoOperation")
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl HeadsetDemoOperation {
    pub fn new(gate: Arc<dyn DemoPublicationGate>) -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            status: Mutex::new(DemoStatus::Queued),
            gate,
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn status(&self) -> DemoStatus {
        *self.status.lock().expect("demo receipt")
    }
    pub(crate) fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub(crate) fn record(&self, status: DemoStatus) {
        *self.status.lock().expect("demo receipt") = status;
    }
    pub(crate) fn publish(&self, commit: &mut dyn FnMut() -> bool) -> bool {
        if self.cancelled() {
            return false;
        }
        self.gate.publish(&mut || !self.cancelled() && commit())
    }
}

#[derive(Debug)]
pub struct HeadsetDemoRequest {
    pub settings: crate::VrSettings,
    pub operation: Arc<HeadsetDemoOperation>,
}

impl Drop for HeadsetDemoRequest {
    fn drop(&mut self) {
        // A discarded queued request never reached the publisher. A published
        // contribution requires an explicit ordinary-only commit instead.
        if self.operation.status() == DemoStatus::Queued {
            self.operation.record(DemoStatus::Removed);
        }
    }
}
