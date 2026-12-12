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

// The Go fixture supplies enrollment and a TCP endpoint. No client sees its store.
struct Peer {
    worker: Worker,
    _selected: Observation,
    socket: BufReader<TcpStream>,
    decoder: Decoder,
}
impl Peer {
    fn connect(address: &str, observer: bool, previous: Option<(Worker, Observation)>) -> Self {
        let (mut worker, selected) = previous.unwrap_or_else(|| client(observer));
        worker.disconnect("test reconnect");
        worker.feedback.attach(Some([1; 32]));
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
            .push(&bytes, &mut |frame| self.worker.receive(frame))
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
                text: "Report the problem.".into(),
            });
            assert_eq!(text.reason.as_deref(), Some("unavailable"));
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
                text: "Panel froze.".into(),
            });
            assert_eq!(observation.result, "ignored");
            let report = integration.request(Action::Text {
                text: "Report that problem.".into(),
            });
            assert_eq!(report.result, "saved");
            let list = frontend.request(Action::List { cursor: None });
            assert_eq!(list.items.len(), 4);
            assert_eq!(Some(&list.items[0].record_id), report.record_id.as_ref());
        }
        drop(integration);
        control.get_mut().write_all(b"1").unwrap();
    }
    assert!(go.wait().unwrap().success());
}
