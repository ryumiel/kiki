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
    active_writer: Arc<RwLock<Option<(u64, mpsc::Sender<String>)>>>,
}

impl DcsLuaServer {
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

    pub async fn send_command(&self, command: DcsCommand) -> Result<DcsResponse, String> {
        let write_tx = match self.active_writer.read().await.as_ref() {
            Some((_, tx)) => tx.clone(),
            None => return Err("Not connected".to_string()),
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
        mut command_rx: mpsc::Receiver<DcsCommand>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let addr = format!("127.0.0.1:{}", self.port);
        let listener = TcpListener::bind(&addr).await?;

        println!("[DCS-Lua] Server listening on {}", addr);

        let mut connection_id_counter: u64 = 0;

        loop {
            tokio::select! {
                result = listener.accept() => {
                    match result {
                        Ok((stream, peer)) => {
                            println!("[DCS-Lua] DCS connected from {}", peer);
                            connection_id_counter += 1;
                            let id = connection_id_counter;
                            
                            tokio::spawn(handle_connection_task(
                                id,
                                stream,
                                shutdown.resubscribe(),
                                self.event_tx.clone(),
                                self.pending_commands.clone(),
                                self.active_writer.clone(),
                            ));
                        }
                        Err(e) => {
                            println!("[DCS-Lua] Accept error: {}", e);
                        }
                    }
                }
                Some(cmd) = command_rx.recv() => {
                    let writer_guard = self.active_writer.read().await;
                    if let Some((_, tx)) = writer_guard.as_ref() {
                        let json = serde_json::to_string(&cmd).unwrap_or_default();
                        if tx.try_send(json).is_err() {
                            println!("[DCS-Lua] Dropped: Writer Queue Full/Closed");
                        }
                    } else {
                        println!("[DCS-Lua] Dropped: No active connection");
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
}

async fn handle_connection_task(
    id: u64,
    stream: TcpStream,
    mut shutdown: broadcast::Receiver<()>,
    event_tx: mpsc::Sender<DcsEvent>,
    pending_commands: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>,
    active_writer: Arc<RwLock<Option<(u64, mpsc::Sender<String>)>>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);

    let (write_tx, mut write_rx) = mpsc::channel::<String>(32);
    
    {
        let mut writer_guard = active_writer.write().await;
        *writer_guard = Some((id, write_tx));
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
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }

                        match IncomingMessage::parse(trimmed) {
                            Ok(IncomingMessage::Event(event)) => {
                                // For Response events, we need to BOTH forward to event loop AND resolve pending
                                if let DcsEvent::Response(ref response) = event {
                                    let id = response.id.clone();
                                    let pending = pending_commands.read().await;
                                    if let Some(tx) = pending.get(&id) {
                                        let _ = tx.send(response.clone()).await;
                                    }
                                }
                                let _ = event_tx.send(event).await;
                            }
                            Ok(IncomingMessage::Response(response)) => {
                                let id = response.id.clone();
                                let pending = pending_commands.read().await;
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

    // Cleanup active writer if we are still the active one
    {
        let mut writer_guard = active_writer.write().await;
        if let Some((current_id, _)) = writer_guard.as_ref() {
            if *current_id == id {
                *writer_guard = None;
            }
        }
    }
    
    let _ = write_task.await;
    println!("[DCS-Lua] DCS disconnected");

    Ok(())
}
