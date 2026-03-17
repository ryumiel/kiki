pub mod checks;
pub mod expectations;
pub mod repl;
pub mod results;

pub use checks::{ConnectionCheck, RadioFrequencyCheck};
pub use expectations::{CommandTest, ExpectationsLoader, LiveTestExpectations};
pub use repl::LiveTestRepl;
pub use results::{CheckResult, LiveTestResult};

use crate::vaicom::protocol::{StateChunk, VaicomCommand};
use crate::vaicom::state::{StateBuffer, VaicomState};
use crate::vaicom::{VAICOM_DEFAULT_PORT, VAICOM_STATE_PORT};
use crate::LiveTestError;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

fn send_request_update() -> Result<(), LiveTestError> {
    let bind_addr = "0.0.0.0:0";
    let socket = UdpSocket::bind(bind_addr).map_err(|e| LiveTestError::udp_bind(bind_addr, e))?;

    let cmd = VaicomCommand::RequestUpdate {
        client: "KIKI".to_string(),
        debug: false,
    };
    let json = serde_json::to_vec(&cmd).map_err(|e| LiveTestError::JsonSerialize {
        action: "RequestUpdate",
        source: e,
    })?;

    let target = format!("127.0.0.1:{}", VAICOM_DEFAULT_PORT);
    socket
        .send_to(&json, &target)
        .map_err(|e| LiveTestError::udp_send(target, e))?;

    Ok(())
}

pub fn capture_vaicom_state(bind_ip: &str, timeout: Duration) -> Option<VaicomState> {
    capture_vaicom_state_inner(bind_ip, timeout, false)
}

pub fn capture_vaicom_state_debug(bind_ip: &str, timeout: Duration) -> Option<VaicomState> {
    capture_vaicom_state_inner(bind_ip, timeout, true)
}

fn capture_vaicom_state_inner(
    bind_ip: &str,
    timeout: Duration,
    debug: bool,
) -> Option<VaicomState> {
    let addr = format!("{}:{}", bind_ip, VAICOM_STATE_PORT);
    let socket = UdpSocket::bind(&addr).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;

    send_request_update().ok()?;

    let mut buffer = [0u8; 65535];
    let start = Instant::now();

    let mut state_buffer = StateBuffer::new();

    while start.elapsed() < timeout {
        match socket.recv_from(&mut buffer) {
            Ok((size, _)) => {
                if let Ok(chunk) = serde_json::from_slice::<StateChunk>(&buffer[..size]) {
                    if debug && (chunk.cid == 1 || chunk.cid == 2 || chunk.cid == 4) {
                        let payload_data = chunk.get_payload_data();
                        eprintln!("[DEBUG] Chunk {}: payload={}", chunk.cid, payload_data);
                    }

                    state_buffer.add_chunk(chunk);

                    if state_buffer.is_complete() {
                        return Some(state_buffer.extract_state());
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
