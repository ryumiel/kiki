use crate::core::speech::RecipientClass;

use super::recipients::freq_to_khz;
use super::{ActiveTx, WorldModel};

#[derive(Debug, Clone)]
pub struct ToolValidationContext {
    pub active_tx: ActiveTx,
    pub radio_freqs_khz: Vec<u32>,
    pub recipients_on_active_freq: Vec<(String, String)>,
    pub all_recipients: Vec<(String, String, Option<u32>)>,
    pub weight_on_wheels: Option<bool>,
    pub active_radio_is_intercom: bool,
}

impl ToolValidationContext {
    pub fn any_radio_tuned_to_khz(&self, freq_khz: u32) -> bool {
        self.radio_freqs_khz.contains(&freq_khz)
    }
}

/// Core-level resolved radio context for a given radio index.
/// UI-agnostic -- no dependency on PttTxSlot or PttChannelContext.
#[derive(Debug, Clone)]
pub struct RadioContext {
    pub radio_index: usize,
    pub radio_name: Option<String>,
    pub frequency_mhz: Option<f64>,
    pub player_callsign: Option<String>,
    pub recipient: Option<String>,
    pub recipient_category: Option<String>,
    pub recipients_on_frequency: Vec<(String, String)>,
    pub is_intercom: bool,
}

impl RadioContext {
    /// Whether a radio listener exists (recipient resolved on this frequency).
    pub fn has_listener(&self) -> bool {
        self.is_intercom || !self.recipients_on_frequency.is_empty()
    }

    /// Resolve RecipientClass from the category string.
    pub fn recipient_class(&self) -> Option<RecipientClass> {
        self.recipient_category.as_deref().and_then(RecipientClass::from_category)
    }
}

impl WorldModel {
    pub fn validation_context(&self) -> ToolValidationContext {
        let active_tx = *self.active_tx_rx.borrow();
        let (radio_freqs_khz, all_recipients) = match self.comms.as_ref() {
            Some(comms) => {
                let radio_freqs_khz = comms
                    .radios
                    .iter()
                    .map(|radio| freq_to_khz(radio.frequency_mhz))
                    .collect();

                let mut all_recipients = Vec::new();
                for (category, recipients) in &comms.recipients {
                    for recipient in recipients.values() {
                        if let Some(primary_mhz) = recipient.freq {
                            all_recipients.push((
                                recipient.callsign.clone(),
                                category.clone(),
                                Some(freq_to_khz(primary_mhz)),
                            ));
                        } else {
                            all_recipients.push((
                                recipient.callsign.clone(),
                                category.clone(),
                                None,
                            ));
                        }

                        if let Some(altfreq) = recipient.altfreq.as_ref() {
                            for alt_mhz in altfreq {
                                all_recipients.push((
                                    recipient.callsign.clone(),
                                    category.clone(),
                                    Some(freq_to_khz(*alt_mhz)),
                                ));
                            }
                        }
                    }
                }

                (radio_freqs_khz, all_recipients)
            }
            None => (vec![], vec![]),
        };

        let active_radio_is_intercom = match active_tx {
            ActiveTx::Radio(idx) => self.comms.as_ref()
                .and_then(|c| c.radios.get(idx))
                .and_then(|r| r.intercom)
                .unwrap_or(false),
            _ => false,
        };

        ToolValidationContext {
            active_tx,
            radio_freqs_khz,
            recipients_on_active_freq: self.resolve_recipients_on_active_freq_for(active_tx),
            all_recipients,
            weight_on_wheels: self.snapshot_v2.controls.weight_on_wheels,
            active_radio_is_intercom,
        }
    }

