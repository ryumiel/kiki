use std::collections::HashMap;

use kiki_core::frequency::normalize_freq_to_mhz;
use kiki_dcs::vaicom::chunks::Recipient;
use kiki_dcs::vaicom::VaicomState;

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
                    matches.push((recipient.callsign.clone(), category.clone()));
                }
            }
        }

        matches
    }
}

pub(super) fn freq_to_khz(mhz: f64) -> u32 {
    (mhz * 1000.0).round() as u32
}

pub(super) fn recipient_matches_frequency(recipient: &Recipient, active_freq_khz: u32) -> bool {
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

fn normalize_recipient_callsign(callsign: &str, fullname: Option<&str>) -> String {
    let trimmed = callsign.trim();
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown") {
        return callsign.to_string();
    }

    if let Some(fullname) = fullname {
        if let Some(alias) = carrier_callsign_from_fullname(fullname) {
            return alias.to_string();
        }
    }

    callsign.to_string()
}

fn carrier_callsign_from_fullname(fullname: &str) -> Option<&'static str> {
    let lowered = fullname.to_ascii_lowercase();
    if lowered.contains("theodore roosevelt") || lowered.contains("cvn-71") {
        return Some("Roosevelt");
    }
    if lowered.contains("abraham lincoln") || lowered.contains("cvn-72") {
        return Some("Lincoln");
    }
    if lowered.contains("george washington") || lowered.contains("cvn-73") {
        return Some("Washington");
    }
    if lowered.contains("john c. stennis")
        || lowered.contains("john c stennis")
        || lowered.contains("cvn-74")
    {
        return Some("Stennis");
    }
    if lowered.contains("harry s. truman")
        || lowered.contains("harry s truman")
        || lowered.contains("cvn-75")
    {
        return Some("Truman");
    }

    None
}

