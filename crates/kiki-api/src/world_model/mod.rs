mod bios_mapping;
mod recipients;
mod types;

pub use types::{RadioContext, ToolValidationContext};

use std::collections::HashMap;
use std::time::Instant;
use tokio::sync::watch;

use kiki_core::context_v2::ContextSnapshotV2;
use kiki_core::frequency::normalize_freq_to_mhz;
use kiki_core::transcript::TranscriptBuffer;
use kiki_dcs::dcs_bios::F14Telemetry;
use kiki_dcs::dcs_lua::TelemetryPayload;
use kiki_dcs::vaicom::chunks::Recipient;
use kiki_dcs::vaicom::presets::{load_presets_for_theatre, ChannelPreset};
use kiki_dcs::vaicom::protocol::RadioEvent;
use kiki_dcs::vaicom::VaicomState;

use recipients::recipients_by_category;

pub use kiki_core::world_model_types::{
    ActiveTx, SourceStatus, SourceStatusMap, SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS,
    SOURCE_VAICOM_STATE,
};

#[derive(Debug, Clone)]
pub struct WorldModel {
    pub snapshot_v2: ContextSnapshotV2,
    pub comms: Option<CommsState>,
    pub(super) active_tx_rx: watch::Receiver<ActiveTx>,
    pub active_tx: ActiveTx,
    pub sources: SourceStatusMap,
    pub revision: u64,
    pub last_updated: Instant,
    /// Aircraft definition loaded when VAICOM chunk2 `id` matches a known aircraft.
    pub aircraft_definition: Option<kiki_core::aircraft::AircraftDefinition>,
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
    /// DCS device ID for this radio entry, propagated from VAICOM RadioInfo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<u32>,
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
            aircraft_definition: None,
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
        let model = Self {
            active_tx_rx: rx,
            ..Self::default()
        };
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
                        device_id: radio.deviceid,
                    })
                    .collect()
            })
            .unwrap_or_default();

        // Load aircraft definition when chunk2 has an id that matches a known aircraft.
        let aircraft_definition = state
            .chunk2
            .as_ref()
            .and_then(|c| c.id.as_deref())
            .and_then(kiki_core::aircraft::AircraftDefinition::load)
            .or_else(|| self.aircraft_definition.clone());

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
        self.aircraft_definition = aircraft_definition;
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

    /// Get the frequency of the radio at the given `ActiveTx` index.
    ///
    /// Note: `ActiveTx::Radio(index)` carries a **resolved** array index into `comms.radios`,
    /// not a raw TX slot number. The runtime's `active_tx_for_slot` resolves the correct index
    /// via device-ID lookup (when an `AircraftDefinition` is loaded) or positional fallback.
    /// This method is therefore correct by convention — it does not need its own device-ID lookup.
    pub(super) fn active_radio_frequency_for(&self, active_tx: ActiveTx) -> Option<f64> {
        let index = match active_tx {
            ActiveTx::Radio(index) => index,
            ActiveTx::None => return None,
        };

        let comms = self.comms.as_ref()?;
        comms.radios.get(index).map(|radio| radio.frequency_mhz)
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

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context::FlightPhase;
    use kiki_dcs::vaicom::chunks::{
        Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload, RadioInfo,
    };
    use kiki_dcs::vaicom::protocol::RadioEvent;
    use tokio::sync::mpsc;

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
            sender: kiki_dcs::vaicom::protocol::MsgEntity { id: 111 },
            receiver: kiki_dcs::vaicom::protocol::MsgEntity { id: 222 },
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

    fn f14_vaicom_state_with_device_ids() -> VaicomState {
        VaicomState {
            chunk2: Some(Chunk2Payload {
                id: Some("F-14B".to_string()),
                radios: Some(vec![
                    RadioInfo {
                        name: "ICS".to_string(),
                        freq: 0.0,
                        modulation: None,
                        volume: None,
                        guard: None,
                        on: None,
                        intercom: Some(true),
                        deviceid: Some(2),
                        isavailable: None,
                        am: None,
                        fm: None,
                    },
                    RadioInfo {
                        name: "AN/ARC-159".to_string(),
                        freq: 251_000_000.0,
                        modulation: Some("AM".to_string()),
                        volume: Some(1.0),
                        guard: Some(false),
                        on: None,
                        intercom: None,
                        deviceid: Some(3),
                        isavailable: None,
                        am: None,
                        fm: None,
                    },
                    RadioInfo {
                        name: "VHF/UHF ARC-182".to_string(),
                        freq: 132_550_000.0,
                        modulation: Some("AM".to_string()),
                        volume: Some(1.0),
                        guard: Some(false),
                        on: None,
                        intercom: None,
                        deviceid: Some(4),
                        isavailable: None,
                        am: None,
                        fm: None,
                    },
                ]),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn device_id_propagated_from_radio_info_to_comms_radio() {
        let mut model = WorldModel::default();
        model.update_from_vaicom_state(&f14_vaicom_state_with_device_ids());

        let comms = model.comms.as_ref().unwrap();
        assert_eq!(comms.radios[0].device_id, Some(2));
        assert_eq!(comms.radios[1].device_id, Some(3));
        assert_eq!(comms.radios[2].device_id, Some(4));
    }

    #[test]
    fn aircraft_definition_loaded_when_f14b_variant_in_chunk2() {
        let mut model = WorldModel::default();
        model.update_from_vaicom_state(&f14_vaicom_state_with_device_ids());

        assert!(model.aircraft_definition.is_some());
        assert_eq!(model.aircraft_definition.as_ref().unwrap().id, "F-14");
    }

    #[test]
    fn aircraft_definition_not_loaded_for_unknown_aircraft() {
        let mut model = WorldModel::default();
        let state = VaicomState {
            chunk2: Some(Chunk2Payload {
                id: Some("FA-18C".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        model.update_from_vaicom_state(&state);

        assert!(model.aircraft_definition.is_none());
    }

    #[test]
    fn aircraft_definition_retained_when_chunk2_id_absent() {
        let mut model = WorldModel::default();
        // First update loads the definition
        model.update_from_vaicom_state(&f14_vaicom_state_with_device_ids());
        assert!(model.aircraft_definition.is_some());

        // Second update without id — definition should be retained
        model.update_from_vaicom_state(&sample_vaicom_state());
        assert!(model.aircraft_definition.is_some());
    }
}
