use crate::error::PlaybackError;
use crate::runtime::{
    AudioAbortReason, AudioPlaybackSink, AudioRoute, AudioTerminal, AudioTerminalSnapshot,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};

use super::mixer::RioWriteState;
use super::owner::{AbortReason, Owner, OwnerState, OwnerTable, MAX_EPOCH, OWNER_CAPACITY};

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

struct Record {
    owner: Owner,
    table: Arc<OwnerTable>,
    produced: bool,
}
struct State {
    writer: RioWriteState,
    records: HashMap<u64, Record>,
}

/// Serializes writer transactions and owner registry changes outside the callback.
pub struct MixerHandle {
    state: Mutex<State>,
}

impl Drop for MixerHandle {
    fn drop(&mut self) {
        let state = self.state.get_mut();
        for record in state.records.values() {
            record.table.abort(record.owner, AbortReason::Shutdown);
        }
    }
}

impl MixerHandle {
    pub fn new(state: RioWriteState) -> Self {
        Self {
            state: Mutex::new(State {
                writer: state,
                records: HashMap::new(),
            }),
        }
    }

    /// Revoke the old table before installing a new writer. Retained records
    /// keep the old table alive until their outcomes have been submitted.
    pub fn swap_state(&self, new_state: RioWriteState) {
        self.swap_state_with(|current| Some(std::mem::replace(current, new_state)));
    }

    /// Acquire writer custody before calling the publication decision. Revoke
    /// displaced owners after that decision has released its own lock.
    pub(crate) fn swap_state_with(
        &self,
        publish: impl FnOnce(&mut RioWriteState) -> Option<RioWriteState>,
    ) -> bool {
        let mut state = self.state.lock();
        let Some(mut old_writer) = publish(&mut state.writer) else {
            return false;
        };
        let old_table = old_writer.owner_table();
        #[cfg(windows)]
        old_table.revoke_route();
        for record in state.records.values() {
            if Arc::ptr_eq(&record.table, &old_table) {
                old_writer.abort_owner(record.owner, AbortReason::DeviceReset);
            }
        }
        true
    }
}

fn reason(reason: AudioAbortReason) -> AbortReason {
    match reason {
        AudioAbortReason::Interrupted => AbortReason::Interrupted,
        AudioAbortReason::Incomplete => AbortReason::Incomplete,
        AudioAbortReason::TransportLost => AbortReason::TransportLost,
        AudioAbortReason::DeviceReset => AbortReason::DeviceReset,
        AudioAbortReason::DeviceStalled => AbortReason::DeviceStalled,
        AudioAbortReason::DeliveryTimeout => AbortReason::DeliveryTimeout,
        AudioAbortReason::ProtocolError => AbortReason::ProtocolError,
        AudioAbortReason::Shutdown => AbortReason::Shutdown,
    }
}
fn terminal_reason(reason: AbortReason) -> AudioAbortReason {
    match reason {
        AbortReason::Interrupted => AudioAbortReason::Interrupted,
        AbortReason::Incomplete => AudioAbortReason::Incomplete,
        AbortReason::TransportLost => AudioAbortReason::TransportLost,
        AbortReason::DeviceReset => AudioAbortReason::DeviceReset,
        AbortReason::DeviceStalled => AudioAbortReason::DeviceStalled,
        AbortReason::DeliveryTimeout => AudioAbortReason::DeliveryTimeout,
        AbortReason::ProtocolError => AudioAbortReason::ProtocolError,
        AbortReason::Shutdown => AudioAbortReason::Shutdown,
    }
}

