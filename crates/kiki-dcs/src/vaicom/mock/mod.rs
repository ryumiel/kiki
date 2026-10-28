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
use std::sync::Mutex;
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

use log::warn;

use crate::error::DcsError;
use crate::vaicom::protocol::StateChunk;
use crate::vaicom::{VAICOM_DEFAULT_PORT, VAICOM_EVENTS_PORT, VAICOM_STATE_PORT};

/// Mock VAICOM server for integration testing.
pub struct VaicomMockServer {
    config: MockServerConfig,
    running: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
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
            running: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
        }
    }

    pub fn with_scenario(mut self, scenario: Scenario) -> Self {
        self.config.scenario = Some(scenario);
        self
    }

    pub async fn start(&self) -> Result<(), MockServerError> {
        // Establish the socket before publishing readiness or spawning a task.
        let socket = UdpSocket::bind("127.0.0.1:0")
            .await
            .map_err(|e| MockServerError::BindFailed(e.to_string()))?;
        let mut tasks = self.tasks.lock().unwrap();
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(MockServerError::AlreadyRunning);
        }
        let scenario = self.config.scenario.clone().unwrap_or_default();
        let state_port = self.config.state_port;
        let heartbeat_interval = scenario.metadata.heartbeat_interval_ms;
        tasks.push(tokio::spawn(async move {
            if let Err(e) = run_state_sender(socket, state_port, scenario, heartbeat_interval).await
            {
                warn!("State sender error: {}", e);
            }
        }));
        Ok(())
    }

    /// Stops sending immediately. Use shutdown to also join owned tasks.
    pub fn stop(&self) {
        let tasks = self.tasks.lock().unwrap();
        self.running.store(false, Ordering::SeqCst);
        for task in tasks.iter() {
            task.abort();
        }
    }

    /// Stops and joins all sender tasks, including prior synchronous stops.
    pub async fn shutdown(&self) {
        let tasks = {
            let mut tasks = self.tasks.lock().unwrap();
            self.running.store(false, Ordering::SeqCst);
            for task in tasks.iter() {
                task.abort();
            }
            std::mem::take(&mut *tasks)
        };
        for task in tasks {
            if let Err(error) = task.await {
                assert!(error.is_cancelled(), "state sender failed: {error}");
            }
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
    socket: UdpSocket,
    state_port: u16,
    scenario: Scenario,
    heartbeat_interval_ms: u64,
) -> Result<(), DcsError> {
    let target = format!("127.0.0.1:{}", state_port);
    let mut interval =
        tokio::time::interval(std::time::Duration::from_millis(heartbeat_interval_ms));
    loop {
        interval.tick().await;
        for cid in 1..=12 {
            let chunk = build_chunk(cid, &scenario);
            let json = serde_json::to_vec(&chunk)?;
            socket
                .send_to(&json, &target)
                .await
                .map_err(|source| DcsError::VaicomSend {
                    target: target.clone(),
                    source,
                })?;
        }
    }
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
