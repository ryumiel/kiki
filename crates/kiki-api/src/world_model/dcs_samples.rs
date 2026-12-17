//! DCS fields are derived only from captures admitted for this player.
use super::{
    recipients::{freq_to_khz, recipient_matches_frequency},
    Observed, SourceStatus, VaicomSnapshot, WorldModel, SOURCE_DCS_BIOS, SOURCE_VAICOM_STATE,
};
use kiki_core::{
    context_v2::{derive_power_state, wow_from_bios, PowerState},
    mission_context::Binding,
};
use std::{collections::HashMap, time::Instant};

#[derive(Clone, Debug, Default)]
pub struct DcsSamples {
    pub aircraft: Option<String>,
    pub power: Observed<bool>,
    pub wow: Observed<bool>,
    pub radios: Option<RadioSamples>,
}

#[derive(Clone, Debug, Default)]
pub struct ChannelRoster {
    pub id: usize,
    pub incarnation: u64,
    pub continuity: u64,
    pub pairs: Option<Vec<(String, String)>>,
}

#[derive(Clone, Debug)]
pub struct RadioSamples {
    pub at_ms: u64,
    pub generation: u64,
    /// One-based radio positions. A missing value is an invalid list.
    pub channels: Vec<ChannelRoster>,
}

#[derive(Clone, Debug)]
pub(super) struct PanelCapture {
    binding: Binding,
    marker: u64,
    receipt: SourceStatus,
    radios: RadioSamples,
}

// A complete enumeration establishes who must be checked, not who is
// on this channel. Qualify each capture before comparing continuity.
fn channel_roster(snapshot: &VaicomSnapshot, mhz: f64) -> Option<Vec<(String, String)>> {
    if !mhz.is_finite() || mhz <= 0. {
        return None;
    }
    let channel = freq_to_khz(mhz);
    let valid = |s: &str| !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= 128;
    let mut pairs = Vec::new();
    for (category, entries) in &snapshot.recipients {
        for recipient in entries.values() {
            if snapshot.player.unit_id == Some(recipient.id) {
                continue;
            }
            if recipient_matches_frequency(recipient, channel) {
                if pairs.len() >= 256 || !valid(&recipient.callsign) || !valid(category) {
                    return None;
                }
                pairs.push((recipient.callsign.clone(), category.clone()));
            } else if !recipient.freq.is_some_and(|f| f.is_finite() && f > 0.) {
                // Zero is the panel fallback for an unreadable primary.
                // A matching alternate above can still prove membership.
                return None;
            }
        }
    }
    pairs.sort_unstable();
    Some(pairs)
}

impl WorldModel {
    pub fn update_from_panel(
        &mut self,
        snapshot: &VaicomSnapshot,
        count: Option<usize>,
        at: Instant,
    ) {
        self.update_from_associated_vaicom(snapshot);
        let source = SOURCE_VAICOM_STATE;
        let mut receipt = self.sources[source].clone();
        receipt.last_seen_at = Some(at);
        let marker = self.observations.validity_marker(source);
        let complete = snapshot.roster_observed
            && count == Some(snapshot.recipients.values().map(HashMap::len).sum());
        let binding = self.context.lifecycle.binding();
        let prior = self
            .panel_capture
            .as_ref()
            .filter(|old| old.binding.player_matches(&binding));
        // Keep target identity through uncertain coverage. Only a complete
        // radio array establishes that a missing position was removed.
        let epoch = receipt.epoch;
        let mut channels = if snapshot.radios_observed {
            snapshot
                .radios
                .iter()
                .enumerate()
                .filter(|(_, r)| r.intercom != Some(true))
                .map(|(index, radio)| ChannelRoster {
                    id: index + 1,
                    pairs: if complete {
                        channel_roster(snapshot, radio.frequency_mhz)
                    } else {
                        None
                    },
                    ..Default::default()
                })
                .collect::<Vec<_>>()
        } else {
            prior
                .into_iter()
                .flat_map(|old| &old.radios.channels)
                .map(|old| ChannelRoster {
                    id: old.id,
                    ..Default::default()
                })
                .collect()
        };
        for channel in &mut channels {
            let prev = prior.and_then(|old| {
                old.radios
                    .channels
                    .binary_search_by_key(&channel.id, |c| c.id)
                    .ok()
                    .map(|i| &old.radios.channels[i])
            });
            channel.incarnation = prev.map_or(epoch, |c| c.incarnation);
            channel.continuity = prev
                .filter(|c| c.pairs.is_some() == channel.pairs.is_some())
                .map_or(epoch, |c| c.continuity);
        }
        self.panel_capture = Some(PanelCapture {
            binding,
            marker,
            receipt,
            radios: RadioSamples {
                at_ms: self.sample_ms(at),
                generation: marker
                    ^ self
                        .source_continuity
                        .get(source)
                        .copied()
                        .unwrap_or_default(),
                channels,
            },
        });
    }

