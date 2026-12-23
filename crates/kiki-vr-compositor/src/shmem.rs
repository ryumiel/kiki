//! Windows named shared memory producer/consumer for VR overlay IPC.
//!
//! Protocol v4 publishes coherent atlas+layout frames into four shared-memory
//! slots. Consumers reserve the latest published frame by role and validate the
//! slot with seqlock markers before consuming it.

use std::io;
use std::mem;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use log::{debug, warn};
use windows::core::HSTRING;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};

use crate::protocol::{
    frame_sequence, frame_slot_index, pack_frame_ref, AtlasHeader, FrameSlot, LayoutDescriptor,
    ShmBlock, ShmHeader, ATLAS_PIXEL_BYTES, FRAME_SLOT_COUNT, INVALID_FRAME_REF, SHM_MAGIC,
    SHM_VERSION,
};
use crate::publisher::OverlayPublisher;

pub const DEFAULT_SHM_NAME: &str = "Local\\KikiVROverlay";
const INITIAL_PRODUCER_SESSION_ID: u64 = 1;
const MAX_ACQUIRE_ATTEMPTS: usize = 8;
const ACQUIRE_YIELD_AFTER_ATTEMPTS: usize = 2;
const ACQUIRE_SLEEP_AFTER_ATTEMPTS: usize = 5;
const ACQUIRE_SLEEP_DURATION: Duration = Duration::from_micros(50);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerRole {
    OpenXr,
    Preview,
}

struct ProducerState {
    staged_header: AtlasHeader,
    staged_pixels: Vec<u8>,
    next_frame_sequence: u64,
}

pub struct ShmProducer {
    handle: HANDLE,
    ptr: *mut ShmBlock,
    state: Mutex<ProducerState>,
}

// SAFETY: shared memory writes are serialized through the producer mutex.
unsafe impl Send for ShmProducer {}

