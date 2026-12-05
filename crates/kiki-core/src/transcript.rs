use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

pub mod radio;

pub const DEFAULT_TRANSCRIPT_CAPACITY: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptCategory {
    /// In-game radio message from VAICOM RadioEvent
    InGame,
    /// Rio voice orchestration transcript
    Rio,
    /// Local Vosk speech recognition result
    LocalRecognition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub text: String,
    pub speaker: Option<String>,
    pub category: TranscriptCategory,
    pub timestamp: u64,
    pub is_final: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub intent_id: Option<String>,
}

/// Ring buffer with bounded capacity. Evicts oldest entry on push when full.
#[derive(Debug, Clone, Serialize)]
pub struct TranscriptBuffer {
    entries: VecDeque<TranscriptEntry>,
    capacity: usize,
    #[serde(skip)]
    radio_references: VecDeque<Option<u64>>,
}

/// Ordered surviving slots with radio text held only by the bounded ledger.
#[derive(Debug, Clone)]
pub struct TranscriptRecovery {
    entries: Vec<RecoveryEntry>,
    capacity: usize,
}

#[derive(Debug, Clone)]
enum RecoveryEntry {
    Discussion(TranscriptEntry),
    Radio {
        sequence: u64,
        // Original compatibility fields, with text removed before archiving.
        metadata: TranscriptEntry,
    },
}

