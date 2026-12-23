use super::*;
use crate::protected_rio_transport::verified_core_relay as relay;
use crate::runtime::{
    rio_v3_attachment::{output_tests::Sink, Press},
    AudioAbortReason, AudioTerminal, AudioTerminalSnapshot,
};
use futures_util::{SinkExt, StreamExt};
use kiki_desktop_contracts::rio_voice_pcm::{Frame, Kind};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_tungstenite::{accept_async, WebSocketStream};

const OP: &str = "0123456789abcdef0123456789abcdef";

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires idle management and KIKI_TEST_MANAGED_RIO_EXE"]
async fn managed_integration_interrupt_and_recover() {
    use super::super::super::{DialTarget, HandshakeStage, Peer};
    use crate::application::integration::voice_lifecycle_tests::managed_voice_acceptance::ManagedFixture;
    let mut rio = ManagedFixture::start(
        std::env::var_os("KIKI_TEST_MANAGED_RIO_EXE")
            .unwrap()
            .into(),
    )
    .await;
    let mut operation = None;
    for (recovering, turns) in [(false, 1..=2), (true, 2..=2)] {
        let sink = Arc::new(Sink::default());
        let mut peer = Peer::open(
            DialTarget::Managed(rio.connector()),
            sink.clone(),
            1,
            &mut HandshakeStage::TcpConnect,
        )
        .await
        .unwrap();
        let admission = Arc::new(DesktopAdmission::default());
        let a = &mut peer.attachment;
        if operation.is_none() {
            a.start();
            peer.socket
                .send_handshake(&a.pop_outgoing().unwrap(), Some(&admission))
                .await
                .unwrap();
            while a.operation().is_none() {
                let frame = peer.socket.read().await.unwrap();
                a.receive(&*sink, 1, &frame).unwrap();
            }
            operation = a.operation().map(str::to_owned);
        }
        assert_eq!(a.operation(), operation.as_deref());
        for turn in turns {
            let interrupt = !recovering && turn == 2;
            let mut p = press();
            p.operation = operation.clone().unwrap();
            p.edge = turn;
            assert!(a.press(p.clone()));
            if interrupt {
                a.interrupt_output(&*sink);
                *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
                    outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
                    checkpoint: Some(1),
                });
                a.settle_retiring_output(&*sink);
                *sink.terminal.lock().unwrap() = None;
            }
            if interrupt {
                a.capture(&p, &[99; 32]);
            } else {
                a.capture(&p, &[7; 480]);
                a.capture(&p, &[-3]);
            }
            a.release(&p);
            let mut offsets = Vec::new();
            let mut terminals = 0;
            loop {
                while let Some(frame) = a.pop_outgoing() {
                    assert_eq!(frame["utterance_id"], turn);
                    match frame["type"].as_str().unwrap() {
                        "utterance_start" if interrupt => {
                            assert_eq!(frame["interruption"]["played_samples"], 1)
                        }
                        "input_audio" => {
                            assert_eq!(
                                frame["samples"],
                                if offsets.is_empty() {
                                    json!(vec![7; 480])
                                } else {
                                    json!([-3])
                                }
                            );
                            offsets.push(frame["start_sample"].as_u64().unwrap());
                        }
                        "utterance_end" => {
                            terminals += 1;
                            assert_eq!(frame["final_samples"], 481);
                        }
                        _ => {}
                    }
                    peer.socket
                        .send_handshake(&frame, Some(&admission))
                        .await
                        .unwrap();
                }
                let frame = peer.socket.read().await.unwrap();
                a.receive(&*sink, 1, &frame).unwrap();
                if interrupt && frame["type"] == "reply" {
                    assert_eq!(frame["result"], "busy");
                    assert_eq!(frame["reason"], "media_active");
                    assert!(offsets.is_empty() && terminals == 0 && a.pop_outgoing().is_none());
                    break;
                }
                if frame["type"] == "output_done" {
                    assert_eq!(frame["final_samples"], 481);
                    break;
                }
            }
            if interrupt {
                continue;
            }
            assert_eq!(offsets, [0, 480]);
            assert_eq!(terminals, 1);
            let expected = [[0x34, 0x12].repeat(480), vec![0xfe, 0xff]].concat();
            assert_eq!(std::mem::take(&mut *sink.bytes.lock().unwrap()), expected);
            let (ticket, _) = a.drain_ticket().unwrap();
            if turn != 1 {
                assert!(!a.complete_drain(&*sink, &ticket, 480));
                assert!(a.complete_drain(&*sink, &ticket, 481));
                let report = a.pop_outgoing().unwrap();
                assert_eq!(report["played_samples"], 481);
                peer.socket
                    .send_handshake(&report, Some(&admission))
                    .await
                    .unwrap();
            }
        }
        peer.close();
        rio.wait_for_clients(0).await;
    }
}
type Mock = WebSocketStream<TcpStream>;

