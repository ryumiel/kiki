use std::time::Duration;

use naval_aviation_core::vaicom::mock::{
    inject_radio_message, CommandReceiver, EventEmitter, MockServerConfig, ScenarioLoader,
    VaicomMockServer,
};
use naval_aviation_core::vaicom::protocol::VaicomCommand;
use naval_aviation_core::vaicom::state::VaicomState;
use naval_aviation_core::vaicom::{VAICOM_DEFAULT_PORT, VAICOM_EVENTS_PORT};

use serial_test::serial;
use tokio::net::UdpSocket;

const TEST_STATE_PORT: u16 = 34492;
const TEST_CMD_PORT: u16 = 34491;
const TEST_EVENT_PORT: u16 = 45111;

async fn load_scenario(name: &str) -> naval_aviation_core::vaicom::mock::Scenario {
    let path = format!("tests/scenarios/{}.yaml", name);
    ScenarioLoader::load_from_file(&path).expect("Failed to load scenario")
}

#[tokio::test]
#[serial]
async fn test_state_freshness_with_heartbeat() {
    let scenario = load_scenario("minimal").await;

    let config = MockServerConfig {
        state_port: TEST_STATE_PORT,
        cmd_port: TEST_CMD_PORT,
        event_port: TEST_EVENT_PORT,
        scenario: Some(scenario),
    };

    let server = VaicomMockServer::with_config(config);
    server.start().await.expect("Failed to start mock server");

    let socket = UdpSocket::bind(format!("127.0.0.1:{}", TEST_STATE_PORT))
        .await
        .expect("Failed to bind state listener");

    let mut buffer = [0u8; 65535];
    let mut state_buffer = StateBuffer::new();
    let mut received_heartbeat = false;

    let timeout = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (len, _) = socket.recv_from(&mut buffer).await.expect("recv failed");
            if let Ok(chunk) = serde_json::from_slice::<
                naval_aviation_core::vaicom::protocol::StateChunk,
            >(&buffer[..len])
            {
                if chunk.cid == 12 {
                    received_heartbeat = true;
                    state_buffer.mark_heartbeat();
                    break;
                }
            }
        }
    });

    timeout.await.expect("Timeout waiting for heartbeat");

    assert!(
        received_heartbeat,
        "Should have received heartbeat (chunk 12)"
    );

    let state = state_buffer.to_state();
    assert!(state.is_fresh(), "State should be fresh after heartbeat");
    assert!(
        !state.is_stale(),
        "State should not be stale after heartbeat"
    );

    server.stop();
}

#[tokio::test]
#[serial]
async fn test_state_staleness_without_heartbeat() {
    let state = VaicomState::default();
    assert!(state.is_stale(), "Default state should be stale");
    assert!(!state.is_fresh(), "Default state should not be fresh");
}

#[tokio::test]
#[serial]
async fn test_command_capture() {
    let receiver = CommandReceiver::start()
        .await
        .expect("Failed to start command receiver");

    let sender_socket = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind sender socket");
    let target = format!("127.0.0.1:{}", VAICOM_DEFAULT_PORT);

    let cmd = VaicomCommand::RequestUpdate {
        client: "TEST_INTEGRATION".to_string(),
        debug: false,
    };
    let json = serde_json::to_vec(&cmd).expect("Failed to serialize command");
    sender_socket
        .send_to(&json, &target)
        .await
        .expect("Failed to send command");

    tokio::time::sleep(Duration::from_millis(100)).await;

    let received = receiver.received_commands();
    assert!(
        !received.is_empty(),
        "Should have received at least one command"
    );

    match &received[0] {
        VaicomCommand::RequestUpdate { client, debug } => {
            assert_eq!(client, "TEST_INTEGRATION");
            assert_eq!(*debug, false);
        }
        _ => panic!("Expected RequestUpdate command, got {:?}", received[0]),
    }
}

#[tokio::test]
#[serial]
async fn test_command_capture_aicomms() {
    let receiver = CommandReceiver::start()
        .await
        .expect("Failed to start command receiver");

    let sender_socket = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind sender socket");
    let target = format!("127.0.0.1:{}", VAICOM_DEFAULT_PORT);

    let cmd = VaicomCommand::AiComms {
        command: 4105,
        dcsid: "wMsgLeaderInbound".to_string(),
        reccat: "ATC".to_string(),
        selectunit: 16777472,
        selectrecipient: "Batumi Tower".to_string(),
        insert: true,
        parameters: vec![],
        client: "JARVIS".to_string(),
    };
    let json = serde_json::to_vec(&cmd).expect("Failed to serialize command");
    sender_socket
        .send_to(&json, &target)
        .await
        .expect("Failed to send command");

    tokio::time::sleep(Duration::from_millis(100)).await;

    let received = receiver.received_commands();
    assert!(
        !received.is_empty(),
        "Should have received the AiComms command"
    );

    match &received[0] {
        VaicomCommand::AiComms {
            command,
            dcsid,
            reccat,
            selectunit,
            selectrecipient,
            insert,
            client,
            ..
        } => {
            assert_eq!(*command, 4105);
            assert_eq!(dcsid, "wMsgLeaderInbound");
            assert_eq!(reccat, "ATC");
            assert_eq!(*selectunit, 16777472);
            assert_eq!(selectrecipient, "Batumi Tower");
            assert!(*insert);
            assert_eq!(client, "JARVIS");
        }
        _ => panic!("Expected AiComms command, got {:?}", received[0]),
    }
}

