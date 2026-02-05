pub mod checks;
pub mod expectations;
pub mod repl;
pub mod results;

pub use checks::{ConnectionCheck, RadioFrequencyCheck};
pub use expectations::{CommandTest, ExpectationsLoader, LiveTestExpectations};
pub use repl::LiveTestRepl;
pub use results::{CheckResult, LiveTestResult};

use naval_aviation_core::vaicom::chunks::{
    Chunk10Payload, Chunk11Payload, Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload,
    Chunk5Payload, Chunk6Payload, Chunk7Payload, Chunk8Payload, Chunk9Payload,
};
use naval_aviation_core::vaicom::protocol::{StateChunk, VaicomCommand};
use naval_aviation_core::vaicom::state::VaicomState;
use naval_aviation_core::vaicom::{VAICOM_DEFAULT_PORT, VAICOM_STATE_PORT};
use std::net::UdpSocket;
use std::time::{Duration, Instant};

fn send_request_update() -> Result<(), String> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .map_err(|e| format!("Failed to bind command socket: {}", e))?;

    let cmd = VaicomCommand::RequestUpdate {
        client: "JARVIS".to_string(),
    };
    let json = serde_json::to_vec(&cmd)
        .map_err(|e| format!("Failed to serialize RequestUpdate: {}", e))?;

    let target = format!("127.0.0.1:{}", VAICOM_DEFAULT_PORT);
    socket
        .send_to(&json, &target)
        .map_err(|e| format!("Failed to send RequestUpdate: {}", e))?;

    Ok(())
}

pub fn capture_vaicom_state(bind_ip: &str, timeout: Duration) -> Option<VaicomState> {
    capture_vaicom_state_inner(bind_ip, timeout, false)
}

pub fn capture_vaicom_state_debug(bind_ip: &str, timeout: Duration) -> Option<VaicomState> {
    capture_vaicom_state_inner(bind_ip, timeout, true)
}

fn capture_vaicom_state_inner(bind_ip: &str, timeout: Duration, debug: bool) -> Option<VaicomState> {
    let addr = format!("{}:{}", bind_ip, VAICOM_STATE_PORT);
    let socket = UdpSocket::bind(&addr).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;

    send_request_update().ok()?;

    let mut buffer = [0u8; 65535];
    let start = Instant::now();

    let mut chunk1: Option<Chunk1Payload> = None;
    let mut chunk2: Option<Chunk2Payload> = None;
    let mut chunk3: Option<Chunk3Payload> = None;
    let mut chunk4: Option<Chunk4Payload> = None;
    let mut chunk5: Option<Chunk5Payload> = None;
    let mut chunk6: Option<Chunk6Payload> = None;
    let mut chunk7: Option<Chunk7Payload> = None;
    let mut chunk8: Option<Chunk8Payload> = None;
    let mut chunk9: Option<Chunk9Payload> = None;
    let mut chunk10: Option<Chunk10Payload> = None;
    let mut chunk11: Option<Chunk11Payload> = None;

    // Track which chunks we've received (VAICOM sends chunks 1-11)
    let mut chunks_received = [false; 12]; // Index 0 unused, 1-11 for chunks

    while start.elapsed() < timeout {
        match socket.recv_from(&mut buffer) {
            Ok((size, _)) => {
                if let Ok(chunk) = serde_json::from_slice::<StateChunk>(&buffer[..size]) {
                    let payload_data = chunk.get_payload_data();
                    if debug && (chunk.cid == 1 || chunk.cid == 2 || chunk.cid == 4) {
                        eprintln!("[DEBUG] Chunk {}: payload={}", chunk.cid, payload_data);
                    }
                    match chunk.cid {
                        1 => {
                            match serde_json::from_value::<Chunk1Payload>(payload_data) {
                                Ok(p) => {
                                    chunk1 = Some(p);
                                    chunks_received[1] = true;
                                }
                                Err(e) if debug => {
                                    eprintln!("[DEBUG] Chunk 1 deser error: {}", e);
                                    chunks_received[1] = true;
                                }
                                Err(_) => {
                                    chunks_received[1] = true;
                                }
                            }
                        }
                        2 => {
                            match serde_json::from_value::<Chunk2Payload>(payload_data) {
                                Ok(p) => {
                                    chunk2 = Some(p);
                                    chunks_received[2] = true;
                                }
                                Err(e) if debug => {
                                    eprintln!("[DEBUG] Chunk 2 deser error: {}", e);
                                    chunks_received[2] = true;
                                }
                                Err(_) => {
                                    chunks_received[2] = true;
                                }
                            }
                        }
                        3 => {
                            chunk3 = serde_json::from_value(payload_data).ok();
                            chunks_received[3] = true;
                        }
                        4 => {
                            match serde_json::from_value::<Chunk4Payload>(payload_data) {
                                Ok(p) => {
                                    chunk4 = Some(p);
                                    chunks_received[4] = true;
                                }
                                Err(e) if debug => {
                                    eprintln!("[DEBUG] Chunk 4 deser error: {}", e);
                                    chunks_received[4] = true;
                                }
                                Err(_) => {
                                    chunks_received[4] = true;
                                }
                            }
                        }
                        5 => {
                            chunk5 = serde_json::from_value(payload_data).ok();
                            chunks_received[5] = true;
                        }
                        6 => {
                            chunk6 = serde_json::from_value(payload_data).ok();
                            chunks_received[6] = true;
                        }
                        7 => {
                            chunk7 = serde_json::from_value(payload_data).ok();
                            chunks_received[7] = true;
                        }
                        8 => {
                            chunk8 = serde_json::from_value(payload_data).ok();
                            chunks_received[8] = true;
                        }
                        9 => {
                            chunk9 = serde_json::from_value(payload_data).ok();
                            chunks_received[9] = true;
                        }
                        10 => {
                            chunk10 = serde_json::from_value(payload_data).ok();
                            chunks_received[10] = true;
                        }
                        11 => {
                            chunk11 = serde_json::from_value(payload_data).ok();
                            chunks_received[11] = true;
                        }
                        _ => {}
                    }

                    // Check if we've received all 11 chunks
                    let all_received = (1..=11).all(|i| chunks_received[i]);
                    if all_received {
                        return Some(VaicomState {
                            chunk1,
                            chunk2,
                            chunk3,
                            chunk4,
                            chunk5,
                            chunk6,
                            chunk7,
                            chunk8,
                            chunk9,
                            chunk10,
                            chunk11,
                            last_update: Some(Instant::now()),
                        });
                    }
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => return None,
        }
    }

    None
}
