use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DcsCommand {
    /// Internal queue envelope; the contained legacy command alone is sent.
    #[serde(skip)]
    Bound {
        expected_context: kiki_core::mission_context::Binding,
        command: Box<DcsCommand>,
    },
    DeviceAction {
        id: String,
        payload: DeviceActionPayload,
    },
    QueryState {
        id: String,
        payload: QueryStatePayload,
    },
    JesterCommand {
        id: String,
        payload: JesterCommandPayload,
    },
    CommSend {
        id: String,
        payload: CommSendPayload,
    },
    Ping {
        id: String,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceActionPayload {
    pub device: u32,
    pub command: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryStatePayload {
    pub query_type: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct JesterCommandPayload {
    pub sequence: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent_id: Option<String>,
}

pub use kiki_core::routing::CommAudience;

#[derive(Debug, Clone, Serialize)]
pub struct CommSendPayload {
    /// Internal queue metadata. VAICOM selects its communicator separately.
    #[serde(skip)]
    pub audience: Option<CommAudience>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_sequence: Option<Vec<u8>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient: Option<String>,
}

impl CommSendPayload {
    /// The native Flight menu supplies its own communicator for a group call.
    pub fn transport_recipient(&self) -> Option<&str> {
        match self.audience {
            Some(CommAudience::OwnFlight) => None,
            Some(CommAudience::NumberedRadioCheck { .. }) | None => self.recipient.as_deref(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DcsResponse {
    pub id: String,
    pub success: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DcsEvent {
    /// Validated owner-channel output, never accepted through legacy JSON.
    #[serde(skip_deserializing)]
    Producer(Box<crate::producer::ProducerEvent>),
    MissionChange {
        payload: MissionChangePayload,
    },
    SimulationStop {
        payload: serde_json::Value,
    },
    Message {
        payload: MessagePayload,
    },
    Response(DcsResponse),
}

#[derive(Debug, Clone, Deserialize)]
pub struct MissionChangePayload {
    #[serde(default)]
    pub mission_name: Option<String>,
    #[serde(default)]
    pub theatre: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MessagePayload {
    pub text: String,
    #[serde(default)]
    pub sender: Option<String>,
    #[serde(default)]
    pub recipient: Option<String>,
    #[serde(default)]
    pub timestamp: Option<f64>,
    #[serde(default)]
    pub message_type: Option<String>,
    #[serde(default)]
    pub frequency_hz: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WeaponStationPayload {
    #[serde(default)]
    pub index: u16,
    #[serde(default)]
    pub count: u16,
    #[serde(default, rename = "weapon_name")]
    pub name: Option<String>,
}

// An omitted block carries no sample. A present block must be an observation.
fn read_nav_displays<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<kiki_core::f14_nav_display::F14NavDisplays>, D::Error> {
    let sample = kiki_core::f14_nav_display::F14NavDisplays::deserialize(deserializer)?;
    if !sample.validate() {
        return Err(serde::de::Error::custom(
            "invalid F-14 navigation display observation",
        ));
    }
    Ok(Some(sample))
}

fn read_tid_block<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<kiki_core::f14_display::TidSample>, D::Error> {
    kiki_core::f14_display::TidSample::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TelemetryPayload {
    pub f14_azimuth: Option<kiki_core::f14_display::AzimuthSample>,
    #[serde(default, deserialize_with = "read_nav_displays")]
    pub f14_nav_displays: Option<kiki_core::f14_nav_display::F14NavDisplays>,
    #[serde(default, deserialize_with = "read_tid_block")]
    pub f14_tid: Option<kiki_core::f14_display::TidSample>,
    #[serde(default)]
    pub indicated_airspeed_kt: Option<f64>,
    #[serde(default)]
    pub vertical_speed_fpm: Option<f64>,
    #[serde(default)]
    pub mach_number: Option<f64>,
    #[serde(default)]
    pub model_time_s: Option<f64>,
    #[serde(default)]
    pub engine_rpm_pct_l: Option<f64>,
    #[serde(default)]
    pub engine_rpm_pct_r: Option<f64>,
    #[serde(default)]
    pub engine_tit_c_l: Option<f64>,
    #[serde(default)]
    pub engine_tit_c_r: Option<f64>,
    #[serde(default)]
    pub engine_ff_kgs_l: Option<f64>,
    #[serde(default)]
    pub engine_ff_kgs_r: Option<f64>,
    #[serde(default)]
    pub fuel_internal_kg: Option<f64>,
    #[serde(default)]
    pub fuel_external_kg: Option<f64>,
    #[serde(default)]
    pub g_force: Option<f64>,
    #[serde(default)]
    pub heading_rad: Option<f64>,
    #[serde(default)]
    pub ownship_position: Option<kiki_core::context_v2::OwnshipPosition>,
    #[serde(default)]
    pub magnetic_yaw_rad: Option<f64>,
    #[serde(default)]
    pub aircraft_type: Option<String>,
    #[serde(default)]
    pub seat_index: Option<u64>,
    #[serde(default)]
    pub true_airspeed_ms: Option<f64>,
    #[serde(default)]
    pub slip_ball: Option<f64>,
    #[serde(default)]
    pub pitch_rad: Option<f64>,
    #[serde(default)]
    pub bank_rad: Option<f64>,
    #[serde(default)]
    pub pilot_name: Option<String>,
    #[serde(default)]
    pub mission_start_s: Option<f64>,
    #[serde(default)]
    pub weapon_stations: Option<Vec<WeaponStationPayload>>,
    #[serde(default)]
    pub cannon_shells: Option<f64>,
    #[serde(default)]
    pub radar_alt_ft: Option<f64>,
    #[serde(default)]
    pub altitude_ft_fallback: Option<f64>,
    #[serde(default)]
    pub afterburner_l: Option<bool>,
    #[serde(default)]
    pub afterburner_r: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum IncomingMessage {
    Event(Box<DcsEvent>),
    Response(#[serde(deserialize_with = "deserialize_response_fallback")] DcsResponse),
}

fn deserialize_response_fallback<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<DcsResponse, D::Error> {
    #[derive(Deserialize)]
    struct Fallback {
        #[serde(rename = "type")]
        kind: Option<String>,
        #[serde(flatten)]
        response: DcsResponse,
    }

    // Retired events must never acknowledge a pending command, even if they
    // also contain the fields required by an untagged response.
    let fallback = Fallback::deserialize(deserializer)?;
    if matches!(fallback.kind.as_deref(), Some("hello" | "telemetry")) {
        return Err(serde::de::Error::custom("retired Export event"));
    }
    Ok(fallback.response)
}

impl IncomingMessage {
    pub fn parse(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_tid_observations_follow_the_producer_shape() {
        use serde_json::json;
        let decode = |v| serde_json::from_value::<TelemetryPayload>(v);
        assert!(decode(json!({})).unwrap().f14_tid.is_none());
        let sample = decode(json!({"f14_tid":{"available":true,"left":""}}))
            .unwrap()
            .f14_tid
            .unwrap();
        assert_eq!(sample.left.as_deref(), Some(""));
        assert!(sample.right.is_none());
        for block in [
            json!(null),
            json!({}),
            json!({"available":false,"extra":0}),
            json!({"available":true,"left":null}),
            json!({"available":true,"left":"1".repeat(33)}),
        ] {
            assert!(decode(json!({"f14_tid":block})).is_err());
        }
    }

    #[test]
    fn navigation_display_samples_require_valid_shapes_and_values() {
        use serde_json::json;
        let decode = |v| serde_json::from_value::<TelemetryPayload>(json!({"f14_nav_displays": v}));
        let valid = json!({"tid":{"available":true,"mode":"IN","alignment_visible":false,"sample_elapsed_s":100.0},
            "hsd":{"available":true,"distance":"022. ","distance_source":"dest","tas":"0297","gs":"0302"},
            "ecmd":{"available":false}});
        assert!(decode(valid.clone()).is_ok());
        let mut invalid = valid.clone();
        invalid["hsd"]["distance_source"] = json!("tacan");
        assert!(decode(invalid).is_err());
        let mut invalid = valid.clone();
        invalid["hsd"]["distance"] = json!("999999999");
        assert!(decode(invalid).is_err());
        let mut invalid = valid.clone();
        invalid["tid"]["mode"] = json!("TRACK");
        assert!(decode(invalid).is_err());
        let mut invalid = valid;
        invalid["ecmd"]["gs"] = json!("0302");
        assert!(decode(invalid).is_err());
        assert!(decode(json!(null)).is_err());
    }

    #[test]
    fn serialize_device_action() {
        let cmd = DcsCommand::DeviceAction {
            id: "cmd_001".to_string(),
            payload: DeviceActionPayload {
                device: 62,
                command: 3550,
                value: Some(1.0),
            },
        };

        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"type\":\"device_action\""));
        assert!(json.contains("\"device\":62"));
        assert!(json.contains("\"command\":3550"));
    }

    #[test]
    fn reject_retired_export_frames() {
        for json in [
            r#"{"type":"hello","version":"1.0.0","source":"dcs"}"#,
            r#"{"type":"telemetry","payload":{"mach_number":0.82}}"#,
            r#"{"type":"hello","version":"1.0.0","id":"cmd_001","success":true}"#,
            r#"{"type":"telemetry","payload":{"mach_number":0.82},"id":"cmd_001","success":true}"#,
        ] {
            assert!(IncomingMessage::parse(json).is_err());
        }
    }

    #[test]
    fn tagged_and_untagged_command_responses_still_deliver() {
        assert!(matches!(
            IncomingMessage::parse(r#"{"id":"cmd_001","success":true}"#),
            Ok(IncomingMessage::Response(response)) if response.id == "cmd_001" && response.success
        ));
        assert!(matches!(
            IncomingMessage::parse(r#"{"type":"response","id":"cmd_002","success":true}"#),
            Ok(IncomingMessage::Event(event)) if matches!(*event, DcsEvent::Response(_))
        ));
    }

    #[test]
    fn deserialize_response() {
        let json = r#"{"id":"cmd_001","success":true}"#;
        let response: DcsResponse = serde_json::from_str(json).unwrap();

        assert_eq!(response.id, "cmd_001");
        assert!(response.success);
        assert!(response.error.is_none());
    }

    #[test]
    fn deserialize_response_with_error() {
        let json = r#"{"id":"cmd_002","success":false,"error":"Device not found"}"#;
        let response: DcsResponse = serde_json::from_str(json).unwrap();

        assert_eq!(response.id, "cmd_002");
        assert!(!response.success);
        assert_eq!(response.error.as_deref(), Some("Device not found"));
    }

    #[test]
    fn deserialize_mission_change() {
        let json = r#"{"type":"mission_change","payload":{"mission_name":"Test Mission","theatre":"Caucasus"}}"#;
        let event: DcsEvent = serde_json::from_str(json).unwrap();

        match event {
            DcsEvent::MissionChange { payload } => {
                assert_eq!(payload.mission_name.as_deref(), Some("Test Mission"));
                assert_eq!(payload.theatre.as_deref(), Some("Caucasus"));
            }
            _ => panic!("Expected MissionChange event"),
        }
    }

    #[test]
    fn serialize_jester_command() {
        let cmd = DcsCommand::JesterCommand {
            id: "jester_001".to_string(),
            payload: JesterCommandPayload {
                sequence: vec![1, 1],
                intent_id: Some("JESTER.RADAR_TWS_AUTO".to_string()),
            },
        };

        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"type\":\"jester_command\""));
        assert!(json.contains("\"sequence\":[1,1]"));
        assert!(json.contains("JESTER.RADAR_TWS_AUTO"));
    }

    #[test]
    fn serialize_comm_send_with_intent() {
        let cmd = DcsCommand::CommSend {
            id: "comm_001".to_string(),
            payload: CommSendPayload {
                audience: None,
                intent_id: Some("COMMS.TANKER_REQUEST_REFUEL".to_string()),
                key_sequence: None,
                recipient: Some("Texaco".to_string()),
            },
        };

        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"type\":\"comm_send\""));
        assert!(json.contains("COMMS.TANKER_REQUEST_REFUEL"));
        assert!(json.contains("Texaco"));
    }

    #[test]
    fn serialize_comm_send_with_keys() {
        let cmd = DcsCommand::CommSend {
            id: "comm_002".to_string(),
            payload: CommSendPayload {
                audience: None,
                intent_id: None,
                key_sequence: Some(vec![8, 1, 1]),
                recipient: None,
            },
        };

        let json = serde_json::to_string(&cmd).unwrap();
        assert!(json.contains("\"type\":\"comm_send\""));
        assert!(json.contains("\"key_sequence\":[8,1,1]"));
    }

    #[test]
    fn deserialize_message_event() {
        let json = r#"{"type":"message","payload":{"text":"Sniper 3-1, cleared to land runway 27","sender":"ATC","timestamp":1234.5,"message_type":"radio"}}"#;
        let event: DcsEvent = serde_json::from_str(json).unwrap();

        match event {
            DcsEvent::Message { payload } => {
                assert_eq!(payload.text, "Sniper 3-1, cleared to land runway 27");
                assert_eq!(payload.sender.as_deref(), Some("ATC"));
                assert_eq!(payload.message_type.as_deref(), Some("radio"));
            }
            _ => panic!("Expected Message event"),
        }
    }

    #[test]
    fn deserialize_telemetry() {
        let json = r#"{"indicated_airspeed_kt":293.0,"vertical_speed_fpm":-500.0,"mach_number":0.82,"model_time_s":3456.7}"#;
        let payload: TelemetryPayload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.indicated_airspeed_kt, Some(293.0));
        assert_eq!(payload.vertical_speed_fpm, Some(-500.0));
        assert_eq!(payload.mach_number, Some(0.82));
        assert_eq!(payload.model_time_s, Some(3456.7));
    }

    #[test]
    fn deserialize_telemetry_partial() {
        let json = r#"{"indicated_airspeed_kt":250.0,"vertical_speed_fpm":100.0}"#;
        let payload: TelemetryPayload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.indicated_airspeed_kt, Some(250.0));
        assert_eq!(payload.vertical_speed_fpm, Some(100.0));
        assert_eq!(payload.mach_number, None);
        assert_eq!(payload.model_time_s, None);
    }

    #[test]
    fn test_deserialize_extended_telemetry() {
        let json = r#"{"indicated_airspeed_kt":100.0,"vertical_speed_fpm":0.0,"mach_number":0.85,"model_time_s":1.0,"engine_rpm_pct_l":85.0,"engine_tit_c_l":650.0,"fuel_internal_kg":3000.0,"heading_rad":1.57}"#;
        let payload: TelemetryPayload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.engine_rpm_pct_l, Some(85.0));
        assert_eq!(payload.engine_tit_c_l, Some(650.0));
        assert_eq!(payload.fuel_internal_kg, Some(3000.0));
        assert_eq!(payload.heading_rad, Some(1.57));
    }

    #[test]
    fn test_deserialize_telemetry_backward_compat() {
        let json = r#"{"indicated_airspeed_kt":100.0,"vertical_speed_fpm":0.0,"mach_number":0.85,"model_time_s":1.0}"#;
        let payload: TelemetryPayload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.engine_rpm_pct_l, None);
        assert_eq!(payload.engine_tit_c_l, None);
        assert_eq!(payload.fuel_internal_kg, None);
        assert_eq!(payload.heading_rad, None);
        assert_eq!(payload.aircraft_type, None);
        assert_eq!(payload.pilot_name, None);
        assert_eq!(payload.indicated_airspeed_kt, Some(100.0));
    }

    #[test]
    fn test_deserialize_weapon_stations() {
        let json = r#"{"weapon_stations":[{"index":1,"count":2,"weapon_name":"AIM-54C"},{"index":3,"count":1,"weapon_name":null}],"cannon_shells":480,"radar_alt_ft":850.5,"altitude_ft_fallback":15234.7,"afterburner_l":false,"afterburner_r":true}"#;
        let payload: TelemetryPayload = serde_json::from_str(json).unwrap();

        let stations = payload
            .weapon_stations
            .expect("weapon_stations should be Some");
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].index, 1);
        assert_eq!(stations[0].count, 2);
        assert_eq!(stations[0].name.as_deref(), Some("AIM-54C"));
        assert_eq!(stations[1].index, 3);
        assert_eq!(stations[1].count, 1);
        assert!(stations[1].name.is_none());

        assert_eq!(payload.cannon_shells, Some(480.0));
        assert_eq!(payload.radar_alt_ft, Some(850.5));
        assert_eq!(payload.altitude_ft_fallback, Some(15234.7));
        assert_eq!(payload.afterburner_l, Some(false));
        assert_eq!(payload.afterburner_r, Some(true));
    }

    #[test]
    fn test_deserialize_armament_backward_compat() {
        let json = r#"{"indicated_airspeed_kt":200.0,"vertical_speed_fpm":0.0,"mach_number":0.85,"model_time_s":1.0}"#;
        let payload: TelemetryPayload = serde_json::from_str(json).unwrap();

        assert_eq!(payload.indicated_airspeed_kt, Some(200.0));
        assert_eq!(payload.mach_number, Some(0.85));

        assert!(payload.weapon_stations.is_none());
        assert!(payload.cannon_shells.is_none());
        assert!(payload.radar_alt_ft.is_none());
        assert!(payload.altitude_ft_fallback.is_none());
        assert!(payload.afterburner_l.is_none());
        assert!(payload.afterburner_r.is_none());
    }

    #[test]
    fn deserialize_existing_events_no_regression() {
        // Verify MissionChange still works
        let mission_json = r#"{"type":"mission_change","payload":{"mission_name":"Test"}}"#;
        let mission_event: DcsEvent = serde_json::from_str(mission_json).unwrap();
        assert!(matches!(mission_event, DcsEvent::MissionChange { .. }));

        // Verify Message still works
        let message_json = r#"{"type":"message","payload":{"text":"Test message"}}"#;
        let message_event: DcsEvent = serde_json::from_str(message_json).unwrap();
        assert!(matches!(message_event, DcsEvent::Message { .. }));
    }
}
