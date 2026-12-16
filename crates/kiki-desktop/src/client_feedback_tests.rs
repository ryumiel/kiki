use super::*;
use crate::client_state::Observation;
use kiki_desktop_contracts::feedback::{FeedbackDraft as Action, FeedbackReply};

fn client(integration: bool) -> (Worker, Observation) {
    let mut w = shared_settings_fixture(None);
    let observation = Observation::new(&w.snapshot);
    if integration {
        w.endpoint = Endpoint::TrainingObserver("127.0.0.1:1".parse().unwrap(), "unused".into());
    }
    w.receive(json!({"type":"conversation_snapshot","conversation_id":SHARED_CONVERSATION,"seq":"0","state":{"operation_id":null,"activity":null},"history_truncated":false}));
    w.receive(json!({"type":"conversation_ready","conversation_id":SHARED_CONVERSATION,"seq":"0"}));
    w.feedback.attach(Some([1; 32]));
    w.feedback.available = true;
    (w, observation)
}

fn begin(
    w: &mut Worker,
    action: Action,
) -> oneshot::Receiver<Result<FeedbackReply, DesktopCommandError>> {
    let (send, receive) = oneshot::channel();
    w.command(Command::Feedback(
        w.snapshot.attachment_epoch(),
        Arc::new(AtomicBool::new(true)),
        Box::new(action),
        send,
    ));
    receive
}

fn form(title: &str) -> Action {
    Action::Submit {
        title: title.into(),
        observation: "한글 <b> & test  ".into(),
        expected: None,
        steps: None,
        corrects: None,
    }
}

#[test]
fn feedback_recovery_is_status_only_and_bound_to_the_paired_host() {
    for observer in [false, true] {
        let (mut w, _selected) = client(observer);
        let mut lost = begin(&mut w, form("Panel"));
        let original = frames(&w, "feedback_submit").pop().unwrap();
        assert_eq!(original["intent_id"].as_str().unwrap().len(), 32);
        assert!(begin(&mut w, form("Other")).try_recv().unwrap().is_err());
        w.receive(json!({"type":"feedback_submit_reply","request_id":999,"result":"saved"}));
        assert!(lost.try_recv().is_err());
        w.feedback.disconnect();
        w.feedback.attach(Some([1; 32]));
        w.feedback.available = true;
        assert!(begin(&mut w, form("Changed")).try_recv().unwrap().is_err());
        let mut status = begin(&mut w, Action::Status);
        let query = frames(&w, "feedback_status").pop().unwrap();
        assert_eq!(query["intent_id"], original["intent_id"]);
        assert!(query.get("observation").is_none());
        assert_eq!(frames(&w, "feedback_submit").len(), 1);
        w.feedback.disconnect();
        w.feedback.attach(Some([2; 32]));
        w.feedback.available = true;
        assert!(begin(&mut w, Action::Status).try_recv().unwrap().is_err());
        assert!(status.try_recv().is_err());
        assert_eq!(frames(&w, "feedback_status").len(), 1);
        w.feedback.available = false;
        assert_eq!(
            begin(&mut w, form("Offline"))
                .try_recv()
                .unwrap()
                .unwrap()
                .result,
            "unsupported"
        );
        w.snapshot.lock().revoke_attachment();
        assert!(begin(&mut w, Action::List { cursor: None })
            .try_recv()
            .unwrap()
            .is_err());
    }
}

#[test]
fn feedback_voice_requires_local_turn_and_confirmed_result() {
    let (mut w, _selected) = client(false);
    let frame = json!({"type":"feedback_voice_result","operation_id":SHARED_OPERATION,"utterance_id":1,"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"});
    w.receive(frame.clone());
    assert!(begin(&mut w, Action::Inspect)
        .try_recv()
        .unwrap()
        .unwrap()
        .voice_record
        .is_none());
    w.feedback.started(SHARED_OPERATION, 1);
    w.receive(frame);
    assert_eq!(
        begin(&mut w, Action::Inspect)
            .try_recv()
            .unwrap()
            .unwrap()
            .voice_record
            .as_deref(),
        Some(SHARED_CONVERSATION)
    );
    assert!(frames(&w, "feedback_submit").is_empty());
}

