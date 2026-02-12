#[cfg(windows)]
mod producer_consumer_roundtrip {
    use std::sync::atomic::{AtomicU32, Ordering};

    use vr_compositor::atlas::Atlas;
    use vr_compositor::layout::{compute_layout, CylinderConfig, LayoutWidget};
    use vr_compositor::protocol::{LayoutDescriptor, WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH};
    use vr_compositor::shmem::{ShmConsumer, ShmProducer};
    use vr_compositor::widgets::{
        ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
        WIDGET_KIND_SUBTITLE,
    };

    fn unique_shm_name() -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tid = std::thread::current().id();
        format!("Local\\JarvisIntegTest_{id}_{tid:?}")
    }

    #[test]
    fn integration_full_roundtrip_subtitle_comms_checklist() {
        let shm_name = unique_shm_name();

        // ── Producer side ──────────────────────────────────────────────
        let producer = ShmProducer::new(&shm_name).expect("producer should create shared memory");

        let mut atlas = Atlas::new().expect("atlas should initialize");
        atlas.clear();

        let subtitle_rect =
            atlas.render_subtitle("Tower, Tomcat 101, requesting departure", Severity::Info);
        let comms_rect = atlas.render_comms_card(
            "Marshal",
            "carrier.inbound",
            CommsStatus::Executed,
            Some("Marshal, Tomcat 101, inbound"),
            None,
        );
        let checklist_rect = atlas.render_checklist(
            "Startup Checklist",
            ChecklistStatus::Active,
            "Battery switch ON",
            Some("Generator switches ON"),
        );

        assert!(
            !subtitle_rect.is_empty(),
            "subtitle should allocate in atlas"
        );
        assert!(
            !comms_rect.is_empty(),
            "comms card should allocate in atlas"
        );
        assert!(
            !checklist_rect.is_empty(),
            "checklist should allocate in atlas"
        );

        assert_no_overlap(&subtitle_rect, &comms_rect);
        assert_no_overlap(&subtitle_rect, &checklist_rect);
        assert_no_overlap(&comms_rect, &checklist_rect);

        let config = CylinderConfig::default();
        let widgets = [
            LayoutWidget {
                width_m: 0.6,
                depth_m: 0.15,
            },
            LayoutWidget {
                width_m: 0.5,
                depth_m: 0.25,
            },
            LayoutWidget {
                width_m: 0.5,
                depth_m: 0.3,
            },
        ];
        let placements = compute_layout(&widgets, &config);
        assert_eq!(placements.len(), 3);

        let atlas_w = ATLAS_WIDTH as f32;
        let atlas_h = ATLAS_HEIGHT as f32;

        let mut layout = LayoutDescriptor::default();
        layout.widget_count = 3;
        layout.widgets[0] = WidgetEntry {
            source: 0,
            uv_rect: [
                subtitle_rect.x as f32 / atlas_w,
                subtitle_rect.y as f32 / atlas_h,
                (subtitle_rect.x + subtitle_rect.width) as f32 / atlas_w,
                (subtitle_rect.y + subtitle_rect.height) as f32 / atlas_h,
            ],
            cylinder_placement: [
                placements[0].yaw_rad,
                placements[0].height_m,
                placements[0].width_m,
                placements[0].depth_m,
            ],
            slice_count: 8,
            widget_kind: WIDGET_KIND_SUBTITLE,
            visibility: 1,
            reserved: 0,
        };
        layout.widgets[1] = WidgetEntry {
            source: 1,
            uv_rect: [
                comms_rect.x as f32 / atlas_w,
                comms_rect.y as f32 / atlas_h,
                (comms_rect.x + comms_rect.width) as f32 / atlas_w,
                (comms_rect.y + comms_rect.height) as f32 / atlas_h,
            ],
            cylinder_placement: [
                placements[1].yaw_rad,
                placements[1].height_m,
                placements[1].width_m,
                placements[1].depth_m,
            ],
            slice_count: 6,
            widget_kind: WIDGET_KIND_COMMS_CARD,
            visibility: 1,
            reserved: 0,
        };
        layout.widgets[2] = WidgetEntry {
            source: 2,
            uv_rect: [
                checklist_rect.x as f32 / atlas_w,
                checklist_rect.y as f32 / atlas_h,
                (checklist_rect.x + checklist_rect.width) as f32 / atlas_w,
                (checklist_rect.y + checklist_rect.height) as f32 / atlas_h,
            ],
            cylinder_placement: [
                placements[2].yaw_rad,
                placements[2].height_m,
                placements[2].width_m,
                placements[2].depth_m,
            ],
            slice_count: 6,
            widget_kind: WIDGET_KIND_CHECKLIST,
            visibility: 1,
            reserved: 0,
        };

        let atlas_header = atlas.header();
        producer.write_atlas(atlas.pixels(), &atlas_header);
        producer.write_layout(&layout);

        let consumer = ShmConsumer::open(&shm_name).expect("consumer should open shared memory");
        assert!(
            !consumer.is_alive(),
            "heartbeat should be 0 before any update"
        );

        producer.update_heartbeat();
        assert!(consumer.is_alive(), "heartbeat should be > 0 after update");

        producer.update_heartbeat();
        producer.update_heartbeat();
        assert!(consumer.is_alive(), "heartbeat should remain alive");

        // ── Consumer side ──────────────────────────────────────────────

        let (read_header, read_pixels) = consumer.read_atlas();
        assert_eq!(
            read_header.width, atlas_header.width,
            "atlas width mismatch"
        );
        assert_eq!(
            read_header.height, atlas_header.height,
            "atlas height mismatch"
        );
        assert_eq!(
            read_header.stride, atlas_header.stride,
            "atlas stride mismatch"
        );
        assert_eq!(
            read_header.format, atlas_header.format,
            "atlas format mismatch"
        );

        let produced_pixels = atlas.pixels();
        let pixel_len = produced_pixels.len();
        assert_eq!(
            &read_pixels[..pixel_len],
            produced_pixels,
            "atlas pixel data should match exactly"
        );

        verify_region_has_nonzero_pixels(
            read_pixels,
            atlas_header.stride,
            &subtitle_rect,
            "subtitle",
        );
        verify_region_has_nonzero_pixels(
            read_pixels,
            atlas_header.stride,
            &comms_rect,
            "comms_card",
        );
        verify_region_has_nonzero_pixels(
            read_pixels,
            atlas_header.stride,
            &checklist_rect,
            "checklist",
        );

        let read_layout = consumer.read_layout();
        assert_eq!(read_layout.widget_count, 3, "layout should have 3 widgets");

        assert_eq!(read_layout.widgets[0].source, 0);
        assert_eq!(read_layout.widgets[0].widget_kind, WIDGET_KIND_SUBTITLE);
        assert_eq!(read_layout.widgets[0].visibility, 1);
        assert_eq!(read_layout.widgets[0].slice_count, 8);
        assert_eq!(read_layout.widgets[0].uv_rect, layout.widgets[0].uv_rect);
        assert_eq!(
            read_layout.widgets[0].cylinder_placement,
            layout.widgets[0].cylinder_placement
        );

        assert_eq!(read_layout.widgets[1].source, 1);
        assert_eq!(read_layout.widgets[1].widget_kind, WIDGET_KIND_COMMS_CARD);
        assert_eq!(read_layout.widgets[1].visibility, 1);
        assert_eq!(read_layout.widgets[1].slice_count, 6);
        assert_eq!(read_layout.widgets[1].uv_rect, layout.widgets[1].uv_rect);
        assert_eq!(
            read_layout.widgets[1].cylinder_placement,
            layout.widgets[1].cylinder_placement
        );

        assert_eq!(read_layout.widgets[2].source, 2);
        assert_eq!(read_layout.widgets[2].widget_kind, WIDGET_KIND_CHECKLIST);
        assert_eq!(read_layout.widgets[2].visibility, 1);
        assert_eq!(read_layout.widgets[2].slice_count, 6);
        assert_eq!(read_layout.widgets[2].uv_rect, layout.widgets[2].uv_rect);
        assert_eq!(
            read_layout.widgets[2].cylinder_placement,
            layout.widgets[2].cylinder_placement
        );

        drop(consumer);
        drop(producer);
    }

    #[test]
    fn integration_atlas_pixel_checksum_matches() {
        let shm_name = unique_shm_name();
        let producer = ShmProducer::new(&shm_name).expect("producer create");

        let mut atlas = Atlas::new().expect("atlas init");
        atlas.clear();

        atlas.render_subtitle("Checksum test message", Severity::Warning);
        atlas.render_comms_card(
            "Tower",
            "atc.departure",
            CommsStatus::Blocked,
            None,
            Some("wrong_frequency"),
        );

        let header = atlas.header();
        producer.write_atlas(atlas.pixels(), &header);

        let consumer = ShmConsumer::open(&shm_name).expect("consumer open");
        let (_read_header, read_pixels) = consumer.read_atlas();

        let produced_pixels = atlas.pixels();
        let produced_sum: u64 = produced_pixels.iter().map(|&b| b as u64).sum();
        let consumed_sum: u64 = read_pixels[..produced_pixels.len()]
            .iter()
            .map(|&b| b as u64)
            .sum();

        assert_eq!(
            produced_sum, consumed_sum,
            "atlas pixel checksum mismatch: produced={produced_sum} consumed={consumed_sum}"
        );
    }

    #[test]
    fn integration_heartbeat_lifecycle() {
        let shm_name = unique_shm_name();
        let producer = ShmProducer::new(&shm_name).expect("producer create");
        let consumer = ShmConsumer::open(&shm_name).expect("consumer open");

        assert!(!consumer.is_alive(), "should start not alive");

        producer.update_heartbeat();
        assert!(consumer.is_alive(), "should be alive after first update");

        for _ in 0..10 {
            producer.update_heartbeat();
        }
        assert!(
            consumer.is_alive(),
            "should remain alive after many updates"
        );
    }

    #[test]
    fn integration_layout_latest_write_wins() {
        let shm_name = unique_shm_name();
        let producer = ShmProducer::new(&shm_name).expect("producer create");
        let consumer = ShmConsumer::open(&shm_name).expect("consumer open");

        for count in 1..=3u32 {
            let mut layout = LayoutDescriptor::default();
            layout.widget_count = count;
            for i in 0..count {
                layout.widgets[i as usize].source = i * 10;
                layout.widgets[i as usize].widget_kind = WIDGET_KIND_SUBTITLE;
                layout.widgets[i as usize].visibility = 1;
            }
            producer.write_layout(&layout);
        }

        let read = consumer.read_layout();
        assert_eq!(read.widget_count, 3, "should see latest layout");
        assert_eq!(read.widgets[0].source, 0);
        assert_eq!(read.widgets[1].source, 10);
        assert_eq!(read.widgets[2].source, 20);
    }

    #[test]
    fn integration_consumer_fails_after_producer_dropped() {
        let shm_name = unique_shm_name();
        {
            let _producer = ShmProducer::new(&shm_name).expect("producer create");
        }
        let result = ShmConsumer::open(&shm_name);
        assert!(
            result.is_err(),
            "consumer should fail after producer is dropped"
        );
    }

    // ── Helpers ────────────────────────────────────────────────────────

    fn verify_region_has_nonzero_pixels(
        pixels: &[u8],
        stride: u32,
        rect: &vr_compositor::atlas::AtlasRect,
        label: &str,
    ) {
        let mut nonzero_count = 0usize;
        for row in rect.y..(rect.y + rect.height) {
            let row_start = row as usize * stride as usize + rect.x as usize * 4;
            for col in 0..rect.width as usize {
                let idx = row_start + col * 4;
                if idx + 3 < pixels.len() {
                    if pixels[idx] != 0
                        || pixels[idx + 1] != 0
                        || pixels[idx + 2] != 0
                        || pixels[idx + 3] != 0
                    {
                        nonzero_count += 1;
                    }
                }
            }
        }
        assert!(
            nonzero_count > 0,
            "{label} region should have non-zero pixels (got {nonzero_count} non-zero out of {}x{})",
            rect.width,
            rect.height
        );
    }

    fn assert_no_overlap(a: &vr_compositor::atlas::AtlasRect, b: &vr_compositor::atlas::AtlasRect) {
        let a_right = a.x + a.width;
        let a_bottom = a.y + a.height;
        let b_right = b.x + b.width;
        let b_bottom = b.y + b.height;

        let overlaps = a.x < b_right && b.x < a_right && a.y < b_bottom && b.y < a_bottom;
        assert!(
            !overlaps,
            "atlas rects should not overlap: a=({},{} {}x{}) b=({},{} {}x{})",
            a.x, a.y, a.width, a.height, b.x, b.y, b.width, b.height
        );
    }
}

#[cfg(not(windows))]
mod non_windows_placeholder {
    #[test]
    fn integration_full_roundtrip_not_available_on_this_platform() {}
}
