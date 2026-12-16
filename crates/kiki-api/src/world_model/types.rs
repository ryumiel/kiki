use kiki_core::world_model_types::SOURCE_DCS_LUA;
pub use kiki_core::world_model_types::{
    RadioContext, ToolValidationContext, ValidationContextProvider,
};

use super::recipients::freq_to_khz;
use super::{ActiveTx, WorldModel};

impl ValidationContextProvider for WorldModel {
    fn provide_validation_context(&self) -> ToolValidationContext {
        self.validation_context()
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
            ActiveTx::Radio(idx) => self
                .comms
                .as_ref()
                .and_then(|c| c.radios.get(idx))
                .and_then(|r| r.intercom)
                .unwrap_or(false),
            _ => false,
        };

        let phase_gate_has_finite_lua_ias = self.latest_lua_has_finite_ias
            && self
                .sources
                .get(SOURCE_DCS_LUA)
                .is_some_and(|source| !source.realtime_stale());

        ToolValidationContext {
            active_tx,
            radio_freqs_khz,
            recipients_on_active_freq: self.resolve_recipients_on_active_freq_for(active_tx),
            all_recipients,
            weight_on_wheels: kiki_core::context_v2::wow_from_bios(&self.snapshot_v2.bios),
            active_radio_is_intercom,
            current_phase: self.snapshot_v2.derived.phase,
            phase_confidence: self.snapshot_v2.derived.phase_confidence,
            phase_gate_has_finite_lua_ias,
        }
    }

    /// Resolve radio context by DCS device ID.
    ///
    /// Searches the current comms radios for an entry whose `device_id` matches
    /// `device_id`, then delegates to [`resolve_radio_context`] with that index.
    /// Returns `None` if no radio with the given device ID is present.
    pub fn resolve_radio_context_by_device_id(&self, device_id: u32) -> Option<RadioContext> {
        let comms = self.comms.as_ref()?;
        let index = comms
            .radios
            .iter()
            .position(|r| r.device_id == Some(device_id))?;
        Some(self.resolve_radio_context(index))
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
    use std::time::{Duration, Instant};

    use super::*;
    use kiki_core::comms::{
        CommsRadio, CommsRecipient, MissionContext, PlayerInfo, VaicomSnapshot,
    };
    use kiki_core::context_v2::{ControlValue, LuaSnapshot};
    use tokio::sync::RwLock;

    fn make_bios_map(entries: &[(&str, ControlValue)]) -> HashMap<String, ControlValue> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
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
            radios_observed: true,
            roster_observed: true,
            presets: None,
            aircraft_id: None,
        }
    }

    #[test]
    fn resolve_radio_context_ambiguous_does_not_pick_first() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&sample_snapshot_for_frequency_resolution());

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
        model.update_from_telemetry(&make_bios_map(&[
            ("EXT_WOW_NOSE", ControlValue::Bool(false)),
            ("EXT_WOW_LEFT", ControlValue::Bool(false)),
            ("EXT_WOW_RIGHT", ControlValue::Bool(false)),
        ]));
        model.update_from_vaicom(&sample_snapshot_for_frequency_resolution());
        tx.send(ActiveTx::Radio(0)).unwrap();

        let context = model.validation_context();

        assert_eq!(context.active_tx, ActiveTx::Radio(0));
        assert_eq!(context.radio_freqs_khz, vec![132_550, 251_000]);
        assert_eq!(context.recipients_on_active_freq.len(), 1);
        assert!(context
            .recipients_on_active_freq
            .contains(&("Batumi Tower".to_string(), "ATC".to_string())));
        assert_eq!(context.weight_on_wheels, Some(false));
        assert_eq!(
            context.current_phase,
            kiki_core::context::FlightPhase::Enroute
        );
        assert!(context.phase_confidence > 0.0);
        assert!(!context.phase_gate_has_finite_lua_ias);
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

    #[test]
    fn validation_context_uses_latest_lua_update_for_phase_gate_ias() {
        let mut model = WorldModel::default();

        model.update_from_lua(&LuaSnapshot {
            ias_kts: Some(320.0),
            ..Default::default()
        });
        assert!(model.validation_context().phase_gate_has_finite_lua_ias);

        model.sources.get_mut(SOURCE_DCS_LUA).unwrap().last_seen_at =
            Some(Instant::now() - Duration::from_secs(3));
        assert!(!model.validation_context().phase_gate_has_finite_lua_ias);

        model.update_from_lua(&LuaSnapshot {
            ias_kts: Some(320.0),
            ..Default::default()
        });
        assert!(model.validation_context().phase_gate_has_finite_lua_ias);

        model.update_from_lua(&LuaSnapshot::default());
        assert_eq!(model.snapshot_v2.lua.ias_kts, Some(320.0));
        assert!(!model.validation_context().phase_gate_has_finite_lua_ias);

        for ias_kts in [Some(f32::NAN), Some(f32::INFINITY), Some(f32::NEG_INFINITY)] {
            model.update_from_lua(&LuaSnapshot {
                ias_kts,
                ..Default::default()
            });
            assert!(!model.validation_context().phase_gate_has_finite_lua_ias);
        }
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
        model.update_from_telemetry(&HashMap::new());
        model.update_from_vaicom(&sample_snapshot_for_frequency_resolution());

        model.active_tx = ActiveTx::Radio(99);
        tx.send(ActiveTx::Radio(0)).unwrap();

        let context = model.validation_context();
        assert_eq!(context.active_tx, ActiveTx::Radio(0));
        assert_eq!(context.recipients_on_active_freq.len(), 1);
        assert!(context
            .recipients_on_active_freq
            .contains(&("Batumi Tower".to_string(), "ATC".to_string())));
        assert_ne!(
            context.active_tx, model.active_tx,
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

        let bios_wow_on = make_bios_map(&[
            ("EXT_WOW_NOSE", ControlValue::Bool(true)),
            ("EXT_WOW_LEFT", ControlValue::Bool(true)),
            ("EXT_WOW_RIGHT", ControlValue::Bool(true)),
        ]);

        model.update_from_telemetry(&bios_wow_on);

        let ctx = model.validation_context();
        assert_eq!(
            ctx.weight_on_wheels,
            Some(true),
            "validation_context should read weight_on_wheels from v2 bios map"
        );

        let bios_wow_off = make_bios_map(&[
            ("EXT_WOW_NOSE", ControlValue::Bool(false)),
            ("EXT_WOW_LEFT", ControlValue::Bool(false)),
            ("EXT_WOW_RIGHT", ControlValue::Bool(false)),
        ]);

        model.update_from_telemetry(&bios_wow_off);

        let ctx = model.validation_context();
        assert_eq!(
            ctx.weight_on_wheels,
            Some(false),
            "validation_context should reflect updated v2 bios values"
        );
    }

    fn snapshot_with_device_ids() -> VaicomSnapshot {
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

    #[test]
    fn resolve_radio_context_by_device_id_finds_uhf_radio() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&snapshot_with_device_ids());

        let ctx = model.resolve_radio_context_by_device_id(3).unwrap();
        assert_eq!(ctx.radio_name.as_deref(), Some("AN/ARC-159"));
        assert_eq!(ctx.frequency_mhz, Some(251.0));
        assert!(!ctx.is_intercom);
    }

    #[test]
    fn resolve_radio_context_by_device_id_finds_vhf_radio() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&snapshot_with_device_ids());

        let ctx = model.resolve_radio_context_by_device_id(4).unwrap();
        assert_eq!(ctx.radio_name.as_deref(), Some("VHF/UHF ARC-182"));
        assert_eq!(ctx.frequency_mhz, Some(132.55));
        assert!(!ctx.is_intercom);
    }

    #[test]
    fn resolve_radio_context_by_device_id_finds_ics() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&snapshot_with_device_ids());

        let ctx = model.resolve_radio_context_by_device_id(2).unwrap();
        assert_eq!(ctx.radio_name.as_deref(), Some("ICS"));
        assert!(ctx.is_intercom);
    }

    #[test]
    fn resolve_radio_context_by_device_id_returns_none_for_unknown_device() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&snapshot_with_device_ids());

        assert!(model.resolve_radio_context_by_device_id(99).is_none());
    }

    #[test]
    fn resolve_radio_context_by_device_id_returns_none_when_no_comms() {
        let model = WorldModel::default();
        assert!(model.resolve_radio_context_by_device_id(3).is_none());
    }

    #[test]
    fn validation_context_passes_through_pre_enriched_carrier() {
        // Enrichment now happens at ingestion time in kiki-dcs to_domain_map(),
        // so the snapshot already has carriers under the "Carrier" key.
        let mut model = WorldModel::default();
        model.update_from_vaicom(&VaicomSnapshot {
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 308.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            }],
            recipients: HashMap::from([
                (
                    "ATC".to_string(),
                    HashMap::from([(
                        3001,
                        CommsRecipient {
                            id: 3001,
                            callsign: "Batumi Tower".to_string(),
                            freq: Some(251.0),
                            ..Default::default()
                        },
                    )]),
                ),
                (
                    "Carrier".to_string(),
                    HashMap::from([
                        (
                            3002,
                            CommsRecipient {
                                id: 3002,
                                callsign: "Kennedy Tower".to_string(),
                                unit_type: Some("CV-67".to_string()),
                                freq: Some(308.0),
                                ..Default::default()
                            },
                        ),
                        (
                            3003,
                            CommsRecipient {
                                id: 3003,
                                callsign: "Paddles".to_string(),
                                unit_type: Some("LSO".to_string()),
                                freq: Some(308.0),
                                ..Default::default()
                            },
                        ),
                    ]),
                ),
            ]),
            ..Default::default()
        });

        let ctx = model.validation_context();

        // Shore ATC stays "ATC"
        assert!(
            ctx.all_recipients.contains(&(
                "Batumi Tower".to_string(),
                "ATC".to_string(),
                Some(251_000)
            )),
            "Shore ATC should keep ATC category"
        );
        // Carrier category passes through from pre-enriched snapshot
        assert!(
            ctx.all_recipients.contains(&(
                "Kennedy Tower".to_string(),
                "Carrier".to_string(),
                Some(308_000)
            )),
            "CV-67 recipient should retain Carrier category"
        );
        assert!(
            ctx.all_recipients.contains(&(
                "Paddles".to_string(),
                "Carrier".to_string(),
                Some(308_000)
            )),
            "LSO recipient should retain Carrier category"
        );
    }
}
