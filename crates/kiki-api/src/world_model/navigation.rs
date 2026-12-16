use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use kiki_core::mission_context::QueryResult;
use kiki_core::navigation::{relative_geometry, Reference, ReferencePublication, ReferenceSource};
use serde_json::json;

use super::{PlayerInfo, WorldModel};

const REFERENCE_MAX_AGE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, Default)]
pub struct QueryNavigationEvidence {
    pub verified_empty: bool,
    pub expired: bool,
    pub truncated_current: bool,
}

#[derive(Debug, Clone)]
struct SourceSnapshot {
    publication: ReferencePublication,
    registration: String,
    player_revision: u64,
    active: bool,
    observed: Instant,
}

fn reference_current_at(entry: &SourceSnapshot, now: Instant) -> bool {
    now.saturating_duration_since(entry.observed) < REFERENCE_MAX_AGE
}

#[derive(Debug, Clone, Default)]
pub(super) struct NavigationState {
    sources: HashMap<ReferenceSource, SourceSnapshot>,
    // Only a complete publication can retire an incarnation.
    members: HashMap<ReferenceSource, HashMap<String, u64>>,
    next_incarnation: u64,
    interruptions: HashMap<ReferenceSource, u64>,
    slot: Option<(u64, String)>,
    slot_player_revision: Option<u64>,
    mission_content: Option<String>,
    registrations: HashSet<String>,
}

impl WorldModel {
    pub(super) fn pilot_alert_references(
        &self,
        gs: Option<f64>,
    ) -> (Vec<kiki_core::mission_context::PilotAlertDestination>, u64) {
        use kiki_core::mission_context::PilotAlertDestination;
        let ownship = self
            .ownship_source_current()
            .then_some(self.snapshot_v2.lua.ownship_position)
            .flatten();
        let sources = [
            ReferenceSource::OwnshipRoute,
            ReferenceSource::TerrainAirfield,
        ];
        let mut destinations = Vec::new();
        let mut omitted = 0_u64;
        // Reserve space for all seven steering slots and the selected TACAN channel.
        let mut encoded_bytes = 1024_usize;
        let mut rows = Vec::new();
        for source in sources {
            let entry = self
                .current_navigation_source(source)
                .filter(|entry| entry.publication.available);
            if let Some(entry) = entry {
                omitted = omitted.saturating_add(entry.publication.omitted_count);
                rows.push((source, entry.publication.references.iter()));
            }
        }
        // Alternate source families so a long route cannot starve airfields.
        loop {
            let mut seen = false;
            for (source, iter) in &mut rows {
                let Some(point) = iter.next() else { continue };
                seen = true;
                let item = PilotAlertDestination {
                    id: point.id.clone(),
                    label: point.label.clone(),
                    eta_minutes: None,
                };
                let Some(cost) = serde_json::to_vec(&item).ok().map(|bytes| bytes.len() + 32)
                else {
                    omitted = omitted.saturating_add(1);
                    continue;
                };
                if encoded_bytes + cost > 40 * 1024 {
                    omitted = omitted.saturating_add(1);
                    continue;
                }
                encoded_bytes += cost;
                let reference = Reference {
                    point: point.clone(),
                    provenance: *source,
                    reference_revision: self.context.lifecycle.reference_revision,
                };
                let distance = ownship
                    .and_then(|position| relative_geometry(position, &reference, "current"))
                    .map(|value| value.distance_nm);
                let mut item = item;
                item.eta_minutes = distance
                    .zip(gs)
                    .map(|(distance, gs)| distance / gs * 60.0)
                    .filter(|value| value.is_finite());
                destinations.push(item);
            }
            if !seen {
                break;
            }
        }
        (destinations, omitted)
    }

    fn current_navigation_source(&self, source: ReferenceSource) -> Option<&SourceSnapshot> {
        self.eligible_navigation_source(source)
            .filter(|entry| reference_current_at(entry, Instant::now()))
    }

    fn eligible_navigation_source(&self, source: ReferenceSource) -> Option<&SourceSnapshot> {
        self.navigation.sources.get(&source).filter(|entry| {
            self.context.observation_is_current()
                && entry.active
                && entry.player_revision == self.context.lifecycle.player_revision
                && (source == ReferenceSource::TerrainAirfield
                    || self.navigation.slot_player_revision
                        == Some(self.context.lifecycle.player_revision))
        })
    }

