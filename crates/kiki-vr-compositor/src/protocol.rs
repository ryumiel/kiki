use std::sync::atomic::AtomicU64;

pub const SHM_MAGIC: u32 = 0x4F52_564A;
pub const SHM_VERSION: u32 = 4;

pub const MAX_WIDGETS: usize = 32;
pub const ATLAS_WIDTH: usize = 2048;
pub const ATLAS_HEIGHT: usize = 2048;
pub const ATLAS_BYTES_PER_PIXEL: usize = 4;
pub const ATLAS_PIXEL_BYTES: usize = ATLAS_WIDTH * ATLAS_HEIGHT * ATLAS_BYTES_PER_PIXEL;
pub const FRAME_SLOT_COUNT: usize = 4;
pub const INVALID_FRAME_REF: u64 = 0;
pub const FRAME_REF_SLOT_BITS: u32 = 8;
pub const FRAME_REF_SLOT_MASK: u64 = (1u64 << FRAME_REF_SLOT_BITS) - 1;
pub const MAX_FRAME_SEQUENCE: u64 = u64::MAX >> FRAME_REF_SLOT_BITS;
pub const MAX_ENCODED_SLOT_INDEX: usize = FRAME_REF_SLOT_MASK as usize;

pub const fn pack_frame_ref(frame_sequence: u64, slot_index: usize) -> u64 {
    if frame_sequence == 0
        || frame_sequence > MAX_FRAME_SEQUENCE
        || slot_index >= FRAME_SLOT_COUNT
        || slot_index > MAX_ENCODED_SLOT_INDEX
    {
        return INVALID_FRAME_REF;
    }

    (frame_sequence << FRAME_REF_SLOT_BITS) | (slot_index as u64)
}

pub const fn frame_sequence(frame_ref: u64) -> u64 {
    frame_ref >> FRAME_REF_SLOT_BITS
}

pub const fn frame_slot_index(frame_ref: u64) -> usize {
    (frame_ref & FRAME_REF_SLOT_MASK) as usize
}

