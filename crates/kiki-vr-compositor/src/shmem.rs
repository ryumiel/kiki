//! Windows named shared memory producer/consumer for VR overlay IPC.
//!
//! Uses `Local\` namespace shared memory with triple-buffered [`ShmBlock`]
//! for lock-free SPSC communication between compositor and overlay renderer.

use std::io;
use std::mem;

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS,
    MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};

use crate::protocol::{AtlasHeader, AtlasSlot, LayoutDescriptor, ShmBlock, SHM_MAGIC, SHM_VERSION};
use crate::publisher::OverlayPublisher;

pub const DEFAULT_SHM_NAME: &str = "Local\\KikiVROverlay";

pub struct ShmProducer {
    handle: HANDLE,
    ptr: *mut ShmBlock,
}

// SAFETY: sole writer; triple-buffer atomics provide cross-thread synchronization.
unsafe impl Send for ShmProducer {}

impl ShmProducer {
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

            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);

            if view.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }

            let ptr = view.Value as *mut ShmBlock;

            std::ptr::write_bytes(ptr as *mut u8, 0, size);

            let header = &mut (*ptr).header;
            header.magic = SHM_MAGIC;
            header.version = SHM_VERSION;
            header.heartbeat = 0;

            header.layout_indices.read_index = 0;
            header.layout_indices.ready_index = 1;
            header.layout_indices.write_index = 2;

            header.atlas_indices.read_index = 0;
            header.atlas_indices.ready_index = 1;
            header.atlas_indices.write_index = 2;

            Ok(Self { handle, ptr })
        }
    }

    pub fn write_atlas(&self, pixels: &[u8], header: &AtlasHeader) {
        unsafe {
            let block = &*self.ptr;
            let slot = block.atlas_buffer.producer_begin_write();
            slot.header = *header;
            let len = pixels.len().min(slot.pixels.len());
            slot.pixels[..len].copy_from_slice(&pixels[..len]);
            block.atlas_buffer.producer_publish();
        }
    }

    pub fn write_layout(&self, layout: &LayoutDescriptor) {
        unsafe {
            let block = &*self.ptr;
            let slot = block.layout_buffer.producer_begin_write();
            *slot = *layout;
            block.layout_buffer.producer_publish();
        }
    }

    /// Volatile read-modify-write to prevent compiler elision across shared memory.
    pub fn update_heartbeat(&self) {
        unsafe {
            let hb = std::ptr::addr_of_mut!((*self.ptr).header.heartbeat);
            let current = std::ptr::read_volatile(hb);
            std::ptr::write_volatile(hb, current.wrapping_add(1));
        }
    }

    /// Read the consumer heartbeat counter written by the C++ overlay renderer.
    pub fn consumer_heartbeat(&self) -> u64 {
        unsafe {
            std::ptr::read_volatile(std::ptr::addr_of!((*self.ptr).header.consumer_heartbeat))
        }
    }

    /// Returns true if the consumer (C++ overlay renderer) has ever written a
    /// heartbeat. For proper change-detection liveness (detecting consumer death),
    /// use `VrBridge::health_status()` which tracks heartbeat changes over time.
    pub fn is_consumer_alive(&self) -> bool {
        self.consumer_heartbeat() > 0
    }
}

impl OverlayPublisher for ShmProducer {
    fn write_atlas(&self, pixels: &[u8], header: &AtlasHeader) {
        self.write_atlas(pixels, header);
    }

    fn write_layout(&self, layout: &LayoutDescriptor) {
        self.write_layout(layout);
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
}

// SAFETY: read-only consumer; triple-buffer atomics provide cross-thread synchronization.
unsafe impl Send for ShmConsumer {}

impl ShmConsumer {
    pub fn open(name: &str) -> io::Result<Self> {
        let size = mem::size_of::<ShmBlock>();
        let wide_name = HSTRING::from(name);

        unsafe {
            // consumer_acquire() performs atomic swaps, requiring write access
            let handle = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &wide_name)
                .map_err(|e| io::Error::new(io::ErrorKind::NotFound, e.to_string()))?;

            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, size);

