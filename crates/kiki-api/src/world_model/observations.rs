//! Core-observed receipts and path boundaries. All state belongs to one Core run.
use std::collections::{BTreeMap, VecDeque};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use kiki_core::bios_receipts::{AddressRange, BiosReceipts};
use kiki_core::sequence_gaps::{GapChange, GapStatus, SequenceGaps};
use kiki_core::world_model_types::GameTime;
use serde::Serialize;

#[derive(Clone, Copy, Debug)]
pub struct ObservationTime {
    pub wall: SystemTime,
    pub instant: Instant,
}

impl ObservationTime {
    pub fn now() -> Self {
        Self {
            wall: SystemTime::now(),
            instant: Instant::now(),
        }
    }

    pub fn unix_ms(self) -> u64 {
        self.wall
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}

#[derive(Clone, Debug, Serialize)]
struct Receipt {
    #[serde(skip)]
    instant: Instant,
    received_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    game_time: Option<GameTime>,
}

#[derive(Clone, Debug, Serialize)]
struct GapEvent {
    observed_at_ms: u64,
    #[serde(flatten)]
    change: GapChange,
}

#[derive(Clone, Debug, Serialize)]
struct Session {
    registration: String,
    mission: Option<String>,
    ready_at_ms: u64,
    last: BTreeMap<String, Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bios_observed_ranges: Option<BiosReceipts>,
    incomplete_frames: u64,
    missing_chunks: u64,
    #[serde(skip)]
    frame: Option<(u64, u8)>,
    #[serde(rename = "pending_ranges", serialize_with = "pending_ranges")]
    sequences: SequenceGaps,
    confirmed_missing_sequences: u64,
    gaps: VecDeque<GapEvent>,
    omitted_gap_events: u64,
    interrupted_at_ms: Option<u64>,
    recovered_at_ms: Option<u64>,
    interruption_duration_ms: Option<u64>,
    #[serde(skip)]
    stopped: Option<Instant>,
}

fn pending_ranges<S: serde::Serializer>(
    gaps: &SequenceGaps,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    gaps.pending_ranges().serialize(serializer)
}

impl Session {
    fn abandon_frame(&mut self) {
        if let Some((_, received)) = self.frame.take() {
            self.incomplete_frames += 1;
            self.missing_chunks += u64::from(11u8.saturating_sub(received));
        }
    }

    fn finish(&mut self, at: ObservationTime) {
        self.abandon_frame();
        let changes = self.sequences.close();
        self.record_gaps(changes, at);
    }

    fn record_gaps(&mut self, changes: Vec<GapChange>, at: ObservationTime) {
        for change in changes {
            if change.status == GapStatus::Confirmed {
                self.confirmed_missing_sequences += change.last - change.first + 1;
            }
            if self.gaps.len() == 128 {
                self.gaps.pop_front();
                self.omitted_gap_events += 1;
            }
            self.gaps.push_back(GapEvent {
                observed_at_ms: at.unix_ms(),
                change,
            });
        }
    }
}

#[derive(Clone, Default, Debug, Serialize)]
struct Path {
    current: Option<Session>,
    history: VecDeque<Session>,
    omitted_sessions: u64,
}

#[derive(Clone, Default, Debug, Serialize)]
#[serde(transparent)]
pub struct ObservationLedger {
    paths: BTreeMap<String, Path>,
    #[serde(skip)]
    revision: u64,
}

impl ObservationLedger {
    /// Changes published by the desktop DCS observation projection.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes when a receiver session or recorded sequence gap changes.
    pub(super) fn validity_marker(&self, source: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        if let Some(path) = self.paths.get(source) {
            path.omitted_sessions.hash(&mut hash);
            path.history.len().hash(&mut hash);
            if let Some(session) = &path.current {
                session.registration.hash(&mut hash);
                session.ready_at_ms.hash(&mut hash);
                session.stopped.is_some().hash(&mut hash);
                session.omitted_gap_events.hash(&mut hash);
                session.gaps.len().hash(&mut hash);
                session.incomplete_frames.hash(&mut hash);
                session.missing_chunks.hash(&mut hash);
            }
        }
        hash.finish()
    }

    pub(super) fn reference_instant(&self, source: &str, wall_ms: u64) -> Option<Instant> {
        let receipt = self
            .paths
            .get(source)?
            .current
            .as_ref()?
            .last
            .get("reference")?;
        (receipt.received_at_ms == wall_ms).then_some(receipt.instant)
    }

