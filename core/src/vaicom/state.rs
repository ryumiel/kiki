use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::mpsc::Sender;

use crate::vaicom::chunks::{
    Chunk10Payload, Chunk11Payload, Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload,
    Chunk5Payload, Chunk6Payload, Chunk7Payload, Chunk8Payload, Chunk9Payload,
};
use crate::vaicom::protocol::StateChunk;

/// Timeout in seconds after which VAICOM state is considered stale.
/// State is marked stale after 2s without receiving chunk 12 (heartbeat).
pub const STALE_TIMEOUT_SECS: u64 = 2;

/// Complete VAICOM state assembled from all 12 chunks.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct VaicomState {
    /// Chunk 1: Client info, DCS version, theater, mission type
    pub chunk1: Option<Chunk1Payload>,
    /// Chunk 2: Timer, player info, radio states
    pub chunk2: Option<Chunk2Payload>,
    /// Chunk 3: Mission title and briefing
    pub chunk3: Option<Chunk3Payload>,
    /// Chunk 4: Available recipients (Player, Flight, JTAC, AWACS, Tanker, Crew, Aux, Cargo)
    pub chunk4: Option<Chunk4Payload>,
    /// Chunk 5: Available recipients - ATC (first batch)
    pub chunk5: Option<Chunk5Payload>,
    /// Chunk 6: Available recipients - ATC (second batch)
    pub chunk6: Option<Chunk6Payload>,
    /// Chunk 7: Available recipients - Allies (first batch)
    pub chunk7: Option<Chunk7Payload>,
    /// Chunk 8: Available recipients - Allies (second batch)
    pub chunk8: Option<Chunk8Payload>,
    /// Chunk 9: Menu auxiliary data, cargo menu data
    pub chunk9: Option<Chunk9Payload>,
    /// Chunk 10: RIO state, positions, external view, audio settings
    pub chunk10: Option<Chunk10Payload>,
    /// Chunk 11: Aircraft payload information
    pub chunk11: Option<Chunk11Payload>,
    /// Timestamp of last chunk 12 (heartbeat) received
    #[serde(skip)]
    pub last_chunk12_time: Option<Instant>,
}

impl VaicomState {
    /// Convenience: Get theatre from chunk1
    pub fn theatre(&self) -> Option<&str> {
        self.chunk1.as_ref().and_then(|c| c.theatre.as_deref())
    }

    /// Convenience: Get player callsign from chunk2
    pub fn player_callsign(&self) -> Option<&str> {
        self.chunk2.as_ref().and_then(|c| c.playercallsign.as_deref())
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
        match self.last_chunk12_time {
            Some(t) => t.elapsed() > Duration::from_secs(STALE_TIMEOUT_SECS),
            None => true,
        }
    }

    pub fn is_fresh(&self) -> bool {
        !self.is_stale()
    }
}

pub struct VaicomStateListener {
    port: u16,
    sender: Sender<VaicomState>,
}

impl VaicomStateListener {
    pub fn new(port: u16, sender: Sender<VaicomState>) -> Self {
        Self { port, sender }
    }

    pub async fn run(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let addr = format!("127.0.0.1:{}", self.port);
        let socket = UdpSocket::bind(&addr).await?;
        let mut buffer = [0u8; 65535];
        let mut state_buffer = StateBuffer::new();

        println!("[VAICOM] State listener started on {}", addr);

        loop {
            let (len, _) = socket.recv_from(&mut buffer).await?;
            if let Ok(chunk) = serde_json::from_slice::<StateChunk>(&buffer[..len]) {
                state_buffer.add_chunk(chunk);
                if state_buffer.is_complete() {
                    let state = state_buffer.extract_state();
                    if let Err(e) = self.sender.send(state).await {
                        eprintln!("Failed to send VAICOM state: {}", e);
                    }
                }
            }
        }
    }
}

