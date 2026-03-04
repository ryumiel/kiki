use crate::triple_buffer::TripleBuffer;

pub const SHM_MAGIC: u32 = 0x4F52_564A;
pub const SHM_VERSION: u32 = 3;

pub const MAX_WIDGETS: usize = 32;
pub const ATLAS_WIDTH: usize = 2048;
pub const ATLAS_HEIGHT: usize = 2048;
pub const ATLAS_BYTES_PER_PIXEL: usize = 4;
pub const ATLAS_PIXEL_BYTES: usize = ATLAS_WIDTH * ATLAS_HEIGHT * ATLAS_BYTES_PER_PIXEL;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TripleBufferMetadata {
    pub read_index: u8,
    pub ready_index: u8,
    pub write_index: u8,
    pub reserved: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ShmHeader {
    pub magic: u32,
    pub version: u32,
    pub flags: u32,
    pub heartbeat: u64,
    pub layout_indices: TripleBufferMetadata,
    pub atlas_indices: TripleBufferMetadata,
    pub consumer_heartbeat: u64,
    pub _pad: u64,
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
pub struct ShmBlock {
    pub header: ShmHeader,
    pub layout_buffer: TripleBuffer<LayoutDescriptor>,
    pub atlas_buffer: TripleBuffer<AtlasSlot>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, size_of};

    const EXPECTED_ATLAS_PIXEL_BYTES: usize = ATLAS_WIDTH * ATLAS_HEIGHT * ATLAS_BYTES_PER_PIXEL;

    const fn align_up(value: usize, alignment: usize) -> usize {
        (value + (alignment - 1)) & !(alignment - 1)
    }

    const fn triple_buffer_size(value_size: usize, value_align: usize) -> usize {
        align_up((value_size * 3) + 4, value_align)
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
        assert_eq!(std::mem::offset_of!(ShmHeader, heartbeat), 16);
        assert_eq!(std::mem::offset_of!(ShmHeader, layout_indices), 24);
        assert_eq!(std::mem::offset_of!(ShmHeader, atlas_indices), 28);
        assert_eq!(std::mem::offset_of!(ShmHeader, consumer_heartbeat), 32);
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
    fn protocol_shm_block_size_matches_expected() {
        let header = 48;
        let layout_buffer = triple_buffer_size(
            size_of::<LayoutDescriptor>(),
            align_of::<LayoutDescriptor>(),
        );
        let atlas_buffer =
            triple_buffer_size(16 + EXPECTED_ATLAS_PIXEL_BYTES, align_of::<AtlasSlot>());
        let expected = align_up(
            header + layout_buffer + atlas_buffer,
            align_of::<ShmHeader>(),
        );
        assert_eq!(size_of::<ShmBlock>(), expected);
    }
}