            if view.Value.is_null() {
                let err = io::Error::last_os_error();
                let _ = CloseHandle(handle);
                return Err(err);
            }

            let ptr = view.Value as *const ShmBlock;

            let header = &(*ptr).header;
            if header.magic != SHM_MAGIC {
                let addr = MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value };
                let _ = UnmapViewOfFile(addr);
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid magic: expected 0x{SHM_MAGIC:08X}, got 0x{:08X}",
                        header.magic
                    ),
                ));
            }
            if header.version != SHM_VERSION {
                let addr = MEMORY_MAPPED_VIEW_ADDRESS { Value: view.Value };
                let _ = UnmapViewOfFile(addr);
                let _ = CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "version mismatch: expected {SHM_VERSION}, got {}",
                        header.version
                    ),
                ));
            }

            Ok(Self { handle, ptr })
        }
    }

    pub fn read_atlas(&self) -> (&AtlasHeader, &[u8]) {
        unsafe {
            let block = &*self.ptr;
            let slot: &AtlasSlot = block.atlas_buffer.consumer_acquire();
            (&slot.header, &slot.pixels)
        }
    }

    pub fn read_layout(&self) -> &LayoutDescriptor {
        unsafe {
            let block = &*self.ptr;
            block.layout_buffer.consumer_acquire()
        }
    }

    pub fn is_alive(&self) -> bool {
        unsafe {
            let hb = std::ptr::read_volatile(std::ptr::addr_of!((*self.ptr).header.heartbeat));
            hb > 0
        }
    }

    pub fn heartbeat(&self) -> u64 {
        unsafe { std::ptr::read_volatile(std::ptr::addr_of!((*self.ptr).header.heartbeat)) }
    }
}

impl Drop for ShmConsumer {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{AtlasHeader, LayoutDescriptor, WidgetEntry};
    use std::sync::atomic::{AtomicU32, Ordering as AtomicOrdering};