#[repr(C)]
pub struct ShmHeader {
    pub magic: u32,
    pub version: u32,
    pub flags: u32,
    pub _reserved0: u32,
    pub producer_session_id: AtomicU64,
    pub latest_published_ref: AtomicU64,
    pub openxr_reservation_ref: AtomicU64,
    pub preview_reservation_ref: AtomicU64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct WidgetEntry {
    pub source: u32,
    pub uv_rect: [f32; 4],
    pub cylinder_placement: [f32; 4],
    pub slice_count: u8,
    pub widget_kind: u8,
    pub visibility: u8,
    pub reserved: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct LayoutDescriptor {
    pub widget_count: u32,
    pub cylinder_radius_m: f32,
    pub widgets: [WidgetEntry; MAX_WIDGETS],
}

impl Default for LayoutDescriptor {
    fn default() -> Self {
        Self {
            widget_count: 0,
            cylinder_radius_m: 0.0,
            widgets: [WidgetEntry::default(); MAX_WIDGETS],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct AtlasHeader {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
}

#[repr(C)]
#[derive(Debug, Clone)]
pub struct AtlasSlot {
    pub header: AtlasHeader,
    pub pixels: [u8; ATLAS_PIXEL_BYTES],
}

impl Default for AtlasSlot {
    fn default() -> Self {
        Self {
            header: AtlasHeader::default(),
            pixels: [0; ATLAS_PIXEL_BYTES],
        }
    }
}

#[repr(C)]
pub struct FrameSlot {
    pub write_seq_begin: AtomicU64,
    pub write_seq_end: AtomicU64,
    pub frame_ref: u64,
    pub frame_session_id: u64,
    pub atlas: AtlasSlot,
    pub layout: LayoutDescriptor,
}

impl Default for FrameSlot {
    fn default() -> Self {
        Self {
            write_seq_begin: AtomicU64::new(0),
            write_seq_end: AtomicU64::new(0),
            frame_ref: INVALID_FRAME_REF,
            frame_session_id: 0,
            atlas: AtlasSlot::default(),
            layout: LayoutDescriptor::default(),
        }
    }
}

#[repr(C)]
pub struct ShmBlock {
    pub header: ShmHeader,
    pub slots: [FrameSlot; FRAME_SLOT_COUNT],
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, size_of};

    const EXPECTED_ATLAS_PIXEL_BYTES: usize = ATLAS_WIDTH * ATLAS_HEIGHT * ATLAS_BYTES_PER_PIXEL;

    const fn align_up(value: usize, alignment: usize) -> usize {
        (value + (alignment - 1)) & !(alignment - 1)
    }

    #[test]
    fn protocol_shm_header_size_matches_expected() {
        assert_eq!(size_of::<ShmHeader>(), 48);
    }

    #[test]
    fn protocol_shm_header_alignment_matches_expected() {
        assert_eq!(align_of::<ShmHeader>(), 8);
    }

    #[test]
    fn protocol_shm_header_field_offsets_match_expected() {
        assert_eq!(std::mem::offset_of!(ShmHeader, magic), 0);
        assert_eq!(std::mem::offset_of!(ShmHeader, version), 4);
        assert_eq!(std::mem::offset_of!(ShmHeader, flags), 8);
        assert_eq!(std::mem::offset_of!(ShmHeader, _reserved0), 12);
        assert_eq!(std::mem::offset_of!(ShmHeader, producer_session_id), 16);
        assert_eq!(std::mem::offset_of!(ShmHeader, latest_published_ref), 24);
        assert_eq!(std::mem::offset_of!(ShmHeader, openxr_reservation_ref), 32);
        assert_eq!(std::mem::offset_of!(ShmHeader, preview_reservation_ref), 40);
    }

    #[test]
    fn protocol_widget_entry_layout_matches_expected() {
        assert_eq!(size_of::<WidgetEntry>(), 40);
        assert_eq!(align_of::<WidgetEntry>(), 4);
        assert_eq!(std::mem::offset_of!(WidgetEntry, source), 0);
        assert_eq!(std::mem::offset_of!(WidgetEntry, uv_rect), 4);
        assert_eq!(std::mem::offset_of!(WidgetEntry, cylinder_placement), 20);
        assert_eq!(std::mem::offset_of!(WidgetEntry, slice_count), 36);
        assert_eq!(std::mem::offset_of!(WidgetEntry, widget_kind), 37);
        assert_eq!(std::mem::offset_of!(WidgetEntry, visibility), 38);
    }

    #[test]
    fn protocol_layout_descriptor_size_matches_expected() {
        let expected = 8 + (size_of::<WidgetEntry>() * MAX_WIDGETS);
        assert_eq!(size_of::<LayoutDescriptor>(), expected);
    }

    #[test]
    fn protocol_layout_descriptor_field_offsets_match_expected() {
        assert_eq!(std::mem::offset_of!(LayoutDescriptor, widget_count), 0);
        assert_eq!(std::mem::offset_of!(LayoutDescriptor, cylinder_radius_m), 4);
        assert_eq!(std::mem::offset_of!(LayoutDescriptor, widgets), 8);
    }

    #[test]
    fn protocol_atlas_slot_size_matches_expected() {
        assert_eq!(size_of::<AtlasHeader>(), 16);
        assert_eq!(size_of::<AtlasSlot>(), 16 + EXPECTED_ATLAS_PIXEL_BYTES);
    }

    #[test]
    fn protocol_frame_ref_helpers_round_trip() {
        let frame_ref = pack_frame_ref(7, 3);
        assert_eq!(frame_sequence(frame_ref), 7);
        assert_eq!(frame_slot_index(frame_ref), 3);
        assert_eq!(pack_frame_ref(0, 0), INVALID_FRAME_REF);
        assert_eq!(pack_frame_ref(0, 1), INVALID_FRAME_REF);
        assert_eq!(pack_frame_ref(1, FRAME_SLOT_COUNT), INVALID_FRAME_REF);
        assert_eq!(pack_frame_ref(MAX_FRAME_SEQUENCE + 1, 0), INVALID_FRAME_REF);
    }

    #[test]
    fn protocol_frame_slot_layout_matches_expected() {
        assert_eq!(align_of::<FrameSlot>(), 8);
        assert_eq!(std::mem::offset_of!(FrameSlot, write_seq_begin), 0);
        assert_eq!(std::mem::offset_of!(FrameSlot, write_seq_end), 8);
        assert_eq!(std::mem::offset_of!(FrameSlot, frame_ref), 16);
        assert_eq!(std::mem::offset_of!(FrameSlot, frame_session_id), 24);
        assert_eq!(std::mem::offset_of!(FrameSlot, atlas), 32);
        assert_eq!(
            std::mem::offset_of!(FrameSlot, layout),
            16 + 16 + size_of::<AtlasSlot>()
        );
        assert_eq!(
            size_of::<FrameSlot>(),
            32 + size_of::<AtlasSlot>() + size_of::<LayoutDescriptor>()
        );
    }

    #[test]
    fn protocol_shm_block_size_matches_expected() {
        let header = 48;
        let frame_slots = size_of::<FrameSlot>() * FRAME_SLOT_COUNT;
        let expected = align_up(header + frame_slots, align_of::<ShmHeader>());
        assert_eq!(size_of::<ShmBlock>(), expected);
    }
}