impl ShmProducer {
    fn lock_state(&self) -> MutexGuard<'_, ProducerState> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                warn!(
                    "vr shmem producer state mutex was poisoned; recovering staged atlas/layout state"
                );
                poisoned.into_inner()
            }
        }
    }

    pub fn new(name: &str) -> io::Result<Self> {
        let size = mem::size_of::<ShmBlock>();
        let wide_name = HSTRING::from(name);

        unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size as u32,
                &wide_name,
            )
            .map_err(|e| io::Error::other(e.to_string()))?;

            let mapping_already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);

            if view.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }

            let ptr = view.Value as *mut ShmBlock;

            let next_frame_sequence = if mapping_already_exists
                && (*ptr).header.magic == SHM_MAGIC
                && (*ptr).header.version == SHM_VERSION
            {
                warn!(
                    "vr shmem producer remapping existing v4 mapping; protocol assumes only one active producer epoch at a time"
                );
                remap_existing_mapping(ptr)
            } else {
                initialize_new_mapping(ptr, size);
                1
            };

            Ok(Self {
                handle,
                ptr,
                state: Mutex::new(ProducerState {
                    staged_header: AtlasHeader::default(),
                    staged_pixels: vec![0; ATLAS_PIXEL_BYTES],
                    next_frame_sequence,
                }),
            })
        }
    }

    pub fn write_atlas(&self, pixels: &[u8], header: &AtlasHeader) {
        let mut state = self.lock_state();
        state.staged_header = *header;
        let len = pixels.len().min(state.staged_pixels.len());
        state.staged_pixels[..len].copy_from_slice(&pixels[..len]);
        if len < state.staged_pixels.len() {
            state.staged_pixels[len..].fill(0);
        }
    }

    /// Publishes the next coherent frame using the most recently staged atlas.
    ///
    /// Protocol v4 uses latest-frame semantics: if every slot is unavailable
    /// because it is the latest published slot or is reserved by a consumer,
    /// the producer drops this update and expects the caller to try again on a
    /// later frame instead of blocking or overwriting protected data.
    pub fn write_layout(&self, layout: &LayoutDescriptor) -> bool {
        let mut state = self.lock_state();
        let ProducerState {
            staged_header,
            staged_pixels,
            next_frame_sequence,
        } = &mut *state;

        let Some(slot_index) = self.find_available_slot() else {
            warn!("vr shmem publish dropped: no reusable frame slot available for v4 publication");
            return false;
        };

        unsafe {
            let block = &mut *self.ptr;
            let header = &block.header;
            let producer_session_id = header.producer_session_id.load(Ordering::SeqCst);
            let frame_ref = pack_frame_ref(*next_frame_sequence, slot_index);
            if frame_ref == INVALID_FRAME_REF {
                warn!(
                    "vr shmem publish dropped: invalid v4 frame ref inputs sequence={} slot={}",
                    *next_frame_sequence, slot_index
                );
                return false;
            }
            publish_frame_to_slot(
                &mut block.slots[slot_index],
                *staged_header,
                staged_pixels,
                layout,
                frame_ref,
                producer_session_id,
            );
            header
                .latest_published_ref
                .store(frame_ref, Ordering::SeqCst);
            *next_frame_sequence = next_frame_sequence.saturating_add(1);
        }
        true
    }

    pub fn update_heartbeat(&self) {}

    pub fn consumer_heartbeat(&self) -> u64 {
        // Protocol v4 intentionally separates reservations from liveness.
        INVALID_FRAME_REF
    }

    pub fn is_consumer_alive(&self) -> bool {
        false
    }

    pub fn latest_published_ref(&self) -> u64 {
        unsafe {
            (*self.ptr)
                .header
                .latest_published_ref
                .load(Ordering::SeqCst)
        }
    }

    pub fn producer_session_id(&self) -> u64 {
        unsafe {
            (*self.ptr)
                .header
                .producer_session_id
                .load(Ordering::SeqCst)
        }
    }

    /// Returns the first reusable slot for a new coherent frame publication.
    ///
    /// When every slot is protected by the latest published frame or an active
    /// consumer reservation, protocol v4 intentionally exposes no reusable
    /// slot and the caller drops the pending update.
    ///
    /// The producer does not consult slot seqlock state here because protocol
    /// v4 assumes exactly one producer. A slot that is mid-write belongs to the
    /// current producer call path and cannot be concurrently claimed by another
    /// producer. If Kiki ever introduces more than one producer, this selection
    /// rule and the wider protocol would need a redesign rather than reuse.
    pub fn find_available_slot(&self) -> Option<usize> {
        unsafe {
            let header = &(*self.ptr).header;
            let latest_published_ref = header.latest_published_ref.load(Ordering::SeqCst);
            let latest_slot = reserved_slot(latest_published_ref);
            let openxr_slot = reserved_slot(header.openxr_reservation_ref.load(Ordering::SeqCst));
            let preview_slot = reserved_slot(header.preview_reservation_ref.load(Ordering::SeqCst));

            let available = (0..FRAME_SLOT_COUNT).find(|slot_index| {
                Some(*slot_index) != latest_slot
                    && Some(*slot_index) != openxr_slot
                    && Some(*slot_index) != preview_slot
            });

            if available.is_none() {
                debug!(
                    "vr shmem slot exhaustion: latest={latest_slot:?} openxr={openxr_slot:?} preview={preview_slot:?}"
                );
            }

            available
        }
    }
}

impl OverlayPublisher for ShmProducer {
    fn write_atlas(&self, pixels: &[u8], header: &AtlasHeader) {
        self.write_atlas(pixels, header);
    }

    fn write_layout(&self, layout: &LayoutDescriptor) -> bool {
        self.write_layout(layout)
    }

    fn update_heartbeat(&self) {
        self.update_heartbeat();
    }

    fn consumer_heartbeat(&self) -> u64 {
        self.consumer_heartbeat()
    }
}

impl Drop for ShmProducer {
    fn drop(&mut self) {
        unsafe {
            let addr = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr as *mut _,
            };
            let _ = UnmapViewOfFile(addr);
            let _ = CloseHandle(self.handle);
        }
    }
}

pub struct ShmConsumer {
    handle: HANDLE,
    ptr: *const ShmBlock,
    role: ConsumerRole,
}

// SAFETY: consumer reads are synchronized by per-role reservations and slot seqlocks.
unsafe impl Send for ShmConsumer {}

