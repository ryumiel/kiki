use super::windows_tests::{bind_direct_tx4, direct_runtime_host};
use super::{DesktopApplication, IntegrationHost};
use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
use crate::ptt::event_loop::{
    setup_jester_world, DirectTestCommand, DirectTestControls, IntentReturningBackend,
    LocalCancelTestControls,
};
use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
use crate::runtime::rio_v3_attachment::{decode_pcm, encode_pcm, Framed};
use crate::runtime::{
    AudioAbortReason, AudioPlaybackSink, AudioRoute, AudioTerminal, AudioTerminalSnapshot,
};
use crate::ux_events::CollectingEventSink;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
    time::{sleep, timeout},
};

const A: &str = "0123456789abcdef0123456789abcdef";
const B: &str = "abcdef0123456789abcdef0123456789";
const WAIT: Duration = Duration::from_secs(12);
const QUIET: Duration = Duration::from_millis(100);

#[derive(Default)]
struct Owner {
    pcm: Vec<u8>,
    done: bool,
    terminal: Option<AudioTerminalSnapshot>,
}

#[derive(Default)]
struct OutputDevice {
    owners: Mutex<BTreeMap<u64, Owner>>,
    next: std::sync::atomic::AtomicU64,
}

impl OutputDevice {
    fn signal_drained(&self, owner: u64, samples: u64) {
        self.owners.lock().get_mut(&owner).unwrap().terminal = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(samples),
        });
    }
}

impl AudioPlaybackSink for OutputDevice {
    fn route(&self) -> Option<AudioRoute> {
        Some(AudioRoute {
            id: 2,
            healthy: true,
            trusted: true,
        })
    }

    fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
        let owner = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.owners.lock().insert(owner, Owner::default());
        Ok(owner)
    }

    fn write_samples(&self, owner: u64, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
        self.owners
            .lock()
            .get_mut(&owner)
            .unwrap()
            .pcm
            .extend(bytes);
        Ok(())
    }

    fn finish(&self, owner: u64) -> Result<(), crate::error::PlaybackError> {
        self.owners.lock().get_mut(&owner).unwrap().done = true;
        Ok(())
    }

    fn abort(&self, owner: u64, reason: AudioAbortReason) {
        if let Some(record) = self.owners.lock().get_mut(&owner) {
            record.terminal = Some(AudioTerminalSnapshot {
                outcome: AudioTerminal::Aborted(reason),
                checkpoint: None,
            });
        }
    }

    fn terminal(&self, owner: u64) -> Option<AudioTerminal> {
        self.terminal_snapshot(owner).map(|value| value.outcome)
    }

    fn terminal_snapshot(&self, owner: u64) -> Option<AudioTerminalSnapshot> {
        self.owners.lock().get(&owner)?.terminal
    }

    fn release(&self, owner: u64) {
        self.owners.lock().remove(&owner);
    }

    fn progress(&self) -> u64 {
        0
    }
    fn pending(&self) -> u64 {
        0
    }
    fn has_output(&self, owner: u64) -> bool {
        self.owners.lock().contains_key(&owner)
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    host: IntegrationHost,
    app: Arc<DesktopApplication>,
    local_events: Arc<CollectingEventSink>,
    listener: TcpListener,
    commands: mpsc::Sender<DirectTestCommand>,
    observations: mpsc::UnboundedReceiver<Value>,
    device: Arc<OutputDevice>,
    legacy: TcpListener,
}

