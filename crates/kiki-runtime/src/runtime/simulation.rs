//! Explicit device-free composition. Never starts a DCS transport or Rio supervisor.
use super::*;
use kiki_core::comms::{CommsRadio, CommsRecipient, VaicomSnapshot};
use kiki_core::world_model_types::SOURCE_VAICOM_STATE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimulationScenario {
    Ready,
    Unavailable,
    Stale,
    Rejected,
    ExecutionTimeout,
}

impl SimulationScenario {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "ready" => Ok(Self::Ready),
            "unavailable" => Ok(Self::Unavailable),
            "stale" => Ok(Self::Stale),
            "rejected" => Ok(Self::Rejected),
            "execution-timeout" => Ok(Self::ExecutionTimeout),
            _ => Err(format!("Unknown simulation scenario: {value}")),
        }
    }
}

/// Deterministic external execution boundary. Successful execution means an
/// action was recorded by this adapter, never that a DCS command was sent.
pub(super) struct SimulatedExecutor {
    pub scenario: SimulationScenario,
    pub executions: u64,
    pub results: HashMap<String, (String, ToolResponse)>,
}

impl SimulatedExecutor {
    pub fn apply(&mut self, response: &mut ToolResponse, intent: &str) {
        if self.scenario == SimulationScenario::ExecutionTimeout {
            // An injected execution endpoint never acknowledges. Wait only for
            // its bounded deadline; no action is applied by this adapter.
            let (_sender, receiver) = std::sync::mpsc::sync_channel::<()>(1);
            let _ = receiver.recv_timeout(Duration::from_millis(50));
            response.executed = false;
            response.blocked_reason = Some("NOT_IMPLEMENTED".to_string());
            response.suggestions = Some(vec![
                "SIMULATION: execution deadline expired; no action applied".into(),
            ]);
        } else {
            self.executions += 1;
            response.suggestions = Some(vec![format!(
                "SIMULATION: action {} applied by in-memory executor",
                self.executions
            )]);
            info!(
                "SIMULATION executed #{}, intent={}",
                self.executions, intent
            );
        }
    }
}

pub fn simulated_world(scenario: SimulationScenario) -> WorldModel {
    let mut world = WorldModel::default();
    // Explicit synthetic composition only; real DCS never infers a session from
    // display data or packet arrival.
    world
        .context
        .active("explicit-simulation", Some("simulated-player"));
    world.producer_context_enabled = true;
    let mut snapshot = VaicomSnapshot {
        aircraft_id: Some("F-14B".into()),
        ..Default::default()
    };
    snapshot.mission.title = Some("Kiki explicit macOS SIMULATION".into());
    snapshot.player.callsign = Some("SIMULATION".into());
    snapshot.radios.push(CommsRadio {
        name: "SIMULATED UHF".into(),
        frequency_mhz: if scenario == SimulationScenario::Rejected {
            251.0
        } else {
            265.0
        },
        modulation: None,
        volume: None,
        guard: None,
        intercom: Some(false),
        device_id: None,
    });
    if scenario != SimulationScenario::Unavailable {
        snapshot.recipients.insert(
            "Tanker".into(),
            HashMap::from([(
                1,
                CommsRecipient {
                    id: 1,
                    callsign: "Texaco".into(),
                    freq: Some(265.0),
                    ..Default::default()
                },
            )]),
        );
    }
    world.update_from_associated_vaicom(&snapshot);
    if scenario == SimulationScenario::Ready {
        // Exercise a valid search with no matches without loading installed aircraft metadata.
        world.set_context_catalog(Some(Arc::new(
            kiki_core::cockpit_metadata::CockpitCatalog::new(
                "F-14B".into(),
                "simulation".into(),
                vec![],
            )
            .expect("valid empty simulation catalog"),
        )));
    }
    world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
        aircraft_type: Some("F-14B".into()),
        ..Default::default()
    });
    world
        .snapshot_v2
        .bios
        .insert("WEIGHT_ON_WHEELS".into(), ControlValue::Bool(false));
    if scenario == SimulationScenario::Stale {
        if let Some(source) = world.sources.get_mut(SOURCE_VAICOM_STATE) {
            source.last_seen_at = Some(Instant::now() - Duration::from_secs(60));
        }
    }
    world
}

