use super::windows_tests::{bind_direct_tx4, direct_runtime_host};
use super::{DesktopApplication, IntegrationHost};
use crate::application::{DirectInputs, HeadlessRetirement, HeadlessStartup};
use crate::ptt::event_loop::{
    setup_jester_world, start_keyless_peer, DelayedStartBackend, DirectTestCommand,
    DirectTestControls, DirectTestPlayback, IntentReturningBackend, KeylessPeer,
    LocalCancelTestControls,
};
use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
use crate::runtime::rio_v3_attachment::{decode_pcm, VoicePeer};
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

pub(crate) mod managed_voice_acceptance;

const A: &str = "0123456789abcdef0123456789abcdef";
const B: &str = "abcdef0123456789abcdef0123456789";
const WAIT: Duration = Duration::from_secs(12);
const QUIET: Duration = Duration::from_millis(100);

fn startup_snapshot(app: &DesktopApplication) -> String {
    let generation = app.0.current.lock();
    let state = generation.state.borrow();
    format!(
        "stage={:?}, startup={:?}, critical_stopped={}, quit_requested={}",
        state.fixture_startup_stage,
        state.startup,
        state.critical_stopped,
        state.quit_at.is_some()
    )
}

#[derive(Default)]
struct Owner {
    pcm: Vec<u8>,
    done: bool,
    terminal: Option<AudioTerminalSnapshot>,
    qualified_drain: Option<(u64, u64)>,
    abort_requested: Option<AudioAbortReason>,
}

#[derive(Default)]
struct OutputDevice {
    owners: Mutex<BTreeMap<u64, Owner>>,
    next: std::sync::atomic::AtomicU64,
    hold_abort: std::sync::atomic::AtomicBool,
}

impl OutputDevice {
    fn signal_drained(&self, owner: u64, samples: u64) {
        self.signal_drained_on_route(owner, samples, self.route().unwrap().id);
    }

    fn signal_drained_on_route(&self, owner: u64, samples: u64, route: u64) {
        let mut owners = self.owners.lock();
        let owner = owners.get_mut(&owner).unwrap();
        owner.terminal = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(samples / 240 * 240),
        });
        owner.qualified_drain = Some((route, samples));
    }

    fn qualified_drain(&self, owner: u64, route: u64) -> Option<u64> {
        if route != self.route()?.id {
            return None;
        }
        let (observed_route, samples) = self.owners.lock().get(&owner)?.qualified_drain?;
        (observed_route == route).then_some(samples)
    }

    fn finish_abort(&self, owner: u64) {
        let mut owners = self.owners.lock();
        let record = owners.get_mut(&owner).unwrap();
        record.terminal = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Aborted(record.abort_requested.unwrap()),
            checkpoint: None,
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
            record.abort_requested = Some(reason);
            if !self.hold_abort.load(std::sync::atomic::Ordering::Relaxed) {
                record.terminal = Some(AudioTerminalSnapshot {
                    outcome: AudioTerminal::Aborted(reason),
                    checkpoint: None,
                });
            }
            record.qualified_drain = None;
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
    allow_edges: watch::Sender<bool>,
    allow_media: watch::Sender<bool>,
    allow_admission: watch::Sender<bool>,
    observations: mpsc::UnboundedReceiver<Value>,
    device: Arc<OutputDevice>,
}

impl Fixture {
    async fn start() -> Self {
        Self::start_with_backend(Box::new(IntentReturningBackend::new(
            kiki_speech::RecognitionOutcome::Unknown {
                raw_text: "[unk]".into(),
            },
        )))
        .await
    }

    async fn start_with_backend(backend: Box<dyn kiki_speech::RecognizerBackend>) -> Self {
        Self::start_at(backend, None, None).await
    }

    async fn start_at(
        backend: Box<dyn kiki_speech::RecognizerBackend>,
        endpoint: Option<std::net::SocketAddr>,
        playback: Option<DirectTestPlayback>,
    ) -> Self {
        Self::start_at_with_instance(backend, endpoint, playback, None).await
    }

