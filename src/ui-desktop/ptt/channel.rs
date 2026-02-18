#![allow(dead_code)]
//! Channel resolution: maps PTT channel → VAICOM radio freq → recipient.
//!
//! Given a [`PttChannel`], looks up the corresponding radio frequency from
//! [`VaicomRadioState`] and scans the [`RecipientRegistry`] for a matching
//! recipient. Channels like ICS and JarvisDirect skip frequency lookup.

use naval_aviation_core::vaicom::radio::VaicomRadioState;
use naval_aviation_core::vaicom::recipients::RecipientRegistry;
use serde::{Deserialize, Serialize};

use super::handler::PttChannel;

/// Frequency matching tolerance in MHz.
/// Covers rounding from Hz→MHz normalization (e.g. 265000000 Hz → 265.0 MHz).
const FREQ_TOLERANCE_MHZ: f64 = 0.05;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecipientType {
    Radio,
    Ics,
    JarvisDirect,
    ReservedMp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PttChannelContext {
    pub channel: PttChannel,
    pub radio_name: Option<String>,
    pub frequency_mhz: Option<f64>,
    pub recipient: Option<String>,
    pub recipient_category: Option<String>,
    pub recipient_type: RecipientType,
}

/// Normalize a raw frequency to MHz.
///
/// VAICOM may report frequencies in Hz (e.g. 265000000.0) or already in MHz
/// (e.g. 265.0). Values above 100,000 are assumed to be in Hz.
fn normalize_freq_to_mhz(freq_raw: f64) -> f64 {
    if freq_raw > 100_000.0 {
        freq_raw / 1_000_000.0
    } else {
        freq_raw
    }
}

/// Resolve a PTT channel to its full context.
///
/// - **Radio1/Radio2**: looks up the radio frequency via `VaicomRadioState`,
///   then scans `RecipientRegistry` for a recipient on that frequency.
/// - **Ics**: no frequency lookup; always resolves as ICS.
/// - **JarvisDirect**: no frequency lookup; always resolves as JarvisDirect.
/// - **ReservedMp**: no frequency lookup; always resolves as ReservedMp.
pub fn resolve_channel_context(
    channel: PttChannel,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> PttChannelContext {
    match channel {
        PttChannel::Radio1 => resolve_radio(channel, 0, radio_state, registry),
        PttChannel::Radio2 => resolve_radio(channel, 1, radio_state, registry),
        PttChannel::Ics => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Ics,
        },
        PttChannel::JarvisDirect => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::JarvisDirect,
        },
        PttChannel::ReservedMp => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::ReservedMp,
        },
    }
}

/// Check if the resolved channel has a listener (someone will hear the pilot).
///
/// Returns `true` if:
/// - Channel is ICS (crew always listening)
/// - Channel is JarvisDirect (Jarvis always listening)
/// - A radio recipient was found
pub fn has_listener(context: &PttChannelContext) -> bool {
    match context.recipient_type {
        RecipientType::Ics | RecipientType::JarvisDirect => true,
        RecipientType::Radio => context.recipient.is_some(),
        RecipientType::ReservedMp => false,
    }
}

// ── Internal ──

fn resolve_radio(
    channel: PttChannel,
    radio_index: usize,
    radio_state: &VaicomRadioState,
    registry: &RecipientRegistry,
) -> PttChannelContext {
    let radio = radio_state.get_radio(radio_index);

    let (radio_name, freq_mhz) = match radio {
        Some(info) => {
            let freq = normalize_freq_to_mhz(info.freq);
            (Some(info.name.clone()), Some(freq))
        }
        None => (None, None),
    };

    let (recipient, recipient_category) = freq_mhz
        .and_then(|freq| find_recipient_by_freq(registry, freq))
        .map(|(callsign, category)| (Some(callsign), Some(category)))
        .unwrap_or((None, None));

    PttChannelContext {
        channel,
        radio_name,
        frequency_mhz: freq_mhz,
        recipient,
        recipient_category,
        recipient_type: RecipientType::Radio,
    }
}