#[test]
fn feedback_closed_panel_preserves_an_earlier_confirmed_key() {
    let (mut w, _selected) = client(true);
    let sink = w.feedback.inbox.sink([1; 32]);
    sink(SHARED_OPERATION, 1, None);
    sink(
        SHARED_OPERATION,
        1,
        Some(&json!({"result":"saved","record_id":SHARED_CONVERSATION})),
    );
    sink(SHARED_OPERATION, 2, None);
    let _inspect = begin(&mut w, Action::Inspect);
    let _request = begin(&mut w, Action::VoiceStatus);
    let latest = frames(&w, "feedback_status").pop().unwrap();
    w.receive(json!({"type":"feedback_status_reply","request_id":latest["request_id"],"result":"unknown"}));
    let _prior = begin(&mut w, Action::VoiceStatus);
    assert_eq!(
        frames(&w, "feedback_status").pop().unwrap()["utterance_id"],
        1
    );
}

#[test]
fn feedback_closed_integration_only_collects_its_paired_turns() {
    let (mut w, _selected) = client(true);
    let sink = w.feedback.inbox.sink([1; 32]);
    let result =
        json!({"type":"feedback_voice_result","result":"saved","record_id":SHARED_CONVERSATION});
    let inspect = |w: &mut Worker| begin(w, Action::Inspect).try_recv().unwrap().unwrap();
    sink(SHARED_OPERATION, 1, Some(&result));
    assert!(inspect(&mut w).voice.is_none());
    sink(SHARED_OPERATION, 2, None);
    sink(SHARED_OPERATION, 2, Some(&result));
    assert_eq!(
        inspect(&mut w).voice_record.as_deref(),
        Some(SHARED_CONVERSATION)
    );
    sink(SHARED_OPERATION, 3, None);
    w.feedback.attach(Some([2; 32]));
    w.feedback.available = true;
    sink(SHARED_OPERATION, 3, Some(&result));
    assert!(!inspect(&mut w).voice_check);
    assert!(inspect(&mut w).voice.is_none());
    assert!(begin(&mut w, Action::VoiceStatus)
        .try_recv()
        .unwrap()
        .is_err());
    assert!(frames(&w, "feedback_status").is_empty());
    assert!(frames(&w, "feedback_submit").is_empty());
}

#[test]
fn feedback_saved_before_disconnect_remains_recoverable_only_here() {
    for voice in [true, false] {
        let (mut w, _selected) = client(false);
        let action = || {
            if voice {
                Action::VoiceStatus
            } else {
                Action::Status
            }
        };
        let mut saved = json!({"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"});
        let mut key = json!({});
        if voice {
            w.feedback.started(SHARED_OPERATION, 1);
            saved["type"] = json!("feedback_voice_result");
            saved["operation_id"] = json!(SHARED_OPERATION);
            saved["utterance_id"] = json!(1);
        } else {
            let delivery = begin(&mut w, form("Panel"));
            let submit = frames(&w, "feedback_submit").pop().unwrap();
            key = submit["intent_id"].clone();
            saved["type"] = json!("feedback_submit_reply");
            saved["request_id"] = submit["request_id"].clone();
            drop(delivery);
        }
        w.receive(saved);
        w.feedback.disconnect();
        w.feedback.attach(Some([1; 32]));
        w.feedback.available = true;
        let _query = begin(&mut w, action());
        let frame = frames(&w, "feedback_status")
            .pop()
            .expect("recover an undelivered receipt");
        if voice {
            assert_eq!(frame["operation_id"], SHARED_OPERATION);
            assert_eq!(frame["utterance_id"], 1);
        } else {
            assert_eq!(frame["intent_id"], key);
        }
        w.feedback.attach(Some([2; 32]));
        w.feedback.available = true;
        assert!(begin(&mut w, action()).try_recv().unwrap().is_err());
        assert_eq!(frames(&w, "feedback_status").len(), 1);
    }
}

