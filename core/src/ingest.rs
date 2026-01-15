use crate::context::ContextSnapshot;

pub struct IngestCoordinator;

impl IngestCoordinator {
    pub fn new() -> Self {
        Self
    }

    pub fn ingest_snapshot(&self) -> ContextSnapshot {
        let mut snapshot = ContextSnapshot::default();
        snapshot.update_phase();
        snapshot
    }
}
