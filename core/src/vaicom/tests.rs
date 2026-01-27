#[cfg(test)]
mod integration_tests {
    use crate::vaicom::protocol::StateChunk;
    use crate::vaicom::radio::VaicomRadioState;
    use crate::vaicom::recipients::RecipientRegistry;
    use crate::vaicom::state::{StateBuffer, VaicomState, STALE_TIMEOUT_SECS};
    use serde_json::json;

    fn mock_chunk_json(cid: u32) -> StateChunk {
        let data = match cid {
            1 => json!({
                "client": "VAICOMPRO",
                "theatre": "PersianGulf",
                "multiplayer": false,
                "vrmode": false
            }),
            2 => json!({
                "playercallsign": "Enfield 1-1",
                "airborne": true,
                "radios": [
                    {"name": "UHF", "freq": 251.0, "modulation": "AM"},
                    {"name": "VHF", "freq": 127.5, "modulation": "AM"}
                ]
            }),
            3 => json!({
                "missiontitle": "Operation Desert Storm",
                "missionbriefing": "CAP patrol over the gulf"
            }),
            4 => json!({
                "availablerecipients": {
                    "AWACS": [
                        {"id_": 1001, "callsign": "Overlord", "freq": 251.0},
                        {"id_": 1002, "callsign": "Magic", "freq": 264.0}
                    ],
                    "Tanker": [
                        {"id_": 2001, "callsign": "Texaco", "freq": 270.0},
                        {"id_": 2002, "callsign": "Shell", "freq": 275.0},
                        {"id_": 2003, "callsign": "Arco", "freq": 280.0}
                    ]
                }
            }),
            _ => json!({}),
        };

        StateChunk {
            cid,
            client: "VAICOMPRO".into(),
            chunk_type: "missiondata.update".into(),
            data,
        }
    }

    fn mock_vaicom_state() -> VaicomState {
        let mut buffer = StateBuffer::new();

        for cid in 1..=4 {
            buffer.add_chunk(mock_chunk_json(cid));
        }
        for cid in 5..=11 {
            buffer.add_chunk(StateChunk {
                cid,
                client: "VAICOMPRO".into(),
                chunk_type: "test".into(),
                data: json!({}),
            });
        }
        buffer.add_chunk(StateChunk {
            cid: 12,
            client: "VAICOMPRO".into(),
            chunk_type: "heartbeat".into(),
            data: json!({}),
        });

        buffer.extract_state()
    }

    #[test]
    fn integration_full_state_assembly_from_12_chunks() {
        let state = mock_vaicom_state();

        assert!(state.chunk1.is_some());
        assert!(state.chunk2.is_some());
        assert!(state.chunk3.is_some());
        assert!(state.chunk4.is_some());
        assert!(state.last_chunk12_time.is_some());

        assert_eq!(state.theatre(), Some("PersianGulf"));
        assert_eq!(state.player_callsign(), Some("Enfield 1-1"));
        assert_eq!(state.mission_title(), Some("Operation Desert Storm"));
        assert_eq!(state.is_airborne(), Some(true));
    }