/// Uses the existing authenticated control and state protocols on loopback.
/// An external protected tunnel is required before use across hosts.
pub async fn run_simulation(
    network: NetworkConfig,
    scenario: SimulationScenario,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let ip: std::net::Ipv4Addr = network
        .bind_host
        .parse()
        .map_err(|_| "Invalid simulation bind address")?;
    if !ip.is_loopback() {
        return Err(
            "Simulation requires loopback binding; use a protected tunnel across hosts".into(),
        );
    }
    let token = std::env::var("KIKI_IPC_TOKEN")
        .map_err(|_| "Simulation requires an explicit KIKI_IPC_TOKEN")?;
    if token.trim().is_empty() {
        return Err("Simulation requires a non-empty KIKI_IPC_TOKEN".into());
    }
    // These are the actual server listeners: retain ownership through startup.
    let control_listener = tokio::net::TcpListener::bind((ip, network.ws_port)).await?;
    let http_listener = tokio::net::TcpListener::bind((ip, network.http_port)).await?;
    let (shutdown, shutdown_rx) = broadcast::channel(1);
    let (command_tx, command_rx) = mpsc::channel(1);
    drop(command_rx); // No live execution receiver exists in this composition.
    let (overlay_tx, _) = broadcast::channel(64);
    let (transcript_tx, _) = broadcast::channel(64);
    let (status_tx, _) = broadcast::channel(16);
    let mut core = CoreRuntime::new(command_tx, false, overlay_tx.clone(), None, None, None);
    core.simulation = Some(SimulatedExecutor {
        scenario,
        executions: 0,
        results: HashMap::new(),
    });
    let simulated_world = simulated_world(scenario);
    core.context_fence = Some(simulated_world.context.dispatch_fence.clone());
    let runtime = Arc::new(RwLock::new(core));
    let world = Arc::new(RwLock::new(simulated_world));
    let broadcaster = StreamBroadcaster::new(
        Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
        "F-14B".into(),
        Box::new(kiki_dcs::dcs_bios::DcsControlCatalog::new(HashMap::new())),
    );
    let connected = Arc::new(AtomicBool::new(false));
    let network = Arc::new(network);
    let token: Option<Arc<str>> = Some(Arc::from(token));
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let _ = ready_tx.send(());
    let control = tokio::spawn(super::ws_task::serve_ws_listener(
        control_listener,
        runtime.clone(),
        world.clone(),
        shutdown_rx,
        overlay_tx,
        transcript_tx,
        status_tx,
        connected.clone(),
        token.clone(),
        Arc::new(AtomicBool::new(false)),
        ready_rx,
        network.clone(),
    ));
    let http_runtime: Arc<RwLock<dyn ApiRuntime>> = runtime;
    let http = tokio::spawn(kiki_api::server::serve_http_listener(
        http_listener,
        http_runtime,
        world.clone(),
        broadcaster.clone(),
        connected,
        shutdown.subscribe(),
        token,
    ));
    info!("SIMULATION ready: scenario={scenario:?}, control={}, state={}; no DCS, devices or provider supervisor", network.ws_port, network.http_port);
    supervise_simulation(
        world,
        broadcaster,
        scenario,
        shutdown,
        [control, http],
        tokio::signal::ctrl_c(),
    )
    .await
}

