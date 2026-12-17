use std::time::{Duration, Instant};

use crate::error::DcsError;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::Sender;

use crate::vaicom::chunks::{
    Chunk10Payload, Chunk11Payload, Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload,
    Chunk5Payload, Chunk6Payload, Chunk7Payload, Chunk8Payload, Chunk9Payload,
};
use crate::vaicom::jester::JesterState;
use crate::vaicom::protocol::StateChunk;
use crate::vaicom::{MissionLifecycleEvent, VaicomStateUpdate};
use log::{debug, info, warn};

/// Timeout in seconds after which VAICOM state is considered stale.
pub const STALE_TIMEOUT_SECS: u64 = 2;

/// Complete VAICOM state assembled from chunks 1-11.
/// Note: VAICOM sends chunks 1-11 (not 12). Chunk 11 marks the end of a state broadcast.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaicomState {
    pub chunk1: Option<Chunk1Payload>,
    pub chunk2: Option<Chunk2Payload>,
    pub chunk3: Option<Chunk3Payload>,
    pub chunk4: Option<Chunk4Payload>,
    pub chunk5: Option<Chunk5Payload>,
    pub chunk6: Option<Chunk6Payload>,
    pub chunk7: Option<Chunk7Payload>,
    pub chunk8: Option<Chunk8Payload>,
    pub chunk9: Option<Chunk9Payload>,
    pub chunk10: Option<Chunk10Payload>,
    pub chunk11: Option<Chunk11Payload>,
    #[serde(skip)]
    pub last_update: Option<Instant>,
}

impl VaicomState {
    /// The associated panel counts all candidates before its per-category caps.
    pub fn roster_count(&self) -> Option<usize> {
        let last = self.chunk8.as_ref()?;
        let chunks = [
            self.chunk4.as_ref()?.availablerecipients.as_ref()?,
            self.chunk5.as_ref()?.availablerecipients.as_ref()?,
            self.chunk6.as_ref()?.availablerecipients.as_ref()?,
            self.chunk7.as_ref()?.availablerecipients.as_ref()?,
            last.availablerecipients.as_ref()?,
        ];
        let count = chunks
            .iter()
            .flat_map(|c| c.values())
            .map(Vec::len)
            .sum::<usize>();
        last.roster_count.filter(|n| *n == count)
    }

    /// Convenience: Get theatre from chunk1
    pub fn theatre(&self) -> Option<&str> {
        self.chunk1.as_ref().and_then(|c| c.theatre.as_deref())
    }

    /// Convenience: Get player callsign from chunk2
    pub fn player_callsign(&self) -> Option<&str> {
        self.chunk2
            .as_ref()
            .and_then(|c| c.playercallsign.as_deref())
    }

    /// Convenience: Get mission title from chunk3
    pub fn mission_title(&self) -> Option<&str> {
        self.chunk3.as_ref().and_then(|c| c.missiontitle.as_deref())
    }

    /// Convenience: Check if player is airborne from chunk2
    pub fn is_airborne(&self) -> Option<bool> {
        self.chunk2.as_ref().and_then(|c| c.airborne)
    }

    pub fn is_stale(&self) -> bool {
        match self.last_update {
            Some(t) => t.elapsed() > Duration::from_secs(STALE_TIMEOUT_SECS),
            None => true,
        }
    }

    pub fn is_fresh(&self) -> bool {
        !self.is_stale()
    }

    /// Get Jester state from Chunk10 (F-14 only)
    pub fn jester_state(&self) -> Option<JesterState> {
        self.chunk10
            .as_ref()
            .filter(|c| c.riostate.is_some())
            .map(JesterState::from_chunk10)
    }

