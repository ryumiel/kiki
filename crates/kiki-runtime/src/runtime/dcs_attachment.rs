use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};

use crate::supervisor::RioLaunchRetirement;

pub(super) const TOKEN_PREFIX: &str = "integration-dcs:";

// Core owns authorization for the scoped attachment. Its list mirrors the
// existing Go DCS action surface, never the generic Core command namespace.
pub(crate) const SCOPED_INTENTS: &[&str] = &[
    "COMMS.TANKER_REQUEST_REFUEL",
    "COMMS.AWACS_DECLARE",
    "COMMS.AWACS_PICTURE",
    "COMMS.BALL_CALL",
    "COMMS.MARSHAL_CHECKIN",
    "COMMS.GROUND_POWER_ON",
    "COMMS.ATC_INBOUND",
    "CHK.STARTUP",
    "CHK.TAKEOFF",
    "CHK.LANDING",
    "CHK.REFUEL",
    "JESTER.RADAR_TWS",
    "JESTER.RADAR_RWS",
    "JESTER.RADAR_PULSE_STT",
    "JESTER.RADAR_PD_STT",
    "JESTER.RADAR_SPOTLIGHT",
    "JESTER.RADAR_MODE_AUTO",
    "JESTER.RADAR_BREAK_LOCK",
    "JESTER.WEAPON_PHOENIX",
    "JESTER.WEAPON_SPARROW",
    "JESTER.WEAPON_SIDEWINDER",
    "JESTER.WEAPON_GUN",
    "JESTER.NAV_TACAN",
    "JESTER.NAV_WPT_NEXT",
    "JESTER.NAV_WPT_PREV",
    "JESTER.DATALINK_ON",
    "JESTER.DATALINK_OFF",
    "JESTER.CM_CHAFF",
    "JESTER.CM_FLARE",
    "JESTER.CM_ECM",
    "JESTER.SILENCE",
    "JESTER.UNSILENCE",
    "JESTER.CREW_EJECT_WARNING",
    "JESTER.LANTIRN_AUTO_DESIGNATE_ON",
    "JESTER.LANTIRN_AUTO_DESIGNATE_OFF",
    "JESTER.PAUSE",
    "JESTER.RESUME",
    "JESTER.LANTIRN_TRACK_UNIT",
    "JESTER.LANTIRN_TRACK_ZONE",
    "JESTER.LANTIRN_STOP_TRACKING",
    "JESTER.TUNE_ARC182_PRESET",
    "JESTER.TUNE_TACAN",
];

pub(crate) fn rejection_reason(
    request: &kiki_core::contracts::ToolRequest,
) -> Option<&'static str> {
    if !SCOPED_INTENTS.contains(&request.intent.as_str()) {
        return Some("INTENT_UNKNOWN");
    }
    if request.version != kiki_core::contracts::CONTRACT_VERSION {
        return Some("INVALID_ARGUMENTS");
    }
    if request.context_id != "rio-context-v1"
        || request.expected_context.as_ref().is_none_or(|binding| {
            binding.core_instance_id.is_empty()
                || binding.mission_id.as_deref().is_none_or(str::is_empty)
        })
    {
        return Some("context_changed");
    }
    None
}

#[cfg(test)]
#[test]
fn scoped_intents_match_the_existing_go_action_surface() {
    let source = include_str!("../../../../kiki-rio/internal/voice/dcs_turn.go");
    let mut advertised = Vec::new();
    for name in ["dcsComms", "dcsChecklists", "dcsJester"] {
        let declaration = format!("var {name} = []string{{");
        let (_, body) = source.split_once(&declaration).unwrap();
        let (body, _) = body.split_once('}').unwrap();
        advertised.extend(body.split('"').skip(1).step_by(2));
    }
    assert_eq!(advertised, SCOPED_INTENTS);
}

#[cfg(test)]
#[test]
fn scoped_requests_require_an_allowed_intent_and_bound_mission() {
    use kiki_core::{contracts::ToolRequest, mission_context::Binding};
    let mut request = ToolRequest {
        intent: SCOPED_INTENTS[0].into(),
        version: kiki_core::contracts::CONTRACT_VERSION.into(),
        context_id: "rio-context-v1".into(),
        expected_context: None,
        payload: None,
        trace_id: None,
        timestamp: None,
    };
    assert_eq!(rejection_reason(&request), Some("context_changed"));
    request.expected_context = Some(Binding {
        core_instance_id: "fixture-core".into(),
        mission_id: Some("fixture-mission".into()),
        generation: 1,
        player_revision: 1,
    });
    assert_eq!(rejection_reason(&request), None);
    request.context_id = "generic".into();
    assert_eq!(rejection_reason(&request), Some("context_changed"));
    request.intent = "SYS.END_SESSION".into();
    assert_eq!(rejection_reason(&request), Some("INTENT_UNKNOWN"));
}

