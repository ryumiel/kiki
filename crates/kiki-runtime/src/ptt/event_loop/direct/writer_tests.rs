use super::*;
use crate::ptt::{JoystickButton, PttBinding};
use crate::runtime::rio_v3_attachment::decode_pcm;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const OPERATION: &str = "0123456789abcdef0123456789abcdef";
const WAIT: Duration = Duration::from_secs(3);

#[tokio::test]
async fn rejected_managed_connection_sends_no_hello() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connect: ManagedRioConnector = Arc::new(move || {
        Box::pin(async move {
            let _candidate = TcpStream::connect(address).await?;
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "wrong Rio process",
            ))
        })
    });
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let sink = Arc::new(crate::audio::MixerHandle::new(writer));
    let (dial, accepted) = tokio::join!(
        dial_peer(DialTarget::Managed(connect), sink, 1),
        listener.accept()
    );
    assert!(dial.peer.is_none());
    let (mut socket, _) = accepted.unwrap();
    let mut byte = [0];
    assert_eq!(
        timeout(WAIT, socket.read(&mut byte))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test(start_paused = true)]
async fn protected_auth_result_survives_the_v4_handshake_deadline() {
    let connect: ProtectedRioConnector = Arc::new(|_| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_secs(7)).await;
            Err(ProtectedRioConnectError::IdentityChanged)
        })
    });
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let sink = Arc::new(crate::audio::MixerHandle::new(writer));
    let dial = dial_peer(
        DialTarget::Protected(connect, Arc::new(DesktopAdmission::default()), None),
        sink,
        1,
    )
    .await;
    assert!(dial.peer.is_none());
    assert!(dial.protected_auth_failed);
    assert_eq!(
        dial.diagnostic.as_deref(),
        Some("Protected Rio identity changed")
    );
}

#[tokio::test]
async fn protected_reenrollment_stops_retry_but_tls_permission_denied_does_not() {
    for (terminal, diagnostic) in [
        (
            true,
            "This Rio pairing needs a fresh code. Request a code from Rio and pair this installation again.",
        ),
        (false, "Protected Rio connection failed: TLS I/O permission denied"),
    ] {
        let connect: ProtectedRioConnector = Arc::new(move |_| {
            Box::pin(async move {
                Err(if terminal {
                    ProtectedRioConnectError::ReenrollmentRequired
                } else {
                    ProtectedRioConnectError::Transport(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "TLS I/O permission denied",
                    ))
                })
            })
        });
        let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(writer));
        let dial = dial_peer(
            DialTarget::Protected(connect, Arc::new(DesktopAdmission::default()), None),
            sink,
            1,
        )
        .await;
        assert!(dial.peer.is_none());
        assert_eq!(dial.protected_auth_failed, terminal);
        assert_eq!(dial.diagnostic.as_deref(), Some(diagnostic));
    }
}

#[tokio::test]
async fn protected_hello_tls_permission_denied_is_retryable_after_authentication() {
    let io_state = Arc::new(parking_lot::Mutex::new(IoState {
        flush_error: Some(io::ErrorKind::PermissionDenied),
        ..IoState::default()
    }));
    let fixture_state = io_state.clone();
    let connect: ProtectedRioConnector = Arc::new(move |_| {
        let socket: crate::protected_rio_transport::ProtectedRioStream = Box::new(TlsFixture {
            state: fixture_state.clone(),
            max_queue: usize::MAX,
            alpn: ProtectedRioAlpn::SharedConversation,
        });
        Box::pin(async move { Ok(socket) })
    });
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let sink = Arc::new(crate::audio::MixerHandle::new(writer));
    let dial = dial_peer(
        DialTarget::Protected(connect, Arc::new(DesktopAdmission::default()), None),
        sink,
        1,
    )
    .await;
    assert!(dial.peer.is_none());
    let io = io_state.lock();
    assert!(
        io.flush_error.is_none(),
        "hello never reached TLS submission"
    );
    assert!(io.submitted.is_empty());
    assert!(io.closed);
    assert!(
        !dial.protected_auth_failed,
        "a TLS submission failure must allow redial"
    );
}

#[tokio::test]
async fn protected_dial_discards_authentication_result_after_generation_close() {
    for auth_succeeded in [false, true] {
        let admission = Arc::new(DesktopAdmission::default());
        let io_state = Arc::new(parking_lot::Mutex::new(IoState::default()));
        let (started, waiting) = oneshot::channel();
        let (finish, released) = oneshot::channel();
        let barrier = parking_lot::Mutex::new(Some((started, released)));
        let connect: ProtectedRioConnector = Arc::new({
            let io_state = io_state.clone();
            move |_| {
                let (started, released) = barrier.lock().take().unwrap();
                let io_state = io_state.clone();
                Box::pin(async move {
                    started.send(()).unwrap();
                    released.await.unwrap();
                    if !auth_succeeded {
                        return Err(ProtectedRioConnectError::IdentityChanged);
                    }
                    let socket: crate::protected_rio_transport::ProtectedRioStream =
                        Box::new(TlsFixture {
                            state: io_state,
                            max_queue: usize::MAX,
                            alpn: ProtectedRioAlpn::SharedConversation,
                        });
                    Ok(socket)
                })
            }
        });
        let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(writer));
        let (result, ()) = tokio::join!(
            dial_peer(
                DialTarget::Protected(connect, admission.clone(), None),
                sink,
                1
            ),
            async {
                waiting.await.unwrap();
                assert!(admission.close());
                finish.send(()).unwrap();
            }
        );
        assert!(result.peer.is_none());
        assert!(!result.protected_auth_failed);
        let io = io_state.lock();
        assert!(io.submitted.is_empty());
        assert_eq!(io.closed, auth_succeeded);
    }
}

struct WriterFixture {
    _mixer: crate::audio::AudioMixer,
    peer: Peer,
    receiver: BufReader<TcpStream>,
    handler: PttHandler,
    epochs: Arc<Epochs>,
    edges: mpsc::Receiver<DirectEdge>,
    button: JoystickButton,
    admission: DesktopAdmission,
}

impl WriterFixture {
    async fn connect() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socket = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (receiver, _) = listener.accept().await.unwrap();
        let (mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let mut attachment = Attachment::after_handshake(1);
        attachment.status(Some(OPERATION.into()), Some(1));

        let handler = PttHandler::new();
        let epochs = Arc::new(Epochs::default());
        let edges = handler
            .install_direct_admission(epochs.clone(), None)
            .unwrap();
        let button = JoystickButton {
            device_uuid: Some("writer-tx4".into()),
            device_name: "Writer test TX4".into(),
            button_code: 14,
        };
        handler.set_binding(
            PttTxSlot::TX4,
            Some(PttBinding {
                button: button.clone(),
                display_name: button.device_name.clone(),
            }),
        );
        Self {
            _mixer: mixer,
            peer: Peer {
                socket: PeerSocket::Tcp(socket),
                instance: None,
                attachment,
                mode: "general".into(),
                delivery: None,
                last_output_id: 0,
                lease: None,
                capture: None,
                voice_media: None,
                partial: None,
                protected_write: None,
                test_write_limit: None,
                closed: false,
                sink: Arc::new(crate::audio::MixerHandle::new(writer)).estimated_sink(),
                operation_floor: 0,
                held_grant: None,
                pending_media_withdrawal: None,
                first_status_operation: Some(Some(OPERATION.into())),
                unsettled_end: None,
            },
            receiver: BufReader::new(receiver),
            handler,
            epochs,
            edges,
            button,
            admission: DesktopAdmission::default(),
        }
    }

