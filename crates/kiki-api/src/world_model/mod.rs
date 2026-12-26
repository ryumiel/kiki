mod bios_mapping;
mod bios_observation;
mod committed_radio;
mod condition_samples;
mod dcs_samples;
pub use condition_samples::{ConditionSamples, DestinationSample, WarningSample};
pub use dcs_samples::{ChannelRoster, DcsSamples, RadioSamples};
mod f14_display;
pub use f14_display::{DisplayEvidence, DisplayQualification};
mod f14_ins_entry;
pub use f14_ins_entry::{NavigationEvidence, NavigationQualification};
mod f14_navigation;
mod f14_steering;
mod mission_reference;
mod mission_timers;
mod navigation;
pub use navigation::QueryNavigationEvidence;
mod note_observations;
pub mod observations;
mod recipients;
mod samples;
pub use samples::{LuaSamples, MissionClockInput, Observed};
mod types;

pub use committed_radio::{CommittedRadioContext, CommittedRadioReader, RadioAccess, RadioTxSlot};
pub use types::{RadioContext, ToolValidationContext};

use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub use kiki_core::comms::{
    ChannelPreset, CommsRadio, CommsRecipient, MissionContext, PlayerInfo, VaicomSnapshot,
};
use kiki_core::context_v2::{ContextSnapshotV2, ControlValue, LuaSnapshot};
use kiki_core::transcript::{TranscriptBuffer, TranscriptRecovery};

pub use kiki_core::world_model_types::{
    ActiveTx, SourceStatus, SourceStatusMap, SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS,
    SOURCE_VAICOM_STATE, VAICOM_STALE_AFTER_SECS,
};

fn fuel_lb(lua: &LuaSnapshot) -> Option<f64> {
    let (internal, external) = lua.fuel_internal_kg.zip(lua.fuel_external_kg)?;
    (internal.is_finite() && external.is_finite() && internal >= 0.0 && external >= 0.0)
        .then(|| (f64::from(internal) + f64::from(external)) * 2.204_622_621_85)
}

#[derive(Debug, Clone)]
pub struct WorldModel {
    pub context: kiki_core::mission_context::MissionContextReducer,
    pub observations: observations::ObservationLedger,
    pub radio_history: kiki_core::transcript::radio::RadioLedger,
    pub(crate) mission_queries: crate::mission_query::SharedMissionQueries,
    /// Once the observed bridge is present, compatibility packets cannot restore
    /// current projections after a player/mission fence.
    pub producer_context_enabled: bool,
    comms_mission_id: Option<String>,
    historical_transcripts: HashMap<String, TranscriptRecovery>,
    mission_reference: mission_reference::MissionReferenceState,
    context_catalog: Option<std::sync::Arc<kiki_core::cockpit_metadata::CockpitCatalog>>,
    current_aircraft_id: Option<String>,
    navigation: navigation::NavigationState,
    f14_display: f14_display::F14DisplayState,
    f14_navigation: f14_navigation::F14NavigationState,
    f14_ins_entry: f14_ins_entry::F14InsEntryState,
    f14_steering: f14_steering::F14SteeringState,
    relay_aircraft: Option<String>,
    relay_scope_revision: u64,
    mission_clock: Option<(u32, Instant)>,
    query_clock: samples::QueryClock,
    notes_state: note_observations::NotesState,
    mission_timers: std::sync::Arc<std::sync::Mutex<mission_timers::MissionTimers>>,
    pub pending_mission_timer_events: Vec<String>,
    pilot_alert_cache: std::sync::Arc<
        std::sync::Mutex<
            Option<(
                Instant,
                kiki_core::mission_context::Binding,
                kiki_core::mission_context::PilotAlertObservation,
            )>,
        >,
    >,
    ownship_observation_id: Option<String>,
    pub snapshot_v2: ContextSnapshotV2,
    pub comms: Option<CommsState>,
    committed_radio: committed_radio::CommittedRadio,
    pub(super) active_tx_rx: watch::Receiver<ActiveTx>,
    pub active_tx: ActiveTx,
    pub(super) latest_lua_has_finite_ias: bool,
    pub sources: SourceStatusMap,
    source_continuity: HashMap<String, u64>,
    lua_field_revisions: [u64; 2],
    radio_list: Observed<()>,
    panel_capture: Option<dcs_samples::PanelCapture>,
    sampling_started: Option<Instant>,
    lua_capture: Option<samples::LuaCapture>,
    domain_validity: std::sync::Arc<std::sync::Mutex<HashMap<&'static str, (u64, u64)>>>,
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
    pub recipients: HashMap<String, HashMap<u64, CommsRecipient>>,
    pub roster_observed: bool,
    pub presets: Option<Vec<ChannelPreset>>,
    pub transcripts: TranscriptBuffer,
}

impl Default for WorldModel {
    fn default() -> Self {
        let (_tx, active_tx_rx) = watch::channel(ActiveTx::None);
        let mut sources = SourceStatusMap::new();
        sources.insert(SOURCE_DCS_BIOS.to_string(), SourceStatus::default());
        sources.insert(SOURCE_DCS_LUA.to_string(), SourceStatus::default());
        sources.insert(SOURCE_VAICOM_STATE.to_string(), SourceStatus::default());
        sources.insert(SOURCE_VAICOM_EVENTS.to_string(), SourceStatus::default());

        let world = Self {
            context: Default::default(),
            observations: Default::default(),
            radio_history: Default::default(),
            mission_queries: Default::default(),
            producer_context_enabled: false,
            comms_mission_id: None,
            historical_transcripts: HashMap::new(),
            mission_reference: Default::default(),
            context_catalog: None,
            current_aircraft_id: None,
            navigation: Default::default(),
            f14_display: Default::default(),
            f14_navigation: Default::default(),
            f14_ins_entry: Default::default(),
            f14_steering: Default::default(),
            relay_aircraft: None,
            relay_scope_revision: 0,
            mission_clock: None,
            query_clock: samples::QueryClock::default(),
            notes_state: Default::default(),
            mission_timers: Default::default(),
            pending_mission_timer_events: Vec::new(),
            pilot_alert_cache: Default::default(),
            ownship_observation_id: None,
            snapshot_v2: ContextSnapshotV2::default(),
            comms: None,
            committed_radio: Default::default(),
            active_tx_rx,
            active_tx: ActiveTx::None,
            latest_lua_has_finite_ias: false,
            sources,
            source_continuity: HashMap::new(),
            lua_field_revisions: [0; 2],
            radio_list: Observed::default(),
            panel_capture: None,
            sampling_started: None,
            lua_capture: None,
            domain_validity: Default::default(),
            revision: 0,
            last_updated: Instant::now(),
            aircraft_definition: None,
        };
        world.profile_validity_token();
        world
    }
}

impl WorldModel {
    fn cached_pilot_alert_observation(&self) -> kiki_core::mission_context::PilotAlertObservation {
        let binding = self.context.lifecycle.binding();
        let mut cache = self.pilot_alert_cache.lock().expect("pilot alert cache");
        if let Some((at, prior, observation)) = cache.as_ref() {
            if *prior == binding && at.elapsed() < Duration::from_secs(1) {
                return observation.clone();
            }
        }
        let observation = self.pilot_alert_observation();
        *cache = Some((Instant::now(), binding, observation.clone()));
        observation
    }

    fn destinations(
        &self,
        steering: &serde_json::Value,
    ) -> (
        Option<String>,
        Vec<kiki_core::mission_context::PilotAlertDestination>,
        u64,
    ) {
        use kiki_core::mission_context::PilotAlertDestination;
        let gs = steering["gs"]["value"]
            .as_f64()
            .filter(|value| value.is_finite() && *value > 0.0);
        let (mut destinations, omitted_count) = self.pilot_alert_references(gs);
        let current_destination_id = steering["destination"]
            .as_str()
            .map(|slot| format!("steer:{slot}"))
            .or_else(|| {
                if steering["source"] != "tacan"
                    || !matches!(steering["tacan"]["mode"].as_str(), Some("rec" | "tr"))
                {
                    return None;
                }
                let channel = steering["tacan"]["channel"].as_u64()?;
                let band = steering["tacan"]["band"].as_str()?;
                Some(format!("tacan:{channel}{band}"))
            });
        if let Some(id) = &current_destination_id {
            let eta = steering["estimate"]["minutes"]
                .as_f64()
                .filter(|value| value.is_finite() && *value >= 0.0)
                .or_else(|| (steering["arrival"] == "overhead").then_some(0.0));
            destinations.insert(
                0,
                PilotAlertDestination {
                    id: id.clone(),
                    label: steering["destination"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| id.clone()),
                    eta_minutes: eta,
                },
            );
        }
        let lua_current = self.ownship_source_current();
        let ownship = lua_current
            .then_some(self.snapshot_v2.lua.ownship_position)
            .flatten();
        for slot in f14_steering::STEERING_SLOTS {
            if steering["destination"].as_str() == Some(slot) {
                continue;
            }
            if let Some(point) = self.f14_navigation_coordinate(slot) {
                let distance = ownship.and_then(|own| {
                    f14_steering::distance_nm(
                        own,
                        point.value.latitude_deg,
                        point.value.longitude_deg,
                    )
                });
                let eta_minutes = match distance {
                    Some(nm) if nm <= 0.05 => Some(0.0),
                    _ => distance
                        .zip(gs)
                        .map(|(nm, speed)| nm / speed * 60.0)
                        .filter(|v| v.is_finite()),
                };
                destinations.push(PilotAlertDestination {
                    id: format!("steer:{slot}"),
                    label: slot.into(),
                    eta_minutes,
                });
            }
        }
        (current_destination_id, destinations, omitted_count)
    }

