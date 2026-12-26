use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use tokio::io::AsyncReadExt;
#[cfg(test)]
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, mpsc, Notify, RwLock};

use super::protocol::{DcsCommand, DcsEvent, DcsResponse, IncomingMessage};
use super::DCS_LUA_DEFAULT_PORT;
use crate::error::DcsError;
use crate::producer::{
    parse_message, BridgeMessage, FrameDecoder, OwnerHandshake, ProducerEvent, ProducerSession,
};
use kiki_core::mission_context::{Binding, DispatchFence};
use log::{info, warn};

#[derive(Default)]
struct OutboundQueue {
    bytes: crate::producer::PeerQueue,
    bindings: std::collections::VecDeque<Option<Binding>>,
    started: bool,
}

impl OutboundQueue {
    #[cfg(test)]
    fn pending_bytes(&self) -> usize {
        self.bytes.pending_bytes()
    }
    fn invalidate(&mut self) {
        self.bytes.invalidate();
        self.bindings.clear();
        self.started = false;
    }
    fn is_invalid(&self) -> bool {
        self.bytes.is_invalid()
    }
    fn front(&self) -> Option<&[u8]> {
        self.bytes.front()
    }
    fn push_value(&mut self, message: &impl serde::Serialize) -> Result<(), DcsError> {
        self.bytes.push_value(message)?;
        self.bindings.push_back(None);
        Ok(())
    }
    fn push_command(&mut self, command: &DcsCommand) -> Result<(), DcsError> {
        match command {
            DcsCommand::Bound {
                expected_context,
                command,
            } => {
                self.bytes.push_value(command.as_ref())?;
                self.bindings.push_back(Some(expected_context.clone()));
                Ok(())
            }
            _ => self.push_value(command),
        }
    }
    fn advance(&mut self, count: usize) -> Result<(), DcsError> {
        let finished = self.front().is_some_and(|bytes| bytes.len() == count);
        self.bytes.advance(count)?;
        if finished {
            self.bindings.pop_front();
            self.started = false;
        } else if count > 0 {
            self.started = true;
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
struct OutboundWriter {
    queue: Arc<std::sync::Mutex<OutboundQueue>>,
    available: Arc<Notify>,
    failed: Arc<Notify>,
}

impl OutboundWriter {
    fn invalidate(&self) {
        self.queue.lock().expect("outbound queue").invalidate();
        self.available.notify_one();
        self.failed.notify_one();
    }

    fn send(&self, message: &impl serde::Serialize) -> Result<(), DcsError> {
        let result = self
            .queue
            .lock()
            .expect("outbound queue")
            .push_value(message);
        if result.is_err() {
            self.failed.notify_one();
        } else {
            self.available.notify_one();
        }
        result
    }

    fn send_command(&self, command: &DcsCommand) -> Result<(), DcsError> {
        let result = self
            .queue
            .lock()
            .expect("outbound queue")
            .push_command(command);
        if result.is_err() {
            self.failed.notify_one();
        } else {
            self.available.notify_one();
        }
        result
    }
}

/// Reserve terminal reporting capacity before admitting a producer connection.
/// Drop also covers external cancellation of the enclosing client future.
struct ConnectionGuard {
    writer: OutboundWriter,
    lost: Option<mpsc::OwnedPermit<DcsEvent>>,
    producer_connected: bool,
    dispatch_fence: Option<DispatchFence>,
    loss_revision: Option<u64>,
    loss_time: Option<(SystemTime, Instant)>,
}

impl ConnectionGuard {
    fn observe_loss(&mut self) {
        if self.producer_connected && self.loss_time.is_none() {
            self.loss_time = Some((SystemTime::now(), Instant::now()));
            self.loss_revision = self.dispatch_fence.as_ref().map(|fence| {
                fence
                    .lock()
                    .expect("context dispatch fence")
                    .withdraw_for_observation()
            });
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.writer.invalidate();
        self.observe_loss();
        if self.producer_connected {
            if let Some(permit) = self.lost.take() {
                let event = match self.loss_revision {
                    Some(revision) => ProducerEvent::Observed {
                        revision,
                        event: Box::new(ProducerEvent::Lost),
                    },
                    None => ProducerEvent::Lost,
                };
                let (wall, instant) = self.loss_time.expect("connected owner loss observed above");
                permit.send(DcsEvent::Producer(Box::new(ProducerEvent::Timed {
                    wall,
                    instant,
                    event: Box::new(event),
                })));
            }
        }
    }
}

pub struct DcsLuaClient {
    port: u16,
    event_tx: mpsc::Sender<DcsEvent>,
    pending_commands: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>,
    active_writer: Arc<RwLock<Option<OutboundWriter>>>,
    session_cache: std::sync::Mutex<Option<ProducerSession>>,
    dispatch_fence: Option<DispatchFence>,
}

impl DcsLuaClient {
    fn producer_observation(&self, event: ProducerEvent, invalidates: bool) -> DcsEvent {
        let (wall, instant) = (SystemTime::now(), Instant::now());
        let event = if let Some(fence) = &self.dispatch_fence {
            let revision = {
                let mut current = fence.lock().expect("context dispatch fence");
                if invalidates {
                    current.withdraw_for_observation()
                } else {
                    current.observation_revision
                }
            };
            ProducerEvent::Observed {
                revision,
                event: Box::new(event),
            }
        } else {
            event
        };
        DcsEvent::Producer(Box::new(ProducerEvent::Timed {
            wall,
            instant,
            event: Box::new(event),
        }))
    }
    /// Create a client with room for normal events and reserved owner-loss reporting.
    ///
    /// # Panics
    ///
    /// Panics if the event channel has fewer than two slots.
    pub fn new(event_tx: mpsc::Sender<DcsEvent>) -> Self {
        assert!(
            event_tx.max_capacity() >= 2,
            "DCS Lua event channel requires at least two slots"
        );
        Self {
            port: DCS_LUA_DEFAULT_PORT,
            event_tx,
            pending_commands: Arc::new(RwLock::new(HashMap::new())),
            active_writer: Arc::new(RwLock::new(None)),
            session_cache: std::sync::Mutex::new(None),
            dispatch_fence: None,
        }
    }

    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    pub fn with_dispatch_fence(mut self, fence: DispatchFence) -> Self {
        self.dispatch_fence = Some(fence);
        self
    }

    pub async fn is_connected(&self) -> bool {
        self.active_writer
            .read()
            .await
            .as_ref()
            .is_some_and(|writer| !writer.queue.lock().expect("outbound queue").is_invalid())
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

        let inner = match &command {
            DcsCommand::Bound { command, .. } => command.as_ref(),
            command => command,
        };
        let id = match inner {
            DcsCommand::Bound { .. } => return Err(DcsError::ContextChanged),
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

        if let Err(error) = write_tx.send_command(&command) {
            let mut pending = self.pending_commands.write().await;
            pending.remove(&id);
            return Err(error);
        }

        let result =
            tokio::time::timeout(std::time::Duration::from_secs(5), response_rx.recv()).await;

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
        info!("Client will connect to {}", addr);

        loop {
            tokio::select! {
                result = TcpStream::connect(&addr) => {
                    match result {
                        Ok(stream) => {
                            info!("Connected to DCS Lua server at {}", addr);
                            if self.handle_connection(stream, &mut shutdown, &mut command_rx).await {
                                return Ok(());
                            }
                            warn!("Disconnected from DCS Lua server, reconnecting...");
                        }
                        Err(e) => {
                            warn!("Connection failed: {}", e);
                        }
                    }
                }
                _ = shutdown.recv() => {
                    info!("Shutting down client");
                    return Ok(());
                }
                _ = self.event_tx.closed() => return Ok(()),
            }

            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                _ = shutdown.recv() => {
                    info!("Shutting down client");
                    return Ok(());
                }
                _ = self.event_tx.closed() => return Ok(()),
            }
        }
    }

    async fn handle_connection(
        &self,
        stream: TcpStream,
        shutdown: &mut broadcast::Receiver<()>,
        command_rx: &mut mpsc::Receiver<DcsCommand>,
    ) -> bool {
        let (mut reader, writer) = stream.into_split();

        let write_tx = OutboundWriter::default();
        let Ok(lost) = self.event_tx.clone().try_reserve_owned() else {
            return false;
        };
        let mut connection = ConnectionGuard {
            writer: write_tx.clone(),
            lost: Some(lost),
            producer_connected: false,
            dispatch_fence: self.dispatch_fence.clone(),
            loss_revision: None,
            loss_time: None,
        };
        let mut handshake = OwnerHandshake::new();
        let mut authority: Option<ProducerSession> = None;
        // One fresh challenge per TCP connection.
        if write_tx.send(handshake.hello()).is_err() {
            return false;
        }

        {
            let mut guard = self.active_writer.write().await;
            *guard = Some(write_tx.clone());
        }

        let writer_state = write_tx.clone();
        let write_task = async move {
            loop {
                writer_state.available.notified().await;
                loop {
                    let bytes = {
                        let queue = writer_state.queue.lock().expect("outbound queue");
                        if queue.is_invalid() {
                            return;
                        }
                        queue.front().map(<[u8]>::to_vec)
                    };
                    let Some(bytes) = bytes else {
                        break;
                    };
                    let mut offset = 0;
                    while offset < bytes.len() {
                        if writer.writable().await.is_err() {
                            writer_state.invalidate();
                            return;
                        }
                        let result = {
                            let current = self
                                .dispatch_fence
                                .as_ref()
                                .map(|fence| fence.lock().expect("context dispatch fence"));
                            let mut queue = writer_state.queue.lock().expect("outbound queue");
                            let expected = queue.bindings.front().and_then(Option::as_ref);
                            if !queue.started
                                && expected.is_some_and(|expected| {
                                    current
                                        .as_ref()
                                        .is_none_or(|current| !current.permits(expected))
                                })
                            {
                                let remaining = queue.front().map_or(0, <[u8]>::len);
                                let _ = queue.advance(remaining);
                                None
                            } else {
                                let result = writer.try_write(&bytes[offset..]);
                                if let Ok(count) = result {
                                    if queue.advance(count).is_err() {
                                        return;
                                    }
                                }
                                Some(result)
                            }
                        };
                        let Some(result) = result else {
                            self.reject_queued_command(&bytes).await;
                            break;
                        };
                        match result {
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                continue
                            }
                            Ok(0) | Err(_) => {
                                writer_state.invalidate();
                                return;
                            }
                            Ok(count) => {
                                offset += count;
                            }
                        }
                    }
                }
            }
        };
        tokio::pin!(write_task);

        let mut decoder = FrameDecoder::default();
        let mut read_buffer = [0_u8; 8192];
        let mut stopping = false;

        'connection: loop {
            tokio::select! {
                _ = &mut write_task => break,
                _ = self.event_tx.closed() => break,
                result = reader.read(&mut read_buffer) => {
                    match result {
                        Ok(0) => {
                            if let Err(error) = decoder.finish() {
                                warn!("Incomplete DCS Lua frame: {}", error);
                            }
                            break;
                        }
                        Ok(count) => {
                            let mut input = &read_buffer[..count];
                            while !input.is_empty() {
                                let body = match decoder.next_body(&mut input) {
                                    Ok(Some(body)) => body,
                                    Ok(None) => break,
                                    Err(error) => {
                                        warn!("Invalid DCS Lua frame: {}", error);
                                        break 'connection;
                                    }
                                };
                                let text = match std::str::from_utf8(&body) {
                                    Ok(text) => text,
                                    Err(error) => {
                                        warn!("Invalid DCS Lua UTF-8: {}", error);
                                        break 'connection;
                                    }
                                };
                                // Protocol-marked frames cannot fall back to the
                                // permissive legacy event parser on any error.
                                let value: serde_json::Value = match serde_json::from_str(text) {
                                    Ok(value) => value,
                                    Err(error) => {
                                        warn!("Invalid DCS Lua JSON: {}", error);
                                        break 'connection;
                                    }
                                };
                                if value.get("protocol").is_some() {
                                    let accepted = match parse_message(&body) {
                                        Ok(BridgeMessage::Welcome(welcome)) if authority.is_none() => {
                                            handshake.accept(&welcome).and_then(|owner| {
                                                connection.producer_connected = true;
                                                let cached = self.session_cache.lock().expect("producer session cache").take();
                                                authority = Some(match cached {
                                                    Some(session) => session.rebind(owner),
                                                    None => ProducerSession::new(owner),
                                                });
                                                self.event_tx.try_send(self.producer_observation(ProducerEvent::Connected(welcome), true))
                                                    .map_err(|_| DcsError::ProducerPeerInvalid)
                                            })
                                        }
                                        Ok(BridgeMessage::Update(update)) => authority
                                            .as_mut()
                                            .ok_or(DcsError::ProducerPeerInvalid)
                                            .and_then(|owner| {
                                                // Withdraw before queueing so older captures and
                                                // readers cannot regain revoked source authority.
                                                let invalidates = matches!(&update.update, crate::producer::OwnerChange::RegistrationRevoked { .. })
                                                    || matches!(&update.update, crate::producer::OwnerChange::PlayerBindingChanged { player_epoch, .. } if owner.player_epoch() != player_epoch.as_deref());
                                                owner.apply(&update)?;
                                                self.event_tx.try_send(self.producer_observation(ProducerEvent::Updated(update), invalidates))
                                                    .map_err(|_| DcsError::ProducerPeerInvalid)
                                            }),
                                        Ok(BridgeMessage::Envelope(envelope)) => authority
                                            .as_mut()
                                            .ok_or(DcsError::ProducerPeerInvalid)
                                            .and_then(|owner| {
                                                let registration_id = envelope.registration_id.clone().unwrap_or_default();
                                                let producer_id = envelope.producer_id.clone();
                                                let kind = envelope.kind;
                                                let was_incomplete = owner.stream_incomplete(&registration_id);
                                                let capture = owner.accept(envelope)?;
                                                if !was_incomplete && owner.stream_incomplete(&registration_id) {
                                                    self.event_tx.try_send(self.producer_observation(ProducerEvent::CoverageIncomplete {registration_id, producer_id, kind}, false))
                                                        .map_err(|_| DcsError::ProducerPeerInvalid)?;
                                                }
                                                if let Some(event) = capture {
                                                    let ended = matches!(&event, ProducerEvent::Lifecycle(envelope) if envelope.payload.get("phase").and_then(serde_json::Value::as_str) == Some("ended"));
                                                    self.event_tx.try_send(self.producer_observation(event, ended))
                                                        .map_err(|_| DcsError::ProducerPeerInvalid)?;
                                                }
                                                Ok(())
                                            }),
                                        _ => Err(DcsError::ProducerPeerInvalid),
                                    };
                                    if let Err(error) = accepted {
                                        warn!("Invalid DCS producer control: {}", error);
                                        break 'connection;
                                    }
                                    continue;
                                }
                                match IncomingMessage::parse(text) {
                                    Ok(IncomingMessage::Event(event)) => {
                                        // Resolve pending commands for Response events
                                        if let DcsEvent::Response(ref response) = *event {
                                            let id = response.id.clone();
                                            let pending = self.pending_commands.read().await;
                                            if let Some(tx) = pending.get(&id) {
                                                let _ = tx.try_send(response.clone());
                                            }
                                        }
                                        if self.event_tx.try_send(*event).is_err() {
                                            warn!("DCS Lua event consumer unavailable or full");
                                            break 'connection;
                                        }
                                    }
                                    Ok(IncomingMessage::Response(response)) => {
                                        let id = response.id.clone();
                                        let pending = self.pending_commands.read().await;
                                        if let Some(tx) = pending.get(&id) {
                                            let _ = tx.try_send(response);
                                        }
                                    }
                                    Err(e) => {
                                        warn!("Invalid DCS Lua message: {}", e);
                                        break 'connection;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            warn!("Read error: {}", e);
                            break;
                        }
                    }
                }
                Some(cmd) = command_rx.recv() => {
                    if let Err(error) = write_tx.send_command(&cmd) {
                        warn!("Invalid DCS Lua writer: {}", error);
                        break;
                    }
                }
                _ = write_tx.failed.notified() => { break; }
                _ = shutdown.recv() => {
                    info!("Connection shutdown");
                    stopping = true;
                    break;
                }
            }
        }

        connection.observe_loss();
        if let Some(mut owner) = authority {
            owner.invalidate();
            *self.session_cache.lock().expect("producer session cache") = Some(owner);
        }
        {
            let mut guard = self.active_writer.write().await;
            *guard = None;
        }

        write_tx.invalidate();
        drop(write_tx);
        // The scoped writer future is dropped with this connection, including
        // cancellation; no detached task can retain its socket or queued work.
        info!("DCS disconnected");
        stopping
    }

    async fn reject_queued_command(&self, bytes: &[u8]) {
        warn!("Queued DCS command rejected: context_changed");
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return;
        };
        let Some(id) = value.get("id").and_then(serde_json::Value::as_str) else {
            return;
        };
        let response = DcsResponse {
            id: id.into(),
            success: false,
            error: Some("context_changed".into()),
            data: None,
        };
        let sender = self.pending_commands.read().await.get(id).cloned();
        if let Some(sender) = sender {
            let _ = sender.try_send(response.clone());
        }
        let _ = self.event_tx.try_send(DcsEvent::Response(response));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dcs_lua::protocol::CommSendPayload;
    use std::time::Duration;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn queued_lua_actions_keep_the_full_binding_until_first_write() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (events, _received) = mpsc::channel(16);
        let (shutdown_tx, shutdown) = broadcast::channel(1);
        let (commands_tx, commands) = mpsc::channel(8);
        let mut context = kiki_core::mission_context::MissionContextReducer::default();
        context.active("mission", Some("pilot"));
        let mut client = DcsLuaClient::new(events)
            .with_port(listener.local_addr().unwrap().port())
            .with_dispatch_fence(context.dispatch_fence.clone());
        let task = tokio::spawn(async move { client.run(shutdown, commands).await });
        let (mut server, _) = listener.accept().await.unwrap();
        read_core_hello(&mut server).await;
        let previous = context.lifecycle.binding();
        commands_tx
            .try_send(DcsCommand::Bound {
                expected_context: previous.clone(),
                command: Box::new(DcsCommand::Ping {
                    id: "obsolete".into(),
                }),
            })
            .unwrap();
        // No await between queueing and observed invalidation on this executor.
        context.player_changed(Some("rio"));
        assert_eq!(previous.generation, context.lifecycle.generation);
        commands_tx
            .try_send(DcsCommand::Bound {
                expected_context: context.lifecycle.binding(),
                command: Box::new(DcsCommand::Ping {
                    id: "current".into(),
                }),
            })
            .unwrap();
        let body = tokio::time::timeout(Duration::from_secs(1), async {
            let mut bytes = Vec::new();
            loop {
                let byte = server.read_u8().await.unwrap();
                if byte == b'\n' {
                    break bytes;
                }
                bytes.push(byte);
            }
        })
        .await
        .unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sent["id"], "current");
        assert!(sent.get("expected_context").is_none());
        shutdown_tx.send(()).unwrap();
        task.await.unwrap().unwrap();
    }

    #[test]
    #[should_panic(expected = "DCS Lua event channel requires at least two slots")]
    fn constructor_rejects_a_single_slot_event_channel() {
        let (events, _received) = mpsc::channel(1);
        let _client = DcsLuaClient::new(events);
    }

    #[tokio::test]
    async fn shutdown_while_connected_stops_the_reconnect_loop() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (events, _received) = mpsc::channel(16);
        let (shutdown_tx, shutdown) = broadcast::channel(1);
        let (_commands_tx, commands) = mpsc::channel(1);
        let mut client = DcsLuaClient::new(events).with_port(listener.local_addr().unwrap().port());
        let task = tokio::spawn(async move { client.run(shutdown, commands).await });
        let (mut server, _) = listener.accept().await.unwrap();
        // Keep the peer open: shutdown must end an active read, not rely on EOF.
        tokio::time::timeout(Duration::from_secs(2), server.read_u8())
            .await
            .unwrap()
            .unwrap();
        shutdown_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_millis(500), task)
            .await
            .expect("active connection consumed shutdown without stopping run")
            .unwrap()
            .unwrap();
    }

    fn unknown_welcome(hello: &crate::producer::PeerHello) -> serde_json::Value {
        serde_json::json!({
            "protocol":1, "challenge":hello.challenge, "registration_id":"connection",
            "phase":"unknown", "epoch":null, "player_epoch":null,
            "lifecycle_sequence":0, "owner_snapshot": {
                "owner_control_sequence":0, "epoch":null, "player_epoch":null, "registrations":[]
            }
        })
    }

    async fn read_core_hello(server: &mut TcpStream) -> crate::producer::PeerHello {
        tokio::time::timeout(Duration::from_secs(2), async {
            let mut bytes = Vec::new();
            loop {
                let byte = server.read_u8().await.unwrap();
                if byte == b'\n' {
                    return serde_json::from_slice(&bytes).unwrap();
                }
                bytes.push(byte);
                assert!(bytes.len() < crate::producer::MAX_FRAME_BYTES);
            }
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn admitted_registration_revocation_fences_queued_references_before_reduction() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (event_tx, mut events) = mpsc::channel(8);
        let (shutdown_tx, shutdown) = broadcast::channel(1);
        let (_commands_tx, commands) = mpsc::channel(1);
        let mut context = kiki_core::mission_context::MissionContextReducer::default();
        context.active("E1", Some("pilot"));
        let mut client = DcsLuaClient::new(event_tx)
            .with_port(listener.local_addr().unwrap().port())
            .with_dispatch_fence(context.dispatch_fence.clone());
        let task = tokio::spawn(async move { client.run(shutdown, commands).await });
        let (mut server, _) = listener.accept().await.unwrap();
        let hello = read_core_hello(&mut server).await;
        let registration = serde_json::json!({"registration_id":"reference-source",
            "producer_id":"kiki_panel_state","stream_id":"state-stream","epoch":"E1","player_epoch":"pilot"});
        let welcome = serde_json::json!({"protocol":1,"challenge":hello.challenge,"registration_id":"core-peer",
            "phase":"active","epoch":"E1","player_epoch":"pilot","lifecycle_sequence":1,
            "owner_snapshot":{"owner_control_sequence":0,"epoch":"E1","player_epoch":"pilot","registrations":[registration.clone()]}});
        let capture = serde_json::json!({"protocol":1,"producer_id":"kiki_panel_state","registration_id":"reference-source",
            "epoch":"E1","stream_id":"state-stream","sequence":1,"player_epoch":"pilot","frame_id":null,
            "kind":"references","payload":{"source":"own_coalition_bullseye","available":true,"omitted_count":0,
                "limitations":[],"references":[{"id":"bullseye:2","label":"Own-coalition bullseye","kind":"bullseye",
                    "meaning":"fixed_reference","position":{"latitude_deg":36.2,"longitude_deg":-115.0,"altitude_m":null}}]}});
        let revoke = serde_json::json!({"protocol":1,"owner_control_sequence":1,
            "update":{"kind":"registration_revoked","registration":registration}});
        server
            .write_all(format!("{welcome}\n{capture}\n{revoke}\n").as_bytes())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while events.len() < 3 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // The adapter has admitted revocation, but no downstream event has
        // been reduced. A queued capture must not restore current read authority.
        let _connected = events.recv().await.unwrap();
        let DcsEvent::Producer(capture) = events.recv().await.unwrap() else {
            panic!("expected associated reference observation");
        };
        let ProducerEvent::Timed { event, .. } = *capture else {
            panic!("missing adapter clocks")
        };
        let ProducerEvent::Observed { revision, event } = *event else {
            panic!("expected observation fence");
        };
        assert!(matches!(*event, ProducerEvent::Capture { .. }));
        context.observation_revision = revision;
        assert_eq!(events.len(), 1, "revocation has not been reduced yet");
        assert!(
            !context.accepts_capture(Some("E1"), Some("pilot")),
            "queued references regained authority after adapter revocation"
        );
        assert!(
            !context.observation_is_current(),
            "HTTP reads must remain fenced before revocation reduction"
        );
        shutdown_tx.send(()).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn admitted_owner_changes_fence_sends_before_the_event_consumer_runs() {
        for revoked in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (event_tx, events) = mpsc::channel(16);
            let (shutdown_tx, shutdown) = broadcast::channel(1);
            let (commands_tx, commands) = mpsc::channel(8);
            let mut context = kiki_core::mission_context::MissionContextReducer::default();
            context.active("E1", Some("pilot"));
            let old = context.lifecycle.binding();
            let fence = context.dispatch_fence.clone();
            let mut client = DcsLuaClient::new(event_tx)
                .with_port(listener.local_addr().unwrap().port())
                .with_dispatch_fence(fence.clone());
            let task = tokio::spawn(async move { client.run(shutdown, commands).await });
            let (mut server, _) = listener.accept().await.unwrap();
            let hello = read_core_hello(&mut server).await;
            let registration = serde_json::json!({"registration_id":"state-registration", "producer_id":"kiki_panel_state",
            "stream_id":"state", "epoch":"E1", "player_epoch":"pilot"});
            let registrations = if revoked {
                vec![registration.clone()]
            } else {
                vec![]
            };
            let welcome = serde_json::json!({"protocol":1,"challenge":hello.challenge,"registration_id":"core-peer",
            "phase":"active","epoch":"E1","player_epoch":"pilot","lifecycle_sequence":1,
            "owner_snapshot":{"owner_control_sequence":0,"epoch":"E1","player_epoch":"pilot","registrations":registrations}});
            let update = if revoked {
                serde_json::json!({"kind":"registration_revoked","registration":registration})
            } else {
                serde_json::json!({"kind":"player_binding_changed","epoch":"E1","player_epoch":"rio"})
            };
            let change =
                serde_json::json!({"protocol":1,"owner_control_sequence":1,"update":update});
            server
                .write_all(format!("{welcome}\n{change}\n").as_bytes())
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    let observed = { fence.lock().unwrap().observation_revision };
                    if observed >= 2 {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                events.len(),
                2,
                "no reducer/Rio consumer has drained either observation"
            );
            assert!(!fence.lock().unwrap().permits(&old));
            commands_tx
                .try_send(DcsCommand::Bound {
                    expected_context: old,
                    command: Box::new(DcsCommand::Ping {
                        id: "obsolete".into(),
                    }),
                })
                .unwrap();
            commands_tx
                .try_send(DcsCommand::Ping {
                    id: "barrier".into(),
                })
                .unwrap();
            let bytes = tokio::time::timeout(Duration::from_secs(1), async {
                let mut bytes = Vec::new();
                loop {
                    let byte = server.read_u8().await.unwrap();
                    if byte == b'\n' {
                        break bytes;
                    }
                    bytes.push(byte);
                }
            })
            .await
            .unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["id"],
                "barrier"
            );
            shutdown_tx.send(()).unwrap();
            task.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn saturated_consumer_still_receives_ordered_owner_loss() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let (event_tx, mut events) = mpsc::channel(2);
        let client = Arc::new(DcsLuaClient::new(event_tx));
        let task_client = client.clone();
        let (_shutdown_tx, mut shutdown) = broadcast::channel(1);
        let (_commands_tx, mut commands) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            task_client
                .handle_connection(stream, &mut shutdown, &mut commands)
                .await
        });
        let hello = read_core_hello(&mut server).await;
        let mut bytes = serde_json::to_vec(&unknown_welcome(&hello)).unwrap();
        bytes.extend_from_slice(b"\n{\"type\":\"simulation_stop\",\"payload\":{}}\n");
        server.write_all(&bytes).await.unwrap();
        // Do not drain: Connected fills capture capacity, forcing teardown.
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!client.is_connected().await);
        assert!(matches!(
            timed_producer(events.try_recv().unwrap()),
            ProducerEvent::Connected(_)
        ));
        assert!(matches!(
            timed_producer(events.try_recv().unwrap()),
            ProducerEvent::Lost
        ));
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn closing_an_idle_consumer_releases_terminal_capacity_and_finishes_draining() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (event_tx, mut events) = mpsc::channel(4);
        let mut client =
            DcsLuaClient::new(event_tx).with_port(listener.local_addr().unwrap().port());
        let (_shutdown_tx, shutdown) = broadcast::channel(1);
        let (_commands_tx, commands) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            let result = client.run(shutdown, commands).await;
            (result, client)
        });
        let (mut server, _) = listener.accept().await.unwrap();
        let hello = read_core_hello(&mut server).await;
        let mut bytes = serde_json::to_vec(&unknown_welcome(&hello)).unwrap();
        bytes.push(b'\n');
        server.write_all(&bytes).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .map(timed_producer),
            Some(ProducerEvent::Connected(_))
        ));
        // Keep the peer and shutdown sender alive with no further traffic.
        events.close();
        let (result, client) = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        result.unwrap();
        assert!(!client.is_connected().await);
        assert!(matches!(
            events.recv().await.map(timed_producer),
            Some(ProducerEvent::Lost)
        ));
        assert!(tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn cancellation_releases_writer_socket_and_reports_owner_loss() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let (event_tx, mut events) = mpsc::channel(4);
        let client = Arc::new(DcsLuaClient::new(event_tx));
        let task_client = client.clone();
        let (_shutdown_tx, mut shutdown) = broadcast::channel(1);
        let (_commands_tx, mut commands) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            task_client
                .handle_connection(stream, &mut shutdown, &mut commands)
                .await
        });
        let hello = read_core_hello(&mut server).await;
        let mut bytes = serde_json::to_vec(&unknown_welcome(&hello)).unwrap();
        bytes.push(b'\n');
        server.write_all(&bytes).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .map(timed_producer),
            Some(ProducerEvent::Connected(_))
        ));
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!client.is_connected().await);
        assert!(matches!(
            timed_producer(events.try_recv().unwrap()),
            ProducerEvent::Lost
        ));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), server.read_u8())
                .await
                .unwrap()
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }

    fn timed_producer(event: DcsEvent) -> ProducerEvent {
        let DcsEvent::Producer(event) = event else {
            panic!("expected producer event")
        };
        let ProducerEvent::Timed { event, .. } = *event else {
            panic!("expected adapter timestamp")
        };
        *event
    }

    async fn owner_fixture(
        responses: impl FnOnce(&crate::producer::PeerHello) -> Vec<serde_json::Value>,
    ) -> (String, Vec<DcsEvent>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let (event_tx, mut events) = mpsc::channel(16);
        let client = DcsLuaClient::new(event_tx);
        let (_shutdown_tx, mut shutdown) = broadcast::channel(1);
        let (_command_tx, mut commands) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            client
                .handle_connection(stream, &mut shutdown, &mut commands)
                .await;
        });
        let hello = read_core_hello(&mut server).await;
        hello.validate().unwrap();
        let mut bytes = Vec::new();
        for response in responses(&hello) {
            serde_json::to_writer(&mut bytes, &response).unwrap();
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(b"{\"type\":\"simulation_stop\",\"payload\":{}}\n");
        let _ = server.write_all(&bytes).await;
        let _ = server.shutdown().await;
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        let mut received = Vec::new();
        while let Ok(event) = events.try_recv() {
            received.push(event);
        }
        (hello.challenge, received)
    }

    #[tokio::test]
    async fn challenged_unknown_welcome_does_not_admit_unassociated_telemetry() {
        let (first, events) = owner_fixture(|hello| {
            vec![
                unknown_welcome(hello),
                serde_json::json!({"type":"telemetry","payload":{"mach_number":0.5}}),
            ]
        })
        .await;
        let mut events = events.into_iter().map(timed_producer);
        assert!(matches!(events.next(), Some(ProducerEvent::Connected(_))));
        assert!(matches!(events.next(), Some(ProducerEvent::Lost)));
        assert!(events.next().is_none());
        let (second, _) = owner_fixture(|hello| vec![unknown_welcome(hello)]).await;
        assert_ne!(first, second, "reconnect reused the owner challenge");
    }

    #[tokio::test]
    async fn invalid_owner_control_closes_without_legacy_fallback() {
        for case in 0..6 {
            let (_, events) = owner_fixture(|hello| {
                let mut welcome = unknown_welcome(hello);
                match case {
                    0 => { welcome["challenge"] = "stale".into(); vec![welcome] }
                    1 => { welcome["owner_snapshot"] = serde_json::Value::Null; vec![welcome] }
                    2 => vec![welcome.clone(), welcome],
                    3 => vec![serde_json::json!({"protocol":1,"owner_control_sequence":1,"update":{"kind":"player_binding_changed","epoch":"forged","player_epoch":null}})],
                    4 => vec![welcome, serde_json::json!({"protocol":1,"owner_control_sequence":3,"update":{"kind":"player_binding_changed","epoch":"forged","player_epoch":null}})],
                    _ => vec![serde_json::json!({"protocol":1,"type":"telemetry","payload":{}})],
                }
            }).await;
            assert!(
                events
                    .iter()
                    .all(|event| matches!(event, DcsEvent::Producer(_))),
                "invalid owner case {case} published compatibility data"
            );
        }
    }

    #[test]
    fn outgoing_byte_overflow_invalidates_peer_and_releases_queued_memory() {
        let writer = OutboundWriter::default();
        let message = "x".repeat(60_000);
        for _ in 0..4 {
            writer.send(&message).unwrap();
        }
        assert!(writer.queue.lock().unwrap().pending_bytes() <= crate::producer::MAX_QUEUE_BYTES);
        assert!(matches!(
            writer.send(&message),
            Err(DcsError::ProducerQueueFull { .. })
        ));
        assert!(matches!(
            writer.send(&"small"),
            Err(DcsError::ProducerPeerInvalid)
        ));
        assert_eq!(writer.queue.lock().unwrap().pending_bytes(), 0);
    }

    #[test]
    fn outgoing_oversize_frame_permanently_invalidates_peer() {
        let writer = OutboundWriter::default();
        assert!(matches!(
            writer.send(&"x".repeat(crate::producer::MAX_FRAME_BYTES)),
            Err(DcsError::ProducerFrameTooLarge { .. })
        ));
        assert!(matches!(
            writer.send(&"small"),
            Err(DcsError::ProducerPeerInvalid)
        ));
    }

    async fn receive_fixture(bytes: &[u8], chunk_size: usize) -> Vec<DcsEvent> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let (event_tx, mut events) = mpsc::channel(16);
        let client = Arc::new(DcsLuaClient::new(event_tx));
        let task_client = client.clone();
        let (_shutdown_tx, mut shutdown) = broadcast::channel(1);
        let (_command_tx, mut commands) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            task_client
                .handle_connection(stream, &mut shutdown, &mut commands)
                .await;
        });
        for chunk in bytes.chunks(chunk_size) {
            if server.write_all(chunk).await.is_err() {
                break;
            }
        }
        let _ = server.shutdown().await;
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert!(!client.is_connected().await);
        let mut received = Vec::new();
        while let Ok(event) = events.try_recv() {
            received.push(event);
        }
        received
    }

    #[tokio::test]
    async fn unassociated_telemetry_never_reaches_the_runtime_before_welcome() {
        let bytes = b"{\"type\":\"telemetry\",\"payload\":{\"mach_number\":0.5}}\n";
        for chunk_size in [1, bytes.len()] {
            assert!(receive_fixture(bytes, chunk_size).await.is_empty());
        }
    }

    #[tokio::test]
    async fn fragmented_and_coalesced_lifecycle_frames_still_deliver() {
        let bytes = b"{\"type\":\"mission_change\",\"payload\":{}}\n{\"type\":\"simulation_stop\",\"payload\":{}}\n";
        for chunk_size in [1, bytes.len()] {
            let events = receive_fixture(bytes, chunk_size).await;
            assert_eq!(events.len(), 2);
            assert!(matches!(events[0], DcsEvent::MissionChange { .. }));
            assert!(matches!(events[1], DcsEvent::SimulationStop { .. }));
        }
    }

    #[tokio::test]
    async fn malformed_or_oversize_peer_cannot_continue_with_later_valid_frames() {
        let valid = b"{\"type\":\"simulation_stop\",\"payload\":{}}\n";
        for invalid in [
            b"{bad}\n".to_vec(),
            vec![0xff, b'\n'],
            vec![b' '; crate::producer::MAX_FRAME_BYTES],
        ] {
            let bytes = [invalid, valid.to_vec()].concat();
            assert!(receive_fixture(&bytes, 8192).await.is_empty());
        }
        assert!(receive_fixture(b"{\"type\":\"simulation_stop\"", 1)
            .await
            .is_empty());
    }

    #[tokio::test]
    async fn command_dispatch_does_not_discard_a_partial_received_frame() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let (event_tx, mut events) = mpsc::channel(4);
        let client = Arc::new(DcsLuaClient::new(event_tx));
        let task_client = client.clone();
        let (_shutdown_tx, mut shutdown) = broadcast::channel(1);
        let (command_tx, mut commands) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            task_client
                .handle_connection(stream, &mut shutdown, &mut commands)
                .await;
        });
        server.write_all(b"{\"type\":").await.unwrap();
        command_tx
            .send(DcsCommand::Ping {
                id: "test-ping".into(),
            })
            .await
            .unwrap();
        // Wait for the command to cross the other select branch without sleeps.
        let mut byte = [0_u8; 1];
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                server.read_exact(&mut byte).await.unwrap();
                if byte[0] == b'\n' {
                    break;
                }
            }
        })
        .await
        .unwrap();
        server
            .write_all(b"\"simulation_stop\",\"payload\":{}}\n")
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap(),
            Some(DcsEvent::SimulationStop { .. })
        ));
        server.shutdown().await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
    }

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
                    audience: None,
                    intent_id: Some("TEST_INTENT".to_string()),
                    key_sequence: None,
                    recipient: None,
                },
            })
            .await;

        assert!(matches!(result.unwrap_err(), DcsError::NotConnected));
    }
}
