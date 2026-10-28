use std::time::Duration;

use kiki_dcs::vaicom::mock::{
    inject_radio_message, CommandReceiver, EventEmitter, MockServerConfig, ScenarioLoader,
    VaicomMockServer,
};
use kiki_dcs::vaicom::protocol::VaicomCommand;
use kiki_dcs::vaicom::state::VaicomState;

use tokio::net::UdpSocket;

async fn state_fixture(
    scenario: Option<kiki_dcs::vaicom::mock::Scenario>,
) -> (VaicomMockServer, UdpSocket) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let config = MockServerConfig {
        state_port: socket.local_addr().unwrap().port(),
        cmd_port: 0,
        event_port: 0,
        scenario,
    };
    (VaicomMockServer::with_config(config), socket)
}

async fn load_scenario(name: &str) -> kiki_dcs::vaicom::mock::Scenario {
    let path = format!("tests/scenarios/{}.yaml", name);
    ScenarioLoader::load_from_file(&path).expect("Failed to load scenario")
}

#[tokio::test]
async fn test_state_freshness_with_heartbeat() {
    let scenario = load_scenario("minimal").await;

    let (server, socket) = state_fixture(Some(scenario)).await;
    server.start().await.expect("Failed to start mock server");

    let mut buffer = [0u8; 65535];
    let mut state_buffer = StateBuffer::new();
    let mut received_heartbeat = false;

    let timeout = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let (len, _) = socket.recv_from(&mut buffer).await.expect("recv failed");
            if let Ok(chunk) =
                serde_json::from_slice::<kiki_dcs::vaicom::protocol::StateChunk>(&buffer[..len])
            {
                if chunk.cid == 12 {
                    received_heartbeat = true;
                    state_buffer.mark_heartbeat();
                    break;
                }
            }
        }
    });

    let result = timeout.await;
    server.shutdown().await;
    result.expect("Timeout waiting for heartbeat");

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

    server.shutdown().await;
}

#[tokio::test]
async fn test_state_staleness_without_heartbeat() {
    let state = VaicomState::default();
    assert!(state.is_stale(), "Default state should be stale");
    assert!(!state.is_fresh(), "Default state should not be fresh");
}