#[test]
fn feedback_storage_failure_preserves_status_key() {
    let (mut w, _selected) = client(false);
    let mut submit = begin(&mut w, form("A"));
    let original = frames(&w, "feedback_submit").pop().unwrap();
    w.receive(json!({"type":"feedback_submit_reply","request_id":original["request_id"],"result":"error","reason":"unavailable"}));
    assert!(submit.try_recv().unwrap().unwrap().uncertain);
    assert!(begin(&mut w, form("B")).try_recv().unwrap().is_err());
    let _status = begin(&mut w, Action::Status);
    assert_eq!(
        frames(&w, "feedback_status")[0]["intent_id"],
        original["intent_id"]
    );
}

#[test]
fn feedback_rejected_primary_releases_only_after_definitive_status() {
    let (mut w, _selected) = client(false);
    let _submit = begin(
        &mut w,
        Action::Text {
            conversation: SHARED_CONVERSATION.into(),
            text: "Record the blank page.".into(),
        },
    );
    let original = frames(&w, "feedback_submit").pop().unwrap();
    w.feedback.disconnect();
    w.feedback.attach(Some([1; 32]));
    w.feedback.available = true;
    assert!(begin(&mut w, form("Other")).try_recv().unwrap().is_err());
    for reason in ["unavailable", "not_found"] {
        let mut status = begin(&mut w, Action::Status);
        let query = frames(&w, "feedback_status").pop().unwrap();
        assert_eq!(query["intent_id"], original["intent_id"]);
        w.receive(json!({"type":"feedback_status_reply","request_id":query["request_id"],"result":"error","reason":reason}));
        assert_eq!(
            status.try_recv().unwrap().unwrap().uncertain,
            reason == "unavailable"
        );
    }
    assert_eq!(frames(&w, "feedback_submit").len(), 1);
    let _fresh = begin(&mut w, form("Other"));
    let next = frames(&w, "feedback_submit").pop().unwrap();
    assert_ne!(next["intent_id"], original["intent_id"]);
}

#[test]
fn feedback_separate_form_preserves_checked_text() {
    let (mut w, _selected) = client(false);
    let text = || Action::Text {
        conversation: SHARED_CONVERSATION.into(),
        text: "Record the blank page.".into(),
    };
    let reconnect = |w: &mut Worker| {
        w.feedback.disconnect();
        w.feedback.attach(Some([1; 32]));
        w.feedback.available = true;
    };
    let _lost = begin(&mut w, text());
    let original = frames(&w, "feedback_submit").pop().unwrap();
    reconnect(&mut w);
    assert!(begin(&mut w, form("Other")).try_recv().unwrap().is_err());
    let mut status = begin(&mut w, Action::Status);
    let query = frames(&w, "feedback_status").pop().unwrap();
    assert_eq!(query["intent_id"], original["intent_id"]);
    assert!(begin(&mut w, form("Other")).try_recv().unwrap().is_err());
    w.receive(json!({"type":"feedback_status_reply","request_id":query["request_id"],"result":"error","reason":"unavailable"}));
    assert!(status.try_recv().unwrap().unwrap().uncertain);
    reconnect(&mut w);
    assert!(begin(&mut w, text()).try_recv().unwrap().is_err());
    let reopened = begin(&mut w, Action::Inspect).try_recv().unwrap().unwrap();
    assert!(reopened.uncertain && reopened.form_available);
    let _form = begin(&mut w, form("Other"));
    let separate = frames(&w, "feedback_submit").pop().unwrap();
    assert_ne!(separate["intent_id"], original["intent_id"]);
    reconnect(&mut w);
    assert!(begin(&mut w, form("Third")).try_recv().unwrap().is_err());
    let mut form_status = begin(&mut w, Action::Status);
    let query = frames(&w, "feedback_status").pop().unwrap();
    assert_eq!(query["intent_id"], separate["intent_id"]);
    w.receive(json!({"type":"feedback_status_reply","request_id":query["request_id"],"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"}));
    assert_eq!(form_status.try_recv().unwrap().unwrap().result, "saved");
    assert!(begin(&mut w, text()).try_recv().unwrap().is_err());
    let mut text_status = begin(&mut w, Action::Status);
    let query = frames(&w, "feedback_status").pop().unwrap();
    assert_eq!(query["intent_id"], original["intent_id"]);
    w.receive(json!({"type":"feedback_status_reply","request_id":query["request_id"],"result":"committed_local","sync_status":"sync_failed"}));
    let result = text_status.try_recv().unwrap().unwrap();
    assert!(!result.uncertain);
    assert_eq!(result.sync_status.as_deref(), Some("sync_failed"));
    assert_eq!(frames(&w, "feedback_submit").len(), 2);
}

