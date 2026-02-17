use crate::context::{AircraftConfig, ContextSnapshot, Kinematics};
use crate::dcs_bios::{DcsBiosParser, F14Telemetry};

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

    pub fn ingest_snapshot(&self) -> ContextSnapshot {
        let telemetry = F14Telemetry::extract_from_memory(self.parser.memory());
        let mut snapshot = Self::telemetry_to_snapshot(&telemetry);
        snapshot.update_phase();
        snapshot
    }

    fn telemetry_to_snapshot(telemetry: &F14Telemetry) -> ContextSnapshot {
        let flaps_position = telemetry.flaps_position.map(|f| {
            if f < 0.1 {
                "UP".to_string()
            } else if f < 0.5 {
                "HALF".to_string()
            } else {
                "FULL".to_string()
            }
        });

        ContextSnapshot {
            timestamp: None,
            kinematics: Kinematics {
                indicated_airspeed_kt: None,
                altitude_ft: telemetry.altitude_ft,
                vertical_speed_fpm: None,
                aoa_units: telemetry.aoa_units.map(|a| a * 30.0),
                mach_number: None,
                // estimated: 0-5000ft gauge range
                radar_alt_ft: telemetry.radar_alt_normalized.map(|v| v * 5000.0),
            },
            config: AircraftConfig {
                weight_on_wheels: telemetry.weight_on_wheels,
                gear_down: Some(telemetry.gear.all_down()),
                flaps_position,
                hook_down: telemetry.hook_down,
                dlc_armed: None,
            },
            radio: None,
            phase: crate::context::FlightPhase::Startup,
            phase_confidence: 0.3,
        }
    }

    pub fn current_telemetry(&self) -> F14Telemetry {
        F14Telemetry::extract_from_memory(self.parser.memory())
    }

    pub fn update_from_telemetry(&self, telemetry: &F14Telemetry) -> ContextSnapshot {
        let mut snapshot = Self::telemetry_to_snapshot(telemetry);
        snapshot.update_phase();
        snapshot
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

    #[test]
    fn test_ingest_empty_produces_enroute_snapshot() {
        // Test that empty memory (no WOW data) produces Startup phase
        let mut snapshot = ContextSnapshot::default();
        snapshot.update_phase();
        assert_eq!(snapshot.phase, crate::context::FlightPhase::Startup);
    }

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
        assert!(telemetry.gear.lever_down);
    }

    #[test]
    fn test_radar_alt_propagated() {
        let mut telemetry = F14Telemetry::default();
        telemetry.altitude_ft = Some(15_000.0);
        telemetry.weight_on_wheels = Some(false);
        telemetry.radar_alt_normalized = Some(0.5);

        let snapshot = IngestCoordinator::telemetry_to_snapshot(&telemetry);

        assert_eq!(
            snapshot.kinematics.radar_alt_ft,
            Some(2500.0),
            "radar_alt_ft should be 0.5 * 5000.0 = 2500.0 ft"
        );
    }
}
