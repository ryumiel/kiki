use kiki_core::comms::CommsRecipient;
use kiki_core::routing::RoutingCategory;

use super::{ActiveTx, WorldModel};

impl WorldModel {
    pub fn resolve_recipients_on_active_freq(&self) -> Vec<(String, String)> {
        self.resolve_recipients_on_active_freq_for(*self.active_tx_rx.borrow())
    }

    pub(super) fn resolve_recipients_on_active_freq_for(
        &self,
        active_tx: ActiveTx,
    ) -> Vec<(String, String)> {
        let active_freq_khz = match self.active_radio_frequency_for(active_tx) {
            Some(freq_mhz) => freq_to_khz(freq_mhz),
            None => return vec![],
        };
        let comms = match self.comms.as_ref() {
            Some(comms) => comms,
            None => return vec![],
        };

        let player_unit_id = comms.player.unit_id;
        let mut matches = Vec::new();
        for (category, recipients) in &comms.recipients {
            for recipient in recipients.values() {
                if player_unit_id.is_some() && Some(recipient.id) == player_unit_id {
                    continue;
                }

                if recipient_matches_frequency(recipient, active_freq_khz) {
                    let enriched = RoutingCategory::refine_vaicom_category(
                        category,
                        recipient.unit_type.as_deref(),
                        recipient.fullname.as_deref(),
                    );
                    matches.push((recipient.callsign.clone(), enriched.to_string()));
                }
            }
        }

        matches
    }
}

pub(super) fn freq_to_khz(mhz: f64) -> u32 {
    (mhz * 1000.0).round() as u32
}