async fn read(ws: &mut Mock) -> Value {
    let Message::Text(text) = ws.next().await.unwrap().unwrap() else {
        panic!("expected control")
    };
    assert!(!text.ends_with('\n'));
    serde_json::from_str(&text).unwrap()
}

async fn send(ws: &mut Mock, value: Value) {
    ws.send(Message::Text(value.to_string())).await.unwrap();
}

async fn admit(listener: TcpListener, next: u32, shared: bool) -> Mock {
    admit_with_relay(listener, next, shared, false).await
}

async fn admit_with_relay(
    listener: TcpListener,
    next: u32,
    shared: bool,
    supervised: bool,
) -> Mock {
    let mut ws = accept_async(listener.accept().await.unwrap().0)
        .await
        .unwrap();
    let hello = read(&mut ws).await;
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["version"], 4);
    assert_eq!(hello["optional_features"].is_array(), shared);
    let mut reply = json!({"type":"hello_reply","version":4,"request_id":hello["request_id"],
        "mode":"general","result":"ok","reason":"version_accepted"});
    if supervised {
        let required = [
            relay::FEATURE,
            kiki_desktop_contracts::activity::MODULE_FEATURE,
            relay::ACTIVITY_FEATURE,
            relay::NOTICE_FEATURE,
            relay::RECORDS_FEATURE,
            relay::WORLD_FEATURE,
            relay::TIMER_FEATURE,
        ];
        let offered = hello["optional_features"].as_array().unwrap();
        assert!(required.iter().all(|name| offered.contains(&json!(name))));
        assert!(!offered.contains(&json!(voice_handoff::FEATURE)));
        reply["optional_features"] = json!(required);
    }
    send(&mut ws, reply).await;
    let status = json!({"type":"status","mode":"general","operation_id":OP,"next_utterance_id":next,
        "provider":"ready","core":"not_applicable","input_active":false,"output_active":false,"reason":"connected"});
    send(&mut ws, status.clone()).await;
    if shared {
        send(
            &mut ws,
            json!({"type":"conversation_snapshot","conversation_id":OP,"seq":"0",
            "state":{"operation_id":OP,"activity":null},"history_truncated":false}),
        )
        .await;
        send(
            &mut ws,
            json!({"type":"conversation_ready","conversation_id":OP,"seq":"0"}),
        )
        .await;
    }
    let ready = read(&mut ws).await;
    assert_eq!(ready["type"], "media_ready");
    send(&mut ws, json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":OP,"reason":"media_updated"})).await;
    if shared {
        send(&mut ws, status).await;
    }
    ws
}

fn press() -> Press {
    Press {
        control: "one".into(),
        edge: 1,
        generation: 1,
        operation: OP.into(),
        context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,
            "recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
    }
}

async fn shared_route(addr: SocketAddr) -> Route {
    // Stand in for the already authenticated TLS plaintext boundary.
    Route::Protected(
        addr,
        Box::new(SupervisedSharedStream {
            socket: Some(TcpStream::connect(addr).await.unwrap()),
            launch: RioLaunchRetirement::attachment_fixture(),
            submitted: 0,
            pending: Vec::new(),
            contract: supervised_shared_contract().unwrap(),
        }),
    )
}