    pub fn pilot_alert_observation(&self) -> kiki_core::mission_context::PilotAlertObservation {
        use kiki_core::mission_context::PilotAlertObservation;
        let (current_destination_id, destinations, omitted_count) =
            self.destinations(&self.f14_steering_status());
        let fuel_lb = self
            .ownship_source_current()
            .then(|| fuel_lb(&self.snapshot_v2.lua))
            .flatten();
        let bios_current = self.context.player_available()
            && self.sources.get(SOURCE_DCS_BIOS).is_some_and(|source| {
                source.connected && !source.stale && !source.realtime_stale()
            });
        let warning_states = bios_current.then(|| {
            self.snapshot_v2
                .bios
                .keys()
                .filter(|name| name.starts_with("PLT_WARN_") || *name == "PLT_MASTER_CAUTION")
                .filter_map(|name| {
                    let (raw, _, _) = self.f14_bios_control(name)?;
                    let active = condition_samples::warning_value(&raw)?;
                    Some((name.clone(), active))
                })
                .take(128)
                .collect()
        });
        PilotAlertObservation {
            current_destination_id,
            destinations,
            omitted_count,
            fuel_lb,
            warning_states,
            note_observation: self.note_observation(),
        }
    }

    pub fn f14_navigation_status(&self) -> serde_json::Value {
        self.f14_navigation_qualified().0
    }

    pub fn f14_navigation_qualified(&self) -> (serde_json::Value, NavigationQualification) {
        let (status, qualification) = self.f14_ins_entry_evaluation();
        (
            serde_json::json!({
                "ins": status.ins,
                "jester_entry": status.jester_entry,
                "steering": self.f14_steering_status(),
            }),
            qualification,
        )
    }

    pub fn mark_radio_incomplete(&mut self) -> bool {
        let changed = self.radio_history.mark_incomplete();
        if changed {
            self.bump_revision();
        }
        changed
    }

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

    pub fn update_from_telemetry(&mut self, bios_map: &HashMap<String, ControlValue>) {
        if self.producer_context_enabled {
            return;
        }
        let qualified_gauges = self.snapshot_v2.gauges.unavailable_reason.is_none();
        self.snapshot_v2
            .gauges
            .invalidate("Telemetry update did not include reconstructed readings");
        self.update_bios_sections(bios_map);
        self.touch_source(SOURCE_DCS_BIOS);
        if qualified_gauges {
            self.profile_validity_token();
        }
        self.flight_extra_validity_token();
        self.bump_revision();
    }

    /// Replace the complete indication batch alongside the corresponding BIOS map.
    pub fn update_from_reconstructed_telemetry(
        &mut self,
        bios_map: &HashMap<String, ControlValue>,
        gauges: kiki_core::gauges::GaugeSnapshot,
    ) {
        if self.producer_context_enabled {
            return;
        }
        self.apply_reconstructed_telemetry(bios_map, gauges);
    }

    /// A Core-local reconstruction sample keeps the observed binding captured
    /// before parsing; it cannot cross a reducer fence while awaiting publication.
    /// This does not manufacture an Export registration for raw BIOS UDP.
    pub fn update_from_bound_reconstructed_telemetry(
        &mut self,
        binding: &kiki_core::mission_context::Binding,
        bios_map: &HashMap<String, ControlValue>,
        gauges: kiki_core::gauges::GaugeSnapshot,
    ) -> bool {
        if !self.context.player_available()
            || !self.context.lifecycle.binding().player_matches(binding)
        {
            return false;
        }
        self.apply_reconstructed_telemetry(bios_map, gauges);
        true
    }

    fn apply_reconstructed_telemetry(
        &mut self,
        bios_map: &HashMap<String, ControlValue>,
        gauges: kiki_core::gauges::GaugeSnapshot,
    ) {
        self.touch_source(SOURCE_DCS_BIOS);
        self.project_bios_memory(bios_map, gauges);
    }

    /// Recompute a projection after the parser changes its memory image. A
    /// partial overwrite can withdraw evidence without establishing a receipt.
    pub fn project_bios_memory(
        &mut self,
        bios_map: &HashMap<String, ControlValue>,
        gauges: kiki_core::gauges::GaugeSnapshot,
    ) {
        let gauges_changed = self.snapshot_v2.gauges != gauges;
        self.snapshot_v2.gauges = gauges;
        self.update_bios_sections(bios_map);
        if gauges_changed {
            self.profile_validity_token();
        }
        self.flight_extra_validity_token();
        self.bump_revision();
    }

    pub fn expire_gauges(&mut self) -> bool {
        let stale = self
            .sources
            .get(SOURCE_DCS_BIOS)
            .is_none_or(|source| source.realtime_stale());
        if stale
            && self.snapshot_v2.gauges.unavailable_reason.as_deref()
                != Some("DCS-BIOS stream is stale")
        {
            let qualified_gauges = self.snapshot_v2.gauges.unavailable_reason.is_none();
            self.snapshot_v2
                .gauges
                .invalidate("DCS-BIOS stream is stale");
            if qualified_gauges {
                self.profile_validity_token();
            }
            if self
                .snapshot_v2
                .gauges
                .outputs
                .iter()
                .any(|output| output.identifier == "PLT_FLAPS_IND")
            {
                self.update_phase();
            }
            self.bump_revision();
            return true;
        }
        false
    }

    /// Read-time freshness also protects HTTP/SSE between timeout ticks.
    pub fn snapshot_for_publication(&self) -> ContextSnapshotV2 {
        let mut snapshot = self.snapshot_v2.clone();
        if !self.ownship_source_current() {
            snapshot.lua.ownship_position = None;
            snapshot.lua.magnetic_heading_deg = None;
        }
        if self
            .sources
            .get(SOURCE_DCS_BIOS)
            .is_none_or(|source| source.realtime_stale())
        {
            snapshot.gauges.invalidate("DCS-BIOS stream is stale");
            if snapshot
                .gauges
                .outputs
                .iter()
                .any(|output| output.identifier == "PLT_FLAPS_IND")
            {
                let (phase, confidence) = kiki_core::context_v2::update_phase_v2(&snapshot);
                snapshot.derived.phase = phase;
                snapshot.derived.phase_confidence = confidence;
            }
        }
        snapshot
    }

    /// Merge DCS Lua telemetry into the current snapshot.
    pub fn update_from_lua(&mut self, lua: &LuaSnapshot) {
        if self.producer_context_enabled {
            return;
        }
        self.apply_lua(lua, None, None);
    }

    pub fn update_from_associated_lua(&mut self, lua: &LuaSnapshot) {
        self.update_from_associated_lua_with_clock(lua, MissionClockInput::default());
    }

    /// Accept only evidence qualified for the same admitted Lua capture.
    pub fn update_from_associated_lua_with_clock(
        &mut self,
        lua: &LuaSnapshot,
        clock: MissionClockInput,
    ) {
        self.update_from_export(lua, clock, None);
    }

    pub fn update_from_export(
        &mut self,
        lua: &LuaSnapshot,
        clock: MissionClockInput,
        seat: Option<u64>,
    ) {
        let aircraft = lua.aircraft_type.as_deref().map(str::trim).filter(|name| {
            !name.is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
        });
        let panel_current = self
            .sources
            .get(SOURCE_VAICOM_STATE)
            .is_some_and(|s| s.connected && !s.stale && !s.realtime_stale());
        let aircraft = aircraft.filter(|name| {
            !panel_current
                || self
                    .current_aircraft_id
                    .as_deref()
                    .is_none_or(|panel| panel.eq_ignore_ascii_case(name))
        });
        // Detect an A -> B -> A sequence even between two relay refreshes.
        if aircraft != self.relay_aircraft.as_deref()
            || (aircraft.is_some() && !self.ownship_source_current())
        {
            self.relay_scope_revision += 1;
            self.relay_aircraft = aircraft.map(str::to_owned);
        }
        self.apply_lua(lua, Some(clock), seat);
    }