    async fn queue_press(&mut self) -> Press {
        self.queue_press_with_context(json!({"ptt_channel":{"channel":"TX4","radio_name":null,
            "frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}})).await
    }

    async fn queue_press_with_context(&mut self, context: Value) -> Press {
        self.handler.on_joystick_button_down(&self.button).unwrap();
        let edge = timeout(WAIT, self.edges.recv()).await.unwrap().unwrap();
        assert!(!edge.release && !edge.forced);
        assert_eq!(edge.slot, PttTxSlot::TX4);
        let press = Press {
            control: edge.control(),
            edge: edge.id,
            generation: 1,
            operation: OPERATION.into(),
            context,
        };
        assert!(self.peer.attachment.press(press.clone()));
        let (operation, utterance) = self.peer.attachment.pending_identity().unwrap();
        self.peer.lease = Some(Lease {
            operation,
            utterance,
            epochs: vec![press.edge],
            last_press: press.clone(),
            radio: None,
        });
        press
    }

    async fn force_release(&mut self, press: &Press) {
        self.handler.release_all();
        let edge = timeout(WAIT, self.edges.recv()).await.unwrap().unwrap();
        assert!(edge.forced);
        assert_eq!(edge.id, press.edge);
        assert!(self.epochs.faulted(press.edge));
    }

    async fn flush(&mut self) {
        timeout(WAIT, async {
            while self.peer.attachment.outgoing_front().is_some() {
                self.peer.socket.writable().await.unwrap();
                self.peer.write_one(&self.handler, &self.admission).unwrap();
            }
        })
        .await
        .unwrap();
        assert!(self.peer.partial.is_none());
    }

    async fn read_frame(&mut self) -> Value {
        let mut bytes = Vec::new();
        timeout(WAIT, self.receiver.read_until(b'\n', &mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bytes.last(), Some(&b'\n'));
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn admit(&mut self, id: u32) {
        self.flush().await;
        let start = self.read_frame().await;
        assert_eq!(start["type"], "utterance_start");
        assert_eq!(start["utterance_id"], id);
        let reply = json!({"type":"reply","request_id":start["request_id"],"result":"ok",
            "operation_id":OPERATION,"reason":"input_admitted"});
        self.receiver
            .get_mut()
            .write_all(&Framed::encode_line(&reply).unwrap())
            .await
            .unwrap();
        let reply = timeout(WAIT, self.peer.socket.read())
            .await
            .unwrap()
            .unwrap();
        self.peer
            .attachment
            .receive(self.peer.sink.as_ref(), 1, &reply)
            .unwrap();
    }

    async fn send_prefix(&mut self, kind: &str, id: u32) -> Vec<u8> {
        let frame = self.peer.attachment.outgoing_front().unwrap().clone();
        assert_eq!(frame["type"], kind);
        let identity = if kind == "playback" {
            "output_id"
        } else {
            "utterance_id"
        };
        assert_eq!(frame[identity], id);
        let bytes = Framed::encode_line(&frame).unwrap();
        // Force a real short write through the production writer.
        self.peer.test_write_limit = Some(17);
        timeout(WAIT, async {
            while self.peer.partial.is_none() {
                self.peer.socket.writable().await.unwrap();
                self.peer.write_one(&self.handler, &self.admission).unwrap();
            }
        })
        .await
        .unwrap();
        self.peer.test_write_limit = None;
        let offset = self.peer.partial.as_ref().unwrap().offset;
        let mut prefix = vec![0; offset];
        timeout(WAIT, self.receiver.read_exact(&mut prefix))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(prefix, bytes[..offset]);
        assert!(!prefix.contains(&b'\n'));
        prefix
    }
}

#[tokio::test]
async fn writer_completes_prior_abort_when_a_different_press_is_retired() {
    let mut fixture = WriterFixture::connect().await;
    let a = fixture.queue_press().await;
    fixture.admit(1).await;
    fixture.force_release(&a).await;
    fixture.peer.reap(&fixture.epochs).unwrap();

    let b = fixture.queue_press().await;
    assert_eq!(fixture.peer.attachment.pending_identity().unwrap().1, 2);
    let mut complete_abort = fixture.send_prefix("input_abort", 1).await;
    let expected_abort = fixture.peer.attachment.outgoing_front().unwrap().clone();
    fixture.force_release(&b).await;
    fixture.peer.reap(&fixture.epochs).unwrap();
    fixture.flush().await;
    timeout(
        WAIT,
        fixture.receiver.read_until(b'\n', &mut complete_abort),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        complete_abort,
        Framed::encode_line(&expected_abort).unwrap()
    );

    // The next complete frame must belong to C on this same TCP connection.
    let c = fixture.queue_press().await;
    fixture.admit(3).await;
    fixture.peer.attachment.capture(&c, &[401, 402, 403]);
    fixture.handler.on_joystick_button_up(&fixture.button);
    let release = timeout(WAIT, fixture.edges.recv()).await.unwrap().unwrap();
    assert!(release.release && !release.forced);
    assert_eq!(release.id, c.edge);
    fixture.peer.attachment.release(&c);
    fixture.flush().await;

    let audio = fixture.read_frame().await;
    assert_eq!(audio["type"], "input_audio");
    assert_eq!(audio["utterance_id"], 3);
    assert_eq!(audio["start_sample"], 0);
    assert_eq!(decode_pcm(&audio["samples"]).unwrap(), [401, 402, 403]);
    let end = fixture.read_frame().await;
    assert_eq!(end["type"], "utterance_end");
    assert_eq!(end["utterance_id"], 3);
    assert_eq!(end["final_samples"], 3);
}

#[tokio::test]
async fn writer_closes_before_more_bytes_of_its_retired_partial_media() {
    let mut fixture = WriterFixture::connect().await;
    let b = fixture.queue_press().await;
    fixture.admit(1).await;
    fixture.peer.attachment.capture(&b, &[301, 302, 303]);
    fixture.peer.attachment.release(&b);
    let _prefix = fixture.send_prefix("input_audio", 1).await;
    fixture.force_release(&b).await;
    let error = fixture
        .peer
        .write_one(&fixture.handler, &fixture.admission)
        .unwrap_err();
    assert_eq!(error.to_string(), "retired partial v4 frame");
    let error = fixture.peer.reap(&fixture.epochs).unwrap_err();
    assert_eq!(error.to_string(), "retired partial v4 frame");
    // The event loop closes and drops the peer on this reaping error.
    fixture.peer.close();
    drop(fixture.peer);
    let bytes = timeout(WAIT, fixture.receiver.read(&mut [0u8; 1]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bytes, 0, "the retired frame must send no suffix before EOF");
}

use crate::protected_rio_transport::{ProtectedRioAlpn, ProtectedRioIo};
use std::task::{Context, Poll};
use tokio::io::ReadBuf;

#[derive(Default)]
struct IoState {
    clock_unavailable: bool,
    clock_offset: i32,
    received: io::Cursor<Vec<u8>>,
    pending: Vec<u8>,
    submitted: Vec<u8>,
    blocked: bool,
    closed: bool,
    flush_error: Option<io::ErrorKind>,
    queue_would_block: bool,
    next_queue_limit: Option<usize>,
    flush_limit: Option<usize>,
}
struct TlsFixture {
    state: Arc<parking_lot::Mutex<IoState>>,
    max_queue: usize,
    alpn: ProtectedRioAlpn,
}
impl ProtectedRioIo for TlsFixture {
    fn voice_peer_addr(&self) -> io::Result<std::net::SocketAddr> {
        Ok("127.0.0.1:7202".parse().unwrap())
    }
    fn device_clock(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        let state = self.state.lock();
        (!state.clock_unavailable).then(|| {
            chrono::Utc::now()
                .with_timezone(&chrono::FixedOffset::east_opt(state.clock_offset).unwrap())
        })
    }

    fn alpn(&self) -> ProtectedRioAlpn {
        self.alpn
    }

    fn validate_shared_server_frame(&self, _: &Value) -> io::Result<()> {
        assert_eq!(self.alpn, ProtectedRioAlpn::SharedConversation);
        Ok(())
    }

    fn poll_read_plain(
        &mut self,
        _: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut state = self.state.lock();
        let read = io::Read::read(&mut state.received, buffer.initialize_unfilled())?;
        if read == 0 {
            return Poll::Pending;
        }
        buffer.advance(read);
        Poll::Ready(Ok(()))
    }

    fn poll_write_ready(&self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.state.lock().blocked {
            Poll::Pending
        } else {
            Poll::Ready(Ok(()))
        }
    }

    fn try_queue_plain(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.state.lock();
        assert!(!state.closed);
        if std::mem::take(&mut state.queue_would_block) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let limit = state.next_queue_limit.take().unwrap_or(self.max_queue);
        let count = limit.min(bytes.len());
        state.pending.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn submitted_bytes(&self) -> u64 {
        self.state.lock().submitted.len() as u64
    }

    fn try_flush_tls(&mut self) -> io::Result<()> {
        let mut state = self.state.lock();
        assert!(!state.closed);
        if let Some(kind) = state.flush_error.take() {
            return Err(kind.into());
        }
        if state.blocked {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if let Some(limit) = state.flush_limit {
            let count = limit.min(state.pending.len());
            let bytes: Vec<_> = state.pending.drain(..count).collect();
            state.submitted.extend(bytes);
            if !state.pending.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        let pending = std::mem::take(&mut state.pending);
        state.submitted.extend(pending);
        Ok(())
    }

    fn abort(&mut self) {
        let mut state = self.state.lock();
        state.pending.clear();
        state.closed = true;
    }
}

#[tokio::test]
async fn protected_rio_writer_discards_pending_tls_on_ptt_retirement() {
    for max_queue in [17, usize::MAX] {
        let mut fixture = WriterFixture::connect().await;
        let press = fixture.queue_press().await;
        fixture.admit(1).await;
        fixture.peer.attachment.capture(&press, &[301, 302, 303]);
        fixture.peer.attachment.release(&press);
        assert_eq!(
            fixture.peer.attachment.outgoing_front().unwrap()["type"],
            "input_audio"
        );
        let state = Arc::new(parking_lot::Mutex::new(IoState::default()));
        fixture.peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
            state: state.clone(),
            max_queue,
            alpn: ProtectedRioAlpn::VoiceV4,
        }));
        fixture
            .peer
            .write_one(&fixture.handler, &fixture.admission)
            .unwrap();
        if max_queue == 17 {
            fixture
                .peer
                .write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            fixture
                .peer
                .write_one(&fixture.handler, &fixture.admission)
                .unwrap();
        }
        state.lock().blocked = true;
        fixture
            .peer
            .write_one(&fixture.handler, &fixture.admission)
            .unwrap();
        assert_eq!(
            fixture.peer.attachment.outgoing_front().unwrap()["type"],
            "input_audio"
        );
        let submitted = state.lock().submitted.len();
        fixture.force_release(&press).await;
        fixture.peer.reap(&fixture.epochs).unwrap();
        assert!(fixture.peer.closed);
        assert!(fixture.peer.attachment.outgoing_front().is_none());
        let state = state.lock();
        assert!(state.closed);
        assert!(state.pending.is_empty());
        assert_eq!(state.submitted.len(), submitted);
    }
}

#[tokio::test]
async fn protected_writer_finishes_pinned_tls_frame_before_processing_output_abort() {
    for max_queue in [17, usize::MAX] {
        let mut fixture = WriterFixture::connect().await;
        let audio = json!({"type":"output_audio","operation_id":OPERATION,"output_id":1,
            "start_sample":0,"samples":[321]});
        fixture
            .peer
            .attachment
            .receive(fixture.peer.sink.as_ref(), 1, &audio)
            .unwrap();
        fixture.queue_press().await;
        fixture
            .peer
            .attachment
            .interrupt_output(fixture.peer.sink.as_ref());
        let start = fixture.peer.attachment.outgoing_front().unwrap().clone();
        assert_eq!(start["interruption"]["output_id"], 1);
        let abort = json!({"type":"output_abort","operation_id":OPERATION,
            "output_id":1,"reason":"cancelled"});
        let state = Arc::new(parking_lot::Mutex::new(IoState {
            received: io::Cursor::new(Framed::encode_line(&abort).unwrap()),
            ..IoState::default()
        }));
        fixture.peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
            state: state.clone(),
            max_queue,
            alpn: ProtectedRioAlpn::VoiceV4,
        }));
        fixture
            .peer
            .write_one(&fixture.handler, &fixture.admission)
            .unwrap();
        assert!(matches!(
            timeout(WAIT, Peer::next(Some(&mut fixture.peer)))
                .await
                .unwrap(),
            SocketStep::Write(Ok(()))
        ));
        fixture.flush().await;
        assert_eq!(state.lock().submitted, Framed::encode_line(&start).unwrap());
        let step = timeout(WAIT, Peer::next(Some(&mut fixture.peer)))
            .await
            .unwrap();
        assert!(matches!(&step, SocketStep::Read(Ok(message)) if message == &abort));
        fixture
            .peer
            .apply(&fixture.handler, &fixture.admission, step)
            .unwrap();
        fixture.peer.reap(&fixture.epochs).unwrap();
        assert!(!fixture.peer.closed);
        assert_eq!(fixture.peer.attachment.pending_identity().unwrap().1, 1);
    }
}

#[tokio::test]
async fn protected_shared_hello_must_be_valid_before_media_ready() {
    const ID: &str = "0123456789abcdef0123456789abcdef";
    let snapshot = json!({"type":"conversation_snapshot","conversation_id":ID,"seq":"0",
        "state":{"operation_id":null,"activity":null},"history_truncated":false});
    let cases = [
        (None, true),
        (Some(json!([])), true),
        (Some(json!(["future-feature/7"])), true),
        (Some(json!([device_capabilities::FEATURE])), true),
        (
            Some(json!([kiki_desktop_contracts::general_settings::FEATURE])),
            true,
        ),
        (Some(json!(["repeat", "repeat"])), false),
        (Some(json!(["WrongCase"])), false),
        (Some(Value::Null), false),
    ];
    for (offer, accepted) in cases {
        let negotiated = offer
            .as_ref()
            .is_some_and(|offer| offer == &json!([device_capabilities::FEATURE]));
        let mut hello = json!({"type":"hello_reply","request_id":1,"version":4,
            "result":"ok","mode":"general","reason":"version_accepted"});
        if let Some(offer) = offer {
            hello["optional_features"] = offer;
        }
        let received = [
            hello,
            json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":null,
                "input_active":false,"output_active":false,"reason":"connected","mode":"general"}),
            snapshot.clone(),
            json!({"type":"conversation_ready","conversation_id":snapshot["conversation_id"],
                "seq":snapshot["seq"]}),
            json!({"type":"reply","request_id":2,"result":"ok",
                "operation_id":null,"reason":"media_updated"}),
        ]
        .iter()
        .flat_map(|frame| Framed::encode_line(frame).unwrap())
        .collect();
        let state = Arc::new(parking_lot::Mutex::new(IoState {
            received: io::Cursor::new(received),
            ..IoState::default()
        }));
        let fixture_state = state.clone();
        let connect: ProtectedRioConnector = Arc::new(move |_| {
            let socket: crate::protected_rio_transport::ProtectedRioStream = Box::new(TlsFixture {
                state: fixture_state.clone(),
                max_queue: usize::MAX,
                alpn: ProtectedRioAlpn::SharedConversation,
            });
            Box::pin(async move { Ok(socket) })
        });
        let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(writer));
        let admission = Arc::new(DesktopAdmission::default());
        let stream = connect(ProtectedRioConnectAdmission::new(admission.clone()))
            .await
            .unwrap();
        let dial = Peer::negotiate(
            PeerSocket::new_protected(stream),
            None,
            Some(admission),
            sink,
            1,
            &mut HandshakeStage::HelloWrite,
        )
        .await;
        assert_eq!(dial.is_ok(), accepted, "{:?}", dial.err());
        let state = state.lock();
        let sent: Vec<Value> = state
            .submitted
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(
            sent[0]["optional_features"],
            json!([
                device_capabilities::FEATURE,
                voice_handoff::FEATURE,
                kiki_desktop_contracts::general_settings::FEATURE,
                kiki_desktop_contracts::activity::FEATURE,
                device_capabilities::SAVED_PROGRAMS
            ])
        );
        if accepted {
            assert_eq!(sent[1]["type"], "media_ready");
            if negotiated {
                assert_eq!(sent[2]["type"], "capability_publish_v2");
                assert_eq!(sent[2]["request_id"], 3);
                assert_eq!(sent[2]["capabilities"][0]["readOnly"], true);
            } else {
                assert_eq!(sent.len(), 2);
            }
        } else {
            assert_eq!(sent.len(), 1);
        }
    }
}

#[tokio::test]
async fn world_model_completion_precedes_end_even_with_a_pending_delta() {
    for old in [251., 252.] {
        replay_radio_completion(old, CompletionCase::Direct).await;
    }
}

#[tokio::test]
async fn world_model_completion_drains_blocked_replacement() {
    for old in [251., 252.] {
        replay_radio_completion(old, CompletionCase::Blocked).await;
    }
}

#[tokio::test]
async fn world_model_completion_rechecks_withdrawn_radio_after_backpressure() {
    replay_radio_completion(251., CompletionCase::Withdraw).await;
    replay_radio_completion(252., CompletionCase::Retire).await;
}

#[tokio::test]
async fn world_model_retire_before_acceptance() {
    replay_radio_completion(251., CompletionCase::Unstarted).await;
}

#[tokio::test]
async fn world_model_retire_after_acceptance() {
    replay_radio_completion(251., CompletionCase::Accepted).await;
}

#[tokio::test]
async fn world_model_retire_after_socket_progress() {
    replay_radio_completion(251., CompletionCase::SubmittedPrefix).await;
}

#[tokio::test]
async fn world_model_retire_replaced_publication() {
    replay_radio_completion(251., CompletionCase::Replaced).await;
}

#[tokio::test]
async fn world_model_completion_preserves_cut_across_busy_radio() {
    replay_radio_completion(251., CompletionCase::Busy).await;
}

#[tokio::test]
async fn world_model_completion_releases_split_after_remote_abort() {
    replay_radio_completion(251., CompletionCase::RemoteAbort).await;
}

#[tokio::test]
async fn world_model_completion_skips_unrelated_publication() {
    replay_radio_completion(251., CompletionCase::Foreign).await;
}

#[tokio::test]
async fn world_model_completion_keeps_selection_after_read_only_list_request() {
    replay_radio_completion(251., CompletionCase::ListFirst).await;
}

#[tokio::test]
async fn world_model_completion_keeps_selection_before_read_only_list_request() {
    replay_radio_completion(251., CompletionCase::List).await;
}

#[tokio::test]
async fn world_model_completion_stops_using_ambiguous_selection_during_list() {
    replay_radio_completion(251., CompletionCase::AmbiguousList).await;
}

#[tokio::test]
async fn world_model_completion_drains_acquired_refresh_before_unstarted_end() {
    use CompletionCase::*;
    for case in [
        Refresh,
        SplitRefresh,
        BlockedEnd,
        AcceptedEnd,
        NoDelivery,
        Resync,
        Expired,
    ] {
        replay_radio_completion(251., case).await;
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum CompletionCase {
    Refresh,
    SplitRefresh,
    BlockedEnd,
    AcceptedEnd,
    NoDelivery,
    Resync,
    Expired,
    Direct,
    Blocked,
    Withdraw,
    Retire,
    Unstarted,
    Accepted,
    SubmittedPrefix,
    Replaced,
    Busy,
    RemoteAbort,
    Foreign,
    ListFirst,
    List,
    AmbiguousList,
}

const LOCAL_CORE: &str = "123456789abcdef0123456789abcdef0";
const OTHER_CORE: &str = "223456789abcdef0123456789abcdef0";

fn select_completion_core(socket: &mut ProtectedFramed, selected: &str) {
    socket.accept_shared(&json!({"type":"activity_state","conversation_id":OPERATION,
        "activity_revision":"1","state_revision":"1",
        "selection":{"activity":"dcs","core_ref":selected,"availability":"available"},
        "cores":[{"activity":"dcs","core_ref":LOCAL_CORE,"name":"Local","availability":"available"},
                 {"activity":"dcs","core_ref":OTHER_CORE,"name":"Other","availability":"available"}]})).unwrap();
}

async fn replay_radio_completion(old: f64, case: CompletionCase) {
    use CompletionCase::*;
    let tick = matches!(
        case,
        Blocked | Withdraw | Retire | RemoteAbort | SplitRefresh
    );
    use crate::protected_rio_transport::verified_core_relay::{
        full_observation_reads, input_relay_fixture, ACTIVITY_FEATURE, FEATURE, NOTICE_FEATURE,
        RECORDS_FEATURE, WORLD_FEATURE,
    };
    use kiki_api::world_model::{DcsSamples, RadioTxSlot, WorldModel};
    let mut fixture = WriterFixture::connect().await;
    let state = Arc::new(parking_lot::Mutex::new(IoState::default()));
    let samples = Arc::new(parking_lot::Mutex::new(DcsSamples::default()));
    let mut world = WorldModel::default();
    world.context.active("run", Some("player"));
    world.producer_context_enabled = true;
    let (commands, _rx) = tokio::sync::mpsc::channel(4);
    let (overlay, _) = tokio::sync::broadcast::channel(4);
    let mut runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
    runtime.context_fence = Some(world.context.dispatch_fence.clone());
    let runtime = Arc::new(tokio::sync::RwLock::new(runtime));
    let world = Arc::new(tokio::sync::RwLock::new(world));
    let mut panel = crate::ptt::event_loop::test_support::jester_radio_snapshot(1);
    panel.radios_observed = true;
    panel.roster_observed = true;
    let mut observe = |name: &str, frequency, on| {
        let mut world = world.try_write().unwrap();
        panel.radios[0].frequency_mhz = frequency;
        let recipient = panel
            .recipients
            .get_mut("Jester")
            .unwrap()
            .get_mut(&1)
            .unwrap();
        recipient.callsign = name.into();
        recipient.freq = Some(frequency);
        world.update_from_panel(&panel, Some(1), std::time::Instant::now());
        let mut dcs = world.dcs_samples();
        dcs.power.value = Some(on);
        dcs.wow.value = Some(on);
        *samples.lock() = dcs;
        world
            .committed_radio_reader()
            .get(RadioTxSlot::Tx1)
            .unwrap()
    };
    observe("Initial", old, false);
    fixture.peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
        state: state.clone(),
        max_queue: 127,
        alpn: ProtectedRioAlpn::SharedConversation,
    }));
    let socket = fixture.peer.socket.protected().unwrap();
    let source = samples.clone();
    let observed = world.clone();
    let active = runtime.clone();
    socket.bind_local_core(Arc::new(move || {
        input_relay_fixture(source.clone(), tick, &observed, &active)
    }));
    let hello = json!({"optional_features":[FEATURE, ACTIVITY_FEATURE, kiki_desktop_contracts::activity::FEATURE,
        kiki_desktop_contracts::activity::MODULE_FEATURE, NOTICE_FEATURE, RECORDS_FEATURE, WORLD_FEATURE]});
    socket.negotiate_capabilities(&hello);
    socket.confirm_core_relay(&hello).unwrap();
    socket.accept_shared(&json!({"type":"status"})).unwrap();
    for kind in ["conversation_snapshot", "conversation_ready"] {
        socket
            .accept_shared(&json!({"type":kind,"conversation_id":OPERATION,"seq":"0"}))
            .unwrap();
    }
    let drain = |fixture: &mut WriterFixture| {
        for _ in 0..2048 {
            if fixture.peer.attachment.outgoing_front().is_none() {
                let bytes = std::mem::take(&mut state.lock().submitted);
                return serde_json::Deserializer::from_slice(&bytes)
                    .into_iter::<Value>()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
            }
            fixture
                .peer
                .write_one(&fixture.handler, &fixture.admission)
                .unwrap();
        }
        panic!("writer failed to drain");
    };
    fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
    let publication = drain(&mut fixture).pop().unwrap();
    fixture
        .peer
        .socket
        .protected()
        .unwrap()
        .receive_core_relay(
            &json!({"type":"core_relay_publish_reply","request_id":publication["request_id"],
            "result":"ok","provider_id":"core","publication_id":"1","core_ref":LOCAL_CORE}),
        )
        .unwrap();
    select_completion_core(
        fixture.peer.socket.protected().unwrap(),
        if case == Foreign {
            OTHER_CORE
        } else {
            LOCAL_CORE
        },
    );
    fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
    assert_eq!(drain(&mut fixture)[0]["type"], "world_snapshot");

