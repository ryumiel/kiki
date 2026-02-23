use std::collections::HashMap;
use std::time::Instant;
use tokio::sync::watch;

use crate::core::speech::RecipientClass;
use crate::core::context_v2::{
    update_phase_v2, ContextSnapshotV2, GearState as SnapshotGearState, PowerState,
};
use crate::core::frequency::normalize_freq_to_mhz;
use crate::core::transcript::TranscriptBuffer;
use crate::dcs_bios::F14Telemetry;
use crate::dcs_lua::TelemetryPayload;
use crate::vaicom::chunks::Recipient;
use crate::vaicom::presets::{load_presets_for_theatre, ChannelPreset};
use crate::vaicom::protocol::RadioEvent;
use crate::vaicom::VaicomState;

pub const SOURCE_DCS_BIOS: &str = "dcs_bios";
pub const SOURCE_DCS_LUA: &str = "dcs_lua";
pub const SOURCE_VAICOM_STATE: &str = "vaicom_state";
pub const SOURCE_VAICOM_EVENTS: &str = "vaicom_events";

pub type SourceStatusMap = HashMap<String, SourceStatus>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTx {
    #[default]
    None,
    Radio(usize),
}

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
/// UI-agnostic — no dependency on PttTxSlot or PttChannelContext.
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