#[tokio::test]
#[serial]
async fn test_event_injection() {
    let listener = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind event listener");
    let port = listener.local_addr().unwrap().port();

    let emitter = EventEmitter::with_port(port);
    let event = inject_radio_message(
        4162,
        "Ghostrider 1-1, Texaco, ready for you",
        200002,
        100001,
    );

    emitter
        .inject_event(&event)
        .await
        .expect("Failed to inject event");

    let mut buf = [0u8; 2048];
    let timeout_result = tokio::time::timeout(Duration::from_secs(1), async {
        let (len, _) = listener.recv_from(&mut buf).await.expect("recv failed");
        len
    })
    .await;

    let len = timeout_result.expect("Timeout waiting for injected event");
    let received_json = std::str::from_utf8(&buf[..len]).expect("Invalid UTF-8");
    let received_event: naval_aviation_core::vaicom::protocol::RadioEvent =
        serde_json::from_str(received_json).expect("Failed to parse event");

    assert!(received_event.domsg);
    assert_eq!(received_event.eventid, 4162);
    assert_eq!(received_event.text, "Ghostrider 1-1, Texaco, ready for you");
    assert_eq!(received_event.sender.id, 200002);
    assert_eq!(received_event.receiver.id, 100001);
}

#[tokio::test]
#[serial]
async fn test_event_injection_default_port() {
    let listener = UdpSocket::bind(format!("127.0.0.1:{}", VAICOM_EVENTS_PORT))
        .await
        .expect("Failed to bind event listener on default port");

    let emitter = EventEmitter::new();
    let event = inject_radio_message(4162, "Tower, Victory 1-1, inbound", 100003, 300001);

    emitter
        .inject_event(&event)
        .await
        .expect("Failed to inject event");

    let mut buf = [0u8; 2048];
    let timeout_result = tokio::time::timeout(Duration::from_secs(1), async {
        let (len, _) = listener.recv_from(&mut buf).await.expect("recv failed");
        len
    })
    .await;

    let len = timeout_result.expect("Timeout waiting for injected event");
    let received_event: naval_aviation_core::vaicom::protocol::RadioEvent =
        serde_json::from_slice(&buf[..len]).expect("Failed to parse event");

    assert_eq!(received_event.eventid, 4162);
    assert_eq!(received_event.text, "Tower, Victory 1-1, inbound");
}

#[tokio::test]
#[serial]
async fn test_scenario_loading_minimal() {
    let scenario = load_scenario("minimal").await;

    assert_eq!(scenario.chunk1.client, "VAICOMPRO");
    assert_eq!(scenario.chunk1.theatre, Some("Caucasus".to_string()));
    assert_eq!(
        scenario.chunk2.playercallsign,
        Some("Ghostrider 1-1".to_string())
    );
    assert_eq!(scenario.metadata.heartbeat_interval_ms, 500);
}

#[tokio::test]
#[serial]
async fn test_scenario_loading_carrier_approach() {
    let scenario = load_scenario("carrier_approach").await;

    assert_eq!(scenario.chunk1.theatre, Some("PersianGulf".to_string()));
    assert_eq!(
        scenario.chunk2.playercallsign,
        Some("Ghostrider 1-1".to_string())
    );
    assert_eq!(scenario.chunk2.fsmstate, Some("approach".to_string()));

    let recipients = &scenario.recipients.availablerecipients;
    assert!(recipients.contains_key("ATC"));
    assert!(recipients["ATC"]
        .iter()
        .any(|r| r.callsign == "Kennedy Tower"));
}

#[tokio::test]
#[serial]
async fn test_scenario_loading_tanker_refuel() {
    let scenario = load_scenario("tanker_refuel").await;

    assert_eq!(scenario.chunk1.theatre, Some("Caucasus".to_string()));
    assert_eq!(
        scenario.chunk2.playercallsign,
        Some("Victory 1-1".to_string())
    );

    let recipients = &scenario.recipients.availablerecipients;
    assert!(recipients.contains_key("Tanker"));
    assert!(recipients["Tanker"].iter().any(|r| r.callsign == "Texaco"));
    assert!(recipients["Tanker"].iter().any(|r| r.callsign == "Shell"));
}

#[tokio::test]
#[serial]
async fn test_mock_server_lifecycle() {
    let server = VaicomMockServer::new();

    assert!(!server.is_running());

    server.start().await.expect("Failed to start");
    assert!(server.is_running());

    server.stop();
    assert!(!server.is_running());
}

#[tokio::test]
#[serial]
async fn test_mock_server_double_start() {
    let config = MockServerConfig {
        state_port: TEST_STATE_PORT + 100,
        cmd_port: TEST_CMD_PORT + 100,
        event_port: TEST_EVENT_PORT + 100,
        scenario: None,
    };

    let server = VaicomMockServer::with_config(config);
    server.start().await.expect("First start should succeed");

    let result = server.start().await;
    assert!(result.is_err(), "Second start should fail");

    server.stop();
}

struct StateBuffer {
    last_heartbeat: Option<std::time::Instant>,
}

impl StateBuffer {
    fn new() -> Self {
        Self {
            last_heartbeat: None,
        }
    }

    fn mark_heartbeat(&mut self) {
        self.last_heartbeat = Some(std::time::Instant::now());
    }

    fn to_state(&self) -> VaicomState {
        let mut state = VaicomState::default();
        state.last_update = self.last_heartbeat;
        state
    }
}
