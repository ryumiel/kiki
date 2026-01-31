use crate::vaicom::live_test::results::CheckResult;
use crate::vaicom::protocol::{StateChunk, VaicomCommand};
use crate::vaicom::VAICOM_DEFAULT_PORT;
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
    fn send_request_update(&self) -> Result<(), String> {
        let cmd_socket = UdpSocket::bind("0.0.0.0:0")
            .map_err(|e| format!("Failed to bind command socket: {}", e))?;

        let cmd = VaicomCommand::RequestUpdate {
            client: "JARVIS".to_string(),
        };
        let json = serde_json::to_vec(&cmd)
            .map_err(|e| format!("Failed to serialize RequestUpdate: {}", e))?;

        let target = format!("127.0.0.1:{}", self.command_port);
        cmd_socket
            .send_to(&json, &target)
            .map_err(|e| format!("Failed to send RequestUpdate to {}: {}", target, e))?;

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

        while start.elapsed() < self.timeout {
            match socket.recv_from(&mut buf) {
                Ok((size, _)) => {
                    let data = &buf[..size];
                    if let Ok(chunk) = serde_json::from_slice::<StateChunk>(data) {
                        if chunk.cid == 12 {
                            let evidence = String::from_utf8_lossy(data);
                            let truncated_evidence = if evidence.len() > 100 {
                                format!("{}...", &evidence[..100])
                            } else {
                                evidence.into_owned()
                            };

                            return CheckResult {
                                name: "VAICOM Connection".to_string(),
                                success: true,
                                message: Some(format!(
                                    "Heartbeat (Chunk 12) received. Evidence: {}",
                                    truncated_evidence
                                )),
                            };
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

        CheckResult {
            name: "VAICOM Connection".to_string(),
            success: false,
            message: Some("Timed out waiting for VAICOM heartbeat (Chunk 12)".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_heartbeat_parsing_logic() {
        let heartbeat_json = r#"{"cid":12,"client":"VAICOMPRO","type":"missiondata.update"}"#;
        let chunk: StateChunk = serde_json::from_str(heartbeat_json).unwrap();
        assert_eq!(chunk.cid, 12);
    }

    #[test]
    fn test_non_heartbeat_parsing_logic() {
        let other_json = r#"{"cid":1,"client":"VAICOMPRO","type":"missiondata.update"}"#;
        let chunk: StateChunk = serde_json::from_str(other_json).unwrap();
        assert_eq!(chunk.cid, 1);
    }
}
