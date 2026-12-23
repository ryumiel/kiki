//! Private process entrypoint for the offline actual-peer qualification.
use super::*;
use std::io::{self, BufRead};

fn report(event: &str, snapshot: &Arc<SnapshotSource>) {
    println!(
        "\n{}",
        json!({"event": event, "snapshot": snapshot.lock().clone()})
    );
    io::stdout().flush().expect("flush event");
}

fn bounded<F: std::future::Future>(limit: Duration, event: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("offline driver runtime")
        .block_on(async {
            tokio::time::timeout(limit, event)
                .await
                .expect("worker event timed out")
        })
}

fn response(
    reply: oneshot::Receiver<Result<ClientSnapshot, DesktopCommandError>>,
) -> ClientSnapshot {
    bounded(Duration::from_secs(7), reply)
        .expect("worker command channel closed")
        .expect("worker command rejected")
}

#[test]
#[ignore = "run as the Frontend worker in the Go Rio qualification journey"]
fn offline_native_peer_driver() {
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    let endpoint = std::env::var("KIKI_NATIVE_ENDPOINT").expect("explicit private endpoint");
    let path = PathBuf::from(&endpoint);
    assert!(path.is_absolute(), "endpoint must be absolute");
    let mut selected = if let Ok(address) = std::env::var("KIKI_TEST_TRAINING_ENDPOINT") {
        let address: std::net::SocketAddr = address.parse().expect("numeric Training fixture");
        assert!(address.ip().is_loopback() && address.port() != 0);
        Endpoint::TcpV4(address)
    } else {
        #[cfg(windows)]
        {
            // Only the synthetic peer can use this loopback route on Windows.
            let endpoint = std::env::var("KIKI_RIO_CLIENT_ENDPOINT").unwrap();
            let address: std::net::SocketAddr = endpoint
                .strip_prefix("ws://")
                .unwrap()
                .strip_suffix("/voice")
                .unwrap()
                .parse()
                .unwrap();
            assert!(address.ip().is_loopback() && address.port() != 0 && !endpoint.contains('%'));
            Endpoint::TcpV4(address)
        }
        #[cfg(target_os = "macos")]
        Endpoint::select(
            &std::env::var_os("KIKI_RIO_CLIENT_ENDPOINT").expect("explicit Voice v4 endpoint"),
        )
        .expect("valid explicit test endpoint")
    };
    // The protected qualification keeps its fixture credentials in process memory.
    let socket = if std::env::var("KIKI_APPLE_VOICE_ROUTE").as_deref() == Ok("protected") {
        let Endpoint::TcpV4(address) = selected else {
            panic!("expected a numeric v4 fixture")
        };
        assert!(address.ip().is_loopback());
        let mut line = zeroize::Zeroizing::new(String::new());
        io::stdin()
            .read_line(&mut line)
            .expect("read fixture invitation");
        let mut pairings = crate::protected_rio::SavedPairings::default();
        let mut saved = zeroize::Zeroizing::new(Vec::new());
        pairings
            .pair_from_code(
                address,
                line.trim(),
                "Offline fixture",
                "Kiki Frontend",
                || Ok([53; 16]),
                |state| {
                    *saved = serde_json::to_vec(state).expect("serialize fixture pairing");
                    Ok(())
                },
            )
            .expect("pair fixture");
        let restored: crate::protected_rio::SavedPairings =
            serde_json::from_slice(&saved).expect("restore fixture pairing");
        let pairing = restored.active.expect("active pairing");
        let stream = crate::protected_rio::reconnect(address, &pairing, || Ok([53; 16]))
            .expect("authenticate with saved pin");
        selected = Endpoint::ProtectedV4(address, std::path::PathBuf::from(&endpoint));
        Some(ClientStream::Protected(Box::new(stream)))
    } else {
        None
    };
    let snapshot = Arc::new(SnapshotSource::new(ClientSnapshot {
        endpoint: selected.label(),
        service_ready: false,
        authorized: false,
        provider_ready: false,
        input_ready: true,
        output_ready: true,
        core_ready: false,
        conversation_mode: None,
        core_applicable: None,
        operation_active: false,
        operation_generation: 0,
        ptt_pressed: false,
        selected_input: Some("fixture mic".into()),
        selected_output: Some("fixture speaker".into()),
        available_inputs: vec!["fixture mic".into()],
        available_outputs: vec!["fixture speaker".into()],
        device_names: Default::default(),
        transcript: vec![],
        observed_actions: vec![],
        shared_conversation_id: None,
        shared_voice_role: None,
        shared_activity: None,
        general_definition_required: None,
        recovery: String::new(),
        restart_required: false,
    }));
    // SelectVoice binds to the Frontend's selected, authorized snapshot source.
    let observation = crate::client_state::Observation::new(&snapshot);
    let worker =
        ClientTransport::spawn_with_socket(selected, Arc::clone(&snapshot), None, None, socket)
            .expect("start qualification worker");
    let deadline = Instant::now() + Duration::from_secs(7);
    if std::env::var_os("KIKI_APPLE_SELECT_PAUSED_VOICE").is_some() {
        // A departing protected owner leaves the shared voice slot paused.
        // The independent Frontend must explicitly claim it before media Ready.
        let conversation = bounded(
            deadline.saturating_duration_since(Instant::now()),
            observation.wait_for_snapshot(|state| {
                state.authorized
                    && state.shared_voice_role == Some(VoiceRole::Paused)
                    && state.shared_conversation_id.is_some()
            }),
        )
        .shared_conversation_id
        .expect("paused conversation");
        report("paused", &snapshot);
        let mut selection = String::new();
        io::stdin()
            .read_line(&mut selection)
            .expect("read voice selection");
        assert_eq!(
            selection.trim(),
            "select",
            "explicit voice selection required"
        );
        report("select_input", &snapshot);
        let epoch = snapshot.attachment_epoch();
        assert!(
            snapshot.authorized_attachment_id(&epoch).is_some(),
            "no selected authorized attachment"
        );
        let (tx, rx) = oneshot::channel();
        worker
            .send(Command::SelectVoice(epoch, conversation, tx))
            .expect("submit explicit voice selection");
        report("select_submitted", &snapshot);
        let _ = response(rx);
        report("selected", &snapshot);
    }
    bounded(
        deadline.saturating_duration_since(Instant::now()),
        observation.wait_for_snapshot(|state| state.recovery.contains("Start is available")),
    );
    report("ready", &snapshot);
    let stdin = io::stdin();
    let mut pending_start = None;
    let mut admission = None;
    for line in stdin.lock().lines() {
        let line = line.expect("read test command");
        assert!(line.len() <= 1024, "test command too large");
        let command: Value = serde_json::from_str(&line).expect("test command JSON");
        let op = command["op"].as_str().expect("test command op");
        match op {
            "start_async" => {
                assert!(pending_start.is_none(), "only one pending Start");
                let (tx, rx) = oneshot::channel();
                worker.send(Command::Start(tx)).expect("send pending Start");
                pending_start = Some(rx);
                report(op, &snapshot);
            }
            "start_result" => {
                let rx = pending_start.take().expect("pending Start required");
                let outcome = matches!(bounded(Duration::from_secs(13), rx), Ok(Ok(_)));
                println!(
                    "\n{}",
                    json!({"event": op, "accepted": outcome, "snapshot": snapshot.lock().clone()})
                );
                io::stdout().flush().expect("flush pending Start result");
            }
            "start" | "press" | "release" => {
                if op == "press" && std::env::var_os("KIKI_APPLE_VOICE_ROUTE").is_some() {
                    let (tx, rx) = oneshot::channel();
                    worker.owned.lock().input_admission = Some(tx);
                    admission = Some(rx);
                }
                let (tx, rx) = oneshot::channel();
                worker
                    .send(match op {
                        "start" => Command::Start(tx),
                        "press" => Command::Ptt(true, tx),
                        _ => Command::Ptt(false, tx),
                    })
                    .expect("send worker command");
                let _ = response(rx);
                if op == "release" {
                    // Keep the quick press/release path. The local press result
                    // alone does not prove Rio admitted the buffered samples.
                    if let Some(rx) = admission.take() {
                        let grant = rx.blocking_recv().expect("input admission channel closed");
                        assert_eq!(
                            grant,
                            ("ok".into(), "input_admitted".into()),
                            "Rio input admission"
                        );
                    }
                }
                report(op, &snapshot);
            }
            "samples" => {
                let count = command["count"].as_u64().expect("sample count") as usize;
                assert!(
                    (1..=48_000).contains(&count),
                    "sample count outside fixture bounds"
                );
                worker
                    .send(Command::InjectSamples(vec![0.25; count]))
                    .expect("inject fixture samples");
                report(op, &snapshot);
            }
            "snapshot" => report(op, &snapshot),
            "media" | "output_done" | "played" => {
                if op != "media" {
                    let (tx, rx) = oneshot::channel();
                    let event = if op == "output_done" {
                        Command::AwaitOutputDone(tx)
                    } else {
                        Command::AwaitPlayback(tx)
                    };
                    worker.send(event).expect("request output event");
                    // The Go controller bounds the lifetime of this child.
                    rx.blocking_recv().expect("output worker stopped");
                }
                let (tx, rx) = oneshot::channel();
                worker
                    .send(Command::InspectMedia(tx))
                    .expect("inspect media");
                let media = bounded(Duration::from_secs(2), rx).expect("media inspection failed");
                println!(
                    "\n{}",
                    json!({"event": op, "media": media, "snapshot": snapshot.lock().clone()})
                );
                io::stdout().flush().expect("flush media report");
            }
            "drain" => {
                let frames = command["frames"].as_u64().expect("device frames") as usize;
                assert!((1..=48_000).contains(&frames), "bounded device frames");
                worker
                    .send(Command::DrainOutput(frames))
                    .expect("drain output");
                report(op, &snapshot);
            }
            #[cfg(target_os = "macos")]
            "input_fault" => {
                worker.send(Command::FailInput).expect("fail input");
                report(op, &snapshot);
            }
            "idle" => {
                let state = bounded(
                    Duration::from_secs(2),
                    observation.wait_for_snapshot(|state| {
                        !state.operation_active
                            || !state.authorized
                            || state.ptt_pressed
                            || Some(u64::from(state.operation_generation))
                                != command["generation"].as_u64()
                            || state.shared_conversation_id.as_deref()
                                != command["conversation"].as_str()
                    }),
                );
                println!("\n{}", json!({"event": op, "snapshot": state}));
                io::stdout().flush().expect("flush idle report");
            }
            "end" => {
                let (tx, rx) = oneshot::channel();
                worker.mark_end();
                worker.send(Command::End(Some(tx))).expect("send End");
                let _ = response(rx);
                report(op, &snapshot);
            }
            "quit" => {
                report(op, &snapshot);
                break;
            }
            _ => panic!("unsupported private test command: {op}"),
        }
    }
    worker.stop();
    assert!(
        !snapshot.lock().operation_active,
        "worker retained an operation"
    );
}
