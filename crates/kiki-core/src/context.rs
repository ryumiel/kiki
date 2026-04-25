use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FlightPhase {
    #[default]
    Startup,
    Taxi,
    Takeoff,
    Enroute,
    Bfm,
    Refuel,
    Approach,
    Landing,
    Shutdown,
}

/// PascalCase string representation of `FlightPhase`, matching serde's
/// default Serialize output (`"Startup"`, …, `"Shutdown"`).
///
/// Single canonical helper for borrowing the wire-format string of a
/// `FlightPhase`. Replaces lowercase `phase_label` helpers previously
/// duplicated in `kiki-api/src/server.rs`, `kiki-api/src/stream.rs`,
/// and `kiki-vr/src/vr_overlay.rs`. Exhaustive match — adding a new
/// `FlightPhase` variant fails to compile until this is updated.
pub fn phase_str(p: FlightPhase) -> &'static str {
    match p {
        FlightPhase::Startup => "Startup",
        FlightPhase::Taxi => "Taxi",
        FlightPhase::Takeoff => "Takeoff",
        FlightPhase::Enroute => "Enroute",
        FlightPhase::Bfm => "Bfm",
        FlightPhase::Refuel => "Refuel",
        FlightPhase::Approach => "Approach",
        FlightPhase::Landing => "Landing",
        FlightPhase::Shutdown => "Shutdown",
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Kinematics {
    pub indicated_airspeed_kt: Option<f32>,
    pub altitude_ft: Option<f32>,
    pub vertical_speed_fpm: Option<f32>,
    #[serde(rename = "angle_of_attack")]
    pub aoa_units: Option<f32>,
    pub mach_number: Option<f32>,
    pub radar_alt_ft: Option<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AircraftConfig {
    pub weight_on_wheels: Option<bool>,
    pub gear_down: Option<bool>,
    pub flaps_position: Option<String>,
    pub hook_down: Option<bool>,
    pub dlc_armed: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioState {
    pub selected: Option<String>,
    pub frequency_mhz: Option<f32>,
}

impl RadioState {
    pub fn is_selected(&self) -> bool {
        self.selected.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[deprecated(since = "0.2.0", note = "Use ContextSnapshotV2 from context_v2.rs")]
pub struct ContextSnapshot {
    pub timestamp: Option<String>,
    pub kinematics: Kinematics,
    pub config: AircraftConfig,
    pub radio: Option<RadioState>,
    pub phase: FlightPhase,
    pub phase_confidence: f32,
}

#[allow(deprecated)]
impl Default for ContextSnapshot {
    fn default() -> Self {
        Self {
            timestamp: None,
            kinematics: Kinematics::default(),
            config: AircraftConfig::default(),
            radio: None,
            phase: FlightPhase::Startup,
            phase_confidence: 0.3,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SnapshotSummary {
    pub phase: FlightPhase,
    pub has_radio: bool,
    pub phase_confidence: f32,
}

#[allow(deprecated)]
impl ContextSnapshot {
    pub fn update_phase(&mut self) {
        // Handle missing WOW data: None means no telemetry yet, default to Startup
        let weight_on_wheels = match self.config.weight_on_wheels {
            None => {
                self.phase = FlightPhase::Startup;
                self.phase_confidence = 0.3;
                return;
            }
            Some(wow) => wow,
        };

        // Handle IAS=None gracefully: when DCS Lua is not connected, don't treat "no data" as "0 kt"
        let ias_available = self.kinematics.indicated_airspeed_kt;
        let ias = ias_available.unwrap_or(0.0);

        let gear_down = self.config.gear_down.unwrap_or(false);
        let flaps_extended = self
            .config
            .flaps_position
            .as_deref()
            .map(|position| position != "UP")
            .unwrap_or(false);

        let (phase, confidence) = if weight_on_wheels && ias < 5.0 {
            (FlightPhase::Startup, 0.8)
        } else if weight_on_wheels && ias < 40.0 {
            (FlightPhase::Taxi, 0.7)
        } else if weight_on_wheels && ias >= 40.0 {
            (FlightPhase::Takeoff, 0.7)
        } else if !weight_on_wheels && (gear_down || flaps_extended) {
            let alt = self.kinematics.altitude_ft;
            let alt_ok = alt.map(|a| a < 10_000.0).unwrap_or(true);
            // When IAS is None (DCS Lua not connected), don't allow Approach classification
            // Approach requires both altitude AND speed confirmation
            let spd_ok = ias_available.map(|s| s < 250.0).unwrap_or(false);
            if alt_ok && spd_ok {
                (FlightPhase::Approach, 0.6)
            } else {
                (FlightPhase::Enroute, 0.5)
            }
        } else if !weight_on_wheels {
            // When in flight but IAS is None, use Enroute with low confidence as safe default
            let confidence = if ias_available.is_none() { 0.3 } else { 0.5 };
            (FlightPhase::Enroute, confidence)
        } else {
            (FlightPhase::Startup, 0.3)
        };

        self.phase = phase;
        self.phase_confidence = confidence;
    }

    pub fn summary(&self) -> SnapshotSummary {
        SnapshotSummary {
            phase: self.phase,
            has_radio: self
                .radio
                .as_ref()
                .map(|radio| radio.is_selected())
                .unwrap_or(false),
            phase_confidence: self.phase_confidence,
        }
    }
}

#[cfg(test)]
#[allow(deprecated)]
mod tests {
    use super::*;

    fn snapshot_with(wow: bool, ias: f32, gear: bool, flaps: Option<&str>) -> ContextSnapshot {
        ContextSnapshot {
            timestamp: None,
            kinematics: Kinematics {
                indicated_airspeed_kt: Some(ias),
                altitude_ft: None,
                vertical_speed_fpm: None,
                aoa_units: None,
                mach_number: None,
                radar_alt_ft: None,
            },
            config: AircraftConfig {
                weight_on_wheels: Some(wow),
                gear_down: Some(gear),
                flaps_position: flaps.map(String::from),
                hook_down: None,
                dlc_armed: None,
            },
            radio: None,
            phase: FlightPhase::Startup,
            phase_confidence: 0.0,
        }
    }

    fn snapshot_with_alt_spd(
        wow: bool,
        ias: f32,
        alt: Option<f32>,
        gear: bool,
        flaps: Option<&str>,
    ) -> ContextSnapshot {
        ContextSnapshot {
            timestamp: None,
            kinematics: Kinematics {
                indicated_airspeed_kt: Some(ias),
                altitude_ft: alt,
                vertical_speed_fpm: None,
                aoa_units: None,
                mach_number: None,
                radar_alt_ft: None,
            },
            config: AircraftConfig {
                weight_on_wheels: Some(wow),
                gear_down: Some(gear),
                flaps_position: flaps.map(String::from),
                hook_down: None,
                dlc_armed: None,
            },
            radio: None,
            phase: FlightPhase::Startup,
            phase_confidence: 0.0,
        }
    }

    #[test]
    fn test_startup_wow_low_speed() {
        let mut s = snapshot_with(true, 0.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Startup);
        assert!(s.phase_confidence >= 0.7);
    }

    #[test]
    fn test_taxi_wow_medium_speed() {
        let mut s = snapshot_with(true, 20.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Taxi);
    }

    #[test]
    fn test_takeoff_wow_high_speed() {
        let mut s = snapshot_with(true, 120.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Takeoff);
    }

    #[test]
    fn test_enroute_airborne_clean() {
        let mut s = snapshot_with(false, 300.0, false, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Enroute);
    }

    #[test]
    fn test_approach_airborne_gear_down() {
        let mut s = snapshot_with(false, 150.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Approach);
    }

    #[test]
    fn test_approach_airborne_flaps_extended() {
        let mut s = snapshot_with(false, 150.0, false, Some("FULL"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Approach);
    }

    #[test]
    fn test_approach_gear_and_flaps() {
        let mut s = snapshot_with(false, 130.0, true, Some("HALF"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Approach);
    }

    #[test]
    fn test_taxi_boundary_39kt() {
        let mut s = snapshot_with(true, 39.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Taxi);
    }

    #[test]
    fn test_takeoff_boundary_40kt() {
        let mut s = snapshot_with(true, 40.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Takeoff);
    }

    #[test]
    fn test_startup_boundary_5kt() {
        let mut s = snapshot_with(true, 4.9, true, Some("UP"));
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Startup);

        let mut s2 = snapshot_with(true, 5.0, true, Some("UP"));
        s2.update_phase();
        assert_eq!(s2.phase, FlightPhase::Taxi);
    }

    #[test]
    fn test_default_snapshot_is_startup() {
        let s = ContextSnapshot::default();
        assert_eq!(s.phase, FlightPhase::Startup);
    }

    #[test]
    fn test_missing_data_defaults_to_enroute() {
        let mut s = ContextSnapshot::default();
        s.update_phase();
        assert_eq!(s.phase, FlightPhase::Startup);
    }

    #[test]
    fn test_radio_is_selected() {
        let radio = RadioState {
            selected: Some("UHF".to_string()),
            frequency_mhz: Some(251.0),
        };
        assert!(radio.is_selected());

        let no_radio = RadioState {
            selected: None,
            frequency_mhz: None,
        };
        assert!(!no_radio.is_selected());
    }

    #[test]
    fn test_summary_captures_state() {
        let mut s = snapshot_with(false, 300.0, false, Some("UP"));
        s.radio = Some(RadioState {
            selected: Some("VHF".to_string()),
            frequency_mhz: None,
        });
        s.update_phase();

        let summary = s.summary();
        assert_eq!(summary.phase, FlightPhase::Enroute);
        assert!(summary.has_radio);
        assert!(summary.phase_confidence > 0.0);
    }

    #[test]
    fn test_aoa_units_serde_wire_compat() {
        use serde_json::json;

        let kinematics = Kinematics {
            indicated_airspeed_kt: Some(250.0),
            altitude_ft: Some(5000.0),
            vertical_speed_fpm: Some(500.0),
            aoa_units: Some(15.0),
            mach_number: None,
            radar_alt_ft: None,
        };

        let json = serde_json::to_value(&kinematics).unwrap();
        assert_eq!(
            json["angle_of_attack"], 15.0,
            "Field must serialize with key 'angle_of_attack'"
        );
        assert!(
            json.get("aoa_units").is_none(),
            "Internal field name must not appear in JSON"
        );

        let json_input = json!({
            "indicated_airspeed_kt": 250.0,
            "altitude_ft": 5000.0,
            "vertical_speed_fpm": 500.0,
            "angle_of_attack": 20.0
        });

        let deserialized: Kinematics = serde_json::from_value(json_input).unwrap();
        assert_eq!(
            deserialized.aoa_units,
            Some(20.0),
            "Deserialization must map 'angle_of_attack' JSON key to aoa_units field"
        );
    }
    #[test]
    fn test_approach_rejected_high_altitude() {
        let mut s = snapshot_with_alt_spd(false, 150.0, Some(27_000.0), true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Enroute,
            "Gear down at 27k ft should not trigger Approach"
        );
    }

    #[test]
    fn test_approach_accepted_low_altitude_low_speed() {
        let mut s = snapshot_with_alt_spd(false, 120.0, Some(8_000.0), true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Approach,
            "Gear down at 8k ft and 120 kt should be Approach"
        );
    }

    #[test]
    fn test_approach_flaps_low_altitude() {
        let mut s = snapshot_with_alt_spd(false, 140.0, Some(9_500.0), false, Some("FULL"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Approach,
            "Flaps extended at 9.5k ft should be Approach"
        );
    }

    #[test]
    fn test_approach_fallback_no_telemetry() {
        let mut s = snapshot_with(false, 150.0, true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Approach,
            "Gear down with missing alt/spd should default to Approach"
        );
    }

    #[test]
    fn test_approach_within_thresholds() {
        let mut s = snapshot_with_alt_spd(false, 200.0, Some(5_000.0), true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Approach,
            "5k ft and 200 kt with gear should be Approach"
        );
    }

    #[test]
    fn test_approach_rejected_high_altitude_threshold() {
        let mut s = snapshot_with_alt_spd(false, 150.0, Some(10_000.0), true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Enroute,
            "Gear at exactly 10k ft (boundary) should be Enroute"
        );
    }

    #[test]
    fn test_approach_rejected_high_speed_threshold() {
        let mut s = snapshot_with_alt_spd(false, 250.0, Some(5_000.0), true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Enroute,
            "Gear at exactly 250 kt (boundary) should be Enroute"
        );
    }

    fn snapshot_with_none_ias(wow: bool, gear: bool, flaps: Option<&str>) -> ContextSnapshot {
        ContextSnapshot {
            timestamp: None,
            kinematics: Kinematics {
                indicated_airspeed_kt: None,
                altitude_ft: None,
                vertical_speed_fpm: None,
                aoa_units: None,
                mach_number: None,
                radar_alt_ft: None,
            },
            config: AircraftConfig {
                weight_on_wheels: Some(wow),
                gear_down: Some(gear),
                flaps_position: flaps.map(String::from),
                hook_down: None,
                dlc_armed: None,
            },
            radio: None,
            phase: FlightPhase::Startup,
            phase_confidence: 0.0,
        }
    }

    #[test]
    fn test_ias_none_on_ground_is_startup() {
        let mut s = snapshot_with_none_ias(true, true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Startup,
            "IAS=None on ground should be Startup (0 kt on ground is reasonable)"
        );
    }

    #[test]
    fn test_ias_none_in_flight_is_enroute_low_confidence() {
        let mut s = snapshot_with_none_ias(false, false, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Enroute,
            "IAS=None in flight should be Enroute (safe default)"
        );
        assert_eq!(
            s.phase_confidence, 0.3,
            "IAS=None should have low confidence (0.3)"
        );
    }

    #[test]
    fn test_ias_none_gear_down_not_approach() {
        let mut s = snapshot_with_none_ias(false, true, Some("UP"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Enroute,
            "IAS=None + gear_down should NOT be Approach (was false positive before fix)"
        );
    }

    #[test]
    fn test_ias_none_flaps_extended_not_approach() {
        let mut s = snapshot_with_none_ias(false, false, Some("FULL"));
        s.update_phase();
        assert_eq!(
            s.phase,
            FlightPhase::Enroute,
            "IAS=None + flaps_extended should NOT be Approach (was false positive before fix)"
        );
    }

    #[test]
    fn phase_str_round_trips_with_serde_serialize() {
        // The wire format MUST match serde's default serialization of the
        // enum so phase_str can stand in for `serde_json::to_value` at hot
        // paths without changing the wire shape.
        use serde_json::to_value;
        let variants = [
            FlightPhase::Startup,
            FlightPhase::Taxi,
            FlightPhase::Takeoff,
            FlightPhase::Enroute,
            FlightPhase::Bfm,
            FlightPhase::Refuel,
            FlightPhase::Approach,
            FlightPhase::Landing,
            FlightPhase::Shutdown,
        ];
        for variant in variants {
            let serde_str = to_value(variant).unwrap();
            let serde_str = serde_str.as_str().unwrap();
            assert_eq!(
                phase_str(variant),
                serde_str,
                "phase_str must match serde Serialize output"
            );
        }
    }
}