impl ShmConsumer {
    pub fn open(name: &str, role: ConsumerRole) -> io::Result<Self> {
        let size = mem::size_of::<ShmBlock>();
        let wide_name = HSTRING::from(name);

        // SAFETY: Windows aligns offset-zero views to the allocation granularity.
        // Only the two u32 fields before `flags` in the repr(C) header are read
        // from the prefix, and both are copied before unmapping. The same handle
        // stays open until failure or transfer with a full-sized view to Self.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &wide_name)
                .map_err(|e| io::Error::new(io::ErrorKind::NotFound, e.to_string()))?;

            // Older producers may have a smaller block. Check the common prefix
            // before requiring the full v4 view, keeping the same mapping handle.
            let prefix_size = mem::offset_of!(ShmHeader, flags);
            let prefix = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, prefix_size);
            if prefix.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }

            let header = prefix.Value.cast::<ShmHeader>();
            let (magic, version) = ((*header).magic, (*header).version);
            let _ = UnmapViewOfFile(prefix);
            if magic != SHM_MAGIC {
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid magic: expected 0x{SHM_MAGIC:08X}, got 0x{magic:08X}"),
                ));
            }
            if version != SHM_VERSION {
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("version mismatch: expected {SHM_VERSION}, got {version}"),
                ));
            }

            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);
            if view.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }
            let ptr = view.Value as *const ShmBlock;
            Ok(Self { handle, ptr, role })
        }
    }

    pub fn open_preview(name: &str) -> io::Result<Self> {
        Self::open(name, ConsumerRole::Preview)
    }

    pub fn open_openxr(name: &str) -> io::Result<Self> {
        Self::open(name, ConsumerRole::OpenXr)
    }

    /// Attempts to reserve and validate the latest published frame.
    ///
    /// Returns `None` when no published frame exists for the current epoch or
    /// when the slot could not be stably reserved within the bounded retry
    /// window. Callers are expected to retry on a later tick; protocol v4 does
    /// not guarantee delivery of every intermediate frame.
    pub fn acquire_latest_frame(&mut self) -> Option<AcquiredFrame<'_>> {
        let reservation = self.reservation_ref();
        for attempt in 0..MAX_ACQUIRE_ATTEMPTS {
            unsafe {
                let header = &(*self.ptr).header;
                let producer_session_id = header.producer_session_id.load(Ordering::SeqCst);
                let latest_published_ref = header.latest_published_ref.load(Ordering::SeqCst);

                if producer_session_id == 0 || decode_frame_ref(latest_published_ref).is_none() {
                    reservation.store(INVALID_FRAME_REF, Ordering::SeqCst);
                    return None;
                }

                reservation.store(latest_published_ref, Ordering::SeqCst);

                let confirmed_session_id = header.producer_session_id.load(Ordering::SeqCst);
                let confirmed_frame_ref = header.latest_published_ref.load(Ordering::SeqCst);
                if confirmed_session_id != producer_session_id
                    || confirmed_frame_ref != latest_published_ref
                {
                    reservation.store(INVALID_FRAME_REF, Ordering::SeqCst);
                    spin_wait(attempt);
                    continue;
                }

                if self.slot_matches_reservation(latest_published_ref, producer_session_id) {
                    return Some(AcquiredFrame {
                        consumer: self,
                        reserved_frame_ref: latest_published_ref,
                        reserved_session_id: producer_session_id,
                    });
                }

                reservation.store(INVALID_FRAME_REF, Ordering::SeqCst);
                spin_wait(attempt);
            }
        }

        debug!(
            "vr shmem acquire gave up after {} attempts for role {:?}",
            MAX_ACQUIRE_ATTEMPTS, self.role
        );
        None
    }

    fn clear_reservation(&mut self) {
        self.reservation_ref()
            .store(INVALID_FRAME_REF, Ordering::SeqCst);
    }

    pub fn is_alive(&self) -> bool {
        self.heartbeat() != INVALID_FRAME_REF
    }

    pub fn heartbeat(&self) -> u64 {
        unsafe {
            (*self.ptr)
                .header
                .latest_published_ref
                .load(Ordering::SeqCst)
        }
    }

    pub fn latest_published_ref(&self) -> u64 {
        self.heartbeat()
    }

    pub fn producer_session_id(&self) -> u64 {
        unsafe {
            (*self.ptr)
                .header
                .producer_session_id
                .load(Ordering::SeqCst)
        }
    }

    pub fn current_reservation_ref(&self) -> u64 {
        self.reservation_ref().load(Ordering::SeqCst)
    }

    fn slot_matches_reservation(&self, frame_ref: u64, session_id: u64) -> bool {
        let Some((_, slot_index)) = decode_frame_ref(frame_ref) else {
            return false;
        };

        unsafe {
            let header = &(*self.ptr).header;
            let slot = &(*self.ptr).slots[slot_index];
            let begin = slot.write_seq_begin.load(Ordering::SeqCst);
            let end = slot.write_seq_end.load(Ordering::SeqCst);

            begin == end
                && begin.is_multiple_of(2)
                && slot.frame_ref == frame_ref
                && slot.frame_session_id == session_id
                && self.reservation_ref().load(Ordering::SeqCst) == frame_ref
                && header.producer_session_id.load(Ordering::SeqCst) == session_id
        }
    }

    fn reservation_ref(&self) -> &std::sync::atomic::AtomicU64 {
        unsafe {
            let header = &(*self.ptr).header;
            match self.role {
                ConsumerRole::OpenXr => &header.openxr_reservation_ref,
                ConsumerRole::Preview => &header.preview_reservation_ref,
            }
        }
    }
}