    /// Resolve radio context for a given radio index (0 = Radio1, 1 = Radio2).
    ///
    /// Resolves recipients against the specified radio's frequency directly,
    /// independent of the current `active_tx` watch channel.
    pub fn resolve_radio_context(&self, radio_index: usize) -> RadioContext {
        let comms = self.comms.as_ref();
        let radio = comms.and_then(|c| c.radios.get(radio_index));
        let player_callsign = comms.and_then(|c| c.player.callsign.clone());

        let is_intercom = radio.and_then(|r| r.intercom).unwrap_or(false);

        let (radio_name, frequency_mhz) = match radio {
            Some(r) => (Some(r.name.clone()), Some(r.frequency_mhz)),
            None => (None, None),
        };

        let recipients = if is_intercom {
            // ICS (intercom) provides both Jester (AI RIO) and Ground Crew recipients.
            // This enables grammar for both Jester commands (radar, weapons, etc.)
            // and Ground Crew commands (ground power, chocks, etc.) on intercom.
            vec![
                ("Jester".to_string(), "Jester".to_string()),
                ("Ground Crew".to_string(), "Crew".to_string()),
            ]
        } else {
            self.resolve_recipients_on_active_freq_for(ActiveTx::Radio(radio_index))
        };
        let (recipient, recipient_category) = if recipients.len() == 1 {
            (
                recipients.first().map(|(callsign, _)| callsign.clone()),
                recipients.first().map(|(_, category)| category.clone()),
            )
        } else {
            (None, None)
        };

        RadioContext {
            radio_index,
            radio_name,
            frequency_mhz,
            player_callsign,
            recipient,
            recipient_category,
            recipients_on_frequency: recipients,
            is_intercom,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::dcs_bios::F14Telemetry;
    use crate::vaicom::chunks::{
        Chunk1Payload, Chunk2Payload, Chunk4Payload, RadioInfo, Recipient,
    };
    use crate::vaicom::VaicomState;
    use tokio::sync::RwLock;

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
    fn resolve_radio_context_ambiguous_does_not_pick_first() {
        let mut model = WorldModel::default();
        model.update_from_vaicom_state(&sample_vaicom_state_for_frequency_resolution());

        let context = model.resolve_radio_context(1);

        assert_eq!(context.recipient, None);
        assert_eq!(context.recipient_category, None);
        assert_eq!(context.recipients_on_frequency.len(), 2);
        assert!(context
            .recipients_on_frequency
            .contains(&("Kutaisi Tower".to_string(), "ATC".to_string())));
        assert!(context
            .recipients_on_frequency
            .contains(&("Overlord".to_string(), "AWACS".to_string())));
    }

    #[test]
    fn validation_context_builds_complete_snapshot() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        model.update_from_telemetry(&F14Telemetry {
            weight_on_wheels: Some(false),
            ..Default::default()
        });
        model.update_from_vaicom_state(&sample_vaicom_state_for_frequency_resolution());
        tx.send(ActiveTx::Radio(0)).unwrap();

        let context = model.validation_context();

        assert_eq!(context.active_tx, ActiveTx::Radio(0));
        assert_eq!(context.radio_freqs_khz, vec![132_550, 251_000]);
        assert_eq!(context.recipients_on_active_freq.len(), 1);
        assert!(context
            .recipients_on_active_freq
            .contains(&("Batumi Tower".to_string(), "ATC".to_string())));
        assert_eq!(context.weight_on_wheels, Some(false));
        assert_eq!(context.all_recipients.len(), 5);
        assert!(context.any_radio_tuned_to_khz(132_550));
        assert!(!context.any_radio_tuned_to_khz(305_000));
        assert!(context.all_recipients.contains(&(
            "Batumi Tower".to_string(),
            "ATC".to_string(),
            Some(132_550)
        )));
        assert!(context.all_recipients.contains(&(
            "Kutaisi Tower".to_string(),
            "ATC".to_string(),
            Some(251_000)
        )));
        assert!(context.all_recipients.contains(&(
            "Overlord".to_string(),
            "AWACS".to_string(),
            Some(251_000)
        )));
        assert!(context.all_recipients.contains(&(
            "Overlord".to_string(),
            "AWACS".to_string(),
            Some(243_000)
        )));
        assert!(context.all_recipients.contains(&(
            "Overlord".to_string(),
            "AWACS".to_string(),
            Some(121_500)
        )));
    }

    #[tokio::test]
    async fn test_active_tx_watch_propagates_to_validation_context() {
        let (model, tx) = WorldModel::new_with_active_tx_sender();

        tx.send(ActiveTx::Radio(0)).unwrap();

        let ctx = model.validation_context();
        assert_eq!(ctx.active_tx, ActiveTx::Radio(0));
    }

    #[tokio::test]
    async fn test_active_tx_watch_no_write_lock_required() {
        let (model, tx) = WorldModel::new_with_active_tx_sender();
        let model = RwLock::new(model);

        let read_guard = model.read().await;
        tx.send(ActiveTx::Radio(1)).unwrap();

        let ctx = read_guard.validation_context();
        assert_eq!(ctx.active_tx, ActiveTx::Radio(1));
        drop(read_guard);
    }

    #[tokio::test]
    async fn test_validation_context_reads_from_watch() {
        let (mut model, tx) = WorldModel::new_with_active_tx_sender();
        model.update_from_telemetry(&F14Telemetry::default());
        model.update_from_vaicom_state(&sample_vaicom_state_for_frequency_resolution());

        model.active_tx = ActiveTx::Radio(99);
        tx.send(ActiveTx::Radio(0)).unwrap();

        let context = model.validation_context();
        assert_eq!(context.active_tx, ActiveTx::Radio(0));
        assert_eq!(context.recipients_on_active_freq.len(), 1);
        assert!(context
            .recipients_on_active_freq
            .contains(&("Batumi Tower".to_string(), "ATC".to_string())));
        assert_ne!(
            context.active_tx,
            model.active_tx,
            "validation context must read ActiveTx from watch receiver"
        );
    }

    #[test]
    fn test_resolve_radio_context_default_model_all_none() {
        let model = WorldModel::default();
        let ctx = model.resolve_radio_context(0);
        assert_eq!(ctx.radio_index, 0);
        assert!(ctx.radio_name.is_none());
        assert!(ctx.frequency_mhz.is_none());
        assert!(ctx.recipient.is_none());
        assert!(ctx.recipient_category.is_none());
    }

    #[test]
    fn test_radio_context_has_listener_false_when_no_recipient() {
        let model = WorldModel::default();
        let ctx = model.resolve_radio_context(0);
        assert!(!ctx.has_listener());
    }

    #[test]
    fn test_radio_context_recipient_class_none_when_no_category() {
        let model = WorldModel::default();
        let ctx = model.resolve_radio_context(0);
        assert!(ctx.recipient_class().is_none());
    }

    #[test]
    fn test_validation_context_uses_v2() {
        let mut model = WorldModel::default();

        let mut telemetry = F14Telemetry::default();
        telemetry.weight_on_wheels = Some(true);

        model.update_from_telemetry(&telemetry);

        let ctx = model.validation_context();
        assert_eq!(
            ctx.weight_on_wheels,
            Some(true),
            "validation_context should read weight_on_wheels from v2 snapshot"
        );

        let mut telemetry_gear_up = F14Telemetry::default();
        telemetry_gear_up.weight_on_wheels = Some(false);

        model.update_from_telemetry(&telemetry_gear_up);

        let ctx = model.validation_context();
        assert_eq!(
            ctx.weight_on_wheels,
            Some(false),
            "validation_context should reflect updated v2 value"
        );
    }
}
