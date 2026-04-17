//! VAICOM mock server for integration testing.
//!
//! Simulates VAICOM PRO by sending state chunks and receiving commands.

pub mod command_receiver;
pub mod event_emitter;
pub mod scenario;
pub mod state_emitter;

pub use command_receiver::CommandReceiver;
pub use event_emitter::{inject_radio_message, EventEmitter};
pub use scenario::{Scenario, ScenarioLoadError, ScenarioLoader};
pub use state_emitter::StateEmitter;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::sync::Notify;

use log::warn;

use crate::error::DcsError;
use crate::vaicom::protocol::StateChunk;
use crate::vaicom::{VAICOM_DEFAULT_PORT, VAICOM_EVENTS_PORT, VAICOM_STATE_PORT};

/// Mock VAICOM server for integration testing.
pub struct VaicomMockServer {
    config: MockServerConfig,
    running: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
}

/// Configuration for the mock server.
#[derive(Debug, Clone)]
pub struct MockServerConfig {
    pub state_port: u16,
    pub cmd_port: u16,
    pub event_port: u16,
    pub scenario: Option<Scenario>,
}

impl Default for MockServerConfig {
    fn default() -> Self {
        Self {
            state_port: VAICOM_STATE_PORT,
            cmd_port: VAICOM_DEFAULT_PORT,
            event_port: VAICOM_EVENTS_PORT,
            scenario: None,
        }
    }
}

impl VaicomMockServer {
    pub fn new() -> Self {
        Self::with_config(MockServerConfig::default())
    }

    pub fn with_config(config: MockServerConfig) -> Self {
        Self {
            config,
            running: Arc::new(AtomicBool::new(false)),
            shutdown_notify: Arc::new(Notify::new()),
        }
    }

    pub fn with_scenario(mut self, scenario: Scenario) -> Self {
        self.config.scenario = Some(scenario);
        self
    }

    pub async fn start(&self) -> Result<(), MockServerError> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(MockServerError::AlreadyRunning);
        }

        let scenario = self.config.scenario.clone().unwrap_or_default();
        let state_port = self.config.state_port;
        let heartbeat_interval = scenario.metadata.heartbeat_interval_ms;
        let running = self.running.clone();
        let shutdown = self.shutdown_notify.clone();

        tokio::spawn(async move {
            if let Err(e) =
                run_state_sender(state_port, scenario, heartbeat_interval, running, shutdown).await
            {
                warn!("State sender error: {}", e);
            }
        });

        Ok(())
    }

    pub fn stop(&self) {
        if self.running.swap(false, Ordering::SeqCst) {
            self.shutdown_notify.notify_waiters();
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

impl Default for VaicomMockServer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for VaicomMockServer {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run_state_sender(
    state_port: u16,
    scenario: Scenario,
    heartbeat_interval_ms: u64,
    running: Arc<AtomicBool>,
    shutdown: Arc<Notify>,
) -> Result<(), DcsError> {
    let socket = UdpSocket::bind("0.0.0.0:0")
        .await
        .map_err(|source| DcsError::VaicomBind {
            addr: "0.0.0.0:0".into(),
            source,
        })?;
    let target = format!("127.0.0.1:{}", state_port);
    let mut interval =
        tokio::time::interval(std::time::Duration::from_millis(heartbeat_interval_ms));

    loop {
        tokio::select! {
            _ = interval.tick() => {
                if !running.load(Ordering::SeqCst) { break; }
                for cid in 1..=12 {
                    let chunk = build_chunk(cid, &scenario);
                    if let Ok(json) = serde_json::to_vec(&chunk) {
                        let _ = socket.send_to(&json, &target).await;
                    }
                }
            }
            _ = shutdown.notified() => { break; }
        }
    }
    Ok(())
}

fn build_chunk(cid: u32, scenario: &Scenario) -> StateChunk {
    let data = match cid {
        1 => serde_json::to_value(&scenario.chunk1).unwrap_or_default(),
        2 => serde_json::to_value(&scenario.chunk2).unwrap_or_default(),
        3 => serde_json::to_value(&scenario.chunk3).unwrap_or_default(),
        4..=8 => serde_json::to_value(&scenario.recipients).unwrap_or_default(),
        10 => serde_json::to_value(&scenario.chunk10).unwrap_or_default(),
        12 => serde_json::json!({}),
        _ => serde_json::json!({}),
    };

    StateChunk::new(cid, &scenario.chunk1.client, data)
}

#[derive(Debug, Clone)]
pub enum MockServerError {
    AlreadyRunning,
    BindFailed(String),
}

impl std::fmt::Display for MockServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning => write!(f, "Mock server is already running"),
            Self::BindFailed(e) => write!(f, "Failed to bind socket: {}", e),
        }
    }
}

impl std::error::Error for MockServerError {}