impl Drop for ShmConsumer {
    fn drop(&mut self) {
        self.clear_reservation();
        unsafe {
            let addr = MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr as *mut _,
            };
            let _ = UnmapViewOfFile(addr);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[must_use = "holding the frame keeps its slot reserved until it is dropped"]
pub struct AcquiredFrame<'a> {
    consumer: &'a mut ShmConsumer,
    reserved_frame_ref: u64,
    reserved_session_id: u64,
}

pub struct OwnedFrameSnapshot {
    pub frame_ref: u64,
    pub frame_session_id: u64,
    pub atlas_header: AtlasHeader,
    pub pixels: Vec<u8>,
    pub layout: LayoutDescriptor,
}

impl Default for OwnedFrameSnapshot {
    fn default() -> Self {
        Self {
            frame_ref: INVALID_FRAME_REF,
            frame_session_id: 0,
            atlas_header: AtlasHeader::default(),
            pixels: Vec::new(),
            layout: LayoutDescriptor::default(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FrameSnapshotMetadata {
    pub frame_ref: u64,
    pub frame_session_id: u64,
    pub atlas_header: AtlasHeader,
    pub layout: LayoutDescriptor,
}

impl AcquiredFrame<'_> {
    /// The reservation is released when this value is dropped.
    ///
    /// Normal Rust unwinding drops the frame and clears the reservation. If a
    /// process aborts or leaks the frame, recovery relies on a later overwrite
    /// in the same epoch or on a producer_session_id change starting a new
    /// epoch, per docs/adr/vr-overlay-shared-memory-protocol.md.
    pub fn frame_ref(&self) -> u64 {
        self.reserved_frame_ref
    }

    pub fn frame_sequence(&self) -> u64 {
        decode_frame_ref(self.reserved_frame_ref)
            .map(|(frame_sequence, _)| frame_sequence)
            .expect("acquired frame must carry a valid frame sequence")
    }

    pub fn frame_session_id(&self) -> u64 {
        self.reserved_session_id
    }

    pub fn slot_index(&self) -> usize {
        frame_slot_index(self.reserved_frame_ref)
    }

    /// Copies the visible atlas region for this frame into `pixels`.
    ///
    /// The buffer is resized to the exact byte length described by the frame's
    /// atlas header, which lets hot paths reuse allocation capacity without
    /// carrying stale bytes beyond the current image bounds.
    pub fn snapshot_into(&self, pixels: &mut Vec<u8>) -> Option<FrameSnapshotMetadata> {
        let slot = self.validated_slot()?;
        let atlas_header = slot.atlas.header;
        let layout = slot.layout;
        let pixel_len = visible_atlas_bytes(atlas_header).min(slot.atlas.pixels.len());

        if pixels.len() != pixel_len {
            pixels.resize(pixel_len, 0);
        }
        pixels.copy_from_slice(&slot.atlas.pixels[..pixel_len]);

        // Revalidate after copying so a concurrent overwrite cannot surface a
        // torn or cross-epoch snapshot to callers.
        if !self
            .consumer
            .slot_matches_reservation(self.reserved_frame_ref, self.reserved_session_id)
        {
            return None;
        }

        Some(FrameSnapshotMetadata {
            frame_ref: self.reserved_frame_ref,
            frame_session_id: self.reserved_session_id,
            atlas_header,
            layout,
        })
    }

    pub fn snapshot(&self) -> Option<OwnedFrameSnapshot> {
        let mut snapshot = OwnedFrameSnapshot::default();
        let metadata = self.snapshot_into(&mut snapshot.pixels)?;
        snapshot.frame_ref = metadata.frame_ref;
        snapshot.frame_session_id = metadata.frame_session_id;
        snapshot.atlas_header = metadata.atlas_header;
        snapshot.layout = metadata.layout;
        Some(snapshot)
    }

    fn validated_slot(&self) -> Option<&FrameSlot> {
        if !self
            .consumer
            .slot_matches_reservation(self.reserved_frame_ref, self.reserved_session_id)
        {
            return None;
        }

        let slot_index = decode_frame_ref(self.reserved_frame_ref)
            .map(|(_, slot_index)| slot_index)
            .expect("acquired frame must carry an in-range slot index");
        Some(unsafe { &(*self.consumer.ptr).slots[slot_index] })
    }
}

impl Drop for AcquiredFrame<'_> {
    fn drop(&mut self) {
        self.consumer.clear_reservation();
    }
}

unsafe fn initialize_new_mapping(ptr: *mut ShmBlock, size: usize) {
    unsafe {
        std::ptr::write_bytes(ptr as *mut u8, 0, size);
    }
    let header = unsafe { &mut (*ptr).header };
    header.magic = SHM_MAGIC;
    header.version = SHM_VERSION;
    header.flags = 0;
    header._reserved0 = 0;
    header
        .producer_session_id
        .store(INITIAL_PRODUCER_SESSION_ID, Ordering::SeqCst);
    header
        .latest_published_ref
        .store(INVALID_FRAME_REF, Ordering::SeqCst);
    header
        .openxr_reservation_ref
        .store(INVALID_FRAME_REF, Ordering::SeqCst);
    header
        .preview_reservation_ref
        .store(INVALID_FRAME_REF, Ordering::SeqCst);
}

fn visible_atlas_bytes(header: AtlasHeader) -> usize {
    let width = (header.width as usize).clamp(1, crate::protocol::ATLAS_WIDTH);
    let height = (header.height as usize).clamp(1, crate::protocol::ATLAS_HEIGHT);
    width
        .saturating_mul(height)
        .saturating_mul(crate::protocol::ATLAS_BYTES_PER_PIXEL)
        .min(ATLAS_PIXEL_BYTES)
}

unsafe fn remap_existing_mapping(ptr: *mut ShmBlock) -> u64 {
    let header = unsafe { &mut (*ptr).header };
    header.magic = SHM_MAGIC;
    header.version = SHM_VERSION;
    header.flags = 0;
    header._reserved0 = 0;

    let next_session_id = header
        .producer_session_id
        .load(Ordering::SeqCst)
        .saturating_add(1)
        .max(INITIAL_PRODUCER_SESSION_ID);
    header
        .producer_session_id
        .store(next_session_id, Ordering::SeqCst);
    header
        .latest_published_ref
        .store(INVALID_FRAME_REF, Ordering::SeqCst);
    // Frame sequences restart at 1 for each producer session. Uniqueness is
    // scoped by producer_session_id, and latest_published_ref is cleared before
    // any new frame becomes visible in the remapped epoch.
    1
}

fn publish_frame_to_slot(
    slot: &mut FrameSlot,
    atlas_header: AtlasHeader,
    atlas_pixels: &[u8],
    layout: &LayoutDescriptor,
    frame_ref: u64,
    producer_session_id: u64,
) {
    // Seqlock publication is fail-closed: if a producer dies after publishing the
    // odd sequence but before committing the matching even sequence, consumers
    // reject that slot snapshot. Recovery comes only from a later publish in the
    // same epoch overwriting the slot or from a producer_session_id change that
    // resets latest_published_ref and starts a new epoch; the protocol does not
    // attempt in-place repair of half-written slots.
    let previous_commit = slot.write_seq_end.load(Ordering::SeqCst);
    let write_seq = if previous_commit.is_multiple_of(2) {
        previous_commit.wrapping_add(1)
    } else {
        previous_commit.wrapping_add(2)
    };
    let committed_seq = write_seq.wrapping_add(1);

    slot.write_seq_begin.store(write_seq, Ordering::SeqCst);
    slot.write_seq_end.store(write_seq, Ordering::SeqCst);

    slot.atlas.header = atlas_header;
    let atlas_len = atlas_pixels.len().min(slot.atlas.pixels.len());
    slot.atlas.pixels[..atlas_len].copy_from_slice(&atlas_pixels[..atlas_len]);
    if atlas_len < slot.atlas.pixels.len() {
        slot.atlas.pixels[atlas_len..].fill(0);
    }
    slot.layout = *layout;
    slot.frame_ref = frame_ref;
    slot.frame_session_id = producer_session_id;

    slot.write_seq_begin.store(committed_seq, Ordering::SeqCst);
    slot.write_seq_end.store(committed_seq, Ordering::SeqCst);
}

fn reserved_slot(frame_ref: u64) -> Option<usize> {
    decode_frame_ref(frame_ref).map(|(_, slot_index)| slot_index)
}

fn checked_slot_index(frame_ref: u64) -> Option<usize> {
    let slot_index = frame_slot_index(frame_ref);
    (slot_index < FRAME_SLOT_COUNT).then_some(slot_index)
}

fn decode_frame_ref(frame_ref: u64) -> Option<(u64, usize)> {
    if frame_ref == INVALID_FRAME_REF {
        return None;
    }

    let frame_sequence = frame_sequence(frame_ref);
    let slot_index = checked_slot_index(frame_ref)?;
    (frame_sequence >= 1).then_some((frame_sequence, slot_index))
}

fn spin_wait(attempt: usize) {
    std::hint::spin_loop();
    if attempt >= ACQUIRE_YIELD_AFTER_ATTEMPTS {
        std::thread::yield_now();
    }
    if attempt >= ACQUIRE_SLEEP_AFTER_ATTEMPTS {
        std::thread::sleep(ACQUIRE_SLEEP_DURATION);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{AtlasHeader, LayoutDescriptor, WidgetEntry};
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    fn unique_name() -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        // The PID separates concurrent test processes. The counter separates mappings within each process.
        let pid = std::process::id();
        format!("Local\\KikiVROverlayTest_{pid}_{id}")
    }

    fn sample_header(width: u32, height: u32) -> AtlasHeader {
        AtlasHeader {
            width,
            height,
            stride: width * 4,
            format: 1,
        }
    }

    fn sample_pixels(width: usize, height: usize, seed: u8) -> Vec<u8> {
        let mut pixels = vec![0u8; width * height * 4];
        for (index, pixel) in pixels.iter_mut().enumerate() {
            *pixel = seed.wrapping_add((index % 251) as u8);
        }
        pixels
    }

    fn sample_layout(widget_count: u32, source: u32) -> LayoutDescriptor {
        let mut layout = LayoutDescriptor {
            widget_count,
            cylinder_radius_m: 2.5,
            ..Default::default()
        };
        layout.widgets[0] = WidgetEntry {
            source,
            uv_rect: [0.1, 0.2, 0.8, 0.9],
            cylinder_placement: [0.3, -0.5, 1.2, 0.8],
            slice_count: 6,
            widget_kind: 1,
            visibility: 255,
            reserved: 0,
        };
        layout
    }

    #[test]
    fn shmem_producer_creates_and_consumer_opens() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open_preview(&name).expect("consumer open");
        assert_eq!(producer.producer_session_id(), INITIAL_PRODUCER_SESSION_ID);
        assert_eq!(consumer.producer_session_id(), INITIAL_PRODUCER_SESSION_ID);
        drop(consumer);
        drop(producer);
    }

    #[test]
    fn shmem_consumer_fails_without_producer() {
        let name = unique_name();
        let result = ShmConsumer::open_preview(&name);
        assert!(result.is_err(), "consumer should fail if no producer");
    }

    #[test]
    fn shmem_frame_roundtrip_is_coherent() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut consumer = ShmConsumer::open_preview(&name).expect("consumer open");

        let header = sample_header(128, 64);
        let pixels = sample_pixels(128, 64, 17);
        let layout = sample_layout(1, 7);

        producer.write_atlas(&pixels, &header);
        assert!(producer.write_layout(&layout));

        let frame = consumer.acquire_latest_frame().expect("frame available");
        let snapshot = frame.snapshot().expect("snapshot should validate");
        assert_eq!(frame.frame_sequence(), 1);
        assert_eq!(snapshot.layout.widget_count, 1);
        assert_eq!(snapshot.layout.widgets[0].source, 7);
        assert_eq!(snapshot.atlas_header.width, 128);
        assert_eq!(snapshot.atlas_header.height, 64);
        assert_eq!(snapshot.atlas_header.stride, 128 * 4);
        assert_eq!(snapshot.atlas_header.format, 1);
        assert_eq!(&snapshot.pixels[..pixels.len()], &pixels[..]);
        assert_eq!(frame.frame_ref(), snapshot.frame_ref);
        drop(frame);
        assert_eq!(consumer.current_reservation_ref(), INVALID_FRAME_REF);
    }

