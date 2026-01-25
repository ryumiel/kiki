use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::Sender;
use crate::vaicom::protocol::StateChunk;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct VaicomState {
    pub player: Option<Value>,
    pub recipients: Option<Value>,
    pub airio: Option<Value>,
    pub theatre: Option<String>,
    pub mission: Option<String>,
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
    chunks: HashMap<u32, Value>,
}

impl StateBuffer {
    pub fn new() -> Self {
        Self {
            chunks: HashMap::new(),
        }
    }

    pub fn add_chunk(&mut self, chunk: StateChunk) {
        self.chunks.insert(chunk.cid, chunk.data);
    }

    pub fn is_complete(&self) -> bool {
        // VAICOM protocol: Chunk 12 is the heartbeat/frame-end marker
        self.chunks.contains_key(&12)
    }

    pub fn extract_state(&mut self) -> VaicomState {
        let mut state = VaicomState::default();

        state.player = self.chunks.get(&1).cloned();
        
        if let Some(data) = self.chunks.get(&2) {
            state.theatre = data.get("theatre").and_then(|v| v.as_str()).map(|s| s.to_string());
            state.mission = data.get("mission").and_then(|v| v.as_str()).map(|s| s.to_string());
        }

        state.recipients = self.chunks.get(&4).cloned();
        state.airio = self.chunks.get(&11).cloned();

        self.chunks.clear();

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
            data: json!({"name": "Pilot"}),
        });

        buffer.add_chunk(StateChunk {
            cid: 2,
            client: "VAICOMPRO".into(),
            chunk_type: "mission.update".into(),
            data: json!({"theatre": "Caucasus", "mission": "Test"}),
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
        assert_eq!(state.player, Some(json!({"name": "Pilot"})));
        assert_eq!(state.theatre, Some("Caucasus".to_string()));
        assert_eq!(state.mission, Some("Test".to_string()));
        
        assert!(!buffer.is_complete());
        assert!(buffer.chunks.is_empty());
    }

    #[test]
    fn test_partial_frame_ignored() {
        let mut buffer = StateBuffer::new();
        buffer.add_chunk(StateChunk {
            cid: 3,
            client: "VAICOMPRO".into(),
            chunk_type: "other".into(),
            data: json!({"foo": "bar"}),
        });
        assert!(!buffer.is_complete());
    }
}
