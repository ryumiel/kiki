use super::*;
use kiki_desktop_contracts::rio_voice_pcm::{Frame, Kind};
use std::net::{TcpListener, TcpStream};

const OP: &str = "0123456789abcdef0123456789abcdef";
const WAIT: Duration = Duration::from_secs(8);

fn worker(endpoint: Endpoint) -> Worker {
    let mut snapshot = crate::client::ClientState::transport_fixture(endpoint.label()).snapshot();
    snapshot.selected_input = Some("fixture mic".into());
    snapshot.selected_output = Some("fixture speaker".into());
    Worker::new(
        endpoint,
        Arc::new(SnapshotSource::new(snapshot)),
        mpsc::sync_channel(1).1,
        mpsc::sync_channel(1).1,
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    )
}

fn drive(w: &mut Worker, until: impl Fn(&Worker) -> bool) {
    let deadline = Instant::now() + WAIT;
    while !until(w) {
        assert!(
            Instant::now() < deadline && w.socket.is_some(),
            "{}",
            w.snapshot.lock().recovery
        );
        w.pump_upload();
        w.write();
        w.read();
        thread::yield_now();
    }
}

fn read<S: Read + Write>(ws: &mut WebSocket<S>) -> Value {
    let Message::Text(text) = ws.read().unwrap() else {
        panic!("expected control")
    };
    assert!(!text.ends_with('\n'));
    serde_json::from_str(&text).unwrap()
}

fn send<S: Read + Write>(ws: &mut WebSocket<S>, value: Value) {
    ws.send(Message::Text(value.to_string())).unwrap();
}

fn admit<S: Read + Write>(stream: S, shared: bool, next: i32) -> WebSocket<S> {
    #[expect(
        clippy::result_large_err,
        reason = "tungstenite fixes the callback error to an HTTP response"
    )]
    let mut ws = tungstenite::accept_hdr(
        stream,
        |request: &tungstenite::handshake::server::Request, response| {
            assert_eq!(request.uri().to_string(), "/voice");
            assert!(!request.headers().contains_key("origin"));
            assert!(!request.headers().contains_key("sec-websocket-protocol"));
            Ok(response)
        },
    )
    .unwrap();
    let hello = read(&mut ws);
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["version"], 4);
    assert_eq!(hello["optional_features"].is_array(), shared);
    let mut reply = json!({"type":"hello_reply","request_id":hello["request_id"],
        "version":4,"result":"ok","mode":"general","reason":"version_accepted"});
    if shared {
        assert!(hello["optional_features"]
            .as_array()
            .unwrap()
            .contains(&json!(character::FEATURE)));
        reply["optional_features"] = json!([
            character::FEATURE,
            voice_handoff::FEATURE,
            client_base_definition::FEATURE,
            client_base_definition::GENERAL_FEATURE
        ]);
    }
    send(&mut ws, reply);
    send(
        &mut ws,
        json!({"type":"status","mode":"general","operation_id":OP,
        "provider":"ready","core":"not_applicable","next_utterance_id":next,
        "input_active":false,"output_active":false,"reason":"connected"}),
    );
    if shared {
        send(
            &mut ws,
            json!({"type":"conversation_snapshot","conversation_id":OP,"seq":"0",
            "state":{"operation_id":OP,"activity":null},"history_truncated":false}),
        );
        send(
            &mut ws,
            json!({"type":"conversation_ready","conversation_id":OP,"seq":"0"}),
        );
    }
    ws
}

fn ready<S: Read + Write>(ws: &mut WebSocket<S>) {
    let media = read(ws);
    assert_eq!(media["type"], "media_ready");
    assert_eq!(media["ready"], true);
    send(
        ws,
        json!({"type":"reply","request_id":media["request_id"],"result":"ok","operation_id":OP,"reason":"media_updated"}),
    );
}

use tungstenite::protocol::Role;

