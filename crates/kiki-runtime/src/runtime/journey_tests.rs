//! Command-boundary tests: synthetic state, production dispatch and UDP output.

use super::*;
use futures_util::FutureExt;
use kiki_api::world_model::ActiveTx;
use kiki_core::context_v2::LuaSnapshot;
use kiki_dcs::vaicom::protocol::VaicomCommand;
use std::panic::AssertUnwindSafe;
use tokio::net::UdpSocket;
use tokio::time::{sleep, timeout, timeout_at, Instant as TokioInstant};

const TAXI_INTENT: &str = "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY";
const DEADLINE: Duration = Duration::from_secs(2);
const OBSERVATION: Duration = Duration::from_millis(400);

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
        let capture = UdpSocket::bind(("127.0.0.1", kiki_dcs::vaicom::VAICOM_DEFAULT_PORT))
            .await
            .expect("command bench requires exclusive UDP 33491; stop DCS/other Kiki instances");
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
        let (lifecycle_tx, lifecycle_rx) = mpsc::channel(32);
        let (radio_tx, _radio_rx) = mpsc::channel(32);
        let (shutdown, shutdown_rx) = broadcast::channel(1);
        let client = Arc::new(
            VaicomClient::new()
                .await
                .expect("create production VAICOM client"),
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
            lifecycle_rx,
            lifecycle_tx,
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
        state_tx.send(state).await.expect("manager state channel");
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
        assert_eq!(context.all_recipients.len(), 2);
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
#[serial_test::serial(vaicom_command_port)]
async fn parked_taxi_preserves_explicit_recipient() {
    run_case(
        serde_json::json!("Bravo Tower"),
        false,
        None,
        ("Bravo Tower", 2002),
    )
    .await;
}

#[tokio::test]
#[serial_test::serial(vaicom_command_port)]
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
#[serial_test::serial(vaicom_command_port)]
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
#[serial_test::serial(vaicom_command_port)]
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
#[serial_test::serial(vaicom_command_port)]
async fn parked_taxi_implicit_recipient_keeps_default_selection() {
    // Existing no-explicit-target semantics: DCS selects the target (empty/0).
    run_case(serde_json::Value::Null, false, None, ("", 0)).await;
    run_case(serde_json::json!(""), false, None, ("", 0)).await;
    run_case(serde_json::json!(42), false, None, ("", 0)).await;
}

#[tokio::test]
#[serial_test::serial(vaicom_command_port)]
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