#[derive(Debug, Clone)]
pub struct WorldModel {
    pub snapshot_v2: ContextSnapshotV2,
    pub comms: Option<CommsState>,
    active_tx_rx: watch::Receiver<ActiveTx>,
    pub active_tx: ActiveTx,
    pub sources: SourceStatusMap,
    pub revision: u64,
    pub last_updated: Instant,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct CommsState {
    pub mission: MissionContext,
    pub player: PlayerInfo,
    pub radios: Vec<CommsRadio>,
    pub recipients: HashMap<String, HashMap<u64, Recipient>>,
    pub presets: Option<Vec<ChannelPreset>>,
    #[serde(skip_serializing)]
    pub last_event: Option<RadioEvent>,
    pub transcripts: TranscriptBuffer,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct MissionContext {
    pub theatre: Option<String>,
    pub title: Option<String>,
    pub briefing: Option<String>,
    pub details: Option<String>,
    pub multiplayer: Option<bool>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct PlayerInfo {
    pub callsign: Option<String>,
    pub username: Option<String>,
    pub coalition: Option<String>,
    pub unit_id: Option<u64>,
    pub airborne: Option<bool>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct CommsRadio {
    pub name: String,
    #[serde(rename = "frequencyMhz")]
    pub frequency_mhz: f64,
    pub modulation: Option<String>,
    pub volume: Option<f64>,
    pub guard: Option<bool>,
    /// True when this entry is an intercom (ICS), not an actual radio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intercom: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub connected: bool,
    pub stale: bool,
    pub epoch: u64,
    pub last_seen_at: Option<Instant>,
}

impl Default for SourceStatus {
    fn default() -> Self {
        Self {
            connected: false,
            stale: true,
            epoch: 0,
            last_seen_at: None,
        }
    }
}

impl Default for WorldModel {
    fn default() -> Self {
        let (_tx, active_tx_rx) = watch::channel(ActiveTx::None);
        let mut sources = SourceStatusMap::new();
        sources.insert(SOURCE_DCS_BIOS.to_string(), SourceStatus::default());
        sources.insert(SOURCE_DCS_LUA.to_string(), SourceStatus::default());
        sources.insert(SOURCE_VAICOM_STATE.to_string(), SourceStatus::default());
        sources.insert(SOURCE_VAICOM_EVENTS.to_string(), SourceStatus::default());

        Self {
            snapshot_v2: ContextSnapshotV2::default(),
            comms: None,
            active_tx_rx,
            active_tx: ActiveTx::None,
            sources,
            revision: 0,
            last_updated: Instant::now(),
        }
    }
}

impl WorldModel {
    pub fn set_active_tx_receiver(&mut self, active_tx_rx: watch::Receiver<ActiveTx>) {
        self.active_tx_rx = active_tx_rx;
        self.active_tx = *self.active_tx_rx.borrow();
    }

    pub fn get_snapshot_v2(&self) -> &ContextSnapshotV2 {
        &self.snapshot_v2
    }

    #[cfg(test)]
    pub fn new_with_active_tx_sender() -> (Self, watch::Sender<ActiveTx>) {
        let (tx, rx) = watch::channel(ActiveTx::None);
        let mut model = Self::default();
        model.active_tx_rx = rx;
        (model, tx)
    }

    pub fn update_from_telemetry(&mut self, telemetry: &F14Telemetry) {
        self.update_bios_sections(telemetry);
        self.touch_source(SOURCE_DCS_BIOS);
        self.bump_revision();
    }

    /// Merge DCS Lua telemetry into the current snapshot.
    pub fn update_from_lua_telemetry(&mut self, payload: &TelemetryPayload) {
        self.update_lua_sections(payload);
        self.touch_source(SOURCE_DCS_LUA);
        self.bump_revision();
    }

    fn update_bios_sections(&mut self, telemetry: &F14Telemetry) {
        if let Some(v) = telemetry.hyd_press_comb {
            self.snapshot_v2.systems.hyd_press_comb = Some(v);
        }
        if let Some(v) = telemetry.hyd_press_fly {
            self.snapshot_v2.systems.hyd_press_fly = Some(v);
        }
        if let Some(v) = telemetry.gen_l_sw {
            self.snapshot_v2.systems.gen_l_sw = Some(v);
        }
        if let Some(v) = telemetry.gen_r_sw {
            self.snapshot_v2.systems.gen_r_sw = Some(v);
        }
        if let Some(v) = telemetry.emerg_gen_sw {
            self.snapshot_v2.systems.emerg_gen_sw = Some(v);
        }
        if let Some(v) = telemetry.afcs_pitch {
            self.snapshot_v2.systems.afcs_pitch = Some(v);
        }
        if let Some(v) = telemetry.afcs_roll {
            self.snapshot_v2.systems.afcs_roll = Some(v);
        }
        if let Some(v) = telemetry.master_caution {
            self.snapshot_v2.systems.master_caution = Some(v);
        }
        if let Some(v) = telemetry.master_arm {
            self.snapshot_v2.systems.master_arm = Some(v);
        }
        if let Some(v) = telemetry.gun_rate_high {
            self.snapshot_v2.systems.gun_rate_high = Some(v);
        }
        if let Some(v) = telemetry.gun_rate_low {
            self.snapshot_v2.systems.gun_rate_low = Some(v);
        }

        self.snapshot_v2.power_state =
            determine_power_state(telemetry.gun_rate_high, telemetry.gun_rate_low);

        if let Some(v) = telemetry.speedbrake_ind {
            self.snapshot_v2.controls.speedbrake_normalized = Some(v);
        }
        if let Some(v) = telemetry.spoiler_ind_il {
            self.snapshot_v2.controls.spoiler_il = Some(v);
        }
        if let Some(v) = telemetry.spoiler_ind_ir {
            self.snapshot_v2.controls.spoiler_ir = Some(v);
        }

        self.snapshot_v2.controls.gear = Some(SnapshotGearState {
            lever_down: telemetry.gear.lever_down,
            nose_down: telemetry.gear.nose_down,
            left_down: telemetry.gear.left_down,
            right_down: telemetry.gear.right_down,
        });

        if let Some(v) = telemetry.weight_on_wheels {
            self.snapshot_v2.controls.weight_on_wheels = Some(v);
        }

        if let Some(v) = telemetry.warn_bingo {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_bingo".to_string(), v);
        }
        if let Some(v) = telemetry.warn_lgen {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_lgen".to_string(), v);
        }
        if let Some(v) = telemetry.warn_rgen {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_rgen".to_string(), v);
        }
        if let Some(v) = telemetry.warn_fuel_low_l {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_fuel_low_l".to_string(), v);
        }
        if let Some(v) = telemetry.warn_fuel_low_r {
            self.snapshot_v2
                .warnings
                .warnings
                .insert("warn_fuel_low_r".to_string(), v);
        }

        if let Some(v) = telemetry.engine_rpm_l {
            self.snapshot_v2.engine.left.rpm_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_rpm_r {
            self.snapshot_v2.engine.right.rpm_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_tit_l {
            self.snapshot_v2.engine.left.tit_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_tit_r {
            self.snapshot_v2.engine.right.tit_indicated = Some(v);
        }
        if let Some(v) = telemetry.engine_nozzle_l {
            self.snapshot_v2.engine.left.nozzle_pos = Some(v);
        }
        if let Some(v) = telemetry.engine_nozzle_r {
            self.snapshot_v2.engine.right.nozzle_pos = Some(v);
        }
        if let Some(v) = telemetry.afterburner_zone_l {
            self.snapshot_v2.engine.left.afterburner_zone = Some(v);
        }
        if let Some(v) = telemetry.afterburner_zone_r {
            self.snapshot_v2.engine.right.afterburner_zone = Some(v);
        }

        if let Some(v) = telemetry.airspeed_normalized {
            self.snapshot_v2.kinematics.ias_kts = Some(v * 850.0);
        }
        if let Some(v) = telemetry.altitude_ft {
            self.snapshot_v2.kinematics.altitude_ft = Some(v);
        }
        if let Some(v) = telemetry.aoa_units {
            self.snapshot_v2.kinematics.aoa_deg = Some(v * 30.0);
        }
        if let Some(v) = telemetry.radar_alt_normalized {
            self.snapshot_v2.kinematics.radar_alt_ft = Some(v * 5000.0);
        }

        let now = std::time::Instant::now();
        self.snapshot_v2.systems_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.systems_meta.updated_at = Some(now);
        self.snapshot_v2.controls_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.controls_meta.updated_at = Some(now);
        self.snapshot_v2.warnings_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.warnings_meta.updated_at = Some(now);
        self.snapshot_v2.engine_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.engine_meta.updated_at = Some(now);
        self.snapshot_v2.kinematics_meta.source = Some(SOURCE_DCS_BIOS.to_string());
        self.snapshot_v2.kinematics_meta.updated_at = Some(now);

        let (phase, confidence) = update_phase_v2(&self.snapshot_v2);
        self.snapshot_v2.phase = phase;
        self.snapshot_v2.phase_confidence = confidence;
    }

    fn update_lua_sections(&mut self, payload: &TelemetryPayload) {
        if let Some(v) = payload.engine_rpm_pct_l {
            self.snapshot_v2.engine.left.rpm_pct = Some(v as f32);
        }
        if let Some(v) = payload.engine_rpm_pct_r {
            self.snapshot_v2.engine.right.rpm_pct = Some(v as f32);
        }
        if let Some(v) = payload.engine_tit_c_l {
            self.snapshot_v2.engine.left.tit_c = Some(v as f32);
        }
        if let Some(v) = payload.engine_tit_c_r {
            self.snapshot_v2.engine.right.tit_c = Some(v as f32);
        }
        if let Some(v) = payload.engine_ff_kgs_l {
            self.snapshot_v2.engine.left.ff_kgs = Some(v as f32);
        }
        if let Some(v) = payload.engine_ff_kgs_r {
            self.snapshot_v2.engine.right.ff_kgs = Some(v as f32);
        }
        if let Some(v) = payload.afterburner_l {
            self.snapshot_v2.engine.left.afterburner_l = Some(v);
        }
        if let Some(v) = payload.afterburner_r {
            self.snapshot_v2.engine.right.afterburner_r = Some(v);
        }

        if let Some(v) = payload.fuel_internal_kg {
            self.snapshot_v2.fuel.internal_kg = Some(v as f32);
        }
        if let Some(v) = payload.fuel_external_kg {
            self.snapshot_v2.fuel.external_kg = Some(v as f32);
        }

        if let Some(v) = payload.indicated_airspeed_kt {
            self.snapshot_v2.kinematics.ias_kts = Some(v as f32);
        }
        if let Some(v) = payload.vertical_speed_fpm {
            self.snapshot_v2.kinematics.vs_fpm = Some(v as f32);
        }
        if let Some(v) = payload.mach_number {
            self.snapshot_v2.kinematics.mach_number = Some(v as f32);
        }
        if let Some(v) = payload.radar_alt_ft {
            self.snapshot_v2.kinematics.radar_alt_ft = Some(v as f32);
        }
        if let Some(v) = payload.altitude_ft_fallback {
            if self.snapshot_v2.kinematics.altitude_ft.is_none() {
                self.snapshot_v2.kinematics.altitude_ft = Some(v as f32);
            }
        }
        if let Some(v) = payload.g_force {
            self.snapshot_v2.kinematics.g_force = Some(v as f32);
        }
        if let Some(v) = payload.heading_rad {
            self.snapshot_v2.kinematics.heading_rad = Some(v as f32);
        }
        if let Some(v) = payload.pitch_rad {
            self.snapshot_v2.kinematics.pitch_rad = Some(v as f32);
        }
        if let Some(v) = payload.bank_rad {
            self.snapshot_v2.kinematics.bank_rad = Some(v as f32);
        }
        if let Some(v) = payload.true_airspeed_ms {
            self.snapshot_v2.kinematics.tas_ms = Some(v as f32);
        }
        if let Some(v) = payload.slip_ball {
            self.snapshot_v2.kinematics.slip_ball = Some(v as f32);
        }

        if let Some(v) = &payload.aircraft_type {
            self.snapshot_v2.identity.aircraft_type = Some(v.clone());
        }
        if let Some(v) = &payload.pilot_name {
            self.snapshot_v2.identity.pilot_name = Some(v.clone());
        }
        if let Some(v) = payload.mission_start_s {
            self.snapshot_v2.identity.mission_start_s = Some(v);
        }

        if let Some(stations) = &payload.weapon_stations {
            self.snapshot_v2.armament.weapon_stations = stations
                .iter()
                .map(|s| crate::core::context_v2::WeaponStation {
                    index: s.index,
                    count: s.count,
                    weapon_name: s.name.clone(),
                })
                .collect();
        }
        if let Some(shells) = payload.cannon_shells {
            self.snapshot_v2.armament.cannon_shells = Some(shells as u16);
        }

        let now = std::time::Instant::now();
        self.snapshot_v2.engine_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.engine_meta.updated_at = Some(now);
        self.snapshot_v2.fuel_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.fuel_meta.updated_at = Some(now);
        self.snapshot_v2.kinematics_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.kinematics_meta.updated_at = Some(now);
        self.snapshot_v2.identity_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.identity_meta.updated_at = Some(now);
        self.snapshot_v2.armament_meta.source = Some(SOURCE_DCS_LUA.to_string());
        self.snapshot_v2.armament_meta.updated_at = Some(now);

        let (phase, confidence) = update_phase_v2(&self.snapshot_v2);
        self.snapshot_v2.phase = phase;
        self.snapshot_v2.phase_confidence = confidence;
    }

    pub fn update_from_vaicom_state(&mut self, state: &VaicomState) {
        let radios = state
            .chunk2
            .as_ref()
            .and_then(|chunk| chunk.radios.as_ref())
            .map(|radios| {
                radios
                    .iter()
                    .map(|radio| CommsRadio {
                        name: radio.name.clone(),
                        frequency_mhz: normalize_freq_to_mhz(radio.freq),
                        modulation: radio.modulation.clone(),
                        volume: radio.volume,
                        guard: radio.guard,
                        intercom: radio.intercom,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let presets = state.theatre().and_then(load_presets_for_theatre);

        let comms = CommsState {
            mission: MissionContext {
                theatre: state.chunk1.as_ref().and_then(|c| c.theatre.clone()),
                title: state.chunk3.as_ref().and_then(|c| c.missiontitle.clone()),
                briefing: state
                    .chunk3
                    .as_ref()
                    .and_then(|c| c.missionbriefing.clone()),
                details: state.chunk3.as_ref().and_then(|c| c.missiondetails.clone()),
                multiplayer: state.chunk1.as_ref().and_then(|c| c.multiplayer),
            },
            player: PlayerInfo {
                callsign: state.chunk2.as_ref().and_then(|c| c.playercallsign.clone()),
                username: state.chunk2.as_ref().and_then(|c| c.playerusername.clone()),
                coalition: state
                    .chunk2
                    .as_ref()
                    .and_then(|c| c.playercoalition.clone()),
                unit_id: state.chunk2.as_ref().and_then(|c| c.playerunitid),
                airborne: state.chunk2.as_ref().and_then(|c| c.airborne),
            },
            radios,
            recipients: recipients_by_category(state),
            presets,
            last_event: self.comms.as_ref().and_then(|c| c.last_event.clone()),
            transcripts: self
                .comms
                .as_ref()
                .map(|c| c.transcripts.clone())
                .unwrap_or_default(),
        };

        self.comms = Some(comms);
        self.touch_source(SOURCE_VAICOM_STATE);
        self.bump_revision();
    }

    pub fn update_from_vaicom_event(&mut self, event: &RadioEvent) {
        if let Some(comms) = &mut self.comms {
            comms.last_event = Some(event.clone());
        }
        self.touch_source(SOURCE_VAICOM_EVENTS);
        self.bump_revision();
    }

    pub fn set_active_tx(&mut self, tx: ActiveTx) {
        let (tx_sender, tx_receiver) = watch::channel(tx);
        drop(tx_sender);
        self.active_tx_rx = tx_receiver;
        self.active_tx = tx;
        self.bump_revision();
    }

    pub fn active_radio_frequency(&self) -> Option<f64> {
        self.active_radio_frequency_for(*self.active_tx_rx.borrow())
    }

    fn active_radio_frequency_for(&self, active_tx: ActiveTx) -> Option<f64> {
        let index = match active_tx {
            ActiveTx::Radio(index) => index,
            ActiveTx::None => return None,
        };

        let comms = self.comms.as_ref()?;
        comms.radios.get(index).map(|radio| radio.frequency_mhz)
    }

    pub fn resolve_recipients_on_active_freq(&self) -> Vec<(String, String)> {
        self.resolve_recipients_on_active_freq_for(*self.active_tx_rx.borrow())
    }

    fn resolve_recipients_on_active_freq_for(&self, active_tx: ActiveTx) -> Vec<(String, String)> {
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

        let recipients = self.resolve_recipients_on_active_freq_for(ActiveTx::Radio(radio_index));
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

    fn touch_source(&mut self, source: &str) {
        let now = Instant::now();
        let entry = self.sources.entry(source.to_string()).or_default();
        entry.connected = true;
        entry.stale = false;
        entry.epoch = entry.epoch.saturating_add(1);
        entry.last_seen_at = Some(now);
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.last_updated = Instant::now();
    }
}

fn freq_to_khz(mhz: f64) -> u32 {
    (mhz * 1000.0).round() as u32
}

fn recipient_matches_frequency(recipient: &Recipient, active_freq_khz: u32) -> bool {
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
    if lowered.contains("john c. stennis") || lowered.contains("john c stennis") || lowered.contains("cvn-74") {
        return Some("Stennis");
    }
    if lowered.contains("harry s. truman") || lowered.contains("harry s truman") || lowered.contains("cvn-75") {
        return Some("Truman");
    }

    None
}

fn determine_power_state(gun_rate_high: Option<bool>, gun_rate_low: Option<bool>) -> PowerState {
    match (gun_rate_high, gun_rate_low) {
        (None, None) => PowerState::Unknown,
        (Some(high), Some(low)) => {
            if high || low {
                PowerState::Running
            } else {
                PowerState::Unpowered
            }
        }
        (Some(v), None) | (None, Some(v)) => {
            if v {
                PowerState::Running
            } else {
                PowerState::Unknown
            }
        }
    }
}

fn recipients_by_category(state: &VaicomState) -> HashMap<String, HashMap<u64, Recipient>> {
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
    use crate::context::FlightPhase;
    use crate::dcs_lua::protocol::WeaponStationPayload;
    use crate::vaicom::chunks::{
        Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload, RadioInfo,
    };
    use tokio::sync::{mpsc, RwLock};

    fn bios_telemetry_for_snapshot() -> F14Telemetry {
        F14Telemetry {
            airspeed_normalized: Some(320.0 / 850.0),
            altitude_ft: Some(15_000.0),
            ..Default::default()
        }
    }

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
            chunk3: Some(Chunk3Payload {
                missiontitle: Some("Operation Test".to_string()),
                missionbriefing: Some("Briefing".to_string()),
                missiondetails: Some("Details".to_string()),
            }),
            chunk4: Some(Chunk4Payload {
                availablerecipients: Some(recipients),
            }),
            ..Default::default()
        }
    }

    fn sample_event() -> RadioEvent {
        RadioEvent {
            domsg: true,
            eventid: 4162,
            text: "Check in".to_string(),
            sender: crate::vaicom::protocol::MsgEntity { id: 111 },
            receiver: crate::vaicom::protocol::MsgEntity { id: 222 },
            eventkey: None,
            parameters: None,
            speech: None,
            fsm: None,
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
    fn world_model_defaults_are_sensible() {
        let model = WorldModel::default();
        assert!(model.comms.is_none());
        assert_eq!(model.active_tx, ActiveTx::None);
        assert_eq!(model.revision, 0);
        assert_eq!(model.snapshot_v2.phase, FlightPhase::Startup);

        let dcs = model.sources.get(SOURCE_DCS_BIOS).unwrap();
        let vaicom_state = model.sources.get(SOURCE_VAICOM_STATE).unwrap();
        let vaicom_events = model.sources.get(SOURCE_VAICOM_EVENTS).unwrap();

        assert!(!dcs.connected && dcs.stale && dcs.epoch == 0 && dcs.last_seen_at.is_none());
        assert!(
            !vaicom_state.connected
                && vaicom_state.stale
                && vaicom_state.epoch == 0
                && vaicom_state.last_seen_at.is_none()
        );
        assert!(
            !vaicom_events.connected
                && vaicom_events.stale
                && vaicom_events.epoch == 0
                && vaicom_events.last_seen_at.is_none()
        );
    }

    #[test]
    fn update_from_telemetry_populates_snapshot_fields() {
        let mut model = WorldModel::default();
        let telemetry = bios_telemetry_for_snapshot();
        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.kinematics.ias_kts, Some(320.0));
        assert_eq!(model.snapshot_v2.kinematics.altitude_ft, Some(15_000.0));
    }

    #[test]
    fn update_from_vaicom_populates_comms_fields() {
        let mut model = WorldModel::default();
        let state = sample_vaicom_state();

        model.update_from_vaicom_state(&state);

        let comms = model.comms.as_ref().unwrap();
        assert_eq!(comms.mission.theatre.as_deref(), Some("Caucasus"));
        assert_eq!(comms.mission.title.as_deref(), Some("Operation Test"));
        assert_eq!(comms.player.callsign.as_deref(), Some("Viper 1-1"));
        assert_eq!(comms.player.unit_id, Some(42));
        assert_eq!(comms.radios.len(), 1);
        assert_eq!(comms.radios[0].frequency_mhz, 242.0);
        assert!(comms.recipients.contains_key("AWACS"));
    }

    #[test]
    fn snapshot_v2_accessor_reflects_runtime_updates() {
        let mut model = WorldModel::default();
        model.update_from_telemetry(&bios_telemetry_for_snapshot());

        let snapshot_v2 = model.get_snapshot_v2();
        assert_eq!(snapshot_v2.kinematics.ias_kts, Some(320.0));
        assert_eq!(snapshot_v2.kinematics.altitude_ft, Some(15_000.0));
    }

    #[test]
    fn per_source_freshness_updates_on_telemetry_state_and_events() {
        let mut model = WorldModel::default();

        model.update_from_telemetry(&F14Telemetry::default());
        model.update_from_vaicom_state(&sample_vaicom_state());
        model.update_from_vaicom_event(&sample_event());

        let dcs = model.sources.get(SOURCE_DCS_BIOS).unwrap();
        let vaicom_state = model.sources.get(SOURCE_VAICOM_STATE).unwrap();
        let vaicom_events = model.sources.get(SOURCE_VAICOM_EVENTS).unwrap();

        assert!(dcs.connected && !dcs.stale && dcs.epoch == 1 && dcs.last_seen_at.is_some());
        assert!(
            vaicom_state.connected
                && !vaicom_state.stale
                && vaicom_state.epoch == 1
                && vaicom_state.last_seen_at.is_some()
        );
        assert!(
            vaicom_events.connected
                && !vaicom_events.stale
                && vaicom_events.epoch == 1
                && vaicom_events.last_seen_at.is_some()
        );
    }

    #[test]
    fn comms_remains_none_when_vaicom_never_connected() {
        let model = WorldModel::default();
        assert!(model.comms.is_none());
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
    fn revision_increments_for_each_source_update() {
        let mut model = WorldModel::default();
        assert_eq!(model.revision, 0);

        model.update_from_telemetry(&F14Telemetry::default());
        assert_eq!(model.revision, 1);

        model.update_from_vaicom_state(&sample_vaicom_state());
        assert_eq!(model.revision, 2);

        model.update_from_vaicom_event(&sample_event());
        assert_eq!(model.revision, 3);
    }

    #[test]
    fn set_active_tx_updates_state_and_bumps_revision() {
        let mut model = WorldModel::default();

        model.set_active_tx(ActiveTx::Radio(1));

        assert_eq!(model.active_tx, ActiveTx::Radio(1));
        assert_eq!(*model.active_tx_rx.borrow(), ActiveTx::Radio(1));
        assert_eq!(model.revision, 1);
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
    async fn test_stale_ptt_events_coalesced_last_wins() {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum SimPttEvent {
            Pressed(u8),
            Released(u8),
        }

        let (tx, mut rx) = mpsc::channel(8);
        tx.send(SimPttEvent::Pressed(1)).await.unwrap();
        tx.send(SimPttEvent::Released(1)).await.unwrap();
        tx.send(SimPttEvent::Pressed(2)).await.unwrap();

        let mut coalesced = rx.recv().await.expect("expected initial queued event");
        let mut drained_count = 0u32;
        while let Ok(next) = rx.try_recv() {
            coalesced = next;
            drained_count = drained_count.saturating_add(1);
        }

        assert_eq!(drained_count, 2, "should drain stale queued PTT events");
        assert_eq!(
            coalesced,
            SimPttEvent::Pressed(2),
            "coalescing must preserve only the most recent event"
        );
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
    fn test_mach_orphan_resolved() {
        let (mut model, _tx) = WorldModel::new_with_active_tx_sender();
        let payload = TelemetryPayload {
            indicated_airspeed_kt: Some(320.0),
            vertical_speed_fpm: Some(500.0),
            mach_number: Some(0.85),
            model_time_s: Some(1234.5),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(
            model.snapshot_v2.kinematics.mach_number,
            Some(0.85f32),
            "mach_number should be propagated from TelemetryPayload to Kinematics"
        );
    }

    #[test]
    fn test_bios_update_preserves_lua_fields_in_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            mach_number: Some(0.85),
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            model_time_s: None,
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);
        model.update_from_telemetry(&F14Telemetry::default());

        assert_eq!(model.get_snapshot_v2().kinematics.mach_number, Some(0.85f32));
    }

    #[test]
    fn test_lua_update_preserves_bios_fields_in_v2() {
        use crate::dcs_bios::GearState as BiosGearState;
        let mut model = WorldModel::default();

        let bios_telemetry = F14Telemetry {
            airspeed_normalized: Some(320.0 / 850.0),
            altitude_ft: Some(15_000.0),
            gear: BiosGearState {
                lever_down: true,
                nose_down: true,
                left_down: true,
                right_down: true,
            },
            ..Default::default()
        };

        model.update_from_telemetry(&bios_telemetry);
        model.update_from_lua_telemetry(&TelemetryPayload {
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            mach_number: Some(0.78),
            model_time_s: None,
            ..Default::default()
        });

        let snapshot_v2 = model.get_snapshot_v2();
        assert_eq!(snapshot_v2.kinematics.ias_kts, Some(320.0));
        assert_eq!(snapshot_v2.kinematics.altitude_ft, Some(15_000.0));
        assert_eq!(snapshot_v2.controls.gear.map(|g| g.lever_down), Some(true));
    }

    #[test]
    fn test_section_meta_tracks_source() {
        let mut model = WorldModel::default();

        model.update_from_telemetry(&F14Telemetry::default());
        assert_eq!(
            model.get_snapshot_v2().systems_meta.source,
            Some("dcs_bios".to_string())
        );

        model.update_from_lua_telemetry(&TelemetryPayload {
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            mach_number: Some(0.79),
            model_time_s: None,
            ..Default::default()
        });
        assert_eq!(
            model.get_snapshot_v2().kinematics_meta.source,
            Some("dcs_lua".to_string())
        );
    }

    #[test]
    fn test_lua_engine_actuals_populate_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            engine_rpm_pct_l: Some(85.0),
            engine_tit_c_l: Some(650.0),
            engine_ff_kgs_l: Some(1.5),
            fuel_internal_kg: Some(3000.0),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.engine.left.rpm_pct, Some(85.0f32));
        assert_eq!(model.snapshot_v2.fuel.internal_kg, Some(3000.0f32));
    }

    #[test]
    fn test_lua_identity_populates_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            aircraft_type: Some("F-14B".to_string()),
            pilot_name: Some("Maverick".to_string()),
            mission_start_s: Some(0.0),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(
            model.snapshot_v2.identity.aircraft_type,
            Some("F-14B".to_string())
        );
        assert_eq!(
            model.snapshot_v2.identity.pilot_name,
            Some("Maverick".to_string())
        );
    }

    #[test]
    fn test_lua_provenance_is_dcs_lua() {
        let mut model = WorldModel::default();
        model.update_from_lua_telemetry(&TelemetryPayload::default());

        assert_eq!(
            model.snapshot_v2.engine_meta.source,
            Some("dcs_lua".to_string())
        );
        assert_eq!(
            model.snapshot_v2.identity_meta.source,
            Some("dcs_lua".to_string())
        );
    }

    #[test]
    fn test_bios_v2_systems_populated_at_runtime() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gen_l_sw: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.systems.gen_l_sw, Some(true));
    }

    #[test]
    fn test_bios_v2_power_state_works() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Running);
    }

    #[test]
    fn test_bios_v2_engine_indicated_populated() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            engine_rpm_l: Some(0.81),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert!(model.snapshot_v2.engine.left.rpm_indicated.is_some());
    }

    #[test]
    fn test_lua_mach_value_not_overwritten_by_bios_update() {
        let mut model = WorldModel::default();
        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.85),
            ..Default::default()
        });

        model.update_from_telemetry(&F14Telemetry::default());

        assert_eq!(model.get_snapshot_v2().kinematics.mach_number, Some(0.85f32));
    }

    #[test]
    fn test_cold_dark_both_leds_off() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Unpowered);
    }