struct Blocked {
    input: io::Cursor<Vec<u8>>,
    output: Vec<u8>,
    blocked: bool,
}
impl Read for Blocked {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.input.read(buf)
    }
}
impl Write for Blocked {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.blocked {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.output.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn local_close_retries_only_queued_bytes_until_deadline() {
    for code in [CloseCode::Protocol, CloseCode::Invalid, CloseCode::Size] {
        for expires in [false, true] {
            let stream = Blocked {
                input: io::Cursor::default(),
                output: Vec::new(),
                blocked: true,
            };
            let mut voice = Voice {
                socket: WebSocket::from_raw_socket(
                    stream,
                    Role::Client,
                    Some(WebSocketConfig {
                        write_buffer_size: 0,
                        ..Default::default()
                    }),
                ),
                flushing: false,
                closing: None,
            };
            assert_eq!(
                voice.reject(code).kind(),
                io::ErrorKind::WouldBlock,
                "{code:?}"
            );
            assert_eq!(voice.finish_close().kind(), io::ErrorKind::WouldBlock);
            if expires {
                voice.closing.as_mut().unwrap().deadline = Instant::now();
                assert_eq!(voice.finish_close().kind(), io::ErrorKind::TimedOut);
                assert!(voice.socket.get_ref().output.is_empty());
            } else {
                voice.socket.get_mut().blocked = false;
                assert_eq!(voice.finish_close().kind(), io::ErrorKind::InvalidData);
                let output = std::mem::take(&mut voice.socket.get_mut().output);
                assert_eq!(output.len(), 8);
                let mut peer =
                    WebSocket::from_raw_socket(io::Cursor::new(output), Role::Server, None);
                assert!(
                    matches!(peer.read(), Ok(Message::Close(Some(reply))) if reply.code == code)
                );
            }
        }
    }
}

#[test]
fn peer_close_retries_only_the_queued_echo_until_deadline() {
    for expires in [false, true] {
        let stream = Blocked {
            input: io::Cursor::new(vec![0x88, 0x02, 0x03, 0xe8]),
            output: Vec::new(),
            blocked: true,
        };
        let mut ws = WebSocket::from_raw_socket(stream, Role::Client, None);
        let close = ws.read().unwrap();
        assert!(matches!(close, Message::Close(Some(_))));
        let mut voice = Voice {
            socket: ws,
            flushing: false,
            closing: Some(Closing::new(None)),
        };
        for _ in 0..2 {
            assert_eq!(voice.finish_close().kind(), io::ErrorKind::WouldBlock);
        }
        voice.socket.get_mut().blocked = false;
        if expires {
            voice.closing.as_mut().unwrap().deadline = Instant::now();
            assert_eq!(voice.finish_close().kind(), io::ErrorKind::TimedOut);
            assert!(voice.socket.get_ref().output.is_empty());
        } else {
            assert_eq!(voice.finish_close().kind(), io::ErrorKind::UnexpectedEof);
            let output = std::mem::take(&mut voice.socket.get_mut().output);
            assert_eq!(output.len(), 8); // one masked two-byte Close
            let mut peer = WebSocket::from_raw_socket(io::Cursor::new(output), Role::Server, None);
            assert_eq!(peer.read().unwrap(), close);
        }
    }
}

#[test]
fn peer_close_is_acknowledged_once_before_disconnect() {
    for frame in [
        None,
        Some(CloseFrame {
            code: CloseCode::Away,
            reason: "offline".into(),
        }),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut w = worker(Endpoint::TcpV3(listener.local_addr().unwrap()));
        w.prepare_media_on_attach = false;
        let stream = w.connect_socket().unwrap();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            let mut ws = admit(socket, false, 5);
            ws.close(frame.clone()).unwrap();
            assert_eq!(
                ws.read().expect("peer Close acknowledgement"),
                Message::Close(frame)
            );
            assert_eq!(ws.get_mut().read(&mut [0; 1]).unwrap(), 0);
        });
        w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
        drive(&mut w, |w| w.socket.is_none());
        assert!(!w.hello && w.media.is_none());
        server.join().unwrap();
    }
}

#[test]
fn protected_tls_reconnect_observes_until_explicit_activation() {
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    for shared in [false, true] {
        let (done, wait) = mpsc::channel();
        let (addr, stream, server) =
            crate::protected_rio::tests::voice_v4_pair(shared, move |tls| {
                let mut ws = admit(tls, shared, 5);
                if !shared {
                    ready(&mut ws);
                }
                wait.recv_timeout(WAIT).unwrap();
            });
        let mut w = worker(Endpoint::ProtectedV3(addr, Default::default()));
        // Exercise the iOS observer branch with the synthetic desktop device.
        w.prepare_media_on_attach = false;
        w.attach_voice_v4(
            ClientStream::Protected(Box::new(stream)),
            Instant::now() + WAIT,
        )
        .unwrap();
        drive(&mut w, |w| {
            w.v3.status_seen && (!shared || w.shared_cursor.ready().is_some())
        });
        assert_eq!(w.character.enabled, shared);
        assert!(w.media.is_none() && !w.ready_sent && w.readiness_request.is_none());
        if !shared {
            w.prepare_media();
            drive(&mut w, |w| w.ready_sent);
            assert!(w.media.is_some());
        }
        done.send(()).unwrap();
        server.join().unwrap();
    }
}