    #[test]
    fn integration_recipient_discovery_from_mission_state() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);

        let overlord = registry.find_exact("Overlord");
        assert!(overlord.is_some());
        assert_eq!(overlord.unwrap().freq, Some(251.0));

        let texaco = registry.find_exact("Texaco");
        assert!(texaco.is_some());
        assert_eq!(texaco.unwrap().freq, Some(270.0));

        let awacs_list = registry.find_by_category("AWACS");
        assert_eq!(awacs_list.len(), 2);

        let tanker_list = registry.find_by_category("Tanker");
        assert_eq!(tanker_list.len(), 3);
    }

    #[test]
    fn integration_radio_state_extraction() {
        let state = mock_vaicom_state();
        let radio_state = VaicomRadioState::from_state(&state).unwrap();

        assert!(radio_state.is_tuned_to(251.0));
        assert!(radio_state.is_tuned_to(127.5));
        assert!(!radio_state.is_tuned_to(270.0));

        let freqs = radio_state.get_all_frequencies();
        assert!(freqs.contains(&251.0));
        assert!(freqs.contains(&127.5));
    }

    #[test]
    fn integration_frequency_validation_tuned() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);
        let radio_state = VaicomRadioState::from_state(&state).unwrap();

        let overlord = registry.find_exact("Overlord").unwrap();
        let overlord_freq = overlord.freq.unwrap();

        assert!(radio_state.is_tuned_to(overlord_freq));
    }

    #[test]
    fn integration_frequency_validation_not_tuned() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);
        let radio_state = VaicomRadioState::from_state(&state).unwrap();

        let texaco = registry.find_exact("Texaco").unwrap();
        let texaco_freq = texaco.freq.unwrap();

        assert!(!radio_state.is_tuned_to(texaco_freq));
    }

    #[test]
    fn integration_fuzzy_matching_with_suggestions() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);

        let suggestions = registry.suggest_alternatives("Texac", 3);
        assert!(!suggestions.is_empty());
        assert!(suggestions.contains(&"Texaco".to_string()));

        let fuzzy_results = registry.find_fuzzy("Texac", 0.8);
        assert!(!fuzzy_results.is_empty());
        assert!(fuzzy_results.iter().any(|r| r.callsign == "Texaco"));
    }

    #[test]
    fn integration_fuzzy_matching_no_match() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);

        let suggestions = registry.suggest_alternatives("XYZ123", 3);
        assert!(suggestions.is_empty());

        let fuzzy_results = registry.find_fuzzy("XYZ123", 0.8);
        assert!(fuzzy_results.is_empty());
    }

    #[test]
    fn integration_stale_detection_fresh_state() {
        let state = mock_vaicom_state();

        assert!(state.is_fresh());
        assert!(!state.is_stale());
    }

    #[test]
    fn integration_stale_detection_no_heartbeat() {
        let state = VaicomState::default();

        assert!(state.is_stale());
        assert!(!state.is_fresh());
    }

    #[test]
    fn integration_stale_timeout_constant() {
        assert_eq!(STALE_TIMEOUT_SECS, 2);
    }

    #[test]
    fn integration_end_to_end_comm_validation_scenario() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);
        let radio_state = VaicomRadioState::from_state(&state).unwrap();

        let recipient_name = "Overlord";
        let recipient = registry.find_exact(recipient_name).unwrap();
        let freq = recipient.freq.unwrap();
        let is_tuned = radio_state.is_tuned_to(freq);

        assert!(is_tuned, "Overlord is on 251.0, radio is tuned to 251.0");

        let recipient_name = "Texaco";
        let recipient = registry.find_exact(recipient_name).unwrap();
        let freq = recipient.freq.unwrap();
        let is_tuned = radio_state.is_tuned_to(freq);

        assert!(!is_tuned, "Texaco is on 270.0, radio is NOT tuned to that");
        let suggestions = registry.suggest_alternatives(recipient_name, 3);
        assert!(suggestions.contains(&"Shell".to_string()));
        assert!(suggestions.contains(&"Arco".to_string()));
    }

    #[test]
    fn integration_registry_all_recipients() {
        let state = mock_vaicom_state();
        let registry = RecipientRegistry::from_state(&state);

        let all: Vec<_> = registry.all_recipients().collect();
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn integration_radio_multi_radio_support() {
        let state = mock_vaicom_state();
        let radio_state = VaicomRadioState::from_state(&state).unwrap();

        assert_eq!(radio_state.radio_count(), 2);

        let uhf = radio_state.get_radio(0).unwrap();
        assert_eq!(uhf.name.as_str(), "UHF");

        let vhf = radio_state.get_radio(1).unwrap();
        assert_eq!(vhf.name.as_str(), "VHF");
    }
}