impl AudioPlaybackSink for MixerHandle {
    fn route(&self) -> Option<AudioRoute> {
        #[cfg(not(windows))]
        {
            None
        }
        #[cfg(windows)]
        {
            let table = self.state.lock().writer.owner_table();
            Some(AudioRoute {
                id: table.route_id(),
                healthy: table.route_healthy(),
                trusted: table.route_trusted(),
            })
        }
    }
    fn begin(&self) -> Result<u64, PlaybackError> {
        let mut state = self.state.lock();
        let table = state.writer.owner_table();
        let slot = (0..OWNER_CAPACITY)
            .find(|slot| {
                !state
                    .records
                    .values()
                    .any(|record| Arc::ptr_eq(&record.table, &table) && record.owner.slot == *slot)
            })
            .ok_or(PlaybackError::OwnerCapacity)?;
        let epoch = NEXT_EPOCH
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |next| {
                (next <= MAX_EPOCH).then_some(next + 1)
            })
            .map_err(|_| PlaybackError::EpochExhausted)?;
        let owner = Owner { slot, epoch };
        state.writer.begin(owner)?;
        state.records.insert(
            epoch,
            Record {
                owner,
                table,
                produced: false,
            },
        );
        Ok(epoch)
    }
    fn write_samples(&self, id: u64, pcm: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        let waiting = std::time::Instant::now();
        let mut state = self.state.lock();
        state
            .writer
            .record_lock_wait(waiting.elapsed().as_micros() as u64);
        let owner = state.records.get(&id).ok_or("unknown audio owner")?.owner;
        if !state.writer.is_current(owner) {
            return Err("audio owner is not open".into());
        }
        let result = state.writer.write_samples(pcm);
        let produced = state.writer.has_produced();
        state
            .records
            .get_mut(&id)
            .expect("record retained while locked")
            .produced = produced;
        result
    }
    fn finish(&self, id: u64) -> Result<(), PlaybackError> {
        let mut state = self.state.lock();
        let owner = state
            .records
            .get(&id)
            .ok_or(PlaybackError::UnknownOwner { owner: id })?
            .owner;
        if !state.writer.is_current(owner) {
            return Err(PlaybackError::OwnerNotOpen { owner: id });
        }
        state.writer.finish()?;
        state
            .records
            .get_mut(&id)
            .expect("record retained while locked")
            .produced = true;
        Ok(())
    }
    fn abort(&self, id: u64, why: AudioAbortReason) {
        let mut state = self.state.lock();
        if let Some(record) = state.records.get(&id) {
            let owner = record.owner;
            let table = record.table.clone();
            if Arc::ptr_eq(&table, &state.writer.owner_table()) {
                state.writer.abort_owner(owner, reason(why));
            } else {
                table.abort(owner, reason(why));
            }
        }
    }
    fn terminal(&self, id: u64) -> Option<AudioTerminal> {
        let state = self.state.lock();
        let record = state.records.get(&id)?;
        match record.table.state(record.owner)? {
            OwnerState::Drained => Some(AudioTerminal::Drained),
            OwnerState::Aborted(why) => Some(AudioTerminal::Aborted(terminal_reason(why))),
            _ => None,
        }
    }
    fn terminal_snapshot(&self, id: u64) -> Option<AudioTerminalSnapshot> {
        let state = self.state.lock();
        let record = state.records.get(&id)?;
        let outcome = match record.table.state(record.owner)? {
            OwnerState::Drained => AudioTerminal::Drained,
            OwnerState::Aborted(why) => AudioTerminal::Aborted(terminal_reason(why)),
            _ => return None,
        };
        let checkpoint = record
            .table
            .terminal_checkpoint(record.owner)
            .map(|ticks| u64::from(ticks) * 240);
        Some(AudioTerminalSnapshot {
            outcome,
            checkpoint,
        })
    }
    fn release(&self, id: u64) {
        let mut state = self.state.lock();
        if state.records.get(&id).is_some_and(|record| {
            matches!(
                record.table.state(record.owner),
                Some(OwnerState::Drained | OwnerState::Aborted(_))
            )
        }) {
            state.records.remove(&id);
        }
    }
    fn progress(&self) -> u64 {
        self.state.lock().writer.owner_table().progress()
    }
    fn pending(&self) -> u64 {
        self.state.lock().writer.owner_table().pending()
    }
    fn has_output(&self, id: u64) -> bool {
        self.state
            .lock()
            .records
            .get(&id)
            .is_some_and(|record| record.produced)
    }
}