#[tokio::test]
async fn test_command_capture() {
    let mut receiver = CommandReceiver::start_on_port(0)
        .await
        .expect("Failed to start command receiver");

    let sender_socket = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind sender socket");
    let target = format!("127.0.0.1:{}", receiver.port());

    let cmd = VaicomCommand::RequestUpdate {
        client: "TEST_INTEGRATION".to_string(),
        debug: false,
    };
    let json = serde_json::to_vec(&cmd).expect("Failed to serialize command");
    sender_socket
        .send_to(&json, &target)
        .await
        .expect("Failed to send command");

    let captured = tokio::time::timeout(Duration::from_secs(2), async {
        while receiver.received_commands().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    receiver.shutdown().await;
    captured.expect("command capture readiness");

    let received = receiver.received_commands();
    assert!(
        received.len() == 1,
        "Should have received at least one command"
    );

    match &received[0] {
        VaicomCommand::RequestUpdate { client, debug } => {
            assert_eq!(client, "TEST_INTEGRATION");
            assert!(!(*debug));
        }
        _ => panic!("Expected RequestUpdate command, got {:?}", received[0]),
    }
}

#[tokio::test]
async fn test_command_capture_aicomms() {
    let mut receiver = CommandReceiver::start_on_port(0)
        .await
        .expect("Failed to start command receiver");

    let sender_socket = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind sender socket");
    let target = format!("127.0.0.1:{}", receiver.port());

    let cmd = VaicomCommand::AiComms {
        command: 4105,
        dcsid: "wMsgLeaderInbound".to_string(),
        reccat: "ATC".to_string(),
        selectunit: 16777472,
        selectrecipient: "Batumi Tower".to_string(),
        insert: true,
        parameters: vec![],
        client: "KIKI".to_string(),
    };
    let json = serde_json::to_vec(&cmd).expect("Failed to serialize command");
    sender_socket
        .send_to(&json, &target)
        .await
        .expect("Failed to send command");

    let captured = tokio::time::timeout(Duration::from_secs(2), async {
        while receiver.received_commands().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    receiver.shutdown().await;
    captured.expect("command capture readiness");

    let received = receiver.received_commands();
    assert!(
        received.len() == 1,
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
            assert_eq!(client, "KIKI");
        }
        _ => panic!("Expected AiComms command, got {:?}", received[0]),
    }
}

#[tokio::test]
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
    let received_event: kiki_dcs::vaicom::protocol::RadioEvent =
        serde_json::from_str(received_json).expect("Failed to parse event");

    assert!(received_event.domsg);
    assert_eq!(received_event.eventid, 4162);
    assert_eq!(received_event.text, "Ghostrider 1-1, Texaco, ready for you");
    assert_eq!(received_event.sender.id, 200002);
    assert_eq!(received_event.receiver.id, 100001);
}

#[tokio::test]
async fn test_event_injection_explicit_destination() {
    let listener = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind isolated event listener");

    let emitter = EventEmitter::with_port(listener.local_addr().unwrap().port());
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
    let received_event: kiki_dcs::vaicom::protocol::RadioEvent =
        serde_json::from_slice(&buf[..len]).expect("Failed to parse event");

    assert_eq!(received_event.eventid, 4162);
    assert_eq!(received_event.text, "Tower, Victory 1-1, inbound");
}

#[tokio::test]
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
async fn test_mock_server_lifecycle() {
    let (server, _listener) = state_fixture(None).await;

    assert!(!server.is_running());

    server.start().await.expect("Failed to start");
    assert!(server.is_running());

    server.shutdown().await;
    assert!(!server.is_running());
}

#[tokio::test]
async fn test_mock_server_double_start() {
    let (server, _listener) = state_fixture(None).await;
    server.start().await.expect("First start should succeed");

    let result = server.start().await;
    server.shutdown().await;
    assert!(result.is_err(), "Second start should fail");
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
        VaicomState {
            last_update: self.last_heartbeat,
            ..Default::default()
        }
    }
}

/// Each pair overlaps socket lifetimes and verifies all three VAICOM paths.
#[tokio::test]
async fn concurrent_fixtures_capture_only_their_own_packets() {
    async fn run(identity: &str) {
        let mut receiver = CommandReceiver::start_on_port(0).await.unwrap();
        let address = (std::net::Ipv4Addr::LOCALHOST, receiver.port()).into();
        let client = kiki_dcs::vaicom::VaicomClient::with_target(address)
            .await
            .unwrap();
        let events = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let emitter = EventEmitter::with_port(events.local_addr().unwrap().port());
        let mut scenario = kiki_dcs::vaicom::mock::Scenario::default();
        scenario.chunk1.client = identity.into();
        let (server, states) = state_fixture(Some(scenario)).await;
        server.start().await.unwrap();
        // Assertions run in an owned child so even a panic joins both workers.
        let owned_identity = identity.to_string();
        let assertions = tokio::spawn(async move {
            client
                .send_command(VaicomCommand::RequestUpdate {
                    client: owned_identity.clone(),
                    debug: false,
                })
                .await
                .unwrap();
            emitter
                .inject_event(&inject_radio_message(4162, &owned_identity, 1, 2))
                .await
                .unwrap();
            let mut bytes = [0; 65535];
            let len = tokio::time::timeout(Duration::from_secs(2), events.recv(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            let event: kiki_dcs::vaicom::protocol::RadioEvent =
                serde_json::from_slice(&bytes[..len]).unwrap();
            assert_eq!(event.text, owned_identity);
            let len = tokio::time::timeout(Duration::from_secs(2), states.recv(&mut bytes))
                .await
                .unwrap()
                .unwrap();
            let chunk: serde_json::Value = serde_json::from_slice(&bytes[..len]).unwrap();
            assert_eq!(chunk["client"], owned_identity);
        })
        .await;
        let captured = tokio::time::timeout(Duration::from_secs(2), async {
            while receiver.received_commands().is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        server.shutdown().await;
        receiver.shutdown().await;
        assertions.unwrap();
        captured.unwrap();
        let packets = receiver.received_commands();
        assert_eq!(packets.len(), 1);
        assert!(
            matches!(&packets[0], VaicomCommand::RequestUpdate { client, .. } if client == identity)
        );
    }
    for _ in 0..3 {
        tokio::join!(run("isolated-first"), run("isolated-second"));
    }
}

#[tokio::test]
async fn receiver_setup_failure_and_joined_shutdown_release_the_socket() {
    for _ in 0..3 {
        let mut receiver = CommandReceiver::start_on_port(0).await.unwrap();
        let port = receiver.port();
        assert!(CommandReceiver::start_on_port(port).await.is_err());
        receiver.shutdown().await;
        receiver.shutdown().await;
        // Rebinding a released fixture port is a cleanup assertion, not discovery.
        let socket = UdpSocket::bind(("127.0.0.1", port)).await.unwrap();
        drop(socket);
    }
}

#[tokio::test]
async fn mock_shutdown_before_first_poll_and_restart_are_joined() {
    let (server, listener) = state_fixture(None).await;
    for _ in 0..3 {
        server.start().await.unwrap();
        server.stop();
        server.start().await.unwrap();
        server.shutdown().await;
        assert!(!server.is_running());
        let mut bytes = [0; 65535];
        assert!(
            tokio::time::timeout(Duration::from_millis(30), listener.recv(&mut bytes))
                .await
                .is_err()
        );
    }
}