    pub(super) fn navigation_source_eligible(&self, id: &str) -> bool {
        [
            ReferenceSource::OwnshipRoute,
            ReferenceSource::OwnCoalitionBullseye,
            ReferenceSource::TerrainAirfield,
        ]
        .into_iter()
        .find(|source| source.id() == id)
        .and_then(|source| self.eligible_navigation_source(source))
        .is_some_and(|entry| entry.publication.available)
    }

    pub(super) fn navigation_source_statuses(
        &self,
    ) -> Vec<kiki_core::mission_context::ContextSource> {
        [
            ReferenceSource::OwnshipRoute,
            ReferenceSource::OwnCoalitionBullseye,
            ReferenceSource::TerrainAirfield,
        ]
        .into_iter()
        .map(|source| {
            let current = self
                .current_navigation_source(source)
                .is_some_and(|entry| entry.publication.available);
            kiki_core::mission_context::ContextSource {
                source_id: source.id().into(),
                connected: current,
                stale: !current,
            }
        })
        .collect()
    }

    pub fn replace_navigation_registrations(&mut self, registrations: Vec<String>) {
        self.navigation.registrations = registrations.into_iter().collect();
        for source in self.navigation.sources.values_mut() {
            source.active &= self.navigation.registrations.contains(&source.registration);
        }
    }

    pub fn issue_navigation_registration(&mut self, registration: String) {
        self.navigation.registrations.insert(registration);
    }
    pub(super) fn qualify_reference_mission_content(&mut self, mission: &super::MissionContext) {
        // Retain comparison identity across temporary projection withdrawal. A
        // seat recovery must not treat cleared briefing text as a route edit.
        let content = serde_json::to_string(mission).ok();
        if self.navigation.mission_content.is_some() && self.navigation.mission_content != content {
            self.context.lifecycle.reference_revision += 1;
        }
        self.navigation.mission_content = content;
    }

    pub(super) fn qualify_navigation_slot(&mut self, player: &PlayerInfo) {
        let slot = player
            .unit_id
            .filter(|id| *id != 0)
            .zip(player.coalition.clone().filter(|side| !side.is_empty()));
        if self.navigation.slot.is_some() && self.navigation.slot != slot {
            self.navigation
                .sources
                .retain(|source, _| *source == ReferenceSource::TerrainAirfield);
            self.context.lifecycle.reference_revision += 1;
        }
        self.navigation.slot_player_revision = slot
            .as_ref()
            .map(|_| self.context.lifecycle.player_revision);
        self.navigation.slot = slot;
    }

    pub(super) fn withdraw_navigation(&mut self, mission_changed: bool) {
        if mission_changed {
            self.navigation = Default::default();
        } else {
            self.navigation.slot_player_revision = None;
            for source in self.navigation.sources.values_mut() {
                source.active = false;
            }
        }
    }

    pub fn revoke_navigation_registration(&mut self, registration: &str) -> bool {
        self.navigation.registrations.remove(registration);
        let mut changed = false;
        for source in self.navigation.sources.values_mut() {
            if source.registration == registration && source.active {
                source.active = false;
                changed = true;
            }
        }
        if changed {
            self.bump_revision();
        }
        changed
    }

    /// Caller admits the issued producer tuple and current player capture under
    /// the same publication lock. Each source is a complete independent snapshot.
    pub fn update_navigation_references(
        &mut self,
        mut publication: ReferencePublication,
        registration: &str,
    ) -> bool {
        if !self.producer_context_enabled
            || !self.context.player_available()
            || !publication.valid()
            || !self.navigation.registrations.contains(registration)
        {
            return false;
        }
        publication.references.sort_by(|a, b| a.id.cmp(&b.id));
        publication.limitations.sort();
        publication.limitations.dedup();
        let previous = self.navigation.sources.get(&publication.source);
        if previous.is_none_or(|old| old.publication != publication) {
            self.context.lifecycle.reference_revision += 1;
        }
        if previous.is_some_and(|old| {
            !old.active
                || old.registration != registration
                || old.observed.elapsed() >= REFERENCE_MAX_AGE
        }) {
            *self
                .source_continuity
                .entry(publication.source.id().into())
                .or_default() += 1;
        }
        let observed = Instant::now();
        self.sampling_started.get_or_insert(observed);
        if complete(&publication) {
            let members = self
                .navigation
                .members
                .entry(publication.source)
                .or_default();
            members.retain(|id, _| {
                publication
                    .references
                    .binary_search_by(|r| r.id.cmp(id))
                    .is_ok()
            });
            for point in &publication.references {
                members.entry(point.id.clone()).or_insert_with(|| {
                    self.navigation.next_incarnation += 1;
                    self.navigation.next_incarnation
                });
            }
        } else if previous.is_some_and(|entry| complete(&entry.publication)) {
            *self
                .navigation
                .interruptions
                .entry(publication.source)
                .or_default() += 1;
        }
        self.navigation.sources.insert(
            publication.source,
            SourceSnapshot {
                publication,
                registration: registration.into(),
                player_revision: self.context.lifecycle.player_revision,
                active: true,
                observed,
            },
        );
        self.bump_revision();
        true
    }

