use crate::error::DcsError;
use crate::vaicom::mock::Scenario;
use crate::vaicom::protocol::StateChunk;
use serde_json::json;
use tokio::net::UdpSocket;

pub struct StateEmitter {
    socket: UdpSocket,
    target: String,
}

impl StateEmitter {
    pub async fn new(target_port: u16) -> Result<Self, DcsError> {
        let socket =
            UdpSocket::bind("127.0.0.1:0")
                .await
                .map_err(|source| DcsError::VaicomBind {
                    addr: "127.0.0.1:0".into(),
                    source,
                })?;
        let target = format!("127.0.0.1:{}", target_port);
        Ok(Self { socket, target })
    }

    pub async fn emit_frame(&self, scenario: &Scenario) -> Result<(), DcsError> {
        for cid in 1..=12 {
            let chunk = self.build_chunk(cid, scenario);
            let json = serde_json::to_vec(&chunk)?;
            self.socket
                .send_to(&json, &self.target)
                .await
                .map_err(|source| DcsError::VaicomSend {
                    target: self.target.clone(),
                    source,
                })?;
        }
        Ok(())
    }

    fn build_chunk(&self, cid: u32, scenario: &Scenario) -> StateChunk {
        let mut data = match cid {
            1 => serde_json::to_value(&scenario.chunk1).unwrap_or_default(),
            2 => serde_json::to_value(&scenario.chunk2).unwrap_or_default(),
            3 => serde_json::to_value(&scenario.chunk3).unwrap_or_default(),
            4..=8 => serde_json::to_value(&scenario.recipients).unwrap_or_default(),
            10 => serde_json::to_value(&scenario.chunk10).unwrap_or_default(),
            12 => json!({}),
            _ => json!({}),
        };

        if let Some(obj) = data.as_object_mut() {
            obj.remove("client");
            obj.remove("type");
            obj.remove("mode");
        }

        StateChunk::new(cid, &scenario.chunk1.client, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vaicom::chunks::Chunk2Payload;

    #[tokio::test]
    async fn test_state_emitter_json_shape() {
        let listener = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let emitter = StateEmitter::new(listener.local_addr().unwrap().port())
            .await
            .unwrap();
        let mut scenario = Scenario::default();
        scenario.chunk1.client = "TEST_CLIENT".to_string();
        scenario.chunk2.playercallsign = Some("Viper 1-1".to_string());
        scenario.chunk2.airborne = Some(true);

        let chunk = emitter.build_chunk(2, &scenario);
        assert_eq!(chunk.cid, 2);
        assert_eq!(chunk.client, "TEST_CLIENT");

        let json_bytes = serde_json::to_vec(&chunk).unwrap();
        let deserialized: StateChunk = serde_json::from_slice(&json_bytes).unwrap();

        assert_eq!(deserialized.cid, 2);
        let payload: Chunk2Payload = serde_json::from_value(deserialized.data).unwrap();
        assert_eq!(payload.playercallsign, Some("Viper 1-1".to_string()));
        assert_eq!(payload.airborne, Some(true));
    }

    #[tokio::test]
    async fn test_emit_frame() {
        let listener_socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = listener_socket.local_addr().unwrap().port();

        let emitter = StateEmitter::new(port).await.unwrap();
        let scenario = Scenario::default();

        emitter.emit_frame(&scenario).await.unwrap();

        let mut chunks_received = 0;
        let mut buffer = [0u8; 65535];

        for _ in 1..=12 {
            let (len, _) = tokio::time::timeout(
                std::time::Duration::from_millis(100),
                listener_socket.recv_from(&mut buffer),
            )
            .await
            .expect("Timed out waiting for chunk")
            .expect("Failed to receive chunk");

            let chunk: StateChunk = serde_json::from_slice(&buffer[..len]).unwrap();
            assert!(chunk.cid >= 1 && chunk.cid <= 12);
            chunks_received += 1;
        }

        assert_eq!(chunks_received, 12);
    }
}