    #[test]
    fn test_running_gun_rate_high_on() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(true),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Running);
    }

    #[test]
    fn test_running_gun_rate_low_on() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Running);
    }

    #[test]
    fn test_power_state_unknown_no_data() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: None,
            gun_rate_low: None,
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);
        model.update_bios_sections(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Unknown);
    }

    #[test]
    fn test_v2_phase_computed_after_bios_update() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.phase, FlightPhase::Startup);
        assert!(
            model.snapshot_v2.phase_confidence >= 0.8,
            "phase confidence should be computed after BIOS update"
        );
    }

    #[test]
    fn test_v2_cold_dark_phase_is_startup() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            gun_rate_high: Some(false),
            gun_rate_low: Some(false),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        assert_eq!(model.snapshot_v2.power_state, PowerState::Unpowered);
        assert_eq!(model.snapshot_v2.phase, FlightPhase::Startup);
        assert!(
            model.snapshot_v2.phase_confidence >= 0.8,
            "cold-dark startup phase should have high confidence"
        );
    }

    #[test]
    fn test_v2_approach_phase_detected() {
        let mut model = WorldModel::default();
        let bios_telemetry = F14Telemetry {
            gun_rate_high: Some(true),
            gun_rate_low: Some(false),
            airspeed_normalized: Some(180.0 / 850.0),
            altitude_ft: Some(12_000.0),
            ..Default::default()
        };

        model.update_from_telemetry(&bios_telemetry);
        model.snapshot_v2.phase = FlightPhase::Startup;
        model.snapshot_v2.phase_confidence = 0.0;

        model.update_from_lua_telemetry(&TelemetryPayload {
            mach_number: Some(0.65),
            ..Default::default()
        });

        assert_eq!(model.snapshot_v2.phase, FlightPhase::Enroute);
        assert!(
            model.snapshot_v2.phase_confidence > 0.0,
            "phase should be recomputed after Lua update"
        );
    }

    #[test]
    fn test_v2_snapshot_accumulates_bios_and_lua_data() {
        let mut model = WorldModel::default();

        model.update_from_telemetry(&bios_telemetry_for_snapshot());

        let lua_payload = TelemetryPayload {
            mach_number: Some(0.92),
            g_force: Some(1.2),
            heading_rad: Some(1.57),
            pitch_rad: Some(0.05),
            bank_rad: Some(-0.1),
            true_airspeed_ms: Some(280.0),
            slip_ball: Some(0.01),
            indicated_airspeed_kt: None,
            vertical_speed_fpm: None,
            model_time_s: None,
            ..Default::default()
        };
        model.update_from_lua_telemetry(&lua_payload);

        let v2 = model.get_snapshot_v2();
        assert_eq!(v2.kinematics.mach_number, Some(0.92f32));
        assert_eq!(v2.kinematics.g_force, Some(1.2f32));
        assert_eq!(v2.kinematics.heading_rad, Some(1.57f32));
        assert_eq!(v2.kinematics.pitch_rad, Some(0.05f32));
        assert_eq!(v2.kinematics.bank_rad, Some(-0.1f32));
        assert_eq!(v2.kinematics.tas_ms, Some(280.0f32));
        assert_eq!(v2.kinematics.slip_ball, Some(0.01f32));

        assert_eq!(
            v2.kinematics.ias_kts,
            Some(320.0),
            "v2 should carry forward BIOS IAS via update_bios_sections"
        );
        assert_eq!(
            v2.kinematics.altitude_ft,
            Some(15_000.0),
            "v2 should carry forward BIOS altitude via update_bios_sections"
        );
    }

    /// Task 14: Verify `get_snapshot_v2()` accessor returns a reference to the
    /// internal ContextSnapshotV2, allowing read access without cloning.
    #[test]
    fn test_v2_accessor_available() {
        let mut model = WorldModel::default();

        // Accessor works on default state
        let v2_ref = model.get_snapshot_v2();
        assert!(
            v2_ref.kinematics.ias_kts.is_none(),
            "default v2 should have no IAS"
        );

        // After BIOS update, accessor reflects changes
        model.update_from_telemetry(&bios_telemetry_for_snapshot());
        let v2_ref = model.get_snapshot_v2();
        assert_eq!(
            v2_ref.kinematics.ias_kts,
            Some(320.0),
            "v2 accessor should reflect BIOS-sourced IAS"
        );
        assert_eq!(
            v2_ref.kinematics.altitude_ft,
            Some(15_000.0),
            "v2 accessor should reflect BIOS-sourced altitude"
        );

        // The accessor returns a reference to the same data as direct field
        assert!(
            std::ptr::eq(model.get_snapshot_v2(), &model.snapshot_v2),
            "get_snapshot_v2() must return a reference to the internal snapshot_v2 field"
        );
    }

    #[test]
    fn test_warnings_use_canonical_keys() {
        let mut model = WorldModel::default();
        let telemetry = F14Telemetry {
            warn_bingo: Some(true),
            warn_lgen: Some(false),
            warn_rgen: Some(true),
            warn_fuel_low_l: Some(false),
            warn_fuel_low_r: Some(true),
            ..Default::default()
        };

        model.update_from_telemetry(&telemetry);

        let warnings = &model.snapshot_v2.warnings.warnings;
        
        assert!(warnings.get("bingo").is_none(), "bare bingo key should not exist");
        assert!(warnings.get("lgen").is_none(), "bare lgen key should not exist");
        assert!(warnings.get("rgen").is_none(), "bare rgen key should not exist");
        assert!(
            warnings.get("fuel_low_l").is_none(),
            "bare fuel_low_l key should not exist"
        );
        assert!(
            warnings.get("fuel_low_r").is_none(),
            "bare fuel_low_r key should not exist"
        );

        assert_eq!(warnings.get("warn_bingo"), Some(&true));
        assert_eq!(warnings.get("warn_lgen"), Some(&false));
        assert_eq!(warnings.get("warn_rgen"), Some(&true));
        assert_eq!(warnings.get("warn_fuel_low_l"), Some(&false));
        assert_eq!(warnings.get("warn_fuel_low_r"), Some(&true));
    }

    #[test]
    fn test_lua_afterburner_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            afterburner_l: Some(true),
            afterburner_r: Some(false),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.engine.left.afterburner_l, Some(true));
        assert_eq!(model.snapshot_v2.engine.right.afterburner_r, Some(false));
    }

    #[test]
    fn test_lua_radar_alt_ft_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            radar_alt_ft: Some(850.5),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.kinematics.radar_alt_ft, Some(850.5f32));
    }

    #[test]
    fn test_lua_altitude_ft_fallback_flows_to_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            altitude_ft_fallback: Some(15_234.7),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.kinematics.altitude_ft, Some(15_234.7f32));
    }

    #[test]
    fn test_lua_altitude_ft_fallback_does_not_overwrite_bios() {
        let mut model = WorldModel::default();
        model.update_from_telemetry(&F14Telemetry {
            altitude_ft: Some(12_500.0),
            ..Default::default()
        });

        model.update_from_lua_telemetry(&TelemetryPayload {
            altitude_ft_fallback: Some(15_234.7),
            ..Default::default()
        });

        assert_eq!(model.snapshot_v2.kinematics.altitude_ft, Some(12_500.0));
    }

    #[test]
    fn test_lua_armament_populates_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            weapon_stations: Some(vec![
                WeaponStationPayload {
                    index: 1,
                    count: 2,
                    name: Some("AIM-54C".to_string()),
                },
            ]),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.armament.weapon_stations.len(), 1);
        assert_eq!(model.snapshot_v2.armament.weapon_stations[0].index, 1);
        assert_eq!(model.snapshot_v2.armament.weapon_stations[0].count, 2);
        assert_eq!(
            model.snapshot_v2.armament.weapon_stations[0].weapon_name,
            Some("AIM-54C".to_string())
        );
    }

    #[test]
    fn test_lua_cannon_shells_in_v2() {
        let mut model = WorldModel::default();
        let payload = TelemetryPayload {
            cannon_shells: Some(480.0),
            ..Default::default()
        };

        model.update_from_lua_telemetry(&payload);

        assert_eq!(model.snapshot_v2.armament.cannon_shells, Some(480));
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