async fn supervise_simulation(
    world: Arc<RwLock<WorldModel>>,
    broadcaster: Arc<StreamBroadcaster>,
    scenario: SimulationScenario,
    shutdown: broadcast::Sender<()>,
    mut tasks: [JoinHandle<()>; 2],
    stop: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    let mut stop = Box::pin(stop);
    let [control, http] = &mut tasks;
    let mut finished = [false; 2];
    let outcome = loop {
        tokio::select! {
            result = &mut stop => { break result.map_err(Into::into); }
            result = &mut *control => {
                finished[0] = true;
                break Err(format!("Required simulation control server exited: {result:?}").into());
            }
            result = &mut *http => {
                finished[1] = true;
                break Err(format!("Required simulation HTTP server exited: {result:?}").into());
            }
            _ = interval.tick() => {
                let mut wm = world.write().await;
                if scenario != SimulationScenario::Stale {
                    if let Some(source) = wm.sources.get_mut(SOURCE_VAICOM_STATE) { source.last_seen_at = Some(Instant::now()); }
                }
                wm.revision += 1;
                // Existing status stream owns source freshness publication.
                broadcaster.emit_status(&wm);
                broadcaster.emit_telemetry(&wm);
            }
        }
    };
    let _ = shutdown.send(());
    for (mut task, already_finished) in tasks.into_iter().zip(finished) {
        if already_finished {
            continue;
        }
        if tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
        {
            task.abort();
            let _ = task.await;
        }
    }
    info!("SIMULATION stopped");
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn required_server_exit_stops_its_sibling_and_fails_simulation() {
        for failed_server in 0..2 {
            for panic in [false, true] {
                let (shutdown, mut sibling_stop) = broadcast::channel(1);
                let sibling_stopped = Arc::new(AtomicBool::new(false));
                let stopped = sibling_stopped.clone();
                let failed = tokio::spawn(async move {
                    assert!(!panic, "injected required server panic");
                });
                let sibling = tokio::spawn(async move {
                    let _ = sibling_stop.recv().await;
                    stopped.store(true, std::sync::atomic::Ordering::SeqCst);
                });
                let tasks = if failed_server == 0 {
                    [failed, sibling]
                } else {
                    [sibling, failed]
                };
                let result = tokio::time::timeout(
                    Duration::from_secs(1),
                    supervise_simulation(
                        Arc::new(RwLock::new(simulated_world(SimulationScenario::Ready))),
                        StreamBroadcaster::new(
                            Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
                            "F-14B".into(),
                            Box::new(kiki_dcs::dcs_bios::DcsControlCatalog::new(HashMap::new())),
                        ),
                        SimulationScenario::Ready,
                        shutdown,
                        tasks,
                        std::future::pending(),
                    ),
                )
                .await
                .expect("server exit must be observed without Ctrl+C");
                let message = result.unwrap_err().to_string();
                assert!(message.contains(if failed_server == 0 {
                    "control"
                } else {
                    "HTTP"
                }));
                assert!(sibling_stopped.load(std::sync::atomic::Ordering::SeqCst));
            }
        }
    }

    #[tokio::test]
    async fn signal_failure_still_stops_both_servers() {
        let (shutdown, _) = broadcast::channel(1);
        let tasks = std::array::from_fn(|_| {
            let mut stop = shutdown.subscribe();
            tokio::spawn(async move {
                let _ = stop.recv().await;
            })
        });
        let handles: Vec<_> = tasks.iter().map(|task| task.abort_handle()).collect();
        let result = supervise_simulation(
            Arc::new(RwLock::new(simulated_world(SimulationScenario::Ready))),
            StreamBroadcaster::new(
                Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
                "F-14B".into(),
                Box::new(kiki_dcs::dcs_bios::DcsControlCatalog::new(HashMap::new())),
            ),
            SimulationScenario::Ready,
            shutdown,
            tasks,
            async { Err(std::io::Error::other("injected signal failure")) },
        )
        .await;
        assert!(result.unwrap_err().to_string().contains("signal failure"));
        assert!(handles.iter().all(|handle| handle.is_finished()));
    }

    fn runtime(scenario: SimulationScenario) -> CoreRuntime {
        runtime_with_cards(scenario).0
    }

    fn runtime_with_cards(
        scenario: SimulationScenario,
    ) -> (CoreRuntime, broadcast::Receiver<OverlayPayload>) {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let (overlay, cards) = broadcast::channel(8);
        let mut core = CoreRuntime::new(tx, false, overlay, None, None, None);
        core.simulation = Some(SimulatedExecutor {
            scenario,
            executions: 0,
            results: HashMap::new(),
        });
        (core, cards)
    }
    fn request(trace: &str) -> ToolRequest {
        ToolRequest {
            expected_context: None,
            version: kiki_core::contracts::CONTRACT_VERSION.into(),
            intent: "COMMS.TANKER_REQUEST_REFUEL".into(),
            payload: Some(serde_json::json!({"recipient":"Texaco","input":"radio"})),
            context_id: "rio-conversation".into(),
            trace_id: Some(trace.into()),
            timestamp: None,
        }
    }
    #[test]
    fn real_core_validation_precedes_simulated_execution() {
        for (scenario, reason) in [
            (SimulationScenario::Ready, None),
            (
                SimulationScenario::Unavailable,
                Some("RECIPIENT_NOT_AVAILABLE"),
            ),
            (SimulationScenario::Stale, Some("RECIPIENT_NOT_AVAILABLE")),
            (SimulationScenario::Rejected, Some("RADIO_NOT_TUNED")),
            (
                SimulationScenario::ExecutionTimeout,
                Some("NOT_IMPLEMENTED"),
            ),
        ] {
            let mut core = runtime(scenario);
            let result = core.process_tool_request(
                &simulated_world(scenario).validation_context(),
                request("one"),
            );
            assert_eq!(result.blocked_reason.as_deref(), reason, "{scenario:?}");
            assert_eq!(result.executed, reason.is_none());
            assert_eq!(
                core.simulation.as_ref().unwrap().executions,
                u64::from(reason.is_none())
            );
        }
    }
    #[test]
    fn system_actions_are_rejected_before_entering_the_live_bridge() {
        let mut core = runtime(SimulationScenario::Ready);
        let ctx = simulated_world(SimulationScenario::Ready).validation_context();
        // The live bridge would return KILL_SWITCH_ENABLED. Requiring the
        // simulation rejection proves we never enter that bridge, even on
        // Windows, without risking a real keypress if this regression returns.
        core.tool_bridge.set_kill_switch(true);
        for intent in ["SYS.RESET_SEAT_POSITION", "SYS.TOGGLE_PERF_OVERLAY"] {
            let mut req = request(intent);
            req.intent = intent.into();
            let response = core.process_tool_request(&ctx, req);
            assert!(!response.executed);
            assert_eq!(response.blocked_reason.as_deref(), Some("NOT_IMPLEMENTED"));
        }
        assert_eq!(core.simulation.as_ref().unwrap().executions, 0);
        core.tool_bridge.set_kill_switch(false);
        let mut req = request("overlay");
        req.intent = "SYS.TOGGLE_PERF_OVERLAY".into();
        assert!(!core.process_tool_request(&ctx, req.clone()).executed);
        // Successful live execution would have recorded a cooldown even on
        // macOS; simulation must leave that execution state untouched.
        assert_eq!(
            core.tool_bridge.blocked_reason_for_request(&ctx, &req),
            None
        );
    }

    #[test]
    fn live_feedback_counts_fresh_untraced_calls_and_scopes_relay_ownership() {
        use crate::audio::SfxId;
        use crate::live_feedback::{record, RELAY_OWNER};
        for (scenario, expected) in [
            (SimulationScenario::Ready, SfxId::EarconConfirmed),
            (SimulationScenario::Rejected, SfxId::EarconBlocked),
        ] {
            for traced in [false, true] {
                for observed in [false, true] {
                    let (mut core, mut cards) = runtime_with_cards(scenario);
                    let plays = record(&mut core, true);
                    let ctx = simulated_world(scenario).validation_context();
                    let sink = Arc::new(crate::ux_events::CollectingEventSink::new());
                    if observed {
                        core.set_session_event_coordinator(Some(Arc::new(
                            SessionEventCoordinator::new(sink.clone()),
                        )));
                    }
                    let mut invoke = |id| {
                        let mut req = request(id);
                        if !traced {
                            req.trace_id = None;
                        }
                        core.process_tool_request(&ctx, req);
                    };
                    RELAY_OWNER.sync_scope(false, || invoke("frontend"));
                    assert!(plays.lock().is_empty());
                    RELAY_OWNER.sync_scope(true, || invoke("one"));
                    assert_eq!(*plays.lock(), [expected]);
                    invoke("two");
                    assert_eq!(*plays.lock(), [expected, expected]);
                    for id in ["frontend", "one", "two"] {
                        assert!(
                            matches!(cards.try_recv(), Ok(OverlayPayload::CommsCard {trace_id, ..}) if trace_id.as_deref() == traced.then_some(id))
                        );
                    }
                    assert!(cards.try_recv().is_err());
                    assert_eq!(sink.events().len(), if traced && observed { 6 } else { 0 });
                }
            }
        }
    }

    #[test]
    fn live_feedback_context_rejection_has_one_reason_without_execution() {
        for traced in [true, false] {
            let (mut core, mut cards) = runtime_with_cards(SimulationScenario::Ready);
            let plays = crate::live_feedback::record(&mut core, true);
            let mut req = request("early");
            req.context_id = "rio-context-v1".into();
            req.expected_context = None;
            req.trace_id = traced.then(|| "early".into());
            let ctx = simulated_world(SimulationScenario::Ready).validation_context();
            let response = core.process_tool_request(&ctx, req);
            assert!(!response.executed);
            assert_eq!(core.simulation.as_ref().unwrap().executions, 0);
            assert!(matches!(cards.try_recv(), Ok(OverlayPayload::CommsCard {
                status: kiki_core::contracts::OverlayStatus::Blocked, blocked_reason: Some(reason), trace_id, ..
            }) if reason == "context_changed" && trace_id == response.trace_id));
            assert!(cards.try_recv().is_err());
            assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconBlocked]);
        }
    }

    #[test]
    fn duplicate_trace_does_not_execute_twice_or_accept_conflicting_payload() {
        let (mut core, mut cards) = runtime_with_cards(SimulationScenario::Ready);
        let ctx = simulated_world(SimulationScenario::Ready).validation_context();
        let plays = crate::live_feedback::record(&mut core, true);
        let first = core.process_tool_request(&ctx, request("same"));
        let duplicate = core.process_tool_request(&ctx, request("same"));
        assert_eq!(first.executed, duplicate.executed);
        assert_eq!(first.suggestions, duplicate.suggestions);
        assert!(matches!(
            cards.try_recv(),
            Ok(OverlayPayload::CommsCard { .. })
        ));
        assert!(cards.try_recv().is_err());
        let mut conflict = request("same");
        conflict.payload = None;
        assert!(!core.process_tool_request(&ctx, conflict).executed);
        assert_eq!(core.simulation.as_ref().unwrap().executions, 1);
        assert_eq!(
            *plays.lock(),
            [
                crate::audio::SfxId::EarconConfirmed,
                crate::audio::SfxId::EarconBlocked
            ]
        );
    }
    #[test]
    fn unsupported_handler_and_real_stale_source_are_visible() {
        let mut core = runtime(SimulationScenario::Ready);
        let mut req = request("unsupported");
        req.intent = "COMMS.DOES_NOT_EXIST".into();
        assert_eq!(
            core.process_tool_request(
                &simulated_world(SimulationScenario::Ready).validation_context(),
                req
            )
            .blocked_reason
            .as_deref(),
            Some("INTENT_UNKNOWN")
        );
        assert!(
            simulated_world(SimulationScenario::Stale).sources[SOURCE_VAICOM_STATE]
                .realtime_stale()
        );
        assert!(SimulationScenario::parse("live").is_err());
    }
}