pub(crate) struct StateBuffer {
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
    last_chunk12_time: Option<Instant>,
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
            last_chunk12_time: None,
        }
    }

    pub fn add_chunk(&mut self, chunk: StateChunk) {
        match chunk.cid {
            1 => {
                if let Ok(payload) = serde_json::from_value::<Chunk1Payload>(chunk.data) {
                    self.chunk1 = Some(payload);
                }
            }
            2 => {
                if let Ok(payload) = serde_json::from_value::<Chunk2Payload>(chunk.data) {
                    self.chunk2 = Some(payload);
                }
            }
            3 => {
                if let Ok(payload) = serde_json::from_value::<Chunk3Payload>(chunk.data) {
                    self.chunk3 = Some(payload);
                }
            }
            4 => {
                if let Ok(payload) = serde_json::from_value::<Chunk4Payload>(chunk.data) {
                    self.chunk4 = Some(payload);
                }
            }
            5 => {
                if let Ok(payload) = serde_json::from_value::<Chunk5Payload>(chunk.data) {
                    self.chunk5 = Some(payload);
                }
            }
            6 => {
                if let Ok(payload) = serde_json::from_value::<Chunk6Payload>(chunk.data) {
                    self.chunk6 = Some(payload);
                }
            }
            7 => {
                if let Ok(payload) = serde_json::from_value::<Chunk7Payload>(chunk.data) {
                    self.chunk7 = Some(payload);
                }
            }
            8 => {
                if let Ok(payload) = serde_json::from_value::<Chunk8Payload>(chunk.data) {
                    self.chunk8 = Some(payload);
                }
            }
            9 => {
                if let Ok(payload) = serde_json::from_value::<Chunk9Payload>(chunk.data) {
                    self.chunk9 = Some(payload);
                }
            }
            10 => {
                if let Ok(payload) = serde_json::from_value::<Chunk10Payload>(chunk.data) {
                    self.chunk10 = Some(payload);
                }
            }
            11 => {
                if let Ok(payload) = serde_json::from_value::<Chunk11Payload>(chunk.data) {
                    self.chunk11 = Some(payload);
                }
            }
            12 => {
                self.last_chunk12_time = Some(Instant::now());
            }
            _ => {}
        }
    }

    pub fn is_complete(&self) -> bool {
        self.last_chunk12_time.is_some()
    }

    pub fn extract_state(&mut self) -> VaicomState {
        let state = VaicomState {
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
            last_chunk12_time: self.last_chunk12_time.take(),
        };
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_state_assembly() {
        let mut buffer = StateBuffer::new();

        buffer.add_chunk(StateChunk {
            cid: 1,
            client: "VAICOMPRO".into(),
            chunk_type: "player.update".into(),
            data: json!({"client": "VAICOMPRO", "theatre": "Caucasus"}),
        });

        buffer.add_chunk(StateChunk {
            cid: 2,
            client: "VAICOMPRO".into(),
            chunk_type: "mission.update".into(),
            data: json!({"playercallsign": "Viper 1-1", "radios": [{"name": "UHF", "freq": 251.0}]}),
        });

        assert!(!buffer.is_complete());

        buffer.add_chunk(StateChunk {
            cid: 12,
            client: "VAICOMPRO".into(),
            chunk_type: "heartbeat".into(),
            data: json!({}),
        });

        assert!(buffer.is_complete());

        let state = buffer.extract_state();
        assert_eq!(state.chunk1.as_ref().unwrap().theatre, Some("Caucasus".to_string()));
        assert_eq!(state.chunk2.as_ref().unwrap().playercallsign, Some("Viper 1-1".to_string()));
        assert!(state.last_chunk12_time.is_some());

        assert_eq!(state.theatre(), Some("Caucasus"));
        assert_eq!(state.player_callsign(), Some("Viper 1-1"));

        assert!(!buffer.is_complete());
    }

    #[test]
    fn test_partial_frame_ignored() {
        let mut buffer = StateBuffer::new();
        buffer.add_chunk(StateChunk {
            cid: 3,
            client: "VAICOMPRO".into(),
            chunk_type: "other".into(),
            data: json!({"missiontitle": "Test Mission"}),
        });
        assert!(!buffer.is_complete());
    }

    #[test]
    fn test_typed_state_assembly() {
        let mut buffer = StateBuffer::new();

        buffer.add_chunk(StateChunk {
            cid: 1,
            client: "VAICOMPRO".into(),
            chunk_type: "missiondata.update".into(),
            data: json!({"client": "VAICOMPRO", "theatre": "PersianGulf", "multiplayer": false}),
        });

        buffer.add_chunk(StateChunk {
            cid: 2,
            client: "VAICOMPRO".into(),
            chunk_type: "missiondata.update".into(),
            data: json!({
                "playercallsign": "Enfield 1-1",
                "airborne": true,
                "radios": [{"name": "UHF", "freq": 251.0}]
            }),
        });

        buffer.add_chunk(StateChunk {
            cid: 3,
            client: "VAICOMPRO".into(),
            chunk_type: "missiondata.update".into(),
            data: json!({"missiontitle": "Operation Red Storm", "missionbriefing": "CAP mission"}),
        });

        buffer.add_chunk(StateChunk {
            cid: 4,
            client: "VAICOMPRO".into(),
            chunk_type: "missiondata.update".into(),
            data: json!({
                "availablerecipients": {
                    "AWACS": [{"id_": 1001, "callsign": "Overlord", "freq": 251.0}]
                }
            }),
        });

        buffer.add_chunk(StateChunk {
            cid: 12,
            client: "VAICOMPRO".into(),
            chunk_type: "heartbeat".into(),
            data: json!({}),
        });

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

        assert!(state.last_chunk12_time.is_some());

        assert_eq!(state.theatre(), Some("PersianGulf"));
        assert_eq!(state.player_callsign(), Some("Enfield 1-1"));
        assert_eq!(state.mission_title(), Some("Operation Red Storm"));
        assert_eq!(state.is_airborne(), Some(true));
    }

    #[test]
    fn test_all_chunks_extraction() {
        let mut buffer = StateBuffer::new();

        for cid in 1..=11 {
            buffer.add_chunk(StateChunk {
                cid,
                client: "VAICOMPRO".into(),
                chunk_type: "test".into(),
                data: json!({}),
            });
        }

        buffer.add_chunk(StateChunk {
            cid: 12,
            client: "VAICOMPRO".into(),
            chunk_type: "heartbeat".into(),
            data: json!({}),
        });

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
        assert!(state.last_chunk12_time.is_some());

        assert!(!buffer.is_complete());
        assert!(buffer.chunk1.is_none());
    }

    #[test]
    fn test_malformed_chunk_ignored() {
        let mut buffer = StateBuffer::new();

        buffer.add_chunk(StateChunk {
            cid: 2,
            client: "VAICOMPRO".into(),
            chunk_type: "test".into(),
            data: json!("not an object"),
        });

        buffer.add_chunk(StateChunk {
            cid: 12,
            client: "VAICOMPRO".into(),
            chunk_type: "heartbeat".into(),
            data: json!({}),
        });

        let state = buffer.extract_state();
        assert!(state.chunk2.is_none());
        assert!(state.last_chunk12_time.is_some());
    }

    #[test]
    fn test_is_stale_with_no_heartbeat() {
        let state = VaicomState::default();
        assert!(state.is_stale());
        assert!(!state.is_fresh());
    }

    #[test]
    fn test_is_fresh_with_recent_heartbeat() {
        let mut buffer = StateBuffer::new();
        buffer.add_chunk(StateChunk {
            cid: 12,
            client: "VAICOMPRO".into(),
            chunk_type: "heartbeat".into(),
            data: json!({}),
        });
        let state = buffer.extract_state();
        assert!(state.is_fresh());
        assert!(!state.is_stale());
    }

    #[test]
    fn test_stale_timeout_constant() {
        assert_eq!(super::STALE_TIMEOUT_SECS, 2);
    }
}
