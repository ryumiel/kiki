//! Radio state extracted from VAICOM chunk 2.
//!
//! Provides a convenient interface to query player radio frequencies.

use crate::vaicom::chunks::{Chunk2Payload, RadioInfo};
use crate::vaicom::state::VaicomState;
use kiki_core::frequency::normalize_freq_to_mhz;

/// Radio state extracted from VAICOM chunk 2.
#[derive(Debug, Clone, Default)]
pub struct VaicomRadioState {
    radios: Vec<RadioInfo>,
}

impl VaicomRadioState {
    pub fn from_domain(radios: &[kiki_core::comms::CommsRadio]) -> Self {
        Self {
            radios: radios
                .iter()
                .map(|radio| RadioInfo {
                    name: radio.name.clone(),
                    freq: radio.frequency_mhz,
                    modulation: radio.modulation.clone(),
                    volume: radio.volume,
                    guard: radio.guard,
                    on: None,
                    intercom: radio.intercom,
                    deviceid: radio.device_id,
                    isavailable: None,
                    am: None,
                    fm: None,
                })
                .collect(),
        }
    }
    /// Create from chunk 2 payload.
    pub fn from_chunk2(chunk: &Chunk2Payload) -> Self {
        Self {
            radios: chunk.radios.clone().unwrap_or_default(),
        }
    }

    /// Create from VaicomState (convenience).
    pub fn from_state(state: &VaicomState) -> Option<Self> {
        state.chunk2.as_ref().map(Self::from_chunk2)
    }

    /// Get frequency of first radio (primary selected frequency) in MHz.
    pub fn get_selected_frequency(&self) -> Option<f64> {
        self.radios.first().map(|r| normalize_freq_to_mhz(r.freq))
    }

    /// Check whether any radio matches the frequency (MHz) at integer-kHz
    /// precision, as used by WorldModel recipient and command validation.
    pub fn is_tuned_to(&self, freq_mhz: f64) -> bool {
        if !freq_mhz.is_finite() || freq_mhz <= 0.0 {
            return false;
        }
        let target_khz = (freq_mhz * 1000.0).round() as u32;
        self.radios.iter().any(|radio| {
            let radio_mhz = normalize_freq_to_mhz(radio.freq);
            radio_mhz.is_finite()
                && radio_mhz > 0.0
                && (radio_mhz * 1000.0).round() as u32 == target_khz
        })
    }

    /// Get all radio frequencies in MHz.
    pub fn get_all_frequencies(&self) -> Vec<f64> {
        self.radios
            .iter()
            .map(|r| normalize_freq_to_mhz(r.freq))
            .collect()
    }

    /// Get number of radios.
    pub fn radio_count(&self) -> usize {
        self.radios.len()
    }

    /// Get radio info by index.
    pub fn get_radio(&self, index: usize) -> Option<&RadioInfo> {
        self.radios.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vaicom::chunks::{Chunk2Payload, RadioInfo};

    fn make_test_chunk2() -> Chunk2Payload {
        Chunk2Payload {
            radios: Some(vec![
                RadioInfo {
                    name: "UHF".to_string(),
                    freq: 251.0,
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
                    name: "VHF".to_string(),
                    freq: 127.5,
                    modulation: Some("AM".to_string()),
                    volume: Some(0.8),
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
        }
    }

    #[test]
    fn test_from_chunk2() {
        let chunk2 = make_test_chunk2();
        let radio_state = VaicomRadioState::from_chunk2(&chunk2);
        assert_eq!(radio_state.radio_count(), 2);
    }

    #[test]
    fn test_get_selected_frequency() {
        let chunk2 = make_test_chunk2();
        let radio_state = VaicomRadioState::from_chunk2(&chunk2);
        assert_eq!(radio_state.get_selected_frequency(), Some(251.0));
    }

    #[test]
    fn test_is_tuned_to_channel() {
        let chunk2 = make_test_chunk2();
        let radio_state = VaicomRadioState::from_chunk2(&chunk2);

        // Exact match
        assert!(radio_state.is_tuned_to(251.0));
        assert!(radio_state.is_tuned_to(127.5));

        // Not tuned
        assert!(!radio_state.is_tuned_to(265.0));

        // Different channels remain rejected.
        assert!(!radio_state.is_tuned_to(251.1));
        assert!(!radio_state.is_tuned_to(250.9));
    }

    #[test]
    fn test_get_all_frequencies() {
        let chunk2 = make_test_chunk2();
        let radio_state = VaicomRadioState::from_chunk2(&chunk2);
        let freqs = radio_state.get_all_frequencies();
        assert_eq!(freqs, vec![251.0, 127.5]);
    }

    #[test]
    fn live_atc_frequency_matches_integer_khz_in_hz_and_mhz() {
        for frequency in [125.00021660513, 125_000_216.605_13] {
            let mut chunk = make_test_chunk2();
            chunk.radios.as_mut().unwrap()[0].freq = frequency;
            let state = VaicomRadioState::from_chunk2(&chunk);
            assert!(state.is_tuned_to(125.00003904843));
            assert!(!state.is_tuned_to(125.001));
            assert!(!state.is_tuned_to(125.025));
        }
    }

    #[test]
    fn invalid_or_intercom_frequencies_do_not_match_a_radio() {
        let mut chunk = make_test_chunk2();
        for frequency in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            chunk.radios.as_mut().unwrap()[0].freq = frequency;
            let state = VaicomRadioState::from_chunk2(&chunk);
            assert!(!state.is_tuned_to(frequency));
            assert!(!state.is_tuned_to(0.0));
            assert!(!state.is_tuned_to(125.0));
        }
    }

    #[test]
    fn test_empty_radios() {
        let chunk2 = Chunk2Payload::default();
        let radio_state = VaicomRadioState::from_chunk2(&chunk2);
        assert_eq!(radio_state.radio_count(), 0);
        assert!(radio_state.get_selected_frequency().is_none());
        assert!(!radio_state.is_tuned_to(251.0));
    }

    #[test]
    fn test_get_radio_by_index() {
        let chunk2 = make_test_chunk2();
        let radio_state = VaicomRadioState::from_chunk2(&chunk2);

        let radio0 = radio_state.get_radio(0).unwrap();
        assert_eq!(radio0.name, "UHF");
        assert_eq!(radio0.freq, 251.0);

        let radio1 = radio_state.get_radio(1).unwrap();
        assert_eq!(radio1.name, "VHF");
        assert_eq!(radio1.freq, 127.5);

        assert!(radio_state.get_radio(2).is_none());
    }

    #[test]
    fn test_from_state_some() {
        let chunk2 = make_test_chunk2();
        let state = VaicomState {
            chunk2: Some(chunk2),
            ..Default::default()
        };
        let radio_state = VaicomRadioState::from_state(&state).unwrap();
        assert_eq!(radio_state.radio_count(), 2);
    }

    #[test]
    fn test_from_state_none() {
        let state = VaicomState::default();
        assert!(VaicomRadioState::from_state(&state).is_none());
    }
}