    pub fn registration(&self, source: &str) -> Option<&str> {
        self.paths
            .get(source)?
            .current
            .as_ref()
            .filter(|s| s.stopped.is_none())
            .map(|s| s.registration.as_str())
    }

    pub(super) fn matches_session(
        &self,
        source: &str,
        registration: &str,
        mission: Option<&str>,
    ) -> bool {
        self.paths
            .get(source)
            .and_then(|path| path.current.as_ref())
            .is_some_and(|s| {
                s.stopped.is_none()
                    && s.registration == registration
                    && s.mission.as_deref() == mission
            })
    }

    pub(super) fn set_bios_receipts(&mut self, receiver: &str, receipts: BiosReceipts) {
        if let Some(session) = self.active(super::SOURCE_DCS_BIOS, receiver) {
            session.bios_observed_ranges = Some(receipts);
        }
    }

    pub(super) fn bios_ranges(&self, mission: Option<&str>) -> &[AddressRange] {
        self.paths
            .get(super::SOURCE_DCS_BIOS)
            .and_then(|path| path.current.as_ref())
            .filter(|s| s.stopped.is_none() && s.mission.as_deref() == mission)
            .and_then(|s| s.bios_observed_ranges.as_ref())
            .map_or(&[], |receipts| receipts.ranges())
    }

    pub fn ready(
        &mut self,
        source: &str,
        registration: &str,
        mission: Option<&str>,
        at: ObservationTime,
    ) {
        if self.matches_session(source, registration, mission) {
            return;
        }
        self.revision += 1;
        let path = self.paths.entry(source.into()).or_default();
        if let Some(mut prior) = path.current.take() {
            if let Some(stopped) = prior.stopped {
                prior.recovered_at_ms = Some(at.unix_ms());
                prior.interruption_duration_ms =
                    Some(at.instant.saturating_duration_since(stopped).as_millis() as u64);
            } else {
                prior.finish(at);
            }
            if path.history.len() == 16 {
                path.history.pop_front();
                path.omitted_sessions += 1;
            }
            path.history.push_back(prior);
        }
        path.current = Some(Session {
            registration: registration.into(),
            mission: mission.map(str::to_owned),
            ready_at_ms: at.unix_ms(),
            last: BTreeMap::new(),
            bios_observed_ranges: None,
            incomplete_frames: 0,
            missing_chunks: 0,
            frame: None,
            sequences: Default::default(),
            confirmed_missing_sequences: 0,
            gaps: Default::default(),
            omitted_gap_events: 0,
            interrupted_at_ms: None,
            recovered_at_ms: None,
            interruption_duration_ms: None,
            stopped: None,
        });
    }

    pub fn close(&mut self, source: &str, at: ObservationTime) {
        if let Some(session) = self
            .paths
            .get_mut(source)
            .and_then(|p| p.current.as_mut())
            .filter(|s| s.stopped.is_none())
        {
            session.finish(at);
            session.interrupted_at_ms = Some(at.unix_ms());
            session.stopped = Some(at.instant);
            self.revision += 1;
        }
    }

    fn active(&mut self, source: &str, registration: &str) -> Option<&mut Session> {
        self.paths
            .get_mut(source)?
            .current
            .as_mut()
            .filter(|s| s.stopped.is_none() && s.registration == registration)
    }

    pub fn abandon_frame(&mut self, source: &str) {
        if let Some(s) = self.paths.get_mut(source).and_then(|p| p.current.as_mut()) {
            if s.frame.is_some() {
                s.abandon_frame();
                self.revision += 1;
            }
        }
    }

    pub fn sequence(
        &mut self,
        source: &str,
        registration: &str,
        sequence: u64,
        at: ObservationTime,
    ) {
        if let Some(s) = self.active(source, registration) {
            let changes = s.sequences.observe(sequence);
            if !changes.is_empty() {
                s.record_gaps(changes, at);
                self.revision += 1;
            }
        }
    }

    pub fn receive(
        &mut self,
        source: &str,
        registration: &str,
        kind: &str,
        game_time: Option<GameTime>,
        at: ObservationTime,
    ) {
        if let Some(s) = self.active(source, registration) {
            s.last.insert(
                kind.into(),
                Receipt {
                    instant: at.instant,
                    received_at_ms: at.unix_ms(),
                    game_time,
                },
            );
            self.revision += 1;
        }
    }