impl Fixture {
    async fn start() -> Self {
        let (_temp, host) = direct_runtime_host().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let legacy_url = format!("ws://{}/", legacy.local_addr().unwrap());
        let (commands, command_rx) = mpsc::channel(8);
        let (observed, observations) = mpsc::unbounded_channel();
        let (_allow, allowed) = watch::channel(true);
        let device = Arc::new(OutputDevice::default());
        let local_events = Arc::new(CollectingEventSink::new());
        let app = host
            .start_inner(
                local_events.clone(),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    endpoint: Some(listener.local_addr().unwrap()),
                    controls: Some(Arc::new(DirectTestControls {
                        commands: Arc::new(tokio::sync::Mutex::new(command_rx)),
                        playback_sink: Some(device.clone()),
                        observed,
                        allow_media: allowed.clone(),
                        allow_edges: allowed.clone(),
                        allow_packets: allowed.clone(),
                        allow_admission: allowed.clone(),
                        fallback_requests: Mutex::new(None),
                        fallback_url: legacy_url.clone(),
                        bridge_url: Some(legacy_url),
                        local_cancel: Some(Arc::new(LocalCancelTestControls {
                            backend: Mutex::new(Some(Box::new(IntentReturningBackend::new(
                                kiki_speech::RecognitionOutcome::Unknown {
                                    raw_text: "[unk]".into(),
                                },
                            )))),
                            session_timeout: WAIT,
                            allow_timeout_watcher: allowed,
                            before_edge: Mutex::new(None),
                            before_partial: Mutex::new(None),
                            cutoff_outcome: Mutex::new(None),
                        })),
                    })),
                }),
            )
            .unwrap();
        assert!(matches!(
            timeout(WAIT, app.startup()).await.unwrap(),
            HeadlessStartup::Ready
        ));
        Self {
            _temp,
            host,
            app,
            local_events,
            listener,
            commands,
            observations,
            device,
            legacy,
        }
    }

    async fn observe(&mut self, predicate: impl Fn(&Value) -> bool) {
        timeout(WAIT, async {
            while !predicate(&self.observations.recv().await.unwrap()) {}
        })
        .await
        .unwrap();
    }

    async fn connect(&mut self, operation: Option<&str>, cursor: u32, mark: &str) -> Framed {
        let (socket, _) = timeout(WAIT, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut peer = Framed::from_stream(socket);
        let hello = next(&mut peer).await;
        send(
            &mut peer,
            json!({"type":"hello_reply","request_id":hello["request_id"],
            "version":3,"result":"ok","mode":"general","reason":"version_accepted"}),
        )
        .await;
        let ready = next(&mut peer).await;
        assert_eq!(ready["type"], "media_ready");
        send(
            &mut peer,
            json!({"type":"reply","request_id":ready["request_id"],"result":"ok",
            "operation_id":null,"reason":"media_updated"}),
        )
        .await;
        self.observe(|message| message["test_peer_ready"] == true)
            .await;
        self.status(&mut peer, operation, cursor, mark).await;
        peer
    }

    async fn status(
        &mut self,
        peer: &mut Framed,
        operation: Option<&str>,
        cursor: u32,
        mark: &str,
    ) {
        let mut status = json!({"type":"status","provider":"ready","core":"not_applicable",
            "operation_id":operation,"input_active":false,"output_active":false,
            "mode":"general","reason":mark});
        if operation.is_some() {
            status["next_utterance_id"] = json!(cursor);
        }
        send(peer, status).await;
        self.observe(|message| message["reason"] == mark).await;
    }

    async fn reopen(&self) {
        self.commands
            .send(DirectTestCommand::Reconnect(
                self.listener.local_addr().unwrap(),
            ))
            .await
            .unwrap();
    }

    async fn finish(self) {
        assert!(timeout(QUIET, self.legacy.accept()).await.is_err());
        assert_eq!(self.app.quit().wait().await, HeadlessRetirement::Complete);
        assert!(self.host.retire().await);
    }
}

async fn next(peer: &mut Framed) -> Value {
    timeout(WAIT, peer.read()).await.unwrap().unwrap()
}

async fn send(peer: &mut Framed, frame: Value) {
    timeout(WAIT, peer.send(&frame)).await.unwrap().unwrap();
}