/// Scan all recipients for one whose frequency matches within tolerance.
fn find_recipient_by_freq(
    registry: &RecipientRegistry,
    target_mhz: f64,
) -> Option<(String, String)> {
    registry.iter_by_category().find_map(|(category, r)| {
        r.freq.and_then(|f| {
            let f_mhz = normalize_freq_to_mhz(f);
            if (f_mhz - target_mhz).abs() < FREQ_TOLERANCE_MHZ {
                Some((r.callsign.clone(), category.to_string()))
            } else {
                None
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use naval_aviation_core::vaicom::chunks::{Chunk2Payload, RadioInfo, Recipient};
    use naval_aviation_core::vaicom::radio::VaicomRadioState;
    use naval_aviation_core::vaicom::recipients::RecipientRegistry;
    use std::collections::HashMap;

    // ── Helpers ──

    fn make_radio_state(radios: Vec<(&str, f64)>) -> VaicomRadioState {
        let infos: Vec<RadioInfo> = radios
            .into_iter()
            .map(|(name, freq)| RadioInfo {
                name: name.to_string(),
                freq,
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
            radios: Some(infos),
            ..Default::default()
        })
    }

    fn make_registry(entries: Vec<(&str, &str, f64)>) -> RecipientRegistry {
        let mut map: HashMap<String, Vec<Recipient>> = HashMap::new();
        for (i, (category, callsign, freq)) in entries.iter().enumerate() {
            map.entry(category.to_string())
                .or_default()
                .push(Recipient {
                    id: i as u64 + 1,
                    callsign: callsign.to_string(),
                    freq: Some(*freq),
                    ..Default::default()
                });
        }
        // RecipientRegistry fields are private, so build from VaicomState
        // with chunk4 containing our test data.
        use naval_aviation_core::vaicom::chunks::Chunk4Payload;
        use naval_aviation_core::vaicom::state::VaicomState;
        let state = VaicomState {
            chunk4: Some(Chunk4Payload {
                availablerecipients: Some(map),
            }),
            ..Default::default()
        };
        RecipientRegistry::from_state(&state)
    }

    fn empty_registry() -> RecipientRegistry {
        RecipientRegistry::default()
    }

    fn empty_radio_state() -> VaicomRadioState {
        VaicomRadioState::default()
    }

    // ── Tests ──

    #[test]
    fn test_radio1_resolves_to_recipient() {
        let radio = make_radio_state(vec![("UHF", 265.0), ("VHF", 127.5)]);
        let registry = make_registry(vec![
            ("Tanker", "Texaco", 265.0),
            ("AWACS", "Overlord", 251.0),
        ]);

        let ctx = resolve_channel_context(PttChannel::Radio1, &radio, &registry);
        assert_eq!(ctx.channel, PttChannel::Radio1);
        assert_eq!(ctx.radio_name.as_deref(), Some("UHF"));
        assert_eq!(ctx.frequency_mhz, Some(265.0));
        assert_eq!(ctx.recipient.as_deref(), Some("Texaco"));
        assert_eq!(ctx.recipient_type, RecipientType::Radio);
        assert!(has_listener(&ctx));
    }

    #[test]
    fn test_radio2_resolves_to_recipient() {
        let radio = make_radio_state(vec![("UHF", 265.0), ("VHF", 251.0)]);
        let registry = make_registry(vec![
            ("Tanker", "Texaco", 265.0),
            ("AWACS", "Overlord", 251.0),
        ]);

        let ctx = resolve_channel_context(PttChannel::Radio2, &radio, &registry);
        assert_eq!(ctx.channel, PttChannel::Radio2);
        assert_eq!(ctx.radio_name.as_deref(), Some("VHF"));
        assert_eq!(ctx.frequency_mhz, Some(251.0));
        assert_eq!(ctx.recipient.as_deref(), Some("Overlord"));
        assert!(has_listener(&ctx));
    }

    #[test]
    fn test_ics_no_frequency_lookup() {
        let radio = make_radio_state(vec![("UHF", 265.0)]);
        let registry = make_registry(vec![("Tanker", "Texaco", 265.0)]);

        let ctx = resolve_channel_context(PttChannel::Ics, &radio, &registry);
        assert_eq!(ctx.channel, PttChannel::Ics);
        assert!(ctx.radio_name.is_none());
        assert!(ctx.frequency_mhz.is_none());
        assert!(ctx.recipient.is_none());
        assert_eq!(ctx.recipient_type, RecipientType::Ics);
        assert!(has_listener(&ctx));
    }

    #[test]
    fn test_jarvis_direct_no_frequency_lookup() {
        let radio = make_radio_state(vec![("UHF", 265.0)]);
        let registry = make_registry(vec![("Tanker", "Texaco", 265.0)]);

        let ctx = resolve_channel_context(PttChannel::JarvisDirect, &radio, &registry);
        assert_eq!(ctx.channel, PttChannel::JarvisDirect);
        assert!(ctx.radio_name.is_none());
        assert!(ctx.frequency_mhz.is_none());
        assert!(ctx.recipient.is_none());
        assert_eq!(ctx.recipient_type, RecipientType::JarvisDirect);
        assert!(has_listener(&ctx));
    }

    #[test]
    fn test_reserved_mp_no_frequency_lookup() {
        let radio = make_radio_state(vec![("UHF", 265.0)]);
        let registry = make_registry(vec![("Tanker", "Texaco", 265.0)]);

        let ctx = resolve_channel_context(PttChannel::ReservedMp, &radio, &registry);
        assert_eq!(ctx.channel, PttChannel::ReservedMp);
        assert!(ctx.radio_name.is_none());
        assert!(ctx.frequency_mhz.is_none());
        assert!(ctx.recipient.is_none());
        assert_eq!(ctx.recipient_type, RecipientType::ReservedMp);
        assert!(!has_listener(&ctx));
    }

    #[test]
    fn test_radio_no_matching_recipient() {
        let radio = make_radio_state(vec![("UHF", 300.0)]); // No recipient on 300 MHz
        let registry = make_registry(vec![
            ("Tanker", "Texaco", 265.0),
            ("AWACS", "Overlord", 251.0),
        ]);

        let ctx = resolve_channel_context(PttChannel::Radio1, &radio, &registry);
        assert_eq!(ctx.channel, PttChannel::Radio1);
        assert_eq!(ctx.radio_name.as_deref(), Some("UHF"));
        assert_eq!(ctx.frequency_mhz, Some(300.0));
        assert!(ctx.recipient.is_none());
        assert_eq!(ctx.recipient_type, RecipientType::Radio);
        assert!(!has_listener(&ctx));
    }

    #[test]
    fn test_radio_empty_state_returns_none() {
        let radio = empty_radio_state();
        let registry = make_registry(vec![("Tanker", "Texaco", 265.0)]);

        let ctx = resolve_channel_context(PttChannel::Radio1, &radio, &registry);
        assert!(ctx.radio_name.is_none());
        assert!(ctx.frequency_mhz.is_none());
        assert!(ctx.recipient.is_none());
        assert!(!has_listener(&ctx));
    }

    #[test]
    fn test_radio_empty_registry_returns_none() {
        let radio = make_radio_state(vec![("UHF", 265.0)]);
        let registry = empty_registry();

        let ctx = resolve_channel_context(PttChannel::Radio1, &radio, &registry);
        assert_eq!(ctx.frequency_mhz, Some(265.0));
        assert!(ctx.recipient.is_none());
        assert!(!has_listener(&ctx));
    }

    #[test]
    fn test_freq_normalization_hz_to_mhz() {
        // Radio reports in Hz, recipient in MHz — should still match
        let radio = make_radio_state(vec![("UHF", 265_000_000.0)]);
        let registry = make_registry(vec![("Tanker", "Texaco", 265.0)]);

        let ctx = resolve_channel_context(PttChannel::Radio1, &radio, &registry);
        assert_eq!(ctx.frequency_mhz, Some(265.0));
        assert_eq!(ctx.recipient.as_deref(), Some("Texaco"));
    }

    #[test]
    fn test_has_listener_semantics() {
        // Radio with recipient → true
        let with_recipient = PttChannelContext {
            channel: PttChannel::Radio1,
            radio_name: Some("UHF".into()),
            frequency_mhz: Some(265.0),
            recipient: Some("Texaco".into()),
            recipient_category: Some("Tanker".into()),
            recipient_type: RecipientType::Radio,
        };
        assert!(has_listener(&with_recipient));

        // Radio without recipient → false
        let no_recipient = PttChannelContext {
            channel: PttChannel::Radio1,
            radio_name: Some("UHF".into()),
            frequency_mhz: Some(300.0),
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Radio,
        };
        assert!(!has_listener(&no_recipient));

        // ICS → always true
        let ics = PttChannelContext {
            channel: PttChannel::Ics,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Ics,
        };
        assert!(has_listener(&ics));

        // JarvisDirect → always true
        let jarvis = PttChannelContext {
            channel: PttChannel::JarvisDirect,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::JarvisDirect,
        };
        assert!(has_listener(&jarvis));

        // ReservedMp → always false
        let mp = PttChannelContext {
            channel: PttChannel::ReservedMp,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::ReservedMp,
        };
        assert!(!has_listener(&mp));
    }
}
