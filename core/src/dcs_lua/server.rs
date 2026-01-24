use std::collections::HashMap;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, RwLock};

use super::protocol::{DcsCommand, DcsEvent, DcsResponse, IncomingMessage};
use super::DCS_LUA_DEFAULT_PORT;

pub struct DcsLuaServer {
    port: u16,
    event_tx: mpsc::Sender<DcsEvent>,
    pending_commands: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>,
    write_tx: Option<mpsc::Sender<String>>,
    connected: Arc<RwLock<bool>>,
}

impl DcsLuaServer {
    pub fn new(event_tx: mpsc::Sender<DcsEvent>) -> Self {
        Self {
            port: DCS_LUA_DEFAULT_PORT,
            event_tx,
            pending_commands: Arc::new(RwLock::new(HashMap::new())),
            write_tx: None,
            connected: Arc::new(RwLock::new(false)),
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub async fn is_connected(&self) -> bool {
        *self.connected.read().await
    }

    pub async fn send_command(&self, command: DcsCommand) -> Result<DcsResponse, String> {
        let write_tx = match &self.write_tx {
            Some(tx) => tx.clone(),
            None => return Err("Not connected to DCS".to_string()),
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

        let json = serde_json::to_string(&command).map_err(|e| e.to_string())?;
        write_tx
            .send(json)
            .await
            .map_err(|_| "Failed to send command".to_string())?;

        let response = tokio::time::timeout(std::time::Duration::from_secs(5), response_rx.recv())
            .await
            .map_err(|_| "Command timeout".to_string())?
            .ok_or_else(|| "No response received".to_string())?;

        {
            let mut pending = self.pending_commands.write().await;
            pending.remove(&id);
        }

        Ok(response)
    }

    pub async fn run(
        &mut self,
        mut shutdown: broadcast::Receiver<()>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let addr = format!("127.0.0.1:{}", self.port);
        let listener = TcpListener::bind(&addr).await?;

        println!("[DCS-Lua] Server listening on {}", addr);

        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((stream, peer)) => {
                            println!("[DCS-Lua] DCS connected from {}", peer);
                            *self.connected.write().await = true;

                            let conn_result = self.handle_connection(stream, shutdown.resubscribe()).await;

                            *self.connected.write().await = false;
                            self.write_tx = None;

                            if let Err(e) = conn_result {
                                println!("[DCS-Lua] Connection error: {}", e);
                            }
                            println!("[DCS-Lua] DCS disconnected");
                        }
                        Err(e) => {
                            println!("[DCS-Lua] Accept error: {}", e);
                        }
                    }
                }
                _ = shutdown.recv() => {
                    println!("[DCS-Lua] Shutting down server");
                    break;
                }
            }
        }

        Ok(())
    }

    async fn handle_connection(
        &mut self,
        stream: TcpStream,
        mut shutdown: broadcast::Receiver<()>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let (reader, mut writer) = stream.into_split();
        let mut reader = BufReader::new(reader);

        let (write_tx, mut write_rx) = mpsc::channel::<String>(32);
        self.write_tx = Some(write_tx);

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
                        Ok(0) => break,
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.is_empty() {
                                continue;
                            }

                            match IncomingMessage::parse(trimmed) {
                                Ok(IncomingMessage::Event(event)) => {
                                    let _ = self.event_tx.send(event).await;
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
                _ = shutdown.recv() => {
                    println!("[DCS-Lua] Connection shutdown");
                    break;
                }
            }
        }

        drop(self.write_tx.take());
        let _ = write_task.await;

        Ok(())
    }
}