pub(super) fn recipients_by_category(
    state: &VaicomState,
) -> HashMap<String, HashMap<u64, Recipient>> {
    let mut recipients: HashMap<String, HashMap<u64, Recipient>> = HashMap::new();

    let mut merge = |available: &Option<HashMap<String, Vec<Recipient>>>| {
        if let Some(by_category) = available {
            for (category, list) in by_category {
                let category_map = recipients.entry(category.clone()).or_default();
                for recipient in list {
                    let mut normalized = recipient.clone();
                    normalized.freq = normalized.freq.map(normalize_freq_to_mhz);
                    normalized.altfreq = normalized
                        .altfreq
                        .map(|v| v.into_iter().map(normalize_freq_to_mhz).collect());
                    normalized.callsign = normalize_recipient_callsign(
                        &normalized.callsign,
                        normalized.fullname.as_deref(),
                    );
                    category_map.insert(normalized.id, normalized);
                }
            }
        }
    };

    if let Some(chunk) = &state.chunk4 {
        merge(&chunk.availablerecipients);
    }
    if let Some(chunk) = &state.chunk5 {
        merge(&chunk.availablerecipients);
    }
    if let Some(chunk) = &state.chunk6 {
        merge(&chunk.availablerecipients);
    }
    if let Some(chunk) = &state.chunk7 {
        merge(&chunk.availablerecipients);
    }
    if let Some(chunk) = &state.chunk8 {
        merge(&chunk.availablerecipients);
    }

    recipients
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_dcs::vaicom::chunks::{Chunk1Payload, Chunk2Payload, Chunk4Payload, RadioInfo};

    fn sample_vaicom_state() -> VaicomState {
        let mut recipients = HashMap::new();
        recipients.insert(
            "AWACS".to_string(),
            vec![
                Recipient {
                    id: 1001,
                    callsign: "Overlord".to_string(),
                    freq: Some(242_000_000.0),
                    ..Default::default()
                },
                Recipient {
                    id: 1001,
                    callsign: "Overlord Duplicate".to_string(),
                    freq: Some(251_000_000.0),
                    altfreq: Some(vec![243_000_000.0, 121_500_000.0]),
                    ..Default::default()
                },
            ],
        );

        VaicomState {
            chunk1: Some(Chunk1Payload {
                theatre: Some("Caucasus".to_string()),
                multiplayer: Some(false),
                ..Default::default()
            }),
            chunk2: Some(Chunk2Payload {
                playercallsign: Some("Viper 1-1".to_string()),
                playerusername: Some("Pilot123".to_string()),
                playercoalition: Some("blue".to_string()),
                playerunitid: Some(42),
                airborne: Some(true),
                radios: Some(vec![RadioInfo {
                    name: "UHF".to_string(),
                    freq: 242_000_000.0,
                    modulation: Some("AM".to_string()),
                    volume: Some(1.0),
                    guard: Some(false),
                    on: None,
                    intercom: None,
                    deviceid: None,
                    isavailable: None,
                    am: None,
                    fm: None,
                }]),
                ..Default::default()
            }),
            chunk4: Some(Chunk4Payload {
                availablerecipients: Some(recipients),
            }),
            ..Default::default()
        }
    }

    fn sample_vaicom_state_for_frequency_resolution() -> VaicomState {
        let mut recipients = HashMap::new();
        recipients.insert(
            "ATC".to_string(),
            vec![
                Recipient {
                    id: 2001,
                    callsign: "Batumi Tower".to_string(),
                    freq: Some(132_550_000.0),
                    ..Default::default()
                },
                Recipient {
                    id: 2002,
                    callsign: "Kutaisi Tower".to_string(),
                    freq: Some(251_000_000.0),
                    ..Default::default()
                },
            ],
        );
        recipients.insert(
            "AWACS".to_string(),
            vec![Recipient {
                id: 3001,
                callsign: "Overlord".to_string(),
                freq: Some(251_000_000.0),
                altfreq: Some(vec![243_000_000.0, 121_500_000.0]),
                ..Default::default()
            }],
        );

        VaicomState {
            chunk1: Some(Chunk1Payload {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            }),
            chunk2: Some(Chunk2Payload {
                radios: Some(vec![
                    RadioInfo {
                        name: "VHF".to_string(),
                        freq: 132_550_000.0,
                        modulation: Some("AM".to_string()),
                        volume: Some(1.0),
                        guard: Some(false),
                        on: None,
                        intercom: None,
                        deviceid: None,
                        isavailable: None,
                        am: None,
                        fm: None,
                    },
                    RadioInfo {
                        name: "UHF".to_string(),
                        freq: 251_000_000.0,
                        modulation: Some("AM".to_string()),
                        volume: Some(1.0),
                        guard: Some(false),
                        on: None,
                        intercom: None,
                        deviceid: None,
                        isavailable: None,
                        am: None,
                        fm: None,
                    },
                ]),
                ..Default::default()
            }),
            chunk4: Some(Chunk4Payload {
                availablerecipients: Some(recipients),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn normalizes_hz_frequencies_to_mhz_at_boundary() {
        let mut model = WorldModel::default();
        model.update_from_vaicom_state(&sample_vaicom_state());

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
        model.update_from_vaicom_state(&sample_vaicom_state());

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
        model.update_from_vaicom_state(&sample_vaicom_state_for_frequency_resolution());

        tx.send(ActiveTx::Radio(1)).unwrap();
        let resolved = model.resolve_recipients_on_active_freq();

        assert_eq!(resolved.len(), 2);
        assert!(resolved.contains(&("Kutaisi Tower".to_string(), "ATC".to_string())));
        assert!(resolved.contains(&("Overlord".to_string(), "AWACS".to_string())));
    }

    #[test]
    fn resolve_recipients_on_active_freq_matches_altfreq() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        let mut state = sample_vaicom_state();
        if let Some(chunk2) = state.chunk2.as_mut() {
            chunk2.radios = Some(vec![RadioInfo {
                name: "UHF".to_string(),
                freq: 243_000_000.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                on: None,
                intercom: None,
                deviceid: None,
                isavailable: None,
                am: None,
                fm: None,
            }]);
        }
        model.update_from_vaicom_state(&state);

        tx.send(ActiveTx::Radio(0)).unwrap();
        let resolved = model.resolve_recipients_on_active_freq();

        assert!(resolved.contains(&("Overlord Duplicate".to_string(), "AWACS".to_string())));
    }

    #[test]
    fn resolve_recipients_on_active_freq_excludes_player_unit_id() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        let mut state = sample_vaicom_state_for_frequency_resolution();

        if let Some(chunk2) = state.chunk2.as_mut() {
            chunk2.playerunitid = Some(5001);
            chunk2.radios = Some(vec![RadioInfo {
                name: "UHF".to_string(),
                freq: 265_000_000.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                on: None,
                intercom: None,
                deviceid: None,
                isavailable: None,
                am: None,
                fm: None,
            }]);
        }

        let mut recipients = HashMap::new();
        recipients.insert(
            "Tanker".to_string(),
            vec![
                Recipient {
                    id: 5001,
                    callsign: "Colt 11".to_string(),
                    freq: Some(265_000_000.0),
                    ..Default::default()
                },
                Recipient {
                    id: 5002,
                    callsign: "Arco 11".to_string(),
                    freq: Some(265_000_000.0),
                    ..Default::default()
                },
            ],
        );
        state.chunk4 = Some(Chunk4Payload {
            availablerecipients: Some(recipients),
        });

        model.update_from_vaicom_state(&state);
        tx.send(ActiveTx::Radio(0)).unwrap();

        let resolved = model.resolve_recipients_on_active_freq();
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0], ("Arco 11".to_string(), "Tanker".to_string()));
    }

    #[test]
    fn recipient_normalization_synthesizes_carrier_callsign_from_fullname() {
        let mut recipients = HashMap::new();
        recipients.insert(
            "Carrier".to_string(),
            vec![Recipient {
                id: 7101,
                callsign: "unknown".to_string(),
                fullname: Some("CVN-72 Abraham Lincoln".to_string()),
                freq: Some(127_500_000.0),
                ..Default::default()
            }],
        );

        let state = VaicomState {
            chunk4: Some(Chunk4Payload {
                availablerecipients: Some(recipients),
            }),
            ..Default::default()
        };

        let categories = recipients_by_category(&state);
        let carrier = categories
            .get("Carrier")
            .and_then(|by_id| by_id.get(&7101))
            .expect("carrier recipient should exist");

        assert_eq!(carrier.callsign, "Lincoln");
    }
}