    let stale = observe("Old", old, false);
    fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
    // Start the earlier Delta. The deferred admission must
    // preserve that prefix and place the new cut after its successful write.
    state.lock().next_queue_limit = Some(7);
    fixture
        .peer
        .write_one(&fixture.handler, &fixture.admission)
        .unwrap();
    let current = observe("Jester", 252., true);
    assert_eq!(stale.access(), RadioAccess::Withdrawn);
    assert_eq!(current.radio().frequency_mhz, Some(252.));
    fixture
        .handler
        .on_joystick_button_down(&fixture.button)
        .unwrap();
    let edge = fixture.edges.recv().await.unwrap();
    let press = Press {
        control: edge.control(),
        edge: edge.id,
        generation: 1,
        operation: OPERATION.into(),
        context: json!({"recipient_class":"Jester"}),
    };
    assert!(fixture
        .peer
        .offer_fallback(&fixture.epochs, press, &[42; 480], current));
    let prefix = drain(&mut fixture);
    assert_eq!(prefix[0]["type"], "world_delta");
    assert_eq!(prefix[1]["type"], "utterance_start");
    if case != ListFirst {
        fixture.delivery_reply(&prefix[1], "ok", "input_admitted");
    }
    if matches!(case, ListFirst | List | AmbiguousList) {
        let control = ConversationRestart::default();
        let socket = fixture.peer.socket.protected().unwrap();
        socket.enable_restart(control.clone());
        let (epoch, _, _) = control.activity().unwrap();
        let list = control.change_activity(
            &epoch,
            OPERATION,
            kiki_desktop_contracts::activity::Operation::List,
        );
        tokio::pin!(list);
        let request = tokio::select! {
            request = control.receive_activity() => request.unwrap(),
            result = &mut list => panic!("List finished before the writer received it: {result:?}"),
            _ = tokio::time::sleep(WAIT) => panic!("List request did not reach the writer"),
        };
        socket.change_activity(request, &mut fixture.peer.attachment);
        if case == AmbiguousList {
            // A contradictory state at the same revision requires recovery.
            select_completion_core(socket, OTHER_CORE);
        }
        if case == ListFirst {
            fixture.delivery_reply(&prefix[1], "ok", "input_admitted");
        }
        let frames = drain(&mut fixture);
        let types: Vec<_> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
        if case == ListFirst {
            assert_eq!(
                types,
                [
                    "activity_request",
                    "input_audio",
                    "world_delta",
                    "utterance_end"
                ]
            );
            assert_eq!(frames[2]["base"], prefix[0]["version"]);
        } else if case == List {
            assert_eq!(
                types,
                [
                    "input_audio",
                    "world_delta",
                    "utterance_end",
                    "activity_request"
                ]
            );
            assert_eq!(frames[1]["base"], prefix[0]["version"]);
        } else {
            assert_eq!(types, ["input_audio", "utterance_end", "activity_request"]);
        }
        assert_eq!(
            frames
                .iter()
                .find(|f| f["type"] == "activity_request")
                .unwrap()["op"],
            "list"
        );
        return;
    }
    if tick {
        fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
    }
    for _ in 0..32 {
        if fixture.peer.attachment.outgoing_front().unwrap()["type"] != "input_audio" {
            break;
        }
        fixture
            .peer
            .write_one(&fixture.handler, &fixture.admission)
            .unwrap();
    }
    assert_eq!(
        fixture.peer.attachment.outgoing_front().unwrap()["type"],
        "utterance_end"
    );
    if matches!(
        case,
        Refresh | SplitRefresh | BlockedEnd | AcceptedEnd | NoDelivery | Resync | Expired
    ) {
        let step = |f: &mut WriterFixture| f.peer.write_one(&f.handler, &f.admission).unwrap();
        if case == NoDelivery {
            fixture.peer.delivery = None;
        }
        let wait_end = matches!(case, BlockedEnd | AcceptedEnd | Expired);
        let mut split_tick = false;
        let mut split_resume = false;
        for _ in 0..2048 {
            let front = fixture.peer.attachment.outgoing_front().unwrap();
            if wait_end
                && front["type"] == "utterance_end"
                && !fixture.peer.attachment.needs_completion(front)
            {
                break;
            }
            if !wait_end
                && front["type"] == "world_delta"
                && !fixture.peer.socket.protected().unwrap().completion_tail()
            {
                break;
            }
            let delta = front["type"] == "world_delta";
            let end = front["type"] == "utterance_end";
            let tail =
                case == SplitRefresh && fixture.peer.socket.protected().unwrap().completion_tail();
            if tail && delta && !split_tick {
                samples.lock().wow.value = Some(false);
                let before = full_observation_reads();
                fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
                assert_eq!(before, full_observation_reads());
                samples.lock().wow.value = Some(true);
                split_tick = true;
            }
            let before = full_observation_reads();
            step(&mut fixture);
            if tail && end {
                assert_eq!(before, full_observation_reads());
                split_resume = true;
            }
        }
        if case == SplitRefresh {
            assert!(split_tick && split_resume);
        }
        if wait_end {
            state.lock().queue_would_block = case != AcceptedEnd;
            state.lock().next_queue_limit = Some(7);
            step(&mut fixture);
            assert_eq!(
                state.lock().pending.len(),
                if case == AcceptedEnd { 7 } else { 0 }
            );
        } else {
            assert!(!state.lock().pending.is_empty());
        }
        assert!(!fixture.peer.attachment.can_queue_core_observation());
        samples.lock().wow.value = Some(false);
        let before = full_observation_reads();
        fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
        assert_eq!(before + 1, full_observation_reads());
        if case == Expired {
            assert_eq!(
                fixture
                    .peer
                    .delivery_notice(tokio::time::Instant::now() + Duration::from_secs(5)),
                Some(Notice::Failed)
            );
            assert!(drain(&mut fixture)
                .iter()
                .all(|x| x["type"] != "utterance_end"));
            return;
        }
        if case == Resync {
            fixture.peer.socket.protected().unwrap().receive_core_relay(&json!({"type":"world_resync","provider_id":"core","publication_id":"1","definition_revision":prefix[0]["definition_revision"]})).unwrap();
        }
        // Do not peek at Core again. A later tick during the final drain
        // must not extend the batch or replace the first refresh.
        samples.lock().wow.value = Some(true);
        let mut ticked = false;
        for _ in 0..2048 {
            let Some(front) = fixture.peer.attachment.outgoing_front() else {
                break;
            };
            if front["type"] == "world_delta"
                && front["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r[0] == "wow" && r[2] == false)
            {
                if case == SplitRefresh && !ticked {
                    samples.lock().power.value = Some(false);
                    let mut model = world.try_write().unwrap();
                    model.observe_mission_clock(Some(0.0), Some(100.0));
                    model.start_mission_timer(1).unwrap();
                    model.observe_mission_clock(Some(0.0), Some(101.0));
                }
                let before = full_observation_reads();
                fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
                assert_eq!(before, full_observation_reads());
                ticked = true;
            }
            step(&mut fixture);
        }
        let frames = drain(&mut fixture);
        assert_eq!(frames.last().unwrap()["type"], "utterance_end", "{case:?}");
        let mut version = prefix[0]["version"].clone();
        let mut wow = Vec::new();
        for frame in frames.iter().filter(|x| x["type"] == "world_delta") {
            assert_eq!(frame["base"], version);
            version = frame["version"].clone();
            for row in frame["rows"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r[0] == "wow")
            {
                wow.push(row[2].as_bool().unwrap());
            }
        }
        if matches!(case, AcceptedEnd | Resync) {
            assert_eq!(wow, [true], "{case:?}");
            if case == Resync {
                fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
                assert_eq!(drain(&mut fixture)[0]["type"], "world_snapshot");
            }
        } else {
            assert!(ticked, "{case:?}");
            assert_eq!(wow, [true, false], "{case:?}");
        }
        if case == SplitRefresh {
            let mut resumed = Vec::new();
            for _ in 0..5 {
                tokio::time::sleep(Duration::from_millis(101)).await;
                fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
                resumed.extend(drain(&mut fixture));
            }
            assert_eq!(resumed[0]["type"], "core_relay_observation_validity");
            assert!(resumed.iter().any(|f| f["type"] == "world_delta"
                && f["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r[0] == "wow" && r[2] == true)));
            // Client-owned records must not duplicate a direct Core timer.
            assert!(resumed
                .iter()
                .all(|f| f["type"] != "core_relay_timer_elapsed"));
        }
        return;
    }
    if matches!(case, Unstarted | Accepted | SubmittedPrefix | Replaced) {
        let sent = state.lock().submitted.len();
        state.lock().queue_would_block = case == Unstarted;
        state.lock().next_queue_limit = Some(7);
        fixture
            .peer
            .write_one(&fixture.handler, &fixture.admission)
            .unwrap();
        assert_eq!(
            fixture.peer.attachment.outgoing_front().unwrap()["type"],
            "world_delta"
        );
        assert_eq!(
            state.lock().pending.len(),
            if case == Unstarted { 0 } else { 7 }
        );
        if case == SubmittedPrefix {
            state.lock().flush_limit = Some(3);
            fixture
                .peer
                .write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            state.lock().flush_limit = None;
        }
        assert_eq!(
            state.lock().submitted.len() - sent,
            if case == SubmittedPrefix { 3 } else { 0 }
        );
        observe("Next", 253., true);
        if case == Replaced {
            assert!(fixture
                .peer
                .attachment
                .queue_core_relay(json!({"type":"core_relay_withdraw"})));
            assert!(fixture.peer.reap(&fixture.epochs).is_err());
            assert!(state.lock().closed);
            return;
        }
        fixture.peer.reap(&fixture.epochs).unwrap();
        assert!(!state.lock().closed);
        assert!(fixture.peer.lease.is_none());
        let frames = drain(&mut fixture);
        assert_eq!(
            frames
                .iter()
                .map(|f| f["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["input_audio", "world_delta", "input_abort"]
        );
        assert_eq!(frames[1]["base"], prefix[0]["version"]);
        assert_eq!(frames[2]["utterance_id"], prefix[1]["utterance_id"]);
        tokio::time::sleep(Duration::from_millis(101)).await;
        fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
        let next = drain(&mut fixture);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0]["type"], "world_delta");
        assert_eq!(next[0]["base"], frames[1]["version"]);
        return;
    }
    // The first attempt to queue the completion Delta makes no progress.
    state.lock().queue_would_block = true;
    if case == Foreign {
        let frames = drain(&mut fixture);
        assert_eq!(
            frames
                .iter()
                .map(|f| f["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["input_audio", "utterance_end"]
        );
        // Ordinary publication remains active on the unselected connection.
        tokio::time::sleep(Duration::from_millis(101)).await;
        fixture.peer.refresh_core_relay(&fixture.admission).unwrap();
        let ordinary = drain(&mut fixture);
        assert_eq!(ordinary.len(), 1);
        assert_eq!(ordinary[0]["type"], "world_delta");
        assert_eq!(ordinary[0]["base"], prefix[0]["version"]);
        return;
    }
    if case == RemoteAbort {
        for _ in 0..2048 {
            fixture
                .peer
                .write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            if fixture.peer.attachment.outgoing_front().unwrap()["type"] == "utterance_end" {
                break;
            }
        }
        assert!(fixture.peer.socket.protected().unwrap().completion_tail());
        fixture
            .peer
            .apply_message(
                &fixture.handler,
                &json!({"type":"input_aborted","operation_id":OPERATION,
            "utterance_id":prefix[1]["utterance_id"],"reason":"provider_input_failed"}),
            )
            .unwrap();
        assert!(fixture.peer.attachment.outgoing_front().is_none());
        assert!(fixture.peer.lease.is_none());
        let socket = fixture.peer.socket.protected().unwrap();
        assert!(!socket.completion_tail());
        // The next completion must capture the updated value before any periodic tick.
        observe("Next", 252., true);
        samples.lock().wow.value = Some(false);
        let next = socket.prepare_input(false)().unwrap();
        assert!(!socket.completion_tail());
        assert!(next
            .iter()
            .filter(|f| f["type"] == "world_delta")
            .all(|f| f["rows"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r[0] != "wow" || r[2] != true)));
        assert!(next.iter().any(|f| f["type"] == "world_delta"
            && f["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == "radio.recipients" && row[2] == json!([["Next", "Jester"]]))));
        return;
    }
    if matches!(case, Withdraw | Retire) {
        fixture
            .peer
            .write_one(&fixture.handler, &fixture.admission)
            .unwrap();
        world.try_write().unwrap().withdraw_context(false);
        if case == Retire {
            // Retirement may also arrive in the event loop before the writer
            // resumes. A subsequent input must not inherit the frozen batch.
            assert!(fixture.peer.socket.protected().unwrap().completion_tail());
            fixture.peer.reap(&fixture.epochs).unwrap();
            assert!(!fixture.peer.socket.protected().unwrap().completion_tail());
        }
        let frames = drain(&mut fixture);
        assert!(frames.iter().all(|frame| frame["type"] != "utterance_end"));
        assert!(fixture.peer.lease.is_none());
        return;
    }
    // A contended completion must drain the verified cut already captured
    // by the blocked refresh, including both halves of a large replacement.
    let _busy = if case == Busy {
        let commit = fixture
            .peer
            .socket
            .protected()
            .unwrap()
            .prepare_input(false);
        let writing = world.try_write().unwrap();
        let held = writing.context.dispatch_fence.try_lock().unwrap();
        let result = publish_voice_write(
            &fixture.handler,
            &fixture.admission,
            fixture.peer.lease.as_ref(),
            commit,
        )
        .unwrap();
        assert_eq!(
            result.unwrap().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        drop(held);
        Some(writing)
    } else {
        tick.then(|| world.try_write().unwrap())
    };
    let frames = drain(&mut fixture);
    let types: Vec<_> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    let delta = if tick {
        assert_eq!(
            types,
            [
                "input_audio",
                "core_relay_observation_validity",
                "world_delta",
                "world_delta",
                "utterance_end"
            ]
        );
        assert_eq!(frames[2]["base"], prefix[0]["version"]);
        assert_eq!(frames[2]["deleted"].as_array().unwrap().len(), 256);
        assert_eq!(frames[3]["base"], frames[2]["version"]);
        &frames[3]
    } else {
        assert_eq!(types, ["input_audio", "world_delta", "utterance_end"]);
        assert_eq!(frames[1]["base"], prefix[0]["version"]);
        &frames[1]
    };
    let rows = delta["rows"].as_array().unwrap();
    for field in ["power", "wow"] {
        assert!(rows.iter().any(|row| row[0] == field && row[2] == true));
    }
    assert!(rows.iter().any(|row| row[0] == "radio.recipients"
        && row[1] == "1"
        && row[2] == json!([["Jester", "Jester"]])));
}

#[tokio::test]
async fn device_clock_and_verified_core_replace_independently_on_one_peer() {
    use crate::protected_rio_transport::verified_core_relay::{relay_fixture, FEATURE};
    let fixture = WriterFixture::connect().await;
    let mut peer = fixture.peer;
    let io = Arc::new(parking_lot::Mutex::new(IoState::default()));
    peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
        state: io.clone(),
        max_queue: usize::MAX,
        alpn: ProtectedRioAlpn::SharedConversation,
    }));
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let socket = peer.socket.protected().unwrap();
    socket.bind_local_core(Arc::new(move || relay_fixture("core", writes.clone())));
    use crate::protected_rio_transport::verified_core_relay::{
        ACTIVITY_FEATURE, NOTICE_FEATURE, RECORDS_FEATURE,
    };
    let hello = json!({"optional_features":[FEATURE, device_capabilities::FEATURE, ACTIVITY_FEATURE,
        kiki_desktop_contracts::activity::MODULE_FEATURE, NOTICE_FEATURE, RECORDS_FEATURE]});
    socket.negotiate_capabilities(&hello);
    socket.confirm_core_relay(&hello).unwrap();
    socket.accept_shared(&json!({"type":"status"})).unwrap();
    for kind in ["conversation_snapshot", "conversation_ready"] {
        socket
            .accept_shared(&json!({"type":kind,"conversation_id":OPERATION,"seq":"0"}))
            .unwrap();
    }
    let read = |peer: &mut Peer, frame: Value| {
        peer.apply(
            &fixture.handler,
            &fixture.admission,
            SocketStep::Read(Ok(frame)),
        )
        .unwrap();
    };
    let pop = |peer: &mut Peer| {
        for _ in 0..4 {
            peer.write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            if peer.attachment.outgoing_front().is_none() {
                break;
            }
        }
        let sent = std::mem::take(&mut io.lock().submitted);
        serde_json::from_slice::<Value>(&sent).unwrap()
    };
    peer.refresh_core_relay(&fixture.admission).unwrap();
    let core = pop(&mut peer);
    read(
        &mut peer,
        json!({"type":"core_relay_publish_reply","request_id":core["request_id"],"result":"ok","provider_id":"core","publication_id":"p1"}),
    );
    let accept = |peer: &mut Peer, publication: &Value, revision: &str| {
        read(
            peer,
            json!({"type":"capability_publish_reply","request_id":publication["request_id"],"result":"ok","provider_id":"device","publication_id":revision}),
        );
        let providers = if publication["capabilities"].as_array().unwrap().is_empty() {
            json!([])
        } else {
            json!([{"provider_id":"device","capabilities":publication["capabilities"]}])
        };
        read(
            peer,
            json!({"type":"capability_availability","conversation_id":OPERATION,"providers":providers}),
        );
    };
    let call = |revision: &str, id: &str| json!({"type":"capability_invoke","conversation_id":OPERATION,"provider_id":"device","publication_id":revision,"call_id":id,"read_only":true,"capability_id":"read_device_clock","arguments":{}});
    peer.refresh_device_clock().unwrap();
    let first = pop(&mut peer);
    accept(&mut peer, &first, "d1");
    read(&mut peer, call("d1", "1"));
    assert_eq!(pop(&mut peer)["result"], "executed");
    io.lock().clock_offset = 3600;
    peer.refresh_device_clock().unwrap();
    let edit = pop(&mut peer);
    assert_ne!(edit["context"], first["context"]);
    io.lock().clock_unavailable = true;
    read(&mut peer, call("d1", "2"));
    assert_eq!(pop(&mut peer)["result"], "rejected");
    accept(&mut peer, &edit, "d2");
    peer.refresh_device_clock().unwrap();
    let empty = pop(&mut peer);
    assert_eq!(empty["capabilities"], json!([]));
    accept(&mut peer, &empty, "d3");
    let core_call = json!({"type":"core_relay_invoke","conversation_id":OPERATION,"provider_id":"core","publication_id":"p1","call_id":"1","read_only":true,"capability_id":"flight_state","arguments":{}});
    read(&mut peer, core_call);
    assert_eq!(pop(&mut peer)["result"], "executed");
    io.lock().clock_unavailable = false;
    peer.refresh_device_clock().unwrap();
    let restored = pop(&mut peer);
    accept(&mut peer, &restored, "d4");
    peer.socket.protected().unwrap().retire_runtime();
    peer.refresh_core_relay(&fixture.admission).unwrap();
    assert_eq!(pop(&mut peer)["type"], "core_relay_withdraw");
    read(&mut peer, call("d4", "3"));
    let result = pop(&mut peer);
    assert_eq!(result["result"], "executed");
    assert!(result["output"]["local_time"]
        .as_str()
        .unwrap()
        .ends_with("+01:00"));
}

#[tokio::test]
async fn general_requests_survive_voice_changes_once_on_the_same_connection() {
    use kiki_desktop_contracts::general_settings::{GET, PUT};
    for kind in [PUT, GET] {
        let mut fixture = WriterFixture::connect().await;
        let attachment = &mut fixture.peer.attachment;
        let sink = fixture.peer.sink.as_ref();
        let id = attachment.reserve_capability_request().unwrap();
        let mut frame = json!({"type":kind, "request_id":id});
        if kind == PUT {
            frame["expected_revision"] = json!(OPERATION);
            frame["settings"] =
                json!({"user_profile":"A","ai_persona":"B","response_detail":"brief"});
        }
        attachment.queue_activity(frame.clone());
        attachment.demote_shared_voice(sink);
        assert_eq!(attachment.outgoing_front(), Some(&frame));
        attachment.status(Some(OPERATION.into()), None);
        attachment.shared_conversation_restarted(sink);
        attachment.retire_runtime_media(sink);
        assert_eq!(attachment.outgoing_front(), Some(&frame));
        attachment.acknowledge_write();
        assert!(attachment.outgoing_front().is_none());
    }
}

#[tokio::test]
async fn device_frames_survive_media_reset_and_drain_with_bounded_queue() {
    let mut fixture = WriterFixture::connect().await;
    let attachment = &mut fixture.peer.attachment;
    let publish =
        json!({"type":"capability_publish_v2","request_id":5,"capabilities":[],"context":{}});
    let result = json!({"type":"capability_result","result":"rejected"});
    for _ in 0..8 {
        assert!(attachment.queue_device_frame(publish.clone()));
        assert!(attachment.queue_device_frame(result.clone()));
    }
    assert!(!attachment.queue_device_frame(result.clone()));
    attachment.status(Some(OPERATION.into()), None);
    attachment.demote_shared_voice(fixture.peer.sink.as_ref());
    attachment.retire_runtime_media(fixture.peer.sink.as_ref());
    for _ in 0..8 {
        for expected in [&publish, &result] {
            assert_eq!(attachment.outgoing_front(), Some(expected));
            attachment.acknowledge_write();
        }
    }
    assert!(attachment.outgoing_front().is_none());
    let oversized = json!({"type":"capability_publish_v2","context":{"device":"x".repeat(65536)},"capabilities":[]});
    assert!(Framed::encode_line(&oversized).is_err());
}

#[tokio::test]
async fn application_reuses_only_the_attachment_with_a_settled_core() {
    use crate::protected_rio_transport::verified_core_relay::{relay_fixture, FEATURE};
    use std::sync::atomic::{AtomicUsize, Ordering};

    for fault in [
        None,
        Some("pending_media_withdrawal"),
        Some("lost_receipt"),
        Some("partial_frame"),
    ] {
        let fixture = WriterFixture::connect().await;
        let mut peer = fixture.peer;
        let io = Arc::new(parking_lot::Mutex::new(IoState::default()));
        peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
            state: io.clone(),
            max_queue: usize::MAX,
            alpn: ProtectedRioAlpn::SharedConversation,
        }));
        let original = Arc::new(AtomicUsize::new(0));
        let replacement = Arc::new(AtomicUsize::new(0));
        let source: CoreRelaySource = Arc::new({
            let writes = original.clone();
            move || relay_fixture("original", writes.clone())
        });
        let socket = peer.socket.protected().unwrap();
        socket.bind_local_core(source);
        use crate::protected_rio_transport::verified_core_relay::{
            ACTIVITY_FEATURE, NOTICE_FEATURE, RECORDS_FEATURE,
        };
        let hello = json!({"optional_features":[FEATURE, voice_handoff::FEATURE, ACTIVITY_FEATURE,
            kiki_desktop_contracts::activity::MODULE_FEATURE, NOTICE_FEATURE, RECORDS_FEATURE]});
        socket.negotiate_capabilities(&hello);
        socket.confirm_core_relay(&hello).unwrap();
        socket.accept_shared(&json!({"type":"status"})).unwrap();
        for kind in ["conversation_snapshot", "conversation_ready"] {
            socket
                .accept_shared(&json!({"type":kind,"conversation_id":OPERATION,"seq":"0"}))
                .unwrap();
        }
        let original_request = peer.attachment.reserve_capability_request().unwrap();
        socket
            .refresh_core_relay(true, || Some(original_request))
            .unwrap()
            .unwrap();
        let publish_receipt = json!({"type":"core_relay_publish_reply","request_id":original_request,
            "result":"ok","provider_id":"provider","publication_id":"p1"});
        let closed_admission = DesktopAdmission::default();
        closed_admission.close();
        peer.accept_core_relay(&closed_admission, &publish_receipt)
            .unwrap();

        let invoke = |publication, call_id| {
            json!({"type":"core_relay_invoke","conversation_id":OPERATION,
            "provider_id":"provider","publication_id":publication,"call_id":call_id,"capability_id":"flight_state",
            "read_only":true,"arguments":{}})
        };
        let retired_invoke = peer.accept_core_relay(&closed_admission, &invoke("p1", "1"));
        assert_eq!(
            retired_invoke.unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(original.load(Ordering::SeqCst), 0);
        let completed = peer
            .socket
            .protected()
            .unwrap()
            .receive_core_relay(&invoke("p1", "1"))
            .unwrap()
            .unwrap();
        assert_eq!(completed["result"], "executed");
        peer.queue_core_relay(Some(completed)).unwrap();
        let delayed = invoke("p1", "2");
        let mut next_request = original_request + 1;
        if fault == Some("pending_media_withdrawal") {
            peer.socket.protected().unwrap().observe_only();
            peer.withdraw_voice_readiness().unwrap();
            next_request += 1;
        }
        let media = json!({"type":"reply","request_id":next_request,"result":"ok",
            "operation_id":null,"reason":"media_updated"});
        let receipt = json!({"type":"core_relay_withdraw_reply","request_id":next_request+1,
            "result":"settled","provider_id":"provider","publication_id":"p1"});
        match fault {
            Some("partial_frame") => {
                io.lock().next_queue_limit = Some(7);
                let mut frame =
                    ProtectedRioFrame::new(Framed::encode_line(&invoke("p1", "3")).unwrap());
                peer.socket
                    .protected()
                    .unwrap()
                    .try_step(&mut frame)
                    .unwrap();
                assert!(frame.started());
                peer.protected_write = Some((invoke("p1", "3"), frame));
            }
            Some("lost_receipt") => {
                io.lock().received = io::Cursor::new(
                    [&media, &delayed]
                        .iter()
                        .flat_map(|frame| Framed::encode_line(frame).unwrap())
                        .collect(),
                );
            }
            _ => {
                io.lock().received = io::Cursor::new(
                    [&media, &delayed, &receipt]
                        .iter()
                        .flat_map(|frame| Framed::encode_line(frame).unwrap())
                        .collect(),
                );
            }
        }
        let owner = ProtectedAttachmentOwner::default();
        owner.prepare_restart();
        owner.return_attachment(peer).await;
        let attached = owner.take().await;
        if matches!(fault, Some("lost_receipt" | "partial_frame")) {
            assert!(attached.is_none());
            assert!(io.lock().closed);
            assert_eq!(original.load(Ordering::SeqCst), 1);
            continue;
        }
        let mut peer = attached.unwrap();
        let submitted: Vec<Value> = io
            .lock()
            .submitted
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(submitted[0]["result"], "executed");
        assert_eq!(submitted[1]["type"], "media_ready");
        assert_eq!(submitted[1]["ready"], false);
        assert_eq!(submitted[2]["type"], "core_relay_withdraw");
        assert_eq!(submitted[3]["result"], "rejected");
        assert!(peer.socket.observes_only());
        let socket = peer.socket.protected().unwrap();
        let source: CoreRelaySource = Arc::new({
            let writes = replacement.clone();
            move || relay_fixture("replacement", writes.clone())
        });
        socket.resume_runtime(Some(&source)).unwrap();
        let request = peer.attachment.reserve_capability_request().unwrap();
        let publish = socket
            .refresh_core_relay(true, || Some(request))
            .unwrap()
            .unwrap();
        assert_eq!(publish["previous_publication_id"], "p1");
        assert_eq!(publish["source_instance_id"], "replacement");
        socket
            .receive_core_relay(
                &json!({"type":"core_relay_publish_reply","request_id":request,
            "result":"ok","provider_id":"provider","publication_id":"p2"}),
            )
            .unwrap();
        assert_eq!(
            socket.receive_core_relay(&delayed).unwrap().unwrap()["result"],
            "rejected"
        );
        assert_eq!(
            socket
                .receive_core_relay(&invoke("p2", "3"))
                .unwrap()
                .unwrap()["result"],
            "executed"
        );
        assert_eq!(original.load(Ordering::SeqCst), 1);
        assert_eq!(replacement.load(Ordering::SeqCst), 1);

        let request = peer.attachment.reserve_capability_request().unwrap();
        io.lock().received = io::Cursor::new(Framed::encode_line(&json!({"type":"core_relay_withdraw_reply",
            "request_id":request+1,"result":"settled","provider_id":"provider","publication_id":"p2"})).unwrap());
        owner.prepare_restart();
        owner.return_attachment(peer).await;
        assert!(!io.lock().closed);
        owner.close();
        timeout(WAIT, async {
            while !io.lock().closed {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(owner.take().await.is_none());
    }
}

#[tokio::test]
async fn protected_shared_playback_requires_status_after_media_admission() {
    const ID: &str = "0123456789abcdef0123456789abcdef";
    let status = json!({"type":"status","provider":"ready","core":"not_applicable",
        "operation_id":OPERATION,"input_active":false,"output_active":true,
        "next_utterance_id":1,"reason":"connected","mode":"general"});
    let audio = |id| {
        json!({"type":"output_audio","operation_id":OPERATION,
        "output_id":id,"start_sample":0,"samples":vec![100; 64]})
    };
    let mut observed = Vec::new();
    for during_catchup in [true, false] {
        let mut frames = vec![
            json!({"type":"hello_reply","request_id":1,"version":4,"result":"ok",
                "mode":"general","reason":"version_accepted"}),
            status.clone(),
            json!({"type":"conversation_snapshot","conversation_id":ID,"seq":"0",
                "state":{"operation_id":OPERATION,"activity":null},"history_truncated":false}),
        ];
        if during_catchup {
            frames.push(audio(1));
        }
        frames.push(json!({"type":"conversation_ready","conversation_id":ID,"seq":"0"}));
        if !during_catchup {
            frames.push(audio(1));
        }
        frames.push(json!({"type":"reply","request_id":2,"result":"ok",
            "operation_id":OPERATION,"reason":"media_updated"}));
        // An ACK and pre-admission status are not enough. A fresh status
        // must arrive before live audio can recover the operation.
        frames.push(audio(2));
        frames.push(status.clone());
        frames.push(audio(3));

        let received = frames
            .iter()
            .flat_map(|f| Framed::encode_line(f).unwrap())
            .collect();
        let state = Arc::new(parking_lot::Mutex::new(IoState {
            received: io::Cursor::new(received),
            ..IoState::default()
        }));
        let connect: ProtectedRioConnector = Arc::new(move |_| {
            let socket: crate::protected_rio_transport::ProtectedRioStream = Box::new(TlsFixture {
                state: state.clone(),
                max_queue: usize::MAX,
                alpn: ProtectedRioAlpn::SharedConversation,
            });
            Box::pin(async move { Ok(socket) })
        });
        let fixture = WriterFixture::connect().await;
        let admission = Arc::new(DesktopAdmission::default());
        let stream = connect(ProtectedRioConnectAdmission::new(admission.clone()))
            .await
            .unwrap();
        let mut peer = Peer::negotiate(
            PeerSocket::new_protected(stream),
            None,
            Some(admission),
            fixture.peer.sink.clone(),
            1,
            &mut HandshakeStage::HelloWrite,
        )
        .await
        .unwrap();
        let before_status = peer.attachment.operation().is_some() || peer.sink.pending() != 0;
        let before_status_audio = peer.socket.read().await.unwrap();
        peer.apply_message(&fixture.handler, &before_status_audio)
            .unwrap();
        let played_without_status = peer.sink.pending() != 0;
        let live_status = peer.socket.read().await.unwrap();
        peer.apply_message(&fixture.handler, &live_status).unwrap();
        let live_audio = peer.socket.read().await.unwrap();
        peer.apply_message(&fixture.handler, &live_audio).unwrap();
        let played_after_status =
            peer.attachment.operation() == Some(OPERATION) && peer.sink.pending() > 0;
        observed.push((
            during_catchup,
            before_status,
            played_without_status,
            played_after_status,
        ));
    }
    assert_eq!(
        observed,
        [(true, false, false, true), (false, false, false, true)]
    );
}

#[tokio::test]
async fn protected_voice_selection_checks_local_media_and_cancels_on_restart() {
    use crate::audio::{AudioAdmission, NativeStream};

    const NEXT: &str = "11111111111111111111111111111111";
    struct LiveInput;
    impl NativeStream for LiveInput {}

    for interruption in [
        "input before select",
        "no playback permit",
        "producer before select write",
        "route before select write",
        "route after partial select",
        "route after would block",
        "input before reply",
        "route before write",
        "route before ack",
        "cancel queued readiness",
        "cancel partial readiness",
        "cancel submitted readiness",
        "cancel submitted readiness before restart",
        "cancel while readiness ack arrives",
        "restart before write",
        "restart after write",
    ] {
        let mut fixture = WriterFixture::connect().await;
        let would_block = interruption == "route after would block";
        let state = Arc::new(parking_lot::Mutex::new(IoState {
            queue_would_block: would_block,
            ..IoState::default()
        }));
        let partial_select = interruption == "route after partial select";
        let control = ConversationRestart::default();
        let mut socket = ProtectedFramed::new(Box::new(TlsFixture {
            state: state.clone(),
            max_queue: if partial_select { 17 } else { usize::MAX },
            alpn: ProtectedRioAlpn::SharedConversation,
        }));
        socket.negotiate_capabilities(&json!({"optional_features":[voice_handoff::FEATURE]}));
        socket.enable_restart(control.clone());
        for kind in ["status", "conversation_snapshot", "conversation_ready"] {
            socket
                .accept_shared(&json!({
                    "type": kind, "conversation_id": OPERATION, "seq": "0"
                }))
                .unwrap();
        }
        socket
            .accept_shared(&json!({"type":voice_handoff::STATE,
                "conversation_id":OPERATION, "voice_revision":"1", "role":"observer"
            }))
            .unwrap();

        let audio_admission = Arc::new(DesktopAdmission::default());
        let capture = Arc::new(AudioCapture::with_admission(AudioAdmission::Desktop(
            audio_admission.clone(),
        )));
        let (epochs, _packets) = capture.install_direct_input().unwrap();
        if interruption == "input before select" {
            assert!(audio_admission.close());
        } else {
            capture.start_with_test_stream(|| LiveInput).unwrap();
        }
        let peer = &mut fixture.peer;
        let (_output, writer) = crate::audio::AudioMixer::new_test(24_000);
        let mixer = Arc::new(MixerHandle::new(writer));
        peer.sink = mixer.estimated_sink();
        let result = control.select_voice().unwrap();
        socket.select_voice(
            control.receive().await.unwrap(),
            |conversation, revision| {
                let media = VoiceMediaPreparation::prepare(
                    capture.clone(),
                    epochs.clone(),
                    peer.sink.as_ref(),
                    (interruption != "no playback permit").then(|| mixer.clone()),
                )?;
                let id = peer
                    .attachment
                    .queue_voice_selection(conversation, revision)
                    .unwrap();
                peer.voice_media = Some(media);
                Ok(id)
            },
        );
        if matches!(interruption, "input before select" | "no playback permit") {
            assert!(result.await.is_err());
            assert!(peer.attachment.outgoing_front().is_none());
            continue;
        }

        peer.socket = PeerSocket::Protected(Box::new(socket));
        let replace_output = || {
            let (output, writer) = crate::audio::AudioMixer::new_test(24_000);
            mixer.swap_state(writer);
            output
        };
        if partial_select
            || would_block
            || matches!(
                interruption,
                "route before select write" | "producer before select write"
            )
        {
            if partial_select || would_block {
                peer.write_one(&fixture.handler, &fixture.admission)
                    .unwrap();
                assert_eq!(
                    state.lock().pending.len(),
                    if partial_select { 17 } else { 0 }
                );
            }
            let _output = if interruption == "producer before select write" {
                let producer = epochs.current_producer().unwrap();
                capture.start_with_test_stream(|| LiveInput).unwrap();
                assert_ne!(epochs.current_producer(), Some(producer));
                None
            } else {
                Some(replace_output())
            };
            let write = peer.write_one(&fixture.handler, &fixture.admission);
            assert_eq!(write.is_err(), partial_select);
            assert!(result.await.is_err());
            assert!(peer.socket.observes_only());
            assert!(peer.attachment.outgoing_front().is_none());
            assert!(
                capture.is_running(),
                "the pre-existing stream is not owned by the attempt"
            );
            let io = state.lock();
            assert!(io.submitted.is_empty());
            assert!(io.pending.is_empty());
            assert_eq!(io.closed, partial_select);
            continue;
        }
        let submit = |peer: &mut Peer| {
            let frame = Framed::encode_line(peer.attachment.outgoing_front().unwrap()).unwrap();
            let submitted = state.lock().submitted.len();
            // The first write queues plaintext and the second flushes TLS.
            peer.write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            peer.write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            assert!(peer.attachment.outgoing_front().is_none());
            let io = state.lock();
            assert_eq!(&io.submitted[submitted..], frame.as_slice());
            assert!(io.pending.is_empty());
        };
        let selection = peer.attachment.outgoing_front().unwrap()["request_id"].clone();
        submit(peer);
        peer.apply_message(
            &fixture.handler,
            &json!({"type":voice_handoff::STATE,
                "conversation_id":OPERATION, "voice_revision":"2", "role":"owner"
            }),
        )
        .unwrap();
        if interruption == "input before reply" {
            assert!(capture.stop_confirmed());
        }
        peer.apply_message(&fixture.handler, &json!({"type":voice_handoff::REPLY,
            "request_id":selection, "result":"ok", "conversation_id":OPERATION, "voice_revision":"2"
        })).unwrap();
        assert!(peer.socket.observes_only());
        assert!(!peer.accepts_epoch(1));
        if interruption == "input before reply" {
            assert!(result.await.is_err());
            assert!(peer.attachment.outgoing_front().is_none());
            continue;
        }

        let readiness = peer.attachment.outgoing_front().unwrap()["request_id"].clone();
        if interruption.starts_with("cancel") {
            let partial = interruption == "cancel partial readiness";
            let ack_before_reap = interruption == "cancel while readiness ack arrives";
            let restart_after_cancel = interruption == "cancel submitted readiness before restart";
            let submitted = ack_before_reap
                || restart_after_cancel
                || interruption == "cancel submitted readiness";
            let reply = |id: &Value| {
                json!({"type":"reply", "request_id":id, "result":"ok",
                    "operation_id":null, "reason":"media_updated"})
            };
            if partial {
                state.lock().next_queue_limit = Some(17);
                peer.write_one(&fixture.handler, &fixture.admission)
                    .unwrap();
                assert_eq!(state.lock().pending.len(), 17);
            } else if submitted {
                submit(peer);
            }
            let written = state.lock().submitted.len();
            drop(result);
            if ack_before_reap {
                peer.apply_message(&fixture.handler, &reply(&readiness))
                    .unwrap();
            }
            let reaped = peer.reap(&epochs);
            assert_eq!(reaped.is_err(), partial);
            assert!(
                peer.voice_media.is_none(),
                "cancelled attempt retained its capture preparation"
            );
            assert!(peer
                .socket
                .protected()
                .unwrap()
                .voice_admission_id()
                .is_none());
            assert!(peer.socket.observes_only());
            assert!(!peer.accepts_epoch(1));
            assert!(
                capture.is_running(),
                "the cancelled attempt did not own the existing producer"
            );
            assert_eq!(state.lock().closed, partial);
            assert!(state.lock().pending.is_empty());
            assert_eq!(state.lock().submitted.len(), written);
            if partial {
                assert!(peer.attachment.outgoing_front().is_none());
                continue;
            }
            peer.reap(&epochs).unwrap();
            if !ack_before_reap && submitted {
                peer.apply_message(&fixture.handler, &reply(&readiness))
                    .unwrap();
                assert!(
                    peer.socket.observes_only(),
                    "a late success opened cancelled readiness"
                );
            }
            let conversation = if restart_after_cancel {
                let withdrawal = peer.attachment.outgoing_front().unwrap().clone();
                peer.apply_message(
                    &fixture.handler,
                    &json!({"type":"conversation_event",
                        "conversation_id":NEXT, "seq":"1", "event":{"type":"restarted",
                        "state":{"operation_id":null,"activity":null}}
                    }),
                )
                .unwrap();
                peer.apply_message(
                    &fixture.handler,
                    &json!({"type":voice_handoff::STATE,
                        "conversation_id":NEXT, "voice_revision":"2", "role":"owner"
                    }),
                )
                .unwrap();
                assert_eq!(peer.attachment.outgoing_front(), Some(&withdrawal));
                NEXT
            } else {
                OPERATION
            };
            if submitted {
                let withdrawal = peer.attachment.outgoing_front().unwrap();
                assert_eq!(withdrawal["type"], "media_ready");
                assert_eq!(withdrawal["ready"], false);
                submit(peer);
            } else {
                assert!(peer.attachment.outgoing_front().is_none());
            }
            let retry = control.select_voice().unwrap();
            peer.socket.protected().unwrap().select_voice(
                control.receive().await.unwrap(),
                |conversation, revision| {
                    let media = VoiceMediaPreparation::prepare(
                        capture.clone(),
                        epochs.clone(),
                        peer.sink.as_ref(),
                        Some(mixer.clone()),
                    )?;
                    let id = peer
                        .attachment
                        .queue_voice_selection(conversation, revision)
                        .unwrap();
                    peer.voice_media = Some(media);
                    Ok(id)
                },
            );
            let retry_selection = peer.attachment.outgoing_front().unwrap()["request_id"].clone();
            submit(peer);
            peer.apply_message(&fixture.handler, &json!({"type":voice_handoff::REPLY,
                "request_id":retry_selection, "result":"ok", "conversation_id":conversation, "voice_revision":"2"
            })).unwrap();
            let retry_readiness = peer.attachment.outgoing_front().unwrap()["request_id"].clone();
            assert_ne!(retry_readiness, readiness);
            submit(peer);
            peer.apply_message(&fixture.handler, &reply(&retry_readiness))
                .unwrap();
            assert!(retry.await.is_ok());
            assert!(!peer.socket.observes_only());
            continue;
        }
        if interruption == "route before write" {
            let _mixer = replace_output();
            peer.write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            assert!(result.await.is_err());
            assert!(peer.attachment.outgoing_front().is_none());
            let io = state.lock();
            assert!(!String::from_utf8_lossy(&io.submitted).contains("media_ready"));
            continue;
        }
        let submitted = interruption != "restart before write";
        if submitted {
            submit(peer);
        }
        let _replacement = if interruption == "route before ack" {
            Some(replace_output())
        } else {
            peer.apply_message(
                &fixture.handler,
                &json!({"type":"conversation_event",
                    "conversation_id":NEXT, "seq":"1", "event":{"type":"restarted",
                    "state":{"operation_id":null,"activity":null}}
                }),
            )
            .unwrap();
            assert!(peer
                .socket
                .protected()
                .unwrap()
                .voice_admission_id()
                .is_none());
            None
        };
        peer.apply_message(
            &fixture.handler,
            &json!({"type":"reply", "request_id":readiness,
                "result":"ok", "operation_id":null, "reason":"media_updated"
            }),
        )
        .unwrap();
        assert!(result.await.is_err());
        assert!(peer.socket.observes_only());
        let compensation = peer.attachment.outgoing_front();
        if submitted {
            assert_eq!(compensation.unwrap()["type"], "media_ready");
            assert_eq!(compensation.unwrap()["ready"], false);
        } else {
            assert!(compensation.is_none());
        }
        if interruption.starts_with("restart") {
            peer.apply_message(
                &fixture.handler,
                &json!({"type":voice_handoff::STATE, "conversation_id":NEXT,
                    "voice_revision":"2", "role":"owner"}),
            )
            .unwrap();
            let retry = control.select_voice().unwrap();
            let socket = peer.socket.protected().unwrap();
            socket.select_voice(
                control.receive().await.unwrap(),
                |conversation, revision| {
                    assert_eq!((conversation, revision), (NEXT, 2));
                    Err(io::Error::other("test ends before the fresh media probe"))
                },
            );
            assert_eq!(
                retry.await.unwrap_err().to_string(),
                "test ends before the fresh media probe"
            );
        }
    }
}

#[tokio::test]
async fn writer_finishes_committed_interruption_line_before_reading_output_abort() {
    for aborted_output in [1, 9] {
        let mut fixture = WriterFixture::connect().await;
        let peer = &mut fixture.peer;
        let audio = json!({"type":"output_audio","operation_id":OPERATION,"output_id":1,
        "start_sample":0,"samples":[321]});
        peer.attachment
            .receive(peer.sink.as_ref(), 1, &audio)
            .unwrap();
        let press = fixture.queue_press().await;
        let peer = &mut fixture.peer;
        peer.attachment.interrupt_output(peer.sink.as_ref());
        let start = peer.attachment.outgoing_front().unwrap().clone();
        assert_eq!(start["interruption"]["output_id"], 1);
        let expected = Framed::encode_line(&start).unwrap();
        let mut submitted = fixture.send_prefix("utterance_start", 1).await;

        let abort = json!({"type":"output_abort","operation_id":OPERATION,
        "output_id":aborted_output,"reason":"cancelled"});
        fixture
            .receiver
            .get_mut()
            .write_all(&Framed::encode_line(&abort).unwrap())
            .await
            .unwrap();
        assert!(matches!(
            timeout(WAIT, Peer::next(Some(&mut fixture.peer)))
                .await
                .unwrap(),
            SocketStep::Write(Ok(()))
        ));
        fixture.flush().await;
        timeout(WAIT, fixture.receiver.read_until(b'\n', &mut submitted))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(submitted, expected);

        let peer = &mut fixture.peer;
        let abort = timeout(WAIT, peer.socket.read()).await.unwrap().unwrap();
        peer.attachment
            .receive(peer.sink.as_ref(), 1, &abort)
            .unwrap();
        assert_eq!(peer.attachment.pending_identity().unwrap().1, 1);
        fixture.force_release(&press).await;
        fixture.peer.reap(&fixture.epochs).unwrap();
        let busy = json!({"type":"reply","request_id":start["request_id"],"result":"busy",
        "operation_id":OPERATION,"reason":"media_active"});
        fixture
            .peer
            .attachment
            .receive(fixture.peer.sink.as_ref(), 1, &busy)
            .unwrap();
        fixture.queue_press().await;
        fixture.flush().await;
        let next = fixture.read_frame().await;
        assert_eq!(next["utterance_id"], 2);
        assert_eq!(next["interruption"], json!({"kind":"none"}));
    }
}

#[tokio::test]
async fn writer_preserves_a_busy_radio_prefix_and_closes_only_on_withdrawal() {
    use kiki_api::world_model::{RadioTxSlot, WorldModel};

    for withdraw in [false, true] {
        let mut fixture = WriterFixture::connect().await;
        let mut world = WorldModel::default();
        world.update_from_vaicom(&crate::ptt::event_loop::test_support::jester_radio_snapshot(1));
        let radio = world
            .committed_radio_reader()
            .get(RadioTxSlot::Tx1)
            .unwrap();
        fixture
            .queue_press_with_context(json!({"recipient_class":"Jester"}))
            .await;
        fixture.peer.lease.as_mut().unwrap().radio = Some(radio);
        let original =
            Framed::encode_line(fixture.peer.attachment.outgoing_front().unwrap()).unwrap();
        let mut observed = fixture.send_prefix("utterance_start", 1).await;
        {
            let _busy = world.context.dispatch_fence.lock().unwrap();
            fixture.peer.reap(&fixture.epochs).unwrap();
            fixture
                .peer
                .write_one(&fixture.handler, &fixture.admission)
                .unwrap();
            assert_eq!(
                fixture.peer.partial.as_ref().unwrap().offset,
                observed.len()
            );
            assert_eq!(
                fixture
                    .receiver
                    .get_ref()
                    .try_read(&mut [0])
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::WouldBlock
            );
        }

        if withdraw {
            world.withdraw_context(false);
            assert!(fixture.peer.reap(&fixture.epochs).is_err());
            fixture.peer.close();
            drop(fixture.peer);
            assert_eq!(
                timeout(WAIT, fixture.receiver.read(&mut [0]))
                    .await
                    .unwrap()
                    .unwrap(),
                0
            );
        } else {
            fixture.flush().await;
            timeout(WAIT, fixture.receiver.read_until(b'\n', &mut observed))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(observed, original);
            assert!(fixture.peer.lease.is_some());
        }
    }
}

#[tokio::test]
async fn end_closes_a_partial_playback_report_and_retains_the_exact_target() {
    let mut fixture = WriterFixture::connect().await;
    let peer = &mut fixture.peer;
    for frame in [
        json!({"type":"output_audio","operation_id":OPERATION,"output_id":1,
            "start_sample":0,"samples":[321]}),
        json!({"type":"output_done","operation_id":OPERATION,"output_id":1,"final_samples":1}),
    ] {
        peer.attachment
            .receive(peer.sink.as_ref(), 1, &frame)
            .unwrap();
    }
    let (fact, _) = peer.attachment.drain_ticket().unwrap();
    assert!(peer.attachment.complete_drain(peer.sink.as_ref(), &fact, 1));
    fixture.send_prefix("playback", 1).await;

    fixture.peer.end();
    assert!(fixture.peer.closed);
    assert_eq!(fixture.peer.unsettled_end.as_deref(), Some(OPERATION));
    drop(fixture.peer);
    assert_eq!(
        timeout(WAIT, fixture.receiver.read(&mut [0u8; 1]))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[test]
fn voice_status_child() {
    use std::io::Read;
    use tokio_tungstenite::tungstenite::{accept, Message};
    if std::env::var_os("KIKI_TEST_OWNED_VOICE_STATUS_CHILD").is_none() {
        return;
    }
    // The supervisor closes the lifetime pipe on retirement. A synthetic
    // child waiting on an open peer must still honor that notification.
    std::thread::spawn(|| match std::io::stdin().read(&mut [0]) {
        Ok(0) => std::process::exit(0),
        _ => std::process::exit(1),
    });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    println!(
        "Kiki Rio v4 listening on {}",
        listener.local_addr().unwrap()
    );
    let mut first_start = true;
    let status = |reason, operation: Option<&str>| {
        let mut frame = json!({"type":"status","mode":"dcs","core":"ready","reason":reason,
            "provider":if operation.is_some() {"ready"} else {"unavailable"},
            "operation_id":operation,"input_active":false,"output_active":false});
        if operation.is_some() {
            frame["next_utterance_id"] = json!(1);
        }
        frame
    };
    // The capture-retirement fixture verifies the launch and drops its TCP
    // socket before upgrade. Only count established Voice connections.
    let sessions = listener
        .incoming()
        .filter_map(|socket| accept(socket.unwrap()).ok());
    for (connection, mut socket) in sessions.enumerate() {
        'requests: while let Ok(Message::Text(line)) = socket.read() {
            let frame: Value = serde_json::from_str(&line).unwrap();
            let request = &frame["request_id"];
            let reply = |result, reason, operation| {
                json!({"type":"reply","request_id":request,"result":result,
                    "reason":reason,"operation_id":operation})
            };
            let responses = match frame["type"].as_str() {
                Some("hello") => vec![
                    json!({"type":"hello_reply","request_id":request,
                        "version":4,"mode":"dcs","result":"ok","reason":"version_accepted"}),
                    status("connected", (connection == 1).then_some(OPERATION)),
                ],
                Some("media_ready") if connection == 1 => vec![
                    status("provider_lost", None),
                    reply("ok", "media_ready", None),
                    status("media_updated", None),
                ],
                Some("media_ready") => vec![reply("ok", "media_ready", None)],
                Some("start") if std::mem::take(&mut first_start) => {
                    vec![reply("not_ready", "context_changed", None)]
                }
                Some("start") => vec![
                    reply("ok", "operation_started", Some(OPERATION)),
                    status("operation_started", Some(OPERATION)),
                ],
                Some("end") => vec![
                    reply("ok", "operation_ended", None),
                    status("operation_ended", None),
                ],
                Some("heartbeat") => vec![status("provider_lost", None)],
                _ => panic!("unexpected fixture command: {frame}"),
            };
            for response in responses {
                if socket.send(Message::Text(response.to_string())).is_err() {
                    break 'requests;
                }
            }
        }
    }
}

fn start_voice_status_child(manager: &crate::supervisor::ProcessManager) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "ptt::event_loop::direct::writer_tests::voice_status_child",
            "--nocapture",
        ])
        .env("KIKI_TEST_OWNED_VOICE_STATUS_CHILD", "1");
    manager.start_voice_test_fixture(command).unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn owned_tx4_capture_fences_retirement_during_native_build() {
    use crate::audio::capture::TaggedProducer;
    use crate::audio::{AudioAdmission, NativeStream};
    use crate::supervisor::ProcessManager;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::channel,
    };
    use std::thread;

    struct Stream {
        closing: std::sync::mpsc::Sender<()>,
        allow_drop: std::sync::mpsc::Receiver<()>,
    }
    // The production stream is Sync. Keep the synthetic release barrier Sync too.
    struct DelayedStream(parking_lot::Mutex<Stream>);
    impl NativeStream for DelayedStream {}
    impl Drop for DelayedStream {
        fn drop(&mut self) {
            let stream = self.0.get_mut();
            stream.closing.send(()).unwrap();
            stream.allow_drop.recv_timeout(WAIT).unwrap();
        }
    }

    struct LiveStream;
    impl NativeStream for LiveStream {}

    let directory = tempfile::tempdir().unwrap();
    let manager = ProcessManager::new(directory.path().into(), Default::default()).unwrap();
    let admission = Arc::new(DesktopAdmission::default());
    let capture = Arc::new(AudioCapture::with_admission(AudioAdmission::Desktop(
        admission.clone(),
    )));
    let (epochs, mut packets) = capture.install_direct_input().unwrap();
    epochs.desired.store(1, Ordering::Release);
    epochs.latest.store(1, Ordering::Release);
    let (callback_observer, mut callback_events) = TaggedProducer::new(8);
    callback_observer.set_epoch(1);
    assert!(capture.install_tagged_producer(Arc::new(callback_observer)));
    let launched = async || {
        start_voice_status_child(&manager);
        manager
            .connect_integration_foreground_rio()
            .await
            .unwrap()
            .into_parts()
    };

    let (_, _, launch) = launched().await;
    manager.stop_rio().unwrap();
    assert!(capture
        .start_owned_test_stream(
            &launch,
            |_, _| -> LiveStream { panic!("retired before admission: native build ran") },
            |_| panic!("retired before admission: native play ran"),
        )
        .is_err());
    assert!(packets.try_recv().is_err());

    let (old_socket, _, launch) = launched().await;
    let retired_launch = launch.clone();
    let old_socket = Framed::from_owned_stream(old_socket, retired_launch.clone());
    let (building, entered) = channel();
    let (resume, return_stream) = channel();
    let (closing, releasing) = channel();
    let (finish_drop, allow_drop) = channel();
    let (cleanup_started, cleanup_entered) = channel();
    let (cleaned, cleanup_result) = channel();
    let (retry_started, retry_entered) = channel();
    let (retry_built, retry_build_result) = channel();
    let (resume_retry, allow_retry) = channel();
    let (retry_done, retry_result) = channel();
    let play_called = AtomicBool::new(false);
    let old_play = &play_called;
    let current_capture = &capture;
    thread::scope(|scope| {
        let acquiring = scope.spawn(move || {
            current_capture.start_owned_test_stream(
                &launch,
                |mut callback, mut error| {
                    callback(&[0.5; 480]);
                    callback(&[0.5; 480]);
                    building.send(()).unwrap();
                    return_stream.recv_timeout(WAIT).unwrap();
                    callback(&[0.75; 480]);
                    error(cpal::StreamError::DeviceNotAvailable);
                    assert!(!current_capture.has_error());
                    DelayedStream(parking_lot::Mutex::new(Stream {
                        closing,
                        allow_drop,
                    }))
                },
                |_| {
                    old_play.store(true, Ordering::Release);
                    Ok(())
                },
            )
        });
        entered.recv_timeout(WAIT).unwrap();
        manager.stop_rio().unwrap();
        let (_, _, successor) =
            tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(launched()));
        scope.spawn(move || {
            cleanup_started.send(()).unwrap();
            cleaned.send(current_capture.stop_confirmed()).unwrap();
        });
        cleanup_entered.recv_timeout(WAIT).unwrap();
        assert_eq!(
            cleanup_result.recv_timeout(Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        resume.send(()).unwrap();
        releasing.recv_timeout(WAIT).unwrap();

        scope.spawn(move || {
            retry_started.send(()).unwrap();
            let result = current_capture.start_owned_test_stream(
                &successor,
                |_, _| {
                    retry_built.send(()).unwrap();
                    allow_retry.recv_timeout(WAIT).unwrap();
                    LiveStream
                },
                |_| Ok(()),
            );
            retry_done.send(result).unwrap();
        });
        retry_entered.recv_timeout(WAIT).unwrap();
        let cleanup_while_releasing = cleanup_result.recv_timeout(Duration::from_millis(50));
        let retry_while_releasing = retry_build_result.recv_timeout(Duration::from_millis(50));
        finish_drop.send(()).unwrap();
        resume_retry.send(()).unwrap();

        assert!(acquiring.join().unwrap().is_err());
        assert_eq!(
            cleanup_while_releasing,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        assert_eq!(
            retry_while_releasing,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
        assert!(cleanup_result.recv_timeout(WAIT).unwrap());
        assert!(retry_result.recv_timeout(WAIT).unwrap().is_ok());
    });
    assert!(capture.stop_confirmed());
    manager.stop_rio().unwrap();
    assert_eq!(
        old_socket
            .try_write(b"retired TX4 media")
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected
    );
    assert!(!play_called.load(Ordering::Acquire));
    assert!(callback_events.try_recv().is_err());
    assert!(!capture.is_running());
    assert_eq!(epochs.current_producer(), None);
    assert_eq!(capture.get_rms_level(), 0.0);
    while let Ok(packet) = packets.try_recv() {
        assert!(
            matches!(packet, Packet::Format { .. }),
            "retired PCM reached the queue"
        );
    }

    let (_, _, launch) = launched().await;
    let mut callback = None;
    capture
        .start_owned_test_stream(
            &launch,
            |samples, _| {
                callback = Some(samples);
                LiveStream
            },
            |_| Ok(()),
        )
        .unwrap();
    callback.as_mut().unwrap()(&[1.0; 480]);
    assert_eq!(capture.get_rms_level(), 1.0);
    assert!(callback_events.try_recv().is_ok());
    assert!(capture.is_running());

    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let input = DirectDesktopInput {
        attachment_owner: None,
        core_relay: None,
        protected: None,
        shared_restart: None,
        endpoint: None,
        managed: None,
        owned_foreground: None,
        epochs,
        packets,
        edges: mpsc::channel(1).1,
        sink: Arc::new(crate::audio::MixerHandle::new(writer)).estimated_sink(),
        voice_mixer: None,
        qualified_drain: None,
        admission,
        capture: capture.clone(),
        local_start: None,
        configuration: Arc::new(
            crate::configuration::ConfigurationOwner::open(directory.path()).unwrap(),
        ),
        fallback: None,
        lifecycle: None,
        controls: None,
    };
    assert_eq!(input.with_owned_capture(&retired_launch, 2, |_| true), None);
    assert_eq!(input.with_owned_capture(&launch, 3, |_| true), Some(true));
    assert!(capture.stop_confirmed());

    let error = capture
        .start_owned_test_stream(
            &launch,
            |_, mut error| {
                error(cpal::StreamError::DeviceNotAvailable);
                LiveStream
            },
            |_| panic!("native play ran after a startup error"),
        )
        .unwrap_err();
    assert!(error
        .to_string()
        .contains(&cpal::StreamError::DeviceNotAvailable.to_string()));
    assert!(!capture.has_error());
    assert!(!capture.is_running());
    manager.stop_rio().unwrap();
}

#[tokio::test]
#[ignore = "requires an isolated KIKI_DATA_DIR and explicitly staged native Go Rio"]
async fn supervised_shared_core_publication_rotates_on_socket_replacement() {
    use crate::configuration::ConfigurationOwner;
    use crate::runtime::dcs_attachment::OwnedDcsEvent;
    use crate::supervisor::{ProcessManager, RioPreferences};
    use kiki_desktop_contracts::rio_voice::RioProvider;
    use std::sync::atomic::{AtomicUsize, Ordering};

    timeout(Duration::from_secs(24), async {
        let profile = std::path::PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
        assert!(profile.is_dir());
        let binary = std::env::var_os("KIKI_TEST_OWNED_RIO_EXE").unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let dir = workspace.path().join("kiki-rio");
        std::fs::create_dir(&dir).unwrap();
        std::fs::copy(
            binary,
            ProcessManager::foreground_executable_beside(&dir.join("unused")),
        )
        .unwrap();
        assert!(
            !ProcessManager::foreground_executable_beside(&std::env::current_exe().unwrap())
                .exists()
        );
        let manager =
            Arc::new(ProcessManager::new(workspace.path().into(), Default::default()).unwrap());
        let issuer = Arc::new(crate::runtime::dcs_attachment::DcsAttachmentIssuer::default());
        let (events, mut voice_events) = mpsc::channel(8);
        issuer.set_event_sink(events);
        manager.set_integration_dcs_issuer(issuer);
        manager.set_core_ipc_token("inert-core-fixture-token".into());
        #[cfg(windows)]
        manager.select_integration_rio_path(crate::supervisor::IntegrationRioPath::Foreground);
        let configuration = ConfigurationOwner::fixture();
        configuration
            .replace_rio_preferences(
                &serde_json::to_vec(&RioPreferences {
                    provider: RioProvider::OpenAi,
                    openai_auth_path: Some(profile.join("absent-openai.json")),
                })
                .unwrap(),
            )
            .unwrap();
        manager.start_integration_rio(&configuration).unwrap();

        let writes = Arc::new(AtomicUsize::new(0));
        let source: CoreRelaySource = Arc::new({
            let writes = writes.clone();
            move || verified_core_relay::relay_fixture("fixture-core", writes.clone())
        });
        let admission = Arc::new(DesktopAdmission::default());
        let (_mixer, output) = crate::audio::AudioMixer::new_test(24_000);
        let sink = Arc::new(crate::audio::MixerHandle::new(output)).estimated_sink();
        let open = |generation| {
            dial_peer(
                DialTarget::Owned(manager.clone(), admission.clone(), Some(source.clone())),
                sink.clone(),
                generation,
            )
        };
        let connect = |result: PeerDial| {
            result.peer.unwrap_or_else(|| {
                panic!(
                    "supervised shared handshake: {:?}; {:?}",
                    result.diagnostic, result.failure
                )
            })
        };
        let mut first = connect(open(1).await);
        let instance = first.instance.clone();
        // Normal Start must wait for a selected publication. A refusal
        // leaves the socket ready for a fresh Start after publication.
        expect_start_result(&mut first, &admission, "context_changed").await;
        let (old, old_state) = publish(&mut first, &admission).await;
        expect_start_result(&mut first, &admission, "context_changed").await;
        let second = manager.connect_integration_foreground_rio().await;
        assert!(matches!(second, Err(error) if error.kind() == io::ErrorKind::AlreadyExists));
        let old_call = invocation(&old, &old_state, "1");
        first.accept_core_relay(&admission, &old_call).unwrap();
        let result = first.attachment.outgoing_front().unwrap();
        assert_eq!(result["result"], "executed");
        assert_eq!(result["provider_id"], old["provider_id"]);
        assert_eq!(result["publication_id"], old["publication_id"]);
        assert_eq!(result["call_id"], "1");
        first.attachment.acknowledge_write();

        first
            .socket
            .protected()
            .unwrap()
            .queue_supervised_activity(&mut first.attachment);
        let request = first.attachment.outgoing_front().unwrap();
        assert_eq!(request["target_core_ref"], old["core_ref"]);
        let id = request["request_id"].clone();
        first.flush_parked_control_with_deadline().await.unwrap();
        loop {
            let message = first.socket.read().await.unwrap();
            first.apply_parked_control(&message).await.unwrap();
            if message["type"] == "activity_reply" && message["request_id"] == id {
                assert_eq!(message["result"], "ok", "{message}");
                break;
            }
        }

        expect_start_result(&mut first, &admission, "openai_auth_required").await;

        // Supply inert ordered frames at the authenticated receive boundary.
        // The product child stays credential-free throughout this fixture.
        assert!(matches!(voice_events.try_recv().unwrap(), OwnedDcsEvent::Ready(_)));
        let handler = PttHandler::new();
        assert!(first.attachment.start_with_prompts(None));
        let id = first.attachment.outgoing_front().unwrap()["request_id"].clone();
        first.attachment.acknowledge_write();
        first.apply_message(&handler, &json!({
            "type":"reply","request_id":id,"operation_id":OPERATION,
            "result":"ok","reason":"operation_started"
        })).unwrap();
        first.attachment.status(Some(OPERATION.to_owned()), None);
        let (conversation, seq) = first.socket.protected().unwrap().shared_cursor().unwrap();
        let conversation = conversation.to_owned();
        let transcript = |offset: u64, operation: &str, speaker: &str| json!({
            "type":"conversation_event","seq":(seq + offset).to_string(),"conversation_id":conversation,
            "event":{"type":"transcript","operation_id":operation,"speaker":speaker,"final":true,"text":"inert fixture"}
        });
        let pilot = transcript(1u64, OPERATION, "pilot");
        let rio = transcript(2u64, OPERATION, "rio");
        for (frame, expected) in [(&pilot, "pilot"), (&rio, "kiki")] {
            first.apply(&handler, &admission, SocketStep::Read(Ok(frame.clone()))).unwrap();
            match voice_events.try_recv().unwrap() {
                OwnedDcsEvent::Transcript {speaker, text, is_final, ..} => {
                    assert_eq!(speaker, expected);
                    assert_eq!(text, "inert fixture");
                    assert!(is_final);
                }
                _ => panic!("expected a live Core transcript"),
            }
        }
        first.apply(&handler, &admission, SocketStep::Read(Ok(rio["event"].clone()))).unwrap();
        assert!(voice_events.try_recv().is_err());
        assert!(first.apply(&handler, &admission, SocketStep::Read(Ok(rio))).is_err());
        first.apply(&handler, &admission, SocketStep::Read(Ok(transcript(3u64, "123456789abcdef00123456789abcdef", "rio")))).unwrap();
        assert!(voice_events.try_recv().is_err());
        drop(first);

        let mut replacement = connect(open(2).await);
        assert_eq!(replacement.instance, instance);
        let (current, state) = publish(&mut replacement, &admission).await;
        assert!(state["selection"].is_null());
        assert_ne!(old["provider_id"], current["provider_id"]);
        assert_eq!(
            old["publication_id"], current["publication_id"],
            "publication IDs are scoped to the provider"
        );
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        replacement
            .accept_core_relay(&admission, &old_call)
            .unwrap();
        assert_eq!(
            replacement.attachment.outgoing_front().unwrap()["result"],
            "rejected"
        );
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        let current_call = invocation(&current, &state, "2");
        let launch = replacement.socket.retirement().unwrap();
        manager.stop_rio().unwrap();
        assert!(launch.while_active(|| Ok(())).is_err());
        assert!(replacement.socket.writable().await.is_err());
        assert!(replacement
            .accept_core_relay(&admission, &current_call)
            .is_err());
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    })
    .await
    .unwrap();

    async fn expect_start_result(peer: &mut Peer, admission: &DesktopAdmission, reason: &str) {
        assert!(peer.attachment.start_with_prompts(None));
        let id = peer.attachment.outgoing_front().unwrap()["request_id"].clone();
        peer.flush_parked_control_with_deadline().await.unwrap();
        let handler = PttHandler::new();
        loop {
            let message = peer.socket.read().await.unwrap();
            let is_reply = message["type"] == "reply" && message["request_id"] == id;
            let response_reason = message["reason"].clone();
            peer.apply_with_retry(&handler, admission, SocketStep::Read(Ok(message)))
                .await
                .unwrap();
            if is_reply {
                assert_eq!(response_reason, reason);
                break;
            }
        }
    }

    // A synthetic inert server invocation exercises the production receive
    // gate using the conversation and publication from the actual child.
    fn invocation(publication: &Value, state: &Value, call_id: &str) -> Value {
        json!({
            "type":"core_relay_invoke", "conversation_id":state["conversation_id"],
            "provider_id":publication["provider_id"], "publication_id":publication["publication_id"],
            "read_only":true, "capability_id":"flight_state", "arguments":{}, "call_id":call_id
        })
    }

    async fn publish(peer: &mut Peer, admission: &DesktopAdmission) -> (Value, Value) {
        let socket = peer.socket.protected().unwrap();
        assert!(socket.shared() && socket.offers_core_relay());
        // Only the local relay fixture can publish. The normal provider
        // configuration has an absent credential and no provider is opened.
        peer.refresh_core_relay(admission).unwrap();
        peer.flush_parked_control_with_deadline().await.unwrap();
        let mut reply = None;
        loop {
            let message = peer.socket.read().await.unwrap();
            if message["type"] == "core_relay_publish_reply" {
                assert_eq!(message["result"], "ok", "{message}");
                peer.accept_core_relay(admission, &message).unwrap();
                reply = Some(message);
            } else {
                peer.apply_parked_control(&message).await.unwrap();
                if message["type"] == "activity_state"
                    && message["cores"]
                        .as_array()
                        .is_some_and(|cores| cores.len() == 1)
                {
                    return (
                        reply.expect("publication reply before activity state"),
                        message,
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn verified_voice_status_clears_after_context_denial_end_and_provider_loss() {
    use crate::supervisor::{ProcessManager, RioVoiceState};

    struct ReportOnFailure<'a>(&'a ProcessManager);
    impl Drop for ReportOnFailure<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!(
                    "voice status fixture: parent={}, {}",
                    std::process::id(),
                    self.0.voice_test_child_observation()
                );
                eprintln!("voice status fixture cleanup: {:?}", self.0.stop_rio());
            }
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let manager =
        Arc::new(ProcessManager::new(directory.path().into(), Default::default()).unwrap());
    let _failure_report = ReportOnFailure(&manager);
    let start = || start_voice_status_child(&manager);
    start();
    let handler = PttHandler::new();
    let admission = DesktopAdmission::default();
    let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
    let sink = Arc::new(crate::audio::MixerHandle::new(writer)).estimated_sink();
    let open = |generation| {
        let dial = dial_peer(
            DialTarget::Owned(manager.clone(), Arc::new(DesktopAdmission::default()), None),
            sink.clone(),
            generation,
        );
        async move {
            let result = dial.await;
            result.peer.unwrap_or_else(|| {
                panic!(
                    "voice status fixture could not open generation {generation}: {:?}; {:?}",
                    result.diagnostic, result.failure
                )
            })
        }
    };
    // A launch-only check must not consume the first Voice session.
    drop(manager.connect_integration_foreground_rio().await.unwrap());
    let mut peer = open(1).await;

    async fn receive(peer: &mut Peer, handler: &PttHandler, admission: &DesktopAdmission) -> Value {
        // A WebSocket write stages the message before submitting it to the OS.
        timeout(WAIT, async {
            while peer.protected_write.is_some() {
                peer.socket.writable().await.unwrap();
                peer.apply(handler, admission, SocketStep::Write(Ok(())))
                    .unwrap();
            }
        })
        .await
        .expect("voice status fixture did not flush");
        let message = timeout(WAIT, peer.socket.read())
            .await
            .expect("next voice status fixture frame timed out")
            .expect("failed to read next voice status fixture frame");
        eprintln!(
            "voice status fixture frame: type={}, reason={}",
            message["type"], message["reason"]
        );
        peer.apply(handler, admission, SocketStep::Read(Ok(message.clone())))
            .unwrap();
        message
    }
    let state = || {
        manager.get_status()[0]
            .rio_voice
            .as_ref()
            .map(|status| status.state)
    };
    assert_eq!(state(), Some(RioVoiceState::Starting));
    assert!(peer.attachment.start_with_prompts(None));
    peer.apply(&handler, &admission, SocketStep::Write(Ok(())))
        .unwrap();
    assert_eq!(
        receive(&mut peer, &handler, &admission).await["reason"],
        "context_changed"
    );
    let after_denial = state();

    assert!(peer.attachment.start_with_prompts(None));
    peer.apply(&handler, &admission, SocketStep::Write(Ok(())))
        .unwrap();
    receive(&mut peer, &handler, &admission).await;
    receive(&mut peer, &handler, &admission).await;
    assert_eq!(state(), Some(RioVoiceState::Ready));
    peer.end();
    peer.apply(&handler, &admission, SocketStep::Write(Ok(())))
        .unwrap();
    receive(&mut peer, &handler, &admission).await;
    assert_eq!(
        receive(&mut peer, &handler, &admission).await["reason"],
        "operation_ended"
    );
    let after_end = state();

    assert!(peer.attachment.start_with_prompts(None));
    peer.apply(&handler, &admission, SocketStep::Write(Ok(())))
        .unwrap();
    receive(&mut peer, &handler, &admission).await;
    receive(&mut peer, &handler, &admission).await;
    assert_eq!(state(), Some(RioVoiceState::Ready));
    peer.socket
        .send_handshake(
            &json!({"type":"heartbeat","request_id":101}),
            Some(&admission),
        )
        .await
        .unwrap();
    let lost = receive(&mut peer, &handler, &admission).await;
    assert_eq!(lost["reason"], "provider_lost");
    let after_loss = state();

    assert!(peer.attachment.start_with_prompts(None));
    peer.apply(&handler, &admission, SocketStep::Write(Ok(())))
        .unwrap();
    receive(&mut peer, &handler, &admission).await;
    receive(&mut peer, &handler, &admission).await;
    assert_eq!(state(), Some(RioVoiceState::Ready));
    drop(peer);
    let mut peer = open(2).await;
    let after_handshake_loss = state();
    assert_eq!(
        receive(&mut peer, &handler, &admission).await["reason"],
        "media_updated"
    );
    assert_eq!(state(), Some(RioVoiceState::ProviderUnavailable));

    assert!(peer.attachment.start_with_prompts(None));
    peer.apply(&handler, &admission, SocketStep::Write(Ok(())))
        .unwrap();
    receive(&mut peer, &handler, &admission).await;
    receive(&mut peer, &handler, &admission).await;
    assert_eq!(state(), Some(RioVoiceState::Ready));
    drop(peer);
    let mut peer = open(3).await;
    let after_idle_reconnect = state();
    let original_launch = peer.instance.clone().unwrap();

    manager.stop_rio().unwrap();
    start();
    let error = peer
        .apply(&handler, &admission, SocketStep::Read(Ok(lost)))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotConnected);
    let replacement = manager.get_status()[0].rio_voice.clone().unwrap();
    assert_ne!(replacement.launch, original_launch);
    assert_eq!(replacement.state, RioVoiceState::Starting);
    manager.stop_rio().unwrap();
    assert_eq!(
        [
            after_denial,
            after_end,
            after_loss,
            after_handshake_loss,
            after_idle_reconnect
        ],
        [
            None,
            None,
            Some(RioVoiceState::ProviderUnavailable),
            Some(RioVoiceState::ProviderUnavailable),
            None
        ]
    );
}

impl WriterFixture {
    async fn prepare_radio_delivery(&mut self) -> kiki_api::world_model::WorldModel {
        use kiki_api::world_model::{RadioTxSlot, WorldModel};
        let mut world = WorldModel::default();
        world.update_from_vaicom(&crate::ptt::event_loop::test_support::jester_radio_snapshot(1));
        let radio = world
            .committed_radio_reader()
            .get(RadioTxSlot::Tx1)
            .unwrap();
        self.handler.on_joystick_button_down(&self.button).unwrap();
        let edge = self.edges.recv().await.unwrap();
        let press = Press {
            control: edge.control(),
            edge: edge.id,
            generation: 1,
            operation: OPERATION.into(),
            context: json!({"recipient_class":"Jester"}),
        };
        assert!(self
            .peer
            .offer_fallback(&self.epochs, press, &[5; 480], radio));
        world
    }

    async fn radio_delivery(&mut self) -> Value {
        let _world = self.prepare_radio_delivery().await;
        self.flush().await;
        let start = self.read_frame().await;
        assert_eq!(start["type"], "utterance_start");
        assert!(self.peer.attachment.outgoing_front().is_none());
        start
    }

    fn delivery_reply(&mut self, frame: &Value, result: &str, reason: &str) {
        self.peer
            .apply_message(
                &self.handler,
                &json!({"type":"reply","request_id":frame["request_id"],
            "result":result,"operation_id":OPERATION,"reason":reason}),
            )
            .unwrap();
    }
}

#[tokio::test]
async fn delivery_expiry_retires_audio_before_late_grant() {
    let mut f = WriterFixture::connect().await;
    let start = f.radio_delivery().await;
    let now = tokio::time::Instant::now() + Duration::from_secs(5);
    assert_eq!(f.peer.delivery_notice(now), Some(Notice::Failed));
    f.delivery_reply(&start, "ok", "input_admitted");
    f.flush().await;
    assert_eq!(f.read_frame().await["type"], "input_abort");
    assert!(f.peer.attachment.outgoing_front().is_none());
    assert_eq!(f.peer.delivery_notice(now), None);
}

#[tokio::test]
async fn delivery_disconnect_and_rejections_warn_once() {
    use crate::audio::{SfxBank, SfxId};
    use kiki_core::contracts::OverlayPayload;
    use tokio::time::Instant;
    let (ctx, mut handles) = crate::ptt::event_loop::test_support::make_test_context();
    let bank = SfxBank::load(&crate::audio::resolve_sfx_dir(), 48_000).unwrap();
    let frames = bank.get(SfxId::EarconWarning).unwrap().len();
    *ctx.sfx_bank.lock() = bank;
    for (step, expected) in [
        ("busy", Notice::Failed),
        ("abort", Notice::Failed),
        ("before", Notice::Failed),
        ("after", Notice::Unconfirmed),
        ("reject", Notice::Failed),
    ] {
        let mut f = WriterFixture::connect().await;
        let start = f.radio_delivery().await;
        if step == "busy" {
            f.delivery_reply(&start, "busy", "media_active");
            f.delivery_reply(&start, "busy", "media_active");
        } else {
            f.delivery_reply(&start, "ok", "input_admitted");
            assert_eq!(f.peer.delivery_notice(Instant::now()), None);
            match step {
                "before" => f.peer.close(),
                "abort" => {
                    f.peer
                        .apply_message(
                            &f.handler,
                            &json!({"type":"input_aborted","operation_id":OPERATION,
                        "utterance_id":1,"reason":"provider_input_failed"}),
                        )
                        .unwrap();
                }
                _ => {
                    f.flush().await;
                    assert_eq!(f.read_frame().await["type"], "input_audio");
                    let end = f.read_frame().await;
                    assert_eq!(end["type"], "utterance_end");
                    if step == "reject" {
                        f.delivery_reply(&end, "invalid", "sample_count_mismatch");
                    } else {
                        f.peer.close();
                    }
                }
            }
        }
        let notice = f.peer.delivery_notice(Instant::now()).unwrap();
        assert_eq!(notice, expected, "{step}");
        delivery::render(&ctx, notice, None, true, 1.0);
        let OverlayPayload::Subtitle { text, .. } = handles.overlay_rx.try_recv().unwrap() else {
            panic!("missing subtitle")
        };
        assert!(text.contains(if step == "after" {
            "confirm"
        } else {
            "deliver"
        }));
        assert!(handles.overlay_rx.try_recv().is_err());
        assert!(ctx
            .audio_mixer
            .lock()
            .mix_for_test(frames)
            .iter()
            .any(|v| v.abs() > 0.0001));
        assert!(ctx
            .audio_mixer
            .lock()
            .mix_for_test(frames)
            .iter()
            .all(|v| *v == 0.));
        f.peer.close();
        assert_eq!(f.peer.delivery_notice(Instant::now()), None);
        assert!(f.peer.attachment.outgoing_front().is_none());
    }
}

#[tokio::test]
async fn delivery_uses_end_receipt_for_visible_wait_and_silent_completion() {
    use crate::audio::SfxBank;
    use crate::ptt::event_loop::test_support::make_test_context;
    use kiki_core::contracts::OverlayPayload;
    use tokio::time::Instant;
    let (ctx, mut handles) = make_test_context();
    *ctx.sfx_bank.lock() = SfxBank::load(&crate::audio::resolve_sfx_dir(), 48_000).unwrap();
    let mut f = WriterFixture::connect().await;
    let start = f.radio_delivery().await;
    let key = f.peer.delivery.as_ref().unwrap().key;
    delivery::present(&ctx, Notice::Processing, Some(key));
    f.delivery_reply(&start, "ok", "input_admitted");
    f.flush().await;
    assert_eq!(f.read_frame().await["type"], "input_audio");
    let end = f.read_frame().await;
    assert_eq!(end["type"], "utterance_end");
    assert_ne!(start["request_id"], end["request_id"]);
    f.delivery_reply(&end, "ok", "output_active");
    assert_eq!(f.peer.delivery_notice(Instant::now()), None);
    let now = Instant::now() + Duration::from_secs(5);
    let delayed = f.peer.delivery_notice(now).unwrap();
    assert_eq!(delayed, Notice::Delayed);
    delivery::render(&ctx, delayed, Some(key), true, 1.0);
    assert!(ctx
        .audio_mixer
        .lock()
        .mix_for_test(4800)
        .iter()
        .any(|v| v.abs() > 0.0001));
    f.peer
        .apply_message(
            &f.handler,
            &json!({"type":"status","operation_id":OPERATION,
        "mode":"general","provider":"ready","core":"not_applicable","input_active":false,
        "output_active":false,"next_utterance_id":2,"reason":"response_completed"}),
        )
        .unwrap();
    f.peer.present_delivery(&ctx);
    assert_eq!(f.peer.delivery_notice(now + Duration::from_secs(45)), None);
    for expected in ["Processing…", "Still processing…", ""] {
        assert!(
            matches!(handles.overlay_rx.try_recv().unwrap(),OverlayPayload::Subtitle{text,trace_id,..} if text==expected && trace_id==Some(format!("rio-wait:{key}")))
        );
    }
    assert!(handles.overlay_rx.try_recv().is_err());
    assert!(ctx
        .audio_mixer
        .lock()
        .mix_for_test(4800)
        .iter()
        .all(|v| *v == 0.0));
}

#[tokio::test]
async fn delivery_tls_would_block_does_not_restart_stall_deadline() {
    let mut f = WriterFixture::connect().await;
    let start = f.radio_delivery().await;
    f.delivery_reply(&start, "ok", "input_admitted");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let state = Arc::new(parking_lot::Mutex::new(IoState::default()));
    f.peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
        state: state.clone(),
        max_queue: usize::MAX,
        alpn: ProtectedRioAlpn::VoiceV4,
    }));
    state.lock().queue_would_block = true;
    f.peer.write_one(&f.handler, &f.admission).unwrap();
    f.peer.write_one(&f.handler, &f.admission).unwrap();
    assert_eq!(f.peer.delivery_notice(deadline), Some(Notice::Failed));
    assert!(state.lock().submitted.is_empty());
    assert_eq!(
        f.peer.attachment.outgoing_front().unwrap()["type"],
        "input_abort"
    );
}

#[tokio::test]
async fn delivery_only_positive_socket_writes_extend_the_deadline() {
    use tokio::time::{advance, pause, Instant};
    let mut f = WriterFixture::connect().await;
    let start = f.radio_delivery().await;
    pause();
    f.delivery_reply(&start, "ok", "input_admitted");
    let state = Arc::new(parking_lot::Mutex::new(IoState::default()));
    f.peer.socket = PeerSocket::new_protected(Box::new(TlsFixture {
        state: state.clone(),
        max_queue: usize::MAX,
        alpn: ProtectedRioAlpn::VoiceV4,
    }));
    state.lock().flush_limit = Some(1);
    f.peer.write_one(&f.handler, &f.admission).unwrap();
    for count in 1..=3 {
        advance(Duration::from_secs(4)).await;
        f.peer.write_one(&f.handler, &f.admission).unwrap();
        assert_eq!(state.lock().submitted.len(), count);
        assert_eq!(f.peer.delivery_notice(Instant::now()), None);
    }
    state.lock().blocked = true;
    advance(Duration::from_secs(4)).await;
    f.peer.write_one(&f.handler, &f.admission).unwrap();
    state.lock().blocked = false;
    advance(Duration::from_secs(1)).await;
    f.peer.write_one(&f.handler, &f.admission).unwrap();
    assert_eq!(state.lock().submitted.len(), 3);
    assert_eq!(f.peer.delivery_notice(Instant::now()), Some(Notice::Failed));
    assert!(state.lock().closed);
}

#[tokio::test]
async fn delivery_grant_held_across_expiry_cannot_release_pcm() {
    let mut f = WriterFixture::connect().await;
    let start = f.radio_delivery().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    f.delivery_reply(&start, "ok", "input_admitted");
    assert_eq!(
        f.peer.delivery_notice(tokio::time::Instant::now()),
        Some(Notice::Failed)
    );
    let frames = f.peer.attachment.take_outgoing();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["type"], "input_abort");
}

#[tokio::test]
async fn delivery_first_valid_audio_ends_wait_even_if_device_is_unavailable() {
    use tokio::time::Instant;
    for device_busy in [true, false] {
        let mut f = WriterFixture::connect().await;
        let start = f.radio_delivery().await;
        f.delivery_reply(&start, "ok", "input_admitted");
        f.flush().await;
        assert_eq!(f.read_frame().await["type"], "input_audio");
        let end = f.read_frame().await;
        f.delivery_reply(&end, "ok", "output_active");
        if device_busy {
            f.peer.sink.begin().unwrap();
        }
        f.peer.last_output_id = 3;
        let mut frame = json!({"type":"output_audio","operation_id":OPERATION,
            "output_id":3,"start_sample":0,"samples":[10]});
        f.peer.observe_first_audio(&frame);
        assert_eq!(f.peer.delivery_notice(Instant::now()), None);
        frame["output_id"] = json!(4);
        frame["start_sample"] = json!(1);
        f.peer.apply_message(&f.handler, &frame).unwrap();
        assert_eq!(f.peer.delivery_notice(Instant::now()), None);
        frame["start_sample"] = json!(0);
        f.peer.apply_message(&f.handler, &frame).unwrap();
        assert_eq!(f.peer.attachment.has_output(), !device_busy);
        assert_eq!(f.peer.sink.progress(), 0);
        assert_eq!(
            f.peer.delivery_notice(Instant::now()),
            Some(Notice::Finished)
        );
        assert_eq!(
            f.peer
                .delivery_notice(Instant::now() + Duration::from_secs(45)),
            None
        );
    }
}

#[tokio::test]
async fn delivery_withdrawal_before_first_write_replaces_only_the_pending_trace() {
    use kiki_core::contracts::OverlayPayload;
    let (ctx, mut handles) = crate::ptt::event_loop::test_support::make_test_context();
    for disconnect in [false, true] {
        let mut f = WriterFixture::connect().await;
        let mut world = f.prepare_radio_delivery().await;
        let key = f.peer.delivery.as_ref().unwrap().key;
        delivery::present(&ctx, Notice::Processing, Some(key));
        if disconnect {
            f.peer.close();
        } else {
            world.withdraw_context(false);
            f.peer.reap(&f.epochs).unwrap();
        }
        f.peer.present_delivery(&ctx);
        f.peer.present_delivery(&ctx);
        assert!(f.peer.attachment.outgoing_front().is_none());
        for expected in ["Processing…", "Could not deliver the request."] {
            let OverlayPayload::Subtitle { text, trace_id, .. } =
                handles.overlay_rx.try_recv().unwrap()
            else {
                panic!("subtitle")
            };
            assert_eq!(trace_id, Some(format!("rio-wait:{key}")));
            assert_eq!(text, expected);
        }
        assert!(handles.overlay_rx.try_recv().is_err());
    }
}

#[tokio::test]
async fn delivery_eof_preempts_due_cue_and_disarms_queued_cue_before_next_poll() {
    use tokio::time::{advance, pause, Instant};
    pause();
    for queued in [false, true] {
        let (ctx, mut handles) = crate::ptt::event_loop::test_support::make_test_context();
        let mut f = WriterFixture::connect().await;
        let start = f.radio_delivery().await;
        f.delivery_reply(&start, "ok", "input_admitted");
        f.flush().await;
        assert_eq!(f.read_frame().await["type"], "input_audio");
        let end = f.read_frame().await;
        f.delivery_reply(&end, "ok", "output_active");
        advance(Duration::from_secs(5)).await;
        if queued {
            f.peer.present_delivery(&ctx);
            handles.overlay_rx.try_recv().unwrap();
            // Force an audible cursor regardless of the developer's earcon settings.
            ctx.audio_mixer.lock().set_wait_tone(Some(1.0));
        }
        let step = SocketStep::Read(Err(io::ErrorKind::UnexpectedEof.into()));
        f.peer.before_socket_step(&ctx, &step);
        assert!(handles.overlay_rx.try_recv().is_err());
        assert!(f
            .peer
            .apply_with_retry(&f.handler, &f.admission, step)
            .await
            .is_err());
        f.peer.close();
        assert!(ctx
            .audio_mixer
            .lock()
            .mix_for_test(4800)
            .iter()
            .all(|v| *v == 0.0));
        assert_eq!(
            f.peer.delivery_notice(Instant::now()),
            Some(Notice::Unconfirmed)
        );
        assert_eq!(f.peer.delivery_notice(Instant::now()), None);
    }
}

#[tokio::test]
async fn delivery_dcs_retirement_ends_the_matching_response_once_before_or_after_delay() {
    use tokio::time::{advance, pause, Instant};
    pause();
    for delayed in [false, true] {
        let (ctx, mut handles) = crate::ptt::event_loop::test_support::make_test_context();
        let mut f = WriterFixture::connect().await;
        let start = f.radio_delivery().await;
        f.delivery_reply(&start, "ok", "input_admitted");
        f.flush().await;
        assert_eq!(f.read_frame().await["type"], "input_audio");
        let end = f.read_frame().await;
        f.delivery_reply(&end, "ok", "output_active");
        if delayed {
            advance(Duration::from_secs(5)).await;
            f.peer.present_delivery(&ctx);
            handles.overlay_rx.try_recv().unwrap();
            ctx.audio_mixer.lock().set_wait_tone(Some(1.0));
        }
        let retired = json!({"type":"status","operation_id":OPERATION,
            "mode":"dcs","provider":"ready","core":"ready","input_active":false,
            "output_active":false,"next_utterance_id":2,"reason":"context_changed"});
        f.peer.apply_message(&f.handler, &retired).unwrap();
        assert!(ctx
            .audio_mixer
            .lock()
            .mix_for_test(4800)
            .iter()
            .all(|v| *v == 0.0));
        assert_eq!(
            f.peer.delivery_notice(Instant::now()),
            Some(Notice::Unconfirmed)
        );
        f.peer.apply_message(&f.handler, &retired).unwrap();
        assert_eq!(
            f.peer
                .delivery_notice(Instant::now() + Duration::from_secs(45)),
            None
        );
    }
}
