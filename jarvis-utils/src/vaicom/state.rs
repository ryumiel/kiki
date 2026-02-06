use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::vaicom::chunks::{
    Chunk10Payload, Chunk11Payload, Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload,
    Chunk5Payload, Chunk6Payload, Chunk7Payload, Chunk8Payload, Chunk9Payload,
};
use crate::vaicom::protocol::StateChunk;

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
    pub fn theatre(&self) -> Option<&str> {
        self.chunk1.as_ref().and_then(|c| c.theatre.as_deref())
    }

    pub fn player_callsign(&self) -> Option<&str> {
        self.chunk2
            .as_ref()
            .and_then(|c| c.playercallsign.as_deref())
    }

    pub fn mission_title(&self) -> Option<&str> {
        self.chunk3.as_ref().and_then(|c| c.missiontitle.as_deref())
    }

    pub fn is_airborne(&self) -> Option<bool> {
        self.chunk2.as_ref().and_then(|c| c.airborne)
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
        match chunk.cid {
            1 => {
                if let Ok(p) = serde_json::from_value::<Chunk1Payload>(payload_data) {
                    self.chunk1 = Some(p);
                    self.chunks_received[1] = true;
                }
            }
            2 => {
                if let Ok(p) = serde_json::from_value::<Chunk2Payload>(payload_data) {
                    self.chunk2 = Some(p);
                    self.chunks_received[2] = true;
                }
            }
            3 => {
                if let Ok(p) = serde_json::from_value::<Chunk3Payload>(payload_data) {
                    self.chunk3 = Some(p);
                    self.chunks_received[3] = true;
                }
            }
            4 => {
                if let Ok(p) = serde_json::from_value::<Chunk4Payload>(payload_data) {
                    self.chunk4 = Some(p);
                    self.chunks_received[4] = true;
                }
            }
            5 => {
                if let Ok(p) = serde_json::from_value::<Chunk5Payload>(payload_data) {
                    self.chunk5 = Some(p);
                    self.chunks_received[5] = true;
                }
            }
            6 => {
                if let Ok(p) = serde_json::from_value::<Chunk6Payload>(payload_data) {
                    self.chunk6 = Some(p);
                    self.chunks_received[6] = true;
                }
            }
            7 => {
                if let Ok(p) = serde_json::from_value::<Chunk7Payload>(payload_data) {
                    self.chunk7 = Some(p);
                    self.chunks_received[7] = true;
                }
            }
            8 => {
                if let Ok(p) = serde_json::from_value::<Chunk8Payload>(payload_data) {
                    self.chunk8 = Some(p);
                    self.chunks_received[8] = true;
                }
            }
            9 => {
                if let Ok(p) = serde_json::from_value::<Chunk9Payload>(payload_data) {
                    self.chunk9 = Some(p);
                    self.chunks_received[9] = true;
                }
            }
            10 => {
                if let Ok(p) = serde_json::from_value::<Chunk10Payload>(payload_data) {
                    self.chunk10 = Some(p);
                    self.chunks_received[10] = true;
                }
            }
            11 => {
                if let Ok(p) = serde_json::from_value::<Chunk11Payload>(payload_data) {
                    self.chunk11 = Some(p);
                    self.chunks_received[11] = true;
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

impl Default for StateBuffer {
    fn default() -> Self {
        Self::new()
    }
}
