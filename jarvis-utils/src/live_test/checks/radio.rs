use crate::live_test::results::CheckResult;
use naval_aviation_core::vaicom::radio::VaicomRadioState;

pub struct RadioFrequencyCheck;

impl RadioFrequencyCheck {
    pub fn check(radio_state: &VaicomRadioState, expected_freq: f64) -> CheckResult {
        let name = "Radio Frequency".to_string();
        let freqs = radio_state.get_all_frequencies();

        let tolerance = 0.1;
        let success = freqs.iter().any(|&f| (f - expected_freq).abs() < tolerance);

        let message = if success {
            None
        } else {
            if freqs.is_empty() {
                Some("No radios detected".to_string())
            } else {
                Some(format!(
                    "Expected ~{} MHz, but found: {}",
                    expected_freq,
                    freqs
                        .iter()
                        .map(|f| format!("{:.3}", f))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        };

        CheckResult {
            name,
            success,
            message,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use naval_aviation_core::vaicom::chunks::RadioInfo;

    fn make_mock_radio_state(freqs: Vec<f64>) -> VaicomRadioState {
        use naval_aviation_core::vaicom::chunks::Chunk2Payload;
        let radios = freqs
            .into_iter()
            .map(|f| RadioInfo {
                name: "Test".to_string(),
                freq: f,
                modulation: None,
                volume: None,
                guard: None,
                on: None,
                intercom: None,
                deviceid: None,
                isavailable: None,
                am: None,
                fm: None,
            })
            .collect();

        VaicomRadioState::from_chunk2(&Chunk2Payload {
            radios: Some(radios),
            ..Default::default()
        })
    }

    #[test]
    fn test_radio_frequency_check_success() {
        let state = make_mock_radio_state(vec![251.0, 127.5]);
        let result = RadioFrequencyCheck::check(&state, 251.0);
        assert!(result.success);
        assert!(result.message.is_none());
    }

    #[test]
    fn test_radio_frequency_check_tolerance() {
        let state = make_mock_radio_state(vec![251.05]);
        let result = RadioFrequencyCheck::check(&state, 251.0);
        assert!(result.success);
    }

    #[test]
    fn test_radio_frequency_check_failure() {
        let state = make_mock_radio_state(vec![127.5]);
        let result = RadioFrequencyCheck::check(&state, 251.0);
        assert!(!result.success);
        assert!(result.message.unwrap().contains("Expected ~251 MHz"));
    }

    #[test]
    fn test_radio_frequency_check_no_radios() {
        let state = make_mock_radio_state(vec![]);
        let result = RadioFrequencyCheck::check(&state, 251.0);
        assert!(!result.success);
        assert_eq!(result.message.unwrap(), "No radios detected");
    }
}
