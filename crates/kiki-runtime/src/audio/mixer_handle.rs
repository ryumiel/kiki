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
    #[cfg(any(windows, target_os = "macos"))]
    drops_at_begin: u64,
    #[cfg(any(windows, target_os = "macos"))]
    finished_source_samples: Option<u64>,
    #[cfg(any(windows, target_os = "macos"))]
    playback_epoch: Option<u64>,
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

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn estimated_sink(self: &Arc<Self>) -> Arc<dyn AudioPlaybackSink> {
        Arc::new(EstimatedMixerSink(self.clone()))
    }

    /// Keep the current writer installed across a nonblocking voice write.
    /// The callback polls native route health again at the publication point.
    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn with_voice_route<T>(
        &self,
        route: u64,
        write: impl FnOnce(&dyn Fn() -> bool) -> T,
    ) -> Option<T> {
        let state = self.state.lock();
        let table = state.writer.owner_table();
        (table.route_id() == route).then(|| write(&|| table.estimated_route_healthy()))
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn take_estimated_completion(&self, id: u64, route: u64) -> Option<u64> {
        let mut state = self.state.lock();
        let current = state.writer.owner_table();
        let record = state.records.get_mut(&id)?;
        if record.table.route_id() != route
            || !Arc::ptr_eq(&record.table, &current)
            || !record.table.has_estimated_completion(record.owner)
            || record.playback_epoch.is_none()
            || record.playback_epoch != record.table.eligible_playback_epoch()
        {
            return None;
        }
        record.finished_source_samples.take()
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
        #[cfg(any(windows, target_os = "macos"))]
        old_table.revoke_route();
        for record in state.records.values() {
            if Arc::ptr_eq(&record.table, &old_table) {
                old_writer.abort_owner(record.owner, AbortReason::DeviceReset);
            }
        }
        true
    }

    fn begin_owner(
        &self,
        #[cfg(any(windows, target_os = "macos"))] estimated: bool,
    ) -> Result<u64, PlaybackError> {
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
        #[cfg(any(windows, target_os = "macos"))]
        if estimated {
            state.writer.begin_estimated(owner)?;
        } else {
            state.writer.begin(owner)?;
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        state.writer.begin(owner)?;
        #[cfg(any(windows, target_os = "macos"))]
        let drops_at_begin = state.writer.drops.load(Ordering::Relaxed);
        #[cfg(any(windows, target_os = "macos"))]
        let playback_epoch = estimated.then(|| table.eligible_playback_epoch()).flatten();
        state.records.insert(
            epoch,
            Record {
                owner,
                table,
                produced: false,
                #[cfg(any(windows, target_os = "macos"))]
                drops_at_begin,
                #[cfg(any(windows, target_os = "macos"))]
                finished_source_samples: None,
                #[cfg(any(windows, target_os = "macos"))]
                playback_epoch,
            },
        );
        Ok(epoch)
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
        self.begin_owner(
            #[cfg(any(windows, target_os = "macos"))]
            false,
        )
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
        #[cfg(any(windows, target_os = "macos"))]
        let completed = (
            state.writer.drops.load(Ordering::Relaxed),
            state.writer.estimated_source_samples(),
        );
        let record = state
            .records
            .get_mut(&id)
            .expect("record retained while locked");
        record.produced = true;
        #[cfg(any(windows, target_os = "macos"))]
        if completed.0 == record.drops_at_begin {
            record.finished_source_samples = completed.1;
        }
        Ok(())
    }
    fn abort(&self, id: u64, why: AudioAbortReason) {
        let mut state = self.state.lock();
        if let Some(record) = state.records.get_mut(&id) {
            #[cfg(any(windows, target_os = "macos"))]
            {
                record.finished_source_samples = None;
            }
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

#[cfg(any(windows, target_os = "macos"))]
struct EstimatedMixerSink(Arc<MixerHandle>);

#[cfg(any(windows, target_os = "macos"))]
impl AudioPlaybackSink for EstimatedMixerSink {
    fn route(&self) -> Option<AudioRoute> {
        let table = self.0.state.lock().writer.owner_table();
        Some(AudioRoute {
            id: table.route_id(),
            healthy: table.estimated_route_healthy(),
            trusted: table.route_trusted(),
        })
    }
    fn begin(&self) -> Result<u64, PlaybackError> {
        self.0.begin_owner(true)
    }
    fn write_samples(&self, id: u64, pcm: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        self.0.write_samples(id, pcm)
    }
    fn finish(&self, id: u64) -> Result<(), PlaybackError> {
        self.0.finish(id)
    }
    fn abort(&self, id: u64, why: AudioAbortReason) {
        self.0.abort(id, why);
    }
    fn terminal(&self, id: u64) -> Option<AudioTerminal> {
        self.0.terminal(id)
    }
    fn terminal_snapshot(&self, id: u64) -> Option<AudioTerminalSnapshot> {
        self.0.terminal_snapshot(id)
    }
    fn release(&self, id: u64) {
        self.0.release(id);
    }
    fn progress(&self) -> u64 {
        self.0.progress()
    }
    fn pending(&self) -> u64 {
        self.0.pending()
    }
    fn has_output(&self, id: u64) -> bool {
        self.0.has_output(id)
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
#[test]
fn voice_route_permit_orders_mixer_swap_across_one_step() {
    use std::sync::Barrier;

    let (_output, initial) = super::mixer::AudioMixer::new_test(24_000);
    let (_replacement_output, replacement) = super::mixer::AudioMixer::new_test(24_000);
    let first_route = initial.owner_table().route_id();
    let replacement_route = replacement.owner_table().route_id();
    let mixer = MixerHandle::new(initial);
    let entry = Barrier::new(2);
    let attempted = Barrier::new(2);
    std::thread::scope(|scope| {
        let swap = scope.spawn(|| {
            entry.wait();
            let guarded = mixer.state.try_lock().is_none();
            attempted.wait();
            mixer.swap_state(replacement);
            guarded
        });
        let step = mixer.with_voice_route(first_route, |healthy| {
            entry.wait();
            attempted.wait();
            healthy()
        });
        assert_eq!(step, Some(true));
        assert!(swap.join().unwrap());
    });
    assert_eq!(
        mixer.with_voice_route(first_route, |healthy| healthy()),
        None
    );
    assert_eq!(
        mixer.with_voice_route(replacement_route, |healthy| healthy()),
        Some(true)
    );
}
