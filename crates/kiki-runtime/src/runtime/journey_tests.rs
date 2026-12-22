//! Command-boundary tests: synthetic state, production dispatch and UDP output.

use super::*;
use futures_util::FutureExt;
use kiki_api::world_model::ActiveTx;
use kiki_core::context_v2::LuaSnapshot;
use kiki_dcs::dcs_bios::DcsControlCatalog;
use kiki_dcs::vaicom::protocol::VaicomCommand;
use kiki_dcs::vaicom::{VaicomState, VaicomStateUpdate};
use std::panic::AssertUnwindSafe;
use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout, timeout_at, Instant as TokioInstant};

const TAXI_INTENT: &str = "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY";
const DEADLINE: Duration = Duration::from_secs(2);
const OBSERVATION: Duration = Duration::from_millis(400);

#[test]
fn binding_admission_rejects_player_change_before_rio_receives_an_event() {
    let f = fixture();
    let mut world = WorldModel::default();
    world.context.active("E1", Some("pilot"));
    world.update_from_telemetry(&f.bios);
    world.update_from_lua(&f.lua);
    world.update_from_vaicom(&kiki_dcs::vaicom::vaicom_state_to_snapshot(&f.vaicom));
    world.set_active_tx(ActiveTx::Radio(0));
    let old_validation = world.validation_context();
    let binding = world.context.lifecycle.binding();
    let (tx, mut rx) = mpsc::channel(8);
    let (overlay, _) = broadcast::channel(16);
    let mut runtime = CoreRuntime::new(tx, true, overlay, None, None, None);
    runtime.context_fence = Some(world.context.dispatch_fence.clone());
    let request = ToolRequest {
        expected_context: Some(binding.clone()),
        version: "1".into(),
        intent: TAXI_INTENT.into(),
        payload: Some(serde_json::json!({"recipient":"Bravo Tower"})),
        context_id: "rio-context-v1".into(),
        trace_id: Some("first".into()),
        timestamp: None,
    };
    let plays = crate::live_feedback::record(&mut runtime, true);
    let accepted = runtime.process_tool_request(&old_validation, request.clone());
    assert!(accepted.executed);
    assert!(
        matches!(rx.try_recv().unwrap(), DcsCommand::Bound { expected_context, .. } if expected_context == binding)
    );
    world.context.player_changed(Some("rio"));
    world.withdraw_context(false);
    assert_eq!(world.context.lifecycle.generation, binding.generation);
    let rejected = runtime.process_tool_request(&old_validation, request);
    assert!(!rejected.executed);
    assert_eq!(rejected.blocked_reason.as_deref(), Some("context_changed"));
    assert!(rx.try_recv().is_err());
    assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconBlocked]);
}

#[test]
fn external_radio_check_cannot_set_the_local_ptt_audience() {
    let mut world = WorldModel::default();
    world.context.active("E1", Some("pilot"));
    world.set_active_tx(ActiveTx::Radio(0));
    let mut ctx = world.validation_context();
    ctx.recipients_on_active_freq = vec![("Enfield12".into(), "Flight".into())];
    let binding = world.context.lifecycle.binding();
    let (tx, mut rx) = mpsc::channel(1);
    let (overlay, _) = broadcast::channel(16);
    let mut runtime = CoreRuntime::new(tx, true, overlay, None, None, None);
    runtime.context_fence = Some(world.context.dispatch_fence.clone());
    let request: ToolRequest = serde_json::from_value(serde_json::json!({
        "expected_context": binding,
        "version": kiki_core::contracts::CONTRACT_VERSION,
        "intent": "COMMS.FLIGHT_RADIO_CHECK",
        "context_id": "rio-context-v1",
        "payload": {"audience": "own_flight", "input": "radio"},
    }))
    .unwrap();
    let accepted = runtime.process_tool_request(&ctx, request.clone());
    assert!(accepted.executed, "{accepted:?}");
    let DcsCommand::Bound { command, .. } = rx.try_recv().unwrap() else {
        panic!("expected a context-bound command");
    };
    let DcsCommand::CommSend { payload, .. } = *command else {
        panic!("expected radio check");
    };
    assert_eq!(payload.audience, None);
    assert_eq!(payload.recipient, None);
    ctx.recipients_on_active_freq.clear();
    let rejected = runtime.process_tool_request(&ctx, request);
    assert_eq!(
        rejected.blocked_reason.as_deref(),
        Some("FREQ_NO_RECIPIENT")
    );
    assert!(rx.try_recv().is_err());
}