    pub fn chunk(&mut self, source: &str, registration: &str, first_sequence: u64, complete: bool) {
        if let Some(s) = self.active(source, registration) {
            if s.frame
                .as_ref()
                .is_some_and(|(first, _)| *first != first_sequence)
            {
                s.abandon_frame();
            }
            if complete {
                s.frame = None;
            } else {
                let (_, received) = s.frame.get_or_insert((first_sequence, 0));
                *received += 1;
            }
        }
    }

    /// Keep the frequently published dashboard independent of retained history size.
    pub fn current(&self) -> serde_json::Value {
        self.paths
            .iter()
            .filter_map(|(source, path)| {
                let s = path.current.as_ref()?;
                Some((
                    source.clone(),
                    serde_json::json!({
                        "registration": s.registration, "mission": s.mission,
                        "last": s.last, "interrupted_at_ms": s.interrupted_at_ms,
                        "pending_missing_sequences": s.sequences.pending_ranges().iter().map(|(first, last)| last - first + 1).sum::<u64>(),
                        "confirmed_missing_sequences": s.confirmed_missing_sequences,
                        "incomplete_frames": s.incomplete_frames, "missing_chunks": s.missing_chunks
                    }),
                ))
            })
            .collect::<serde_json::Map<_, _>>()
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn projection_revision_tracks_receipts_readiness_and_gap_only_changes() {
        let mut ledger = ObservationLedger::default();
        let at = ObservationTime::now();
        ledger.ready("panel", "r", Some("m"), at);
        let ready = ledger.revision();
        assert!(ready > 0);
        ledger.ready("panel", "r", Some("m"), at);
        ledger.receive("panel", "obsolete", "chunk", None, at);
        assert_eq!(ledger.revision(), ready);
        ledger.sequence("panel", "r", 1, at);
        ledger.receive("panel", "r", "chunk", None, at);
        let chunk = ledger.revision();
        assert!(chunk > ready);
        ledger.sequence("panel", "r", 3, at);
        let gap = ledger.revision();
        assert!(gap > chunk);
        ledger.sequence("panel", "r", 2, at);
        let resolved = ledger.revision();
        assert!(resolved > gap);
        ledger.close("panel", at);
        assert!(ledger.revision() > resolved);
    }

    #[test]
    fn session_replay_keeps_independent_receipts_and_measures_recovery_on_core_clock() {
        let mut ledger = ObservationLedger::default();
        let t = ObservationTime::now();
        let later = ObservationTime {
            wall: t.wall - Duration::from_secs(2),
            instant: t.instant + Duration::from_secs(10),
        };
        let game = Some(GameTime {
            elapsed_s: 2.0,
            mission_start_s: Some(86399.0),
        });
        ledger.ready("radio", "r", Some("M"), t);
        for sequence in [41, 44, 43] {
            ledger.sequence("radio", "r", sequence, t);
            ledger.receive("radio", "r", "radio", game, t);
        }
        ledger.close("radio", t);
        ledger.ready("panel", "p", Some("M"), t);
        for _ in 0..10 {
            ledger.chunk("panel", "p", 1, false);
        }
        ledger.chunk("panel", "p", 12, false);
        ledger.receive("panel", "p", "chunk", game, later);
        let current = ledger.current();
        assert_eq!(current["panel"]["incomplete_frames"], 1);
        assert_eq!(current["panel"]["missing_chunks"], 1);
        assert!(current["panel"]["last"].get("frame").is_none());
        assert_eq!(current["radio"]["interrupted_at_ms"], t.unix_ms());
        ledger.ready("radio", "r2", Some("M2"), later);
        ledger.receive("radio", "r", "radio", None, later);
        let data = serde_json::to_value(&ledger).unwrap();
        assert_eq!(data["radio"]["current"]["last"], json!({}));
        let prior = &data["radio"]["history"][0];
        assert_eq!(prior["mission"], "M");
        assert_eq!(prior["interruption_duration_ms"], 10000);
        assert_eq!(prior["last"]["radio"]["game_time"]["elapsed_s"], 2.0);
        let changes = prior["gaps"].as_array().unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[2]["status"], "confirmed");
        assert_eq!(changes[2]["first"], 42);
        assert_eq!(changes[2]["last"], 42);
        assert_eq!(ObservationLedger::default().current(), json!({}));
    }
}
