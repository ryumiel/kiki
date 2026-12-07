//! Instance-local captured text authority. Callers serialize capture, publication
//! and query under the WorldModel lock. No clock or identity comes from Rio.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::mission_context::Binding;

const MAX_RECORDS: usize = 500;
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_RECORD_BYTES: usize = 4096;
const MAX_CURSORS: usize = 128;
const CURSOR_LIFETIME_MS: u64 = 60_000;
pub const MAX_RESPONSE_BYTES: usize = 8192;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RadioReadError {
    #[error("invalid radio request")]
    InvalidRequest,
    #[error("mission binding changed")]
    BindingChanged,
    #[error("radio cursor expired")]
    CursorExpired,
}

impl RadioReadError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::BindingChanged => "binding_changed",
            Self::CursorExpired => "cursor_expired",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Communicator {
    pub communicator_id: Option<String>,
    pub label: Option<String>,
}

impl Communicator {
    /// Numeric VAICOM communicator IDs are not aircraft unit identities.
    pub fn vaicom(id: u64) -> Self {
        Self::from_producer("vaicom", id)
    }

    pub fn from_producer(producer: &str, id: u64) -> Self {
        Self {
            communicator_id: (id != 0).then(|| format!("{producer}:{id}")),
            label: None,
        }
    }

