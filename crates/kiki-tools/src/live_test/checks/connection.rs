use crate::live_test::results::CheckResult;
use crate::vaicom::protocol::{StateChunk, VaicomCommand};
use crate::vaicom::VAICOM_DEFAULT_PORT;
use crate::LiveTestError;
use std::net::UdpSocket;
use std::time::Duration;

pub struct ConnectionCheck {
    pub port: u16,
    pub timeout: Duration,
    pub bind_ip: String,
    pub command_port: u16,
}

impl Default for ConnectionCheck {
    fn default() -> Self {
        Self {
            port: 33492,
            timeout: Duration::from_secs(5),
            bind_ip: "0.0.0.0".to_string(),
            command_port: VAICOM_DEFAULT_PORT,
        }
    }
}

impl ConnectionCheck {
    /// Send a RequestUpdate command to VAICOM to trigger state broadcast
    fn send_request_update(&self) -> Result<(), LiveTestError> {
        let bind_addr = "0.0.0.0:0";
        let cmd_socket =
            UdpSocket::bind(bind_addr).map_err(|e| LiveTestError::udp_bind(bind_addr, e))?;

        let cmd = VaicomCommand::RequestUpdate {
            client: "KIKI".to_string(),
            debug: false,
        };
        let json = serde_json::to_vec(&cmd).map_err(|e| LiveTestError::JsonSerialize {
            action: "RequestUpdate",
            source: e,
        })?;

        let target = format!("127.0.0.1:{}", self.command_port);
        cmd_socket
            .send_to(&json, &target)
            .map_err(|e| LiveTestError::udp_send(target, e))?;

        Ok(())
    }

    pub fn run(&self) -> CheckResult {
        let addr = format!("{}:{}", self.bind_ip, self.port);
        let socket = match UdpSocket::bind(&addr) {
            Ok(s) => s,
            Err(e) => {
                return CheckResult {
                    name: "VAICOM Connection".to_string(),
                    success: false,
                    message: Some(format!("Failed to bind to UDP port {}: {}", self.port, e)),
                };
            }
        };

        if let Err(e) = socket.set_read_timeout(Some(self.timeout)) {
            return CheckResult {
                name: "VAICOM Connection".to_string(),
                success: false,
                message: Some(format!("Failed to set socket timeout: {}", e)),
            };
        }

        // Send RequestUpdate to trigger VAICOM to broadcast state
        // VAICOM Lua won't send state until it receives this command
        if let Err(e) = self.send_request_update() {
            return CheckResult {
                name: "VAICOM Connection".to_string(),
                success: false,
                message: Some(format!("Failed to send RequestUpdate: {}", e)),
            };
        }

        let mut buf = [0; 65535];
        let start = std::time::Instant::now();

        // Track which chunks we've received (VAICOM sends chunks 1-11)
        let mut chunks_received = [false; 12]; // Index 0 unused, 1-11 for chunks
        let mut last_chunk_evidence = String::new();

        while start.elapsed() < self.timeout {
            match socket.recv_from(&mut buf) {
                Ok((size, _)) => {
                    let data = &buf[..size];
                    if let Ok(chunk) = serde_json::from_slice::<StateChunk>(data) {
                        // VAICOM sends chunks 1-11 (not 12 as previously assumed)
                        if chunk.cid >= 1 && chunk.cid <= 11 {
                            chunks_received[chunk.cid as usize] = true;

                            // Store evidence from chunk 11 (the last one)
                            if chunk.cid == 11 {
                                let evidence = String::from_utf8_lossy(data);
                                last_chunk_evidence = if evidence.len() > 100 {
                                    format!("{}...", &evidence[..100])
                                } else {
                                    evidence.into_owned()
                                };
                            }

                            // Check if we've received all 11 chunks
                            let all_received = (1..=11).all(|i| chunks_received[i]);
                            if all_received {
                                return CheckResult {
                                    name: "VAICOM Connection".to_string(),
                                    success: true,
                                    message: Some(format!(
                                        "All 11 state chunks received. Last chunk: {}",
                                        last_chunk_evidence
                                    )),
                                };
                            }
                        }
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(e) => {
                    return CheckResult {
                        name: "VAICOM Connection".to_string(),
                        success: false,
                        message: Some(format!("Error receiving UDP packet: {}", e)),
                    };
                }
            }
        }

        let received: Vec<u8> = (1..=11).filter(|&i| chunks_received[i as usize]).collect();
        CheckResult {
            name: "VAICOM Connection".to_string(),
            success: false,
            message: Some(format!(
                "Timed out waiting for all VAICOM chunks. Received: {:?}/11",
                received
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_last_chunk_parsing_logic() {
        let last_chunk_json = r#"{"cid":11,"client":"VAICOMPRO","type":"missiondata.update"}"#;
        let chunk: StateChunk = serde_json::from_str(last_chunk_json).unwrap();
        assert_eq!(chunk.cid, 11);
    }

    #[test]
    fn test_non_heartbeat_parsing_logic() {
        let other_json = r#"{"cid":1,"client":"VAICOMPRO","type":"missiondata.update"}"#;
        let chunk: StateChunk = serde_json::from_str(other_json).unwrap();
        assert_eq!(chunk.cid, 1);
    }
}