fn restart(w: &mut Worker) {
    assert!(w.receive_shared(
        &json!({"type":"conversation_event","conversation_id":SHARED_OPERATION,"seq":"1",
        "event":{"type":"restarted","state":{"operation_id":null,"activity":null}}})
    ));
}

#[tokio::test]
async fn feedback_lost_command_delivery_blocks_a_fresh_submit() {
    let (mut w, _selected) = client(false);
    let (send, commands) = mpsc::sync_channel(1);
    let state = crate::client::ClientState::transport_fixture("fixture".into());
    state.set_transport_fixture(test_transport(&w, &send, &send, true));
    let request = state.feedback(w.snapshot.attachment_epoch(), form("A"));
    tokio::pin!(request);
    tokio::select! {biased; _=&mut request=>panic!("request returned early"), _=tokio::task::yield_now()=>{}}
    w.command(commands.try_recv().unwrap());
    let frame = frames(&w, "feedback_submit").pop().unwrap();
    w.receive(json!({"type":"feedback_submit_reply","request_id":frame["request_id"],"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"}));
    w.disconnect("EOF");
    assert!(request.await.is_err());
    let (mut reconnected, _new_selection) = client(false);
    reconnected.feedback = std::mem::take(&mut w.feedback);
    reconnected.feedback.attach(Some([1; 32]));
    reconnected.feedback.available = true;
    assert!(
        begin(&mut reconnected, Action::Inspect)
            .try_recv()
            .unwrap()
            .unwrap()
            .uncertain
    );
    assert!(begin(&mut reconnected, form("A"))
        .try_recv()
        .unwrap()
        .is_err());
    let _status = begin(&mut reconnected, Action::Status);
    let query = frames(&reconnected, "feedback_status").pop().unwrap();
    assert_eq!(query["intent_id"], frame["intent_id"]);
    reconnected.receive(json!({"type":"feedback_status_reply","request_id":query["request_id"],"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"}));
    assert!(
        !begin(&mut reconnected, Action::Inspect)
            .try_recv()
            .unwrap()
            .unwrap()
            .uncertain
    );
}

#[tokio::test]
async fn feedback_restart_preserves_confirmed_save() {
    let (mut w, _selected) = client(false);
    let (send, commands) = mpsc::sync_channel(1);
    let state = crate::client::ClientState::transport_fixture("fixture".into());
    state.set_transport_fixture(test_transport(&w, &send, &send, true));
    let request = state.feedback(w.snapshot.attachment_epoch(), form("A"));
    tokio::pin!(request);
    tokio::select! {biased; _=&mut request=>panic!("request returned early"), _=tokio::task::yield_now()=>{}}
    w.command(commands.try_recv().unwrap());
    let frame = frames(&w, "feedback_submit").pop().unwrap();
    w.receive(json!({"type":"feedback_submit_reply","request_id":frame["request_id"],"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"}));
    restart(&mut w);
    assert_eq!(
        request.await.unwrap().record_id.as_deref(),
        Some(SHARED_CONVERSATION)
    );
}

#[test]
fn feedback_restart_retires_unsent_text() {
    let (mut w, _selected) = client(false);
    let mut submit = begin(
        &mut w,
        Action::Text {
            conversation: SHARED_CONVERSATION.into(),
            text: "Report that.".into(),
        },
    );
    restart(&mut w);
    assert!(frames(&w, "feedback_submit").is_empty());
    assert!(submit.try_recv().unwrap().is_err());
}