/// Each Integration Core owns its own issuer. A grant exists only while the
/// supervisor's verified attachment and its exact launch remain active.
#[derive(Default)]
pub(crate) struct DcsAttachmentIssuer {
    current: Mutex<Option<Arc<DcsAttachmentGrant>>>,
    events: Arc<OnceLock<tokio::sync::mpsc::Sender<OwnedDcsEvent>>>,
}

#[cfg_attr(
    not(all(any(windows, target_os = "macos"), feature = "audio-hardware")),
    allow(dead_code)
)]
pub(super) enum OwnedDcsEvent {
    Ready(Arc<DcsAttachmentGrant>),
    Transcript {
        grant: Arc<DcsAttachmentGrant>,
        text: String,
        speaker: String,
        is_final: bool,
    },
}

pub(crate) struct DcsAttachmentGrant {
    token: String,
    active: tokio::sync::watch::Sender<bool>,
    launch: RioLaunchRetirement,
    verify_peer: Box<dyn Fn(SocketAddr, SocketAddr, CoreDcsEndpoint) -> bool + Send + Sync>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    events: Arc<OnceLock<tokio::sync::mpsc::Sender<OwnedDcsEvent>>>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    ready_notified: std::sync::atomic::AtomicBool,
}

#[derive(Clone, Copy)]
pub(crate) enum CoreDcsEndpoint {
    Control,
    State,
}

impl DcsAttachmentIssuer {
    pub(super) fn set_event_sink(&self, sink: tokio::sync::mpsc::Sender<OwnedDcsEvent>) {
        let _ = self.events.set(sink);
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn issue(
        &self,
        launch: RioLaunchRetirement,
        verify_peer: impl Fn(SocketAddr, SocketAddr, CoreDcsEndpoint) -> bool + Send + Sync + 'static,
    ) -> io::Result<DcsAttachmentLease> {
        let mut current = self.current.lock().unwrap_or_else(|err| err.into_inner());
        if current
            .as_ref()
            .is_some_and(|grant| grant.admit(|| ()).is_ok())
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "DCS attachment is active",
            ));
        }
        let grant = Arc::new(DcsAttachmentGrant {
            token: format!("{TOKEN_PREFIX}{}", uuid::Uuid::new_v4().simple()),
            active: tokio::sync::watch::channel(true).0,
            launch,
            verify_peer: Box::new(verify_peer),
            events: self.events.clone(),
            ready_notified: std::sync::atomic::AtomicBool::new(false),
        });
        grant.admit(|| ())?;
        *current = Some(grant.clone());
        Ok(DcsAttachmentLease(grant))
    }

    pub(crate) fn authenticate(
        &self,
        token: &str,
        socket: (SocketAddr, SocketAddr),
    ) -> Option<Arc<DcsAttachmentGrant>> {
        self.authenticate_endpoint(token, socket, CoreDcsEndpoint::Control)
    }

    fn authenticate_endpoint(
        &self,
        token: &str,
        (local, peer): (SocketAddr, SocketAddr),
        endpoint: CoreDcsEndpoint,
    ) -> Option<Arc<DcsAttachmentGrant>> {
        let current = self.current.lock().unwrap_or_else(|err| err.into_inner());
        let grant = current.as_ref()?;
        if !kiki_core::ipc_token::verify_token(&grant.token, token)
            || !(grant.verify_peer)(local, peer, endpoint)
        {
            return None;
        }
        grant.admit(|| grant.clone()).ok()
    }

    pub(super) fn scoped_http_reads(
        self: &Arc<Self>,
    ) -> Arc<kiki_api::server::ScopedRioReadPolicy> {
        let issuer = self.clone();
        Arc::new(move |token, local, peer| {
            issuer
                .authenticate_endpoint(token, (local, peer), CoreDcsEndpoint::State)
                .map(|grant| grant as Arc<dyn kiki_api::server::ScopedRioReadGrant>)
        })
    }
}

