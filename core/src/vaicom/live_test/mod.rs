pub mod checks;
pub mod expectations;
pub mod repl;
pub mod results;

pub use checks::{ConnectionCheck, RadioFrequencyCheck};
pub use expectations::{CommandTest, ExpectationsLoader, LiveTestExpectations};
pub use repl::LiveTestRepl;
pub use results::{CheckResult, LiveTestResult};

use crate::vaicom::chunks::{
    Chunk10Payload, Chunk11Payload, Chunk1Payload, Chunk2Payload, Chunk3Payload, Chunk4Payload,
    Chunk5Payload, Chunk6Payload, Chunk7Payload, Chunk8Payload, Chunk9Payload,
};
use crate::vaicom::protocol::StateChunk;
use crate::vaicom::state::VaicomState;
use crate::vaicom::VAICOM_STATE_PORT;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

pub fn capture_vaicom_state(bind_ip: &str, timeout: Duration) -> Option<VaicomState> {
    let addr = format!("{}:{}", bind_ip, VAICOM_STATE_PORT);
    let socket = UdpSocket::bind(&addr).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;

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
    let mut last_chunk12_time: Option<Instant> = None;

    while start.elapsed() < timeout {
        match socket.recv_from(&mut buffer) {
            Ok((size, _)) => {
                if let Ok(chunk) = serde_json::from_slice::<StateChunk>(&buffer[..size]) {
                    match chunk.cid {
                        1 => {
                            chunk1 = serde_json::from_value(chunk.data).ok();
                        }
                        2 => {
                            chunk2 = serde_json::from_value(chunk.data).ok();
                        }
                        3 => {
                            chunk3 = serde_json::from_value(chunk.data).ok();
                        }
                        4 => {
                            chunk4 = serde_json::from_value(chunk.data).ok();
                        }
                        5 => {
                            chunk5 = serde_json::from_value(chunk.data).ok();
                        }
                        6 => {
                            chunk6 = serde_json::from_value(chunk.data).ok();
                        }
                        7 => {
                            chunk7 = serde_json::from_value(chunk.data).ok();
                        }
                        8 => {
                            chunk8 = serde_json::from_value(chunk.data).ok();
                        }
                        9 => {
                            chunk9 = serde_json::from_value(chunk.data).ok();
                        }
                        10 => {
                            chunk10 = serde_json::from_value(chunk.data).ok();
                        }
                        11 => {
                            chunk11 = serde_json::from_value(chunk.data).ok();
                        }
                        12 => {
                            last_chunk12_time = Some(Instant::now());
                        }
                        _ => {}
                    }

                    if last_chunk12_time.is_some() {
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
                            last_chunk12_time,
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