/// Queue admission tests deliberately hold the receiver instead of racing a worker.
#[test]
fn queue_admission_reports_full_closed_and_explicit_recovery() {
    use crate::session_events::SessionEventCoordinator;
    use crate::ux_events::CollectingEventSink;
    use kiki_dcs::dcs_lua::protocol::DcsCommand;

    for intent in [TAXI_INTENT, "JESTER.RADAR_TWS"] {
        let f = fixture();
        let mut world = WorldModel::default();
        world.update_from_telemetry(&f.bios);
        world.update_from_lua(&f.lua);
        world.update_from_vaicom(&kiki_dcs::vaicom::vaicom_state_to_snapshot(&f.vaicom));
        world.set_active_tx(ActiveTx::Radio(0));
        let mut ctx = world.validation_context();
        if intent.starts_with("JESTER.") {
            ctx.active_radio_is_intercom = true;
        }
        let (tx, mut rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(16);
        let dir = tempfile::tempdir().unwrap();
        let mut runtime =
            CoreRuntime::new(tx, true, overlay_tx, Some(dir.path().into()), None, None);
        let sink = Arc::new(CollectingEventSink::new());
        let coordinator = Arc::new(SessionEventCoordinator::new(sink.clone()));
        runtime.set_session_event_coordinator(Some(coordinator.clone()));
        let request = |trace: &str| ToolRequest {
            expected_context: None,
            version: "1".into(),
            intent: intent.into(),
            payload: Some(serde_json::json!({"recipient":"Bravo Tower", "sequence":[1,2]})),
            context_id: "parked-queue".into(),
            trace_id: Some(trace.into()),
            timestamp: None,
        };
        let plays = crate::live_feedback::record(&mut runtime, true);
        let mut expected = Vec::new();
        for (trace, reason, buffered) in [
            ("accepted", None, false),
            ("full", Some("COMMAND_QUEUE_FULL"), true),
            ("recovered", None, false),
            ("closed", Some("COMMAND_QUEUE_CLOSED"), false),
        ] {
            if trace == "recovered" {
                let command = rx.try_recv().unwrap();
                match command {
                    DcsCommand::CommSend { payload, .. } => {
                        assert_eq!(payload.recipient.as_deref(), Some("Bravo Tower"));
                        assert_eq!(payload.intent_id.as_deref(), Some(intent));
                    }
                    DcsCommand::DeviceAction { payload, .. } => {
                        assert_eq!(payload.device, 62);
                        assert_eq!(payload.command, 3589);
                        assert_eq!(payload.value, Some(1.0));
                    }
                    _ => panic!("unexpected command"),
                }
                assert!(
                    rx.try_recv().is_err(),
                    "rejected request must not be replayed"
                );
            }
            if trace == "closed" {
                rx.try_recv().expect("exactly one recovery command");
                assert!(rx.try_recv().is_err());
                rx.close();
            }
            if buffered {
                coordinator.register_voice_trace(trace, "voice-session");
            }
            let response = runtime.process_tool_request(&ctx, request(trace));
            let played = std::mem::take(&mut *plays.lock());
            assert_eq!(
                played,
                if reason.is_some() {
                    vec![crate::audio::SfxId::EarconBlocked]
                } else {
                    vec![]
                }
            );
            let outcome = if reason.is_some() {
                "blocked"
            } else {
                "queued"
            };
            assert_eq!(response.executed, reason.is_none());
            assert_eq!(response.blocked_reason.as_deref(), reason);
            assert_eq!(response.trace_id.as_deref(), Some(trace));
            assert_eq!(serde_json::to_value(&response).unwrap()["outcome"], outcome);
            let overlay = serde_json::to_value(overlay_rx.try_recv().unwrap()).unwrap();
            assert_eq!(overlay["status"], outcome);
            assert_eq!(overlay["trace_id"], trace);
            assert_eq!(overlay["blocked_reason"].as_str(), reason);
            if buffered {
                assert!(!sink.events().iter().any(|(_, p)| p["trace_id"] == trace));
                coordinator.flush_action_outcomes(trace);
            }
            let events: Vec<_> = sink
                .events()
                .into_iter()
                .filter(|(_, p)| p["trace_id"] == trace)
                .collect();
            assert_eq!(events.len(), 2);
            assert_eq!(events[0].1["kind"], "tool_dispatched");
            assert_eq!(
                events[1].1["kind"],
                if reason.is_some() {
                    "tool_blocked"
                } else {
                    "tool_queued"
                }
            );
            assert_eq!(events[1].1["intent_id"], intent);
            if buffered {
                assert_eq!(events[1].1["session_id"], "voice-session");
            }
            assert_eq!(events[1].1["blocked_reason"].as_str(), reason);
            expected.push((trace, outcome, reason));
        }
        // Dropping the receiver is also reported as closed, independent of capacity.
        drop(rx);
        let response = runtime.process_tool_request(&ctx, request("dropped"));
        assert_eq!(
            response.blocked_reason.as_deref(),
            Some("COMMAND_QUEUE_CLOSED")
        );
        expected.push(("dropped", "blocked", Some("COMMAND_QUEUE_CLOSED")));
        let path = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let content = std::fs::read_to_string(path).unwrap();
        let logs: Vec<serde_json::Value> = content
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(logs.len(), expected.len());
        for (log, (trace, outcome, reason)) in logs.iter().zip(expected) {
            assert_eq!(log["trace_id"], trace);
            assert_eq!(log["outcome"], outcome);
            assert_eq!(log["blocked_reason"].as_str(), reason);
            assert_eq!(log["executed"], reason.is_none());
        }
    }
}

#[test]
fn validation_rejection_does_not_enter_command_queue() {
    for intent in [TAXI_INTENT, "JESTER.RADAR_TWS"] {
        let (tx, mut rx) = mpsc::channel(1);
        let (overlay_tx, _) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(tx, true, overlay_tx, None, None, None);
        let response = runtime.process_tool_request(
            &WorldModel::default().validation_context(),
            ToolRequest {
                expected_context: None,
                version: "1".into(),
                intent: intent.into(),
                payload: None,
                context_id: "invalid".into(),
                trace_id: Some("invalid".into()),
                timestamp: None,
            },
        );
        assert!(!response.executed);
        assert_eq!(
            serde_json::to_value(response).unwrap()["outcome"],
            "blocked"
        );
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn unsupported_carrier_commands_preserve_recognition_and_never_enter_command_queue() {
    use kiki_core::intents::catalog::{IntentCatalog, RecipientClass};
    let catalog = IntentCatalog::load_default().unwrap();
    for (phrase, intent) in [
        ("bolter", "COMMS.CARRIER_BOLTER"),
        ("wave off", "COMMS.CARRIER_WAVEOFF"),
        ("declare emergency", "COMMS.CARRIER_DECLARE_EMERGENCY"),
        ("taxi to cat", "COMMS.CARRIER_REQUEST_TAXI_TO_CAT"),
    ] {
        assert_eq!(
            catalog.resolve_phrase(RecipientClass::Carrier, phrase),
            Some(intent)
        );
        let entry = catalog.find_by_id(intent).unwrap();
        assert!(entry.description.contains("unsupported:"), "{intent}");
        assert!(entry.vaicom_message_key.is_none());
        assert!(entry.vaicom_message_id.is_none());
        assert!(entry.vaicom_slug.is_none());
        assert!(entry.key_sequence.is_none());
        for context_id in ["voice", "cli"] {
            let (tx, mut rx) = mpsc::channel(1);
            let (overlay_tx, _) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(tx, true, overlay_tx, None, None, None);
            let response = runtime.process_tool_request(
                &WorldModel::default().validation_context(),
                ToolRequest {
                    expected_context: None,
                    version: "1".into(),
                    intent: intent.into(),
                    payload: None,
                    context_id: context_id.into(),
                    trace_id: None,
                    timestamp: None,
                },
            );
            assert!(!response.executed);
            assert_eq!(response.blocked_reason.as_deref(), Some("NOT_IMPLEMENTED"));
            assert_eq!(
                serde_json::to_value(response).unwrap()["outcome"],
                "blocked"
            );
            assert!(rx.try_recv().is_err());
        }
    }
}

#[derive(serde::Deserialize)]
struct ParkedFixture {
    vaicom: VaicomState,
    bios: HashMap<String, ControlValue>,
    lua: LuaSnapshot,
    expected_phase: FlightPhase,
}

fn fixture() -> ParkedFixture {
    serde_json::from_str(include_str!("../../tests/fixtures/f14b-parked-taxi.json"))
        .expect("parked F-14B fixture must be valid")
}

struct CommandHarness {
    runtime: CoreRuntime,
    world: Arc<RwLock<WorldModel>>,
    capture: UdpSocket,
    shutdown: broadcast::Sender<()>,
    manager: JoinHandle<()>,
}

impl CommandHarness {
    async fn start(fixture: ParkedFixture) -> Self {
        // Own the socket directly so malformed packets fail the test and there
        // is no detached capture worker. Bind before the production sender.
        let capture = UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("bind isolated command capture");
        let (command_tx, command_rx) = mpsc::channel(32);
        let (overlay_tx, _) = broadcast::channel(64);
        let runtime = CoreRuntime::new(command_tx, true, overlay_tx, None, None, None);
        let world = Arc::new(RwLock::new(WorldModel::default()));
        {
            let mut model = world.write().await;
            model.update_from_telemetry(&fixture.bios);
            model.update_from_lua(&fixture.lua);
            model.set_active_tx(ActiveTx::Radio(0));
        }
        let (state_tx, state_rx) = mpsc::channel(32);
        let (_event_tx, event_rx) = mpsc::channel(32);
        let (radio_tx, _radio_rx) = mpsc::channel(32);
        let (shutdown, shutdown_rx) = broadcast::channel(1);
        let client = Arc::new(
            VaicomClient::with_target(capture.local_addr().expect("capture address"))
                .await
                .expect("create isolated VAICOM client"),
        );
        let stream = StreamBroadcaster::new(
            Box::new(kiki_dcs::dcs_bios::DcsBiosParser::new()),
            "F-14B".into(),
            Box::new(DcsControlCatalog::new(HashMap::new())),
        );
        let manager = tokio::spawn(run_vaicom_manager(VaicomManagerContext {
            catalog: runtime.catalog.clone(),
            vaicom_client: client,
            command_rx,
            state_rx,
            event_rx,
            world_model: world.clone(),
            stream_broadcaster: stream,
            radio_tx,
            shutdown: shutdown_rx,
        }));
        // Install the abort-on-drop guard before any fallible readiness checks.
        let harness = Self {
            runtime,
            world,
            capture,
            shutdown,
            manager,
        };
        let mut state = fixture.vaicom;
        assert!(state.is_f14());
        assert_eq!(state.is_airborne(), Some(false));
        assert!(state.mission_title().is_some());
        state.last_update = Some(Instant::now());
        state_tx
            .send(VaicomStateUpdate::Snapshot(Box::new(state)))
            .await
            .expect("manager state channel");
        timeout(DEADLINE, async {
            loop {
                assert!(
                    !harness.manager.is_finished(),
                    "VAICOM manager stopped before readiness"
                );
                if harness.world.read().await.comms.is_some() {
                    break;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("manager must publish fixture state before dispatch");
        let context = harness.world.read().await.validation_context();
        assert_eq!(context.current_phase, fixture.expected_phase);
        assert!(context.phase_confidence >= 0.5);
        assert!(context.phase_gate_has_finite_lua_ias);
        assert_eq!(context.weight_on_wheels, Some(true));
        // Validation includes an entry for each alternate frequency.
        let recipients: std::collections::HashSet<_> = context
            .all_recipients
            .iter()
            .map(|(name, category, _)| (name, category))
            .collect();
        assert_eq!(recipients.len(), 2);
        harness
    }

    async fn dispatch(&mut self, recipient: serde_json::Value) -> ToolResponse {
        self.dispatch_intent(TAXI_INTENT, recipient).await
    }

    async fn dispatch_intent(
        &mut self,
        intent: &str,
        recipient: serde_json::Value,
    ) -> ToolResponse {
        let context = self.world.read().await.validation_context();
        self.runtime.process_tool_request(
            &context,
            ToolRequest {
                expected_context: None,
                version: "1".into(),
                intent: intent.into(),
                payload: Some(serde_json::json!({ "recipient": recipient, "input": "radio" })),
                context_id: "f14b-parked-journey".into(),
                trace_id: Some("taxi-command-test".into()),
                timestamp: None,
            },
        )
    }

    async fn actions(&self, expect_action: bool) -> Vec<VaicomCommand> {
        let mut actions = Vec::new();
        let mut deadline = TokioInstant::now() + if expect_action { DEADLINE } else { OBSERVATION };
        let mut buf = [0u8; 8192];
        loop {
            match timeout_at(deadline, self.capture.recv(&mut buf)).await {
                Ok(Ok(len)) => {
                    let command: VaicomCommand = serde_json::from_slice(&buf[..len])
                        .expect("production UDP must contain a valid VAICOM command");
                    if !matches!(command, VaicomCommand::RequestUpdate { .. }) {
                        if actions.is_empty() && expect_action {
                            deadline = TokioInstant::now() + OBSERVATION;
                        }
                        actions.push(command);
                    }
                }
                Ok(Err(error)) => panic!("command capture failed: {error}"),
                Err(_) => break,
            }
        }
        assert!(
            !self.manager.is_finished(),
            "manager must stay alive through observation"
        );
        actions
    }

    async fn actions_until_completion(&self) -> Vec<VaicomCommand> {
        const MARKER: u32 = u32::MAX;
        // The manager handles FIFO commands and awaits each send. Echo a
        // test-only marker through that queue onto this fixture's loopback socket.
        timeout(DEADLINE, async {
            self.runtime
                .command_tx
                .send(DcsCommand::DeviceAction {
                    id: "test-completion".into(),
                    payload: kiki_dcs::dcs_lua::protocol::DeviceActionPayload {
                        device: MARKER,
                        command: MARKER,
                        value: Some(0.0),
                    },
                })
                .await
                .expect("queue completion marker");

            let mut actions = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let len = self
                    .capture
                    .recv(&mut buf)
                    .await
                    .expect("capture UDP packet");
                match serde_json::from_slice(&buf[..len]).expect("production UDP must be valid") {
                    VaicomCommand::RequestUpdate { .. } => {}
                    VaicomCommand::DeviceControl { extsequence, .. }
                        if matches!(extsequence.as_slice(), [action]
                            if action.device == MARKER && action.command == MARKER) =>
                    {
                        return actions;
                    }
                    command => actions.push(command),
                }
            }
        })
        .await
        .expect("manager must send the completion marker")
    }

    async fn stop(&mut self) {
        self.shutdown.send(()).expect("manager shutdown receiver");
        timeout(DEADLINE, &mut self.manager)
            .await
            .expect("manager must stop within deadline")
            .expect("manager must not panic");
    }
}

impl Drop for CommandHarness {
    fn drop(&mut self) {
        // Also covers setup/assertion failure; Tokio drops aborted tasks before
        // the per-test runtime exits. Normal and assertion paths join in run_case.
        self.manager.abort();
    }
}

#[tokio::test]
async fn jester_direct_commands_reach_vaicom_without_menu_actions() {
    for (intent, command, value) in [
        ("JESTER.RADAR_TWS", 3589, 1.0),
        ("JESTER.RADAR_RWS", 3590, 1.0),
        ("JESTER.RADAR_BREAK_LOCK", 3577, 1.0),
        ("JESTER.SILENCE", 3564, -1.0),
        ("JESTER.RADAR_RANGE_AUTO", 3578, 1.0),
        ("JESTER.RADAR_RANGE_25", 3579, 1.0),
        ("JESTER.RADAR_RANGE_50", 3580, 1.0),
        ("JESTER.RADAR_RANGE_100", 3581, 1.0),
        ("JESTER.RADAR_RANGE_200", 3582, 1.0),
        ("JESTER.RADAR_RANGE_400", 3583, 1.0),
        ("JESTER.RADAR_VSL_HIGH", 3574, 1.0),
        ("JESTER.RADAR_VSL_LOW", 3575, 1.0),
        ("JESTER.RADAR_STABILIZE_GROUND", 3587, 1.0),
        ("JESTER.RADAR_STABILIZE_AIRCRAFT", 3588, 1.0),
        ("JESTER.NAV_STEERPOINT_SP1", 3566, 1.0),
        ("JESTER.NAV_STEERPOINT_SP2", 3567, 1.0),
        ("JESTER.NAV_STEERPOINT_SP3", 3568, 1.0),
        ("JESTER.NAV_STEERPOINT_FP", 3569, 1.0),
        ("JESTER.NAV_STEERPOINT_IP", 3570, 1.0),
        ("JESTER.NAV_STEERPOINT_ST", 3571, 1.0),
        ("JESTER.NAV_STEERPOINT_HB", 3572, 1.0),
        ("JESTER.NAV_STEERPOINT_MAN", 3573, 1.0),
        ("JESTER.CREW_CHECK", 3669, 1.0),
        ("JESTER.CREW_LOUD_AND_CLEAR", 3670, 1.0),
        ("JESTER.RADAR_LOCK_AHEAD", 3584, 1.0),
        ("JESTER.RADAR_LOCK_AHEAD_ENEMY", 3585, 1.0),
        ("JESTER.RADAR_LOCK_AHEAD_FRIENDLY", 3586, 1.0),
        ("JESTER.RADAR_CLSN_TOGGLE", 3882, 1.0),
        ("JESTER.RWR_BIT", 3841, 1.0),
        ("JESTER.UNSILENCE", 3564, 0.0),
    ] {
        let mut harness = CommandHarness::start(fixture()).await;
        let result = AssertUnwindSafe(async {
            // Rio previously sent empty sequences for direct commands. Neither
            // that payload nor a conflicting menu/raw-device override may win.
            for payload in [
                serde_json::json!({}),
                serde_json::json!({"sequence": []}),
                serde_json::json!({"sequence": [1, 2], "device": 1, "command": 10011, "value": 0}),
            ] {
                let response = dispatch_jester(&mut harness, intent, payload).await;
                assert!(response.executed, "{intent}: {response:?}");
                assert!(matches!(
                    response.outcome,
                    Some(kiki_core::contracts::ToolOutcome::Queued)
                ));
                let actions = harness.actions_until_completion().await;
                assert_eq!(actions.len(), 1, "{intent}: expected one UDP action");
                let json = serde_json::to_value(&actions[0]).unwrap();
                assert_eq!(json["type"], "mission.player.devicecontrol");
                assert_eq!(json["client"], "KIKI");
                assert_eq!(
                    json["extsequence"],
                    serde_json::json!([
                        {"device": 62, "command": command, "value": value}
                    ])
                );
                assert_eq!(json["devsequence"], serde_json::json!([]));
            }
        })
        .catch_unwind()
        .await;
        harness.stop().await;
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}

async fn dispatch_jester(
    harness: &mut CommandHarness,
    intent: &str,
    payload: serde_json::Value,
) -> ToolResponse {
    let mut context = harness.world.read().await.validation_context();
    context.active_radio_is_intercom = true;
    harness.runtime.process_tool_request(
        &context,
        ToolRequest {
            expected_context: None,
            version: "1".into(),
            intent: intent.into(),
            payload: Some(payload),
            context_id: "jester-command-journey".into(),
            trace_id: Some("jester-command-test".into()),
            timestamp: None,
        },
    )
}

#[tokio::test]
async fn jester_menu_commands_preserve_catalog_and_override_sequences() {
    let mut harness = CommandHarness::start(fixture()).await;
    let result = AssertUnwindSafe(async {
        for (payload, expected) in [
            (serde_json::json!({}), vec![3550, 3552, 3551]),
            (
                serde_json::json!({"sequence": [3, 1]}),
                vec![3550, 3553, 3551],
            ),
        ] {
            let response = dispatch_jester(&mut harness, "JESTER.WEAPON_PHOENIX", payload).await;
            assert!(response.executed, "{response:?}");
            let actions = harness.actions(true).await;
            assert_eq!(actions.len(), 1);
            let VaicomCommand::DeviceControl { extsequence, .. } = &actions[0] else {
                panic!("expected menu DeviceControl");
            };
            assert_eq!(
                extsequence
                    .iter()
                    .map(|action| action.command)
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(extsequence
                .iter()
                .all(|action| action.device == 62 && action.value == 1.0));
        }
    })
    .catch_unwind()
    .await;
    harness.stop().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn unknown_jester_intent_cannot_supply_its_own_mapping() {
    for payload in [
        serde_json::json!({}),
        serde_json::json!({"sequence": [1, 2], "device": 62, "command": 3589, "value": 1.0}),
    ] {
        let (tx, mut rx) = mpsc::channel(1);
        let (overlay_tx, _) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(tx, true, overlay_tx, None, None, None);
        let mut context = WorldModel::default().validation_context();
        context.active_radio_is_intercom = true;
        let response = runtime.process_tool_request(
            &context,
            ToolRequest {
                expected_context: None,
                version: "1".into(),
                intent: "JESTER.UNKNOWN".into(),
                payload: Some(payload),
                context_id: "voice".into(),
                trace_id: None,
                timestamp: None,
            },
        );
        assert!(!response.executed);
        assert_eq!(response.blocked_reason.as_deref(), Some("INTENT_UNKNOWN"));
        assert!(rx.try_recv().is_err());
    }
}

async fn run_case(
    recipient: serde_json::Value,
    wrong_frequency: bool,
    blocked: Option<&str>,
    target: (&str, u64),
) {
    let mut fixture = fixture();
    if wrong_frequency {
        fixture
            .vaicom
            .chunk2
            .as_mut()
            .unwrap()
            .radios
            .as_mut()
            .unwrap()[0]
            .freq = 260_000_000.0;
    }
    let mut harness = CommandHarness::start(fixture).await;
    let result = AssertUnwindSafe(async {
        let response = harness.dispatch(recipient).await;
        assert_eq!(response.executed, blocked.is_none(), "{response:?}");
        assert_eq!(response.blocked_reason.as_deref(), blocked);
        assert_eq!(response.trace_id.as_deref(), Some("taxi-command-test"));
        let actions = harness.actions(blocked.is_none()).await;
        if blocked.is_some() {
            assert!(
                actions.is_empty(),
                "blocked request emitted actions: {actions:?}"
            );
        } else {
            assert_eq!(
                actions.len(),
                1,
                "one request must emit one action: {actions:?}"
            );
            match &actions[0] {
                VaicomCommand::AiComms {
                    command,
                    dcsid,
                    reccat,
                    selectunit,
                    selectrecipient,
                    client,
                    ..
                } => {
                    assert_eq!(selectrecipient, target.0, "explicit ATC recipient lost");
                    assert_eq!(
                        *selectunit, target.1,
                        "ATC unit must match selected recipient"
                    );
                    assert_eq!(*command, 4101);
                    assert_eq!(dcsid, "wMsgLeaderRequestTaxiToRunway");
                    assert_eq!(reccat, "ATC");
                    assert_eq!(client, "KIKI");
                }
                other => panic!("expected taxi AiComms, got {other:?}"),
            }
        }
    })
    .catch_unwind()
    .await;
    harness.stop().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn parked_taxi_preserves_explicit_recipient() {
    run_case(
        serde_json::json!("Bravo Tower"),
        false,
        None,
        ("Bravo Tower", 2002),
    )
    .await;
}

async fn run_takeoff_frequency_case(primary: Option<f64>, alternates: Vec<f64>, tuned: bool) {
    let mut fixture = fixture();
    let radio = &mut fixture
        .vaicom
        .chunk2
        .as_mut()
        .unwrap()
        .radios
        .as_mut()
        .unwrap()[0];
    radio.freq = if tuned {
        125_000_216.605_13
    } else {
        126_000_000.0
    };
    let recipient = &mut fixture
        .vaicom
        .chunk5
        .as_mut()
        .unwrap()
        .availablerecipients
        .as_mut()
        .unwrap()
        .get_mut("ATC")
        .unwrap()[1];
    recipient.callsign = "Khanskaya".into();
    recipient.id = 5_000_010;
    recipient.freq = primary;
    recipient.altfreq = Some(alternates);
    let mut harness = CommandHarness::start(fixture).await;
    let result = AssertUnwindSafe(async {
        let response = harness
            .dispatch_intent("COMMS.ATC_REQUEST_TAKEOFF", serde_json::json!("Khanskaya"))
            .await;
        assert_eq!(response.executed, tuned, "{response:?}");
        assert_eq!(
            response.blocked_reason.as_deref(),
            if tuned { None } else { Some("RADIO_NOT_TUNED") }
        );
        let actions = harness.actions(tuned).await;
        if !tuned {
            assert!(
                actions.is_empty(),
                "wrong frequency emitted actions: {actions:?}"
            );
            return;
        }
        assert_eq!(
            actions.len(),
            1,
            "admitted takeoff must reach the command socket: {actions:?}"
        );
        let VaicomCommand::AiComms {
            command,
            dcsid,
            reccat,
            selectunit,
            selectrecipient,
            ..
        } = &actions[0]
        else {
            panic!("expected takeoff AiComms: {:?}", actions[0]);
        };
        assert_eq!(*command, 4102);
        assert_eq!(dcsid, "wMsgLeaderRequestTakeOff");
        assert_eq!(reccat, "ATC");
        assert_eq!(*selectunit, 5_000_010);
        assert_eq!(selectrecipient, "Khanskaya");
    })
    .catch_unwind()
    .await;
    harness.stop().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
#[serial_test::serial(vaicom_command_port)]
async fn parked_takeoff_matches_noisy_primary_frequency() {
    run_takeoff_frequency_case(Some(125_000_039.048_43), vec![], true).await;
}

#[tokio::test]
#[serial_test::serial(vaicom_command_port)]
async fn parked_takeoff_matches_live_alternate_frequency() {
    run_takeoff_frequency_case(
        Some(3_950_011.078_218_9),
        vec![125_000_039.048_43, 39_200_061.983_094, 254_000_062.623_99],
        true,
    )
    .await;
}

#[tokio::test]
#[serial_test::serial(vaicom_command_port)]
async fn parked_takeoff_matches_alternate_without_primary() {
    run_takeoff_frequency_case(None, vec![125_000_039.048_43], true).await;
}

#[tokio::test]
#[serial_test::serial(vaicom_command_port)]
async fn parked_takeoff_rejects_wrong_primary_and_alternate_frequency() {
    run_takeoff_frequency_case(Some(3_950_011.078_218_9), vec![125_000_039.048_43], false).await;
}

#[tokio::test]
async fn parked_taxi_resolves_unit_for_case_insensitive_recipient() {
    run_case(
        serde_json::json!("bRaVo ToWeR"),
        false,
        None,
        ("bRaVo ToWeR", 2002),
    )
    .await;
}

#[tokio::test]
async fn parked_taxi_unknown_recipient_emits_no_command() {
    run_case(
        serde_json::json!("Missing Tower"),
        false,
        Some("RECIPIENT_NOT_AVAILABLE"),
        ("", 0),
    )
    .await;
}

#[tokio::test]
async fn parked_taxi_wrong_frequency_emits_no_command() {
    run_case(
        serde_json::json!("Bravo Tower"),
        true,
        Some("RADIO_NOT_TUNED"),
        ("", 0),
    )
    .await;
}

#[tokio::test]
async fn parked_taxi_implicit_recipient_keeps_default_selection() {
    // Existing no-explicit-target semantics: DCS selects the target (empty/0).
    run_case(serde_json::Value::Null, false, None, ("", 0)).await;
    run_case(serde_json::json!(""), false, None, ("", 0)).await;
    run_case(serde_json::json!(42), false, None, ("", 0)).await;
}

#[tokio::test]
async fn normalized_carrier_recipient_reaches_command_execution() {
    let mut fixture = fixture();
    let carrier = &mut fixture
        .vaicom
        .chunk5
        .as_mut()
        .unwrap()
        .availablerecipients
        .as_mut()
        .unwrap()
        .get_mut("ATC")
        .unwrap()[1];
    carrier.id = 100;
    carrier.callsign = "unknown".into();
    carrier.fullname = Some("John C. Stennis".into());
    carrier.unit_type = Some("CVN-74".into());
    let mut harness = CommandHarness::start(fixture).await;
    let result = AssertUnwindSafe(async {
        for name in ["Stennis", "sTeNnIs"] {
            let response = harness
                .dispatch_intent("COMMS.CARRIER_APPROACH_CHECK_IN", serde_json::json!(name))
                .await;
            assert!(
                response.executed,
                "normalized carrier must validate: {response:?}"
            );
            let actions = harness.actions(true).await;
            assert_eq!(
                actions.len(),
                1,
                "accepted carrier request must emit one action: {actions:?}"
            );
            match &actions[0] {
                VaicomCommand::AiComms {
                    command,
                    dcsid,
                    selectunit,
                    selectrecipient,
                    reccat,
                    ..
                } => {
                    assert_eq!(*command, 4194);
                    assert_eq!(dcsid, "wMsgLeaderCheckingIn");
                    assert_eq!(*selectunit, 100);
                    assert_eq!(selectrecipient, name);
                    assert_eq!(reccat, "ATC");
                }
                other => panic!("expected carrier AiComms, got {other:?}"),
            }
        }
    })
    .catch_unwind()
    .await;
    harness.stop().await;
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

#[tokio::test]
async fn concurrent_command_harnesses_keep_recipient_packets_separate() {
    for _ in 0..2 {
        tokio::join!(
            run_case(
                serde_json::json!("Bravo Tower"),
                false,
                None,
                ("Bravo Tower", 2002)
            ),
            run_case(serde_json::Value::Null, false, None, ("", 0)),
        );
    }
}

#[tokio::test]
async fn jester_radar_knobs_require_rws_or_tws_man_at_admission_and_dispatch() {
    use kiki_api::world_model::{observations::ObservationTime, SOURCE_DCS_BIOS};
    use kiki_core::context_v2::ControlValue;
    use serde_json::json;

    let mut harness = CommandHarness::start(fixture()).await;
    let mut world = harness.world.write().await;
    world.context.active("mission", Some("pilot"));
    harness.runtime.context_fence = Some(world.context.dispatch_fence.clone());
    let request = json!({"read_only":false, "capability_id":"execute_jester",
        "arguments":{"intent":"JESTER.RADAR_AZIMUTH_CENTER"}, "trace_id":"missing-mode"});
    let result = crate::core_tools::run_mutation(&world, &mut harness.runtime, &request).unwrap();
    assert_eq!(result["blocked_reason"], "RWS_OR_TWS_MAN_REQUIRED");
    assert_eq!(result["trace_id"], "missing-mode");
    drop(world);
    for payload in [
        json!({"degrees":5}),
        json!({"clock":10}),
        json!({"value":0.2}),
    ] {
        let result = dispatch_jester(&mut harness, "JESTER.RADAR_ELEVATION_CENTER", payload).await;
        assert_eq!(result.blocked_reason.as_deref(), Some("INVALID_ARGUMENTS"));
    }
    // A queued operation must still be discarded if the indication is lost.
    let queued = dispatch_jester(&mut harness, "JESTER.RADAR_AZIMUTH_CENTER", json!({})).await;
    assert!(queued.executed);
    assert!(harness.actions_until_completion().await.is_empty());

    let elevation = "JESTER.RADAR_ELEVATION_DEGREES";
    let azimuth = "JESTER.RADAR_AZIMUTH_DEGREES";
    for payload in [
        json!({}),
        json!({"degrees":-56}),
        json!({"degrees":56}),
        json!({"degrees":1.5}),
        json!({"degrees":0,"sequence":[4,1]}),
        json!({"degrees":20,"relative":true}),
        json!({"degrees":0,"value":0}),
    ] {
        let result = dispatch_jester(&mut harness, azimuth, payload).await;
        assert_eq!(result.blocked_reason.as_deref(), Some("INVALID_ARGUMENTS"));
    }
    for payload in [
        json!({}),
        json!({"degrees":-75}),
        json!({"degrees":55}),
        json!({"degrees":1.5}),
        json!({"degrees":"1"}),
        json!({"degrees":5,"relative":true}),
        json!({"degrees":5,"value":0.3}),
        json!({"degrees":5,"sequence":[1]}),
    ] {
        let result = dispatch_jester(&mut harness, elevation, payload).await;
        assert_eq!(result.blocked_reason.as_deref(), Some("INVALID_ARGUMENTS"));
    }
    let modes = [
        "RWS", "TWS_MAN", "TWS_AUTO", "PSEARCH", "PDSEARCH", "PSTT", "PDSTT",
    ];
    let names = modes.map(|name| format!("RIO_DDD_LIGHT_{name}_2"));
    for mode in modes {
        let allowed = matches!(mode, "RWS" | "TWS_MAN");
        {
            let mut world = harness.world.write().await;
            let now = ObservationTime::now();
            world.bios_receiver_ready("receiver", now);
            let source = world.sources.get_mut(SOURCE_DCS_BIOS).unwrap();
            source.connected = true;
            source.stale = false;
            source.last_seen_at = Some(now.instant);
            let lamps = names
                .iter()
                .zip(modes)
                .map(|(name, lamp)| (name.clone(), ControlValue::Bool(lamp == mode)))
                .collect();
            world.observe_f14_bios(&lamps, &names, now);
            assert!(world.f14_display_status().wcs.mode.is_some(), "{mode}");
            let mut call = request.clone();
            call["arguments"] = json!({"intent":azimuth,"degrees":55});
            let az = crate::core_tools::run_mutation(&world, &mut harness.runtime, &call).unwrap();
            assert_eq!(
                az["blocked_reason"],
                if mode == "TWS_MAN" {
                    "AZIMUTH_OUTSIDE_MODE_LIMIT"
                } else if allowed {
                    "AZIMUTH_PILOT_SAMPLE_OR_CLOSED_WHEEL_REQUIRED"
                } else {
                    "RWS_OR_TWS_MAN_REQUIRED"
                }
            );
            call["arguments"] = json!({"intent":elevation,"degrees":-3});
            let tool =
                crate::core_tools::run_mutation(&world, &mut harness.runtime, &call).unwrap();
            if allowed {
                assert_eq!(tool["outcome"], "queued", "{mode}: {tool}");
            } else {
                assert_eq!(tool["blocked_reason"], "RWS_OR_TWS_MAN_REQUIRED");
            }
            if !allowed {
                let result =
                    crate::core_tools::run_mutation(&world, &mut harness.runtime, &request)
                        .unwrap();
                assert_eq!(
                    result["blocked_reason"], "RWS_OR_TWS_MAN_REQUIRED",
                    "{mode}"
                );
            }
        }
        let admitted = harness.actions_until_completion().await;
        assert_eq!(admitted.len(), usize::from(allowed), "{mode}");
        if allowed {
            assert_eq!(
                json!(admitted[0])["extsequence"],
                json!([{"device":62,"command":3856,"value":-0.0375}])
            );
        }
        for (degrees, value) in [(-74, -0.925), (0, 0.0), (5, 5.0 / 60.0), (54, 0.9)] {
            let response = dispatch_jester(
                &mut harness,
                elevation,
                json!({"degrees":degrees,"input":"ics"}),
            )
            .await;
            assert!(response.executed, "{response:?}");
            let actions = harness.actions_until_completion().await;
            assert_eq!(actions.len(), usize::from(allowed), "{mode}");
            if allowed {
                assert_eq!(
                    json!(actions[0])["extsequence"],
                    json!([{"device":62,"command":3856,"value":value}])
                );
            }
        }
        for (axis, device, command) in [("AZIMUTH", 1, 10033), ("ELEVATION", 62, 3856)] {
            for (preset, value) in [
                ("NEGATIVE_20_PERCENT", -0.2),
                ("CENTER", 0.0),
                ("POSITIVE_20_PERCENT", 0.2),
            ] {
                let intent = format!("JESTER.RADAR_{axis}_{preset}");
                let result = dispatch_jester(&mut harness, &intent, json!({})).await;
                assert!(result.executed, "{intent}: {result:?}");
                let actions = harness.actions_until_completion().await;
                if !allowed {
                    assert!(actions.is_empty(), "{mode}: {intent}");
                    continue;
                }
                assert_eq!(actions.len(), 1, "{intent}");
                assert_eq!(
                    json!(actions[0])["extsequence"],
                    json!([{"device":device,"command":command,"value":value}])
                );
            }
        }
    }
    harness.stop().await;
}

#[tokio::test]
async fn jester_proxy_controls_reach_udp_with_catalog_values() {
    let mut cases = vec![
        (
            "JESTER.LANTIRN_AUTO_DESIGNATE_ON",
            serde_json::json!({}),
            10009,
            0.0,
        ),
        (
            "JESTER.LANTIRN_AUTO_DESIGNATE_OFF",
            serde_json::json!({}),
            10009,
            1.0,
        ),
        ("JESTER.PAUSE", serde_json::json!({}), 10011, 1.0),
        ("JESTER.RESUME", serde_json::json!({}), 10011, 0.0),
        (
            "JESTER.LANTIRN_STOP_TRACKING",
            serde_json::json!({}),
            10012,
            0.0,
        ),
    ];
    for (intent, command) in [
        ("JESTER.LANTIRN_TRACK_UNIT", 10012),
        ("JESTER.LANTIRN_TRACK_ZONE", 10013),
    ] {
        for index in [1, 99, 100] {
            cases.push((
                intent,
                serde_json::json!({"index": index}),
                command,
                f64::from(index) / 100.0,
            ));
        }
    }
    for (channel, value) in [(1, 0.01), (15, 0.15), (30, 0.30)] {
        cases.push((
            "JESTER.TUNE_ARC182_PRESET",
            serde_json::json!({"channel":channel}),
            10015,
            value,
        ));
    }
    for (channel, x, y) in [
        (1, 0.0010, 0.0011),
        (8, 0.0080, 0.0081),
        (63, 0.0630, 0.0631),
        (126, 0.1260, 0.1261),
    ] {
        for (band, value) in [("X", x), ("Y", y)] {
            for (mode, value) in [("TR", value), ("AA", -value)] {
                cases.push((
                    "JESTER.TUNE_TACAN",
                    serde_json::json!({"channel":channel,"band":band,"mode":mode}),
                    10016,
                    value,
                ));
            }
        }
    }
    for (intent, payload, command, value) in cases {
        let mut harness = CommandHarness::start(fixture()).await;
        let result = AssertUnwindSafe(async {
            let response = dispatch_jester(&mut harness, intent, payload).await;
            assert!(response.executed, "{intent}: {response:?}");
            assert!(matches!(
                response.outcome,
                Some(kiki_core::contracts::ToolOutcome::Queued)
            ));
            let actions = harness.actions_until_completion().await;
            assert_eq!(actions.len(), 1, "{intent}: expected one UDP action");
            let json = serde_json::to_value(&actions[0]).unwrap();
            assert_eq!(
                json["extsequence"],
                serde_json::json!([{"device":1,"command":command,"value":value}])
            );
            assert_eq!(json["devsequence"], serde_json::json!([]));
        })
        .catch_unwind()
        .await;
        harness.stop().await;
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
}

#[test]
fn jester_proxy_invalid_arguments_never_enter_queue() {
    for intent in [
        "JESTER.LANTIRN_TRACK_UNIT",
        "JESTER.LANTIRN_TRACK_ZONE",
        "JESTER.PAUSE",
        "JESTER.LANTIRN_STOP_TRACKING",
    ] {
        let indexed = intent.contains("TRACK_UNIT") || intent.contains("TRACK_ZONE");
        let mut payloads = vec![
            serde_json::json!({"index":0}),
            serde_json::json!({"index":101}),
            serde_json::json!({"index":1.5}),
            serde_json::json!({"index":"1"}),
            serde_json::json!({"index":null}),
            serde_json::json!({"index":-1}),
            serde_json::json!({"index":1e100}),
        ];
        if indexed {
            payloads.push(serde_json::json!({}));
        } else {
            payloads.push(serde_json::json!({"index":1}));
        }
        for key in [
            "device",
            "device_id",
            "command",
            "command_id",
            "value",
            "sequence",
        ] {
            let mut payload = if indexed {
                serde_json::json!({"index":1})
            } else {
                serde_json::json!({})
            };
            payload[key] = serde_json::json!(1);
            payloads.push(payload);
        }
        for mut payload in payloads {
            payload["input"] = serde_json::json!("ics");
            let (tx, mut rx) = mpsc::channel(1);
            let (overlay_tx, _) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(tx, true, overlay_tx, None, None, None);
            let mut context = WorldModel::default().validation_context();
            context.active_radio_is_intercom = true;
            let response = runtime.process_tool_request(
                &context,
                ToolRequest {
                    expected_context: None,
                    version: "1".into(),
                    intent: intent.into(),
                    payload: Some(payload.clone()),
                    context_id: "invalid-proxy".into(),
                    trace_id: None,
                    timestamp: None,
                },
            );
            assert!(!response.executed, "{intent}: {payload}: {response:?}");
            assert_eq!(
                response.blocked_reason.as_deref(),
                Some("INVALID_ARGUMENTS")
            );
            assert!(rx.try_recv().is_err());
        }
    }
}

#[test]
fn jester_tuning_invalid_arguments_and_wrong_input_never_queue() {
    for intent in ["JESTER.TUNE_ARC182_PRESET", "JESTER.TUNE_TACAN"] {
        let tacan = intent.ends_with("TACAN");
        let valid = if tacan {
            serde_json::json!({"channel":63,"band":"X","mode":"TR"})
        } else {
            serde_json::json!({"channel":15})
        };
        let mut invalid = vec![serde_json::json!({})];
        for channel in [
            serde_json::json!(null),
            serde_json::json!("1"),
            serde_json::json!(0),
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!(if tacan { 127 } else { 31 }),
            serde_json::json!(1e100),
        ] {
            let mut payload = valid.clone();
            payload["channel"] = channel;
            invalid.push(payload);
        }
        for key in [
            "device",
            "device_id",
            "command",
            "command_id",
            "value",
            "sequence",
            "index",
        ] {
            let mut payload = valid.clone();
            payload[key] = serde_json::json!(1);
            invalid.push(payload);
        }
        if tacan {
            for key in ["band", "mode"] {
                let mut payload = valid.clone();
                payload.as_object_mut().unwrap().remove(key);
                invalid.push(payload);
                let mut payload = valid.clone();
                payload[key] = serde_json::json!("invalid");
                invalid.push(payload);
            }
        } else {
            for (key, value) in [("band", "X"), ("mode", "TR")] {
                let mut payload = valid.clone();
                payload[key] = serde_json::json!(value);
                invalid.push(payload);
            }
        }
        let mut cases: Vec<_> = invalid
            .into_iter()
            .map(|mut payload| {
                payload["input"] = serde_json::json!("ics");
                (payload, "INVALID_ARGUMENTS")
            })
            .collect();
        let mut radio = valid;
        radio["input"] = serde_json::json!("radio");
        cases.push((radio, "WRONG_INPUT"));
        for (payload, reason) in cases {
            let (tx, mut rx) = mpsc::channel(1);
            let (overlay_tx, _) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(tx, true, overlay_tx, None, None, None);
            let context = WorldModel::default().validation_context();
            let response = runtime.process_tool_request(
                &context,
                ToolRequest {
                    expected_context: None,
                    version: "1".into(),
                    intent: intent.into(),
                    payload: Some(payload.clone()),
                    context_id: "tuning-arguments".into(),
                    trace_id: None,
                    timestamp: None,
                },
            );
            assert!(!response.executed, "{intent}: {payload}: {response:?}");
            assert_eq!(response.blocked_reason.as_deref(), Some(reason));
            assert!(rx.try_recv().is_err());
        }
    }
}
