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
    "JESTER.RADAR_RANGE_AUTO",
    "JESTER.RADAR_RANGE_25",
    "JESTER.RADAR_RANGE_50",
    "JESTER.RADAR_RANGE_100",
    "JESTER.RADAR_RANGE_200",
    "JESTER.RADAR_RANGE_400",
    "JESTER.RADAR_VSL_HIGH",
    "JESTER.RADAR_VSL_LOW",
    "JESTER.RADAR_STABILIZE_GROUND",
    "JESTER.RADAR_STABILIZE_AIRCRAFT",
    "JESTER.NAV_STEERPOINT_SP1",
    "JESTER.NAV_STEERPOINT_SP2",
    "JESTER.NAV_STEERPOINT_SP3",
    "JESTER.NAV_STEERPOINT_FP",
    "JESTER.NAV_STEERPOINT_IP",
    "JESTER.NAV_STEERPOINT_ST",
    "JESTER.NAV_STEERPOINT_HB",
    "JESTER.NAV_STEERPOINT_MAN",
    "JESTER.CREW_CHECK",
    "JESTER.CREW_LOUD_AND_CLEAR",
    "JESTER.RADAR_LOCK_AHEAD",
    "JESTER.RADAR_LOCK_AHEAD_ENEMY",
    "JESTER.RADAR_LOCK_AHEAD_FRIENDLY",
    "JESTER.RADAR_AZIMUTH_NEGATIVE_20_PERCENT",
    "JESTER.RADAR_AZIMUTH_CENTER",
    "JESTER.RADAR_AZIMUTH_POSITIVE_20_PERCENT",
    "JESTER.RADAR_ELEVATION_NEGATIVE_20_PERCENT",
    "JESTER.RADAR_ELEVATION_CENTER",
    "JESTER.RADAR_ELEVATION_POSITIVE_20_PERCENT",
    "JESTER.RADAR_ELEVATION_DEGREES",
    "JESTER.RADAR_AZIMUTH_DEGREES",
    "JESTER.RADAR_CLSN_TOGGLE",
    "JESTER.RWR_BIT",
];

pub(crate) fn is_radar_knob(device: u32, command: u32) -> bool {
    matches!((device, command), (1, 10033 | 10034) | (62, 3855 | 3856))
}

pub(crate) fn radar_knobs_available(mode: Option<kiki_core::f14_display::WcsMode>) -> bool {
    use kiki_core::f14_display::WcsMode;
    matches!(mode, Some(WcsMode::Rws | WcsMode::TwsMan))
}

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
fn jester_tool_scope_matches_both_f14_catalogs() {
    use std::collections::BTreeSet;

    let ids: Vec<_> = SCOPED_INTENTS
        .iter()
        .copied()
        .filter(|id| id.starts_with("JESTER."))
        .collect();
    let scoped: BTreeSet<_> = ids.iter().copied().collect();
    assert_eq!(ids.len(), scoped.len(), "duplicate tool intent");

    let commands = kiki_core::aircraft::AircraftCommands::load_f14();
    let catalog = kiki_core::intents::catalog::IntentCatalog::load_default().unwrap();
    let intents = catalog.intents_for_class(kiki_core::routing::RecipientClass::Jester);
    assert_eq!(intents.len(), scoped.len());
    assert_eq!(commands.commands.len(), scoped.len());
    let mut remaining = scoped;
    for intent in intents {
        let id = intent.id.as_str();
        assert!(remaining.remove(id), "unexpected or duplicate {id}");
        let entry = commands.lookup_by_intent_id(id).unwrap();
        assert!(entry.verified, "{id}");
        assert_eq!(
            intent.command_type.as_deref(),
            Some(entry.command_type.as_str()),
            "{id}"
        );
        if entry.command_type == "direct" {
            let direct = intent.direct_command.as_ref().unwrap();
            assert_eq!(Some(direct.device), entry.device_id, "{id}");
            assert_eq!(Some(direct.command), entry.command_id, "{id}");
            assert_eq!(Some(direct.value), entry.value, "{id}");
        }
    }
}

#[cfg(test)]
#[test]
fn scoped_intents_match_the_existing_go_action_surface() {
    let source = include_str!("../../../../kiki-rio/internal/coremodule/relay_catalog.go");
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
pub(crate) enum OwnedDcsEvent {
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
    pub(crate) fn set_event_sink(&self, sink: tokio::sync::mpsc::Sender<OwnedDcsEvent>) {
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