#[test]
fn shared_frontend_rejects_manual_core_challenge_with_protocol_close() {
    let (addr, stream, server) = crate::protected_rio::tests::voice_v4_pair(true, |tls| {
        let mut ws = admit(tls, true, 1);
        send(
            &mut ws,
            json!({"type":"manual_core_auth_challenge","request_id":1,"nonce":"01".repeat(32)}),
        );
        assert!(
            matches!(ws.read(), Ok(Message::Close(Some(frame))) if frame.code == CloseCode::Protocol)
        );
    });
    let mut w = worker(Endpoint::ProtectedV3(addr, Default::default()));
    w.prepare_media_on_attach = false;
    w.attach_voice_v4(
        ClientStream::Protected(Box::new(stream)),
        Instant::now() + WAIT,
    )
    .unwrap();
    let Some(ClientStream::Voice(ws)) = w.socket.as_mut() else {
        panic!("expected upgraded socket")
    };
    for request in [
        json!({"type":"manual_core_auth_begin","request_id":1}),
        json!({"type":"manual_core_auth_prove","request_id":2,"proof":"01".repeat(32)}),
    ] {
        assert_eq!(
            ws.write_entry(&serde_json::to_vec(&request).unwrap())
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
    drive(&mut w, |w| w.socket.is_none());
    assert!(w.media.is_none());
    server.join().unwrap();
}

#[test]
fn plain_transport_preserves_manual_core_exchange_for_eligible_attachments() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut w = worker(Endpoint::TcpV3(listener.local_addr().unwrap()));
    w.prepare_media_on_attach = false;
    let stream = w.connect_socket().unwrap();
    let server = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut ws = tungstenite::accept(socket).unwrap();
        let hello = read(&mut ws);
        send(
            &mut ws,
            json!({"type":"hello_reply","version":4,"mode":"dcs","request_id":hello["request_id"],"result":"ok","reason":"version_accepted"}),
        );
        send(
            &mut ws,
            json!({"type":"status","mode":"dcs","operation_id":null,"core":"ready",
            "provider":"unavailable","input_active":false,"output_active":false,"reason":"connected"}),
        );
        assert_eq!(read(&mut ws)["type"], "manual_core_auth_begin");
        send(
            &mut ws,
            json!({"type":"manual_core_auth_challenge","request_id":2,"nonce":"01".repeat(32)}),
        );
        assert_eq!(read(&mut ws)["type"], "manual_core_auth_prove");
    });
    w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
    drive(&mut w, |w| w.v3.status_seen);
    let Some(ClientStream::Voice(ws)) = w.socket.as_mut() else {
        panic!("expected upgraded socket")
    };
    let decoder = w.decoder.as_ref().unwrap();
    ws.write_entry(br#"{"type":"manual_core_auth_begin","request_id":2}"#)
        .unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        assert!(Instant::now() < deadline);
        match ws.read_entry(decoder) {
            Ok(Some(value)) => {
                assert_eq!(value["type"], "manual_core_auth_challenge");
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::yield_now(),
            other => panic!("expected challenge: {other:?}"),
        }
    }
    ws.write_entry(
        &serde_json::to_vec(
            &json!({"type":"manual_core_auth_prove","request_id":3,"proof":"01".repeat(32)}),
        )
        .unwrap(),
    )
    .unwrap();
    server.join().unwrap();
}