#[test]
fn feedback_rejected_input_never_owns_the_next_speakers_key() {
    for accepted in [false, true] {
        let (mut w, _selected) = client(false);
        w.operation = Some(SHARED_OPERATION.to_owned());
        let request=w.issue("ptt_press",json!({"operation_id":SHARED_OPERATION,"utterance_id":1,"interruption":{"kind":"none"}}),None).unwrap();
        let inspect = |worker: &mut Worker| {
            begin(worker, Action::Inspect)
                .try_recv()
                .unwrap()
                .unwrap()
                .voice_check
        };
        assert!(!inspect(&mut w));
        let (result, reason) = if accepted {
            ("ok", "input_admitted")
        } else {
            ("not_ready", "media_not_ready")
        };
        w.receive(json!({"type":"reply","request_id":request,"result":result,"reason":reason,"operation_id":SHARED_OPERATION}));
        assert_eq!(inspect(&mut w), accepted);
    }
}

#[test]
fn feedback_failed_status_does_not_hide_an_earlier_report() {
    let (mut w, _selected) = client(false);
    w.feedback.started(SHARED_OPERATION, 1);
    w.feedback.started(SHARED_OPERATION, 2);
    for expected in [2, 1, 2] {
        let _pending = begin(&mut w, Action::VoiceStatus);
        let last = frames(&w, "feedback_status").pop().unwrap();
        assert_eq!(last["utterance_id"], expected);
        w.receive(json!({"type":"feedback_status_reply","request_id":last["request_id"],"result":"error","reason":"unavailable"}));
    }
}

#[test]
fn feedback_status_order_never_evicts_a_recent_turn() {
    for checks in [1, 3] {
        let (mut w, _selected) = client(false);
        for id in 1..=16 {
            w.feedback.started(SHARED_OPERATION, id);
        }
        for expected in [16, 15, 14].into_iter().take(checks) {
            let _check = begin(&mut w, Action::VoiceStatus);
            let last = frames(&w, "feedback_status").pop().unwrap();
            assert_eq!(last["utterance_id"], expected);
            w.receive(json!({"type":"feedback_status_reply","request_id":last["request_id"],"result":"unknown"}));
        }
        w.feedback.started(SHARED_OPERATION, 17);
        let result = |id| json!({"type":"feedback_voice_result","operation_id":SHARED_OPERATION,"utterance_id":id,"result":"saved","record_id":SHARED_CONVERSATION,"created_at":"2026-12-12T03:04:05Z"});
        let inspect = |w: &mut Worker| {
            begin(w, Action::Inspect)
                .try_recv()
                .unwrap()
                .unwrap()
                .voice_record
        };
        w.receive(result(16));
        assert_eq!(inspect(&mut w).as_deref(), Some(SHARED_CONVERSATION));
        w.receive(json!({"type":"feedback_voice_result","operation_id":SHARED_OPERATION,"utterance_id":1,"result":"ignored"}));
        assert_eq!(inspect(&mut w).as_deref(), Some(SHARED_CONVERSATION));
        for expected in [17, 16, 15] {
            let _check = begin(&mut w, Action::VoiceStatus);
            let next = frames(&w, "feedback_status").pop().unwrap();
            assert_eq!(next["utterance_id"], expected);
            w.receive(json!({"type":"feedback_status_reply","request_id":next["request_id"],"result":"unknown"}));
        }
    }
}

#[test]
fn feedback_status_reaches_earlier_voice_turn() {
    let (mut w, _selected) = client(false);
    w.feedback.started(SHARED_OPERATION, 1);
    w.feedback.started(SHARED_OPERATION, 2);
    let _first = begin(&mut w, Action::VoiceStatus);
    let latest = frames(&w, "feedback_status").pop().unwrap();
    assert_eq!(latest["utterance_id"], 2);
    w.receive(json!({"type":"feedback_status_reply","request_id":latest["request_id"],"result":"unknown"}));
    let _second = begin(&mut w, Action::VoiceStatus);
    assert_eq!(
        frames(&w, "feedback_status").pop().unwrap()["utterance_id"],
        1
    );
}