    pub fn dcs_samples(&self) -> DcsSamples {
        if !self.producer_context_enabled || !self.context.player_available() {
            return Default::default();
        }
        let bios =
            |names: &[&str], derive: fn(&HashMap<String, super::ControlValue>) -> Option<bool>| {
                if self.sources[SOURCE_DCS_BIOS].stale {
                    return Observed::default();
                }
                let mut values = HashMap::new();
                let mut sample = Observed {
                    continuity: self
                        .source_continuity
                        .get(SOURCE_DCS_BIOS)
                        .copied()
                        .unwrap_or_default(),
                    ..Default::default()
                };
                for name in names {
                    if let Some((value, at, _)) = self.f14_bios_control(name) {
                        sample.observed_at_ms =
                            sample.observed_at_ms.max(self.sample_ms(at.instant));
                        sample.continuity = sample.continuity.max(self.bios_continuity(name));
                        // The packet path retains raw 0/1 integers. The Core
                        // derivations consume qualified boolean controls.
                        if let Some(bit) = super::condition_samples::warning_value(&value) {
                            values.insert((*name).to_owned(), super::ControlValue::Bool(bit));
                        }
                    }
                }
                sample.value = derive(&values);
                sample
            };
        let radios =
            self.panel_capture
                .as_ref()
                .filter(|panel| {
                    let source = SOURCE_VAICOM_STATE;
                    panel
                        .binding
                        .player_matches(&self.context.lifecycle.binding())
                        && panel.marker == self.observations.validity_marker(source)
                        && !panel.receipt.realtime_stale()
                        && self.sources.get(source).is_some_and(|s| {
                            s.connected && !s.stale && s.epoch == panel.receipt.epoch
                        })
                })
                .map(|p| p.radios.clone());
        DcsSamples {
            aircraft: self.lua_samples().and_then(|_| self.relay_aircraft.clone()),
            power: bios(&["PLT_GUN_RATE_HIGH", "PLT_GUN_RATE_LOW"], |values| {
                match derive_power_state(values) {
                    PowerState::Running => Some(true),
                    PowerState::Unpowered => Some(false),
                    PowerState::Unknown => None,
                }
            }),
            wow: bios(
                &["EXT_WOW_NOSE", "EXT_WOW_LEFT", "EXT_WOW_RIGHT"],
                wow_from_bios,
            ),
            radios,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_model::{observations::ObservationTime, SOURCE_DCS_LUA};
    use kiki_core::context_v2::LuaSnapshot;

    #[test]
    fn partial_roster_and_changed_player_cannot_reuse_candidates() {
        let mut m = WorldModel::default();
        m.context.active("run", Some("opaque"));
        m.producer_context_enabled = true;
        let snapshot = VaicomSnapshot {
            radios_observed: true,
            radios: vec![super::super::CommsRadio {
                name: "one".into(),
                frequency_mhz: 251.,
                modulation: None,
                volume: None,
                guard: None,
                intercom: None,
                device_id: None,
            }],
            roster_observed: true,
            ..Default::default()
        };
        for (count, expected) in [
            (Some(0), Some(vec![])),
            (None, None),
            (Some(2), None),
            (Some(0), Some(vec![])),
        ] {
            m.update_from_panel(&snapshot, count, Instant::now());
            let radios = m.dcs_samples().radios.unwrap();
            assert_eq!(radios.channels.len(), 1);
            assert_eq!(radios.channels[0].id, 1);
            assert_eq!(radios.channels[0].pairs, expected);
        }
        m.context.player_changed(Some("other"));
        assert!(m.dcs_samples().radios.is_none());
    }

    #[test]
    fn seat_is_actual_export_evidence_for_one_player() {
        let mut m = WorldModel::default();
        m.context.active("mission", Some("opaque"));
        m.producer_context_enabled = true;
        m.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            m.context.lifecycle.mission_id.as_deref(),
            ObservationTime::now(),
        );
        let lua = LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        };
        for seat in [None, Some(0), None, Some(1)] {
            m.update_from_export(&lua, Default::default(), seat);
            assert_eq!(m.lua_samples().unwrap().seat.value, seat);
            assert_eq!(m.dcs_samples().aircraft.as_deref(), Some("F-14B"));
        }
        m.context.player_changed(Some("next"));
        assert!(m.lua_samples().is_none());
        assert!(m.dcs_samples().aircraft.is_none());
        m.update_from_associated_lua(&lua);
        assert_eq!(m.lua_samples().unwrap().seat.value, None);
    }
}