    fn bound(&mut self) {
        for value in [&mut self.communicator_id, &mut self.label] {
            if value
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 128)
            {
                *value = None;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioRecord {
    pub record_id: String,
    pub capture_sequence: u64,
    pub captured_mono_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_time: Option<crate::world_model_types::GameTime>,
    pub mission_id: Option<String>,
    pub association: String,
    pub sender: Communicator,
    pub receiver: Communicator,
    pub addressed_to: String,
    pub player_revision: Option<u64>,
    pub upstream_event_id: Option<String>,
    pub text: Option<String>,
    pub original_text_bytes: usize,
    pub text_state: String,
    pub audio_state: String,
    pub provenance: String,
}

/// Only capture-time evidence belongs here. In particular, never enrich this
/// input with the newest cockpit or with a guessed communicator/unit mapping.
pub struct RadioCapture {
    pub received_at_unix_ms: Option<u64>,
    pub game_time: Option<crate::world_model_types::GameTime>,
    pub mission_id: Option<String>,
    pub player_revision: Option<u64>,
    pub sender: Communicator,
    pub receiver: Communicator,
    pub upstream_event_id: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum RadioScope {
    Mission { mission_id: String },
    Current { current: bool },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioQuery {
    pub kind: String,
    pub scope: RadioScope,
    pub sender_id: Option<String>,
    pub receiver_id: Option<String>,
    pub after_sequence: Option<u64>,
    pub before_sequence: Option<u64>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioResume {
    pub core_instance_id: String,
    pub capture_sequence: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioSyncRequest {
    pub version: u8,
    pub binding: Binding,
    pub resume: Option<RadioResume>,
    pub cursor: Option<String>,
}

pub fn validate_sync_request(value: &serde_json::Value) -> bool {
    static SCHEMA: std::sync::LazyLock<jsonschema::JSONSchema> = std::sync::LazyLock::new(|| {
        let owner: serde_json::Value =
            serde_json::from_str(include_str!("../../../../contracts/context.schema.json"))
                .expect("context schema");
        jsonschema::JSONSchema::options()
            .should_validate_formats(true)
            .with_format("kiki-context-identifier", |s| !s.is_empty() && s.len() <= 128)
            .compile(&serde_json::json!({"$schema": owner["$schema"], "$defs": owner["$defs"], "$ref":"#/$defs/radioSyncRequest"}))
            .expect("radio sync schema")
    });
    SCHEMA.is_valid(value)
}

#[derive(Debug, Clone, Serialize)]
pub struct RadioPage {
    pub kind: &'static str,
    pub records: Vec<RadioRecord>,
    pub core_instance_id: String,
    pub high_watermark: u64,
    pub oldest_retained_sequence: Option<u64>,
    pub evaluated_mono_ms: u64,
    pub coverage: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RadioSyncResponse {
    pub version: u8,
    pub binding: Binding,
    pub status: String,
    pub error: Option<String>,
    pub data: Option<RadioPage>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Selection {
    History(RadioQuery),
    Replay(Option<RadioResume>),
}

#[derive(Debug, Clone)]
struct Cursor {
    token: String,
    binding: Binding,
    selection: Selection,
    high_watermark: u64,
    created_ms: u64,
    /// Only sequence identities, never a second retained copy of radio text.
    pending: Vec<u64>,
    coverage: Vec<String>,
}

#[derive(Debug)]
pub struct RadioLedger {
    started: Instant,
    sequence: u64,
    records: VecDeque<(RadioRecord, usize)>,
    bytes: usize,
    cursors: Mutex<VecDeque<Cursor>>,
    // Conservative instance-wide qualifications avoid an unbounded mission map.
    incomplete: bool,
    evicted: bool,
    oversize: bool,
}

impl Clone for RadioLedger {
    fn clone(&self) -> Self {
        Self {
            started: self.started,
            sequence: self.sequence,
            records: self.records.clone(),
            bytes: self.bytes,
            cursors: Mutex::new(self.cursors.lock().expect("radio cursors").clone()),
            incomplete: self.incomplete,
            evicted: self.evicted,
            oversize: self.oversize,
        }
    }
}

impl Default for RadioLedger {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            sequence: 0,
            records: VecDeque::new(),
            bytes: 0,
            cursors: Mutex::new(VecDeque::new()),
            incomplete: false,
            evicted: false,
            oversize: false,
        }
    }
}

impl RadioLedger {
    pub fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis())
            .expect("Core radio clock exhausted")
            .min(MAX_SAFE_INTEGER)
    }

    pub fn mark_incomplete(&mut self) -> bool {
        let changed = !self.incomplete;
        self.incomplete = true;
        changed
    }

    pub fn latest(&self) -> Option<&RadioRecord> {
        self.records.back().map(|(record, _)| record)
    }

    /// Resolve the newest retained captures associated with the requested mission.
    pub fn recent_for_mission(&self, mission_id: &str, limit: usize) -> Vec<&RadioRecord> {
        self.records
            .iter()
            .rev()
            .map(|(record, _)| record)
            .filter(|record| {
                record.association == "confirmed"
                    && record.mission_id.as_deref() == Some(mission_id)
            })
            .take(limit)
            .collect()
    }

    /// Resolve only an exact retained, mission-associated capture with text.
    pub fn retained_text(&self, mission: &str, sequence: u64) -> Option<&str> {
        self.records
            .iter()
            .map(|(record, _)| record)
            .find(|record| {
                record.capture_sequence == sequence
                    && record.association == "confirmed"
                    && record.mission_id.as_deref() == Some(mission)
            })?
            .text
            .as_deref()
    }

    pub fn capture(&mut self, instance: &str, mut input: RadioCapture) -> &RadioRecord {
        self.sequence = self
            .sequence
            .checked_add(1)
            .filter(|value| *value <= MAX_SAFE_INTEGER)
            .expect("Core radio sequence exhausted; restart Core");
        input.sender.bound();
        input.receiver.bound();
        input.upstream_event_id = input
            .upstream_event_id
            .filter(|id| !id.is_empty() && id.len() <= 128);
        let mut record = RadioRecord {
            record_id: format!("{instance}:{}", self.sequence),
            capture_sequence: self.sequence,
            captured_mono_ms: self.now_ms(),
            received_at_unix_ms: input.received_at_unix_ms,
            game_time: input.game_time,
            association: if input.mission_id.is_some() {
                "confirmed"
            } else {
                "unknown"
            }
            .into(),
            mission_id: input.mission_id,
            addressed_to: "unknown".into(),
            player_revision: input.player_revision,
            sender: input.sender,
            receiver: input.receiver,
            upstream_event_id: input.upstream_event_id,
            original_text_bytes: input.text.len(),
            text: Some(input.text),
            text_state: "captured_final".into(),
            audio_state: "not_observed".into(),
            provenance: "dcs_radio_text".into(),
        };
        let mut bytes = serialized_size(&record);
        if bytes > MAX_RECORD_BYTES {
            record.text = None;
            record.text_state = "omitted_oversize".into();
            self.oversize = true;
            bytes = serialized_size(&record);
        }
        assert!(bytes <= MAX_RECORD_BYTES, "bounded radio metadata");
        while self.records.len() >= MAX_RECORDS || self.bytes + bytes > MAX_BYTES {
            let (_, removed) = self.records.pop_front().expect("retained record");
            self.bytes -= removed;
            self.evicted = true;
        }
        self.bytes += bytes;
        self.records.push_back((record, bytes));
        self.latest().expect("new capture")
    }

    pub fn history(
        &self,
        binding: &Binding,
        mut query: RadioQuery,
        available: bool,
        now: u64,
    ) -> Result<RadioRead, RadioReadError> {
        let token = query.cursor.take();
        let selection = Selection::History(query.clone());
        let cursor = if let Some(token) = token {
            self.cursor(&token, binding, &selection, now)?
        } else {
            let mission = match &query.scope {
                RadioScope::Mission { mission_id } => mission_id.as_str(),
                RadioScope::Current { current: true } => binding
                    .mission_id
                    .as_deref()
                    .ok_or(RadioReadError::BindingChanged)?,
                _ => return Err(RadioReadError::InvalidRequest),
            };
            let pending = self
                .records
                .iter()
                .rev()
                .map(|(r, _)| r)
                .filter(|r| {
                    r.association == "confirmed"
                        && r.mission_id.as_deref() == Some(mission)
                        && query
                            .sender_id
                            .as_ref()
                            .is_none_or(|id| r.sender.communicator_id.as_ref() == Some(id))
                        && query
                            .receiver_id
                            .as_ref()
                            .is_none_or(|id| r.receiver.communicator_id.as_ref() == Some(id))
                        && query.after_sequence.is_none_or(|s| r.capture_sequence > s)
                        && query.before_sequence.is_none_or(|s| r.capture_sequence < s)
                })
                .map(|r| r.capture_sequence)
                .collect();
            Cursor {
                token: String::new(),
                binding: binding.clone(),
                selection,
                high_watermark: self.sequence,
                created_ms: now,
                pending,
                coverage: Vec::new(),
            }
        };
        self.read(cursor, available, now)
    }

    pub fn replay(
        &self,
        binding: &Binding,
        resume: Option<RadioResume>,
        token: Option<&str>,
        available: bool,
        now: u64,
    ) -> Result<RadioRead, RadioReadError> {
        let selection = Selection::Replay(resume.clone());
        let cursor = if let Some(token) = token {
            self.cursor(token, binding, &selection, now)?
        } else {
            let restarted = resume
                .as_ref()
                .is_some_and(|r| r.core_instance_id != binding.core_instance_id);
            let after = resume
                .as_ref()
                .filter(|_| !restarted)
                .map(|r| r.capture_sequence);
            if after.is_some_and(|s| s > self.sequence) {
                return Err(RadioReadError::InvalidRequest);
            }
            let mut pending: Vec<_> = self
                .records
                .iter()
                .map(|(r, _)| r)
                .filter(|r| {
                    r.association == "confirmed"
                        && r.mission_id == binding.mission_id
                        && after.is_none_or(|s| r.capture_sequence > s)
                })
                .map(|r| r.capture_sequence)
                .collect();
            let mut coverage = Vec::new();
            if restarted {
                coverage.extend(["core_restarted".into(), "replay_gap".into()]);
            }
            if after.is_some_and(|s| {
                self.records
                    .front()
                    .is_some_and(|(r, _)| s.saturating_add(1) < r.capture_sequence)
            }) {
                add_flag(&mut coverage, "replay_gap");
            }
            if after.is_none() && pending.len() > 100 {
                pending.drain(..pending.len() - 100);
                add_flag(&mut coverage, "replay_gap");
            }
            Cursor {
                token: String::new(),
                binding: binding.clone(),
                selection,
                high_watermark: self.sequence,
                created_ms: now,
                pending,
                coverage,
            }
        };
        self.read(cursor, available, now)
    }

    fn cursor(
        &self,
        token: &str,
        binding: &Binding,
        selection: &Selection,
        now: u64,
    ) -> Result<Cursor, RadioReadError> {
        let mut cursors = self.cursors.lock().expect("radio cursors");
        cursors.retain(|c| now.saturating_sub(c.created_ms) < CURSOR_LIFETIME_MS);
        let index = cursors
            .iter()
            .position(|c| c.token == token)
            .ok_or(RadioReadError::CursorExpired)?;
        let cursor = cursors.remove(index).expect("cursor index");
        cursors.push_back(cursor.clone()); // access promotes the handle in LRU order
        if &cursor.selection != selection {
            return Err(RadioReadError::InvalidRequest);
        }
        if !same_mission_fence(&cursor.binding, binding) {
            return Err(RadioReadError::BindingChanged);
        }
        Ok(cursor)
    }

    fn read(&self, cursor: Cursor, available: bool, now: u64) -> Result<RadioRead, RadioReadError> {
        let mut records = Vec::new();
        // Validate every still-needed identity, including records on later pages.
        for sequence in &cursor.pending {
            let record = self
                .records
                .iter()
                .find(|(r, _)| r.capture_sequence == *sequence)
                .map(|(r, _)| r)
                .ok_or(RadioReadError::CursorExpired)?;
            if records.len() < 10 {
                records.push(record.clone());
            }
        }
        let mut coverage = cursor.coverage.clone();
        for (condition, flag) in [
            (self.incomplete, "capture_incomplete"),
            (!available, "source_unavailable"),
            (self.evicted, "retention_evicted"),
            (self.oversize, "oversize_omitted"),
        ] {
            if condition {
                add_flag(&mut coverage, flag);
            }
        }
        Ok(RadioRead {
            page: RadioPage {
                kind: "radio",
                records,
                core_instance_id: cursor.binding.core_instance_id.clone(),
                high_watermark: cursor.high_watermark,
                oldest_retained_sequence: self.records.front().map(|(r, _)| r.capture_sequence),
                evaluated_mono_ms: now,
                coverage,
            },
            remaining: cursor.pending.len(),
            cursor,
        })
    }

    /// Called after the complete response envelope has been measured and whole
    /// records removed to fit. A retry of an old token keeps its immutable page.
    pub fn finish(&self, mut read: RadioRead) -> (RadioPage, Option<String>, usize) {
        let consumed = read.page.records.len();
        let omitted = read.remaining - consumed;
        let next = if omitted > 0 {
            assert!(consumed > 0, "one bounded record must fit response");
            read.cursor.pending.drain(..consumed);
            read.cursor.token = uuid::Uuid::new_v4().to_string();
            let token = read.cursor.token.clone();
            let mut cursors = self.cursors.lock().expect("radio cursors");
            cursors.retain(|c| {
                read.page.evaluated_mono_ms.saturating_sub(c.created_ms) < CURSOR_LIFETIME_MS
            });
            if cursors.len() >= MAX_CURSORS {
                cursors.pop_front();
            }
            cursors.push_back(read.cursor);
            Some(token)
        } else {
            None
        };
        (read.page, next, omitted)
    }
}

pub struct RadioRead {
    pub page: RadioPage,
    pub remaining: usize,
    cursor: Cursor,
}

pub fn same_mission_fence(a: &Binding, b: &Binding) -> bool {
    a.core_instance_id == b.core_instance_id
        && a.generation == b.generation
        && a.mission_id == b.mission_id
}

pub fn serialized_size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value)
        .expect("radio serialization")
        .len()
}

fn add_flag(flags: &mut Vec<String>, flag: &str) {
    if !flags.iter().any(|f| f == flag) {
        flags.push(flag.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> Binding {
        Binding {
            core_instance_id: uuid::Uuid::new_v4().to_string(),
            generation: 1,
            mission_id: Some("mission".into()),
            player_revision: 1,
        }
    }
    fn capture(ledger: &mut RadioLedger, binding: &Binding, text: &str) {
        ledger.capture(
            &binding.core_instance_id,
            RadioCapture {
                received_at_unix_ms: None,
                game_time: None,
                mission_id: binding.mission_id.clone(),
                player_revision: None,
                sender: Communicator::vaicom(12),
                receiver: Communicator::vaicom(0),
                upstream_event_id: Some("7".into()),
                text: text.into(),
            },
        );
    }
    fn query() -> RadioQuery {
        RadioQuery {
            kind: "radio".into(),
            scope: RadioScope::Current { current: true },
            sender_id: None,
            receiver_id: None,
            after_sequence: None,
            before_sequence: None,
            cursor: None,
        }
    }

    #[test]
    fn current_mission_window_retains_several_new_entries_and_excludes_other_missions() {
        let mut ledger = RadioLedger::default();
        let current = binding();
        capture(&mut ledger, &current, "first");
        capture(&mut ledger, &current, "second");
        let mut other = current.clone();
        other.mission_id = Some("other mission".into());
        capture(&mut ledger, &other, "later outside this mission");
        let window = ledger.recent_for_mission("mission", 2);
        assert_eq!(
            window
                .iter()
                .flat_map(|record| record.text.as_deref())
                .collect::<Vec<_>>(),
            ["second", "first"]
        );
        assert_ne!(window[0].record_id, window[1].record_id);
    }

    #[test]
    fn distinct_captures_share_upstream_id_without_merging_and_unknown_ids_stay_null() {
        let mut ledger = RadioLedger::default();
        let b = binding();
        capture(&mut ledger, &b, "same");
        capture(&mut ledger, &b, "same");
        let read = ledger.history(&b, query(), true, 1).unwrap();
        assert_eq!(read.page.records.len(), 2);
        assert_ne!(
            read.page.records[0].record_id,
            read.page.records[1].record_id
        );
        assert_eq!(
            read.page.records[0].upstream_event_id,
            read.page.records[1].upstream_event_id
        );
        let record = &read.page.records[0];
        assert_eq!(record.sender.communicator_id.as_deref(), Some("vaicom:12"));
        assert_eq!(record.receiver.communicator_id, None);
        assert_eq!(record.player_revision, None);
        assert_eq!(record.addressed_to, "unknown");
        assert_eq!(record.audio_state, "not_observed");
    }

    #[test]
    fn actual_serialized_utf8_and_escape_size_controls_omission_not_text_truncation() {
        let mut ledger = RadioLedger::default();
        let b = binding();
        let text = "\u{0000}é".repeat(600);
        capture(&mut ledger, &b, &text);
        let record = ledger.latest().unwrap();
        assert_eq!(record.original_text_bytes, text.len());
        assert_eq!(record.text, None);
        assert_eq!(record.text_state, "omitted_oversize");
        assert!(serialized_size(record) <= MAX_RECORD_BYTES);
        assert!(ledger
            .retained_text("mission", record.capture_sequence)
            .is_none());
        let mut c = Communicator {
            communicator_id: Some("界".repeat(43)),
            label: Some("é".repeat(65)),
        };
        c.bound();
        assert_eq!(c.label, None);
        assert_eq!(c.communicator_id, None);
    }

    #[test]
    fn eviction_is_global_across_missions_and_record_bytes_are_bounded() {
        let mut ledger = RadioLedger::default();
        let mut b = binding();
        for i in 0..550 {
            b.mission_id = Some(format!("mission-{}", i % 2));
            capture(&mut ledger, &b, &"x".repeat(3400));
        }
        assert_eq!(ledger.records.len(), MAX_RECORDS);
        assert!(ledger.bytes <= MAX_BYTES);
        assert_eq!(ledger.records.front().unwrap().0.capture_sequence, 51);
        assert!(ledger.evicted);
    }

    #[test]
    fn history_pins_filters_watermark_and_survives_player_changes() {
        let mut ledger = RadioLedger::default();
        let mut b = binding();
        for i in 0..25 {
            capture(&mut ledger, &b, &format!("{i}"));
        }
        let read = ledger.history(&b, query(), true, 1).unwrap();
        assert_eq!(read.page.records[0].capture_sequence, 25);
        let (_, token, omitted) = ledger.finish(read);
        assert_eq!(omitted, 15);
        capture(&mut ledger, &b, "newer");
        b.player_revision += 1;
        let mut q = query();
        q.cursor = token.clone();
        let read = ledger.history(&b, q.clone(), true, 2).unwrap();
        assert_eq!(read.page.high_watermark, 25);
        assert_eq!(read.page.records[0].capture_sequence, 15);
        q.sender_id = Some("vaicom:99".into());
        assert_eq!(
            ledger.history(&b, q, true, 2).err(),
            Some(RadioReadError::InvalidRequest)
        );
        let mut q = query();
        q.cursor = token;
        b.generation += 1;
        assert_eq!(
            ledger.history(&b, q, true, 2).err(),
            Some(RadioReadError::BindingChanged)
        );
    }

    #[test]
    fn expired_tampered_and_evicted_needed_pages_fail_closed() {
        let mut ledger = RadioLedger::default();
        let b = binding();
        for _ in 0..25 {
            capture(&mut ledger, &b, "radio");
        }
        let read = ledger.history(&b, query(), true, 0).unwrap();
        let (_, token, _) = ledger.finish(read);
        let mut q = query();
        q.cursor = token;
        assert_eq!(
            ledger.history(&b, q.clone(), true, 60_000).err(),
            Some(RadioReadError::CursorExpired)
        );
        q.cursor = Some("client-edited-offset".into());
        assert_eq!(
            ledger.history(&b, q, true, 1).err(),
            Some(RadioReadError::CursorExpired)
        );
        let read = ledger.history(&b, query(), true, 60_001).unwrap();
        let (_, token, _) = ledger.finish(read);
        let mut q = query();
        q.cursor = token;
        for _ in 0..500 {
            capture(&mut ledger, &b, "evict");
        }
        assert_eq!(
            ledger.history(&b, q, true, 60_002).err(),
            Some(RadioReadError::CursorExpired)
        );
    }

    #[test]
    fn cold_replay_is_newest_hundred_in_ascending_order_and_live_overlap_is_by_record_id() {
        let mut ledger = RadioLedger::default();
        let b = binding();
        for _ in 0..125 {
            capture(&mut ledger, &b, "same upstream id");
        }
        let mut seen = Vec::new();
        let mut token = None;
        loop {
            let read = ledger.replay(&b, None, token.as_deref(), true, 1).unwrap();
            assert_eq!(read.page.high_watermark, 125);
            assert!(read.page.coverage.iter().any(|f| f == "replay_gap"));
            seen.extend(read.page.records.iter().map(|r| r.record_id.clone()));
            let (_, next, _) = ledger.finish(read);
            token = next;
            if token.is_none() {
                break;
            }
        }
        assert_eq!(seen.len(), 100);
        assert_eq!(seen.first().unwrap(), &format!("{}:26", b.core_instance_id));
        assert_eq!(seen.last().unwrap(), &ledger.latest().unwrap().record_id);
        let mut overlap = seen.clone();
        overlap.push(ledger.latest().unwrap().record_id.clone());
        overlap.sort();
        overlap.dedup();
        assert_eq!(overlap.len(), 100);
        let resume = Some(RadioResume {
            core_instance_id: "different-core".into(),
            capture_sequence: MAX_SAFE_INTEGER,
        });
        let read = ledger.replay(&b, resume, None, true, 1).unwrap();
        assert!(read.page.coverage.iter().any(|f| f == "core_restarted"));
        assert_eq!(read.page.records[0].capture_sequence, 26);
    }

    #[test]
    fn historical_scope_qualifies_source_loss_and_never_reassigns_unknown_captures() {
        let mut ledger = RadioLedger::default();
        let mut b = binding();
        capture(&mut ledger, &b, "observed session");
        b.mission_id = None;
        capture(&mut ledger, &b, "unknown");
        ledger.mark_incomplete();
        let mut q = query();
        q.scope = RadioScope::Mission {
            mission_id: "mission".into(),
        };
        let read = ledger.history(&b, q, false, 1).unwrap();
        assert_eq!(read.page.records.len(), 1);
        assert!(read.page.coverage.iter().any(|f| f == "source_unavailable"));
        assert!(read.page.coverage.iter().any(|f| f == "capture_incomplete"));
        assert_eq!(
            ledger.history(&b, query(), false, 1).err(),
            Some(RadioReadError::BindingChanged)
        );
    }

    #[test]
    fn cursor_handles_use_lru_and_never_extend_original_lifetime() {
        let mut ledger = RadioLedger::default();
        let b = binding();
        for _ in 0..20 {
            capture(&mut ledger, &b, "radio");
        }
        let mut tokens = Vec::new();
        for _ in 0..128 {
            let read = ledger.history(&b, query(), true, 0).unwrap();
            tokens.push(ledger.finish(read).1.unwrap());
        }
        let mut q = query();
        q.cursor = Some(tokens[0].clone());
        ledger.history(&b, q.clone(), true, 1).unwrap();
        let read = ledger.history(&b, query(), true, 1).unwrap();
        ledger.finish(read);
        assert_eq!(ledger.cursors.lock().unwrap().len(), 128);
        let mut evicted = query();
        evicted.cursor = Some(tokens[1].clone());
        assert_eq!(
            ledger.history(&b, evicted, true, 2).err(),
            Some(RadioReadError::CursorExpired)
        );
        assert!(ledger.history(&b, q.clone(), true, 59_999).is_ok());
        assert_eq!(
            ledger.history(&b, q, true, 60_000).err(),
            Some(RadioReadError::CursorExpired)
        );
    }
}