impl DcsAttachmentGrant {
    pub(super) fn poll_active<T>(
        &self,
        progress: impl FnOnce() -> std::task::Poll<T>,
    ) -> std::task::Poll<Option<T>> {
        match self.admit(progress) {
            Ok(progress) => progress.map(Some),
            Err(_) => std::task::Poll::Ready(None),
        }
    }
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn report_voice_message(
        self: &Arc<Self>,
        message: &serde_json::Value,
        operation: Option<&str>,
    ) -> io::Result<()> {
        if !matches!(message["type"].as_str(), Some("reply" | "transcript")) {
            return Ok(());
        }
        let Some(events) = self.events.get() else {
            return Ok(());
        };
        self.admit(|| {
            use std::sync::atomic::Ordering;
            let event = match message["type"].as_str() {
                Some("reply") if message["request_id"] == 2 && message["result"] == "ok" => {
                    if self.ready_notified.swap(true, Ordering::AcqRel) {
                        return;
                    }
                    OwnedDcsEvent::Ready(self.clone())
                }
                Some("transcript")
                    if operation.is_some() && message["operation_id"].as_str() == operation =>
                {
                    let (Some(text), Some(speaker), Some(is_final)) = (
                        message["text"].as_str(),
                        message["speaker"].as_str(),
                        message["final"].as_bool(),
                    ) else {
                        return;
                    };
                    OwnedDcsEvent::Transcript {
                        grant: self.clone(),
                        text: text.into(),
                        speaker: if speaker == "rio" { "kiki" } else { speaker }.into(),
                        is_final,
                    }
                }
                _ => return,
            };
            if let Err(error) = events.try_send(event) {
                if matches!(error.into_inner(), OwnedDcsEvent::Ready(_)) {
                    self.ready_notified.store(false, Ordering::Release);
                }
                log::warn!("owned DCS event could not be queued");
            }
        })
    }
    pub(crate) fn owns(&self, (local, peer): (SocketAddr, SocketAddr)) -> bool {
        (self.verify_peer)(local, peer, CoreDcsEndpoint::Control)
    }
    pub(crate) fn admit<T>(&self, work: impl FnOnce() -> T) -> io::Result<T> {
        self.launch.while_active(|| {
            let active = self.active.borrow();
            if *active {
                Ok(work())
            } else {
                Err(io::ErrorKind::NotConnected.into())
            }
        })
    }

    pub(crate) async fn retired(&self) {
        let mut active = self.active.subscribe();
        let mut launch = self.launch.clone();
        tokio::select! {
            _ = active.wait_for(|active| !*active) => {},
            _ = launch.retired() => {},
        }
    }
}

impl kiki_api::server::ScopedRioReadGrant for DcsAttachmentGrant {
    fn while_active(&self, effect: &mut dyn FnMut()) -> bool {
        self.admit(effect).is_ok()
    }

