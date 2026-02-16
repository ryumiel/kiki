use std::collections::HashMap;
use std::time::Instant;

use crate::context::ContextSnapshot;
use crate::core::frequency::normalize_freq_to_mhz;
use crate::core::transcript::TranscriptBuffer;
use crate::vaicom::chunks::Recipient;
use crate::vaicom::presets::{load_presets_for_theatre, ChannelPreset};
use crate::vaicom::protocol::RadioEvent;
use crate::vaicom::VaicomState;

pub const SOURCE_DCS_BIOS: &str = "dcs_bios";
pub const SOURCE_VAICOM_STATE: &str = "vaicom_state";
pub const SOURCE_VAICOM_EVENTS: &str = "vaicom_events";

pub type SourceStatusMap = HashMap<String, SourceStatus>;

#[derive(Debug, Clone)]
pub struct WorldModel {
    pub snapshot: ContextSnapshot,
    pub comms: Option<CommsState>,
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
        let mut sources = SourceStatusMap::new();
        sources.insert(SOURCE_DCS_BIOS.to_string(), SourceStatus::default());
        sources.insert(SOURCE_VAICOM_STATE.to_string(), SourceStatus::default());
        sources.insert(SOURCE_VAICOM_EVENTS.to_string(), SourceStatus::default());

        Self {
            snapshot: ContextSnapshot::default(),
            comms: None,
            sources,
            revision: 0,
            last_updated: Instant::now(),
        }
    }
}

impl WorldModel {
    pub fn get_snapshot(&self) -> &ContextSnapshot {
        &self.snapshot
    }

    pub fn update_from_telemetry(&mut self, snapshot: ContextSnapshot) {
        self.snapshot = snapshot;
        self.touch_source(SOURCE_DCS_BIOS);
        self.bump_revision();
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
                    })
                    .collect()
            })
            .unwrap_or_default();

        let presets = state
            .theatre()
            .and_then(|theatre| load_presets_for_theatre(theatre));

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
    use crate::context::{AircraftConfig, FlightPhase, Kinematics};
    use crate::vaicom::chunks::{
        Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload, RadioInfo,
    };

    fn telemetry_snapshot() -> ContextSnapshot {
        ContextSnapshot {
            timestamp: Some("2026-01-01T00:00:00Z".to_string()),
            kinematics: Kinematics {
                indicated_airspeed_kt: Some(320.0),
                altitude_ft: Some(15_000.0),
                vertical_speed_fpm: Some(0.0),
                aoa_units: Some(7.0),
            },
            config: AircraftConfig {
                weight_on_wheels: Some(false),
                gear_down: Some(false),
                flaps_position: Some("UP".to_string()),
                hook_down: Some(false),
                dlc_armed: Some(false),
            },
            radio: None,
            phase: FlightPhase::Enroute,
            phase_confidence: 0.85,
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

    #[test]
    fn world_model_defaults_are_sensible() {
        let model = WorldModel::default();
        assert!(model.comms.is_none());
        assert_eq!(model.revision, 0);
        assert_eq!(model.snapshot.phase, FlightPhase::Startup);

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
        let snapshot = telemetry_snapshot();

        model.update_from_telemetry(snapshot.clone());

        assert_eq!(model.snapshot.phase, FlightPhase::Enroute);
        assert_eq!(model.snapshot.kinematics.altitude_ft, Some(15_000.0));
        assert_eq!(model.snapshot.config.gear_down, Some(false));
        assert_eq!(model.snapshot.phase_confidence, 0.85);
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
    fn snapshot_accessor_is_backward_compatible() {
        let mut model = WorldModel::default();
        let snapshot = telemetry_snapshot();
        model.update_from_telemetry(snapshot.clone());

        model.update_from_vaicom_state(&sample_vaicom_state());

        let wrapped = model.get_snapshot();
        assert_eq!(wrapped.timestamp.as_deref(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(wrapped.phase, FlightPhase::Enroute);
        assert_eq!(wrapped.kinematics.indicated_airspeed_kt, Some(320.0));
    }

    #[test]
    fn per_source_freshness_updates_on_telemetry_state_and_events() {
        let mut model = WorldModel::default();

        model.update_from_telemetry(telemetry_snapshot());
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

        model.update_from_telemetry(telemetry_snapshot());
        assert_eq!(model.revision, 1);

        model.update_from_vaicom_state(&sample_vaicom_state());
        assert_eq!(model.revision, 2);

        model.update_from_vaicom_event(&sample_event());
        assert_eq!(model.revision, 3);
    }
}