    async fn start_at_with_instance(
        backend: Box<dyn kiki_speech::RecognizerBackend>,
        endpoint: Option<std::net::SocketAddr>,
        playback: Option<DirectTestPlayback>,
        instance: Option<Arc<Mutex<String>>>,
    ) -> Self {
        let (_temp, host) = direct_runtime_host().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (commands, command_rx) = mpsc::channel(8);
        let (observed, observations) = mpsc::unbounded_channel();
        let (_allow, allowed) = watch::channel(true);
        let (allow_edges, edges_allowed) = watch::channel(true);
        let (allow_media, media_allowed) = watch::channel(true);
        let (allow_admission, admission_allowed) = watch::channel(true);
        let device = Arc::new(OutputDevice::default());
        let playback = playback.unwrap_or_else(|| {
            let drain_device = device.clone();
            DirectTestPlayback {
                sink: device.clone(),
                qualified_drain: Some(Arc::new(move |owner, route| {
                    drain_device.qualified_drain(owner, route)
                })),
            }
        });
        let local_events = Arc::new(CollectingEventSink::new());
        let endpoint = endpoint.unwrap_or_else(|| listener.local_addr().unwrap());
        let managed = instance.map(|instance| {
            let connector: crate::application::ManagedRioConnector = Arc::new(move || {
                let instance = instance.lock().clone();
                Box::pin(
                    async move { Ok((tokio::net::TcpStream::connect(endpoint).await?, instance)) },
                )
            });
            connector
        });
        let app = host
            .start_inner(
                local_events.clone(),
                Arc::new(crate::event_bus::LoggingEventBus),
                Some(DirectInputs {
                    attachment_owner: None,
                    protected: None,
                    foreground: crate::application::ForegroundSelection::Existing,
                    endpoint: managed.is_none().then_some(endpoint),
                    managed,
                    controls: Some(Arc::new(DirectTestControls {
                        commands: Arc::new(tokio::sync::Mutex::new(command_rx)),
                        playback_sink: Some(playback),
                        observed,
                        allow_media: media_allowed,
                        allow_edges: edges_allowed,
                        allow_packets: allowed.clone(),
                        allow_admission: admission_allowed,
                        fallback_requests: Mutex::new(None),
                        local_cancel: Some(Arc::new(LocalCancelTestControls {
                            backend: Mutex::new(Some(backend)),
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
        let startup = timeout(WAIT, app.startup()).await;
        if !matches!(startup, Ok(HeadlessStartup::Ready)) {
            eprintln!(
                "Integration Ready failed: {startup:?}; {}; parent={}, peer={endpoint}, local fixture listener={:?}",
                startup_snapshot(&app),
                std::process::id(),
                listener.local_addr(),
            );
            let retirement = app.quit().wait().await;
            let host_retirement = timeout(WAIT, host.retire()).await;
            panic!("Integration Ready failed; runtime retirement={retirement:?}, host retirement={host_retirement:?}");
        }
        Self {
            _temp,
            host,
            app,
            local_events,
            listener,
            commands,
            allow_edges,
            allow_media,
            allow_admission,
            observations,
            device,
        }
    }

    #[track_caller]
    fn observe<'a>(
        &'a mut self,
        predicate: impl Fn(&Value) -> bool + 'a,
    ) -> impl std::future::Future<Output = Value> + 'a {
        let awaited_at = std::panic::Location::caller();
        async move {
            let mut last_keys = Vec::new();
            let observation = timeout(WAIT, async {
                while let Some(value) = self.observations.recv().await {
                    if predicate(&value) {
                        return Some(value);
                    }
                    last_keys = value
                        .as_object()
                        .into_iter()
                        .flat_map(|fields| fields.keys().cloned())
                        .collect();
                }
                None
            })
            .await;
            if let Ok(Some(value)) = observation {
                return value;
            }
            eprintln!(
                "Integration observation awaited at {awaited_at} failed: channel_closed={}, last message fields={last_keys:?}; {}; parent={}, synthetic listener={:?}, edge gate open={}, media gate open={}",
                observation.is_ok(),
                startup_snapshot(&self.app),
                std::process::id(),
                self.listener.local_addr(),
                *self.allow_edges.borrow(),
                *self.allow_media.borrow(),
            );
            let retirement = self.app.quit().wait().await;
            let host_retirement = timeout(WAIT, self.host.retire()).await;
            panic!("Integration observation awaited at {awaited_at} failed; runtime retirement={retirement:?}, host retirement={host_retirement:?}");
        }
    }

    async fn connect(&mut self, operation: Option<&str>, cursor: u32, mark: &str) -> VoicePeer {
        let mut peer = self.connect_with_handshake_statuses(&[]).await;
        self.status(&mut peer, operation, cursor, mark).await;
        peer
    }

    async fn connect_with_handshake_statuses(&mut self, operations: &[Option<&str>]) -> VoicePeer {
        let (mut peer, request_id) = self.read_media_ready().await;
        self.ack_media_ready(&mut peer, request_id, operations)
            .await;
        peer
    }

    async fn read_media_ready(&self) -> (VoicePeer, Value) {
        self.read_media_ready_for_mode("general").await
    }

    async fn read_media_ready_for_mode(&self, mode: &str) -> (VoicePeer, Value) {
        let (socket, _) = timeout(WAIT, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut peer = VoicePeer::accept(socket).await.unwrap();
        let hello = next(&mut peer).await;
        send(
            &mut peer,
            json!({"type":"hello_reply","request_id":hello["request_id"],
            "version":4,"result":"ok","mode":mode,"reason":"version_accepted"}),
        )
        .await;
        let ready = next(&mut peer).await;
        assert_eq!(ready["type"], "media_ready");
        (peer, ready["request_id"].clone())
    }

    async fn ack_media_ready(
        &mut self,
        peer: &mut VoicePeer,
        request_id: Value,
        operations: &[Option<&str>],
    ) {
        for &operation in operations {
            send(peer, status_frame(operation, 1, "handshaking")).await;
        }
        send(
            peer,
            json!({"type":"reply","request_id":request_id,"result":"ok",
            "operation_id":null,"reason":"media_updated"}),
        )
        .await;
        self.observe(|message| message["test_peer_ready"] == true)
            .await;
    }

    async fn status(
        &mut self,
        peer: &mut VoicePeer,
        operation: Option<&str>,
        cursor: u32,
        mark: &str,
    ) {
        send(peer, status_frame(operation, cursor, mark)).await;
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

    async fn quit(&self) {
        assert_eq!(
            self.app.quit().wait().await,
            HeadlessRetirement::Complete,
            "Integration retirement failed: {}; parent={}, synthetic listener={:?}",
            startup_snapshot(&self.app),
            std::process::id(),
            self.listener.local_addr()
        );
    }

    async fn finish(self) {
        self.quit().await;
        assert!(self.host.retire().await);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_observations_report_distinct_wait_sites_and_retire() {
    let mut failures = Vec::new();
    for first_site in [true, false] {
        let error = tokio::spawn(async move {
            let mut fixture = Fixture::start().await;
            fixture.observations.close();
            if first_site {
                fixture
                    .observe(|value| value["test_missing_before_overflow"] == true)
                    .await;
            } else {
                fixture
                    .observe(|value| value["test_missing_after_capture"] == true)
                    .await;
            }
        })
        .await
        .unwrap_err();
        let message = error.into_panic().downcast::<String>().unwrap();
        assert!(
            message.contains("runtime retirement=Complete, host retirement=Ok(true)"),
            "{message}"
        );
        failures.push(message);
    }
    assert_ne!(failures[0], failures[1]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_retires_only_its_own_ipc_token() {
    use kiki_core::ipc_token::read_token_file;
    use std::io::ErrorKind;

    let first = Fixture::start().await;
    let first_dir = first.host.configuration.fixture_ipc_token_dir();
    let first_token = read_token_file(&first_dir).expect("first Core startup writes its IPC token");
    assert!(!first_token.is_empty(), "first Core token is usable");

    let second = Fixture::start().await;
    assert_ne!(
        first.listener.local_addr().unwrap(),
        second.listener.local_addr().unwrap()
    );
    let second_dir = second.host.configuration.fixture_ipc_token_dir();
    assert_ne!(first_dir, second_dir);
    let second_token =
        read_token_file(&second_dir).expect("second Core startup writes its IPC token");
    assert!(!second_token.is_empty(), "second Core token is usable");
    assert!(
        read_token_file(&first_dir).is_ok_and(|token| token == first_token),
        "second Core startup leaves the first token intact"
    );

    // Keep both temporary roots alive so directory cleanup cannot hide a
    // runtime that failed to remove its token.
    first.quit().await;
    assert!(
        matches!(read_token_file(&first_dir), Err(error) if error.kind() == ErrorKind::NotFound),
        "first Core retirement removes its token"
    );
    assert!(
        read_token_file(&second_dir).is_ok_and(|token| token == second_token),
        "first Core retirement leaves the second token intact"
    );

    second.quit().await;
    assert!(
        matches!(read_token_file(&second_dir), Err(error) if error.kind() == ErrorKind::NotFound),
        "second Core retirement removes its token"
    );
    assert!(first.host.retire().await);
    assert!(second.host.retire().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn managed_cockpit_streams_live_after_grant_and_fences_end_on_replacement() {
    let instance = Arc::new(Mutex::new(A.to_owned()));
    let backend = IntentReturningBackend::new(kiki_speech::RecognitionOutcome::Unknown {
        raw_text: "[unk]".into(),
    });
    let mut fixture =
        Fixture::start_at_with_instance(Box::new(backend), None, None, Some(instance.clone()))
            .await;
    let mut peer = fixture.connect(Some(A), 1, "managed_ready").await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    output(&mut peer, 1, 19, 480).await;
    until(|| fixture.device.has_output(1)).await;

    handler.on_joystick_button_down(&tx4).unwrap();
    until(|| !fixture.device.has_output(1)).await;
    let offer = next(&mut peer).await;
    assert_eq!(offer["type"], "utterance_start");
    let id = offer["utterance_id"].clone();
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    let released = handler.latest_direct_epoch();
    fixture
        .observe(|message| message["test_finished_epoch"] == released)
        .await;
    handler.on_joystick_button_down(&tx4).unwrap();
    let second = handler.latest_direct_epoch();
    fixture
        .observe(|message| message["test_edge_epoch"] == second)
        .await;
    pcm(&[0.5; 480]);
    grant(&mut peer, A, &offer).await;
    assert_cockpit_pcm(&mut peer, &id, 0, 8191).await;
    assert_cockpit_pcm(&mut peer, &id, 480, 16383).await;
    pcm(&[0.75; 480]);
    assert_cockpit_pcm(&mut peer, &id, 960, 24575).await;
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    let committed = next(&mut peer).await;
    assert_eq!(committed["type"], "utterance_end");
    assert_eq!(committed["utterance_id"], id);
    assert_eq!(committed["final_samples"], 1440);

    // Exercise existing v4 End recovery with a fixture command. Spoken End
    // is a Rio provider outcome, outside this transport test.
    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end = next(&mut peer).await;
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], A);
    *instance.lock() = B.to_owned();
    drop(peer);
    let mut replacement = fixture.connect_with_handshake_statuses(&[Some(A)]).await;
    quiet(&mut replacement).await;
    drop(wiring);
    fixture.finish().await;
}

async fn assert_cockpit_pcm(peer: &mut VoicePeer, id: &Value, offset: u32, sample: i16) {
    let media = next(peer).await;
    assert_eq!(media["type"], "input_audio");
    assert_eq!(&media["utterance_id"], id);
    assert_eq!(media["start_sample"], offset);
    assert_eq!(decode_pcm(&media["samples"]).unwrap(), [sample; 480]);
}

fn status_frame(operation: Option<&str>, cursor: u32, mark: &str) -> Value {
    let mut status = json!({"type":"status","provider":"ready","core":"not_applicable",
        "operation_id":operation,"input_active":false,"output_active":false,
        "mode":"general","reason":mark});
    if operation.is_some() {
        status["next_utterance_id"] = json!(cursor);
    }
    status
}

async fn next(peer: &mut VoicePeer) -> Value {
    timeout(WAIT, peer.read()).await.unwrap().unwrap()
}

async fn send(peer: &mut VoicePeer, frame: Value) {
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

async fn quiet(peer: &mut VoicePeer) {
    assert!(timeout(QUIET, peer.read()).await.is_err());
}

fn bind_radio(handler: &crate::ptt::PttHandler) -> JoystickButton {
    let button = JoystickButton {
        device_uuid: None,
        device_name: "fixture radio".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: button.clone(),
            display_name: button.device_name.clone(),
        }),
    );
    button
}

async fn grant(peer: &mut VoicePeer, operation: &str, start: &Value) {
    assert_eq!(start["type"], "utterance_start");
    assert_eq!(start["operation_id"], operation);
    send(
        peer,
        json!({"type":"reply","request_id":start["request_id"],"result":"ok",
        "operation_id":operation,"reason":"input_admitted"}),
    )
    .await;
}

async fn complete_input(peer: &mut VoicePeer, id: u32) {
    let media = next(peer).await;
    assert_eq!(media["type"], "input_audio");
    assert_eq!(media["utterance_id"], id);
    assert_eq!(media["start_sample"], 0);
    assert_eq!(decode_pcm(&media["samples"]).unwrap(), [8191; 480]);
    let end = next(peer).await;
    assert_eq!(end["type"], "utterance_end");
    assert_eq!(end["final_samples"], 480);
}

fn tagged_48k_reference(mono: &[f32]) -> Vec<i16> {
    use rubato::{
        Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
    };

    // Use a single larger library block to obtain the reference, including the
    // response to the final real frame independently of the product chunking.
    let mut reference = SincFixedIn::<f64>::new(
        0.5,
        2.0,
        SincInterpolationParameters {
            sinc_len: 256,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Linear,
            oversampling_factor: 256,
            window: WindowFunction::BlackmanHarris2,
        },
        960,
        1,
    )
    .unwrap();
    let source: Vec<_> = mono.iter().copied().map(f64::from).collect();
    let rendered = reference.process_partial(Some(&[source]), None).unwrap();
    rendered[0][..mono.len().div_ceil(2)]
        .iter()
        .map(|sample| (sample * 32767.0) as i16)
        .collect()
}

fn tagged_48k_marker_input(frames: usize) -> (Vec<f32>, Vec<i16>) {
    let mut signal = vec![0.0; frames];
    signal[0] = 0.75;
    signal[frames / 2] = -0.625;
    signal[frames - 1] = 0.875;
    let stereo = signal.iter().flat_map(|&sample| [sample, 0.0]).collect();
    let mono: Vec<_> = signal.iter().map(|sample| sample * 0.5).collect();
    (stereo, tagged_48k_reference(&mono))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_tagged_48k_capture_preserves_resampler_tail() {
    let mut fixture = Fixture::start().await;
    let mut peer = fixture.connect(Some(A), 1, "capture_connected").await;
    let wiring = fixture.app.wiring().unwrap();
    let (mut capture, _) = wiring
        .audio_capture
        .start_with_direct_test_format(48_000, 2)
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);

    for (index, (frames, callback_frames)) in [(480, 480), (480, 101), (641, 641), (641, 113)]
        .into_iter()
        .enumerate()
    {
        let id = (index + 1) as u32;
        let (stereo, expected) = tagged_48k_marker_input(frames);
        let output_mid = frames / 4;
        for region in [
            &expected[..8],
            &expected[output_mid - 4..output_mid + 5],
            &expected[expected.len() - 8..],
        ] {
            assert!(region.iter().any(|sample| sample.abs() > 500));
        }

        handler.on_joystick_button_down(&tx4).unwrap();
        let start = next(&mut peer).await;
        assert_eq!(start["utterance_id"], id);
        grant(&mut peer, A, &start).await;
        for callback in stereo.chunks(callback_frames * 2) {
            capture(callback);
        }
        handler.on_joystick_button_up(&tx4);
        capture(&[]);

        let mut received = Vec::new();
        loop {
            let message = next(&mut peer).await;
            assert_eq!(message["operation_id"], A);
            assert_eq!(message["utterance_id"], id);
            if message["type"] == "utterance_end" {
                assert_eq!(message["final_samples"], expected.len());
                break;
            }
            assert_eq!(message["type"], "input_audio");
            assert_eq!(message["start_sample"], received.len());
            received.extend(decode_pcm(&message["samples"]).unwrap());
        }
        assert_eq!(
            received, expected,
            "{frames} frames in {callback_frames}-frame callbacks"
        );
        quiet(&mut peer).await;
        fixture
            .status(&mut peer, Some(A), id + 1, "capture_turn_idle")
            .await;
    }
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_tagged_48k_radio_keeps_recognition_phase() {
    let (heard, mut audio) = mpsc::unbounded_channel();
    let backend = IntentReturningBackend::new(kiki_speech::RecognitionOutcome::Intent {
        id: "JESTER.RADAR_TWS".into(),
        confidence: 1.0,
        raw_text: "track while scan".into(),
    })
    .observe_audio(heard);
    let mut fixture = Fixture::start_with_backend(Box::new(backend)).await;
    let mut peer = fixture.connect(Some(A), 1, "radio_capture_connected").await;
    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let (mut capture, _) = wiring
        .audio_capture
        .start_with_direct_test_format(48_000, 2)
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx1 = bind_radio(handler);

    for (index, frames) in [480, 639].into_iter().enumerate() {
        let (stereo, source) = tagged_48k_marker_input(frames);
        let expected = kiki_speech::resampler::resample_24k_to_16k(&source);
        handler.on_joystick_button_down(&tx1).unwrap();
        let epoch = handler.latest_direct_epoch();
        fixture
            .observe(|value| value["test_edge_epoch"] == epoch)
            .await;
        assert!(wiring.speech_handle.is_session_active());
        for callback in stereo.chunks(202) {
            capture(callback);
        }
        handler.on_joystick_button_up(&tx1);
        capture(&[]);

        until(|| {
            fixture
                .local_events
                .events()
                .iter()
                .filter(|(_, event)| {
                    event["kind"] == "ptt_session_end" && event["timed_out"] == false
                })
                .count()
                > index
        })
        .await;
        let mut received = Vec::new();
        while let Ok(chunk) = audio.try_recv() {
            received.extend(chunk);
        }
        assert_eq!(received.len(), expected.len(), "{frames} source frames");
        assert_eq!(received, expected, "{frames} source frames");
    }
    quiet(&mut peer).await;
    fixture.finish().await;
}

async fn output(peer: &mut VoicePeer, id: u32, value: i16, samples: usize) {
    output_pcm(peer, id, &vec![value; samples]).await;
}

async fn output_pcm(peer: &mut VoicePeer, id: u32, pcm: &[i16]) {
    for (frame, pcm) in pcm.chunks(480).enumerate() {
        send(
            peer,
            json!({"type":"output_audio","operation_id":A,"output_id":id,
            "start_sample":frame * 480,"samples":pcm}),
        )
        .await;
    }
}

fn timed_playback(handle: &Arc<crate::audio::MixerHandle>) -> DirectTestPlayback {
    let observer = handle.clone();
    DirectTestPlayback {
        sink: handle.estimated_sink(),
        qualified_drain: Some(Arc::new(move |owner, route| {
            observer.take_estimated_completion(owner, route)
        })),
    }
}

fn callback_at(
    time: cpal::StreamInstant,
    playback: cpal::StreamInstant,
) -> cpal::OutputStreamTimestamp {
    cpal::OutputStreamTimestamp {
        callback: time,
        playback,
    }
}

async fn render_last_frame(
    callbacks: &mut crate::audio::mixer::TimedTestOutput,
    handle: &crate::audio::MixerHandle,
    rate: u32,
    frames: u64,
    mut clock: cpal::StreamInstant,
) -> cpal::StreamInstant {
    const BUFFER: usize = 257;
    let starting_progress = handle.progress();
    let buffer_period = Duration::from_nanos((BUFFER as u64 * 1_000_000_000).div_ceil(rate.into()));
    assert_eq!(handle.pending(), frames + 1, "valid device frames plus End");
    let mut last_signal = None;
    timeout(WAIT, async {
        while handle.pending() > 0 {
            let playback = clock.add(Duration::from_secs(2)).unwrap();
            let mut rendered = [0.0; BUFFER * 2];
            (callbacks.samples)(&mut rendered, Some(callback_at(clock, playback)));
            if let Some(index) = rendered
                .as_chunks::<2>()
                .0
                .iter()
                .rposition(|stereo| stereo[0] != 0.0)
            {
                let end_offset = ((index as u64 + 1) * 1_000_000_000).div_ceil(rate.into());
                last_signal = playback.add(Duration::from_nanos(end_offset));
            }
            clock = clock.add(buffer_period).unwrap();
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(handle.progress() - starting_progress, frames + 1);
    last_signal.expect("the last source impulse must appear in the rendered tail")
}

fn render_at(callbacks: &mut crate::audio::mixer::TimedTestOutput, time: cpal::StreamInstant) {
    (callbacks.samples)(&mut [0.0; 2], Some(callback_at(time, time)));
}

async fn output_done(peer: &mut VoicePeer, id: u32, samples: usize) {
    send(
        peer,
        json!({"type":"output_done","operation_id":A,"output_id":id,"final_samples":samples}),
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
    let tx1 = bind_radio(handler);

    handler.on_joystick_button_down(&tx4).unwrap();
    let start = next(&mut peer).await;
    grant(&mut peer, A, &start).await;
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    complete_input(&mut peer, 1).await;
    output(&mut peer, 1, 73, 480).await;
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
    output_done(&mut peer, 1, 480).await;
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
    output(&mut peer, 2, 91, 480).await;
    until(|| fixture.device.has_output(2)).await;
    output_done(&mut peer, 2, 480).await;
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

    output(&mut peer, 3, 103, 480).await;
    until(|| fixture.device.has_output(3)).await;
    send(
        &mut peer,
        json!({"type":"output_abort","operation_id":A,"output_id":3,"reason":"cancelled"}),
    )
    .await;
    until(|| !fixture.device.has_output(3)).await;
    quiet(&mut peer).await;
    output(&mut peer, 4, 107, 3_119).await;
    output_done(&mut peer, 4, 3_119).await;
    until(|| {
        fixture
            .device
            .owners
            .lock()
            .get(&4)
            .is_some_and(|owner| owner.done)
    })
    .await;
    fixture.device.signal_drained_on_route(4, 3_119, 1);
    quiet(&mut peer).await;
    fixture.device.signal_drained(4, 3_119);
    assert_eq!(
        next(&mut peer).await,
        json!({"type":"playback","operation_id":A,
        "output_id":4,"played_samples":3_119,"state":"complete"})
    );
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_mixer_end_without_device_observation_stays_busy() {
    for rate in [24_000, 48_000] {
        let (mixer, writer) = crate::audio::AudioMixer::new_test(rate);
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let mut fixture = Fixture::start_at(
            Box::new(IntentReturningBackend::new(
                kiki_speech::RecognitionOutcome::Unknown {
                    raw_text: "[unk]".into(),
                },
            )),
            None,
            Some(DirectTestPlayback {
                sink: handle.clone(),
                qualified_drain: None,
            }),
        )
        .await;
        let mut peer = fixture
            .connect(Some(A), 1, "mixer_without_device_fact")
            .await;
        output(&mut peer, 1, 8191, 3_119).await;
        output_done(&mut peer, 1, 3_119).await;
        fixture
            .observe(|value| value["type"] == "output_done")
            .await;
        let queued = handle.pending();
        assert!(
            queued > 1,
            "the mixer must queue samples and End at {rate} Hz"
        );
        let rendered = mixer.mix_for_test(16_000);
        assert!(rendered.iter().any(|sample| *sample > 0.0));
        assert_eq!(handle.pending(), 0);
        assert_eq!(handle.progress(), queued);
        quiet(&mut peer).await;

        let wiring = fixture.app.wiring().unwrap();
        setup_jester_world(&wiring.world_model).await;
        let mut pcm = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let tx1 = bind_radio(handler);
        let snapshot = wiring.world_model.read().await;
        handler.on_joystick_button_down(&tx1).unwrap();
        drop(snapshot);
        let epoch = handler.latest_direct_epoch();
        fixture
            .observe(|value| value["test_edge_epoch"] == epoch)
            .await;
        assert!(fixture.local_events.events().iter().any(|(_, value)| {
            value["kind"] == "ptt_session_begin" && value["session_id"].is_string()
        }));
        pcm(&[0.25; 4_800]);
        handler.on_joystick_button_up(&tx1);
        pcm(&[]);
        until(|| {
            fixture
                .local_events
                .events()
                .iter()
                .any(|(_, value)| value["kind"] == "ptt_session_end" && value["timed_out"] == false)
        })
        .await;
        quiet(&mut peer).await;

        fixture.commands.send(DirectTestCommand::End).await.unwrap();
        let end = next(&mut peer).await;
        assert_eq!(end["type"], "end");
        assert_eq!(end["operation_id"], A);
        fixture
            .status(&mut peer, None, 1, "mixer_end_settled")
            .await;
        quiet(&mut peer).await;
        drop(wiring);
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_completes_after_last_estimated_device_frame() {
    for (rate, source, device) in [
        (24_000, 3_119, 3_119),
        (48_000, 480, 1_215),
        (48_000, 3_119, 6_493),
        (44_100, 192, 588),
        (44_100, 512, 1_176),
    ] {
        let (_mixer, writer, mut callbacks) =
            crate::audio::AudioMixer::new_with_timed_test_output(rate);
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let mut fixture = Fixture::start_at(
            Box::new(IntentReturningBackend::new(
                kiki_speech::RecognitionOutcome::Unknown {
                    raw_text: "[unk]".into(),
                },
            )),
            None,
            Some(timed_playback(&handle)),
        )
        .await;
        let mut peer = fixture.connect(Some(A), 1, "expected_playback").await;
        let mut pcm = vec![0; source];
        *pcm.last_mut().unwrap() = 16_000;
        output_pcm(&mut peer, 1, &pcm).await;
        output_done(&mut peer, 1, source).await;
        fixture
            .observe(|value| value["type"] == "output_done")
            .await;
        let deadline = render_last_frame(
            &mut callbacks,
            &handle,
            rate,
            device,
            cpal::StreamInstant::new(1, 0),
        )
        .await;

        render_at(
            &mut callbacks,
            deadline.sub(Duration::from_nanos(1)).unwrap(),
        );
        quiet(&mut peer).await;
        render_at(&mut callbacks, deadline);
        quiet(&mut peer).await;
        fixture.allow_media.send_replace(false);
        render_at(
            &mut callbacks,
            deadline.add(Duration::from_nanos(1)).unwrap(),
        );
        fixture
            .observe(|value| value["test_playback_waiting"] == 1)
            .await;
        if (rate, source) == (48_000, 480) {
            let (_replacement, replacement_writer) = crate::audio::AudioMixer::new_test(rate);
            handle.swap_state(replacement_writer);
        }
        fixture.allow_media.send_replace(true);
        assert_eq!(
            next(&mut peer).await,
            json!({"type":"playback","operation_id":A,
            "output_id":1,"played_samples":source,"state":"complete"})
        );
        quiet(&mut peer).await;

        let wiring = fixture.app.wiring().unwrap();
        let mut samples = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let button = bind_direct_tx4(handler);
        handler.on_joystick_button_down(&button).unwrap();
        let start = next(&mut peer).await;
        assert_eq!(start["interruption"], json!({"kind":"none"}));
        grant(&mut peer, A, &start).await;
        samples(&[0.25; 480]);
        handler.on_joystick_button_up(&button);
        samples(&[]);
        complete_input(&mut peer, 1).await;
        drop(wiring);
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_end_discards_unwritten_playback_completion() {
    let (_mixer, writer, mut callbacks) =
        crate::audio::AudioMixer::new_with_timed_test_output(24_000);
    let handle = Arc::new(crate::audio::MixerHandle::new(writer));
    let mut fixture = Fixture::start_at(
        Box::new(IntentReturningBackend::new(
            kiki_speech::RecognitionOutcome::Unknown {
                raw_text: "[unk]".into(),
            },
        )),
        None,
        Some(timed_playback(&handle)),
    )
    .await;
    let mut peer = fixture
        .connect(Some(A), 1, "end_before_playback_write")
        .await;
    output(&mut peer, 1, 8191, 480).await;
    output_done(&mut peer, 1, 480).await;
    fixture
        .observe(|value| value["type"] == "output_done")
        .await;
    let deadline = render_last_frame(
        &mut callbacks,
        &handle,
        24_000,
        480,
        cpal::StreamInstant::new(1, 0),
    )
    .await;
    fixture.allow_media.send_replace(false);
    render_at(
        &mut callbacks,
        deadline.add(Duration::from_nanos(1)).unwrap(),
    );
    fixture
        .observe(|value| value["test_playback_waiting"] == 1)
        .await;
    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end = timeout(Duration::from_secs(2), peer.read())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], A);
    fixture.allow_media.send_replace(true);
    quiet(&mut peer).await;
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_invalid_device_observation_revokes_estimated_playback() {
    #[derive(Clone, Copy)]
    enum Invalidate {
        Fault,
        Replace,
        MissingTime,
    }
    for invalidate in [
        Invalidate::Fault,
        Invalidate::Replace,
        Invalidate::MissingTime,
    ] {
        let (_mixer, writer, mut callbacks) =
            crate::audio::AudioMixer::new_with_timed_test_output(24_000);
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let mut fixture = Fixture::start_at(
            Box::new(IntentReturningBackend::new(
                kiki_speech::RecognitionOutcome::Unknown {
                    raw_text: "[unk]".into(),
                },
            )),
            None,
            Some(timed_playback(&handle)),
        )
        .await;
        let mut peer = fixture.connect(Some(A), 1, "uncertain_playback").await;
        output(&mut peer, 1, 8191, 480).await;
        output_done(&mut peer, 1, 480).await;
        fixture
            .observe(|value| value["type"] == "output_done")
            .await;
        let deadline = render_last_frame(
            &mut callbacks,
            &handle,
            24_000,
            480,
            cpal::StreamInstant::new(1, 0),
        )
        .await;
        let (_fresh, replacement, mut next_callbacks) =
            crate::audio::AudioMixer::new_with_timed_test_output(24_000);
        match invalidate {
            Invalidate::Fault => (callbacks.fault)(cpal::StreamError::DeviceNotAvailable),
            Invalidate::Replace => handle.swap_state(replacement),
            Invalidate::MissingTime => (callbacks.samples)(&mut [0.0; 2], None),
        }
        render_at(
            &mut callbacks,
            deadline.add(Duration::from_nanos(1)).unwrap(),
        );
        quiet(&mut peer).await;
        if matches!(invalidate, Invalidate::Replace) {
            send(
                &mut peer,
                json!({"type":"output_abort","operation_id":A,"output_id":1,"reason":"cancelled"}),
            )
            .await;
            fixture
                .observe(|value| value["type"] == "output_abort")
                .await;
            output(&mut peer, 2, 8191, 480).await;
            output_done(&mut peer, 2, 480).await;
            fixture
                .observe(|value| value["type"] == "output_done")
                .await;
            let fresh = render_last_frame(
                &mut next_callbacks,
                &handle,
                24_000,
                480,
                cpal::StreamInstant::new(1, 0),
            )
            .await;
            render_at(
                &mut next_callbacks,
                fresh.add(Duration::from_nanos(1)).unwrap(),
            );
            let complete = next(&mut peer).await;
            assert_eq!(complete["type"], "playback");
            assert_eq!(complete["output_id"], 2);
            quiet(&mut peer).await;
        }
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_unmute_allows_completion_for_a_fresh_owner() {
    let (mixer, writer, mut callbacks) =
        crate::audio::AudioMixer::new_with_timed_test_output(24_000);
    let handle = Arc::new(crate::audio::MixerHandle::new(writer));
    let mut fixture = Fixture::start_at(
        Box::new(IntentReturningBackend::new(
            kiki_speech::RecognitionOutcome::Unknown {
                raw_text: "[unk]".into(),
            },
        )),
        None,
        Some(timed_playback(&handle)),
    )
    .await;
    let mut peer = fixture.connect(Some(A), 1, "muted_old_owner").await;
    output(&mut peer, 1, 8191, 480).await;
    output_done(&mut peer, 1, 480).await;
    fixture
        .observe(|value| value["type"] == "output_done")
        .await;
    let deadline = render_last_frame(
        &mut callbacks,
        &handle,
        24_000,
        480,
        cpal::StreamInstant::new(1, 0),
    )
    .await;
    mixer.set_volume(crate::audio::AudioLane::Rio, 0.0);
    mixer.set_volume(crate::audio::AudioLane::Rio, 1.0);
    let after_mute = deadline.add(Duration::from_millis(1)).unwrap();
    render_at(&mut callbacks, after_mute);
    quiet(&mut peer).await;

    send(
        &mut peer,
        json!({"type":"output_abort","operation_id":A,"output_id":1,"reason":"cancelled"}),
    )
    .await;
    fixture
        .observe(|value| value["type"] == "output_abort")
        .await;
    output(&mut peer, 2, 8191, 480).await;
    output_done(&mut peer, 2, 480).await;
    fixture
        .observe(|value| value["type"] == "output_done")
        .await;
    let fresh = render_last_frame(
        &mut callbacks,
        &handle,
        24_000,
        480,
        after_mute.add(Duration::from_millis(1)).unwrap(),
    )
    .await;
    render_at(&mut callbacks, fresh.add(Duration::from_nanos(1)).unwrap());
    assert_eq!(
        next(&mut peer).await,
        json!({"type":"playback","operation_id":A,
        "output_id":2,"played_samples":480,"state":"complete"})
    );
    quiet(&mut peer).await;
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_interruption_cannot_follow_another_operation() {
    for change_operation in [false, true] {
        let (_mixer, writer) = crate::audio::AudioMixer::new_test(24_000);
        let handle = Arc::new(crate::audio::MixerHandle::new(writer));
        let mut fixture = Fixture::start_at(
            Box::new(IntentReturningBackend::new(
                kiki_speech::RecognitionOutcome::Unknown {
                    raw_text: "[unk]".into(),
                },
            )),
            None,
            Some(timed_playback(&handle)),
        )
        .await;
        let mut peer = fixture
            .connect(Some(A), 1, "interrupted_first_operation")
            .await;
        output(&mut peer, 1, 8191, 480).await;
        fixture
            .observe(|value| value["type"] == "output_audio")
            .await;
        let (_replacement, writer) = crate::audio::AudioMixer::new_test(24_000);
        handle.swap_state(writer);
        send(
            &mut peer,
            json!({"type":"output_audio","operation_id":A,"output_id":1,
            "start_sample":480,"samples":vec![8191; 480]}),
        )
        .await;
        fixture
            .observe(|value| value["type"] == "output_audio" && value["start_sample"] == 480)
            .await;
        let operation = if change_operation {
            fixture
                .status(&mut peer, None, 1, "first_operation_ended")
                .await;
            B
        } else {
            A
        };
        fixture
            .status(&mut peer, Some(operation), 1, "playback_owner_ready")
            .await;

        let wiring = fixture.app.wiring().unwrap();
        let _capture = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let tx4 = bind_direct_tx4(handler);
        handler.on_joystick_button_down(&tx4).unwrap();
        let request = next(&mut peer).await;
        assert_eq!(request["operation_id"], operation);
        let expected = if change_operation {
            json!({"kind":"none"})
        } else {
            json!({"kind":"position_unavailable","output_id":1})
        };
        assert_eq!(request["interruption"], expected);
        handler.on_joystick_button_up(&tx4);
        drop(wiring);
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_preserves_interruption_until_direct_admission() {
    let mut fixture = Fixture::start().await;
    let mut peer = fixture.connect(Some(A), 1, "interruption_open").await;
    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    let tx1 = bind_radio(handler);

    output(&mut peer, 1, 321, 480).await;
    output_done(&mut peer, 1, 480).await;
    until(|| {
        fixture
            .device
            .owners
            .lock()
            .get(&1)
            .is_some_and(|owner| owner.done)
    })
    .await;
    fixture.allow_admission.send_replace(false);
    handler.on_joystick_button_down(&tx4).unwrap();
    let skipped_request = fixture
        .observe(|value| value["test_admission_request"].is_number())
        .await["test_admission_request"]
        .clone();
    assert!(!fixture.device.has_output(1));
    handler.release_all();
    fixture.allow_admission.send_replace(true);
    quiet(&mut peer).await;

    let snapshot = wiring.world_model.read().await;
    handler.on_joystick_button_down(&tx1).unwrap();
    drop(snapshot);
    let epoch = handler.latest_direct_epoch();
    fixture
        .observe(|value| value["test_edge_epoch"] == epoch)
        .await;
    assert!(fixture.local_events.events().iter().any(|(_, value)| {
        value["kind"] == "ptt_session_begin" && value["session_id"].is_string()
    }));
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx1);
    pcm(&[]);
    let fallback = next(&mut peer).await;
    assert_ne!(fallback["request_id"], skipped_request);
    let context = &fallback["context"];
    assert_eq!(context["recipient_class"], "Jester");
    assert_eq!(context["ptt_channel"]["channel"], "TX1");
    assert_eq!(context["radio_index"], 0);
    assert_eq!(context["ptt_channel"]["recipient"], "Jester");
    assert_eq!(context["ptt_channel"]["radio_name"], "UHF");
    assert_eq!(context.as_object().unwrap().len(), 3);
    assert_eq!(fallback["interruption"], json!({"kind":"none"}));
    send(
        &mut peer,
        json!({"type":"reply","request_id":fallback["request_id"],
        "result":"busy","operation_id":A,"reason":"media_active"}),
    )
    .await;
    fixture
        .observe(|value| value["reason"] == "media_active")
        .await;
    quiet(&mut peer).await;

    fixture.allow_admission.send_replace(false);
    handler.on_joystick_button_down(&tx4).unwrap();
    fixture
        .observe(|value| {
            value["test_admission_request"].is_number()
                && value["test_admission_request"] != skipped_request
        })
        .await;
    send(
        &mut peer,
        json!({"type":"output_abort","operation_id":A,"output_id":9,"reason":"cancelled"}),
    )
    .await;
    fixture
        .observe(|value| value["type"] == "output_abort" && value["output_id"] == 9)
        .await;
    fixture.allow_admission.send_replace(true);
    let direct = next(&mut peer).await;
    assert_eq!(
        direct["interruption"],
        json!({"kind":"position_unavailable","output_id":1})
    );
    handler.release_all();
    grant(&mut peer, A, &direct).await;
    let abort = next(&mut peer).await;
    assert_eq!(abort["type"], "input_abort");
    assert_eq!(abort["utterance_id"], direct["utterance_id"]);
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_output_abort_cancels_unwritten_interruption() {
    let mut fixture = Fixture::start().await;
    let mut peer = fixture.connect(Some(A), 1, "output_abort_open").await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);

    output(&mut peer, 1, 322, 480).await;
    output_done(&mut peer, 1, 480).await;
    until(|| {
        fixture
            .device
            .owners
            .lock()
            .get(&1)
            .is_some_and(|owner| owner.done)
    })
    .await;
    fixture.allow_admission.send_replace(false);
    handler.on_joystick_button_down(&tx4).unwrap();
    fixture
        .observe(|value| value["test_admission_request"].is_number())
        .await;
    assert!(!fixture.device.has_output(1));
    send(
        &mut peer,
        json!({"type":"output_abort","operation_id":A,"output_id":1,"reason":"cancelled"}),
    )
    .await;
    fixture
        .observe(|value| value["type"] == "output_abort" && value["output_id"] == 1)
        .await;
    fixture.allow_admission.send_replace(true);
    quiet(&mut peer).await;
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    handler.on_joystick_button_down(&tx4).unwrap();
    let next_direct = next(&mut peer).await;
    assert_eq!(next_direct["interruption"], json!({"kind":"none"}));
    grant(&mut peer, A, &next_direct).await;
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    complete_input(
        &mut peer,
        next_direct["utterance_id"].as_u64().unwrap() as u32,
    )
    .await;
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_settles_end_and_replaces_the_peer() {
    let mut fixture = Fixture::start().await;
    let mut first = fixture.connect(Some(A), 1, "initial_operation").await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    output(&mut first, 1, 19, 480).await;
    until(|| fixture.device.has_output(1)).await;
    fixture
        .device
        .hold_abort
        .store(true, std::sync::atomic::Ordering::Relaxed);
    fixture.reopen().await;
    assert!(
        timeout(WAIT, first.read()).await.unwrap().is_err(),
        "old socket must retire before replacement"
    );
    until(|| fixture.device.owners.lock()[&1].abort_requested.is_some()).await;
    assert!(timeout(QUIET, fixture.listener.accept()).await.is_err());
    fixture.device.finish_abort(1);
    let (mut peer, ready) = fixture.read_media_ready().await;
    assert!(!fixture.device.has_output(1));
    handler.on_joystick_button_down(&tx4).unwrap();
    pcm(&[0.4; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    fixture.ack_media_ready(&mut peer, ready, &[]).await;
    fixture
        .status(&mut peer, Some(A), 7, "same_operation")
        .await;
    drop(first);
    quiet(&mut peer).await;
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
    fixture
        .status(&mut peer, Some(A), 99, "stale_active_after_end")
        .await;
    handler.on_joystick_button_down(&tx4).unwrap();
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    quiet(&mut peer).await;
    fixture.reopen().await;
    let mut recovered = fixture.connect_with_handshake_statuses(&[Some(A)]).await;
    let end = next(&mut recovered).await;
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], A);
    quiet(&mut recovered).await;
    fixture.reopen().await;
    let mut same_again = fixture
        .connect(Some(A), 8, "second_recovery_same_operation")
        .await;
    quiet(&mut same_again).await;
    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let explicit_end = next(&mut same_again).await;
    assert_eq!(explicit_end["type"], "end");
    assert_eq!(explicit_end["operation_id"], A);
    fixture.reopen().await;
    let mut replacement = fixture
        .connect_with_handshake_statuses(&[Some(B), Some(A)])
        .await;
    quiet(&mut replacement).await;
    drop((peer, recovered, same_again));

    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end_before_idle = next(&mut replacement).await;
    assert_eq!(end_before_idle["type"], "end");
    assert_eq!(end_before_idle["operation_id"], A);
    fixture.reopen().await;
    let mut idle_then_open = fixture
        .connect_with_handshake_statuses(&[None, Some(A)])
        .await;
    quiet(&mut idle_then_open).await;
    drop(replacement);

    fixture.reopen().await;
    let mut idle = fixture.connect(None, 1, "idle_replacement").await;
    drop(idle_then_open);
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

    for operation in [Some(A), Some(B), None] {
        fixture
            .commands
            .send(DirectTestCommand::Start)
            .await
            .unwrap();
        assert_eq!(next(&mut promoted).await["type"], "start");
        fixture.commands.send(DirectTestCommand::End).await.unwrap();
        let end = next(&mut promoted).await;
        assert_eq!(end["type"], "end");
        assert!(end["operation_id"].is_null());

        // The old Start result never reached Integration.
        fixture.reopen().await;
        promoted = fixture.connect(operation, 1, "unknown_start_target").await;
        quiet(&mut promoted).await;
        if let Some(operation) = operation {
            fixture.commands.send(DirectTestCommand::End).await.unwrap();
            let explicit = next(&mut promoted).await;
            assert_eq!(explicit["type"], "end");
            assert_eq!(explicit["operation_id"], operation);
            fixture
                .status(&mut promoted, None, 1, "new_explicit_end_settled")
                .await;
        }
    }

    drop(wiring);
    fixture.finish().await;
    assert!(
        timeout(WAIT, promoted.read()).await.unwrap().is_err(),
        "ordinary quit must detach without another End"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_snapshots_current_dcs_prompts_for_each_spoken_start() {
    use kiki_core::conversation_prompts::{ConversationPrompts, INTEGRATION_PATH};
    use kiki_speech::RecognitionOutcome;

    let backend = IntentReturningBackend::new(RecognitionOutcome::Intent {
        id: "start conversation".into(),
        confidence: 1.0,
        raw_text: "start conversation".into(),
    });
    let mut fixture = Fixture::start_with_backend(Box::new(backend)).await;
    let mut saved = ConversationPrompts::default();
    saved.general.user_profile = "Other mode".into();
    saved.dcs.user_profile = "Cockpit first".into();
    saved.dcs.ai_persona = "Synthetic persona".into();
    let mut saved = fixture
        .host
        .configuration
        .conversation_prompts(Some(saved))
        .unwrap();

    let (mut peer, ready) = fixture.read_media_ready_for_mode("dcs").await;
    fixture.ack_media_ready(&mut peer, ready, &[]).await;
    let mut idle = status_frame(None, 1, "dcs_prompt_idle");
    idle["mode"] = json!("dcs");
    idle["core"] = json!("ready");
    send(&mut peer, idle).await;
    fixture
        .observe(|value| value["reason"] == "dcs_prompt_idle")
        .await;
    quiet(&mut peer).await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    let mut speak_start = || {
        handler.on_joystick_button_down(&tx4).unwrap();
        pcm(&[0.25; 4_800]);
        handler.on_joystick_button_up(&tx4);
        pcm(&[]);
    };

    speak_start();
    let first = next(&mut peer).await;
    assert_eq!(first["type"], "start");
    assert_eq!(
        first["prompts"],
        json!({"user_profile":"Cockpit first","ai_persona":"Synthetic persona"})
    );
    send(
        &mut peer,
        json!({"type":"reply","request_id":first["request_id"],"result":"ok",
        "operation_id":A,"reason":"operation_started"}),
    )
    .await;
    let mut active = status_frame(Some(A), 1, "dcs_prompt_active");
    active["mode"] = json!("dcs");
    active["core"] = json!("ready");
    send(&mut peer, active).await;
    fixture
        .observe(|value| value["reason"] == "dcs_prompt_active")
        .await;

    saved.dcs.user_profile = "Cockpit replacement".into();
    let saved = fixture
        .host
        .configuration
        .conversation_prompts(Some(saved))
        .unwrap();
    quiet(&mut peer).await;

    fixture.reopen().await;
    drop(peer);
    let (mut peer, ready) = fixture.read_media_ready_for_mode("dcs").await;
    fixture.ack_media_ready(&mut peer, ready, &[]).await;
    let mut active = status_frame(Some(A), 1, "dcs_prompt_reattached");
    active["mode"] = json!("dcs");
    active["core"] = json!("ready");
    send(&mut peer, active).await;
    fixture
        .observe(|value| value["reason"] == "dcs_prompt_reattached")
        .await;
    quiet(&mut peer).await;

    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end = next(&mut peer).await;
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], A);
    let mut idle = status_frame(None, 1, "dcs_prompt_ended");
    idle["mode"] = json!("dcs");
    idle["core"] = json!("ready");
    send(&mut peer, idle).await;
    fixture
        .observe(|value| value["reason"] == "dcs_prompt_ended")
        .await;

    let saved_path = fixture._temp.path().join("Kiki").join(INTEGRATION_PATH);
    let damaged = br#"{"general":{"user_profile":"Private synthetic profile"},"dcs":[]}"#;
    std::fs::write(&saved_path, damaged).unwrap();
    speak_start();
    fixture
        .observe(|value| value["test_local_start_matched"] == true)
        .await;
    assert!(fixture.local_events.events().iter().any(|(name, value)| {
        name == "overlay-trigger"
            && value["message"]
                == "[Speech Error] Cannot start: saved conversation prompts could not be loaded"
    }));
    assert_eq!(std::fs::read(&saved_path).unwrap(), damaged);
    quiet(&mut peer).await;

    fixture
        .host
        .configuration
        .conversation_prompts(Some(saved))
        .unwrap();
    speak_start();
    let second = next(&mut peer).await;
    assert_eq!(second["type"], "start");
    assert_eq!(
        second["prompts"],
        json!({"user_profile":"Cockpit replacement","ai_persona":"Synthetic persona"})
    );
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_end_discards_previous_local_start_result() {
    let (backend, entered, resume) = DelayedStartBackend::new();
    let mut fixture = Fixture::start_with_backend(Box::new(backend)).await;
    let mut peer = fixture.connect(None, 1, "recognition_idle").await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);

    handler.on_joystick_button_down(&tx4).unwrap();
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    timeout(WAIT, entered).await.unwrap().unwrap();
    fixture.commands.send(DirectTestCommand::End).await.unwrap();
    let end = next(&mut peer).await;
    assert_eq!(end["type"], "end");
    assert!(end["operation_id"].is_null());
    fixture
        .status(&mut peer, None, 1, "local_end_settled")
        .await;
    resume.send(()).unwrap();
    fixture
        .observe(|value| value["test_local_start_matched"] == true)
        .await;
    quiet(&mut peer).await;

    handler.on_joystick_button_down(&tx4).unwrap();
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    assert_eq!(next(&mut peer).await["type"], "start");
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_new_press_retires_older_local_start_result() {
    let (backend, entered, resume) = DelayedStartBackend::new();
    let mut fixture = Fixture::start_with_backend(Box::new(backend)).await;
    let mut peer = fixture.connect(None, 1, "local_recognition_idle").await;
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);

    handler.on_joystick_button_down(&tx4).unwrap();
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    timeout(WAIT, entered).await.unwrap().unwrap();
    handler.on_joystick_button_down(&tx4).unwrap();
    let newer = handler.latest_direct_epoch();
    fixture
        .observe(|value| value["test_edge_epoch"] == newer)
        .await;
    resume.send(()).unwrap();
    fixture
        .observe(|value| value["test_local_start_matched"] == true)
        .await;
    quiet(&mut peer).await;
    pcm(&[0.0; 4_800]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    fixture
        .observe(|value| value["test_local_start_epoch"] == newer)
        .await;
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_keeps_radio_press_and_pcm_during_authority_contention() {
    let (heard, mut audio) = mpsc::unbounded_channel();
    let backend = IntentReturningBackend::new(kiki_speech::RecognitionOutcome::Intent {
        id: "JESTER.RADAR_TWS".into(),
        confidence: 1.0,
        raw_text: "track while scan".into(),
    })
    .observe_audio(heard);
    let mut fixture = Fixture::start_with_backend(Box::new(backend)).await;
    let mut peer = fixture.connect(Some(A), 1, "radio_fence_contention").await;
    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let fence = wiring
        .world_model
        .read()
        .await
        .context
        .dispatch_fence
        .clone();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx1 = bind_radio(handler);
    let (held, locked) = tokio::sync::oneshot::channel();
    let (unlock, release) = tokio::sync::oneshot::channel();
    let authority = tokio::task::spawn_blocking(move || {
        let _guard = fence.lock().unwrap();
        let _ = held.send(());
        let _ = release.blocking_recv();
    });
    timeout(WAIT, locked).await.unwrap().unwrap();
    handler.on_joystick_button_down(&tx1).unwrap();
    let epoch = handler.latest_direct_epoch();
    fixture
        .observe(|value| value["test_edge_epoch"] == epoch)
        .await;
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx1);
    pcm(&[]);
    fixture
        .observe(|value| value["test_edge_epoch"] == epoch && value["test_edge_released"] == true)
        .await;
    assert!(audio.try_recv().is_err());
    unlock.send(()).unwrap();
    authority.await.unwrap();
    assert!(timeout(WAIT, audio.recv())
        .await
        .unwrap()
        .unwrap()
        .iter()
        .any(|sample| *sample > 0));
    until(|| {
        fixture
            .local_events
            .events()
            .iter()
            .any(|(_, value)| value["kind"] == "tool_dispatched")
    })
    .await;
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_radio_miss_cannot_follow_a_new_operation() {
    for original in [None, Some(A)] {
        let mut fixture = Fixture::start().await;
        let mut peer = fixture.connect(original, 1, "radio_initial").await;
        let wiring = fixture.app.wiring().unwrap();
        setup_jester_world(&wiring.world_model).await;
        let mut pcm = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let tx1 = bind_radio(handler);
        handler.on_joystick_button_down(&tx1).unwrap();
        let epoch = handler.latest_direct_epoch();
        fixture
            .observe(|value| value["test_edge_epoch"] == epoch)
            .await;
        pcm(&[0.25; 4_800]);
        fixture
            .status(&mut peer, Some(B), 1, "radio_replaced")
            .await;
        handler.on_joystick_button_up(&tx1);
        pcm(&[]);
        until(|| {
            fixture
                .local_events
                .events()
                .iter()
                .any(|(_, value)| value["reason"] == "no_match")
        })
        .await;
        quiet(&mut peer).await;
        drop(wiring);
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_radio_withdrawal_fences_captured_local_and_fallback_results() {
    for outcome in [
        kiki_speech::RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".into(),
            confidence: 1.0,
            raw_text: "track while scan".into(),
        },
        kiki_speech::RecognitionOutcome::Unknown {
            raw_text: "[unk]".into(),
        },
    ] {
        let (heard, mut audio) = mpsc::unbounded_channel();
        let backend = IntentReturningBackend::new(outcome).observe_audio(heard);
        let mut fixture = Fixture::start_with_backend(Box::new(backend)).await;
        let mut peer = fixture.connect(Some(A), 1, "radio_withdrawal_open").await;
        let wiring = fixture.app.wiring().unwrap();
        setup_jester_world(&wiring.world_model).await;
        let mut pcm = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let tx1 = bind_radio(handler);
        handler.on_joystick_button_down(&tx1).unwrap();
        let epoch = handler.latest_direct_epoch();
        fixture
            .observe(|value| value["test_edge_epoch"] == epoch)
            .await;
        pcm(&[0.25; 4_800]);
        assert!(timeout(WAIT, audio.recv())
            .await
            .unwrap()
            .unwrap()
            .iter()
            .any(|sample| *sample > 0));
        wiring.world_model.write().await.withdraw_context(false);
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
        assert!(!fixture
            .local_events
            .events()
            .iter()
            .any(|(_, value)| value["kind"] == "tool_dispatched"));
        quiet(&mut peer).await;
        drop(wiring);
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_discards_playback_busy_fallback_even_if_authority_waits() {
    for playback_busy in [true, false] {
        let mut fixture = Fixture::start().await;
        let mut peer = fixture
            .connect(Some(A), 1, "fallback_authority_contention")
            .await;
        let wiring = fixture.app.wiring().unwrap();
        setup_jester_world(&wiring.world_model).await;
        if playback_busy {
            output(&mut peer, 1, 321, 480).await;
            output_done(&mut peer, 1, 480).await;
            until(|| {
                fixture
                    .device
                    .owners
                    .lock()
                    .get(&1)
                    .is_some_and(|owner| owner.done)
            })
            .await;
        }
        let mut pcm = wiring
            .audio_capture
            .start_with_direct_test_callback()
            .unwrap();
        let handler = &wiring.ptt_handler;
        let tx1 = bind_radio(handler);
        handler.on_joystick_button_down(&tx1).unwrap();
        let epoch = handler.latest_direct_epoch();
        fixture
            .observe(|value| value["test_edge_epoch"] == epoch)
            .await;
        assert!(fixture
            .local_events
            .events()
            .iter()
            .any(|(_, value)| value["kind"] == "ptt_session_begin"));
        pcm(&[0.25; 4_800]);

        let fence = wiring
            .world_model
            .read()
            .await
            .context
            .dispatch_fence
            .clone();
        let (held, locked) = tokio::sync::oneshot::channel();
        let (unlock, release) = tokio::sync::oneshot::channel();
        let authority = tokio::task::spawn_blocking(move || {
            let _guard = fence.lock().unwrap();
            let _ = held.send(());
            let _ = release.blocking_recv();
        });
        timeout(WAIT, locked).await.unwrap().unwrap();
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
        if playback_busy {
            fixture.device.signal_drained(1, 480);
            let complete = next(&mut peer).await;
            assert_eq!(
                complete,
                json!({"type":"playback","operation_id":A,
                "output_id":1,"played_samples":480,"state":"complete"})
            );
        }
        quiet(&mut peer).await;
        unlock.send(()).unwrap();
        authority.await.unwrap();

        if !playback_busy {
            let start = next(&mut peer).await;
            assert_eq!(start["type"], "utterance_start");
            let context = &start["context"];
            assert_eq!(context["recipient_class"], "Jester");
            assert_eq!(context["ptt_channel"]["channel"], "TX1");
            assert_eq!(context["radio_index"], 0);
            assert_eq!(context["ptt_channel"]["recipient"], "Jester");
            assert_eq!(context["ptt_channel"]["radio_name"], "UHF");
            assert_eq!(context.as_object().unwrap().len(), 3);
            grant(&mut peer, A, &start).await;
            let mut samples = Vec::new();
            loop {
                let frame = next(&mut peer).await;
                assert_eq!(frame["utterance_id"], start["utterance_id"]);
                if frame["type"] == "utterance_end" {
                    assert_eq!(frame["final_samples"], 4_800);
                    break;
                }
                assert_eq!(frame["type"], "input_audio");
                assert_eq!(frame["start_sample"], samples.len());
                samples.extend(decode_pcm(&frame["samples"]).unwrap());
            }
            assert_eq!(samples, [8191; 4_800]);
        }
        quiet(&mut peer).await;
        drop(wiring);
        fixture.finish().await;
    }
}

#[test]
#[ignore = "subprocess for the keyless handshake diagnostic control"]
fn keyless_handshake_failure_child() {
    use std::io::Read;
    let Some(endpoint_file) = std::env::var_os("KIKI_TEST_KEYLESS_HANDSHAKE_CHILD") else {
        return;
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(endpoint_file, listener.local_addr().unwrap().to_string()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    stream.set_read_timeout(Some(WAIT)).unwrap();
    let mut ws = tokio_tungstenite::tungstenite::accept(&stream).unwrap();
    let hello = ws.read().unwrap().into_text().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&hello).unwrap()["type"],
        "hello"
    );
    if std::env::var("KIKI_TEST_KEYLESS_HANDSHAKE_CASE").unwrap() == "eof" {
        stream.shutdown(std::net::Shutdown::Write).unwrap();
    }
    std::io::stdin().read_exact(&mut [0]).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keyless_handshake_failure_reports_stage_and_child_status() {
    use std::process::{Command, Stdio};
    for failure in ["eof", "deadline"] {
        let directory = tempfile::tempdir().unwrap();
        let endpoint_file = directory.path().join("endpoint");
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                concat!(module_path!(), "::keyless_handshake_failure_child")
                    .strip_prefix(concat!(env!("CARGO_CRATE_NAME"), "::"))
                    .unwrap(),
            ])
            .env("KIKI_TEST_KEYLESS_HANDSHAKE_CHILD", &endpoint_file)
            .env("KIKI_TEST_KEYLESS_HANDSHAKE_CASE", failure)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut rio = KeylessPeer::new(child);
        let endpoint = timeout(WAIT, async {
            loop {
                if let Ok(endpoint) = std::fs::read_to_string(&endpoint_file) {
                    if let Ok(endpoint) = endpoint.parse() {
                        break endpoint;
                    }
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        rio.set_endpoint(endpoint);
        let mut fixture = Fixture::start_at(
            Box::new(IntentReturningBackend::new(
                kiki_speech::RecognitionOutcome::Unknown {
                    raw_text: "[unk]".into(),
                },
            )),
            Some(endpoint),
            None,
        )
        .await;
        let failure_report = rio
            .wait_until_ready(&mut fixture.observations, WAIT)
            .await
            .unwrap_err();
        let evidence: Value = serde_json::from_str(
            failure_report
                .strip_prefix("keyless Rio readiness failed: ")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(evidence["endpoint"], endpoint.to_string());
        assert_eq!(evidence["child_pid"], pid);
        assert_eq!(evidence["child_before_cleanup"]["status"], "running");
        assert_eq!(evidence["handshake"]["endpoint"], endpoint.to_string());
        assert_eq!(evidence["handshake"]["stage"], "hello_response");
        if failure == "eof" {
            assert_eq!(evidence["handshake"]["error"]["kind"], "InvalidData");
            assert_eq!(evidence["handshake"]["error"]["message"], "invalid data");
        } else {
            assert_eq!(evidence["handshake"]["error"]["kind"], "deadline");
            assert_eq!(evidence["handshake"]["deadline_ms"], 1000);
        }
        eprintln!("{failure_report}");
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keyless_fixture_children_have_independent_listeners() {
    async fn attach(rio: &mut KeylessPeer) -> VoicePeer {
        let mut peer = VoicePeer::connect(rio.endpoint()).await.unwrap();
        send(
            &mut peer,
            json!({"type":"hello","request_id":1,"version":4}),
        )
        .await;
        assert_eq!(next(&mut peer).await["type"], "hello_reply");
        assert_eq!(next(&mut peer).await["type"], "status");
        send(
            &mut peer,
            json!({"type":"media_ready","request_id":2,"ready":true}),
        )
        .await;
        let reply = next(&mut peer).await;
        assert_eq!(reply["request_id"], 2);
        assert_eq!(reply["result"], "ok");
        assert_eq!(next(&mut peer).await["type"], "status");
        rio.require_running()
            .unwrap_or_else(|failure| panic!("{failure}"));
        peer
    }

    let Some(mut first) = start_keyless_peer() else {
        return;
    };
    let mut second = start_keyless_peer().expect("same configured keyless fixture");
    assert_ne!(first.endpoint(), second.endpoint());
    let mut first_socket = attach(&mut first).await;
    let mut second_socket = attach(&mut second).await;

    drop(first);
    assert!(timeout(WAIT, first_socket.read()).await.unwrap().is_err());
    send(&mut second_socket, json!({"type":"start","request_id":3})).await;
    let reply = next(&mut second_socket).await;
    assert_eq!(reply["request_id"], 3);
    assert_eq!(reply["result"], "ok");
    assert!(reply["operation_id"].is_string());
    second
        .require_running()
        .unwrap_or_else(|failure| panic!("{failure}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_radio_miss_round_trips_through_keyless_rio() {
    let Some(mut rio) = start_keyless_peer() else {
        return;
    };
    let endpoint = rio.endpoint();
    let mut fixture = Fixture::start_at(
        Box::new(IntentReturningBackend::new(
            kiki_speech::RecognitionOutcome::Unknown {
                raw_text: "[unk]".into(),
            },
        )),
        Some(endpoint),
        None,
    )
    .await;
    rio.wait_until_ready(&mut fixture.observations, WAIT)
        .await
        .unwrap_or_else(|failure| panic!("{failure}"));
    fixture
        .commands
        .send(DirectTestCommand::Start)
        .await
        .unwrap();
    fixture
        .observe(|value| value["type"] == "status" && value["operation_id"].is_string())
        .await;

    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx1 = bind_radio(handler);
    let snapshot = wiring.world_model.read().await;
    handler.on_joystick_button_down(&tx1).unwrap();
    drop(snapshot);
    let epoch = handler.latest_direct_epoch();
    fixture
        .observe(|value| value["test_edge_epoch"] == epoch)
        .await;
    assert!(fixture.local_events.events().iter().any(|(_, value)| {
        value["kind"] == "ptt_session_begin" && value["session_id"].is_string()
    }));
    pcm(&[0.25; 4_800]);
    handler.on_joystick_button_up(&tx1);
    pcm(&[]);
    fixture
        .observe(|value| value["type"] == "output_audio")
        .await;
    fixture
        .observe(|value| value["type"] == "output_done")
        .await;
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_estimated_playback_allows_next_keyless_rio_turn() {
    let Some(mut rio) = start_keyless_peer() else {
        return;
    };
    let endpoint = rio.endpoint();
    let (_mixer, writer, mut callbacks) =
        crate::audio::AudioMixer::new_with_timed_test_output(24_000);
    let handle = Arc::new(crate::audio::MixerHandle::new(writer));
    let mut fixture = Fixture::start_at(
        Box::new(IntentReturningBackend::new(
            kiki_speech::RecognitionOutcome::Unknown {
                raw_text: "[unk]".into(),
            },
        )),
        Some(endpoint),
        Some(timed_playback(&handle)),
    )
    .await;
    rio.wait_until_ready(&mut fixture.observations, WAIT)
        .await
        .unwrap_or_else(|failure| panic!("{failure}"));
    fixture
        .commands
        .send(DirectTestCommand::Start)
        .await
        .unwrap();
    let opened = fixture
        .observe(|value| value["type"] == "status" && value["operation_id"].is_string())
        .await;
    let operation = &opened["operation_id"];
    let wiring = fixture.app.wiring().unwrap();
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    let mut clock = cpal::StreamInstant::new(1, 0);
    for id in [1, 2] {
        handler.on_joystick_button_down(&tx4).unwrap();
        pcm(&[0.25; 480]);
        handler.on_joystick_button_up(&tx4);
        pcm(&[]);
        let output = fixture
            .observe(|value| value["type"] == "output_done")
            .await;
        assert_eq!(&output["operation_id"], operation);
        assert_eq!(output["output_id"], id);
        let source = output["final_samples"].as_u64().unwrap();
        let deadline = render_last_frame(&mut callbacks, &handle, 24_000, source, clock).await;
        clock = deadline.add(Duration::from_millis(1)).unwrap();
        render_at(&mut callbacks, clock);
        fixture
            .observe(|value| {
                value["type"] == "status"
                    && value["reason"] == "playback_progress"
                    && &value["operation_id"] == operation
                    && value["output_active"] == false
            })
            .await;
        clock = clock.add(Duration::from_millis(1)).unwrap();
    }
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_radio_release_cannot_consume_direct_capture_terminal() {
    let mut fixture = Fixture::start().await;
    let mut peer = fixture.connect(Some(A), 1, "shared_capture_order").await;
    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    let tx1 = bind_radio(handler);

    for (utterance, with_radio_release) in [(1, false), (2, true)] {
        handler.on_joystick_button_down(&tx4).unwrap();
        let start = next(&mut peer).await;
        assert_eq!(start["utterance_id"], utterance);
        grant(&mut peer, A, &start).await;
        pcm(&[0.25; 480]);
        let audio = next(&mut peer).await;
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(audio["utterance_id"], utterance);
        assert_eq!(decode_pcm(&audio["samples"]).unwrap(), [8191; 480]);
        handler.on_joystick_button_up(&tx4);
        if with_radio_release {
            let snapshot = wiring.world_model.read().await;
            handler.on_joystick_button_down(&tx1).unwrap();
            drop(snapshot);
            let epoch = handler.latest_direct_epoch();
            handler.on_joystick_button_up(&tx1);
            fixture
                .observe(|value| {
                    value["test_edge_epoch"] == epoch && value["test_edge_released"] == true
                })
                .await;
        }
        pcm(&[]);
        let end = next(&mut peer).await;
        assert_eq!(end["type"], "utterance_end");
        assert_eq!(end["utterance_id"], utterance);
        assert_eq!(end["final_samples"], 480);
        quiet(&mut peer).await;
    }
    drop(wiring);
    fixture.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guarded_integration_keeps_physical_routes_after_edge_overflow() {
    let mut fixture = Fixture::start_with_backend(Box::new(IntentReturningBackend::new(
        kiki_speech::RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".into(),
            confidence: 1.0,
            raw_text: "track while scan".into(),
        },
    )))
    .await;
    let mut peer = fixture.connect(None, 1, "overflow_idle").await;
    let wiring = fixture.app.wiring().unwrap();
    setup_jester_world(&wiring.world_model).await;
    let mut pcm = wiring
        .audio_capture
        .start_with_direct_test_callback()
        .unwrap();
    let handler = &wiring.ptt_handler;
    let tx4 = bind_direct_tx4(handler);
    let tx1 = bind_radio(handler);

    fixture.allow_edges.send_replace(false);
    fixture
        .observe(|value| value["test_edges_paused"] == true)
        .await;
    let first = handler.latest_direct_epoch();
    // Each forced press uses two entries in the 64-edge production queue.
    for _ in 0..34 {
        handler.on_joystick_button_down(&tx4).unwrap();
        handler.release_all();
    }
    fixture.allow_edges.send_replace(true);
    fixture
        .observe(|value| {
            value["test_edge_epoch"] == first + 32 && value["test_edge_released"] == true
        })
        .await;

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
        fixture.local_events.events().iter().any(|(_, value)| {
            value["kind"] == "tool_dispatched" && value["intent_id"] == "JESTER.RADAR_TWS"
        })
    })
    .await;
    quiet(&mut peer).await;

    fixture.status(&mut peer, Some(A), 1, "overflow_open").await;
    handler.on_joystick_button_down(&tx4).unwrap();
    let pending = next(&mut peer).await;
    let direct = handler.latest_direct_epoch();
    pcm(&[0.25; 480]);
    handler.on_joystick_button_up(&tx4);
    pcm(&[]);
    fixture
        .observe(|value| value["test_finished_epoch"] == direct)
        .await;
    fixture.allow_edges.send_replace(false);
    fixture
        .observe(|value| value["test_edges_paused"] == true)
        .await;
    for _ in 0..34 {
        handler.on_joystick_button_down(&tx1).unwrap();
        handler.release_all();
    }
    grant(&mut peer, A, &pending).await;
    fixture.allow_edges.send_replace(true);
    complete_input(&mut peer, 1).await;
    quiet(&mut peer).await;
    drop(wiring);
    fixture.finish().await;
}