#[tokio::test]
async fn loopback_stalled_upgrade_expires_at_one_second() {
    use tokio::io::AsyncReadExt;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let route = Route::Loopback(listener.local_addr().unwrap());
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let dial = route.attach(
        Arc::new(DesktopAdmission::default()),
        Arc::new(Sink::default()),
        1,
        None,
    );
    tokio::pin!(dial);
    let stall = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 19];
        socket.read_exact(&mut request).await.unwrap();
        assert_eq!(&request, b"GET /voice HTTP/1.1");
        socket
    };
    // Keep a ready task while waiting on real I/O so the paused clock
    // cannot auto-advance to the timeout before the GET reaches the mock.
    tokio::pin!(stall);
    let wall_clock = std::time::Instant::now();
    let _socket = loop {
        assert!(wall_clock.elapsed() < Duration::from_secs(5));
        tokio::select! {
            _ = &mut dial => panic!("admitted without an upgrade"),
            socket = &mut stall => break socket,
            _ = tokio::task::yield_now() => {}
        }
    };
    tokio::time::advance(Duration::from_millis(999)).await;
    assert!(futures_util::poll!(&mut dial).is_pending());
    let result = dial.await;
    // Tokio rounds a deadline up to the next millisecond timer tick.
    assert!((Duration::from_secs(1)..=Duration::from_millis(1001)).contains(&started.elapsed()));
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::TimedOut);
}