    fn lua_field_availability(&self) -> [u8; 2] {
        let lua = &self.snapshot_v2.lua;
        let ownship = u8::from(lua.ownship_position.is_some())
            | (u8::from(lua.magnetic_heading_deg.is_some()) << 1);
        let flight = u8::from(lua.altitude_ft.is_some_and(f32::is_finite))
            | (u8::from(lua.ias_kts.is_some_and(f32::is_finite)) << 1)
            | (u8::from(lua.fuel_internal_kg.is_some_and(f32::is_finite)) << 2)
            | (u8::from(lua.fuel_external_kg.is_some_and(f32::is_finite)) << 3)
            | (u8::from(lua.magnetic_heading_deg.is_some_and(f64::is_finite)) << 4);
        [ownship, flight]
    }

    fn apply_lua(
        &mut self,
        lua: &LuaSnapshot,
        clock: Option<MissionClockInput>,
        seat: Option<u64>,
    ) {
        let associated = clock.is_some();
        let previous_fields = self.lua_field_availability();
        if associated {
            // The flight-status tool reads these fields as one complete capture.
            let current = &mut self.snapshot_v2.lua;
            current.altitude_ft = None;
            current.ias_kts = None;
            current.fuel_internal_kg = None;
            current.fuel_external_kg = None;
            // Export reports a complete loadout. An empty or unavailable
            // capture must never present the previous stores as current.
            current.weapon_stations.clear();
            current.cannon_shells = None;
        }
        // Lua may arrive between BIOS timeout ticks; expired flap evidence must
        // be withdrawn before deriving phase from the merged snapshot.
        let mut gauge_qualification_changed = false;
        if self
            .sources
            .get(SOURCE_DCS_BIOS)
            .is_none_or(|source| source.realtime_stale())
        {
            gauge_qualification_changed = self.snapshot_v2.gauges.unavailable_reason.is_none();
            self.snapshot_v2
                .gauges
                .invalidate("DCS-BIOS stream is stale");
        }
        self.merge_lua(lua);
        if gauge_qualification_changed {
            self.profile_validity_token();
        }
        // A complete capture replaces these independent facts, including an
        // unavailable accessor. Compatibility telemetry cannot authorize them.
        let (position, heading) = if associated {
            (
                lua.ownship_position.and_then(|value| value.validated()),
                lua.magnetic_heading_deg
                    .filter(|value| value.is_finite() && (0.0..360.0).contains(value)),
            )
        } else {
            (None, None)
        };

        self.snapshot_v2.lua.ownship_position = position;
        self.snapshot_v2.lua.magnetic_heading_deg = heading;
        for (index, availability) in self.lua_field_availability().into_iter().enumerate() {
            if previous_fields[index] != availability {
                self.lua_field_revisions[index] = self.lua_field_revisions[index]
                    .checked_add(1)
                    .expect("Lua field revision exhausted");
            }
        }
        let at = self.touch_source(SOURCE_DCS_LUA);
        if let Some(clock) = clock {
            self.capture_lua_samples(
                clock,
                seat,
                self.snapshot_v2.lua.altitude_ft,
                lua.updated_at.unwrap_or(at),
            );
        } else {
            self.lua_capture = None;
        }
        self.bump_revision();
        self.ownship_observation_id = position.map(|_| {
            format!(
                "{}:{}",
                self.context.lifecycle.core_instance_id, self.revision
            )
        });
    }

    /// Local catalog generation and aircraft from the latest associated capture.
    pub fn relay_aircraft_scope(&self) -> (u64, Option<&str>) {
        (
            self.relay_scope_revision,
            self.relay_aircraft
                .as_deref()
                .filter(|_| self.ownship_source_current()),
        )
    }

    /// Classify an observed field using the source's existing connection and age rules.
    pub fn source_observation_qualification(&self, name: &str, observed: bool) -> (bool, bool) {
        let Some(source) = self.sources.get(name) else {
            return (false, false);
        };
        if !source.connected {
            return (false, false);
        }
        let stale = source.stale || source.realtime_stale();
        (!stale, stale && observed && source.last_seen_at.is_some())
    }

    fn ownship_source_current(&self) -> bool {
        self.producer_context_enabled
            && self.context.player_available()
            && self
                .sources
                .get(SOURCE_DCS_LUA)
                .is_some_and(|source| source.connected && !source.stale && !source.realtime_stale())
    }

    fn ownship_query_state(&self) -> (bool, bool) {
        if !self.producer_context_enabled || !self.context.player_available() {
            return (false, false);
        }
        let Some(source) = self.sources.get(SOURCE_DCS_LUA) else {
            return (false, false);
        };
        if !source.connected {
            return (false, false);
        }
        let stale = source.stale || source.realtime_stale();
        let observed = self.snapshot_v2.lua.ownship_position.is_some()
            || self.snapshot_v2.lua.magnetic_heading_deg.is_some();
        (!stale, stale && source.last_seen_at.is_some() && observed)
    }

    /// Caller holds the WorldModel read lock and checks the full player Binding.
    pub fn ownship_context_data(&self) -> serde_json::Value {
        self.ownship_context_data_current(self.ownship_source_current())
    }

    fn ownship_context_data_current(&self, current: bool) -> serde_json::Value {
        let (position, heading) = if current {
            (
                self.snapshot_v2.lua.ownship_position,
                self.snapshot_v2.lua.magnetic_heading_deg,
            )
        } else {
            (None, None)
        };
        serde_json::json!({
            "kind": "navigation",
            "ownship": {
                "position": position,
                "magnetic_heading_deg": heading,
                "position_quality": if position.is_some() { "available" } else { "unavailable" },
                "heading_quality": if heading.is_some() { "available" } else { "unavailable" }
            },
            "references": [],
            "geometry": []
        })
    }

    pub fn ownship_context_qualified(&self) -> (serde_json::Value, bool) {
        let (current, expired) = self.ownship_query_state();
        (self.ownship_context_data_current(current), expired)
    }

    pub fn update_from_vaicom(&mut self, snapshot: &VaicomSnapshot) {
        if self.producer_context_enabled {
            return;
        }
        self.apply_vaicom(snapshot);
    }

    pub fn update_from_associated_vaicom(&mut self, snapshot: &VaicomSnapshot) {
        let contradicts_lua = self
            .relay_aircraft
            .as_deref()
            .zip(snapshot.aircraft_id.as_deref())
            .is_some_and(|(lua, panel)| !lua.eq_ignore_ascii_case(panel));
        if contradicts_lua
            || self.comms.as_ref().is_some_and(|old| {
                old.player.unit_id != snapshot.player.unit_id
                    || old.player.coalition != snapshot.player.coalition
                    || self.current_aircraft_id != snapshot.aircraft_id
            })
        {
            self.relay_scope_revision += 1;
            self.relay_aircraft = None;
        }
        self.restore_mission_transcripts();
        self.qualify_navigation_slot(&snapshot.player);
        self.qualify_reference_mission_content(&snapshot.mission);
        self.apply_vaicom(snapshot);
    }

    /// Field presence in the last snapshot. The caller checks VAICOM freshness.
    pub fn observed_radios(&self) -> Option<&[CommsRadio]> {
        self.radio_list.value?;
        Some(&self.comms.as_ref()?.radios)
    }

    fn apply_vaicom(&mut self, snapshot: &VaicomSnapshot) {
        let same_aircraft = self.current_aircraft_id == snapshot.aircraft_id;
        if !same_aircraft
            || self.comms.as_ref().is_some_and(|old| {
                old.player.unit_id != snapshot.player.unit_id
                    || old.player.coalition != snapshot.player.coalition
            })
        {
            self.withdraw_committed_radio();
        }
        if self.producer_context_enabled {
            self.refresh_mission_reference(snapshot);
        }
        self.current_aircraft_id = snapshot.aircraft_id.clone();
        // Load aircraft definition when snapshot has an id that matches a known aircraft.
        let aircraft_definition = snapshot
            .aircraft_id
            .as_deref()
            .and_then(kiki_core::aircraft::AircraftDefinition::load)
            .or_else(|| self.aircraft_definition.clone());

        let comms = CommsState {
            mission: snapshot.mission.clone(),
            player: snapshot.player.clone(),
            radios: snapshot.radios.clone(),
            recipients: snapshot.recipients.clone(),
            roster_observed: snapshot.roster_observed,
            presets: snapshot.presets.clone(),
            transcripts: self
                .comms
                .as_ref()
                .map(|c| c.transcripts.clone())
                .unwrap_or_default(),
        };

        self.comms = Some(comms);
        if !same_aircraft {
            self.profile_validity_token();
        }
        self.aircraft_definition = aircraft_definition;
        let at = self.touch_source(SOURCE_VAICOM_STATE);
        let elapsed = at.duration_since(*self.sampling_started.get_or_insert(at));
        self.radio_list.record(
            (snapshot.radios_observed || !snapshot.radios.is_empty()).then_some(()),
            elapsed,
        );
        self.flight_extra_validity_token();
        self.set_stale_threshold(SOURCE_VAICOM_STATE, VAICOM_STALE_AFTER_SECS);
        self.bump_revision();
        self.publish_committed_radio();
    }