    /// Check if current aircraft is F-14.
    ///
    /// Uses the aircraft definition's variants list for exact (case-insensitive) matching.
    /// Logs a warning if the ID looks F-14-like but doesn't match any known variant,
    /// to catch future DCS variants that need to be added to `definition.json`.
    pub fn is_f14(&self) -> bool {
        let id = match self.chunk2.as_ref().and_then(|c| c.id.as_ref()) {
            Some(id) => id,
            None => return false,
        };
        if let Some(def) = kiki_core::aircraft::AircraftDefinition::load(id) {
            def.id == "F-14"
        } else {
            let lower = id.to_lowercase();
            if lower.contains("f-14") || lower.contains("f14") {
                warn!(
                    "Aircraft ID '{}' looks like F-14 but is not in the known variants list — \
                     update contracts/aircraft/f-14/definition.json if this is a valid F-14 variant",
                    id
                );
            }
            false
        }
    }

    /// Check if Jester is available
    pub fn has_jester(&self) -> bool {
        self.is_f14() && self.jester_state().is_some()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MissionIdentity {
    pub id: Option<String>,
    pub playerunitid: Option<u64>,
    pub missiontitle: Option<String>,
    pub easycomms: Option<bool>,
}

impl From<&VaicomState> for MissionIdentity {
    fn from(state: &VaicomState) -> Self {
        MissionIdentity {
            id: state.chunk2.as_ref().and_then(|chunk| chunk.id.clone()),
            playerunitid: state.chunk2.as_ref().and_then(|chunk| chunk.playerunitid),
            missiontitle: state
                .chunk3
                .as_ref()
                .and_then(|chunk| chunk.missiontitle.clone()),
            easycomms: state.chunk1.as_ref().and_then(|chunk| chunk.easycomms),
        }
    }
}

pub fn detect_new_mission(prev: Option<&MissionIdentity>, current: &VaicomState) -> bool {
    let current_identity = MissionIdentity::from(current);

    match prev {
        None => true,
        Some(prev_identity) => {
            prev_identity.id != current_identity.id
                || prev_identity.playerunitid != current_identity.playerunitid
                || prev_identity.missiontitle != current_identity.missiontitle
                || prev_identity.easycomms != current_identity.easycomms
        }
    }
}

pub struct VaicomStateListener {
    port: u16,
    sender: Sender<VaicomStateUpdate>,
}

impl VaicomStateListener {
    pub fn new(port: u16, sender: Sender<VaicomStateUpdate>) -> Self {
        Self { port, sender }
    }

    pub async fn run(&self) -> Result<(), DcsError> {
        let addr = format!("127.0.0.1:{}", self.port);
        let socket = UdpSocket::bind(&addr)
            .await
            .map_err(|source| DcsError::VaicomBind {
                addr: addr.clone(),
                source,
            })?;
        let mut buffer = [0u8; 65535];
        let mut state_buffer = StateBuffer::new();

        info!("State listener started on {}", addr);

        let mut total_packets = 0u64;
        loop {
            let (len, src) =
                socket
                    .recv_from(&mut buffer)
                    .await
                    .map_err(|source| DcsError::VaicomRecv {
                        bind_addr: addr.clone(),
                        source,
                    })?;
            total_packets += 1;
            if total_packets == 1 {
                info!("First packet received from {} ({} bytes)", src, len);
            }

            let data = &buffer[..len];

            if let Some(event) = std::str::from_utf8(data).ok().and_then(parse_beacon) {
                debug!("Beacon detected: {:?}", event);
                state_buffer = StateBuffer::new();
                if let Err(e) = self.sender.send(VaicomStateUpdate::Lifecycle(event)).await {
                    warn!("Failed to send lifecycle event: {}", e);
                }
                continue;
            }

            if let Ok(Some(chunk)) = super::parse_legacy_packet::<StateChunk>(data) {
                if total_packets <= 11 {
                    debug!("Chunk {} received", chunk.cid);
                }
                state_buffer.add_chunk(chunk);
                if state_buffer.is_complete() {
                    if total_packets <= 12 {
                        info!("All 11 chunks received — state assembled");
                    }
                    let state = state_buffer.extract_state();
                    if let Err(e) = self
                        .sender
                        .send(VaicomStateUpdate::Snapshot(Box::new(state)))
                        .await
                    {
                        warn!("Failed to send VAICOM state: {}", e);
                    }
                }
            } else if total_packets <= 3 {
                let preview = String::from_utf8_lossy(&buffer[..len.min(100)]);
                warn!("Failed to parse packet from {}: {}", src, preview);
            }
        }
    }
}

fn parse_beacon(text: &str) -> Option<MissionLifecycleEvent> {
    let trimmed = text.trim();
    if trimmed == "missiondata.update.beacon.lock" {
        Some(MissionLifecycleEvent::MissionStart)
    } else if trimmed == "missiondata.update.beacon.unlock" {
        Some(MissionLifecycleEvent::MissionEnd)
    } else if trimmed.starts_with("missiondata.update.beacon.") {
        warn!("Unknown beacon format: {}", trimmed);
        None
    } else {
        None
    }
}

pub struct StateBuffer {
    chunk1: Option<Chunk1Payload>,
    chunk2: Option<Chunk2Payload>,
    chunk3: Option<Chunk3Payload>,
    chunk4: Option<Chunk4Payload>,
    chunk5: Option<Chunk5Payload>,
    chunk6: Option<Chunk6Payload>,
    chunk7: Option<Chunk7Payload>,
    chunk8: Option<Chunk8Payload>,
    chunk9: Option<Chunk9Payload>,
    chunk10: Option<Chunk10Payload>,
    chunk11: Option<Chunk11Payload>,
    chunks_received: [bool; 12],
}

impl Default for StateBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl StateBuffer {
    pub fn new() -> Self {
        Self {
            chunk1: None,
            chunk2: None,
            chunk3: None,
            chunk4: None,
            chunk5: None,
            chunk6: None,
            chunk7: None,
            chunk8: None,
            chunk9: None,
            chunk10: None,
            chunk11: None,
            chunks_received: [false; 12],
        }
    }

    pub fn add_chunk(&mut self, chunk: StateChunk) {
        let payload_data = chunk.get_payload_data();
        let cid = chunk.cid;
        match cid {
            1 => {
                self.chunks_received[1] = true;
                match serde_json::from_value::<Chunk1Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk1 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            2 => {
                self.chunks_received[2] = true;
                match serde_json::from_value::<Chunk2Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk2 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            3 => {
                self.chunks_received[3] = true;
                match serde_json::from_value::<Chunk3Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk3 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            4 => {
                self.chunks_received[4] = true;
                match serde_json::from_value::<Chunk4Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk4 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            5 => {
                self.chunks_received[5] = true;
                match serde_json::from_value::<Chunk5Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk5 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            6 => {
                self.chunks_received[6] = true;
                match serde_json::from_value::<Chunk6Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk6 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            7 => {
                self.chunks_received[7] = true;
                match serde_json::from_value::<Chunk7Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk7 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            8 => {
                self.chunks_received[8] = true;
                match serde_json::from_value::<Chunk8Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk8 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            9 => {
                self.chunks_received[9] = true;
                match serde_json::from_value::<Chunk9Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk9 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            10 => {
                self.chunks_received[10] = true;
                match serde_json::from_value::<Chunk10Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk10 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            11 => {
                self.chunks_received[11] = true;
                match serde_json::from_value::<Chunk11Payload>(payload_data) {
                    Ok(p) => {
                        self.chunk11 = Some(p);
                    }
                    Err(e) => {
                        warn!("Chunk {} payload parse error: {}", cid, e);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn is_complete(&self) -> bool {
        (1..=11).all(|i| self.chunks_received[i])
    }

    pub fn extract_state(&mut self) -> VaicomState {
        self.chunks_received = [false; 12];
        VaicomState {
            chunk1: self.chunk1.take(),
            chunk2: self.chunk2.take(),
            chunk3: self.chunk3.take(),
            chunk4: self.chunk4.take(),
            chunk5: self.chunk5.take(),
            chunk6: self.chunk6.take(),
            chunk7: self.chunk7.take(),
            chunk8: self.chunk8.take(),
            chunk9: self.chunk9.take(),
            chunk10: self.chunk10.take(),
            chunk11: self.chunk11.take(),
            last_update: Some(Instant::now()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roster_count_requires_all_chunks_and_uncapped_total() {
        let mut state: VaicomState = serde_json::from_value(json!({
            "chunk4":{"availablerecipients":{}}, "chunk5":{"availablerecipients":{}},
            "chunk6":{"availablerecipients":{}}, "chunk7":{"availablerecipients":{}},
            "chunk8":{"availablerecipients":{}}
        }))
        .unwrap();
        assert_eq!(state.roster_count(), None);
        state.chunk8.as_mut().unwrap().roster_count = Some(0);
        assert_eq!(state.roster_count(), Some(0));
        state.chunk8.as_mut().unwrap().roster_count = Some(1);
        assert_eq!(state.roster_count(), None);
        state.chunk8.as_mut().unwrap().roster_count = Some(0);
        state.chunk6 = None;
        assert_eq!(state.roster_count(), None);
    }

    fn state_with_identity(
        id: Option<&str>,
        playerunitid: Option<u64>,
        missiontitle: Option<&str>,
        easycomms: Option<bool>,
    ) -> VaicomState {
        VaicomState {
            chunk1: Some(Chunk1Payload {
                easycomms,
                ..Default::default()
            }),
            chunk2: Some(Chunk2Payload {
                id: id.map(str::to_string),
                playerunitid,
                ..Default::default()
            }),
            chunk3: Some(Chunk3Payload {
                missiontitle: missiontitle.map(str::to_string),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn add_all_chunks(buffer: &mut StateBuffer) {
        for cid in 1..=11 {
            buffer.add_chunk(StateChunk::new(cid, "VAICOMPRO", json!({})));
        }
    }

    #[test]
    fn test_state_assembly() {
        let mut buffer = StateBuffer::new();

        buffer.add_chunk(StateChunk::new(
            1,
            "VAICOMPRO",
            json!({"client": "VAICOMPRO", "theatre": "Caucasus"}),
        ));

        buffer.add_chunk(StateChunk::new(
            2,
            "VAICOMPRO",
            json!({"playercallsign": "Viper 1-1", "radios": [{"name": "UHF", "freq": 251.0}]}),
        ));

        assert!(!buffer.is_complete());

        for cid in 3..=11 {
            buffer.add_chunk(StateChunk::new(cid, "VAICOMPRO", json!({})));
        }

        assert!(buffer.is_complete());

        let state = buffer.extract_state();
        assert_eq!(
            state.chunk1.as_ref().unwrap().theatre,
            Some("Caucasus".to_string())
        );
        assert_eq!(
            state.chunk2.as_ref().unwrap().playercallsign,
            Some("Viper 1-1".to_string())
        );
        assert!(state.last_update.is_some());

        assert_eq!(state.theatre(), Some("Caucasus"));
        assert_eq!(state.player_callsign(), Some("Viper 1-1"));

        assert!(!buffer.is_complete());
    }

    #[test]
    fn test_partial_frame_ignored() {
        let mut buffer = StateBuffer::new();
        buffer.add_chunk(StateChunk::new(
            3,
            "VAICOMPRO",
            json!({"missiontitle": "Test Mission"}),
        ));
        assert!(!buffer.is_complete());
    }

    #[test]
    fn test_typed_state_assembly() {
        let mut buffer = StateBuffer::new();

        buffer.add_chunk(StateChunk::new(
            1,
            "VAICOMPRO",
            json!({"client": "VAICOMPRO", "theatre": "PersianGulf", "multiplayer": false}),
        ));

        buffer.add_chunk(StateChunk::new(
            2,
            "VAICOMPRO",
            json!({
                "playercallsign": "Enfield 1-1",
                "airborne": true,
                "radios": [{"name": "UHF", "freq": 251.0}]
            }),
        ));

        buffer.add_chunk(StateChunk::new(
            3,
            "VAICOMPRO",
            json!({"missiontitle": "Operation Red Storm", "missionbriefing": "CAP mission"}),
        ));

        buffer.add_chunk(StateChunk::new(
            4,
            "VAICOMPRO",
            json!({
                "availablerecipients": {
                    "AWACS": [{"id_": 1001, "callsign": "Overlord", "freq": 251.0}]
                }
            }),
        ));

        for cid in 5..=11 {
            buffer.add_chunk(StateChunk::new(cid, "VAICOMPRO", json!({})));
        }

        assert!(buffer.is_complete());

        let state = buffer.extract_state();

        let chunk1 = state.chunk1.as_ref().unwrap();
        assert_eq!(chunk1.theatre, Some("PersianGulf".to_string()));
        assert_eq!(chunk1.multiplayer, Some(false));

        let chunk2 = state.chunk2.as_ref().unwrap();
        assert_eq!(chunk2.playercallsign, Some("Enfield 1-1".to_string()));
        assert_eq!(chunk2.airborne, Some(true));
        assert_eq!(chunk2.radios.as_ref().unwrap().len(), 1);
        assert_eq!(chunk2.radios.as_ref().unwrap()[0].freq, 251.0);

        let chunk3 = state.chunk3.as_ref().unwrap();
        assert_eq!(chunk3.missiontitle, Some("Operation Red Storm".to_string()));

        let chunk4 = state.chunk4.as_ref().unwrap();
        let recipients = chunk4.availablerecipients.as_ref().unwrap();
        assert!(recipients.contains_key("AWACS"));
        assert_eq!(recipients["AWACS"][0].callsign, "Overlord");

        assert!(state.last_update.is_some());

        assert_eq!(state.theatre(), Some("PersianGulf"));
        assert_eq!(state.player_callsign(), Some("Enfield 1-1"));
        assert_eq!(state.mission_title(), Some("Operation Red Storm"));
        assert_eq!(state.is_airborne(), Some(true));
    }

    #[test]
    fn test_all_chunks_extraction() {
        let mut buffer = StateBuffer::new();

        add_all_chunks(&mut buffer);

        assert!(buffer.is_complete());

        let state = buffer.extract_state();

        assert!(state.chunk1.is_some());
        assert!(state.chunk2.is_some());
        assert!(state.chunk3.is_some());
        assert!(state.chunk4.is_some());
        assert!(state.chunk5.is_some());
        assert!(state.chunk6.is_some());
        assert!(state.chunk7.is_some());
        assert!(state.chunk8.is_some());
        assert!(state.chunk9.is_some());
        assert!(state.chunk10.is_some());
        assert!(state.chunk11.is_some());
        assert!(state.last_update.is_some());

        assert!(!buffer.is_complete());
        assert!(buffer.chunk1.is_none());
    }

    #[test]
    fn test_malformed_chunk_ignored() {
        let mut buffer = StateBuffer::new();

        buffer.add_chunk(StateChunk::new(2, "VAICOMPRO", json!("not an object")));
        buffer.add_chunk(StateChunk::new(1, "VAICOMPRO", json!({})));

        for cid in 3..=11 {
            buffer.add_chunk(StateChunk::new(cid, "VAICOMPRO", json!({})));
        }

        let state = buffer.extract_state();
        assert!(state.chunk2.is_none());
        assert!(state.last_update.is_some());
    }

    #[test]
    fn test_is_stale_with_no_update() {
        let state = VaicomState::default();
        assert!(state.is_stale());
        assert!(!state.is_fresh());
    }

    #[test]
    fn test_is_fresh_with_recent_update() {
        let mut buffer = StateBuffer::new();
        add_all_chunks(&mut buffer);
        let state = buffer.extract_state();
        assert!(state.is_fresh());
        assert!(!state.is_stale());
    }

    #[test]
    fn test_stale_timeout_constant() {
        assert_eq!(super::STALE_TIMEOUT_SECS, 2);
    }

    #[test]
    fn test_parse_beacon_lock_returns_mission_start() {
        assert_eq!(
            parse_beacon("missiondata.update.beacon.lock"),
            Some(MissionLifecycleEvent::MissionStart)
        );
    }

    #[test]
    fn test_parse_beacon_unlock_returns_mission_end() {
        assert_eq!(
            parse_beacon("missiondata.update.beacon.unlock"),
            Some(MissionLifecycleEvent::MissionEnd)
        );
    }

    #[test]
    fn test_detect_new_mission_returns_true_for_first_state() {
        let state = state_with_identity(Some("F-14B"), Some(42), Some("Persian Gulf"), Some(true));
        assert!(detect_new_mission(None, &state));
    }

    #[test]
    fn test_detect_new_mission_returns_true_when_id_changes() {
        let prev = MissionIdentity {
            id: Some("F-14A".to_string()),
            playerunitid: Some(42),
            missiontitle: Some("Mission".to_string()),
            easycomms: Some(true),
        };
        let current = state_with_identity(Some("F-14B"), Some(42), Some("Mission"), Some(true));
        assert!(detect_new_mission(Some(&prev), &current));
    }

    #[test]
    fn test_detect_new_mission_returns_true_when_playerunitid_changes() {
        let prev = MissionIdentity {
            id: Some("F-14B".to_string()),
            playerunitid: Some(41),
            missiontitle: Some("Mission".to_string()),
            easycomms: Some(true),
        };
        let current = state_with_identity(Some("F-14B"), Some(42), Some("Mission"), Some(true));
        assert!(detect_new_mission(Some(&prev), &current));
    }

    #[test]
    fn test_detect_new_mission_returns_true_when_missiontitle_changes() {
        let prev = MissionIdentity {
            id: Some("F-14B".to_string()),
            playerunitid: Some(42),
            missiontitle: Some("Mission A".to_string()),
            easycomms: Some(true),
        };
        let current = state_with_identity(Some("F-14B"), Some(42), Some("Mission B"), Some(true));
        assert!(detect_new_mission(Some(&prev), &current));
    }

    #[test]
    fn test_detect_new_mission_returns_true_when_easycomms_changes() {
        let prev = MissionIdentity {
            id: Some("F-14B".to_string()),
            playerunitid: Some(42),
            missiontitle: Some("Mission".to_string()),
            easycomms: Some(false),
        };
        let current = state_with_identity(Some("F-14B"), Some(42), Some("Mission"), Some(true));
        assert!(detect_new_mission(Some(&prev), &current));
    }

    #[test]
    fn test_detect_new_mission_returns_false_when_identity_is_same() {
        let prev = MissionIdentity {
            id: Some("F-14B".to_string()),
            playerunitid: Some(42),
            missiontitle: Some("Mission".to_string()),
            easycomms: Some(true),
        };
        let current = state_with_identity(Some("F-14B"), Some(42), Some("Mission"), Some(true));
        assert!(!detect_new_mission(Some(&prev), &current));
    }

    #[test]
    fn test_detect_new_mission_returns_true_after_reset_to_none() {
        // Scenario: Mission running → MissionEnd (reset prev_mission_identity to None) → same mission re-entered
        // This validates that the bug fix (resetting prev_mission_identity on MissionEnd) works correctly.
        // When prev is None, detect_new_mission should return true unconditionally (line 123 of state.rs).
        let current =
            state_with_identity(Some("F-14B"), Some(42), Some("Persian Gulf"), Some(true));
        assert!(detect_new_mission(None, &current));
    }
}