async fn until(mut condition: impl FnMut() -> bool) {
    timeout(WAIT, async {
        while !condition() {
            sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
}

async fn quiet(peer: &mut Framed) {
    assert!(timeout(QUIET, peer.read()).await.is_err());
}

async fn grant(peer: &mut Framed, operation: &str, start: &Value) {
    assert_eq!(start["type"], "utterance_start");
    assert_eq!(start["operation_id"], operation);
    send(
        peer,
        json!({"type":"reply","request_id":start["request_id"],"result":"ok",
        "operation_id":operation,"reason":"input_admitted"}),
    )
    .await;
}

async fn complete_input(peer: &mut Framed, id: u32) {
    let media = next(peer).await;
    assert_eq!(media["type"], "input_audio");
    assert_eq!(media["utterance_id"], id);
    assert_eq!(media["start_sample"], 0);
    assert_eq!(
        decode_pcm(media["pcm_base64"].as_str().unwrap()).unwrap(),
        [8191; 480]
    );
    let end = next(peer).await;
    assert_eq!(end["type"], "utterance_end");
    assert_eq!(end["final_samples"], 480);
}

async fn output(peer: &mut Framed, id: u32, value: i16) {
    send(
        peer,
        json!({"type":"output_audio","operation_id":A,"output_id":id,
        "start_sample":0,"pcm_base64":encode_pcm(&[value;480])}),
    )
    .await;
}

async fn output_done(peer: &mut Framed, id: u32) {
    send(
        peer,
        json!({"type":"output_done","operation_id":A,"output_id":id,"final_samples":480}),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_owns_qualified_playback_and_interruption() {
    let mut fixture = Fixture::start().await;
    let mut peer = fixture.connect(Some(A), 1, "playback_connected").await;
    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    let tx1 = JoystickButton {
        device_uuid: None,
        device_name: "playback radio".into(),
        button_code: 3,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: tx1.clone(),
            display_name: tx1.device_name.clone(),
        }),
    );

    handler.on_joystick_button_down(&tx4).unwrap();
    let start = next(&mut peer).await;
    grant(&mut peer, A, &start).await;
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    complete_input(&mut peer, 1).await;
    output(&mut peer, 1, 73).await;
    until(|| {
        fixture
            .device
            .owners
            .lock()
            .get(&1)
            .is_some_and(|owner| owner.pcm.len() == 960)
    })
    .await;
    assert_eq!(
        fixture.device.owners.lock()[&1].pcm,
        73_i16.to_le_bytes().repeat(480)
    );
    fixture.device.signal_drained(1, 480);
    quiet(&mut peer).await;
    fixture.device.signal_drained(1, 479);
    output_done(&mut peer, 1).await;
    until(|| fixture.device.owners.lock()[&1].done).await;
    quiet(&mut peer).await;

    // An eligible local radio miss cannot send or wait behind this output.
    let snapshot = wiring.world_model.read().await;
    handler.on_joystick_button_down(&tx1).unwrap();
    drop(snapshot);
    let epoch = handler.latest_direct_epoch();
    fixture
        .observe(|value| value["test_edge_epoch"] == epoch)
        .await;
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx1);
    pcm(&[]);
    until(|| {
        fixture
            .local_events
            .events()
            .iter()
            .any(|(_, value)| value["kind"] == "ptt_session_end")
    })
    .await;
    quiet(&mut peer).await;
    fixture.device.signal_drained(1, 480);
    assert_eq!(
        next(&mut peer).await,
        json!({"type":"playback","operation_id":A,
        "output_id":1,"played_samples":480,"state":"complete"})
    );
    quiet(&mut peer).await;

    handler.on_joystick_button_down(&tx4).unwrap();
    let start = next(&mut peer).await;
    grant(&mut peer, A, &start).await;
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    complete_input(&mut peer, 2).await;
    output(&mut peer, 2, 91).await;
    until(|| fixture.device.has_output(2)).await;
    output_done(&mut peer, 2).await;
    until(|| fixture.device.owners.lock()[&2].done).await;

    handler.on_joystick_button_down(&tx4).unwrap();
    let interruption = next(&mut peer).await;
    assert_eq!(
        interruption["interruption"],
        json!({"kind":"position_unavailable","output_id":2})
    );
    assert!(
        !fixture.device.has_output(2),
        "local interruption must retire the old owner before sending start"
    );
    grant(&mut peer, A, &interruption).await;
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    complete_input(&mut peer, 3).await;

    output(&mut peer, 3, 103).await;
    until(|| fixture.device.has_output(3)).await;
    send(
        &mut peer,
        json!({"type":"output_abort","operation_id":A,"output_id":3,"reason":"cancelled"}),
    )
    .await;
    until(|| !fixture.device.has_output(3)).await;
    quiet(&mut peer).await;
    output(&mut peer, 4, 107).await;
    output_done(&mut peer, 4).await;
    until(|| {
        fixture
            .device
            .owners
            .lock()
            .get(&4)
            .is_some_and(|owner| owner.done)
    })
    .await;
    fixture.device.signal_drained(4, 480);
    assert_eq!(
        next(&mut peer).await,
        json!({"type":"playback","operation_id":A,
        "output_id":4,"played_samples":480,"state":"complete"})
    );
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_settles_end_and_replaces_the_peer() {
    let mut fixture = Fixture::start().await;
    let mut first = fixture.connect(Some(A), 1, "initial_operation").await;
    fixture.reopen().await;
    assert!(
        timeout(WAIT, first.read()).await.unwrap().is_err(),
        "old socket must retire before replacement"
    );
    let mut peer = fixture.connect(Some(A), 7, "same_operation").await;
    drop(first);
    quiet(&mut peer).await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    handler.on_joystick_button_down(&tx4).unwrap();
    let start = next(&mut peer).await;
    assert_eq!(start["utterance_id"], 7);
    grant(&mut peer, A, &start).await;
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    complete_input(&mut peer, 7).await;

    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end = next(&mut peer).await;
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], A);
    fixture.reopen().await;
    let mut recovered = fixture.connect(Some(A), 8, "end_same_operation").await;
    let end = next(&mut recovered).await;
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], A);
    quiet(&mut recovered).await;
    fixture.reopen().await;
    let mut replacement = fixture.connect(Some(B), 1, "unrelated_replacement").await;
    quiet(&mut replacement).await;
    drop((peer, recovered));
    fixture.reopen().await;
    let mut idle = fixture.connect(None, 1, "idle_replacement").await;
    drop(replacement);
    handler.on_joystick_button_down(&tx4).unwrap();
    pcm(&[]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    quiet(&mut idle).await;

    fixture
        .commands
        .send(DirectTestCommand::Start)
        .await
        .unwrap();
    let start = next(&mut idle).await;
    assert_eq!(start["type"], "start");
    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end_pending = next(&mut idle).await;
    assert_eq!(end_pending["type"], "end");
    assert!(end_pending["operation_id"].is_null());
    send(
        &mut idle,
        json!({"type":"reply","request_id":start["request_id"],"result":"ok",
        "operation_id":A,"reason":"operation_started"}),
    )
    .await;
    fixture
        .observe(|value| value["request_id"] == start["request_id"])
        .await;
    fixture.reopen().await;
    let mut promoted = fixture
        .connect(Some(A), 1, "identified_pending_start")
        .await;
    let end_promoted = next(&mut promoted).await;
    assert_eq!(end_promoted["type"], "end");
    assert_eq!(end_promoted["operation_id"], A);
    quiet(&mut promoted).await;
    fixture.status(&mut promoted, None, 1, "end_settled").await;
    drop(wiring);
    fixture.finish().await;
    assert!(
        timeout(WAIT, promoted.read()).await.unwrap().is_err(),
        "ordinary quit must detach without another End"
    );
}