#[test]
fn managed_pending_reconnect_uses_new_cursor_and_bounds_upload() {
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut w = worker(Endpoint::Managed(Default::default()));
    for next in [2, 17, 18] {
        let stream = w
            .pin_managed_socket(TcpStream::connect(address).unwrap(), "same".into())
            .unwrap();
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let server = thread::spawn(move || {
            let mut ws = admit(socket, false, next);
            ready(&mut ws);
            let start = read(&mut ws);
            assert_eq!(start["type"], "utterance_start");
            assert_eq!(start["utterance_id"], next);
            if next == 2 {
                return;
            }
            send(
                &mut ws,
                json!({"type":"reply","request_id":start["request_id"],"result":"ok",
                "operation_id":OP,"reason":"input_admitted"}),
            );
            if next == 17 {
                for index in 0..1000 {
                    let Message::Binary(bytes) = ws.read().unwrap() else {
                        panic!("expected input")
                    };
                    let frame = Frame::decode(&bytes).unwrap();
                    assert_eq!(
                        (frame.kind, frame.stream_id, frame.start_sample),
                        (Kind::Input, 17, index * 480)
                    );
                    assert_eq!(frame.samples, vec![if index == 0 { 2 } else { 3 }; 480]);
                }
            }
            let terminal = read(&mut ws);
            assert_eq!(
                terminal["type"],
                if next == 17 {
                    "utterance_end"
                } else {
                    "input_abort"
                }
            );
            assert_eq!(terminal["utterance_id"], next);
            if next == 17 {
                assert_eq!(terminal["final_samples"], 480_000);
            }
        });
        w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
        drive(&mut w, |w| w.ready_sent && w.v3.status_seen);
        w.press_v3().unwrap();
        assert!(w.buffer_v3_input(vec![vec![2; 480]]));
        assert!(w.release_v3());
        w.press_v3().unwrap();
        assert!(w.buffer_v3_input(vec![vec![3; 480]; 999]));
        if next == 18 {
            assert!(!w.buffer_v3_input(vec![vec![1]]));
        } else {
            assert!(w.release_v3());
        }
        w.pump_upload();
        assert_eq!(w.media_bytes, 0);
        drive(&mut w, |w| {
            assert!(w.media_bytes <= MEDIA_LIMIT && w.media_bytes + w.control_bytes <= TOTAL_LIMIT);
            w.socket.is_none()
        });
        server.join().unwrap();
    }
}

#[test]
fn output_done_does_not_earn_completion_and_press_retires_late_audio() {
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut w = worker(Endpoint::TcpV3(listener.local_addr().unwrap()));
    let stream = w.connect_socket().unwrap();
    let (done, wait) = mpsc::channel();
    let server = thread::spawn(move || {
        let socket = listener.accept().unwrap().0;
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut ws = admit(socket, false, 3);
        ready(&mut ws);
        let audio = Message::Binary(
            Frame {
                kind: Kind::Output,
                operation_id: OP.into(),
                stream_id: 1,
                start_sample: 0,
                samples: vec![5; 480],
            }
            .encode()
            .unwrap(),
        );
        ws.send(audio.clone()).unwrap();
        send(
            &mut ws,
            json!({"type":"output_done","operation_id":OP,"output_id":1,"final_samples":480}),
        );
        let start = read(&mut ws);
        assert_eq!(start["type"], "utterance_start");
        assert_eq!(start["interruption"]["output_id"], 1);
        assert!(matches!(
            start["interruption"]["kind"].as_str(),
            Some("position_estimated" | "position_unavailable")
        ));
        ws.send(audio).unwrap();
        send(
            &mut ws,
            json!({"type":"reply","request_id":start["request_id"],"operation_id":OP,
            "result":"ok","reason":"input_admitted"}),
        );
        wait.recv_timeout(WAIT).unwrap();
    });
    w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
    drive(&mut w, |w| w.playback.active().is_some_and(|o| o.done));
    assert!(w.writer.is_empty());
    w.press_v3().unwrap();
    assert!(w.playback.is_retired(1));
    drive(&mut w, |w| w.input.pending().is_none());
    assert!(w.playback.active().is_none());
    done.send(()).unwrap();
    server.join().unwrap();
}

#[test]
fn supervised_socket_keeps_launch_fence_after_upgrade() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    stream.set_nonblocking(true).unwrap();
    let (done, wait) = mpsc::channel();
    let server = thread::spawn(move || {
        let _ws = admit(listener.accept().unwrap().0, true, 8);
        wait.recv_timeout(WAIT).unwrap();
    });
    let (launch, retire) =
        kiki_runtime::supervisor::process::RioLaunchRetirement::voice_socket_fixture();
    let mut w = worker(Endpoint::OwnedGeneral);
    w.prepare_media_on_attach = false;
    w.initial_general = Some(ClientStream::OwnedGeneral(stream, launch));
    let stream = w.connect_socket().unwrap();
    w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
    drive(&mut w, |w| w.shared_cursor.ready().is_some());
    assert!(w.character.enabled && !w.owned_general_retired());
    retire();
    assert!(w.owned_general_retired());
    w.read();
    assert!(w.socket.is_none());
    done.send(()).unwrap();
    server.join().unwrap();
}