    fn unique_name() -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let tid = std::thread::current().id();
        format!("Local\\KikiVROverlayTest_{id}_{tid:?}")
    }

    #[test]
    fn shmem_producer_creates_and_consumer_opens() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");
        drop(consumer);
        drop(producer);
    }

    #[test]
    fn shmem_consumer_fails_without_producer() {
        let name = unique_name();
        let result = ShmConsumer::open(&name);
        assert!(result.is_err(), "consumer should fail if no producer");
    }

    #[test]
    fn shmem_atlas_roundtrip() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");

        let header = AtlasHeader {
            width: 128,
            height: 64,
            stride: 128 * 4,
            format: 1,
        };
        let pixel_count = 128 * 64 * 4;
        let mut pixels = vec![0u8; pixel_count];
        for (i, byte) in pixels.iter_mut().enumerate() {
            *byte = (i % 251) as u8;
        }

        producer.write_atlas(&pixels, &header);

        let (read_header, read_pixels) = consumer.read_atlas();
        assert_eq!(read_header.width, 128);
        assert_eq!(read_header.height, 64);
        assert_eq!(read_header.stride, 128 * 4);
        assert_eq!(read_header.format, 1);
        assert_eq!(&read_pixels[..pixel_count], &pixels[..]);
    }

    #[test]
    fn shmem_layout_roundtrip() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");

        let mut layout = LayoutDescriptor {
            widget_count: 2,
            ..Default::default()
        };
        layout.widgets[0] = WidgetEntry {
            source: 42,
            uv_rect: [0.0, 0.0, 0.5, 1.0],
            cylinder_placement: [1.0, 2.0, 3.0, 4.0],
            slice_count: 8,
            widget_kind: 1,
            visibility: 1,
            reserved: 0,
        };
        layout.widgets[1] = WidgetEntry {
            source: 99,
            uv_rect: [0.5, 0.0, 1.0, 1.0],
            cylinder_placement: [5.0, 6.0, 7.0, 8.0],
            slice_count: 4,
            widget_kind: 2,
            visibility: 1,
            reserved: 0,
        };

        producer.write_layout(&layout);

        let read_layout = consumer.read_layout();
        assert_eq!(read_layout.widget_count, 2);
        assert_eq!(read_layout.widgets[0].source, 42);
        assert_eq!(read_layout.widgets[0].slice_count, 8);
        assert_eq!(read_layout.widgets[1].source, 99);
        assert_eq!(
            read_layout.widgets[1].cylinder_placement,
            [5.0, 6.0, 7.0, 8.0]
        );
    }

    #[test]
    fn shmem_heartbeat_increments() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");

        assert!(!consumer.is_alive(), "heartbeat should start at 0");
        assert_eq!(consumer.heartbeat(), 0);

        producer.update_heartbeat();
        assert!(consumer.is_alive());
        assert_eq!(consumer.heartbeat(), 1);

        producer.update_heartbeat();
        producer.update_heartbeat();
        assert_eq!(consumer.heartbeat(), 3);
    }

    #[test]
    fn shmem_multiple_writes_consumer_gets_latest() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");

        for count in 1..=3u32 {
            let layout = LayoutDescriptor {
                widget_count: count,
                ..Default::default()
            };
            producer.write_layout(&layout);
        }

        let read = consumer.read_layout();
        assert_eq!(read.widget_count, 3);
    }

    #[test]
    fn shmem_drop_cleans_up_handles() {
        let name = unique_name();

        {
            let _producer = ShmProducer::new(&name).expect("producer create");
            let _consumer = ShmConsumer::open(&name).expect("consumer open");
        }
        let result = ShmConsumer::open(&name);
        assert!(result.is_err(), "should fail after all handles dropped");
    }

    #[test]
    fn shmem_layout_roundtrip_v2() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");

        let mut layout = LayoutDescriptor {
            widget_count: 1,
            cylinder_radius_m: 2.5,
            ..Default::default()
        };
        layout.widgets[0] = WidgetEntry {
            source: 7,
            uv_rect: [0.1, 0.2, 0.8, 0.9],
            cylinder_placement: [0.3, -0.5, 1.2, 0.8],
            slice_count: 6,
            widget_kind: 1,
            visibility: 1,
            reserved: 0,
        };

        producer.write_layout(&layout);

        let read_layout = consumer.read_layout();
        assert_eq!(read_layout.widget_count, 1);
        assert!(
            (read_layout.cylinder_radius_m - 2.5).abs() < 1e-6,
            "cylinder_radius_m should be 2.5, got {}",
            read_layout.cylinder_radius_m
        );
        assert_eq!(read_layout.widgets[0].source, 7);
        assert_eq!(
            read_layout.widgets[0].cylinder_placement,
            [0.3, -0.5, 1.2, 0.8]
        );
    }

    #[test]
    fn shmem_v2_heartbeat_change_detection() {
        let name = unique_name();
        let producer = ShmProducer::new(&name).expect("producer create");
        let consumer = ShmConsumer::open(&name).expect("consumer open");

        let initial_hb = consumer.heartbeat();
        assert_eq!(initial_hb, 0, "heartbeat should start at 0");

        // First write + heartbeat
        let mut layout = LayoutDescriptor {
            cylinder_radius_m: 1.5,
            ..Default::default()
        };
        producer.write_layout(&layout);
        producer.update_heartbeat();

        let hb1 = consumer.heartbeat();
        assert_ne!(hb1, initial_hb, "heartbeat should change after update");

        // Second write + heartbeat
        layout.cylinder_radius_m = 2.0;
        producer.write_layout(&layout);
        producer.update_heartbeat();

        let hb2 = consumer.heartbeat();
        assert_ne!(hb2, hb1, "heartbeat should increment again");
        assert_eq!(hb2, hb1 + 1, "heartbeat increments by 1 each time");

        // Consumer reads latest layout
        let read = consumer.read_layout();
        assert!(
            (read.cylinder_radius_m - 2.0).abs() < 1e-6,
            "should read latest cylinder_radius_m"
        );
    }
}