    pub(super) fn reference_members(
        &self,
        source: ReferenceSource,
    ) -> Option<(&HashMap<String, u64>, Instant, u64)> {
        let entry = self.current_navigation_source(source)?;
        let generation = self
            .source_continuity
            .get(source.id())
            .copied()
            .unwrap_or_default()
            + self
                .navigation
                .interruptions
                .get(&source)
                .copied()
                .unwrap_or_default();
        complete(&entry.publication).then_some((
            self.navigation.members.get(&source)?,
            entry.observed,
            generation,
        ))
    }

    /// Called only after the handler validates mission/player Binding while
    /// holding the WorldModel read lock. No I/O or action dispatch occurs here.
    pub fn navigation_query(&self, select: &str, ids: &[String], call_id: String) -> QueryResult {
        self.navigation_query_qualified(select, ids, call_id).0
    }

    pub fn navigation_query_qualified(
        &self,
        select: &str,
        ids: &[String],
        call_id: String,
    ) -> (QueryResult, QueryNavigationEvidence) {
        let snapshot = self.context_snapshot();
        let mut result = QueryResult {
            version: 1,
            call_id,
            binding: snapshot.binding,
            observation_id: snapshot.observation_id,
            status: "ok".into(),
            error: None,
            data: Some(json!({"kind":"navigation", "ownship":null,"references":[],"geometry":[]})),
            limitations: Vec::new(),
            omitted_count: 0,
            next_cursor: None,
        };
        let mut references = Vec::new();
        let mut unavailable = false;
        let mut evidence = QueryNavigationEvidence::default();
        let mut all_current = true;
        let mut matched_ids = 0;
        let evaluated_at = Instant::now();
        for source in [
            ReferenceSource::OwnshipRoute,
            ReferenceSource::OwnCoalitionBullseye,
            ReferenceSource::TerrainAirfield,
        ] {
            let selected_family =
                ids.is_empty() || ids.iter().any(|id| id.starts_with(source.prefix()));
            if !selected_family {
                continue;
            }
            matched_ids += ids
                .iter()
                .filter(|id| id.starts_with(source.prefix()))
                .count();
            let entry = self.eligible_navigation_source(source);
            let current = entry.filter(|entry| reference_current_at(entry, evaluated_at));
            all_current &= current.is_some_and(|entry| {
                entry.publication.available && entry.publication.omitted_count == 0
            });
            if current.is_none() {
                evidence.expired |= entry.is_some_and(|entry| {
                    entry.publication.available
                        && (entry.publication.omitted_count == 0
                            || entry
                                .publication
                                .references
                                .iter()
                                .any(|row| ids.is_empty() || ids.contains(&row.id)))
                });
            }
            let Some(entry) = current else {
                unavailable = true;
                result.limitations.push(format!(
                    "{} source unavailable or awaiting current slot qualification",
                    source.prefix()
                ));
                continue;
            };
            unavailable |= !entry.publication.available;
            result
                .limitations
                .extend(entry.publication.limitations.iter().cloned());
            if !entry.publication.available {
                result
                    .limitations
                    .push(format!("{} source unavailable", source.prefix()));
            }
            result.omitted_count = result
                .omitted_count
                .saturating_add(entry.publication.omitted_count)
                .min(9_007_199_254_740_991);
            references.extend(
                entry
                    .publication
                    .references
                    .iter()
                    .filter(|row| ids.is_empty() || ids.contains(&row.id))
                    .cloned()
                    .map(|point| Reference {
                        point,
                        provenance: source,
                        reference_revision: self.context.lifecycle.reference_revision,
                    }),
            );
        }
        references.sort_by(|a, b| a.point.id.cmp(&b.point.id));
        if !ids.is_empty()
            && ids
                .iter()
                .any(|id| !references.iter().any(|row| row.point.id == *id))
        {
            result
                .limitations
                .push("Some requested references are missing or unavailable".into());
        }
        let (ownship_data, ownship_expired) = self.ownship_context_qualified();
        let ownship = ownship_data["ownship"]["position"]
            .is_object()
            .then_some(self.snapshot_v2.lua.ownship_position)
            .flatten();
        if select == "relative_geometry" {
            evidence.expired |= ownship_expired;
            if let Some(data) = &mut result.data {
                data["ownship"] = ownship_data["ownship"].clone();
            }
            if ownship.is_none() {
                result
                    .limitations
                    .push("Fresh ownship position required for relative geometry".into());
            }
        }
        // Eight whole limitations fit even for escaped UTF-8/control characters.
        // Reserve the last entry for an explicit limitation omission notice.
        result.limitations.sort();
        result.limitations.dedup();
        if result.limitations.len() > 8 {
            result.limitations.truncate(7);
            result
                .limitations
                .push("Additional navigation limitations omitted".into());
        }
        let total = references.len();
        for (index, reference) in references.iter().enumerate() {
            if index >= 16 {
                result.omitted_count += (total - index) as u64;
                break;
            }
            let Some(data) = &mut result.data else {
                break;
            };
            if let Some(rows) = data["references"].as_array_mut() {
                rows.push(json!(reference));
            }
            if select == "relative_geometry" {
                if let Some(geometry) = ownship.and_then(|position| {
                    relative_geometry(position, reference, self.ownship_observation_id.as_deref()?)
                }) {
                    if let Some(rows) = data["geometry"].as_array_mut() {
                        rows.push(json!(geometry));
                    }
                }
            }
            // Reserve enough digits for the final bounded omitted count. Check
            // actual serialized bytes so multibyte and escaped text are covered.
            if serde_json::to_vec(&result).map_or(true, |bytes| bytes.len() > 8170) {
                if let Some(data) = &mut result.data {
                    if let Some(rows) = data["references"].as_array_mut() {
                        rows.pop();
                    }
                    if let Some(rows) = data["geometry"].as_array_mut() {
                        rows.pop();
                    }
                }
                result.omitted_count += (total - index) as u64;
                break;
            }
        }
        result.omitted_count = result.omitted_count.min(9_007_199_254_740_991);
        evidence.verified_empty = all_current
            && (ids.is_empty() || matched_ids == ids.len())
            && references.is_empty()
            && result.omitted_count == 0;
        let rows = result
            .data
            .as_ref()
            .map_or(0, |data| data["references"].as_array().map_or(0, Vec::len));
        evidence.truncated_current =
            !references.is_empty() && rows == 0 && result.omitted_count > 0;
        result.status = if (select == "relative_geometry" && ownship.is_none())
            || (rows == 0 && unavailable && result.omitted_count == 0)
        {
            "unavailable"
        } else if rows == 0 && result.omitted_count == 0 {
            "no_match"
        } else if unavailable || result.omitted_count > 0 || !result.limitations.is_empty() {
            "partial"
        } else {
            "ok"
        }
        .into();
        (result, evidence)
    }
}

