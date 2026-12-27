use std::collections::HashMap;

use kiki_core::comms::{CommsRadio, CommsRecipient, MissionContext, PlayerInfo, VaicomSnapshot};

pub(super) fn sample_snapshot_for_frequency_resolution() -> VaicomSnapshot {
    VaicomSnapshot {
        mission: MissionContext {
            theatre: Some("Caucasus".to_string()),
            ..Default::default()
        },
        player: PlayerInfo::default(),
        radios: vec![
            CommsRadio {
                name: "VHF".to_string(),
                frequency_mhz: 132.55,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            },
            CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            },
        ],
        recipients: HashMap::from([
            (
                "ATC".to_string(),
                HashMap::from([
                    (
                        2001,
                        CommsRecipient {
                            id: 2001,
                            callsign: "Batumi Tower".to_string(),
                            freq: Some(132.55),
                            ..Default::default()
                        },
                    ),
                    (
                        2002,
                        CommsRecipient {
                            id: 2002,
                            callsign: "Kutaisi Tower".to_string(),
                            freq: Some(251.0),
                            ..Default::default()
                        },
                    ),
                ]),
            ),
            (
                "AWACS".to_string(),
                HashMap::from([(
                    3001,
                    CommsRecipient {
                        id: 3001,
                        callsign: "Overlord".to_string(),
                        freq: Some(251.0),
                        altfreq: Some(vec![243.0, 121.5]),
                        ..Default::default()
                    },
                )]),
            ),
        ]),
        radios_observed: true,
        roster_observed: true,
        presets: None,
        aircraft_id: None,
    }
}

pub(super) fn f14_snapshot_with_device_ids() -> VaicomSnapshot {
    VaicomSnapshot {
        radios: vec![
            CommsRadio {
                name: "ICS".to_string(),
                frequency_mhz: 0.0,
                modulation: None,
                volume: None,
                guard: None,
                intercom: Some(true),
                device_id: Some(2),
            },
            CommsRadio {
                name: "AN/ARC-159".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: Some(3),
            },
            CommsRadio {
                name: "VHF/UHF ARC-182".to_string(),
                frequency_mhz: 132.55,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: Some(4),
            },
        ],
        aircraft_id: Some("F-14B".to_string()),
        ..Default::default()
    }
}