    /// Refresh the event source and advance the revision. Radio history owns the payload.
    pub fn update_from_transmission(&mut self) {
        self.touch_source(SOURCE_VAICOM_EVENTS);
        self.set_stale_threshold(SOURCE_VAICOM_EVENTS, VAICOM_STALE_AFTER_SECS);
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

    fn touch_source(&mut self, source: &str) -> Instant {
        let now = Instant::now();
        let entry = self.sources.entry(source.to_string()).or_default();
        if !entry.connected || entry.stale || entry.realtime_stale() {
            *self.source_continuity.entry(source.to_owned()).or_default() += 1;
        }
        entry.connected = true;
        entry.stale = false;
        entry.epoch = entry.epoch.saturating_add(1);
        entry.last_seen_at = Some(now);
        now
    }

    fn set_stale_threshold(&mut self, source: &str, secs: u64) {
        if let Some(entry) = self.sources.get_mut(source) {
            entry.stale_threshold = Some(Duration::from_secs(secs));
        }
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.last_updated = Instant::now();
    }

    /// Replace the clock from one epoch-admitted simulator observation.
    pub fn observe_mission_clock(&mut self, start: Option<f64>, elapsed: Option<f64>) {
        self.observe_mission_clock_at(start, elapsed, Instant::now());
    }

    /// Preserve capture age even when there is no associated player snapshot.
    pub fn observe_mission_clock_at(
        &mut self,
        start: Option<f64>,
        elapsed: Option<f64>,
        at: Instant,
    ) {
        let previous_error = self.mission_clock_seconds().err();
        let previous_elapsed = self.query_clock_sample().err();
        self.query_clock = samples::QueryClock::Mission(
            elapsed
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| (v, at)),
        );
        self.mission_clock = start.zip(elapsed).and_then(|(start, elapsed)| {
            let seconds = start + elapsed;
            (start >= 0.0 && elapsed >= 0.0 && seconds.is_finite())
                .then(|| ((seconds % 86_400.0) as u32, Instant::now()))
        });
        if previous_error != self.mission_clock_seconds().err()
            || previous_elapsed != self.query_clock_sample().err()
        {
            *self
                .source_continuity
                .entry("mission_clock".into())
                .or_default() += 1;
        }
        let expired = self
            .mission_timers
            .lock()
            .expect("mission timers")
            .observe(self.context.lifecycle.generation, elapsed);
        self.pending_mission_timer_events.extend(expired);
    }

    pub fn start_mission_timer(&self, seconds: u64) -> Option<String> {
        if self.context.lifecycle.status != kiki_core::mission_context::LifecycleStatus::Active {
            return None;
        }
        self.mission_timers
            .lock()
            .expect("mission timers")
            .start(self.context.lifecycle.generation, seconds)
    }

    pub fn cancel_mission_timer(&self, id: &str) -> bool {
        self.mission_timers
            .lock()
            .expect("mission timers")
            .cancel(self.context.lifecycle.generation, id)
    }

    pub fn mission_timer_completions(&self) -> Vec<(u64, String)> {
        self.mission_timers
            .lock()
            .expect("mission timers")
            .completions(self.context.lifecycle.generation)
    }