#[tokio::test]
async fn feedback_unsupported_observer_remains_distinct_after_shutdown() {
    let (mut w, _selected) = client(true);
    let (send, _commands) = mpsc::sync_channel(1);
    let state = crate::client::ClientState::transport_fixture("fixture".into());
    state.set_transport_fixture(test_transport(&w, &send, &send, true));
    w.disconnect("test");
    w.shared_stream = true;
    w.send_hello();
    w.receive(json!({"type":"hello_reply","request_id":1,"version":3,"mode":"general","result":"ok","reason":"version_accepted"}));
    w.disconnect("client stopped");
    assert_eq!(
        state
            .feedback(String::new(), Action::Inspect)
            .await
            .unwrap()
            .result,
        "unsupported"
    );
}

// The Go fixture supplies enrollment and a TCP endpoint. No client sees its store.
struct Peer {
    worker: Worker,
    _selected: Observation,
    socket: BufReader<TcpStream>,
    decoder: Decoder,
}
impl Peer {
    fn connect(address: &str, observer: bool, previous: Option<(Worker, Observation)>) -> Self {
        Self::connect_pinned(address, observer, previous, [1; 32])
    }
    fn connect_pinned(
        address: &str,
        observer: bool,
        previous: Option<(Worker, Observation)>,
        pin: [u8; 32],
    ) -> Self {
        let (mut worker, selected) = previous.unwrap_or_else(|| client(observer));
        worker.disconnect("test reconnect");
        worker.feedback.attach(Some(pin));
        worker.shared_stream = true;
        worker.send_hello();
        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut peer = Self {
            worker,
            _selected: selected,
            socket: BufReader::new(socket),
            decoder: Decoder::new_stream(Direction::Server, true, true).unwrap(),
        };
        peer.flush();
        while peer.worker.shared_cursor.ready().is_none() {
            peer.read();
            assert!(
                peer.worker.shared_stream,
                "{}",
                peer.worker.snapshot.lock().recovery
            );
        }
        assert!(peer.worker.feedback.available);
        peer
    }
    fn flush(&mut self) {
        while let Some(line) = self.worker.writer.pop_front() {
            self.socket.get_mut().write_all(&line.bytes).unwrap();
            self.worker.control_bytes -= line.bytes.len();
            if let Some(request) = line
                .request_id
                .and_then(|id| self.worker.pending.get_mut(&id))
            {
                request.sent = true;
            }
        }
    }
    fn read(&mut self) {
        let mut bytes = Vec::new();
        assert!(self.socket.read_until(b'\n', &mut bytes).unwrap() > 0);
        self.decoder
            .push(&bytes, &mut |frame| {
                assert_ne!(
                    frame["type"], "feedback_voice_result",
                    "private result leaked to a non-requester"
                );
                self.worker.receive(frame)
            })
            .unwrap();
    }
    fn request(&mut self, action: Action) -> FeedbackReply {
        let mut receive = begin(&mut self.worker, action);
        self.flush();
        loop {
            match receive.try_recv() {
                Ok(reply) => return reply.unwrap(),
                Err(oneshot::error::TryRecvError::Empty) => self.read(),
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[test]
#[ignore = "requires Go and the Rio service fixture"]
fn feedback_remote_rio() {
    let control = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut go = std::process::Command::new("go")
        .args([
            "test",
            "./internal/voice",
            "-count=1",
            "-run",
            "^TestFeedbackDesktopPeers$",
        ])
        .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../kiki-rio"))
        .env(
            "KIKI_FEEDBACK_FIXTURE_PORT",
            control.local_addr().unwrap().port().to_string(),
        )
        .spawn()
        .unwrap();
    control.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut control = loop {
        if let Ok((conn, _)) = control.accept() {
            break BufReader::new(conn);
        }
        assert!(go.try_wait().unwrap().is_none() && Instant::now() < deadline);
        thread::sleep(Duration::from_millis(50));
    };
    control.get_mut().set_nonblocking(false).unwrap();
    control
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut saved = Vec::new();
    let mut previous = None;
    let mut lost_id = None;
    for restart in [false, true] {
        let mut address = String::new();
        control.read_line(&mut address).unwrap();
        let target: std::net::SocketAddr = address.trim().parse().unwrap();
        assert!(target.ip().is_loopback());
        let mut frontend = Peer::connect(address.trim(), false, previous.take());
        let mut integration = Peer::connect(address.trim(), true, None);
        if !restart {
            let text = integration.request(Action::Text {
                conversation: integration
                    .worker
                    .shared_cursor
                    .ready()
                    .unwrap()
                    .0
                    .to_owned(),
                text: "Report the problem.".into(),
            });
            assert_eq!(text.reason.as_deref(), Some("unavailable"));
            assert!(text.uncertain);
            assert_eq!(integration.request(Action::Status).result, "unknown");
            for reverse in [false, true] {
                let (writer, reader) = if reverse {
                    (&mut integration, &mut frontend)
                } else {
                    (&mut frontend, &mut integration)
                };
                let receipt =
                    writer.request(form(if reverse { "Integration" } else { "Frontend" }));
                assert_eq!(receipt.result, "saved");
                let record_id = receipt.record_id.unwrap();
                let page = reader.request(Action::List { cursor: None });
                assert_eq!(page.items[0].record_id, record_id);
                let read = || Action::Read {
                    record_id: record_id.clone(),
                };
                let original = reader.request(read()).markdown.unwrap();
                assert!(original.ends_with("한글 <b> & test  \n"));
                assert_eq!(writer.request(read()).markdown.as_ref(), Some(&original));
                saved.push((record_id, original));
            }
            // Discard a committed reply without feeding it to the client.
            let _lost = begin(&mut frontend.worker, form("Lost reply"));
            frontend.flush();
            loop {
                let mut line = String::new();
                assert!(frontend.socket.read_line(&mut line).unwrap() > 0);
                let frame: Value = serde_json::from_str(&line).unwrap();
                if frame["type"] == "feedback_submit_reply" {
                    assert_eq!(frame["result"], "saved");
                    lost_id = Some(frame["record_id"].as_str().unwrap().to_owned());
                    break;
                }
            }
            previous = Some((frontend.worker, frontend._selected));
            drop(frontend.socket);
        } else {
            let status = frontend.request(Action::Status);
            assert_eq!(status.result, "saved");
            assert_eq!(status.record_id, lost_id);
            for peer in [&mut frontend, &mut integration] {
                assert_eq!(peer.request(Action::List { cursor: None }).items.len(), 3);
                for (record_id, original) in &saved {
                    assert_eq!(
                        peer.request(Action::Read {
                            record_id: record_id.clone()
                        })
                        .markdown
                        .as_ref(),
                        Some(original)
                    );
                }
            }
            let observation = integration.request(Action::Text {
                conversation: integration
                    .worker
                    .shared_cursor
                    .ready()
                    .unwrap()
                    .0
                    .to_owned(),
                text: "Panel froze.".into(),
            });
            assert_eq!(observation.result, "ignored");
            let report = integration.request(Action::Text {
                conversation: integration
                    .worker
                    .shared_cursor
                    .ready()
                    .unwrap()
                    .0
                    .to_owned(),
                text: "Report that problem.".into(),
            });
            assert_eq!(report.result, "committed_local");
            assert!(report.record_id.is_none() && report.sync_status.is_none());
            assert_eq!(
                integration.request(Action::Status).result,
                "committed_local"
            );
            let list = frontend.request(Action::List { cursor: None });
            assert_eq!(list.items.len(), 3);
        }
        drop(integration);
        control.get_mut().write_all(b"1").unwrap();
    }
    feedback_handoff(&mut control, false);
    feedback_handoff(&mut control, true);
    assert!(go.wait().unwrap().success());
}

// Send synthetic PCM through the paired runtime and hold its socket over handoff.
fn feedback_handoff(control: &mut BufReader<TcpStream>, drop_receipt: bool) {
    let address = |control: &mut BufReader<TcpStream>| {
        let mut address = String::new();
        control.read_line(&mut address).unwrap();
        let endpoint: std::net::SocketAddr = address.trim().parse().unwrap();
        assert!(endpoint.ip().is_loopback());
        endpoint.to_string()
    };
    let target = address(control);
    let mut encoded = String::new();
    control.read_line(&mut encoded).unwrap();
    let pin: [u8; 32] = STANDARD.decode(encoded.trim()).unwrap().try_into().unwrap();
    let inbox = VoiceInbox::default();
    let paired = inbox.clone();
    use crate::{
        desktop_rio_profile::CredentialSubmission,
        integration_protected_rio::IntegrationRioTls,
        protected_rio::{reconnect_integration, InstallationPairing},
    };
    use kiki_runtime::protected_rio_transport::{ProtectedRioConnectError, ProtectedRioConnector};
    let endpoint = target.parse().unwrap();
    let connect: ProtectedRioConnector = Arc::new(move |admission| {
        let inbox = paired.clone();
        Box::pin(async move {
            let authenticated = tokio::task::spawn_blocking(move || {
                CredentialSubmission::fixture(&admission, |submission| {
                    reconnect_integration(
                        endpoint,
                        &InstallationPairing {
                            pin,
                            installation: [1; 16],
                            credential: [2; 32],
                            address: endpoint.to_string(),
                        },
                        || Ok([53; 16]),
                        submission,
                    )
                })
            })
            .await
            .unwrap()
            .map_err(crate::integration_protected_rio::connect_error)?;
            IntegrationRioTls::paired(authenticated, Some(inbox))
                .map_err(ProtectedRioConnectError::Transport)
        })
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let samples: Vec<i16> = (0..17).map(|i| i * 41 + 17).collect();
    let (direct, receipt) = runtime.block_on(async {
        tokio::time::timeout(
            Duration::from_secs(30),
            kiki_runtime::ptt::event_loop::protected_feedback_fixture(
                connect,
                &samples,
                drop_receipt,
            ),
        )
        .await
        .unwrap()
        .unwrap()
    });
    if drop_receipt {
        assert!(receipt.is_null());
    } else {
        assert_eq!(receipt["event"]["speaker"], "rio");
        assert_eq!(receipt["event"]["text"], "Saved locally in Primary.");
    }
    let mut observer = Peer::connect_pinned(&target, true, None, pin);
    observer.worker.feedback.inbox = inbox;
    let mut frontend = Peer::connect(&target, false, None);
    while frontend.worker.voice_state.is_none() {
        frontend.read();
    }
    let revision = frontend.worker.voice_state.unwrap().revision;
    let old = frontend.worker.shared_cursor.ready().unwrap().0.to_owned();
    let request = frontend
        .worker
        .issue(
            voice_handoff::SELECT,
            json!({"conversation_id":old,"voice_revision":revision.to_string()}),
            None,
        )
        .unwrap();
    frontend.worker.voice_selection = Some((request, old.clone(), revision));
    frontend.flush();
    while frontend.worker.voice_selection.is_some() {
        frontend.read();
    }
    assert_eq!(frontend.worker.voice_state.unwrap().role, VoiceRole::Owner);
    assert!(frontend.request(Action::Inspect).voice.is_none());
    let (tx, mut rx) = oneshot::channel();
    frontend.worker.restart_conversation(
        frontend.worker.snapshot.attachment_epoch(),
        old.clone(),
        tx,
    );
    frontend.flush();
    loop {
        match rx.try_recv() {
            Ok(result) => {
                result.unwrap();
                break;
            }
            Err(oneshot::error::TryRecvError::Empty) => frontend.read(),
            Err(e) => panic!("{e}"),
        }
    }
    assert_ne!(frontend.worker.shared_cursor.ready().unwrap().0, old);
    let view = observer.request(Action::Inspect);
    assert!(view.voice_check);
    assert!(view.voice_record.is_none());
    drop(direct);
    drop(frontend);
    drop(observer.socket);
    control.get_mut().write_all(b"1").unwrap();
    let target = address(control);
    let mut observer = Peer::connect_pinned(
        &target,
        true,
        Some((observer.worker, observer._selected)),
        pin,
    );
    let status = observer.request(Action::VoiceStatus);
    assert_eq!(status.result, "unknown");
    assert!(status.record_id.is_none());
    assert_eq!(
        observer.request(Action::List { cursor: None }).items.len(),
        3
    );
    control.get_mut().write_all(b"1").unwrap();
}