pub(super) fn recipient_matches_frequency(
    recipient: &CommsRecipient,
    active_freq_khz: u32,
) -> bool {
    if recipient
        .freq
        .is_some_and(|recipient_freq_mhz| freq_to_khz(recipient_freq_mhz) == active_freq_khz)
    {
        return true;
    }

    recipient.altfreq.as_ref().is_some_and(|altfreq| {
        altfreq
            .iter()
            .any(|freq_mhz| freq_to_khz(*freq_mhz) == active_freq_khz)
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use kiki_core::comms::{
        CommsRadio, CommsRecipient, MissionContext, PlayerInfo, VaicomSnapshot,
    };

    fn sample_snapshot() -> VaicomSnapshot {
        VaicomSnapshot {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                multiplayer: Some(false),
                ..Default::default()
            },
            player: PlayerInfo {
                callsign: Some("Viper 1-1".to_string()),
                username: Some("Pilot123".to_string()),
                coalition: Some("blue".to_string()),
                unit_id: Some(42),
                airborne: Some(true),
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 242.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            }],
            recipients: HashMap::from([(
                "AWACS".to_string(),
                HashMap::from([(
                    1001,
                    CommsRecipient {
                        id: 1001,
                        callsign: "Overlord Duplicate".to_string(),
                        freq: Some(251.0),
                        altfreq: Some(vec![243.0, 121.5]),
                        ..Default::default()
                    },
                )]),
            )]),
            presets: None,
            aircraft_id: None,
        }
    }

    fn sample_snapshot_for_frequency_resolution() -> VaicomSnapshot {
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
            presets: None,
            aircraft_id: None,
        }
    }

    #[test]
    fn normalizes_hz_frequencies_to_mhz_at_boundary() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&sample_snapshot());

        let comms = model.comms.as_ref().unwrap();
        assert_eq!(comms.radios[0].frequency_mhz, 242.0);
        let awacs = comms.recipients.get("AWACS").unwrap();
        let recipient = awacs.get(&1001).unwrap();
        assert_eq!(recipient.freq, Some(251.0));
        assert_eq!(recipient.altfreq, Some(vec![243.0, 121.5]));
    }

    #[test]
    fn recipients_are_deduped_by_id_per_category() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&sample_snapshot());

        let awacs = model
            .comms
            .as_ref()
            .unwrap()
            .recipients
            .get("AWACS")
            .unwrap();
        assert_eq!(awacs.len(), 1);
        assert!(awacs.contains_key(&1001));
        assert_eq!(awacs.get(&1001).unwrap().callsign, "Overlord Duplicate");
    }

    #[test]
    fn freq_to_khz_converts_expected_values() {
        assert_eq!(freq_to_khz(265.0), 265_000);
        assert_eq!(freq_to_khz(132.55), 132_550);
        assert_eq!(freq_to_khz(251.0), 251_000);
    }

    #[test]
    fn resolve_recipients_on_active_freq_matches_by_integer_khz() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        model.update_from_vaicom(&sample_snapshot_for_frequency_resolution());

        tx.send(ActiveTx::Radio(1)).unwrap();
        let resolved = model.resolve_recipients_on_active_freq();

        assert_eq!(resolved.len(), 2);
        assert!(resolved.contains(&("Kutaisi Tower".to_string(), "ATC".to_string())));
        assert!(resolved.contains(&("Overlord".to_string(), "AWACS".to_string())));
    }

    #[test]
    fn resolve_recipients_on_active_freq_matches_altfreq() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        let mut snapshot = sample_snapshot();
        snapshot.radios = vec![CommsRadio {
            name: "UHF".to_string(),
            frequency_mhz: 243.0,
            modulation: Some("AM".to_string()),
            volume: Some(1.0),
            guard: Some(false),
            intercom: None,
            device_id: None,
        }];
        model.update_from_vaicom(&snapshot);

        tx.send(ActiveTx::Radio(0)).unwrap();
        let resolved = model.resolve_recipients_on_active_freq();

        assert!(resolved.contains(&("Overlord Duplicate".to_string(), "AWACS".to_string())));
    }

    #[test]
    fn resolve_recipients_on_active_freq_excludes_player_unit_id() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        let snapshot = VaicomSnapshot {
            player: PlayerInfo {
                unit_id: Some(5001),
                ..Default::default()
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 265.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            }],
            recipients: HashMap::from([(
                "Tanker".to_string(),
                HashMap::from([
                    (
                        5001,
                        CommsRecipient {
                            id: 5001,
                            callsign: "Colt 11".to_string(),
                            freq: Some(265.0),
                            ..Default::default()
                        },
                    ),
                    (
                        5002,
                        CommsRecipient {
                            id: 5002,
                            callsign: "Arco 11".to_string(),
                            freq: Some(265.0),
                            ..Default::default()
                        },
                    ),
                ]),
            )]),
            ..Default::default()
        };

        model.update_from_vaicom(&snapshot);
        tx.send(ActiveTx::Radio(0)).unwrap();

        let resolved = model.resolve_recipients_on_active_freq();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0], ("Arco 11".to_string(), "Tanker".to_string()));
    }

    #[test]
    fn resolve_recipients_on_active_freq_enriches_carrier_via_unit_type() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        let snapshot = VaicomSnapshot {
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 308.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            }],
            recipients: HashMap::from([(
                "ATC".to_string(),
                HashMap::from([
                    (
                        3001,
                        CommsRecipient {
                            id: 3001,
                            callsign: "Kennedy Tower".to_string(),
                            unit_type: Some("CV-67".to_string()),
                            freq: Some(308.0),
                            ..Default::default()
                        },
                    ),
                    (
                        3002,
                        CommsRecipient {
                            id: 3002,
                            callsign: "Batumi Tower".to_string(),
                            freq: Some(251.0),
                            ..Default::default()
                        },
                    ),
                ]),
            )]),
            ..Default::default()
        };

        model.update_from_vaicom(&snapshot);
        tx.send(ActiveTx::Radio(0)).unwrap();

        let resolved = model.resolve_recipients_on_active_freq();
        assert_eq!(resolved.len(), 1);
        assert_eq!(
            resolved[0],
            ("Kennedy Tower".to_string(), "Carrier".to_string()),
            "Carrier recipient should have enriched category via unit_type"
        );
    }

    #[test]
    fn resolve_recipients_enriches_carrier_via_fullname_when_no_unit_type() {
        // Realistic VAICOM path: unit_type is None, fullname carries the identity
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        let snapshot = VaicomSnapshot {
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 225.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            }],
            recipients: HashMap::from([(
                "ATC".to_string(),
                HashMap::from([
                    (
                        4001,
                        CommsRecipient {
                            id: 4001,
                            callsign: "Stennis".to_string(),
                            fullname: Some("John C. Stennis".to_string()),
                            unit_type: None, // VAICOM Lua does not send type
                            freq: Some(225.0),
                            ..Default::default()
                        },
                    ),
                    (
                        4002,
                        CommsRecipient {
                            id: 4002,
                            callsign: "Kutaisi Tower".to_string(),
                            fullname: Some("Kutaisi-Kopitnari".to_string()),
                            unit_type: None,
                            freq: Some(225.0),
                            ..Default::default()
                        },
                    ),
                ]),
            )]),
            ..Default::default()
        };

        model.update_from_vaicom(&snapshot);
        tx.send(ActiveTx::Radio(0)).unwrap();

        let resolved = model.resolve_recipients_on_active_freq();
        assert_eq!(resolved.len(), 2);
        assert!(
            resolved.contains(&("Stennis".to_string(), "Carrier".to_string())),
            "Carrier recipient should be enriched via fullname"
        );
        assert!(
            resolved.contains(&("Kutaisi Tower".to_string(), "ATC".to_string())),
            "Shore ATC should remain ATC"
        );
    }
}