fn complete(publication: &ReferencePublication) -> bool {
    publication.available
        && publication.omitted_count == 0
        && publication
            .references
            .iter()
            .all(|p| !p.label.trim().is_empty() && !p.label.contains('\0') && !p.id.contains('\0'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::context_v2::{LuaSnapshot, OwnshipPosition};

    fn publication(count: usize) -> ReferencePublication {
        ReferencePublication::decode(json!({
            "source":"ownship_route", "available":true, "omitted_count":0, "limitations":[],
            "references":(0..count).map(|index| json!({
                "id":format!("route:{index:03}"),"label":format!("WAY PT {index}"),
                "kind":"waypoint","meaning":"planned_location",
                "position":{"latitude_deg":0.0,"longitude_deg":1.0,"altitude_m":null}
            })).collect::<Vec<_>>()
        }))
        .unwrap()
    }

    fn model() -> WorldModel {
        let mut model = WorldModel {
            producer_context_enabled: true,
            ..Default::default()
        };
        model.replace_navigation_registrations(
            [
                "registration",
                "pilot-registration",
                "rio-registration",
                "new-registration",
                "replacement",
            ]
            .map(str::to_owned)
            .to_vec(),
        );
        model.context.active("mission", Some("pilot"));
        model.qualify_navigation_slot(&PlayerInfo {
            unit_id: Some(42),
            coalition: Some("BLUE".into()),
            ..Default::default()
        });
        model
    }

    fn rows(result: &QueryResult) -> usize {
        result.data.as_ref().unwrap()["references"]
            .as_array()
            .unwrap()
            .len()
    }

    #[test]
    fn selected_expiry_requires_available_evidence_for_the_requested_id() {
        let mut model = model();
        let ids = vec!["route:000".to_string()];
        assert!(
            !model
                .navigation_query_qualified("references", &ids, "q".into())
                .1
                .expired
        );
        assert!(model.update_navigation_references(publication(1), "registration"));
        let source = model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap();
        source.observed = Instant::now() - Duration::from_secs(2);
        assert!(reference_current_at(
            source,
            source.observed + REFERENCE_MAX_AGE - Duration::from_nanos(1)
        ));
        assert!(!reference_current_at(
            source,
            source.observed + REFERENCE_MAX_AGE
        ));
        assert!(
            !model
                .navigation_query_qualified("references", &ids, "q".into())
                .1
                .expired
        );
        model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap()
            .observed = Instant::now() - REFERENCE_MAX_AGE;
        let (_, evidence) = model.navigation_query_qualified("references", &ids, "q".into());
        assert!(evidence.expired);
        assert!(!evidence.verified_empty);
        assert!(!evidence.truncated_current);
        let source = model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap();
        source.publication.omitted_count = 1;
        let missing = vec!["route:missing".into()];
        assert!(
            !model
                .navigation_query_qualified("references", &missing, "q".into())
                .1
                .expired
        );
        assert!(
            model
                .navigation_query_qualified("references", &ids, "q".into())
                .1
                .expired
        );
        assert!(
            !model
                .navigation_query_qualified("references", &["airfield:1".into()], "q".into())
                .1
                .expired
        );
        model.revoke_navigation_registration("registration");
        assert!(
            !model
                .navigation_query_qualified("references", &ids, "q".into())
                .1
                .expired
        );
    }

    #[test]
    fn player_withdrawal_retires_expired_reference_evidence() {
        let mut model = model();
        assert!(model.update_navigation_references(publication(1), "registration"));
        model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap()
            .observed = Instant::now() - REFERENCE_MAX_AGE;
        let ids = ["route:000".into()];
        assert!(
            model
                .navigation_query_qualified("references", &ids, "q".into())
                .1
                .expired
        );
        let expired_token = model.context_snapshot().observation_validity["ownship_route"].clone();
        model.context.player_changed(None);
        model.withdraw_context(false);
        assert!(
            !model
                .navigation_query_qualified("references", &ids, "q".into())
                .1
                .expired
        );
        assert_ne!(
            expired_token,
            model.context_snapshot().observation_validity["ownship_route"]
        );
    }

    #[test]
    fn incomplete_empty_family_does_not_hide_another_selected_expiry() {
        let mut model = model();
        assert!(model.update_navigation_references(publication(1), "registration"));
        model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap()
            .observed = Instant::now() - REFERENCE_MAX_AGE;
        let terrain = ReferencePublication::decode(json!({
            "source":"terrain_airfield", "available":true,
            "omitted_count":1, "limitations":[], "references":[]
        }))
        .unwrap();
        assert!(model.update_navigation_references(terrain, "registration"));
        let (page, evidence) = model.navigation_query_qualified(
            "references",
            &["route:000".into(), "airfield:missing".into()],
            "q".into(),
        );
        assert!(evidence.expired);
        assert!(!evidence.verified_empty);
        assert!(!evidence.truncated_current);
        assert!(page.data.unwrap()["references"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(page.omitted_count, 1);
    }

    #[test]
    fn identical_reference_refresh_preserves_only_continuous_source_proofs() {
        let mut model = model();
        let token = |model: &WorldModel| {
            model.context_snapshot().observation_validity["ownship_route"].clone()
        };
        assert!(model.update_navigation_references(publication(1), "registration"));
        let original = token(&model);
        let content_revision = model.context.lifecycle.reference_revision;
        assert!(model.update_navigation_references(publication(1), "registration"));
        assert_eq!(token(&model), original);

        model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap()
            .observed -= REFERENCE_MAX_AGE;
        // Recovery can arrive before a client sees the expiry.
        assert!(model.update_navigation_references(publication(1), "registration"));
        let recovered = token(&model);
        assert_ne!(recovered, original);
        assert!(model.update_navigation_references(publication(1), "replacement"));
        let replaced = token(&model);
        assert_ne!(replaced, recovered);
        assert!(model.revoke_navigation_registration("replacement"));
        model.issue_navigation_registration("replacement".into());
        assert!(model.update_navigation_references(publication(1), "replacement"));
        assert_ne!(token(&model), replaced);
        assert_eq!(model.context.lifecycle.reference_revision, content_revision);
    }

    #[test]
    fn alternate_eta_tracks_groundspeed_and_keeps_both_reference_families() {
        use kiki_core::navigation::{ReferenceKind, ReferenceMeaning};
        let mut model = model();
        model.update_from_associated_lua(&LuaSnapshot {
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 0.0,
                longitude_deg: 0.0,
                altitude_m: None,
            }),
            ..Default::default()
        });
        let mut route = publication(100);
        for item in &mut route.references {
            item.label = "\u{0001}".repeat(100);
        }
        assert!(model.update_navigation_references(route, "registration"));
        let mut alternate = publication(1);
        alternate.source = ReferenceSource::TerrainAirfield;
        alternate.references[0].id = "airfield:alternate".into();
        alternate.references[0].label = "Alternate".into();
        alternate.references[0].kind = ReferenceKind::Airfield;
        alternate.references[0].meaning = ReferenceMeaning::FixedReference;
        alternate.references[0].position.longitude_deg = 0.5;
        assert!(model.update_navigation_references(alternate, "registration"));
        let (slow, omitted) = model.pilot_alert_references(Some(240.0));
        let (fast, _) = model.pilot_alert_references(Some(400.0));
        let eta = |rows: &[kiki_core::mission_context::PilotAlertDestination]| {
            rows.iter()
                .find(|row| row.id == "airfield:alternate")
                .unwrap()
                .eta_minutes
                .unwrap()
        };
        assert!(eta(&slow) > 5.0);
        assert!(eta(&fast) < 5.0);
        assert!(omitted > 0);
        assert!(serde_json::to_vec(&slow).unwrap().len() <= 40 * 1024);
        model
            .sources
            .get_mut(kiki_core::world_model_types::SOURCE_DCS_LUA)
            .unwrap()
            .stale = true;
        let (stale, _) = model.pilot_alert_references(Some(400.0));
        assert!(stale
            .iter()
            .find(|row| row.id == "airfield:alternate")
            .unwrap()
            .eta_minutes
            .is_none());
    }

    #[test]
    fn pilot_alert_fuel_and_warnings_distinguish_unknown_from_empty() {
        use kiki_core::context_v2::ControlValue;
        let mut model = model();
        model.update_from_associated_lua(&LuaSnapshot {
            fuel_internal_kg: Some(1000.0),
            fuel_external_kg: Some(0.0),
            ..Default::default()
        });
        assert!((model.pilot_alert_observation().fuel_lb.unwrap() - 2204.6226).abs() < 0.001);
        assert!(model.pilot_alert_observation().warning_states.is_none());
        model.touch_source(kiki_core::world_model_types::SOURCE_DCS_BIOS);
        let names = [
            "PLT_MASTER_CAUTION",
            "PLT_WARN_BINGO",
            "PLT_WARN_LFUELLOW",
            "PLT_WARN_HYDPRESS",
        ];
        let values = names
            .iter()
            .map(|name| ((*name).to_string(), ControlValue::Bool(false)))
            .collect::<std::collections::HashMap<_, _>>();
        model.snapshot_v2.bios.extend(values.clone());
        let controls = names
            .iter()
            .map(|name| (*name).to_string())
            .collect::<Vec<_>>();
        model.observe_f14_bios(
            &values,
            &controls,
            super::super::observations::ObservationTime::now(),
        );
        let baseline = model.pilot_alert_observation().warning_states.unwrap();
        assert_eq!(baseline.get("PLT_WARN_HYDPRESS"), Some(&false));
        assert_eq!(baseline.get("PLT_WARN_LFUELLOW"), Some(&false));
        let values = std::collections::HashMap::from([(
            "PLT_WARN_LFUELLOW".to_string(),
            ControlValue::Bool(true),
        )]);
        model.observe_f14_bios(
            &values,
            &["PLT_WARN_LFUELLOW".into()],
            super::super::observations::ObservationTime::now(),
        );
        let changed = model.pilot_alert_observation().warning_states.unwrap();
        assert_eq!(changed.get("PLT_WARN_LFUELLOW"), Some(&true));
        assert_eq!(changed.get("PLT_WARN_HYDPRESS"), Some(&false));
        model
            .sources
            .get_mut(kiki_core::world_model_types::SOURCE_DCS_LUA)
            .unwrap()
            .stale = true;
        assert!(model.pilot_alert_observation().fuel_lb.is_none());
    }

    #[test]
    fn partial_membership_breaks_evidence_without_retiring_the_target() {
        let mut world = model();
        let read = |world: &WorldModel| {
            let samples = world.condition_samples();
            samples
                .destinations
                .into_iter()
                .find(|d| d.id == "route:001")
        };
        assert!(world.update_navigation_references(publication(2), "registration"));
        let first = read(&world).unwrap();
        let mut partial = publication(1);
        partial.omitted_count = 1;
        assert!(world.update_navigation_references(partial, "registration"));
        assert!(world.condition_samples().complete_families.is_empty());
        assert!(read(&world).is_none());
        assert!(world.update_navigation_references(publication(2), "registration"));
        let recovered = read(&world).unwrap();
        assert_eq!(first.incarnation, recovered.incarnation);
        assert_ne!(first.generation, recovered.generation);
        assert!(world.update_navigation_references(publication(1), "registration"));
        assert!(world.update_navigation_references(publication(2), "registration"));
        assert_ne!(first.incarnation, read(&world).unwrap().incarnation);
    }

    #[test]
    fn ordinary_full_reference_families_fit_alert_projection() {
        use kiki_core::navigation::{ReferenceKind, ReferenceMeaning};
        let mut model = model();
        assert!(model.update_navigation_references(publication(128), "registration"));
        let mut airfields = publication(128);
        airfields.source = ReferenceSource::TerrainAirfield;
        for (index, item) in airfields.references.iter_mut().enumerate() {
            item.id = format!("airfield:{index}");
            item.label = format!("Airfield {index}");
            item.kind = ReferenceKind::Airfield;
            item.meaning = ReferenceMeaning::FixedReference;
        }
        assert!(model.update_navigation_references(airfields, "registration"));
        let (destinations, omitted) = model.pilot_alert_references(None);
        assert_eq!(destinations.len(), 256);
        assert_eq!(omitted, 0);
        assert!(serde_json::to_vec(&model.context_snapshot()).unwrap().len() < 64 * 1024);
    }

    #[test]
    fn seat_recovery_keeps_revision_but_slot_coalition_change_withdraws_route() {
        let mut model = model();
        let data = publication(1);
        model.update_navigation_references(data.clone(), "pilot-registration");
        let revision = model.context.lifecycle.reference_revision;
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            1
        );
        model.context.player_changed(Some("rio"));
        model.withdraw_context(false);
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            0
        );
        model.qualify_navigation_slot(&PlayerInfo {
            unit_id: Some(42),
            coalition: Some("BLUE".into()),
            ..Default::default()
        });
        model.update_navigation_references(data.clone(), "rio-registration");
        assert_eq!(model.context.lifecycle.reference_revision, revision);
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            1
        );
        model.context.player_changed(Some("different-slot"));
        model.withdraw_context(false);
        // A new current route can race ahead of the panel slot evidence. It is
        // hidden until qualification and discarded if the slot differs.
        model.update_navigation_references(data, "new-registration");
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            0
        );
        model.qualify_navigation_slot(&PlayerInfo {
            unit_id: Some(43),
            coalition: Some("RED".into()),
            ..Default::default()
        });
        assert!(model.context.lifecycle.reference_revision > revision);
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            0
        );
    }

    #[test]
    fn unavailable_source_revocation_expiry_and_recovery_never_restore_old_authority() {
        let mut model = model();
        let data = publication(1);
        model.update_navigation_references(data.clone(), "registration");
        model.revoke_navigation_registration("registration");
        assert!(!model.update_navigation_references(data.clone(), "registration"));
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            0
        );
        model.update_navigation_references(data.clone(), "replacement");
        model
            .navigation
            .sources
            .get_mut(&ReferenceSource::OwnshipRoute)
            .unwrap()
            .observed -= Duration::from_secs(4);
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            0
        );
        model.update_navigation_references(data, "replacement");
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            1
        );
        model.context.end("mission");
        model.withdraw_context(true);
        assert_eq!(
            rows(&model.navigation_query("references", &[], "q".into())),
            0
        );
    }

    #[test]
    fn result_caps_count_whole_escaped_rows_and_geometry_uses_actual_ownship_observation() {
        let mut model = model();
        let mut data = publication(24);
        for row in &mut data.references {
            row.label = "\u{0001}".repeat(128);
        }
        model.update_navigation_references(data, "registration");
        let result = model.navigation_query("references", &[], "q".into());
        assert!(rows(&result) <= 16);
        assert_eq!(rows(&result) as u64 + result.omitted_count, 24);
        assert!(serde_json::to_vec(&result).unwrap().len() <= 8192);
        let owner: serde_json::Value =
            serde_json::from_str(include_str!("../../../../contracts/context.schema.json"))
                .unwrap();
        let validator = jsonschema::JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".into(),
                serde_json::from_str(include_str!(
                    "../../../../contracts/cockpit-catalog.schema.json"
                ))
                .unwrap(),
            )
            .compile(&json!({"$defs":owner["$defs"],"$ref":"#/$defs/queryResult"}))
            .unwrap();
        assert!(validator.is_valid(&serde_json::to_value(&result).unwrap()));
        let no_position =
            model.navigation_query("relative_geometry", &["route:000".into()], "q".into());
        assert_eq!(no_position.status, "unavailable");
        assert!(no_position.data.unwrap()["geometry"]
            .as_array()
            .unwrap()
            .is_empty());
        model.update_from_associated_lua(&LuaSnapshot {
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 0.0,
                longitude_deg: 0.0,
                altitude_m: None,
            }),
            ..Default::default()
        });
        let ownship_observation = model.ownship_observation_id.clone().unwrap();
        model.update_navigation_references(publication(1), "registration");
        let result = model.navigation_query("relative_geometry", &["route:000".into()], "q".into());
        assert_ne!(result.observation_id, ownship_observation);
        let data = result.data.unwrap();
        assert_eq!(
            data["geometry"][0]["ownship_observation_id"],
            ownship_observation
        );
        assert_eq!(data["geometry"][0]["initial_bearing_true_deg"], 90.0);
    }

    #[test]
    fn byte_budget_omitting_every_match_is_partial_instead_of_no_match() {
        let mut model = model();
        let mut data = publication(1);
        data.references[0].id = format!("route:{}", "\u{0001}".repeat(122));
        data.references[0].label = "\u{0001}".repeat(128);
        data.limitations = (0..8)
            .map(|index| format!("{}{index}", "\u{0001}".repeat(127)))
            .collect();
        let id = data.references[0].id.clone();
        assert!(model.update_navigation_references(data, "registration"));
        let result = model.navigation_query(
            "references",
            std::slice::from_ref(&id),
            "\u{0001}".repeat(128),
        );
        assert_eq!(rows(&result), 0);
        assert_eq!(result.status, "partial");
        assert_eq!(result.omitted_count, 1);
        assert!(serde_json::to_vec(&result).unwrap().len() <= 8192);
        model.update_from_associated_lua(&LuaSnapshot {
            ownship_position: Some(OwnshipPosition {
                latitude_deg: 0.0,
                longitude_deg: 0.0,
                altitude_m: None,
            }),
            ..Default::default()
        });
        let (geometry, evidence) = model.navigation_query_qualified(
            "relative_geometry",
            std::slice::from_ref(&id),
            "\u{0001}".repeat(128),
        );
        assert_eq!(rows(&geometry), 0);
        assert_eq!(geometry.omitted_count, 1);
        assert_eq!(geometry.status, "partial");
        assert!(geometry.data.as_ref().unwrap()["ownship"]["position"].is_object());
        assert!(!evidence.verified_empty);
        assert!(evidence.truncated_current);
        let legacy = model.navigation_query("relative_geometry", &[id], "\u{0001}".repeat(128));
        assert_eq!(
            serde_json::to_value(geometry).unwrap(),
            serde_json::to_value(legacy).unwrap()
        );
    }
}