#[tokio::test]
async fn peer_observes_protocol_utf8_and_size_close_codes_before_admission() {
    use tokio_tungstenite::tungstenite::protocol::frame::{
        coding::{Data, OpCode},
        Frame as WsFrame,
    };
    let missing_mode = json!({"type":"hello_reply","request_id":1,"version":4,
        "result":"ok","reason":"version_accepted"});
    for (message, expected) in [
        (Message::Text(missing_mode.to_string()), CloseCode::Protocol),
        (
            Message::Text(r#"{"type":"heartbeat","type":"heartbeat"}"#.into()),
            CloseCode::Protocol,
        ),
        (
            Message::Frame(WsFrame::message(vec![0xff], OpCode::Data(Data::Text), true)),
            CloseCode::Invalid,
        ),
        (Message::Text(" ".repeat(wire::LIMIT + 1)), CloseCode::Size),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = Route::Loopback(listener.local_addr().unwrap());
        let dial = route.attach(
            Arc::new(DesktopAdmission::default()),
            Arc::new(Sink::default()),
            1,
            None,
        );
        let server = async {
            let mut ws = accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            assert_eq!(read(&mut ws).await["version"], 4);
            ws.send(message).await.unwrap();
            let close = ws
                .next()
                .await
                .unwrap()
                .unwrap_or_else(|error| panic!("expected {expected:?}: {error}"));
            assert!(
                matches!(&close, Message::Close(Some(frame)) if frame.code == expected),
                "{close:?}"
            );
        };
        let (result, ()) = tokio::join!(dial, server);
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
    }
}

#[tokio::test]
async fn malformed_live_controls_close_both_routes_before_dispatch() {
    for shared in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let route = if shared {
            shared_route(addr).await
        } else {
            Route::Loopback(addr)
        };
        let dial = route.attach(
            Arc::new(DesktopAdmission::default()),
            Arc::new(Sink::default()),
            1,
            None,
        );
        let (result, mut ws) = tokio::join!(dial, admit(listener, 4, shared));
        let mut peer = result.unwrap();
        if shared {
            assert_eq!(peer.socket.read().await.unwrap()["type"], "status");
        }
        send(
            &mut ws,
            json!({"type":"output_done","output_id":1,"operation_id":OP,"final_samples":-1}),
        )
        .await;
        assert_eq!(
            peer.socket.read().await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(
            matches!(ws.next().await, Some(Ok(Message::Close(Some(frame)))) if frame.code == CloseCode::Protocol)
        );
    }
}

#[tokio::test]
async fn shared_success_requires_version_accepted_before_negotiation() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let route = shared_route(listener.local_addr().unwrap()).await;
    let dial = route.attach(
        Arc::new(DesktopAdmission::default()),
        Arc::new(Sink::default()),
        1,
        None,
    );
    let server = async {
        let mut ws = accept_async(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        let hello = read(&mut ws).await;
        send(
            &mut ws,
            json!({"type":"hello_reply","request_id":hello["request_id"],
            "version":4,"mode":"general","result":"ok","reason":"upgrade_required"}),
        )
        .await;
        assert!(
            matches!(ws.next().await, Some(Ok(Message::Close(Some(frame)))) if frame.code == CloseCode::Protocol)
        );
    };
    let (result, ()) = tokio::join!(dial, server);
    assert_eq!(result.err().unwrap().kind(), io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn local_close_retries_only_queued_bytes_until_deadline() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio_tungstenite::tungstenite::{protocol::Role, WebSocket};

    #[derive(Default)]
    struct Wire {
        writable: AtomicBool,
        output: std::sync::Mutex<Vec<u8>>,
    }
    struct Blocked(Arc<Wire>, Vec<u8>);
    impl ProtectedRioIo for Blocked {
        fn alpn(&self) -> ProtectedRioAlpn {
            ProtectedRioAlpn::VoiceV4
        }
        fn validate_shared_server_frame(&self, _: &Value) -> io::Result<()> {
            unreachable!()
        }
        fn poll_read_plain(
            &mut self,
            _: &mut Context<'_>,
            _: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_write_ready(&self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Pending
        }
        fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.1.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn try_flush_tls(&mut self) -> io::Result<()> {
            if !self.0.writable.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.0.output.lock().unwrap().append(&mut self.1);
            Ok(())
        }
        fn abort(&mut self) {}
    }
    tokio::time::pause();
    for code in [CloseCode::Protocol, CloseCode::Invalid, CloseCode::Size] {
        for expires in [false, true] {
            let wire = Arc::new(Wire::default());
            let plain = Plain {
                stream: Box::new(Blocked(wire.clone(), Vec::new())),
                reader: Waker::noop().clone(),
                staged: Vec::new(),
                writing: None,
            };
            let mut voice = Voice {
                ws: WebSocket::from_raw_socket(plain, Role::Client, None),
                server: server_contract(false).unwrap(),
                admission: Arc::default(),
                incoming: io::Cursor::default(),
                user_write: false,
                closing: None,
            };
            let _ = voice.reject(code);
            let mut cx = Context::from_waker(Waker::noop());
            let mut bytes = [0; 1];
            let mut dst = ReadBuf::new(&mut bytes);
            assert!(voice.poll_read_plain(&mut cx, &mut dst).is_pending());
            tokio::time::advance(Duration::from_millis(149)).await;
            assert!(voice.poll_read_plain(&mut cx, &mut dst).is_pending());
            if expires {
                tokio::time::advance(Duration::from_millis(2)).await;
                assert!(
                    matches!(
                        voice.poll_read_plain(&mut cx, &mut dst),
                        Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::TimedOut
                    ),
                    "{code:?} did not expire"
                );
                assert!(wire.output.lock().unwrap().is_empty());
            } else {
                wire.writable.store(true, Ordering::Relaxed);
                assert!(matches!(
                    voice.poll_read_plain(&mut cx, &mut dst),
                    Poll::Ready(Err(error)) if error.kind() == io::ErrorKind::InvalidData
                ));
                let output = std::mem::take(&mut *wire.output.lock().unwrap());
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

#[tokio::test]
async fn peer_close_is_acknowledged_once_before_disconnect() {
    use tokio::io::AsyncReadExt;
    tokio::time::timeout(Duration::from_secs(5), async {
        for (pending, stalled, reject) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, false, true),
            (true, true, true),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let transport = Loopback {
                stream: Some(TcpStream::connect(address).await.unwrap()),
                launch: None,
                pending: Vec::new(),
                submitted: 0,
            };
            let (client, server) = tokio::join!(
                Voice::upgrade(Box::new(transport), address, false, Arc::default()),
                async { accept_async(listener.accept().await.unwrap().0).await }
            );
            let mut voice = client.unwrap();
            let submitted = voice.submitted_bytes();
            let mut ws = server.unwrap();
            if pending {
                voice.try_queue_plain(br#"{"type":"heartbeat"}"#).unwrap();
            }
            let frame = if reject {
                ws.send(Message::Text("{}".into())).await.unwrap();
                Some(CloseFrame {
                    code: CloseCode::Protocol,
                    reason: "".into(),
                })
            } else {
                let frame = Some(CloseFrame {
                    code: CloseCode::Away,
                    reason: "offline".into(),
                });
                ws.send(Message::Close(frame.clone())).await.unwrap();
                frame
            };
            let mut buf = [0; 1];
            let mut dst = ReadBuf::new(&mut buf);
            if pending {
                // Observe either close path while a permitted frame is staged.
                let closing = poll_fn(|cx| {
                    let result = voice.poll_read_plain(cx, &mut dst);
                    if voice.closing.is_none() {
                        Poll::Pending
                    } else {
                        Poll::Ready(result)
                    }
                })
                .await;
                assert!(
                    closing.is_pending(),
                    "disconnect before submitting pending Close: {closing:?}"
                );
                if stalled {
                    // Withhold the application write permit. Closing must not
                    // take ownership of its frame or wait indefinitely for it.
                    let started = tokio::time::Instant::now();
                    let error = poll_fn(|cx| voice.poll_read_plain(cx, &mut dst))
                        .await
                        .unwrap_err();
                    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
                    assert!(started.elapsed() < Duration::from_secs(1));
                    assert_eq!(voice.submitted_bytes(), submitted);
                    continue;
                }
                poll_fn(|cx| loop {
                    match voice.try_flush_tls() {
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            std::task::ready!(voice.poll_write_ready(cx))?
                        }
                        result => return Poll::Ready(result),
                    }
                })
                .await
                .unwrap();
                assert_eq!(read(&mut ws).await["type"], "heartbeat");
            }
            assert!(poll_fn(|cx| voice.poll_read_plain(cx, &mut dst))
                .await
                .is_err());
            drop(voice);
            assert_eq!(
                ws.next()
                    .await
                    .unwrap()
                    .expect("peer Close acknowledgement"),
                Message::Close(frame)
            );
            assert_eq!(ws.get_mut().read(&mut buf).await.unwrap(), 0);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn supervised_shared_relay_recovers_publishes_and_retires_only_its_own_socket() {
    let (other, _other_retire) = RioLaunchRetirement::shared_relay_fixture();
    let source = Arc::new(|| relay::relay_fixture("fixture-core", Arc::default()));
    let mut previous_scope = None;
    for next in [9, 24] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (launch, retire) = RioLaunchRetirement::shared_relay_fixture();
        assert!(launch.uses_shared_relay());
        let route = Route::Supervised(
            TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap(),
            launch,
            "owned-dcs".into(),
        );
        let admission = Arc::new(DesktopAdmission::default());
        let dial = route.attach(
            admission.clone(),
            Arc::new(Sink::default()),
            1,
            Some(source.clone()),
        );
        let (result, mut ws) = tokio::join!(dial, admit_with_relay(listener, next, true, true));
        let mut peer = result.unwrap();
        assert_eq!(peer.instance.as_deref(), Some("owned-dcs"));
        assert_eq!(peer.mode, "dcs");
        let framed = peer.socket.protected().unwrap();
        assert!(framed.shared() && framed.offers_core_relay());
        assert_eq!(framed.shared_cursor(), Some((OP, 0)));
        assert!(peer.attachment.operation().is_none());
        let status = peer.socket.read().await.unwrap();
        peer.receive_message(&crate::ptt::PttHandler::new(), &status)
            .unwrap();
        assert_eq!(peer.attachment.operation(), Some(OP));
        peer.refresh_core_relay(&admission).unwrap();
        peer.flush_parked_control_with_deadline().await.unwrap();
        let publication = read(&mut ws).await;
        assert_eq!(publication["type"], "core_relay_publish_v2");
        assert_eq!(publication["source_instance_id"], "fixture-core");
        let scope = publication["context_scope_id"].as_str().unwrap().to_owned();
        assert_ne!(previous_scope.as_ref(), Some(&scope));
        previous_scope = Some(scope);
        assert!(peer.attachment.press(press()));
        let start = peer.attachment.pop_outgoing().unwrap();
        assert_eq!(start["utterance_id"], next);
        retire();
        assert!(peer.socket.is_retired());
        assert!(peer
            .socket
            .send_handshake(&start, Some(&admission))
            .await
            .is_err());
        peer.close();
        assert!(!matches!(
            ws.next().await,
            Some(Ok(Message::Text(_) | Message::Binary(_)))
        ));
        assert!(other.while_active(|| Ok(())).is_ok());
    }
}

#[tokio::test]
async fn verified_routes_admit_and_retire_without_replaying_pending_capture() {
    for route in 0..4 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let route = match route {
            0 => Route::Managed(Arc::new(move || {
                Box::pin(async move { Ok((TcpStream::connect(addr).await?, "verified".into())) })
            })),
            1 => Route::Supervised(
                TcpStream::connect(addr).await.unwrap(),
                RioLaunchRetirement::attachment_fixture(),
                "owned".into(),
            ),
            2 => shared_route(addr).await,
            _ => Route::Loopback(addr),
        };
        let shared = matches!(route, Route::Protected(..));
        let admission = Arc::new(DesktopAdmission::default());
        let sink = Arc::new(Sink::default());
        let (peer, mut ws) = tokio::join!(
            route.attach(admission.clone(), sink.clone(), 1, None),
            admit(listener, 21, shared)
        );
        let mut peer = peer.unwrap();
        if shared {
            let status = peer.socket.read().await.unwrap();
            peer.attachment.receive(&*sink, 1, &status).unwrap();
        }
        let p = press();
        assert!(peer.attachment.press(p.clone()));
        peer.attachment.capture(&p, &[7; 480]);
        let start = peer.attachment.pop_outgoing().unwrap();
        peer.socket
            .send_handshake(&start, Some(&admission))
            .await
            .unwrap();
        assert_eq!(read(&mut ws).await["utterance_id"], 21);
        admission.close();
        assert!(peer
            .socket
            .send_handshake(&start, Some(&admission))
            .await
            .is_err());
        peer.close();
        assert!(peer.attachment.pop_outgoing().is_none());
    }
}

#[tokio::test]
async fn pending_context_limits_and_terminal_order() {
    for overflow in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = Route::Loopback(listener.local_addr().unwrap());
        let admission = Arc::new(DesktopAdmission::default());
        let sink = Arc::new(Sink::default());
        let (peer, mut ws) = tokio::join!(
            route.attach(admission.clone(), sink.clone(), 1, None),
            admit(listener, 17, false)
        );
        let mut peer = peer.unwrap();
        let a = &mut peer.attachment;
        let mut p = press();
        assert!(a.press(p.clone()));
        let start = a.pop_outgoing().unwrap();
        peer.socket
            .send_handshake(&start, Some(&admission))
            .await
            .unwrap();
        assert_eq!(read(&mut ws).await, start);
        a.capture(&p, &[2; 480]);
        a.release(&p);
        p.edge += 1;
        for (key, value) in [
            ("channel", json!("TX1")),
            ("frequency_mhz", json!(120)),
            ("recipient", json!("RIO")),
        ] {
            let mut changed = p.clone();
            changed.context["ptt_channel"][key] = value;
            assert!(!a.press(changed));
        }
        assert!(!a.press(Press {
            control: "other".into(),
            ..p.clone()
        }));
        assert!(a.press(p.clone()));
        a.capture(&p, &vec![3; 479_520]);
        if overflow {
            a.capture(&p, &[4]);
        }
        a.release(&p);
        assert!(a.pop_outgoing().is_none());
        send(&mut ws, json!({"type":"reply","request_id":start["request_id"],"operation_id":OP,"result":"ok","reason":"input_admitted"})).await;
        let grant = peer.socket.read().await.unwrap();
        a.receive(&*sink, 1, &grant).unwrap();
        let mut count = 0;
        while let Some(message) = a.pop_outgoing() {
            peer.socket
                .send_handshake(&message, Some(&admission))
                .await
                .unwrap();
            if !overflow && count < 480_000 {
                let Message::Binary(bytes) = ws.next().await.unwrap().unwrap() else {
                    panic!("missing input")
                };
                let frame = Frame::decode(&bytes).unwrap();
                assert_eq!(
                    (frame.kind, frame.stream_id, frame.start_sample),
                    (Kind::Input, 17, count)
                );
                assert_eq!(frame.operation_id, OP);
                assert_eq!(frame.samples, vec![if count == 0 { 2 } else { 3 }; 480]);
                count += 480;
            } else {
                let terminal = read(&mut ws).await;
                assert_eq!(
                    terminal["type"],
                    if overflow {
                        "input_abort"
                    } else {
                        "utterance_end"
                    }
                );
                if !overflow {
                    assert_eq!(terminal["final_samples"], count);
                }
                count += 1;
            }
        }
        assert_eq!(count, if overflow { 1 } else { 480_001 });
        a.receive(&*sink, 1, &grant).unwrap();
        assert!(a.pop_outgoing().is_none());
    }
}

#[tokio::test]
async fn binary_pcm_size_boundary_preserves_protocol_errors() {
    for (length, expected) in [
        (984, CloseCode::Protocol),
        (986, CloseCode::Size),
        (987, CloseCode::Size),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = Route::Loopback(listener.local_addr().unwrap());
        let (peer, mut ws) = tokio::join!(
            route.attach(Arc::default(), Arc::new(Sink::default()), 1, None),
            admit(listener, 1, false)
        );
        let mut peer = peer.unwrap();
        let heartbeat = r#"{"type":"heartbeat"}"#;
        ws.send(Message::Text(
            heartbeat.to_owned() + &" ".repeat(65_536 - heartbeat.len()),
        ))
        .await
        .unwrap();
        assert_eq!(peer.socket.read().await.unwrap()["type"], "heartbeat");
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
        ws.send(Message::Binary(bytes.clone())).await.unwrap();
        let output = peer.socket.read().await.unwrap();
        assert_eq!(decode_pcm(&output["samples"]).unwrap(), vec![1; 480]);
        bytes.resize(length, 0);
        ws.send(Message::Binary(bytes)).await.unwrap();
        let (result, close) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(peer.socket.read(), ws.next())
        })
        .await
        .unwrap();
        assert!(result.is_err());
        let close = close.unwrap().unwrap();
        assert!(
            matches!(&close, Message::Close(Some(frame)) if frame.code == expected),
            "{length}: {close:?}"
        );
    }
}

#[tokio::test]
async fn output_offsets_drain_and_local_interruption() {
    for heard in [None, Some(1), Some(2)] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let route = Route::Loopback(listener.local_addr().unwrap());
        let admission = Arc::new(DesktopAdmission::default());
        let sink = Arc::new(Sink::default());
        let (peer, mut ws) = tokio::join!(
            route.attach(admission.clone(), sink.clone(), 1, None),
            admit(listener, 1, false)
        );
        let mut peer = peer.unwrap();
        let output = |start_sample| {
            Message::Binary(
                Frame {
                    kind: Kind::Output,
                    operation_id: OP.into(),
                    stream_id: 9,
                    start_sample,
                    samples: vec![1, 2],
                }
                .encode()
                .unwrap(),
            )
        };
        let a = &mut peer.attachment;
        for offset in [1, 0, 0, 3] {
            ws.send(output(offset)).await.unwrap();
            a.receive(&*sink, 1, &peer.socket.read().await.unwrap())
                .unwrap();
        }
        assert_eq!(*sink.bytes.lock().unwrap(), [1, 0, 2, 0]);
        send(
            &mut ws,
            json!({"type":"output_done","operation_id":OP,"output_id":9,"final_samples":2}),
        )
        .await;
        a.receive(&*sink, 1, &peer.socket.read().await.unwrap())
            .unwrap();
        let (ticket, _) = a.drain_ticket().unwrap();
        assert!(a.pop_outgoing().is_none());
        if heard == Some(2) {
            assert!(!a.complete_drain(&*sink, &ticket, 1));
            assert!(a.complete_drain(&*sink, &ticket, 2));
        } else {
            assert!(a.press(press()));
            a.interrupt_output(&*sink);
            assert!(a.pop_outgoing().is_none());
            *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
                outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
                checkpoint: heard,
            });
            a.settle_retiring_output(&*sink);
        }
        let report = a.pop_outgoing().unwrap();
        peer.socket
            .send_handshake(&report, Some(&admission))
            .await
            .unwrap();
        let value = read(&mut ws).await;
        match heard {
            Some(2) => assert_eq!(value["state"], "complete"),
            Some(_) => assert_eq!(value["interruption"]["played_samples"], 1),
            None => assert_eq!(value["interruption"]["kind"], "position_unavailable"),
        }
        ws.send(output(0)).await.unwrap();
        a.receive(&*sink, 1, &peer.socket.read().await.unwrap())
            .unwrap();
        assert_eq!(sink.bytes.lock().unwrap().len(), 4);
    }
}