impl TranscriptRecovery {
    pub fn prune_radio(&mut self, ledger: &radio::RadioLedger, mission: &str) {
        self.entries.retain(|entry| match entry {
            RecoveryEntry::Discussion(_) => true,
            RecoveryEntry::Radio { sequence, .. } => {
                ledger.retained_text(mission, *sequence).is_some()
            }
        });
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn restore(self, ledger: &radio::RadioLedger, mission: &str) -> TranscriptBuffer {
        let mut buffer = TranscriptBuffer::new(self.capacity);
        for entry in self.entries {
            match entry {
                RecoveryEntry::Discussion(entry) => buffer.push(entry),
                RecoveryEntry::Radio {
                    sequence,
                    mut metadata,
                } => {
                    if let Some(text) = ledger.retained_text(mission, sequence) {
                        metadata.text = text.to_owned();
                        buffer.push_radio(metadata, sequence);
                    }
                }
            }
        }
        buffer
    }
}

impl TranscriptBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::with_capacity(capacity),
            capacity,
            radio_references: VecDeque::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, entry: TranscriptEntry) {
        self.push_referenced(entry, None);
    }

    /// Admit the compatibility entry paired with this exact ledger capture.
    pub fn push_radio(&mut self, entry: TranscriptEntry, capture_sequence: u64) {
        debug_assert_eq!(entry.category, TranscriptCategory::InGame);
        self.push_referenced(entry, Some(capture_sequence));
    }

    fn push_referenced(&mut self, entry: TranscriptEntry, reference: Option<u64>) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
            self.radio_references.pop_front();
        }
        self.entries.push_back(entry);
        self.radio_references.push_back(reference);
    }

    pub fn entries(&self) -> &VecDeque<TranscriptEntry> {
        &self.entries
    }

    pub fn recovery_snapshot(
        &self,
        ledger: &radio::RadioLedger,
        mission: &str,
    ) -> TranscriptRecovery {
        let entries = self
            .entries
            .iter()
            .zip(&self.radio_references)
            .filter_map(|(entry, reference)| {
                if entry.category != TranscriptCategory::InGame {
                    return Some(RecoveryEntry::Discussion(entry.clone()));
                }
                let sequence = (*reference)?;
                ledger.retained_text(mission, sequence)?;
                let mut metadata = entry.clone();
                metadata.text = String::new();
                Some(RecoveryEntry::Radio { sequence, metadata })
            })
            .collect();
        TranscriptRecovery {
            entries,
            capacity: self.capacity,
        }
    }

    pub fn filter_by_category(&self, category: &TranscriptCategory) -> Vec<&TranscriptEntry> {
        self.entries
            .iter()
            .filter(|e| &e.category == category)
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for TranscriptBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_TRANSCRIPT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_entry(text: &str, category: TranscriptCategory, timestamp: u64) -> TranscriptEntry {
        TranscriptEntry {
            text: text.to_string(),
            speaker: Some("Pilot".to_string()),
            category,
            timestamp,
            is_final: Some(true),
            confidence: None,
            recipient_class: None,
            session_id: None,
            intent_id: None,
        }
    }

    fn capture(ledger: &mut radio::RadioLedger, mission: Option<&str>, text: &str) -> u64 {
        ledger
            .capture(
                "core",
                radio::RadioCapture {
                    received_at_unix_ms: None,
                    game_time: None,
                    mission_id: mission.map(str::to_owned),
                    player_revision: None,
                    sender: radio::Communicator::vaicom(12),
                    receiver: radio::Communicator::vaicom(0),
                    upstream_event_id: None,
                    text: text.into(),
                },
            )
            .capture_sequence
    }

    #[test]
    fn recovery_preserves_equal_timestamp_interleaving_fields_clone_and_eviction() {
        let mut ledger = radio::RadioLedger::default();
        let mut buffer = TranscriptBuffer::new(3);
        let first = capture(&mut ledger, Some("mission"), "same text");
        let second = capture(&mut ledger, Some("mission"), "same text");
        let mut entry = make_entry("same text", TranscriptCategory::InGame, 7);
        entry.confidence = Some(0.75);
        entry.recipient_class = Some("tower".into());
        entry.session_id = Some("conversation".into());
        entry.intent_id = Some("intent".into());
        buffer.push_radio(entry.clone(), first);
        buffer.push(make_entry("Rio", TranscriptCategory::Rio, 7));
        entry.speaker = Some("34".into());
        buffer.push_radio(entry, second);
        let expected = serde_json::to_value(&buffer).unwrap();
        assert_eq!(expected.as_object().unwrap().len(), 2);
        for _ in 0..3 {
            let snapshot = buffer.clone().recovery_snapshot(&ledger, "mission");
            for slot in &snapshot.entries {
                if let RecoveryEntry::Radio { metadata, .. } = slot {
                    assert!(metadata.text.is_empty());
                }
            }
            buffer = snapshot.restore(&ledger, "mission");
            assert_eq!(serde_json::to_value(&buffer).unwrap(), expected);
        }
        buffer.push(make_entry("new Rio", TranscriptCategory::Rio, 0));
        let restored = buffer
            .recovery_snapshot(&ledger, "mission")
            .restore(&ledger, "mission");
        assert_eq!(restored.entries()[0].text, "Rio");
        assert_eq!(
            restored.radio_references,
            VecDeque::from([None, Some(second), None])
        );
    }

    #[test]
    fn recovery_drops_unavailable_radio_without_backfill_or_association_promotion() {
        let mut ledger = radio::RadioLedger::default();
        let mut buffer = TranscriptBuffer::new(5);
        let evicted_from_buffer = capture(&mut ledger, Some("mission"), "must not return");
        buffer.push_radio(
            make_entry("must not return", TranscriptCategory::InGame, 1),
            evicted_from_buffer,
        );
        let omitted = capture(&mut ledger, Some("mission"), &"x".repeat(5000));
        buffer.push_radio(
            make_entry("oversize", TranscriptCategory::InGame, 2),
            omitted,
        );
        let unknown = capture(&mut ledger, None, "unassociated");
        buffer.push_radio(
            make_entry("unassociated", TranscriptCategory::InGame, 3),
            unknown,
        );
        let other = capture(&mut ledger, Some("other"), "other mission");
        buffer.push_radio(
            make_entry("other mission", TranscriptCategory::InGame, 4),
            other,
        );
        buffer.push(make_entry("Rio", TranscriptCategory::Rio, 0));
        let last = capture(&mut ledger, Some("mission"), "surviving radio");
        buffer.push_radio(
            make_entry("surviving radio", TranscriptCategory::InGame, 0),
            last,
        );
        assert!(ledger
            .retained_text("mission", evicted_from_buffer)
            .is_some());
        let mut snapshot = buffer.recovery_snapshot(&ledger, "mission");
        let restored = snapshot.clone().restore(&ledger, "mission");
        assert_eq!(
            restored
                .entries()
                .iter()
                .map(|e| e.text.as_str())
                .collect::<Vec<_>>(),
            ["Rio", "surviving radio"]
        );
        // Evict every referenced radio while the manifest is archived.
        for _ in 0..500 {
            capture(&mut ledger, Some("other"), "new");
        }
        snapshot.prune_radio(&ledger, "mission");
        assert_eq!(snapshot.entries.len(), 1);
        let restored = snapshot.restore(&ledger, "mission");
        assert_eq!(restored.entries()[0].text, "Rio");
    }

    #[test]
    fn radio_only_recovery_and_zero_capacity_preserve_bounds() {
        let mut ledger = radio::RadioLedger::default();
        let sequence = capture(&mut ledger, Some("mission"), "radio");
        let mut buffer = TranscriptBuffer::new(1);
        buffer.push_radio(make_entry("radio", TranscriptCategory::InGame, 1), sequence);
        assert_eq!(
            buffer
                .recovery_snapshot(&ledger, "mission")
                .restore(&ledger, "mission")
                .len(),
            1
        );
        let mut zero = TranscriptBuffer::new(0);
        zero.push_radio(make_entry("radio", TranscriptCategory::InGame, 1), sequence);
        zero.push(make_entry("Rio", TranscriptCategory::Rio, 2));
        assert!(zero.entries.is_empty());
        assert!(zero.radio_references.is_empty());
    }

    #[test]
    fn empty_buffer_state() {
        let buf = TranscriptBuffer::new(10);
        assert!(buf.is_empty());
        assert_eq!(buf.len(), 0);
        assert!(buf.entries().is_empty());
    }

    #[test]
    fn push_and_retrieve_entries() {
        let mut buf = TranscriptBuffer::new(10);
        buf.push(make_entry("hello", TranscriptCategory::Rio, 1));
        buf.push(make_entry("tower", TranscriptCategory::InGame, 2));

        assert_eq!(buf.len(), 2);
        assert!(!buf.is_empty());
        assert_eq!(buf.entries()[0].text, "hello");
        assert_eq!(buf.entries()[1].text, "tower");
    }

    #[test]
    fn capacity_eviction_removes_oldest() {
        let mut buf = TranscriptBuffer::new(3);
        buf.push(make_entry("a", TranscriptCategory::InGame, 1));
        buf.push(make_entry("b", TranscriptCategory::InGame, 2));
        buf.push(make_entry("c", TranscriptCategory::InGame, 3));
        assert_eq!(buf.len(), 3);

        buf.push(make_entry("d", TranscriptCategory::InGame, 4));
        assert_eq!(buf.len(), 3);
        assert_eq!(buf.entries()[0].text, "b");
        assert_eq!(buf.entries()[1].text, "c");
        assert_eq!(buf.entries()[2].text, "d");
    }

    #[test]
    fn capacity_eviction_multiple_rounds() {
        let mut buf = TranscriptBuffer::new(2);
        for i in 0..10 {
            buf.push(make_entry(&format!("msg-{i}"), TranscriptCategory::Rio, i));
        }
        assert_eq!(buf.len(), 2);
        assert_eq!(buf.entries()[0].text, "msg-8");
        assert_eq!(buf.entries()[1].text, "msg-9");
    }

    #[test]
    fn filter_by_category_returns_matching_only() {
        let mut buf = TranscriptBuffer::new(10);
        buf.push(make_entry("radio 1", TranscriptCategory::InGame, 1));
        buf.push(make_entry("agent 1", TranscriptCategory::Rio, 2));
        buf.push(make_entry("radio 2", TranscriptCategory::InGame, 3));
        buf.push(make_entry("agent 2", TranscriptCategory::Rio, 4));

        let in_game = buf.filter_by_category(&TranscriptCategory::InGame);
        assert_eq!(in_game.len(), 2);
        assert_eq!(in_game[0].text, "radio 1");
        assert_eq!(in_game[1].text, "radio 2");

        let agent = buf.filter_by_category(&TranscriptCategory::Rio);
        assert_eq!(agent.len(), 2);
        assert_eq!(agent[0].text, "agent 1");
        assert_eq!(agent[1].text, "agent 2");
    }

    #[test]
    fn filter_by_category_empty_result() {
        let mut buf = TranscriptBuffer::new(10);
        buf.push(make_entry("radio", TranscriptCategory::InGame, 1));

        let agent = buf.filter_by_category(&TranscriptCategory::Rio);
        assert!(agent.is_empty());
    }

    #[test]
    fn ordering_is_preserved_insertion_order() {
        let mut buf = TranscriptBuffer::new(5);
        for i in 0..5 {
            buf.push(make_entry(
                &format!("msg-{i}"),
                TranscriptCategory::InGame,
                i,
            ));
        }

        let timestamps: Vec<u64> = buf.entries().iter().map(|e| e.timestamp).collect();
        assert_eq!(timestamps, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn default_uses_standard_capacity() {
        let buf = TranscriptBuffer::default();
        assert_eq!(buf.capacity, DEFAULT_TRANSCRIPT_CAPACITY);
        assert!(buf.is_empty());
    }

    #[test]
    fn serializes_to_json() {
        let mut buf = TranscriptBuffer::new(5);
        buf.push(TranscriptEntry {
            text: "Check in".to_string(),
            speaker: Some("Viper 1-1".to_string()),
            category: TranscriptCategory::InGame,
            timestamp: 1700000000,
            is_final: None,
            confidence: None,
            recipient_class: None,
            session_id: None,
            intent_id: None,
        });

        let json = serde_json::to_value(&buf).unwrap();
        let entries = json["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["category"], "in_game");
        assert_eq!(entries[0]["text"], "Check in");
        assert_eq!(entries[0]["speaker"], "Viper 1-1");
    }

    #[test]
    fn local_recognition_category_serializes_correctly() {
        let entry = TranscriptEntry {
            text: "gear down".to_string(),
            speaker: None,
            category: TranscriptCategory::LocalRecognition,
            timestamp: 1700000001,
            is_final: Some(true),
            confidence: None,
            recipient_class: None,
            session_id: None,
            intent_id: None,
        };
        let json = serde_json::to_value(&entry).unwrap();
        assert_eq!(json["category"], "local_recognition");
    }

    #[test]
    fn optional_fields_absent_from_json_when_none() {
        let entry = TranscriptEntry {
            text: "gear down".to_string(),
            speaker: None,
            category: TranscriptCategory::LocalRecognition,
            timestamp: 1700000002,
            is_final: Some(true),
            confidence: None,
            recipient_class: None,
            session_id: None,
            intent_id: None,
        };
        let json = serde_json::to_value(&entry).unwrap();
        assert!(!json.as_object().unwrap().contains_key("confidence"));
        assert!(!json.as_object().unwrap().contains_key("recipient_class"));
        assert!(!json.as_object().unwrap().contains_key("session_id"));
        assert!(!json.as_object().unwrap().contains_key("intent_id"));
    }

    #[test]
    fn optional_fields_present_in_json_when_set() {
        let entry = TranscriptEntry {
            text: "gear down".to_string(),
            speaker: None,
            category: TranscriptCategory::LocalRecognition,
            timestamp: 1700000003,
            is_final: Some(true),
            confidence: Some(0.95),
            recipient_class: Some("gear".to_string()),
            session_id: Some("sess-abc".to_string()),
            intent_id: Some("gear_down".to_string()),
        };
        let json = serde_json::to_value(&entry).unwrap();
        assert!((json["confidence"].as_f64().unwrap() - 0.95_f64).abs() < 1e-5);
        assert_eq!(json["recipient_class"], "gear");
        assert_eq!(json["session_id"], "sess-abc");
        assert_eq!(json["intent_id"], "gear_down");
    }

    #[test]
    fn filter_by_category_local_recognition() {
        let mut buf = TranscriptBuffer::new(10);
        buf.push(make_entry("radio", TranscriptCategory::InGame, 1));
        buf.push(make_entry(
            "recognized",
            TranscriptCategory::LocalRecognition,
            2,
        ));
        buf.push(make_entry(
            "another",
            TranscriptCategory::LocalRecognition,
            3,
        ));

        let local = buf.filter_by_category(&TranscriptCategory::LocalRecognition);
        assert_eq!(local.len(), 2);
        assert_eq!(local[0].text, "recognized");
        assert_eq!(local[1].text, "another");
    }

    #[test]
    fn backward_compat_existing_entries_deserialize() {
        // Entries without the new optional fields should still deserialize fine.
        let json = r#"{
            "text": "legacy entry",
            "speaker": null,
            "category": "in_game",
            "timestamp": 1700000000,
            "is_final": null
        }"#;
        let entry: TranscriptEntry = serde_json::from_str(json).unwrap();
        assert_eq!(entry.text, "legacy entry");
        assert_eq!(entry.category, TranscriptCategory::InGame);
        assert!(entry.confidence.is_none());
        assert!(entry.recipient_class.is_none());
        assert!(entry.session_id.is_none());
        assert!(entry.intent_id.is_none());
    }
}
