use std::collections::HashMap;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, RwLock};

use super::protocol::{DcsCommand, DcsEvent, DcsResponse, IncomingMessage};
use super::DCS_LUA_DEFAULT_PORT;
use crate::error::DcsError;

pub struct DcsLuaClient {
    port: u16,
    event_tx: mpsc::Sender<DcsEvent>,
    pending_commands: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>,
    active_writer: Arc<RwLock<Option<mpsc::Sender<String>>>>,
}

impl DcsLuaClient {
    pub fn new(event_tx: mpsc::Sender<DcsEvent>) -> Self {
        Self {
            port: DCS_LUA_DEFAULT_PORT,
            event_tx,
            pending_commands: Arc::new(RwLock::new(HashMap::new())),
            active_writer: Arc::new(RwLock::new(None)),
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub async fn is_connected(&self) -> bool {
        self.active_writer.read().await.is_some()
    }

    pub async fn send_command(&self, command: DcsCommand) -> Result<DcsResponse, DcsError> {
        // Clone sender and drop lock before any .await
        let write_tx = {
            let guard = self.active_writer.read().await;
            match guard.as_ref() {
                Some(tx) => tx.clone(),
                None => return Err(DcsError::NotConnected),
            }
        };

        let id = match &command {
            DcsCommand::DeviceAction { id, .. } => id.clone(),
            DcsCommand::QueryState { id, .. } => id.clone(),
            DcsCommand::JesterCommand { id, .. } => id.clone(),
            DcsCommand::CommSend { id, .. } => id.clone(),
            DcsCommand::Ping { id } => id.clone(),
        };

        let (response_tx, mut response_rx) = mpsc::channel::<DcsResponse>(1);

        {
            let mut pending = self.pending_commands.write().await;
            pending.insert(id.clone(), response_tx);
        }

        let json = serde_json::to_string(&command)?;
        if write_tx.send(json).await.is_err() {
            let mut pending = self.pending_commands.write().await;
            pending.remove(&id);
            return Err(DcsError::CommandSendFailed);
        }

        let result = tokio::time::timeout(std::time::Duration::from_secs(5), response_rx.recv())
            .await;

        // Always clean up the pending entry, regardless of success or failure.
        {
            let mut pending = self.pending_commands.write().await;
            pending.remove(&id);
        }

        let response = result
            .map_err(|_| DcsError::CommandTimeout)?
            .ok_or(DcsError::NoResponse)?;

        Ok(response)
    }

    pub async fn run(
        &mut self,
        mut shutdown: broadcast::Receiver<()>,
        mut command_rx: mpsc::Receiver<DcsCommand>,
    ) -> Result<(), DcsError> {
        let addr = format!("127.0.0.1:{}", self.port);
        println!("[DCS-Lua] Client will connect to {}", addr);

        loop {
            tokio::select! {
                result = TcpStream::connect(&addr) => {
                    match result {
                        Ok(stream) => {
                            println!("[DCS-Lua] Connected to DCS Lua server at {}", addr);
                            self.handle_connection(stream, &mut shutdown, &mut command_rx).await;
                            {
                                let mut guard = self.active_writer.write().await;
                                *guard = None;
                            }
                            println!("[DCS-Lua] Disconnected from DCS Lua server, reconnecting...");
                        }
                        Err(e) => {
                            println!("[DCS-Lua] Connection failed: {}", e);
                        }
                    }
                }
                _ = shutdown.recv() => {
                    println!("[DCS-Lua] Shutting down client");
                    return Ok(());
                }
            }

            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                _ = shutdown.recv() => {
                    println!("[DCS-Lua] Shutting down client");
                    return Ok(());
                }
            }
        }
    }

    async fn handle_connection(
        &self,
        stream: TcpStream,
        shutdown: &mut broadcast::Receiver<()>,
        command_rx: &mut mpsc::Receiver<DcsCommand>,
    ) {
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);

        let (write_tx, mut write_rx) = mpsc::channel::<String>(32);

        {
            let mut guard = self.active_writer.write().await;
            *guard = Some(write_tx.clone());
        }

        let write_task = tokio::spawn(async move {
            while let Some(msg) = write_rx.recv().await {
                let data = format!("{}\n", msg);
                if writer.write_all(data.as_bytes()).await.is_err() {
                    break;
                }
            }
        });

        let mut line = String::new();

        loop {
            line.clear();

            tokio::select! {
                result = reader.read_line(&mut line) => {
                    match result {
                        Ok(0) => break, // EOF — server closed connection
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }

                            match IncomingMessage::parse(trimmed) {
                                Ok(IncomingMessage::Event(event)) => {
                                    // Resolve pending commands for Response events
                                    if let DcsEvent::Response(ref response) = *event {
                                        let id = response.id.clone();
                                        let pending = self.pending_commands.read().await;
                                        if let Some(tx) = pending.get(&id) {
                                            let _ = tx.send(response.clone()).await;
                                        }
                                    }
                                    let _ = self.event_tx.send(*event).await;
                                }
                                Ok(IncomingMessage::Response(response)) => {
                                    let id = response.id.clone();
                                    let pending = self.pending_commands.read().await;
                                    if let Some(tx) = pending.get(&id) {
                                        let _ = tx.send(response).await;
                                    }
                                }
                                Err(e) => {
                                    println!("[DCS-Lua] Parse error: {} for: {}", e, trimmed);
                                }
                            }
                        }
                        Err(e) => {
                            println!("[DCS-Lua] Read error: {}", e);
                            break;
                        }
                    }
                }
                Some(cmd) = command_rx.recv() => {
                    let json = serde_json::to_string(&cmd).unwrap_or_default();
                    if write_tx.try_send(json).is_err() {
                        println!("[DCS-Lua] Dropped: Writer queue full/closed");
                    }
                }
                _ = shutdown.recv() => {
                    println!("[DCS-Lua] Connection shutdown");
                    break;
                }
            }
        }

        {
            let mut guard = self.active_writer.write().await;
            *guard = None;
        }

        drop(write_tx);
        let _ = write_task.await;
        println!("[DCS-Lua] DCS disconnected");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dcs_lua::protocol::CommSendPayload;

    #[tokio::test]
    async fn test_disconnected_state() {
        let (event_tx, _event_rx) = mpsc::channel::<DcsEvent>(8);
        let client = DcsLuaClient::new(event_tx);

        assert!(!client.is_connected().await);
    }

    #[tokio::test]
    async fn test_send_command_when_disconnected() {
        let (event_tx, _event_rx) = mpsc::channel::<DcsEvent>(8);
        let client = DcsLuaClient::new(event_tx);

        let result = client
            .send_command(DcsCommand::CommSend {
                id: "test_comm".to_string(),
                payload: CommSendPayload {
                    intent_id: Some("TEST_INTENT".to_string()),
                    key_sequence: None,
                    recipient: None,
                },
            })
            .await;

        assert!(matches!(result.unwrap_err(), DcsError::NotConnected));
    }
}
