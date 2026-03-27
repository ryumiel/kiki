use crate::dcs_bios::{DcsBiosParser, F14Telemetry};
use kiki_core::context_v2::ContextSnapshotV2;

pub struct IngestCoordinator {
    parser: DcsBiosParser,
}

impl IngestCoordinator {
    pub fn new() -> Self {
        Self {
            parser: DcsBiosParser::new(),
        }
    }

    pub fn process_dcs_bios_packet(&mut self, data: &[u8]) {
        self.parser.parse_packet(data);
    }

    pub fn ingest_snapshot_v2(&self, telemetry: &F14Telemetry) -> ContextSnapshotV2 {
        let mut snapshot = ContextSnapshotV2::default();
        telemetry.apply_to_shared(&mut snapshot);
        snapshot
    }

    pub fn current_telemetry(&self) -> F14Telemetry {
        F14Telemetry::extract_from_memory(self.parser.memory())
    }
}

impl Default for IngestCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::instrument_panel::InstrumentPanel;

    #[test]
    fn test_process_packet_updates_state() {
        let mut ingest = IngestCoordinator::new();

        // Simulate a DCS-BIOS packet with gear lever down (bit 15 at 0x1200)
        let packet = [
            0x55, 0x55, 0x55, 0x55, // sync
            0x00, 0x12, // address 0x1200
            0x02, 0x00, // length 2
            0x00, 0x80, // data: bit 15 set (gear down)
        ];

        ingest.process_dcs_bios_packet(&packet);
        let telemetry = ingest.current_telemetry();
        assert!(telemetry.gear.unwrap().lever_down.into_inner());
    }

    #[test]
    fn test_ingest_v2_engine_in_instrument_panel() {
        let telemetry = F14Telemetry {
            engine_rpm_l: Some(0.85),
            engine_tit_l: Some(0.6),
            engine_nozzle_l: Some(0.4),
            afterburner_zone_l: Some(0),
            ..Default::default()
        };

        let ingest = IngestCoordinator::new();
        let v2 = ingest.ingest_snapshot_v2(&telemetry);

        // Engine gauges are denormalized into the instrument panel
        match &v2.instrument_panel {
            Some(InstrumentPanel::F14(panel)) => {
                assert!(panel.engine_l.rpm_pct.is_some());
                assert!(panel.engine_l.egt_c.is_some());
                assert!(panel.engine_l.nozzle_pct.is_some());
            }
            None => panic!("instrument_panel should be Some"),
        }
        // Afterburner zone is inherently correct → shared engine
        assert_eq!(v2.engine.left.afterburner_zone, Some(0));
    }

    #[test]
    fn test_ingest_v2_instrument_panel_populated() {
        let telemetry = F14Telemetry {
            gen_l_sw: Some(true),
            hyd_press_comb: Some(0.7),
            warn_bingo: Some(true),
            ..Default::default()
        };

        let ingest = IngestCoordinator::new();
        let v2 = ingest.ingest_snapshot_v2(&telemetry);

        match &v2.instrument_panel {
            Some(InstrumentPanel::F14(panel)) => {
                assert_eq!(panel.gen_l.map(|v| v.into_inner()), Some(true));
                // 0.7 * 4000 = 2800 PSI
                assert!((panel.hyd_press_comb_psi.unwrap().into_inner() - 2800.0).abs() < 1.0);
                assert_eq!(panel.warn_bingo.map(|v| v.into_inner()), Some(true));
            }
            None => panic!("instrument_panel should be Some"),
        }
    }

    #[test]
    fn test_ingest_v2_section_meta_is_bios() {
        let telemetry = F14Telemetry::default();

        let ingest = IngestCoordinator::new();
        let v2 = ingest.ingest_snapshot_v2(&telemetry);

        assert_eq!(v2.engine_meta.source, Some("dcs_bios".to_string()));
        assert_eq!(
            v2.instrument_panel_meta.source,
            Some("dcs_bios".to_string())
        );
    }
}