    fn retired(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(DcsAttachmentGrant::retired(self))
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) struct DcsAttachmentLease(Arc<DcsAttachmentGrant>);

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl DcsAttachmentLease {
    pub(crate) fn token(&self) -> &str {
        &self.0.token
    }

    pub(crate) fn weak_grant(&self) -> std::sync::Weak<DcsAttachmentGrant> {
        Arc::downgrade(&self.0)
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl Drop for DcsAttachmentLease {
    fn drop(&mut self) {
        // Clear the detached socket's Ready state before a new grant can be
        // issued for this child.
        let _ = self
            .0
            .launch
            .publish_voice_state(crate::supervisor::VoiceStatusUpdate::ClearReady);
        self.0.active.send_replace(false);
    }
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use kiki_core::config_registry::NetworkConfig;
    use kiki_desktop_contracts::rio_voice::RioProvider;
    use serde_json::json;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, BufWriter},
        net::{TcpListener, TcpStream},
        sync::{broadcast, mpsc, oneshot, RwLock},
        time::timeout,
    };
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::{
        configuration::ConfigurationOwner,
        runtime::{CoreRuntime, WorldModel},
        supervisor::{ProcessManager, RioPreferences},
    };

    #[tokio::test]
    #[ignore = "requires an isolated KIKI_DATA_DIR and explicitly staged native Go Rio"]
    async fn supervised_dcs_authorizes_the_same_socket_and_revokes_on_reconnect_and_stop() {
        timeout(Duration::from_secs(20), async {
            let profile = std::path::PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
            assert!(profile.is_dir());
            let binary = std::env::var_os("KIKI_TEST_OWNED_RIO_EXE").unwrap();
            let workspace = tempfile::tempdir().unwrap();
            let dir = workspace.path().join("kiki-rio");
            std::fs::create_dir(&dir).unwrap();
            std::fs::copy(
                binary,
                ProcessManager::foreground_executable_beside(&dir.join("unused")),
            )
            .unwrap();
            assert!(!ProcessManager::foreground_executable_beside(
                &std::env::current_exe().unwrap()
            )
            .exists());

            let ip = std::env::var("KIKI_TEST_DCS_LOCAL_IPV4").unwrap_or_else(|_| "127.0.0.1".into());
            let ip = ip.parse::<std::net::Ipv4Addr>().unwrap();
            assert!(!ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast());
            let listener = TcpListener::bind((ip, 0)).await.unwrap();
            let state_listener = TcpListener::bind((ip, 0)).await.unwrap();
            let address = listener.local_addr().unwrap();
            let network = NetworkConfig {
                bind_host: address.ip().to_string(),
                ws_port: address.port(),
                http_port: state_listener.local_addr().unwrap().port(),
                ..NetworkConfig::default()
            };
            let (commands, mut command_rx) = mpsc::channel(1);
            let (overlay, _) = broadcast::channel(4);
            let core = CoreRuntime::new(commands, false, overlay.clone(), None, None, None);
            let issuer = core.dcs_attachments.clone();
            let core = Arc::new(RwLock::new(core));
            let world = Arc::new(RwLock::new(WorldModel::default()));
            let manager = ProcessManager::new(workspace.path().into(), network.clone()).unwrap();
            let core_token: Arc<str> = "fixture-general-ipc-token".into();
            manager.set_integration_dcs_issuer(issuer.clone());
            #[cfg(windows)]
            manager.select_integration_rio_path(crate::supervisor::IntegrationRioPath::Foreground);
            let (shutdown, rx) = broadcast::channel(1);
            let (bound, audio_ready) = oneshot::channel();
            bound.send(()).unwrap();
            let connected = Arc::new(AtomicBool::new(false));
            let (transcripts, mut transcript_rx) = broadcast::channel(4);
            let scoped_reads = Arc::new(AtomicUsize::new(0));
            let reads = scoped_reads.clone();
            let verify = issuer.scoped_http_reads();
            let http_policy: Arc<kiki_api::server::ScopedRioReadPolicy> = Arc::new(move |token, local, peer| {
                let grant = verify(token, local, peer);
                if grant.is_some() {
                    reads.fetch_add(1, Ordering::Relaxed);
                }
                grant
            });
            let streams = kiki_api::StreamBroadcaster::new(
                Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
                "fixture-core".into(),
                Box::new(kiki_dcs::dcs_bios::DcsControlCatalog::new(Default::default())),
            );
            let http_server = tokio::spawn(kiki_api::server::serve_http_listener_with_scoped_reads(
                state_listener, core.clone(), world.clone(), streams, connected.clone(),
                shutdown.subscribe(), Some(core_token.clone()), Some(http_policy),
            ));
            let server = crate::runtime::ws_task::serve_ws_listener(
                listener,
                core,
                world,
                rx,
                overlay,
                transcripts,
                broadcast::channel(4).0,
                connected.clone(),
                Some(core_token.clone()),
                Arc::new(AtomicBool::new(false)),
                audio_ready,
                Arc::new(network),
            );
            let configuration = ConfigurationOwner::fixture();
            configuration
                .replace_rio_preferences(
                    &serde_json::to_vec(&RioPreferences {
                        provider: RioProvider::OpenAi,
                        openai_auth_path: Some(profile.join("absent-openai.json")),
                    })
                    .unwrap(),
                )
                .unwrap();
            let err = manager.start_integration_rio(&configuration).unwrap_err();
            assert!(matches!(
                err,
                crate::error::RuntimeError::Process(crate::error::ProcessError::ProcessSpawn { source })
                    if source.kind() == io::ErrorKind::PermissionDenied
            ));
            manager.set_core_ipc_token(core_token);
            manager.start_integration_rio(&configuration).unwrap();
            // Issue the grant before registering Core's voice event sink.
            let connection = manager.connect_integration_foreground_rio().await.unwrap();
            let server = tokio::spawn(server);
            let (mut voice, generation) = hello_connected(connection).await;
            let (grant, token) = {
                let lock = issuer.current.lock().unwrap();
                let grant = lock.as_ref().unwrap().clone();
                (grant.clone(), grant.token.clone())
            };
            assert!(grant.admit(|| ()).is_ok());
            assert!(!connected.load(std::sync::atomic::Ordering::Acquire));
            assert_foreign_control_rejected(address, &token).await;
            voice
                .send(&json!({"type":"media_ready", "request_id":2, "ready":true}))
                .await
                .unwrap();
            loop {
                let response = voice.read().await.unwrap();
                if response["type"] == "reply" && response["request_id"] == 2 {
                    assert_eq!(response["result"], "ok");
                    grant.report_voice_message(&response, None).unwrap();
                    break;
                }
            }
            while !connected.load(std::sync::atomic::Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
            let transcript = json!({"type":"transcript", "operation_id":"fixture-operation", "speaker":"pilot", "final":true, "text":"fixture transcript"});
            grant.report_voice_message(&transcript, Some("previous")).unwrap();
            grant.report_voice_message(&transcript, Some("fixture-operation")).unwrap();
            assert_eq!(transcript_rx.recv().await.unwrap().text, "fixture transcript");
            assert!(transcript_rx.try_recv().is_err());
            voice
                .send(&json!({"type":"start", "request_id":3}))
                .await
                .unwrap();
            loop {
                let response = voice.read().await.unwrap();
                if response["type"] == "reply" && response["request_id"] == 3 {
                    assert_eq!(response["reason"], "openai_auth_required");
                    assert_ne!(scoped_reads.load(Ordering::Relaxed), 0);
                    break;
                }
            }
            // Exercise the shared TCP fence with bytes buffered before
            // retirement and a flush attempted afterwards.
            let pair = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = TcpStream::connect(pair.local_addr().unwrap()).await.unwrap();
            let (mut opposite, _) = pair.accept().await.unwrap();
            let (_scope, scope) = tokio::sync::watch::channel(Some(grant.clone()));
            let mut buffered = BufWriter::new(crate::runtime::ws_connection::CoreControlStream::new(client, scope));
            buffered.write_all(b"queued fixture result").await.unwrap();
            grant.launch.publish_voice_state(crate::supervisor::VoiceStatusUpdate::Report(
                kiki_desktop_contracts::rio_voice::RioVoiceState::Ready,
            )).unwrap();
            assert_eq!(manager.get_status()[0].rio_voice.as_ref().unwrap().state,
                kiki_desktop_contracts::rio_voice::RioVoiceState::Ready);
            drop(voice);
            assert!(manager.get_status()[0].rio_voice.is_none());
            assert!(grant.admit(|| ()).is_err());
            assert!(grant.report_voice_message(&transcript, Some("fixture-operation")).is_err());
            assert!(matches!(grant.poll_active::<()>(|| panic!("retired response polled")), std::task::Poll::Ready(None)));
            assert_eq!(buffered.flush().await.unwrap_err().kind(), io::ErrorKind::NotConnected);
            drop(buffered);
            let mut bytes = Vec::new();
            opposite.read_to_end(&mut bytes).await.unwrap();
            assert!(bytes.is_empty());
            while connected.load(std::sync::atomic::Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
            let (replacement, same_generation) = hello(&manager).await;
            assert_eq!(generation, same_generation);
            let replacement_grant = issuer.current.lock().unwrap().as_ref().unwrap().clone();
            assert_ne!(replacement_grant.token, token);
            assert_foreign_control_rejected(address, &token).await;
            assert!(replacement_grant.admit(|| ()).is_ok());
            manager.stop_rio().unwrap();
            assert!(replacement_grant.admit(|| ()).is_err());
            assert!(grant.admit(|| ()).is_err());
            drop(replacement);
            assert!(command_rx.try_recv().is_err());
            shutdown.send(()).unwrap();
            server.await.unwrap();
            http_server.await.unwrap();
        })
        .await
        .unwrap();
    }

    async fn hello(
        manager: &ProcessManager,
    ) -> (crate::runtime::rio_v3_attachment::Framed, String) {
        hello_connected(manager.connect_integration_foreground_rio().await.unwrap()).await
    }

    async fn hello_connected(
        connection: crate::supervisor::OwnedRioConnection,
    ) -> (crate::runtime::rio_v3_attachment::Framed, String) {
        let (stream, generation, retirement) = connection.into_parts();
        let mut framed =
            crate::runtime::rio_v3_attachment::Framed::from_owned_stream(stream, retirement);
        framed
            .send(&json!({"type":"hello", "request_id":1, "version":3}))
            .await
            .unwrap();
        let reply = framed.read().await.unwrap();
        assert_eq!(reply["type"], "hello_reply");
        assert_eq!(reply["result"], "ok");
        assert_eq!(reply["mode"], "dcs");
        (framed, generation)
    }

    async fn assert_foreign_control_rejected(address: SocketAddr, token: &str) {
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}"))
            .await
            .unwrap();
        assert!(socket.next().await.unwrap().is_ok());
        socket
            .send(Message::Text(
                json!({"type":"handshake", "role":"rio", "version":"0.1.0", "auth_token":token})
                    .to_string(),
            ))
            .await
            .unwrap();
        let reply = socket.next().await.unwrap().unwrap();
        let reply: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(reply["type"], "shutdown");
    }
}