#[test]
fn binary_pcm_size_boundary_preserves_protocol_errors() {
    for (length, expected) in [
        (984, CloseCode::Protocol),
        (986, CloseCode::Size),
        (987, CloseCode::Size),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut w = worker(Endpoint::TcpV3(listener.local_addr().unwrap()));
        w.prepare_media_on_attach = false;
        let stream = w.connect_socket().unwrap();
        let (start, wait) = mpsc::channel();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(WAIT)).unwrap();
            let mut ws = admit(socket, false, 1);
            wait.recv_timeout(WAIT).unwrap();
            let heartbeat = r#"{"type":"heartbeat"}"#;
            ws.send(Message::Text(
                heartbeat.to_owned() + &" ".repeat(65_536 - heartbeat.len()),
            ))
            .unwrap();
            let mut bytes = Frame {
                kind: Kind::Output,
                operation_id: OP.into(),
                stream_id: 9,
                start_sample: 0,
                samples: vec![1; 480],
            }
            .encode()
            .unwrap();
            assert_eq!(bytes.len(), 985);
            ws.send(Message::Binary(bytes.clone())).unwrap();
            bytes.resize(length, 0);
            ws.send(Message::Binary(bytes)).unwrap();
            let close = ws.read().unwrap();
            assert!(
                matches!(&close, Message::Close(Some(frame)) if frame.code == expected),
                "{length}: {close:?}"
            );
        });
        w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
        drive(&mut w, |w| w.v3.status_seen);
        start.send(()).unwrap();
        let Some(ClientStream::Voice(ws)) = w.socket.as_mut() else {
            panic!("expected upgraded socket")
        };
        let deadline = Instant::now() + WAIT;
        let mut heartbeat_seen = false;
        loop {
            assert!(Instant::now() < deadline);
            match ws.read_entry(w.decoder.as_ref().unwrap()) {
                Ok(Some(message)) if message["type"] == "heartbeat" => heartbeat_seen = true,
                Ok(Some(output)) => {
                    assert!(heartbeat_seen);
                    assert_eq!(output["type"], "output_audio");
                    assert_eq!(
                        STANDARD
                            .decode(output["pcm_base64"].as_str().unwrap())
                            .unwrap(),
                        [1, 0].repeat(480)
                    );
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::yield_now(),
                other => panic!("expected maximum PCM message: {other:?}"),
            }
        }
        drive(&mut w, |w| w.socket.is_none());
        server.join().unwrap();
    }
}

#[test]
fn explicit_loopback_rejects_invalid_hello_without_opening_audio() {
    for expected in [CloseCode::Protocol, CloseCode::Invalid, CloseCode::Size] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut w = worker(Endpoint::TcpV3(listener.local_addr().unwrap()));
        let stream = w.connect_socket().unwrap();
        let server = thread::spawn(move || {
            let mut ws = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            let hello = read(&mut ws);
            assert_eq!(hello["version"], 4);
            if expected == CloseCode::Invalid {
                ws.get_mut().write_all(&[0x81, 1, 0xff]).unwrap();
            } else if expected == CloseCode::Size {
                ws.send(Message::Text(" ".repeat(wire::LIMIT + 1))).unwrap();
            } else {
                send(
                    &mut ws,
                    json!({"type":"hello_reply","request_id":hello["request_id"],
            "version":3,"result":"ok","mode":"general","reason":"version_accepted"}),
                );
            }
            let close = ws.read();
            assert!(
                matches!(&close, Ok(Message::Close(Some(frame))) if frame.code == expected),
                "expected {expected:?}, received {close:?}"
            );
        });
        w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
        drive(&mut w, |w| w.socket.is_none());
        assert!(w.media.is_none() && !w.hello);
        server.join().unwrap();
    }
}

#[test]
fn excessive_header_closes_before_delayed_payload_and_never_dispatches_it() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut w = worker(Endpoint::TcpV3(listener.local_addr().unwrap()));
    let stream = w.connect_socket().unwrap();
    let (resume, delayed) = mpsc::channel();
    let server = thread::spawn(move || {
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut ws = tungstenite::accept(socket).unwrap();
        assert_eq!(read(&mut ws)["version"], 4);
        let mut header = vec![0x81, 127];
        header.extend_from_slice(&(wire::LIMIT as u64 + 1).to_be_bytes());
        ws.get_mut().write_all(&header).unwrap();
        delayed.recv_timeout(WAIT).unwrap();
        ws.get_mut()
            .write_all(&vec![b' '; wire::LIMIT + 1])
            .unwrap();
        assert!(
            matches!(ws.read(), Ok(Message::Close(Some(frame))) if frame.code == CloseCode::Size)
        );
    });
    w.attach_voice_v4(stream, Instant::now() + WAIT).unwrap();
    drive(
        &mut w,
        |w| matches!(&w.socket, Some(ClientStream::Voice(ws)) if ws.closing.is_some()),
    );
    resume.send(()).unwrap();
    drive(&mut w, |w| w.socket.is_none());
    assert!(w.media.is_none() && !w.hello);
    server.join().unwrap();
}