    #[test]
    fn shmem_multiple_writes_consumer_gets_latest_frame() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut consumer = ShmConsumer::open_preview(&name).expect("consumer open");

        producer.write_atlas(&sample_pixels(32, 32, 1), &sample_header(32, 32));
        for count in 1..=3u32 {
            let layout = sample_layout(count, count + 10);
            producer.write_layout(&layout);
        }

        let frame = consumer.acquire_latest_frame().expect("frame available");
        let snapshot = frame.snapshot().expect("snapshot should validate");
        assert_eq!(frame.frame_sequence(), 3);
        assert_eq!(snapshot.layout.widget_count, 3);
        assert_eq!(snapshot.layout.widgets[0].source, 13);
    }

    #[test]
    fn shmem_two_roles_can_read_without_interference() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut preview = ShmConsumer::open_preview(&name).expect("preview consumer open");
        let mut openxr = ShmConsumer::open_openxr(&name).expect("openxr consumer open");

        producer.write_atlas(&sample_pixels(64, 64, 3), &sample_header(64, 64));
        producer.write_layout(&sample_layout(2, 42));

        let preview_frame = preview.acquire_latest_frame().expect("preview frame");
        let openxr_frame = openxr.acquire_latest_frame().expect("openxr frame");
        let preview_snapshot = preview_frame.snapshot().expect("preview snapshot");
        assert_eq!(preview_frame.frame_ref(), openxr_frame.frame_ref());
        assert_eq!(preview_snapshot.layout.widget_count, 2);
        assert_eq!(preview_snapshot.frame_ref, preview_frame.frame_ref());
        drop(openxr_frame);
        drop(preview_frame);
        assert_eq!(openxr.current_reservation_ref(), INVALID_FRAME_REF);
        assert_eq!(preview.current_reservation_ref(), INVALID_FRAME_REF);
    }

    #[test]
    fn shmem_reserved_slot_is_not_reused_while_held() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut preview = ShmConsumer::open_preview(&name).expect("preview consumer open");

        producer.write_atlas(&sample_pixels(16, 16, 5), &sample_header(16, 16));
        producer.write_layout(&sample_layout(1, 41));

        let held_frame = preview.acquire_latest_frame().expect("held frame");
        let held_snapshot = held_frame.snapshot().expect("held snapshot");
        let held_slot = held_frame.slot_index();
        let held_ref = held_frame.frame_ref();
        assert_eq!(held_snapshot.layout.widgets[0].source, 41);

        for offset in 0..3u32 {
            producer.write_layout(&sample_layout(offset + 2, 90 + offset));
        }

        assert_eq!(held_frame.frame_ref(), held_ref);
        assert_eq!(held_frame.slot_index(), held_slot);
        assert_eq!(held_snapshot.layout.widgets[0].source, 41);
        assert_ne!(producer.latest_published_ref(), held_ref);
    }

    #[test]
    fn shmem_remap_advances_epoch_and_resets_latest_ref() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut consumer = ShmConsumer::open_preview(&name).expect("consumer open");

        producer.write_atlas(&sample_pixels(32, 32, 9), &sample_header(32, 32));
        producer.write_layout(&sample_layout(1, 11));
        let old_frame = consumer.acquire_latest_frame().expect("old frame");
        let old_session = old_frame.frame_session_id();
        drop(old_frame);

        let remapped_producer = ShmProducer::new(&name).expect("remapped producer create");
        assert!(remapped_producer.producer_session_id() > old_session);
        assert_eq!(consumer.latest_published_ref(), INVALID_FRAME_REF);
        assert!(consumer.acquire_latest_frame().is_none());

        remapped_producer.write_atlas(&sample_pixels(32, 32, 15), &sample_header(32, 32));
        remapped_producer.write_layout(&sample_layout(1, 22));
        let new_frame = consumer.acquire_latest_frame().expect("new frame");
        let new_snapshot = new_frame.snapshot().expect("new snapshot");
        assert!(new_frame.frame_session_id() > old_session);
        assert_eq!(new_frame.frame_sequence(), 1);
        assert_eq!(new_snapshot.layout.widgets[0].source, 22);
    }

    #[test]
    fn shmem_snapshot_is_rejected_after_epoch_change() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut consumer = ShmConsumer::open_preview(&name).expect("consumer open");

        producer.write_atlas(&sample_pixels(8, 8, 1), &sample_header(8, 8));
        producer.write_layout(&sample_layout(1, 55));
        let frame = consumer.acquire_latest_frame().expect("frame available");

        let remapped_producer = ShmProducer::new(&name).expect("remapped producer create");
        assert!(remapped_producer.producer_session_id() > frame.frame_session_id());
        assert!(
            frame.snapshot().is_none(),
            "old-epoch snapshot must be rejected"
        );
    }

    #[test]
    fn shmem_epoch_republish_same_frame_ref_refreshes_snapshot() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut consumer = ShmConsumer::open_preview(&name).expect("consumer open");

        producer.write_atlas(&sample_pixels(8, 8, 7), &sample_header(8, 8));
        producer.write_layout(&sample_layout(1, 101));

        let first_frame = consumer
            .acquire_latest_frame()
            .expect("first frame available");
        let first_snapshot = first_frame.snapshot().expect("first snapshot validates");
        let first_frame_ref = first_frame.frame_ref();
        let first_session_id = first_frame.frame_session_id();
        assert_eq!(first_frame.frame_sequence(), 1);
        assert_eq!(first_snapshot.layout.widgets[0].source, 101);
        drop(first_frame);

        let remapped_producer = ShmProducer::new(&name).expect("remapped producer create");
        assert!(remapped_producer.producer_session_id() > first_session_id);
        assert!(consumer.acquire_latest_frame().is_none());

        remapped_producer.write_atlas(&sample_pixels(8, 8, 9), &sample_header(8, 8));
        remapped_producer.write_layout(&sample_layout(1, 202));

        let second_frame = consumer
            .acquire_latest_frame()
            .expect("second frame available");
        let second_snapshot = second_frame.snapshot().expect("second snapshot validates");
        assert_eq!(second_frame.frame_sequence(), 1);
        assert_eq!(second_frame.frame_ref(), first_frame_ref);
        assert!(second_frame.frame_session_id() > first_session_id);
        assert_eq!(second_snapshot.layout.widgets[0].source, 202);
        assert_eq!(second_snapshot.pixels[0], 9);
    }

    #[test]
    fn shmem_dual_role_reservations_still_allow_progress() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let mut preview = ShmConsumer::open_preview(&name).expect("preview consumer open");
        let mut openxr = ShmConsumer::open_openxr(&name).expect("openxr consumer open");

        producer.write_atlas(&sample_pixels(16, 16, 3), &sample_header(16, 16));
        producer.write_layout(&sample_layout(1, 11));
        let preview_frame = preview
            .acquire_latest_frame()
            .expect("preview frame available");
        let preview_snapshot = preview_frame
            .snapshot()
            .expect("preview snapshot validates");
        let held_preview_ref = preview_frame.frame_ref();
        let held_preview_slot = preview_frame.slot_index();
        assert_eq!(preview_snapshot.layout.widgets[0].source, 11);

        producer.write_layout(&sample_layout(1, 22));
        let openxr_frame = openxr
            .acquire_latest_frame()
            .expect("openxr frame available");
        let openxr_snapshot = openxr_frame.snapshot().expect("openxr snapshot validates");
        let held_openxr_ref = openxr_frame.frame_ref();
        let held_openxr_slot = openxr_frame.slot_index();
        assert_eq!(openxr_snapshot.layout.widgets[0].source, 22);

        assert!(producer.write_layout(&sample_layout(1, 44)));
        let latest_ref = producer.latest_published_ref();
        assert_ne!(latest_ref, held_openxr_ref);
        assert_ne!(latest_ref, held_preview_ref);

        let latest_slot = frame_slot_index(latest_ref);
        assert_ne!(latest_slot, held_openxr_slot);
        assert_ne!(latest_slot, held_preview_slot);

        assert!(producer.write_layout(&sample_layout(1, 55)));
        assert!(producer.write_layout(&sample_layout(1, 66)));

        drop(openxr_frame);
        drop(preview_frame);

        let latest_preview = preview
            .acquire_latest_frame()
            .expect("preview latest frame available");
        let latest_snapshot = latest_preview
            .snapshot()
            .expect("latest snapshot validates");
        assert_eq!(latest_snapshot.layout.widgets[0].source, 66);
    }

    #[test]
    fn shmem_drop_cleans_up_handles() {
        let name = unique_name();

        {
            let _producer = ShmProducer::new(&name).expect("producer create");
            let _consumer = ShmConsumer::open_preview(&name).expect("consumer open");
        }
        let result = ShmConsumer::open_preview(&name);
        assert!(result.is_err(), "should fail after all handles dropped");
    }
}
