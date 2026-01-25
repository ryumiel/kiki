use std::collections::HashMap;
use std::sync::Arc;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, RwLock};

use super::protocol::{DcsCommand, DcsEvent, DcsResponse, IncomingMessage};
use super::DCS_LUA_DEFAULT_PORT;

#[derive(Default)]
struct ActiveWriters {
    hook: Option<(u64, mpsc::Sender<String>)>,
    export: Option<(u64, mpsc::Sender<String>)>,
}

#[derive(Clone, Copy)]
enum CommandTarget {
    Hook,
    Export,
    Both,
}

pub struct DcsLuaServer {
    port: u16,
    event_tx: mpsc::Sender<DcsEvent>,
    pending_commands: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>,
    active_writers: Arc<RwLock<ActiveWriters>>,
}

impl DcsLuaServer {
    pub fn new(event_tx: mpsc::Sender<DcsEvent>) -> Self {
        Self {
            port: DCS_LUA_DEFAULT_PORT,
            event_tx,
            pending_commands: Arc::new(RwLock::new(HashMap::new())),
            active_writers: Arc::new(RwLock::new(ActiveWriters::default())),
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub async fn is_connected(&self) -> bool {
        let writers = self.active_writers.read().await;
        writers.hook.is_some() || writers.export.is_some()
    }

    fn command_target(command: &DcsCommand) -> CommandTarget {
        match command {
            DcsCommand::DeviceAction { .. } => CommandTarget::Export,
            DcsCommand::QueryState { .. } => CommandTarget::Hook,
            DcsCommand::JesterCommand { .. } => CommandTarget::Export,
            DcsCommand::CommSend { .. } => CommandTarget::Hook,
            DcsCommand::Ping { .. } => CommandTarget::Both,
        }
    }

    async fn writers_for_command(&self, command: &DcsCommand) -> Vec<(u64, mpsc::Sender<String>)> {
        let target = Self::command_target(command);
        let writers = self.active_writers.read().await;

        match target {
            CommandTarget::Hook => writers
                .hook
                .as_ref()
                .map(|(id, tx)| vec![(*id, tx.clone())])
                .unwrap_or_default(),
            CommandTarget::Export => writers
                .export
                .as_ref()
                .map(|(id, tx)| vec![(*id, tx.clone())])
                .unwrap_or_default(),
            CommandTarget::Both => {
                let mut selected = Vec::new();
                if let Some((id, tx)) = writers.hook.as_ref() {
                    selected.push((*id, tx.clone()));
                }
                if let Some((id, tx)) = writers.export.as_ref() {
                    if selected.iter().all(|(existing_id, _)| *existing_id != *id) {
                        selected.push((*id, tx.clone()));
                    }
                }
                selected
            }
        }
    }

    pub async fn send_command(&self, command: DcsCommand) -> Result<DcsResponse, String> {
        let writers = self.writers_for_command(&command).await;
        if writers.is_empty() {
            return Err("Not connected".to_string());
        }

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
        let mut sent = false;
        for (_, write_tx) in writers {
            if write_tx.send(json.clone()).await.is_ok() {
                sent = true;
            }
        }

        if !sent {
            let mut pending = self.pending_commands.write().await;
            pending.remove(&id);
            return Err("Failed to send command".to_string());
        }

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
                                self.active_writers.clone(),
                            ));
                        }
                        Err(e) => {
                            println!("[DCS-Lua] Accept error: {}", e);
                        }
                    }
                }
                Some(cmd) = command_rx.recv() => {
                    let writers = self.writers_for_command(&cmd).await;
                    if writers.is_empty() {
                        println!("[DCS-Lua] Dropped: No active connection");
                        continue;
                    }

                    let json = serde_json::to_string(&cmd).unwrap_or_default();
                    for (_, tx) in writers {
                        if tx.try_send(json.clone()).is_err() {
                            println!("[DCS-Lua] Dropped: Writer Queue Full/Closed");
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
}

async fn handle_connection_task(
    id: u64,
    stream: TcpStream,
    mut shutdown: broadcast::Receiver<()>,
    event_tx: mpsc::Sender<DcsEvent>,
    pending_commands: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>,
    active_writers: Arc<RwLock<ActiveWriters>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (reader, mut writer) = stream.into_split();
    let mut reader = BufReader::new(reader);

    let (write_tx, mut write_rx) = mpsc::channel::<String>(32);
    let mut assigned_hook = false;
    let mut assigned_export = false;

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
                                if let DcsEvent::Hello(payload) = &event {
                                    let source = payload.source.as_deref().unwrap_or("dcs");
                                    let mut writer_guard = active_writers.write().await;
                                    match source {
                                        "dcs_hook" => {
                                            writer_guard.hook = Some((id, write_tx.clone()));
                                            assigned_hook = true;
                                        }
                                        "dcs_export" => {
                                            writer_guard.export = Some((id, write_tx.clone()));
                                            assigned_export = true;
                                        }
                                        "dcs" => {
                                            writer_guard.hook = Some((id, write_tx.clone()));
                                            writer_guard.export = Some((id, write_tx.clone()));
                                            assigned_hook = true;
                                            assigned_export = true;
                                        }
                                        _ => {
                                            println!(
                                                "[DCS-Lua] Unknown hello source '{}', defaulting to both",
                                                source
                                            );
                                            writer_guard.hook = Some((id, write_tx.clone()));
                                            writer_guard.export = Some((id, write_tx.clone()));
                                            assigned_hook = true;
                                            assigned_export = true;
                                        }
                                    }
                                }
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
        let mut writer_guard = active_writers.write().await;
        if assigned_hook {
            if let Some((current_id, _)) = writer_guard.hook.as_ref() {
                if *current_id == id {
                    writer_guard.hook = None;
                }
            }
        }
        if assigned_export {
            if let Some((current_id, _)) = writer_guard.export.as_ref() {
                if *current_id == id {
                    writer_guard.export = None;
                }
            }
        }
    }
    
    let _ = write_task.await;
    println!("[DCS-Lua] DCS disconnected");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dcs_lua::protocol::{CommSendPayload, DeviceActionPayload};

    #[test]
    fn test_command_routing() {
        let comm_send = DcsCommand::CommSend {
            id: "test_comm".to_string(),
            payload: CommSendPayload {
                intent_id: Some("TEST_INTENT".to_string()),
                key_sequence: None,
                recipient: None,
            },
        };
        match DcsLuaServer::command_target(&comm_send) {
            CommandTarget::Hook => {}
            _ => panic!("CommSend should route to Hook"),
        }

        let device_action = DcsCommand::DeviceAction {
            id: "test_device".to_string(),
            payload: DeviceActionPayload {
                device: 1,
                command: 100,
                value: Some(1.0),
            },
        };
        match DcsLuaServer::command_target(&device_action) {
            CommandTarget::Export => {}
            _ => panic!("DeviceAction should route to Export"),
        }
    }
}