    pub fn mission_clock_seconds(&self) -> Result<u32, &'static str> {
        let (seconds, observed) = self.mission_clock.ok_or("unavailable")?;
        if observed.elapsed()
            > Duration::from_secs(kiki_core::world_model_types::SOURCE_STALE_AFTER_SECS)
        {
            return Err("stale");
        }
        Ok(seconds)
    }

    /// Called in the same write critical section as the reducer transition.
    /// Retain discussion/radio transcripts across player-only invalidation.
    pub fn withdraw_context(&mut self, mission_changed: bool) {
        let profile_changed =
            self.current_aircraft_id.is_some() || self.snapshot_v2.gauges != Default::default();
        self.withdraw_f14_navigation(mission_changed);
        self.panel_capture = None;
        self.radio_list = Observed::default();
        self.f14_display = Default::default();
        self.f14_ins_entry = Default::default();
        self.f14_steering = Default::default();
        self.relay_scope_revision += 1;
        self.relay_aircraft = None;
        self.mission_clock = None;
        self.query_clock = samples::QueryClock::default();
        self.withdraw_note_sources();
        self.mission_timers
            .lock()
            .expect("mission timers")
            .invalidate_clock();
        self.pending_mission_timer_events.clear();
        self.withdraw_committed_radio();
        self.withdraw_navigation(mission_changed);
        self.ownship_observation_id = None;
        self.snapshot_v2 = ContextSnapshotV2::default();
        self.latest_lua_has_finite_ias = false;
        self.aircraft_definition = None;
        self.current_aircraft_id = None;
        if mission_changed {
            self.mission_reference = Default::default();
            self.prune_radio_transcripts();
            if let (Some(id), Some(comms)) = (self.comms_mission_id.take(), self.comms.as_ref()) {
                let transcripts = comms
                    .transcripts
                    .recovery_snapshot(&self.radio_history, &id);
                if !transcripts.is_empty() {
                    self.historical_transcripts.insert(id, transcripts);
                }
            }
            self.comms = None;
        } else if let Some(comms) = &mut self.comms {
            comms.player = Default::default();
            comms.radios.clear();
            comms.recipients.clear();
            comms.roster_observed = false;
            comms.presets = None;
            // Mission text can depend on slot/coalition authorization.
            comms.mission.briefing = None;
            comms.mission.details = None;
        }
        for source in self.sources.values_mut() {
            source.connected = false;
            source.stale = true;
            source.last_seen_at = None;
        }
        if profile_changed {
            self.profile_validity_token();
        }
        self.flight_extra_validity_token();
        self.bump_revision();
    }

    /// Withdraw roster observation on a legacy source or mission reset.
    pub fn reset_roster_observation(&mut self) -> bool {
        if self.producer_context_enabled {
            return false;
        }
        self.withdraw_committed_radio();
        let Some(comms) = self.comms.as_mut().filter(|comms| comms.roster_observed) else {
            return false;
        };
        comms.roster_observed = false;
        self.bump_revision();
        true
    }

    /// Call after each capture, including unassociated legacy captures.
    pub fn prune_radio_transcripts(&mut self) {
        self.historical_transcripts.retain(|mission, transcripts| {
            transcripts.prune_radio(&self.radio_history, mission);
            !transcripts.is_empty()
        });
    }

    pub fn restore_mission_transcripts(&mut self) {
        let Some(id) = self.context.lifecycle.mission_id.clone() else {
            return;
        };
        if self.comms.is_none() {
            let transcripts = self
                .historical_transcripts
                .remove(&id)
                .map(|saved| saved.restore(&self.radio_history, &id))
                .unwrap_or_default();
            self.comms = Some(CommsState {
                transcripts,
                ..Default::default()
            });
        }
        self.comms_mission_id = Some(id);
    }

    fn domain_validity_token(&self, scope: &'static str, fingerprint: u64) -> String {
        let mut domains = self.domain_validity.lock().expect("domain validity");
        let entry = domains.entry(scope).or_insert((fingerprint, 0));
        if entry.0 != fingerprint {
            entry.0 = fingerprint;
            entry.1 = entry.1.saturating_add(1);
        }
        entry.1.to_string()
    }

    fn profile_validity_token(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.current_aircraft_id.hash(&mut hash);
        self.context_catalog
            .as_ref()
            .map(|catalog| catalog.identity())
            .hash(&mut hash);
        let gauges = &self.snapshot_v2.gauges;
        gauges.unavailable_reason.is_none().hash(&mut hash);
        gauges
            .source
            .as_ref()
            .is_some_and(|s| s.exporter_matches && s.aircraft_matches)
            .hash(&mut hash);
        if let Some(catalog) = &self.context_catalog {
            kiki_core::cockpit_query::qualified_output_keys(catalog, gauges).hash(&mut hash);
        }
        self.domain_validity_token("profile", hash.finish())
    }

    fn flight_extra_validity_token(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        kiki_core::context_v2::wow_from_bios(&self.snapshot_v2.bios)
            .is_some()
            .hash(&mut hash);
        (self.snapshot_v2.derived.power_state != kiki_core::context_v2::PowerState::Unknown)
            .hash(&mut hash);
        self.comms
            .as_ref()
            .and_then(|c| c.player.airborne)
            .is_some()
            .hash(&mut hash);
        if let Some(radios) = self.observed_radios() {
            radios.len().min(8).hash(&mut hash);
            (radios.len() > 8).hash(&mut hash);
            for radio in radios.iter().take(8) {
                (radio.frequency_mhz.is_finite() && radio.frequency_mhz > 0.0).hash(&mut hash);
            }
        }
        self.domain_validity_token("flight_fields", hash.finish())
    }

    fn observation_validity(
        &self,
        sources: &[kiki_core::mission_context::ContextSource],
    ) -> std::collections::BTreeMap<String, String> {
        use std::hash::{Hash, Hasher};
        let mut tokens = std::collections::BTreeMap::new();
        for source in sources {
            let generation = self
                .source_continuity
                .get(&source.source_id)
                .copied()
                .unwrap_or(0);
            let reference = if matches!(
                source.source_id.as_str(),
                "ownship_route" | "own_coalition_bullseye" | "terrain_airfield"
            ) {
                self.context.lifecycle.reference_revision
            } else {
                0
            };
            let mut token = format!(
                "{generation}:{}:{}:{reference}:{:x}",
                source.connected,
                source.stale,
                self.observations.validity_marker(&source.source_id)
            );
            if matches!(
                source.source_id.as_str(),
                SOURCE_DCS_LUA | SOURCE_DCS_BIOS | SOURCE_VAICOM_STATE
            ) {
                token.push_str(&format!(
                    ":{}",
                    self.sources
                        .get(&source.source_id)
                        .is_some_and(|s| s.connected)
                ));
            } else if matches!(
                source.source_id.as_str(),
                "ownship_route" | "own_coalition_bullseye" | "terrain_airfield"
            ) {
                token.push_str(&format!(
                    ":{}",
                    self.navigation_source_eligible(&source.source_id)
                ));
            }
            tokens.insert(source.source_id.clone(), token);
        }
        let checklist_revision = self
            .context
            .checklist_revision
            .load(std::sync::atomic::Ordering::Acquire);
        tokens.insert("checklist".into(), checklist_revision.to_string());
        tokens.insert(
            "ownship_fields".into(),
            self.lua_field_revisions[0].to_string(),
        );
        tokens.insert(
            "flight_fields".into(),
            format!(
                "{}:{}:{}",
                self.lua_field_revisions[1],
                self.radio_list.continuity,
                self.flight_extra_validity_token()
            ),
        );
        tokens.insert(
            "profile".into(),
            self.domain_validity
                .lock()
                .expect("domain validity")
                .get("profile")
                .map_or(0, |entry| entry.1)
                .to_string(),
        );
        // Only include domain state which changes validity or identifies the
        // displayed selection. Sample timestamps and moving aircraft values do
        // not revoke an otherwise usable point-in-time answer.
        let (display, qualification) = self.f14_display_qualified();
        let tid = &display.tid;
        let display_state = serde_json::json!({
            "wcs_availability": display.wcs.availability,
            "wcs_mode": display.wcs.mode,
            "scan": display.wcs.mode.and_then(|mode| self.f14_scan(mode)),
            "tid_availability": tid.availability,
            "tid_context": tid.context,
            "slot": tid.slot, "category": tid.category, "function": tid.function,
            "navigation_fields": if tid.context == kiki_core::f14_display::TidContext::NavigationSlot {
                serde_json::json!([tid.input, tid.left, tid.right, tid.extra_left, tid.extra_right])
            } else { serde_json::Value::Null },
        });
        let mut display_hash = std::collections::hash_map::DefaultHasher::new();
        display_state.to_string().hash(&mut display_hash);
        qualification.hash(&mut display_hash);
        tokens.insert(
            "f14_display".into(),
            self.domain_validity_token("f14_display", display_hash.finish()),
        );
        let mut stores_hash = std::collections::hash_map::DefaultHasher::new();
        self.f14_stores().hash(&mut stores_hash);
        tokens.insert(
            "f14_stores".into(),
            self.domain_validity_token("f14_stores", stores_hash.finish()),
        );
        let navigation = self.f14_navigation_points();
        let mut nav_state = serde_json::to_value(navigation).expect("navigation serialization");
        if let Some(slots) = nav_state["slots"].as_array_mut() {
            for slot in slots {
                if let Some(mission) = slot["mission"].as_object_mut() {
                    mission.remove("observed_at_ms");
                }
                if let Some(cockpit) = slot["cockpit"].as_object_mut() {
                    cockpit.remove("state_observed_at_ms");
                    for field in ["coordinate", "altitude"] {
                        if let Some(value) = cockpit.get_mut(field).and_then(|v| v.as_object_mut())
                        {
                            value.remove("observed_at_ms");
                        }
                    }
                }
            }
        }
        let mut navigation_hash = std::collections::hash_map::DefaultHasher::new();
        nav_state.to_string().hash(&mut navigation_hash);
        tokens.insert(
            "f14_points".into(),
            self.domain_validity_token("f14_points", navigation_hash.finish()),
        );
        let (status, qualification) = self.f14_navigation_qualified();
        let status_state = serde_json::json!({
            "alignment": status["ins"]["alignment"],
            "selector": status["ins"]["selector"]["value"],
            "ready": status["ins"]["ready"]["value"],
            "stby": status["ins"]["stby"]["value"],
            "tid_mode": status["ins"]["tid_mode"],
            "tid_availability": status["ins"]["tid_mode_availability"],
            "entry": status["jester_entry"]["state"],
            "last_slot": status["jester_entry"]["last_slot"],
            "last_field": status["jester_entry"]["last_field"],
            "input_active": status["jester_entry"]["input_active"],
            "steering_source": status["steering"]["source"],
            "destination": status["steering"]["destination"],
            "destination_selector": status["steering"]["destination_selector"],
            "tacan_channel": status["steering"]["tacan"]["channel"],
            "tacan_mode": status["steering"]["tacan"]["mode"],
            "tacan_band": status["steering"]["tacan"]["band"],
            "distance_available": !status["steering"]["distance"].is_null(),
            "tas_available": !status["steering"]["tas"].is_null(),
            "gs_available": !status["steering"]["gs"].is_null(),
            "wind_available": !status["steering"]["wind_speed"].is_null(),
            "wind_direction_available": !status["steering"]["wind_direction"].is_null(),
        });
        let mut status_hash = std::collections::hash_map::DefaultHasher::new();
        status_state.to_string().hash(&mut status_hash);
        qualification.hash(&mut status_hash);
        tokens.insert(
            "f14_navigation".into(),
            self.domain_validity_token("f14_navigation", status_hash.finish()),
        );
        tokens.insert(
            "references".into(),
            self.context.lifecycle.reference_revision.to_string(),
        );
        tokens.insert(
            "mission_clock".into(),
            format!(
                "{}:{}:{}",
                self.source_continuity
                    .get("mission_clock")
                    .copied()
                    .unwrap_or(0),
                self.mission_clock_seconds().is_ok(),
                self.query_clock_validity()
            ),
        );
        tokens
    }

    pub fn context_snapshot(&self) -> kiki_core::mission_context::ContextSnapshot {
        use kiki_core::mission_context::{ContextSnapshot, ContextSource};
        let mut sources: Vec<_> = self
            .sources
            .iter()
            .map(|(id, source)| ContextSource {
                source_id: id.clone(),
                connected: source.connected && !source.stale && !source.realtime_stale(),
                stale: source.stale || source.realtime_stale(),
            })
            .collect();
        sources.extend(self.navigation_source_statuses());
        sources.sort_by(|a, b| a.source_id.cmp(&b.source_id));
        ContextSnapshot {
            version: 1,
            context_protocol: 1,
            lifecycle: self.context.lifecycle.clone(),
            binding: self.context.lifecycle.binding(),
            observation_id: format!(
                "{}:{}",
                self.context.lifecycle.core_instance_id, self.revision
            ),
            observation_validity: self.observation_validity(&sources),
            aircraft: self.current_aircraft_id.as_ref().and_then(|aircraft| {
                let (id, revision) = self.context_catalog.as_ref()?.identity();
                (id == aircraft).then(|| kiki_core::mission_context::ContextAircraft {
                    id: id.into(),
                    profile_revision: revision.into(),
                })
            }),
            sources,
            reference_revision: self.context.lifecycle.reference_revision,
            mission_timer_completions: self
                .mission_timer_completions()
                .into_iter()
                .map(|(_, id)| id)
                .collect(),
            pilot_alert_observation: self.cached_pilot_alert_observation(),
        }
    }

    pub fn set_context_catalog(
        &mut self,
        catalog: Option<std::sync::Arc<kiki_core::cockpit_metadata::CockpitCatalog>>,
    ) {
        let changed = match (&self.context_catalog, &catalog) {
            (Some(old), Some(new)) => !std::sync::Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        self.context_catalog = catalog;
        if changed {
            self.profile_validity_token();
        }
    }

    pub fn query_cockpit(
        &self,
        result: &mut kiki_core::mission_context::QueryResult,
        query: &serde_json::Value,
    ) {
        self.query_cockpit_qualified(result, query);
    }

    pub fn query_cockpit_qualified(
        &self,
        result: &mut kiki_core::mission_context::QueryResult,
        query: &serde_json::Value,
    ) -> bool {
        let Some(catalog) = &self.context_catalog else {
            return false;
        };
        if self.current_aircraft_id.as_deref() != Some(catalog.identity().0) {
            result.error = Some("profile_changed".into());
            return false;
        }
        let (live, expired) = self
            .sources
            .get(SOURCE_DCS_BIOS)
            .map_or((false, false), |s| {
                let stale = s.realtime_stale();
                (
                    s.connected && !stale,
                    s.connected && stale && s.last_seen_at.is_some(),
                )
            });
        kiki_core::cockpit_query::evaluate_qualified(
            result,
            query,
            catalog,
            &self.snapshot_v2.gauges,
            live,
            expired,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context::FlightPhase;
    use tokio::sync::mpsc;

    #[test]
    fn flight_field_proof_tracks_bios_and_airborne_availability_without_intermediate_reads() {
        use kiki_core::context_v2::ControlValue;
        let mut world = WorldModel::default();
        let mut bios = std::collections::HashMap::new();
        for name in [
            "EXT_WOW_NOSE",
            "EXT_WOW_LEFT",
            "EXT_WOW_RIGHT",
            "PLT_GUN_RATE_HIGH",
            "PLT_GUN_RATE_LOW",
        ] {
            bios.insert(name.to_owned(), ControlValue::Bool(false));
        }
        world.update_from_telemetry(&bios);
        let first = world.context_snapshot().observation_validity;
        bios.insert("EXT_WOW_NOSE".into(), ControlValue::Bool(true));
        world.update_from_telemetry(&bios);
        let moved = world.context_snapshot().observation_validity;
        assert_eq!(first["flight_fields"], moved["flight_fields"]);
        let mut partial = bios.clone();
        partial.remove("EXT_WOW_LEFT");
        world.update_from_telemetry(&partial);
        let lost = world.context_snapshot().observation_validity;
        assert_ne!(moved["flight_fields"], lost["flight_fields"]);
        assert_eq!(moved["profile"], lost["profile"]);
        world.update_from_telemetry(&bios);
        let restored = world.context_snapshot().observation_validity;
        world.update_from_telemetry(&partial);
        world.update_from_telemetry(&bios);
        assert_ne!(
            restored["flight_fields"],
            world.context_snapshot().observation_validity["flight_fields"]
        );
        let mut power_missing = bios.clone();
        power_missing.remove("PLT_GUN_RATE_HIGH");
        power_missing.remove("PLT_GUN_RATE_LOW");
        let before = world.context_snapshot().observation_validity;
        world.update_from_telemetry(&power_missing);
        assert_ne!(
            before["flight_fields"],
            world.context_snapshot().observation_validity["flight_fields"]
        );
        let mut capture = VaicomSnapshot::default();
        capture.player.airborne = Some(false);
        world.update_from_vaicom(&capture);
        let observed = world.context_snapshot().observation_validity;
        capture.player.airborne = Some(true);
        world.update_from_vaicom(&capture);
        assert_eq!(
            observed["flight_fields"],
            world.context_snapshot().observation_validity["flight_fields"]
        );
        capture.player.airborne = None;
        world.update_from_vaicom(&capture);
        capture.player.airborne = Some(false);
        world.update_from_vaicom(&capture);
        let after = world.context_snapshot().observation_validity;
        assert_ne!(observed["flight_fields"], after["flight_fields"]);
        assert_eq!(observed["profile"], after["profile"]);
    }

    #[test]
    fn observation_tokens_follow_source_recovery_without_changing_on_samples() {
        let mut world = WorldModel::default();
        world.touch_source(SOURCE_DCS_LUA);
        let first = world.context_snapshot().observation_validity;
        world.touch_source(SOURCE_DCS_LUA);
        assert_eq!(
            first["dcs_lua"],
            world.context_snapshot().observation_validity["dcs_lua"]
        );

        world.touch_source(SOURCE_VAICOM_STATE);
        assert_eq!(
            first["dcs_lua"],
            world.context_snapshot().observation_validity["dcs_lua"]
        );

        world.sources.get_mut(SOURCE_DCS_LUA).unwrap().last_seen_at =
            Some(Instant::now() - Duration::from_secs(30));
        let expired = world.context_snapshot().observation_validity;
        assert_ne!(first["dcs_lua"], expired["dcs_lua"]);
        world.touch_source(SOURCE_DCS_LUA);
        let recovered = world.context_snapshot().observation_validity;
        assert_ne!(first["dcs_lua"], recovered["dcs_lua"]);
        assert_ne!(expired["dcs_lua"], recovered["dcs_lua"]);

        // A dropout and recovery remain distinguishable even when no snapshot
        // was taken during the stale interval.
        world.sources.get_mut(SOURCE_DCS_LUA).unwrap().last_seen_at =
            Some(Instant::now() - Duration::from_secs(30));
        world.touch_source(SOURCE_DCS_LUA);
        assert_ne!(
            recovered["dcs_lua"],
            world.context_snapshot().observation_validity["dcs_lua"]
        );
    }

    #[test]
    fn repeated_incomplete_clock_samples_preserve_unavailable_proof() {
        let mut world = WorldModel::default();
        let token = |world: &WorldModel| {
            world.context_snapshot().observation_validity["mission_clock"].clone()
        };
        world.observe_mission_clock(Some(0.0), Some(1.0));
        let current = token(&world);
        world.observe_mission_clock(None, Some(2.0));
        let partial = token(&world);
        assert_ne!(current, partial);
        assert_eq!(
            world.query_clock_sample().unwrap().elapsed_s.value,
            Some(2.0)
        );
        world.observe_mission_clock(None, None);
        let unavailable = token(&world);
        assert_ne!(partial, unavailable);
        for (start, elapsed) in [(None, None), (Some(0.0), None), (None, Some(-3.0))] {
            world.observe_mission_clock(start, elapsed);
            assert_eq!(token(&world), unavailable);
        }
        world.observe_mission_clock(Some(0.0), Some(4.0));
        assert_ne!(token(&world), unavailable);
        assert_ne!(token(&world), current);
    }

    #[test]
    fn clock_validity_changes_on_timeout_and_recovery() {
        let mut world = WorldModel::default();
        world.observe_mission_clock(Some(0.0), Some(5.0));
        let first = world.context_snapshot().observation_validity["mission_clock"].clone();
        world.observe_mission_clock(Some(0.0), Some(6.0));
        assert_eq!(
            first,
            world.context_snapshot().observation_validity["mission_clock"]
        );
        world.mission_clock.as_mut().unwrap().1 -= Duration::from_secs(30);
        assert_ne!(
            first,
            world.context_snapshot().observation_validity["mission_clock"]
        );
        world.observe_mission_clock(Some(0.0), Some(7.0));
        assert_ne!(
            first,
            world.context_snapshot().observation_validity["mission_clock"]
        );
    }

    #[test]
    fn mission_clock_expires_and_incomplete_captures_replace_it() {
        let mut model = WorldModel::default();
        model.observe_mission_clock(Some(0.0), Some(0.0));
        assert_eq!(model.mission_clock_seconds(), Ok(0));
        model.mission_clock.as_mut().unwrap().1 -= Duration::from_secs(3);
        assert_eq!(model.mission_clock_seconds(), Err("stale"));
        model.observe_mission_clock(Some(86399.0), Some(5.75));
        assert_eq!(model.mission_clock_seconds(), Ok(4));
        model.observe_mission_clock(None, Some(6.0));
        assert_eq!(model.mission_clock_seconds(), Err("unavailable"));
    }

    #[test]
    fn same_mission_recovery_preserves_newer_discussion_in_full_mixed_transcripts() {
        check_full_mixed_transcript_recovery(false);
    }

    #[test]
    fn retained_discussion_with_prelock_timestamp_survives_recovery() {
        check_full_mixed_transcript_recovery(true);
    }

    #[test]
    fn archived_radio_only_manifests_are_pruned_to_live_ledger_without_dropping_discussion() {
        use kiki_core::transcript::{
            radio::{Communicator, RadioCapture},
            TranscriptCategory, TranscriptEntry,
        };
        let mut model = WorldModel::default();
        let mut first_mission = String::new();
        for i in 0..502 {
            model.context.active(&format!("session-{i}"), Some("pilot"));
            model.restore_mission_transcripts();
            let mission = model.context.lifecycle.mission_id.clone().unwrap();
            if i == 0 {
                first_mission = mission.clone();
            }
            let sequence = model
                .radio_history
                .capture(
                    "core",
                    RadioCapture {
                        received_at_unix_ms: None,
                        game_time: None,
                        mission_id: Some(mission),
                        player_revision: None,
                        sender: Communicator::vaicom(12),
                        receiver: Communicator::vaicom(0),
                        upstream_event_id: None,
                        text: "radio".into(),
                    },
                )
                .capture_sequence;
            model.prune_radio_transcripts();
            let entry = TranscriptEntry {
                text: "radio".into(),
                speaker: Some("12".into()),
                category: TranscriptCategory::InGame,
                timestamp: 1,
                is_final: Some(true),
                confidence: None,
                recipient_class: None,
                session_id: None,
                intent_id: None,
            };
            let transcripts = &mut model.comms.as_mut().unwrap().transcripts;
            transcripts.push_radio(entry.clone(), sequence);
            if i == 0 {
                transcripts.push(TranscriptEntry {
                    text: "discussion".into(),
                    category: TranscriptCategory::Rio,
                    ..entry
                });
            }
            model.withdraw_context(true);
            assert!(model.historical_transcripts.len() <= 501);
        }
        // The first archive remains solely because of its nonradio discussion;
        // the next radio-only archive was removed when its capture was evicted.
        assert_eq!(model.historical_transcripts.len(), 501);
        let first = model
            .historical_transcripts
            .remove(&first_mission)
            .unwrap()
            .restore(&model.radio_history, &first_mission);
        assert_eq!(first.len(), 1);
        assert_eq!(first.entries()[0].text, "discussion");
    }

    fn check_full_mixed_transcript_recovery(prelock_timestamp: bool) {
        use kiki_core::transcript::{
            radio::{Communicator, RadioCapture},
            TranscriptCategory, TranscriptEntry,
        };
        let mut model = WorldModel::default();
        model.context.active("same-session", Some("pilot"));
        model.restore_mission_transcripts();
        let mission = model.context.lifecycle.mission_id.clone().unwrap();
        let instance = model.context.lifecycle.core_instance_id.clone();
        for i in 0..500 {
            let sequence = model
                .radio_history
                .capture(
                    &instance,
                    RadioCapture {
                        received_at_unix_ms: None,
                        game_time: None,
                        mission_id: Some(mission.clone()),
                        player_revision: None,
                        sender: Communicator::vaicom(12),
                        receiver: Communicator::vaicom(0),
                        upstream_event_id: Some("7".into()),
                        text: format!("radio-{i}"),
                    },
                )
                .capture_sequence;
            model.comms.as_mut().unwrap().transcripts.push_radio(
                TranscriptEntry {
                    text: format!("radio-{i}"),
                    speaker: Some("12".into()),
                    category: TranscriptCategory::InGame,
                    timestamp: 100 + i,
                    is_final: Some(true),
                    confidence: None,
                    recipient_class: None,
                    session_id: None,
                    intent_id: None,
                },
                sequence,
            );
        }
        // Rio ingress timestamps before taking the model lock, so an entry
        // appended later can have an earlier timestamp than intervening radio.
        let discussion_timestamp = if prelock_timestamp { 0 } else { 1000 };
        let comms = model.comms.as_mut().unwrap();
        comms.transcripts.push(TranscriptEntry {
            text: "newer conversation must survive recovery".into(),
            speaker: Some("Rio".into()),
            category: TranscriptCategory::Rio,
            timestamp: discussion_timestamp,
            is_final: Some(true),
            confidence: None,
            recipient_class: None,
            session_id: None,
            intent_id: None,
        });
        let before: Vec<_> = comms
            .transcripts
            .entries()
            .iter()
            .map(|entry| entry.text.clone())
            .collect();
        assert_eq!(before.len(), 500);
        assert_eq!(
            before.last().unwrap(),
            "newer conversation must survive recovery"
        );
        model
            .context
            .unknown(kiki_core::mission_context::LifecycleReason::SourceLost);
        model.withdraw_context(true);
        model.context.active("same-session", Some("pilot"));
        assert_eq!(
            model.context.lifecycle.mission_id.as_deref(),
            Some(mission.as_str())
        );
        model.restore_mission_transcripts();
        let after: Vec<_> = model
            .comms
            .as_ref()
            .unwrap()
            .transcripts
            .entries()
            .iter()
            .map(|entry| entry.text.clone())
            .collect();
        assert_eq!(after.len(), before.len());
        assert!(after
            .iter()
            .any(|text| text == "newer conversation must survive recovery"));
        let radio_before: Vec<_> = before
            .iter()
            .filter(|text| text.starts_with("radio-"))
            .collect();
        let radio_after: Vec<_> = after
            .iter()
            .filter(|text| text.starts_with("radio-"))
            .collect();
        assert_eq!(radio_after, radio_before);
        assert_eq!(after, before);
    }

    fn ownship_sample() -> LuaSnapshot {
        LuaSnapshot {
            ownship_position: Some(kiki_core::context_v2::OwnshipPosition {
                latitude_deg: 36.236738491,
                longitude_deg: -115.034124567,
                altitude_m: None,
            }),
            magnetic_heading_deg: Some(359.9),
            ..Default::default()
        }
    }

    #[test]
    fn lua_field_revisions_track_availability_without_movement_churn() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.producer_context_enabled = true;
        let mut sample = ownship_sample();
        sample.altitude_ft = Some(2000.0);
        sample.ias_kts = Some(300.0);
        sample.fuel_internal_kg = Some(1000.0);
        sample.fuel_external_kg = Some(0.0);
        world.update_from_associated_lua(&sample);
        let initial = world.context_snapshot().observation_validity;

        let mut moving = sample.clone();
        moving.ownship_position.as_mut().unwrap().latitude_deg += 0.1;
        moving.magnetic_heading_deg = Some(90.0);
        moving.altitude_ft = Some(3000.0);
        moving.ias_kts = Some(320.0);
        moving.fuel_internal_kg = Some(950.0);
        world.update_from_associated_lua(&moving);
        let moved = world.context_snapshot().observation_validity;
        assert_eq!(initial["ownship_fields"], moved["ownship_fields"]);
        assert_eq!(initial["flight_fields"], moved["flight_fields"]);

        // A complete capture can withdraw position and heading while Lua stays
        // connected. Restoration before the next snapshot still changes tokens.
        let mut missing = moving.clone();
        missing.ownship_position = None;
        missing.magnetic_heading_deg = None;
        missing.ias_kts = None;
        world.update_from_associated_lua(&missing);
        world.update_from_associated_lua(&moving);
        let restored = world.context_snapshot().observation_validity;
        assert_eq!(moved["dcs_lua"], restored["dcs_lua"]);
        assert_ne!(moved["ownship_fields"], restored["ownship_fields"]);
        assert_ne!(moved["flight_fields"], restored["flight_fields"]);

        missing = moving.clone();
        missing.ownship_position = None;
        world.update_from_associated_lua(&missing);
        let no_position = world.context_snapshot().observation_validity;
        assert_ne!(restored["ownship_fields"], no_position["ownship_fields"]);
        assert_eq!(restored["flight_fields"], no_position["flight_fields"]);

        world.update_from_associated_lua(&moving);
        let position_restored = world.context_snapshot().observation_validity;
        missing = moving.clone();
        missing.fuel_external_kg = None;
        world.update_from_associated_lua(&missing);
        let no_fuel = world.context_snapshot().observation_validity;
        assert_ne!(restored["flight_fields"], no_fuel["flight_fields"]);
        assert_eq!(
            position_restored["ownship_fields"],
            no_fuel["ownship_fields"]
        );
    }

    #[test]
    fn ownship_requires_association_and_replaces_unavailable_facts() {
        let mut model = WorldModel::default();
        model.update_from_lua(&ownship_sample());
        assert_eq!(model.snapshot_for_publication().lua.ownship_position, None);
        model.context.active("mission", Some("pilot"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&ownship_sample());
        assert_eq!(
            model.ownship_context_data()["ownship"]["heading_quality"],
            "available"
        );
        model.update_from_associated_lua(&LuaSnapshot {
            magnetic_heading_deg: Some(0.0),
            ..Default::default()
        });
        let data = model.ownship_context_data();
        assert_eq!(data["ownship"]["position_quality"], "unavailable");
        assert_eq!(data["ownship"]["magnetic_heading_deg"], 0.0);
        model.update_from_associated_lua(&LuaSnapshot::default());
        assert_eq!(
            model.ownship_context_data()["ownship"]["heading_quality"],
            "unavailable"
        );
    }

    #[test]
    fn ownship_expires_at_read_time_and_recovers_after_player_withdrawal() {
        let mut model = WorldModel::default();
        model.context.active("mission", Some("pilot"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&ownship_sample());
        let binding = model.context.lifecycle.binding();
        model.sources.get_mut(SOURCE_DCS_LUA).unwrap().last_seen_at =
            Some(Instant::now() - Duration::from_secs(3));
        assert!(model.ownship_context_data()["ownship"]["position"].is_null());
        model.update_from_associated_lua(&ownship_sample());
        assert!(model
            .snapshot_for_publication()
            .lua
            .ownship_position
            .is_some());
        model.context.player_changed(Some("rio"));
        model.withdraw_context(false);
        assert_eq!(model.context.lifecycle.mission_id, binding.mission_id);
        assert_eq!(model.context.lifecycle.generation, binding.generation);
        assert!(model.ownship_context_data()["ownship"]["position"].is_null());
        model.update_from_associated_lua(&ownship_sample());
        assert!(model.ownship_context_data()["ownship"]["position"].is_object());
        model
            .context
            .unknown(kiki_core::mission_context::LifecycleReason::SourceLost);
        assert!(model
            .snapshot_for_publication()
            .lua
            .ownship_position
            .is_none());
    }

    #[test]
    fn roster_observation_follows_snapshot_and_reset() {
        let mut model = WorldModel::default();
        let mut snapshot = VaicomSnapshot::default();
        model.update_from_vaicom(&snapshot);
        assert!(!model.comms.as_ref().unwrap().roster_observed);
        snapshot.roster_observed = true;
        model.update_from_vaicom(&snapshot);
        assert!(crate::comms_response_data(model.comms.as_ref().unwrap()).roster_observed);
        snapshot.roster_observed = false;
        model.update_from_vaicom(&snapshot);
        assert!(!model.comms.as_ref().unwrap().roster_observed);
        snapshot.roster_observed = true;
        model.update_from_vaicom(&snapshot);
        model.withdraw_context(false);
        assert!(!model.comms.as_ref().unwrap().roster_observed);
        model.update_from_vaicom(&snapshot);
        assert!(model.reset_roster_observation());
        assert!(!model.reset_roster_observation());
        assert!(!model.comms.as_ref().unwrap().roster_observed);
        model.update_from_vaicom(&snapshot);
        model.withdraw_context(true);
        assert!(model.comms.is_none());
    }

    #[test]
    fn legacy_roster_reset_preserves_associated_observation() {
        let mut model = WorldModel {
            producer_context_enabled: true,
            ..Default::default()
        };
        let snapshot = VaicomSnapshot {
            roster_observed: true,
            ..Default::default()
        };
        model.update_from_associated_vaicom(&snapshot);
        let revision = model.revision;
        assert!(!model.reset_roster_observation());
        assert!(model.comms.as_ref().unwrap().roster_observed);
        assert_eq!(model.revision, revision);
    }

    fn sample_snapshot() -> VaicomSnapshot {
        let mut recipients = HashMap::new();
        recipients.insert(
            "AWACS".to_string(),
            HashMap::from([(
                1001,
                CommsRecipient {
                    id: 1001,
                    callsign: "Overlord Duplicate".to_string(),
                    freq: Some(251.0),
                    altfreq: Some(vec![243.0, 121.5]),
                    ..Default::default()
                },
            )]),
        );

        VaicomSnapshot {
            mission: MissionContext {
                theatre: Some("Caucasus".to_string()),
                title: Some("Operation Test".to_string()),
                briefing: Some("Briefing".to_string()),
                details: Some("Details".to_string()),
                multiplayer: Some(false),
            },
            player: PlayerInfo {
                callsign: Some("Viper 1-1".to_string()),
                username: Some("Pilot123".to_string()),
                coalition: Some("blue".to_string()),
                unit_id: Some(42),
                airborne: Some(true),
            },
            radios: vec![CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 242.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: None,
                device_id: None,
            }],
            recipients,
            radios_observed: true,
            roster_observed: true,
            presets: None,
            aircraft_id: None,
        }
    }

    #[test]
    fn radio_frequency_proof_tracks_published_leaf_validity_without_value_churn() {
        let mut world = WorldModel::default();
        let mut capture = sample_snapshot();
        world.update_from_vaicom(&capture);
        let first = world.context_snapshot().observation_validity;
        capture.radios[0].frequency_mhz = 250.0;
        world.update_from_vaicom(&capture);
        let moved = world.context_snapshot().observation_validity;
        assert_eq!(first["flight_fields"], moved["flight_fields"]);
        capture.radios[0].frequency_mhz = 0.0;
        world.update_from_vaicom(&capture);
        let invalid = world.context_snapshot().observation_validity;
        assert_ne!(moved["flight_fields"], invalid["flight_fields"]);
        assert_eq!(moved["profile"], invalid["profile"]);
        capture.radios[0].frequency_mhz = 250.0;
        world.update_from_vaicom(&capture);
        let recovered = world.context_snapshot().observation_validity;
        capture.radios[0].frequency_mhz = 0.0;
        world.update_from_vaicom(&capture);
        capture.radios[0].frequency_mhz = 250.0;
        world.update_from_vaicom(&capture);
        assert_ne!(
            recovered["flight_fields"],
            world.context_snapshot().observation_validity["flight_fields"]
        );
        capture.radios = vec![capture.radios[0].clone(); 9];
        world.update_from_vaicom(&capture);
        let overflow = world.context_snapshot().observation_validity;
        capture.radios[8].frequency_mhz = 0.0;
        world.update_from_vaicom(&capture);
        assert_eq!(
            overflow["flight_fields"],
            world.context_snapshot().observation_validity["flight_fields"]
        );
        capture.radios.pop();
        world.update_from_vaicom(&capture);
        assert_ne!(
            overflow["flight_fields"],
            world.context_snapshot().observation_validity["flight_fields"]
        );
    }

    #[test]
    fn transmission_updates_source_and_revision_before_first_panel_snapshot() {
        let mut model = WorldModel::default();
        model.update_from_transmission();

        assert!(model.comms.is_none());
        assert_eq!(model.revision, 1);
        let events = &model.sources[SOURCE_VAICOM_EVENTS];
        assert!(events.connected && !events.stale && events.last_seen_at.is_some());
        assert_eq!(events.epoch, 1);
        assert_eq!(
            events.stale_threshold,
            Some(Duration::from_secs(VAICOM_STALE_AFTER_SECS))
        );
    }

    #[test]
    fn world_model_defaults_are_sensible() {
        let model = WorldModel::default();
        assert!(model.comms.is_none());
        assert_eq!(model.active_tx, ActiveTx::None);
        assert_eq!(model.revision, 0);
        assert_eq!(model.snapshot_v2.derived.phase, FlightPhase::Startup);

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
        let snapshot = sample_snapshot();

        model.update_from_vaicom(&snapshot);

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

        model.update_from_telemetry(&HashMap::new());
        model.update_from_vaicom(&sample_snapshot());
        model.update_from_transmission();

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
    fn vaicom_sources_get_extended_stale_threshold() {
        let mut model = WorldModel::default();

        model.update_from_vaicom(&sample_snapshot());
        model.update_from_transmission();
        model.update_from_telemetry(&HashMap::new());

        let vaicom_state = model.sources.get(SOURCE_VAICOM_STATE).unwrap();
        assert_eq!(
            vaicom_state.stale_threshold,
            Some(Duration::from_secs(VAICOM_STALE_AFTER_SECS)),
        );

        let vaicom_events = model.sources.get(SOURCE_VAICOM_EVENTS).unwrap();
        assert_eq!(
            vaicom_events.stale_threshold,
            Some(Duration::from_secs(VAICOM_STALE_AFTER_SECS)),
        );

        // Streaming sources must keep the default (None => 2 s).
        let dcs_bios = model.sources.get(SOURCE_DCS_BIOS).unwrap();
        assert_eq!(dcs_bios.stale_threshold, None);

        let dcs_lua = model.sources.get(SOURCE_DCS_LUA).unwrap();
        assert_eq!(dcs_lua.stale_threshold, None);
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

        model.update_from_telemetry(&HashMap::new());
        assert_eq!(model.revision, 1);

        model.update_from_vaicom(&sample_snapshot());
        assert_eq!(model.revision, 2);

        model.update_from_transmission();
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

    fn f14_snapshot_with_device_ids() -> VaicomSnapshot {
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
    fn device_id_propagated_from_radio_info_to_comms_radio() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&f14_snapshot_with_device_ids());

        let comms = model.comms.as_ref().unwrap();
        assert_eq!(comms.radios[0].device_id, Some(2));
        assert_eq!(comms.radios[1].device_id, Some(3));
        assert_eq!(comms.radios[2].device_id, Some(4));
    }

    #[test]
    fn aircraft_definition_loaded_when_f14b_variant_in_chunk2() {
        let mut model = WorldModel::default();
        model.update_from_vaicom(&f14_snapshot_with_device_ids());

        assert!(model.aircraft_definition.is_some());
        assert_eq!(model.aircraft_definition.as_ref().unwrap().id, "F-14");
    }

    #[test]
    fn aircraft_definition_not_loaded_for_unknown_aircraft() {
        let mut model = WorldModel::default();
        let snapshot = VaicomSnapshot {
            aircraft_id: Some("FA-18C".to_string()),
            ..Default::default()
        };
        model.update_from_vaicom(&snapshot);

        assert!(model.aircraft_definition.is_none());
    }

    #[test]
    fn aircraft_definition_retained_when_chunk2_id_absent() {
        let mut model = WorldModel::default();
        // First update loads the definition
        model.update_from_vaicom(&f14_snapshot_with_device_ids());
        assert!(model.aircraft_definition.is_some());

        // Second update without id — definition should be retained
        model.update_from_vaicom(&sample_snapshot());
        assert!(model.aircraft_definition.is_some());
    }
}

#[cfg(test)]
mod gauge_tests;
