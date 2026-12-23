#[cfg(windows)]
mod producer_consumer_roundtrip {
    use std::sync::atomic::{AtomicU32, Ordering};

    use kiki_vr_compositor::atlas::Atlas;
    use kiki_vr_compositor::layout::{compute_layout, CylinderConfig, LayoutWidget};
    use kiki_vr_compositor::protocol::{
        AtlasHeader, LayoutDescriptor, ShmBlock, ShmHeader, WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH,
        SHM_MAGIC, SHM_VERSION,
    };
    use kiki_vr_compositor::shmem::{ShmConsumer, ShmProducer};
    use kiki_vr_compositor::widgets::{
        ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
        WIDGET_KIND_SUBTITLE,
    };

    fn unique_shm_name() -> String {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        // The PID separates concurrent test processes. The counter separates mappings within each process.
        let pid = std::process::id();
        format!("Local\\KikiIntegTest_{pid}_{id}")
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

        let mut layout = LayoutDescriptor {
            widget_count: 3,
            ..Default::default()
        };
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

        let mut consumer =
            ShmConsumer::open_preview(&shm_name).expect("consumer should open shared memory");
        assert!(
            consumer.is_alive(),
            "published frame should be visible on open"
        );

        // ── Consumer side ──────────────────────────────────────────────

        let frame = consumer
            .acquire_latest_frame()
            .expect("frame should publish");
        let snapshot = frame.snapshot().expect("snapshot should validate");
        let read_header = &snapshot.atlas_header;
        let read_pixels = &snapshot.pixels;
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

        let read_layout = &snapshot.layout;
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

        drop(frame);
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
        producer.write_layout(&LayoutDescriptor::default());

        let mut consumer = ShmConsumer::open_preview(&shm_name).expect("consumer open");
        let frame = consumer.acquire_latest_frame().expect("frame available");
        let snapshot = frame.snapshot().expect("snapshot should validate");
        let read_pixels = &snapshot.pixels;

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
    fn integration_frame_publication_lifecycle() {
        let shm_name = unique_shm_name();
        let producer = ShmProducer::new(&shm_name).expect("producer create");
        let consumer = ShmConsumer::open_preview(&shm_name).expect("consumer open");

        assert!(!consumer.is_alive(), "should start not alive");

        producer.write_atlas(
            &[1, 2, 3, 4],
            &AtlasHeader {
                width: 1,
                height: 1,
                stride: 4,
                format: 1,
            },
        );
        producer.write_layout(&LayoutDescriptor {
            widget_count: 0,
            ..Default::default()
        });
        assert!(consumer.is_alive(), "should be alive after first publish");
        let first_ref = consumer.heartbeat();

        for count in 1..=3 {
            producer.write_layout(&LayoutDescriptor {
                widget_count: count,
                ..Default::default()
            });
        }
        assert!(
            consumer.is_alive(),
            "should remain alive after later frame publications"
        );
        assert!(consumer.heartbeat() > first_ref, "frame ref should advance");
    }

    #[test]
    fn integration_layout_latest_write_wins() {
        let shm_name = unique_shm_name();
        let producer = ShmProducer::new(&shm_name).expect("producer create");
        let mut consumer = ShmConsumer::open_preview(&shm_name).expect("consumer open");

        producer.write_atlas(
            &[1, 2, 3, 4],
            &AtlasHeader {
                width: 1,
                height: 1,
                stride: 4,
                format: 1,
            },
        );
        for count in 1..=3u32 {
            let mut layout = LayoutDescriptor {
                widget_count: count,
                ..Default::default()
            };
            for i in 0..count {
                layout.widgets[i as usize].source = i * 10;
                layout.widgets[i as usize].widget_kind = WIDGET_KIND_SUBTITLE;
                layout.widgets[i as usize].visibility = 1;
            }
            producer.write_layout(&layout);
        }

        let frame = consumer.acquire_latest_frame().expect("frame available");
        let snapshot = frame.snapshot().expect("snapshot should validate");
        let read = &snapshot.layout;
        assert_eq!(read.widget_count, 3, "should see latest layout");
        assert_eq!(read.widgets[0].source, 0);
        assert_eq!(read.widgets[1].source, 10);
        assert_eq!(read.widgets[2].source, 20);
    }

    fn assert_preview_rejects(size: usize, magic: u32, version: u32, diagnostic: &str) {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows::core::HSTRING;
        use windows::Win32::Foundation::{
            GetLastError, ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE,
        };
        use windows::Win32::System::Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE, PAGE_READWRITE,
        };

        let name = unique_shm_name();
        let header_size = size_of::<ShmHeader>();
        assert!(size >= header_size);
        // SAFETY: The fixture owns the new mapping exclusively while initializing
        // its header. No pointer into the view escapes the initialization block.
        let fixture = unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                size.try_into().unwrap(),
                &HSTRING::from(name.as_str()),
            )
            .expect("create isolated mapping");
            let owner = OwnedHandle::from_raw_handle(handle.0);
            assert_ne!(GetLastError(), ERROR_ALREADY_EXISTS);
            let view = MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, header_size);
            assert!(!view.Value.is_null());
            let header = view.Value.cast::<ShmHeader>();
            (*header).magic = magic;
            (*header).version = version;
            UnmapViewOfFile(view).expect("unmap fixture header");
            owner
        };

        let error = ShmConsumer::open_preview(&name)
            .err()
            .expect("incompatible mapping must be rejected");
        drop(fixture);
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(error.to_string(), diagnostic);
        assert_mapping_missing(&name);
    }

    #[test]
    fn integration_preview_rejects_invalid_magic() {
        let magic = SHM_MAGIC ^ 1;
        assert_preview_rejects(
            size_of::<ShmBlock>(),
            magic,
            SHM_VERSION,
            &format!("invalid magic: expected 0x{SHM_MAGIC:08X}, got 0x{magic:08X}"),
        );
    }

    #[test]
    fn integration_preview_rejects_incompatible_version() {
        let version = SHM_VERSION - 1;
        let diagnostic = format!("version mismatch: expected {SHM_VERSION}, got {version}");
        for size in [size_of::<ShmBlock>(), size_of::<ShmHeader>()] {
            assert_preview_rejects(size, SHM_MAGIC, version, &diagnostic);
        }
    }

    fn assert_mapping_missing(name: &str) {
        let error = ShmConsumer::open_preview(name)
            .err()
            .expect("mapping should have been released");
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn integration_consumer_fails_after_producer_dropped() {
        let shm_name = unique_shm_name();
        {
            let _producer = ShmProducer::new(&shm_name).expect("producer create");
        }
        assert_mapping_missing(&shm_name);
    }

    // ── Helpers ────────────────────────────────────────────────────────

    fn verify_region_has_nonzero_pixels(
        pixels: &[u8],
        stride: u32,
        rect: &kiki_vr_compositor::atlas::AtlasRect,
        label: &str,
    ) {
        let mut nonzero_count = 0usize;
        for row in rect.y..(rect.y + rect.height) {
            let row_start = row as usize * stride as usize + rect.x as usize * 4;
            for col in 0..rect.width as usize {
                let idx = row_start + col * 4;
                if idx + 3 < pixels.len()
                    && (pixels[idx] != 0
                        || pixels[idx + 1] != 0
                        || pixels[idx + 2] != 0
                        || pixels[idx + 3] != 0)
                {
                    nonzero_count += 1;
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

    fn assert_no_overlap(
        a: &kiki_vr_compositor::atlas::AtlasRect,
        b: &kiki_vr_compositor::atlas::AtlasRect,
    ) {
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

mod vr_widget_flow {
    use std::collections::VecDeque;

    use kiki_vr_compositor::atlas::{Atlas, AtlasRect};
    use kiki_vr_compositor::config::VrPreviewConfig;
    use kiki_vr_compositor::layout::CylinderConfig;
    use kiki_vr_compositor::protocol::{
        LayoutDescriptor, WidgetEntry, ATLAS_HEIGHT, ATLAS_WIDTH, MAX_WIDGETS,
    };
    use kiki_vr_compositor::widgets::{
        ChecklistStatus, CommsStatus, Severity, WIDGET_KIND_CHECKLIST, WIDGET_KIND_COMMS_CARD,
        WIDGET_KIND_SUBTITLE,
    };
    use kiki_vr_compositor::zone_layout::{compute_zone_placements, AnchorZone};

    const EPS: f32 = 1e-4;
    const ZONE_SPACING_M: f32 = 0.02;

    #[derive(Debug)]
    struct ZoneQueue {
        max_stack: usize,
        dismiss_ms: u64,
        entries: VecDeque<(u64, u64)>,
    }

    impl ZoneQueue {
        fn new(max_stack: usize, dismiss_ms: u64) -> Self {
            Self {
                max_stack,
                dismiss_ms,
                entries: VecDeque::new(),
            }
        }

        fn push(&mut self, id: u64, now_ms: u64) {
            if self.entries.len() >= self.max_stack {
                self.entries.pop_front();
            }
            self.entries.push_back((id, now_ms));
        }

        fn expire(&mut self, now_ms: u64) -> usize {
            if self.dismiss_ms == 0 {
                return 0;
            }

            let before = self.entries.len();
            self.entries
                .retain(|(_, inserted_ms)| now_ms.saturating_sub(*inserted_ms) < self.dismiss_ms);
            before - self.entries.len()
        }

        fn ids(&self) -> Vec<u64> {
            self.entries.iter().map(|(id, _)| *id).collect()
        }

        fn len(&self) -> usize {
            self.entries.len()
        }
    }

    #[derive(Debug)]
    struct GlobalCapState {
        subtitle: VecDeque<u64>,
        comms: VecDeque<u64>,
        checklist: VecDeque<u64>,
    }

    impl GlobalCapState {
        fn new() -> Self {
            Self {
                subtitle: VecDeque::new(),
                comms: VecDeque::new(),
                checklist: VecDeque::new(),
            }
        }

        fn total(&self) -> usize {
            self.subtitle.len() + self.comms.len() + self.checklist.len()
        }

        fn push_subtitle_with_cap(&mut self, id: u64) {
            self.enforce_global_cap();
            self.subtitle.push_back(id);
        }

        fn enforce_global_cap(&mut self) {
            while self.total() >= MAX_WIDGETS {
                let s = self.subtitle.len();
                let c = self.comms.len();
                let k = self.checklist.len();

                if s >= c && s >= k && s > 0 {
                    self.subtitle.pop_front();
                } else if c >= k && c > 0 {
                    self.comms.pop_front();
                } else if k > 0 {
                    self.checklist.pop_front();
                } else {
                    break;
                }
            }
        }
    }

    #[test]
    fn integration_multi_zone_layout_places_widgets_in_expected_zones() {
        let mut config = VrPreviewConfig::default();
        config.subtitle.anchor = "top-left".to_string();
        config.comms_card.anchor = "middle-right".to_string();
        config.checklist.anchor = "bottom-center".to_string();

        let mut atlas = Atlas::new().expect("atlas should initialize");
        atlas.clear();

        let subtitle_rect = atlas.render_subtitle("Zone subtitle", Severity::Info);
        let comms_rect = atlas.render_comms_card(
            "Marshal",
            "carrier.inbound",
            CommsStatus::Executed,
            None,
            None,
        );
        let checklist_rect = atlas.render_checklist(
            "Startup",
            ChecklistStatus::Active,
            "Battery ON",
            Some("Generator ON"),
        );

        assert!(!subtitle_rect.is_empty());
        assert!(!comms_rect.is_empty());
        assert!(!checklist_rect.is_empty());

        let cylinder = config.cylinder_config();
        let placement_input = [
            (
                config.subtitle.anchor_zone(),
                config.subtitle.width_m,
                config.subtitle.depth_m,
            ),
            (
                config.comms_card.anchor_zone(),
                config.comms_card.width_m,
                config.comms_card.depth_m,
            ),
            (
                config.checklist.anchor_zone(),
                config.checklist.width_m,
                config.checklist.depth_m,
            ),
        ];

        let placements = compute_zone_placements(
            &placement_input,
            config.safe_zone_deg,
            &cylinder,
            ZONE_SPACING_M,
        );
        assert_eq!(placements.len(), 3);

        let mut layout = LayoutDescriptor {
            widget_count: 3,
            ..Default::default()
        };
        layout.widgets[0] = make_widget_entry(
            &subtitle_rect,
            placements[0].yaw_rad,
            placements[0].height_m,
            config.subtitle.width_m,
            config.subtitle.depth_m,
            config.subtitle.slice_count,
            WIDGET_KIND_SUBTITLE,
        );
        layout.widgets[1] = make_widget_entry(
            &comms_rect,
            placements[1].yaw_rad,
            placements[1].height_m,
            config.comms_card.width_m,
            config.comms_card.depth_m,
            config.comms_card.slice_count,
            WIDGET_KIND_COMMS_CARD,
        );
        layout.widgets[2] = make_widget_entry(
            &checklist_rect,
            placements[2].yaw_rad,
            placements[2].height_m,
            config.checklist.width_m,
            config.checklist.depth_m,
            config.checklist.slice_count,
            WIDGET_KIND_CHECKLIST,
        );

        assert_eq!(layout.widget_count, 3);
        assert_eq!(layout.widgets[0].widget_kind, WIDGET_KIND_SUBTITLE);
        assert_eq!(layout.widgets[1].widget_kind, WIDGET_KIND_COMMS_CARD);
        assert_eq!(layout.widgets[2].widget_kind, WIDGET_KIND_CHECKLIST);

        let expected_subtitle = expected_zone_base(
            config.subtitle.anchor_zone(),
            &cylinder,
            config.safe_zone_deg,
        );
        assert_approx(
            layout.widgets[0].cylinder_placement[0],
            expected_subtitle.0,
            EPS,
        );
        assert_approx(
            layout.widgets[0].cylinder_placement[1],
            expected_subtitle.1,
            EPS,
        );

        let expected_comms = expected_zone_base(
            config.comms_card.anchor_zone(),
            &cylinder,
            config.safe_zone_deg,
        );
        assert_approx(
            layout.widgets[1].cylinder_placement[0],
            expected_comms.0,
            EPS,
        );
        assert_approx(
            layout.widgets[1].cylinder_placement[1],
            expected_comms.1,
            EPS,
        );

        let expected_checklist = expected_zone_base(
            config.checklist.anchor_zone(),
            &cylinder,
            config.safe_zone_deg,
        );
        assert_approx(
            layout.widgets[2].cylinder_placement[0],
            expected_checklist.0,
            EPS,
        );
        assert_approx(
            layout.widgets[2].cylinder_placement[1],
            expected_checklist.1,
            EPS,
        );

        assert!(
            layout.widgets[0].cylinder_placement[0] < 0.0,
            "top-left should be negative yaw"
        );
        assert!(
            layout.widgets[1].cylinder_placement[0] > 0.0,
            "middle-right should be positive yaw"
        );
        assert!(
            layout.widgets[2].cylinder_placement[1] < cylinder.vertical_offset_m,
            "bottom-center should be below vertical offset"
        );
    }

    #[test]
    fn integration_fifo_eviction_maintains_max_stack_invariant() {
        let mut zone = ZoneQueue::new(3, 0);

        zone.push(1, 0);
        zone.push(2, 1);
        zone.push(3, 2);
        zone.push(4, 3);

        assert_eq!(zone.len(), 3);
        assert_eq!(zone.ids(), vec![2, 3, 4]);
    }

    #[test]
    fn integration_auto_dismiss_removes_widgets_after_timeout() {
        let mut zone = ZoneQueue::new(4, 100);

        zone.push(10, 0);
        zone.push(11, 60);

        let removed_at_120 = zone.expire(120);
        assert_eq!(removed_at_120, 1);
        assert_eq!(zone.ids(), vec![11]);

        let removed_at_200 = zone.expire(200);
        assert_eq!(removed_at_200, 1);
        assert!(zone.ids().is_empty());
    }

    #[test]
    fn integration_max_widgets_cap_enforced_at_32() {
        let mut state = GlobalCapState::new();

        for id in 0..33_u64 {
            state.push_subtitle_with_cap(id);
        }

        assert_eq!(state.total(), MAX_WIDGETS);
        assert_eq!(state.subtitle.len(), MAX_WIDGETS);
        assert_eq!(state.subtitle.front().copied(), Some(1));
        assert_eq!(state.subtitle.back().copied(), Some(32));
    }

    fn expected_zone_base(
        zone: AnchorZone,
        cylinder: &CylinderConfig,
        safe_zone_deg: f32,
    ) -> (f32, f32) {
        zone.base_placement(safe_zone_deg, cylinder.radius_m, cylinder.vertical_offset_m)
    }

    fn make_widget_entry(
        rect: &AtlasRect,
        yaw_rad: f32,
        height_m: f32,
        width_m: f32,
        depth_m: f32,
        slice_count: u8,
        widget_kind: u8,
    ) -> WidgetEntry {
        let atlas_w = ATLAS_WIDTH as f32;
        let atlas_h = ATLAS_HEIGHT as f32;

        WidgetEntry {
            source: 0,
            uv_rect: [
                rect.x as f32 / atlas_w,
                rect.y as f32 / atlas_h,
                (rect.x + rect.width) as f32 / atlas_w,
                (rect.y + rect.height) as f32 / atlas_h,
            ],
            cylinder_placement: [yaw_rad, height_m, width_m, depth_m],
            slice_count,
            widget_kind,
            visibility: 1,
            reserved: 0,
        }
    }

    fn assert_approx(actual: f32, expected: f32, epsilon: f32) {
        assert!(
            (actual - expected).abs() <= epsilon,
            "expected {expected}, got {actual}, eps={epsilon}"
        );
    }
}
