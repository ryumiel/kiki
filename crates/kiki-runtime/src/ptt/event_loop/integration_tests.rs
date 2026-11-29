use super::*;

use super::session::PttMutableState;
use super::test_support::{
    make_dispatcher, make_test_context, make_test_context_with_config, setup_comms_for_jester,
    DeterministicCheckpoint, IntentReturningBackend, PartialEmittingBackend, TestContextConfig,
};

use kiki_speech::RecognitionOutcome;
use std::time::Duration;

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn delayed_start_result_is_retired_by_a_later_physical_press() {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::Attachment;
    use tokio::io::{AsyncBufReadExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stream = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (_, writer) = stream.into_split();
    let (server, _) = listener.accept().await.unwrap();
    let mut server = BufReader::new(server);
    let (mut ctx, mut handles) = make_test_context();
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let button = JoystickButton {
        device_uuid: None,
        device_name: "test".into(),
        button_code: 4,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: button.clone(),
            display_name: "system".into(),
        }),
    );
    let (producer, batches) = TaggedProducer::new(8);
    let producer = Arc::new(producer);
    let (backend, entered, release) = super::test_support::DelayedStartBackend::new();
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: None,
            backend: Arc::new(backend),
            attachment: Attachment::new(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer,
            write_hold: None,
            peer: None,
            end_rx: None,
            drain_rx: None,
            output_notice: None,
            playback_done: None,
            reconnect_rx: None,
            reconnect_notice: None,
            disconnect_notice: None,
            idle: None,
            opened: None,
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: None,
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                "ws://127.0.0.1:9".into(),
            ),
            local_stop: None,
            local_task: None,
            direct_done: None,
            fallback_done: None,
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            confidence: 0.7,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.5; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), entered)
        .await
        .unwrap()
        .unwrap();
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    release.send(()).unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server.read_line(&mut String::new())
    )
    .await
    .is_err());
    producer.callback(&[0.0]);
    producer.callback(&vec![0.0; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server.read_line(&mut String::new())
    )
    .await
    .is_err());
    task.abort();
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn physical_tx4_start_is_accepted_by_keyless_v3_peer() {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::Attachment;
    let Some((_child, reader, writer)) = super::test_support::keyless_peer().await else {
        return;
    };
    let (mut ctx, mut handles) = make_test_context();
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 4,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: button.clone(),
            display_name: "test".into(),
        }),
    );
    let (producer, batches) = TaggedProducer::new(8);
    let producer = Arc::new(producer);
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    let backend = super::test_support::ExactStartBackend(RecognitionOutcome::Intent {
        id: "start conversation".into(),
        raw_text: "start conversation".into(),
        confidence: 0.9,
    });
    let (opened, open) = tokio::sync::oneshot::channel();
    let (direct_done, direct) = tokio::sync::oneshot::channel();
    let (fallback_done, _fallback) = tokio::sync::oneshot::channel();
    let (drain_tx, drain_rx) = tokio::sync::mpsc::channel(1);
    let (output_notice, mut output_events) = tokio::sync::mpsc::channel(2);
    let (playback_done, playback) = tokio::sync::oneshot::channel();
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: None,
            backend: Arc::new(backend),
            attachment: Attachment::after_handshake(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer,
            write_hold: None,
            peer: Some(super::fixture_input::PeerInput::new(reader)),
            end_rx: None,
            drain_rx: Some(Arc::new(TokioMutex::new(drain_rx))),
            output_notice: Some(output_notice),
            playback_done: Some(playback_done),
            reconnect_rx: None,
            reconnect_notice: None,
            disconnect_notice: None,
            idle: None,
            opened: Some(opened),
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: None,
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                "ws://127.0.0.1:9".into(),
            ),
            local_stop: None,
            local_task: None,
            direct_done: Some(direct_done),
            fallback_done: Some(fallback_done),
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
            confidence: crate::settings::resolve_speech_confidence_threshold(
                &crate::settings::Settings {
                    speech_recognition_confidence_threshold: 0.7,
                    ..Default::default()
                },
            ),
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let fixture = ctx.fixture_input.as_ref().unwrap().clone();
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.6; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    let operation = tokio::time::timeout(Duration::from_secs(2), open)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operation.len(), 32);
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.8; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    assert!(tokio::time::timeout(Duration::from_secs(2), direct)
        .await
        .unwrap()
        .unwrap());
    tokio::time::timeout(Duration::from_secs(2), output_events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        fixture
            .lock()
            .await
            .attachment
            .output_drain_fact()
            .is_some(),
        "output_done alone must not retire output"
    );
    drain_tx.send(()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), playback)
        .await
        .unwrap()
        .unwrap();
    assert!(fixture
        .lock()
        .await
        .attachment
        .output_drain_fact()
        .is_none());
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.8; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), output_events.recv())
        .await
        .unwrap()
        .unwrap();
    task.abort();
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn physical_radio_miss_completes_on_keyless_v3_peer() {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::Attachment;
    let Some((_child, reader, writer)) = super::test_support::keyless_peer().await else {
        return;
    };
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Unknown {
            raw_text: "unrecognised".into(),
        })),
        ..Default::default()
    };
    let (mut ctx, mut handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let tx4 = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 4,
    };
    let tx1 = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: tx4.clone(),
            display_name: "system".into(),
        }),
    );
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: tx1.clone(),
            display_name: "radio".into(),
        }),
    );
    let (producer, batches) = TaggedProducer::new(16);
    let producer = Arc::new(producer);
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    let (opened, open) = tokio::sync::oneshot::channel();
    let (fallback_done, fallback) = tokio::sync::oneshot::channel();
    let backend = super::test_support::ExactStartBackend(RecognitionOutcome::Intent {
        id: "start conversation".into(),
        raw_text: "start conversation".into(),
        confidence: 0.9,
    });
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: None,
            backend: Arc::new(backend),
            attachment: Attachment::after_handshake(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer,
            write_hold: None,
            peer: Some(super::fixture_input::PeerInput::new(reader)),
            end_rx: None,
            drain_rx: None,
            output_notice: None,
            playback_done: None,
            reconnect_rx: None,
            reconnect_notice: None,
            disconnect_notice: None,
            idle: None,
            opened: Some(opened),
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: None,
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                "ws://127.0.0.1:9".into(),
            ),
            local_stop: None,
            local_task: None,
            direct_done: None,
            fallback_done: Some(fallback_done),
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
            confidence: crate::settings::resolve_speech_confidence_threshold(
                &crate::settings::Settings {
                    speech_recognition_confidence_threshold: 0.7,
                    ..Default::default()
                },
            ),
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    handler.on_joystick_button_down(&tx4).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.5; 480]);
    handler.on_joystick_button_up(&tx4);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), open)
            .await
            .unwrap()
            .unwrap()
            .len(),
        32
    );
    handler.on_joystick_button_down(&tx1).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.event_sink.events().iter().any(|(channel, value)| {
                channel == "voice-session" && value["kind"] == "ptt_session_begin"
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handles
        .audio_chunk_tx
        .send(vec![20_000; 480])
        .await
        .unwrap();
    handles
        .audio_chunk_16k_tx
        .send(vec![20_000; 320])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.audio_chunk_tx.capacity() == 100
                && handles.audio_chunk_16k_tx.capacity() == 256
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handler.on_joystick_button_up(&tx1);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    assert!(tokio::time::timeout(Duration::from_secs(2), fallback)
        .await
        .unwrap()
        .unwrap());
    task.abort();
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn idle_radio_command_dispatches_locally_without_v3_media() {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::Attachment;
    use tokio::io::{AsyncBufReadExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (_, writer) = client.into_split();
    let (socket, _) = listener.accept().await.unwrap();
    let mut socket = BufReader::new(socket);
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".into(),
            confidence: 1.0,
            raw_text: "track while scan".into(),
        })),
        ..Default::default()
    };
    let (mut ctx, mut handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: button.clone(),
            display_name: "radio".into(),
        }),
    );
    let (producer, batches) = TaggedProducer::new(8);
    let producer = Arc::new(producer);
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    let backend = super::test_support::ExactStartBackend(RecognitionOutcome::Unknown {
        raw_text: String::new(),
    });
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: None,
            backend: Arc::new(backend),
            attachment: Attachment::new(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer,
            write_hold: None,
            peer: None,
            end_rx: None,
            drain_rx: None,
            output_notice: None,
            playback_done: None,
            reconnect_rx: None,
            reconnect_notice: None,
            disconnect_notice: None,
            idle: None,
            opened: None,
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: None,
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                "ws://127.0.0.1:9".into(),
            ),
            local_stop: None,
            local_task: None,
            direct_done: None,
            fallback_done: None,
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
            confidence: crate::settings::resolve_speech_confidence_threshold(
                &crate::settings::Settings {
                    speech_recognition_confidence_threshold: 0.7,
                    ..Default::default()
                },
            ),
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.5; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.event_sink.events().iter().any(|(channel, value)| {
                channel == "action-outcome" && value["kind"] == "tool_dispatched"
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        socket.read_line(&mut String::new())
    )
    .await
    .is_err());
    task.abort();
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn private_overflow_orphan_does_not_route_valid_radio_as_tx4() {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::Attachment;
    use tokio::io::{AsyncBufReadExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (_, writer) = client.into_split();
    let (socket, _) = listener.accept().await.unwrap();
    let mut socket = BufReader::new(socket);
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".into(),
            confidence: 1.0,
            raw_text: "track while scan".into(),
        })),
        ..Default::default()
    };
    let (mut ctx, mut handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: button.clone(),
            display_name: "radio".into(),
        }),
    );
    let (producer, batches) = TaggedProducer::new(8);
    let producer = Arc::new(producer);
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    let backend = super::test_support::ExactStartBackend(RecognitionOutcome::Unknown {
        raw_text: String::new(),
    });
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: None,
            backend: Arc::new(backend),
            attachment: Attachment::new(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer,
            write_hold: None,
            peer: None,
            end_rx: None,
            drain_rx: None,
            output_notice: None,
            playback_done: None,
            reconnect_rx: None,
            reconnect_notice: None,
            disconnect_notice: None,
            idle: None,
            opened: None,
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: None,
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                "ws://127.0.0.1:9".into(),
            ),
            local_stop: None,
            local_task: None,
            direct_done: None,
            fallback_done: None,
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
            confidence: crate::settings::resolve_speech_confidence_threshold(
                &crate::settings::Settings {
                    speech_recognition_confidence_threshold: 0.7,
                    ..Default::default()
                },
            ),
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let old = JoystickButton {
        device_uuid: Some("old".into()),
        device_name: "old".into(),
        button_code: 4,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: old.clone(),
            display_name: "old".into(),
        }),
    );
    for _ in 0..5 {
        handler.on_joystick_button_down(&old).unwrap();
        handler.release_all();
    }
    assert!(handler.test_edges_lost());
    let fixture = ctx.fixture_input.as_ref().unwrap().clone();
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if fixture.lock().await.resolved_edge >= 4 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for _ in 0..4 {
        assert_eq!(phases.recv().await, Some(false));
    }
    let held = fixture.lock().await;
    handler.on_joystick_button_down(&button).unwrap();
    drop(held);
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.5; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.event_sink.events().iter().any(|(channel, value)| {
                channel == "action-outcome" && value["kind"] == "tool_dispatched"
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        socket.read_line(&mut String::new())
    )
    .await
    .is_err());
    task.abort();
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn open_physical_tx4_sends_only_new_epoch_pcm() {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::{decode_pcm, Attachment};
    use futures_util::StreamExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (client_reader, client_writer) = client.into_split();
    let (server, _) = listener.accept().await.unwrap();
    let (server_reader, mut server_writer) = server.into_split();
    let mut server_reader = BufReader::new(server_reader);
    let local_backend = IntentReturningBackend::new(RecognitionOutcome::Unknown {
        raw_text: "unrecognised".into(),
    });
    let local_outcome = local_backend.outcome_handle();
    let (mut ctx, mut handles) = make_test_context_with_config(TestContextConfig {
        backend: Box::new(local_backend),
        ..Default::default()
    });
    setup_comms_for_jester(&ctx).await;
    let bridge_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fallback_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    ctx.bridge_client
        .lock()
        .await
        .set_test_connect_url(format!("ws://{}", bridge_listener.local_addr().unwrap()));
    crate::bridge::stream::BridgeClient::connect_in_background(&ctx.bridge_client).await;
    let (bridge_socket, _) = tokio::time::timeout(Duration::from_secs(2), bridge_listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut bridge_socket = tokio_tungstenite::accept_async(bridge_socket)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if ctx.bridge_client.lock().await.is_connected_and_alive() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 4,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: button.clone(),
            display_name: "test".into(),
        }),
    );
    let radio_button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: radio_button.clone(),
            display_name: "radio".into(),
        }),
    );
    let (producer, mut source_batches) = TaggedProducer::new(16);
    let (relay, batches) = tokio::sync::mpsc::channel(16);
    let relay_copy = relay.clone();
    // Model an old callback tail outside the acknowledged Start prefix. It is
    // never fed to phrase recognition and retains its original epoch/sequence.
    let held_old = crate::audio::capture::TaggedBatch::Samples(2, 1, vec![0.2; 480]);
    let relay_task = tokio::spawn(async move {
        while let Some(batch) = source_batches.recv().await {
            if relay_copy.send(batch).await.is_err() {
                break;
            }
        }
    });
    let producer = Arc::new(producer);
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    let (opened, open) = tokio::sync::oneshot::channel();
    let backend = super::test_support::ExactStartBackend(RecognitionOutcome::Intent {
        id: "start conversation".into(),
        raw_text: "start conversation".into(),
        confidence: 0.9,
    });
    let (drained, mut drained_rx) = tokio::sync::mpsc::channel(4);
    let (playback_tx, playback_rx) = tokio::sync::mpsc::channel(1);
    let (output_notice, mut output_events) = tokio::sync::mpsc::channel(2);
    let (end_tx, end_rx) = tokio::sync::mpsc::channel(1);
    let (idle_tx, mut idle) = tokio::sync::oneshot::channel();
    let (reconnect_tx, reconnect_rx) = tokio::sync::mpsc::channel(1);
    let (reconnect_notice, mut reconnected) = tokio::sync::mpsc::channel(2);
    let (disconnect_notice, mut disconnected) = tokio::sync::mpsc::channel(2);
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: None,
            backend: Arc::new(backend),
            attachment: Attachment::new(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer: client_writer,
            write_hold: None,
            peer: Some(super::fixture_input::PeerInput::new(BufReader::new(
                client_reader,
            ))),
            end_rx: Some(Arc::new(TokioMutex::new(end_rx))),
            drain_rx: Some(Arc::new(TokioMutex::new(playback_rx))),
            output_notice: Some(output_notice),
            playback_done: None,
            reconnect_rx: Some(Arc::new(TokioMutex::new(reconnect_rx))),
            reconnect_notice: Some(reconnect_notice),
            disconnect_notice: Some(disconnect_notice),
            idle: Some(idle_tx),
            opened: Some(opened),
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: Some(drained),
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                format!("ws://{}", fallback_listener.local_addr().unwrap()),
            ),
            local_stop: None,
            local_task: None,
            direct_done: None,
            fallback_done: None,
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
            confidence: crate::settings::resolve_speech_confidence_threshold(
                &crate::settings::Settings {
                    speech_recognition_confidence_threshold: 0.7,
                    ..Default::default()
                },
            ),
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let fixture_gate = ctx.fixture_input.as_ref().unwrap().clone();
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    handler.on_joystick_button_down(&radio_button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.event_sink.events().iter().any(|(channel, value)| {
                channel == "voice-session" && value["kind"] == "ptt_session_begin"
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handles
        .audio_chunk_tx
        .send(vec![20_000; 480])
        .await
        .unwrap();
    handles
        .audio_chunk_16k_tx
        .send(vec![20_000; 320])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.audio_chunk_tx.capacity() == 100
                && handles.audio_chunk_16k_tx.capacity() == 256
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handler.on_joystick_button_up(&radio_button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.event_sink.events().iter().any(|(channel, value)| {
                channel == "voice-session" && value["kind"] == "ptt_session_end"
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), bridge_socket.next())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fallback_listener.accept())
            .await
            .is_err()
    );
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.1; 480]);
    assert!(tokio::time::timeout(
        Duration::from_millis(50),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    let mut line = String::new();
    server_reader.read_line(&mut line).await.unwrap();
    let start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(start["type"], "start");
    let op = "0123456789abcdef0123456789abcdef";
    let reply = serde_json::json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let status = serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
    for frame in [reply, status] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        server_writer.write_all(&bytes).await.unwrap();
    }
    assert_eq!(open.await.unwrap(), op);
    relay.send(held_old).await.unwrap();
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let utterance: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(utterance["type"], "utterance_start");
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.8; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), drained_rx.recv())
        .await
        .unwrap()
        .unwrap();
    let replacement = JoystickButton {
        device_uuid: Some("other-device".into()),
        device_name: "other".into(),
        button_code: 4,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: replacement.clone(),
            display_name: "replacement".into(),
        }),
    );
    handler.on_joystick_button_down(&replacement).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.3; 480]);
    handler.release_all();
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: button.clone(),
            display_name: "test".into(),
        }),
    );
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.6; 480]);
    let grant = serde_json::json!({"type":"reply","request_id":utterance["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let audio: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(audio["type"], "input_audio");
    assert_eq!(audio["start_sample"], 0);
    let pcm = decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap();
    assert_eq!(pcm, vec![(0.8_f32 * 32_767.0) as i16; 480]);
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let live: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(live["type"], "input_audio");
    assert_eq!(live["start_sample"], 480);
    let live_pcm = decode_pcm(live["pcm_base64"].as_str().unwrap()).unwrap();
    assert_eq!(live_pcm, vec![(0.6_f32 * 32_767.0) as i16; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let end: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(end["type"], "utterance_end");
    assert_eq!(end["final_samples"], 960);
    let end_reply = serde_json::json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&end_reply).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    // A completed direct press must settle after an unrelated, fully handled radio press.
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let pending_a: serde_json::Value = serde_json::from_str(&line).unwrap();
    let a_edge = handler.test_latest_edge();
    assert_eq!(pending_a["type"], "utterance_start");
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.4; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), async {
        while drained_rx.recv().await.unwrap() != a_edge {}
    })
    .await
    .unwrap();
    handler.on_joystick_button_down(&radio_button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.2; 480]);
    handler.on_joystick_button_up(&radio_button);
    producer.callback(&[0.0]);
    assert_eq!(phases.recv().await, Some(false));
    let grant_a = serde_json::json!({"type":"reply","request_id":pending_a["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant_a).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    for expected in ["input_audio", "utterance_end"] {
        line.clear();
        tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
            expected
        );
    }
    // Overflow unrelated accepted B records; no later physical edge is needed for A's grant.
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let isolated_a: serde_json::Value = serde_json::from_str(&line).unwrap();
    let isolated_id = handler.test_latest_edge();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.4; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), async {
        while drained_rx.recv().await.unwrap() != isolated_id {}
    })
    .await
    .unwrap();
    let held = fixture_gate.lock().await;
    for _ in 0..5 {
        handler.on_joystick_button_down(&radio_button).unwrap();
        handler.release_all();
    }
    assert!(handler.test_edges_lost());
    let grant = serde_json::json!({"type":"reply","request_id":isolated_a["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    drop(held);
    for expected in ["input_audio", "utterance_end"] {
        line.clear();
        tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
            expected
        );
    }
    for _ in 0..4 {
        assert_eq!(phases.recv().await, Some(false));
    }
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let early_start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(early_start["type"], "utterance_start");
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.4; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    let held_dispatch = fixture_gate.lock().await;
    handler.on_joystick_button_down(&button).unwrap();
    // The old Finished and new callback bytes arrive before the second down is dispatched.
    producer.callback(&[0.0]);
    producer.callback(&vec![0.6; 480]);
    let grant = serde_json::json!({"type":"reply","request_id":early_start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    drop(held_dispatch);
    assert_eq!(phases.recv().await, Some(true));
    for (offset, expected) in [(0, 0.4_f32), (480, 0.6_f32)] {
        line.clear();
        tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        let audio: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(audio["start_sample"], offset);
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
            vec![(expected * 32_767.0) as i16; 480]
        );
    }
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let early_end: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(early_end["type"], "utterance_end");
    assert_eq!(early_end["final_samples"], 960);
    let reply = serde_json::json!({"type":"reply","request_id":early_end["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&reply).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    // Keep the accepted old-generation press queued while replacing the same operation.
    let mut held_fixture = fixture_gate.lock().await;
    handler.on_joystick_button_down(&button).unwrap();
    producer.callback(&[0.0]);
    producer.callback(&vec![0.4; 480]);
    handler.on_joystick_button_up(&button);
    producer.callback(&[0.0]);
    held_fixture.retire_peer().await;
    let address = listener.local_addr().unwrap();
    let server_handshake = async {
        let (replacement, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = replacement.into_split();
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let hello: serde_json::Value = serde_json::from_str(&line).unwrap();
        let hello_reply = serde_json::json!({"type":"hello_reply","request_id":hello["request_id"],"version":3,"result":"ok","mode":"general","reason":"accepted"});
        let status = serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":3,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
        for frame in [hello_reply, status] {
            let mut bytes = serde_json::to_vec(&frame).unwrap();
            bytes.push(b'\n');
            writer.write_all(&bytes).await.unwrap();
        }
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let ready: serde_json::Value = serde_json::from_str(&line).unwrap();
        (reader, writer, ready)
    };
    let (_, (reader, writer, ready)) =
        tokio::join!(held_fixture.reconnect(address), server_handshake);
    server_reader = reader;
    server_writer = writer;
    assert_eq!(ready["type"], "media_ready");
    drop(held_fixture);
    assert!(disconnected.recv().await.is_some());
    assert_eq!(reconnected.recv().await.unwrap().as_deref(), Some(op));
    assert_eq!(phases.recv().await, Some(true));
    assert_eq!(phases.recv().await, Some(false));
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    let ready_reply = serde_json::json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&ready_reply).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    handler.on_joystick_button_down(&radio_button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles
                .event_sink
                .events()
                .iter()
                .filter(|(channel, value)| {
                    channel == "voice-session" && value["kind"] == "ptt_session_begin"
                })
                .count()
                >= 2
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handles
        .audio_chunk_tx
        .send(vec![20_000; 480])
        .await
        .unwrap();
    handles
        .audio_chunk_16k_tx
        .send(vec![20_000; 320])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.audio_chunk_tx.capacity() == 100
                && handles.audio_chunk_16k_tx.capacity() == 256
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handler.on_joystick_button_up(&radio_button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let fallback: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(fallback["type"], "utterance_start");
    assert_eq!(fallback["context"]["recipient_class"], "Jester");
    let grant = serde_json::json!({"type":"reply","request_id":fallback["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let fallback_audio: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(fallback_audio["type"], "input_audio");
    assert!(decode_pcm(fallback_audio["pcm_base64"].as_str().unwrap())
        .unwrap()
        .iter()
        .all(|sample| *sample > 20_000));
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let fallback_end: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(fallback_end["type"], "utterance_end");
    let reply = serde_json::json!({"type":"reply","request_id":fallback_end["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&reply).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    let output = serde_json::json!({"type":"output_audio","operation_id":op,"output_id":1,"start_sample":0,"pcm_base64":"AQD+//9/"});
    let done =
        serde_json::json!({"type":"output_done","operation_id":op,"output_id":1,"final_samples":3});
    for frame in [output, done] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        server_writer.write_all(&bytes).await.unwrap();
    }
    tokio::time::timeout(Duration::from_secs(2), output_events.recv())
        .await
        .unwrap()
        .unwrap();
    handler.on_joystick_button_down(&radio_button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles
                .event_sink
                .events()
                .iter()
                .filter(|(channel, value)| {
                    channel == "voice-session" && value["kind"] == "ptt_session_begin"
                })
                .count()
                >= 3
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handles
        .audio_chunk_tx
        .send(vec![20_000; 480])
        .await
        .unwrap();
    handles
        .audio_chunk_16k_tx
        .send(vec![20_000; 320])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.audio_chunk_tx.capacity() == 100
                && handles.audio_chunk_16k_tx.capacity() == 256
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handler.on_joystick_button_up(&radio_button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let busy_start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(busy_start["type"], "utterance_start");
    let busy = serde_json::json!({"type":"reply","request_id":busy_start["request_id"],"result":"busy","operation_id":op,"reason":"fallback_busy"});
    let mut bytes = serde_json::to_vec(&busy).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    playback_tx.send(()).await.unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let playback: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(playback["type"], "playback");
    assert_eq!(playback["state"], "complete");
    assert_eq!(playback["played_samples"], 3);
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    // A provider abort must settle its tagged terminal without playback.complete.
    for frame in [
        serde_json::json!({"type":"output_audio","operation_id":op,"output_id":2,"start_sample":0,"pcm_base64":"AQD+//9/"}),
        serde_json::json!({"type":"output_abort","operation_id":op,"output_id":2,"reason":"cancelled"}),
        serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":3,"input_active":false,"output_active":false,"reason":"connected","mode":"general"}),
    ] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        server_writer.write_all(&bytes).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let after_abort: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(after_abort["type"], "utterance_start");
    let grant = serde_json::json!({"type":"reply","request_id":after_abort["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    producer.callback(&[0.0]);
    producer.callback(&vec![0.2; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    for expected in ["input_audio", "utterance_end"] {
        line.clear();
        tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
            expected
        );
    }
    *local_outcome.lock().unwrap() = RecognitionOutcome::Intent {
        id: "JESTER.RADAR_TWS".into(),
        raw_text: "track while scan".into(),
        confidence: 1.0,
    };
    handler.on_joystick_button_down(&radio_button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles
                .event_sink
                .events()
                .iter()
                .filter(|(channel, value)| {
                    channel == "voice-session" && value["kind"] == "ptt_session_begin"
                })
                .count()
                >= 4
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handles
        .audio_chunk_tx
        .send(vec![20_000; 480])
        .await
        .unwrap();
    handles
        .audio_chunk_16k_tx
        .send(vec![20_000; 320])
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.audio_chunk_tx.capacity() == 100
                && handles.audio_chunk_16k_tx.capacity() == 256
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handler.on_joystick_button_up(&radio_button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if handles.event_sink.events().iter().any(|(channel, value)| {
                channel == "action-outcome" && value["kind"] == "tool_dispatched"
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let forced_start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(forced_start["type"], "utterance_start");
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    let held_dispatch = fixture_gate.lock().await;
    handler.release_all();
    let wrong = serde_json::json!({"type":"reply","request_id":forced_start["request_id"],"result":"ok","operation_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","reason":"accepted"});
    let mut bytes = serde_json::to_vec(&wrong).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    let grant = serde_json::json!({"type":"reply","request_id":forced_start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    drop(held_dispatch);
    assert_eq!(phases.recv().await, Some(false));
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
        "input_abort"
    );
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let timeout_start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(timeout_start["type"], "utterance_start");
    assert_eq!(phases.recv().await, Some(true));
    let grant = serde_json::json!({"type":"reply","request_id":timeout_start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    producer.callback(&[0.0]);
    producer.callback(&vec![0.7; 480]);
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
        "input_audio"
    );
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    // No producer release acknowledgement: the admitted turn must abort.
    line.clear();
    tokio::time::timeout(Duration::from_secs(3), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
        "input_abort"
    );
    // Stall after selecting an audio frame but before its first socket byte.
    let write_hold = Arc::new(super::fixture_input::WriteHold::default());
    write_hold
        .armed
        .store(true, std::sync::atomic::Ordering::Release);
    fixture_gate.lock().await.write_hold = Some(write_hold.clone());
    handler.on_joystick_button_down(&button).unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let held_start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(held_start["type"], "utterance_start");
    assert_eq!(phases.recv().await, Some(true));
    let grant = serde_json::json!({"type":"reply","request_id":held_start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&grant).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    producer.callback(&[0.0]);
    producer.callback(&vec![0.3; 480]);
    tokio::time::timeout(Duration::from_secs(2), write_hold.entered.notified())
        .await
        .unwrap();
    handler.release_all();
    write_hold.release.notify_one();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
        "input_abort"
    );
    assert_eq!(phases.recv().await, Some(false));
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    end_tx.send(()).await.unwrap();
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    let end: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(end["type"], "end");
    assert_eq!(end["operation_id"], op);
    let stale = serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
    let mut bytes = serde_json::to_vec(&stale).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(100), &mut idle)
        .await
        .is_err());
    assert!(fixture_gate.lock().await.operation.is_none());
    let reply = serde_json::json!({"type":"reply","request_id":end["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let idle_status = serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
    for frame in [reply, idle_status] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        server_writer.write_all(&bytes).await.unwrap();
    }
    tokio::time::timeout(Duration::from_secs(2), idle)
        .await
        .unwrap()
        .unwrap();
    server_writer.shutdown().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), disconnected.recv())
        .await
        .unwrap()
        .unwrap();
    reconnect_tx
        .send(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (replacement, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let (replacement_reader, replacement_writer) = replacement.into_split();
    server_reader = BufReader::new(replacement_reader);
    server_writer = replacement_writer;
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let hello: serde_json::Value = serde_json::from_str(&line).unwrap();
    let hello_reply = serde_json::json!({"type":"hello_reply","request_id":hello["request_id"],"version":3,"result":"ok","mode":"general","reason":"accepted"});
    let idle_status = serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
    for frame in [hello_reply, idle_status] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        server_writer.write_all(&bytes).await.unwrap();
    }
    line.clear();
    server_reader.read_line(&mut line).await.unwrap();
    let ready: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(ready["type"], "media_ready");
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), reconnected.recv())
            .await
            .unwrap()
            .unwrap(),
        None
    );
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    let ready_reply = serde_json::json!({"type":"reply","request_id":ready["request_id"],"result":"ok","operation_id":null,"reason":"accepted"});
    let mut bytes = serde_json::to_vec(&ready_reply).unwrap();
    bytes.push(b'\n');
    server_writer.write_all(&bytes).await.unwrap();
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.0; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    assert!(tokio::time::timeout(
        Duration::from_millis(100),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.5; 480]);
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), server_reader.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&line).unwrap()["type"],
        "start"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), bridge_socket.next())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fallback_listener.accept())
            .await
            .is_err()
    );
    relay_task.abort();
    task.abort();
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn desktop_quit_joins_ptt_and_bridge_without_publishing_held_preroll() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let gate = Arc::new(crate::audio::DesktopAdmission::default());
    let (control, mut controls) = tokio::sync::mpsc::channel(4);
    let (chunks, _chunk_rx) = tokio::sync::mpsc::channel(4);
    let writer = tokio::spawn(std::future::pending());
    let writer_status = writer.abort_handle();
    {
        let mut bridge = ctx.bridge_client.lock().await;
        bridge.set_desktop_audio_admission(gate.clone());
        bridge.install_writer(control, chunks, writer);
    }

    let (preroll, held_preroll) = tokio::sync::oneshot::channel();
    handles.audio_source.set_preroll_checkpoint(move || {
        preroll.send(()).unwrap();
    });
    let world = ctx.world_model.clone();
    let world_guard = world.write().await;
    let speech = ctx.speech_handle.clone();
    let events = ctx.ptt_handler.get_event_tx();
    let (quit, retiring) = watch::channel(false);
    let ptt = tokio::spawn(run_desktop_ptt_event_loop(ctx, retiring));
    events
        .send(PttEvent::Pressed(PttTxSlot::TX1))
        .await
        .unwrap();
    held_preroll.await.unwrap();

    assert!(gate.close());
    quit.send_replace(true);
    assert!(tokio::time::timeout(Duration::from_secs(2), ptt)
        .await
        .unwrap()
        .unwrap());
    drop(world_guard);
    assert!(writer_status.is_finished());
    assert!(controls.try_recv().is_err());
    assert!(speech.shutdown_confirmed().await);
}

#[tokio::test]
async fn application_retiring_ptt_dispatch_does_not_start_capture() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();
    let admission = crate::application::HeadlessAdmission::retiring_for_test();
    dispatch_event(
        &ctx,
        &dispatcher,
        PttEvent::Pressed(PttTxSlot::TX1),
        &mut state,
        Some(&admission),
    )
    .await;
    let running = handles.audio_source.is_running();
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    ctx.speech_handle.shutdown().await;
    assert!(!running, "headless PTT started capture after Quit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn application_ptt_acquisition_does_not_hold_the_tokio_worker() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let (ctx, handles) = make_test_context();
    let (admission, quit) = HeadlessAdmission::ready_for_test();
    let (entered, started) = tokio::sync::oneshot::channel();
    let (release, held) = std::sync::mpsc::channel();
    let acquisition_finished = Arc::new(AtomicBool::new(false));
    handles.audio_source.set_before_start({
        let acquisition_finished = acquisition_finished.clone();
        move || {
            entered.send(()).unwrap();
            let _ = held.recv_timeout(Duration::from_secs(2));
            acquisition_finished.store(true, Ordering::Release);
        }
    });
    let ptt = tokio::spawn(async move {
        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();
        dispatch_event(
            &ctx,
            &dispatcher,
            PttEvent::Pressed(PttTxSlot::TX1),
            &mut state,
            Some(&admission),
        )
        .await;
        ctx.speech_handle.shutdown().await;
        state.active_session.is_none() && !state.headless_press_admitted
    });
    tokio::time::timeout(Duration::from_secs(1), started)
        .await
        .expect("PTT must request capture")
        .unwrap();
    quit();
    let worker_progress = tokio::time::timeout(
        Duration::from_secs(1),
        tokio::spawn(async { tokio::time::sleep(Duration::from_millis(1)).await }),
    )
    .await;
    let held_during_progress = !acquisition_finished.load(Ordering::Acquire);
    let _ = release.send(());

    assert!(matches!(worker_progress, Ok(Ok(()))));
    assert!(
        held_during_progress,
        "capture must not delay the Tokio clock"
    );
    assert!(ptt.await.unwrap(), "retired PTT press must not proceed");
}

#[tokio::test(flavor = "current_thread")]
async fn single_begin_emission_per_press_sequence() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let session_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, _)| ch == "voice-session")
        .collect();

    let begin_count = session_events
        .iter()
        .filter(|(_, payload)| {
            payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
        })
        .count();
    let end_count = session_events
        .iter()
        .filter(|(_, payload)| {
            payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();

    assert_eq!(begin_count, 1);
    assert_eq!(end_count, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn no_duplicate_begin_under_coalesced_events() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;

    let event_tx = ctx.ptt_handler.get_event_tx();
    let events = ctx.ptt_handler.get_event_rx();
    let speech = ctx.speech_handle.clone();
    for event in [
        PttEvent::Pressed(PttTxSlot::TX1),
        PttEvent::Released(PttTxSlot::TX1),
        PttEvent::Pressed(PttTxSlot::TX1),
    ] {
        event_tx.send(event).await.unwrap();
    }
    // Close the input after queueing one burst. The handler owns a sender, so
    // dropping the test sender alone cannot terminate the event loop.
    events.lock().await.close();
    let result = tokio::time::timeout(Duration::from_secs(2), run_ptt_event_loop(ctx)).await;
    speech.shutdown().await;
    result.expect("PTT loop must drain the closed input and exit");

    let kinds: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(channel, _)| channel == "voice-session")
        .filter_map(|(_, payload)| payload["kind"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(kinds, ["ptt_session_begin"]);
}

#[tokio::test(flavor = "current_thread")]
async fn timeout_before_release_ordering() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    let terminal_state = state
        .active_session
        .as_ref()
        .map(|session| session.terminal_state.clone())
        .expect("session should start");

    let transition = session::try_mark_timeout(&terminal_state);
    assert!(matches!(
        transition,
        session::TimeoutTransitionOutcome::MarkedTimedOut
    ));

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let end_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .collect();
    assert_eq!(end_events.len(), 1);
    assert_eq!(
        end_events[0]
            .1
            .get("timed_out")
            .and_then(|value| value.as_bool()),
        Some(true)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn release_before_timeout_ordering() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    let terminal_state = state
        .active_session
        .as_ref()
        .map(|session| session.terminal_state.clone())
        .expect("session should start");

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let late_timeout = session::try_mark_timeout(&terminal_state);
    assert!(matches!(
        late_timeout,
        session::TimeoutTransitionOutcome::AlreadyTerminal
    ));

    let end_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .collect();
    assert_eq!(end_events.len(), 1);
    assert_eq!(
        end_events[0]
            .1
            .get("timed_out")
            .and_then(|value| value.as_bool()),
        Some(false)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn exactly_once_completion_semantics_under_repeated_release() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let end_count = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
        })
        .count();

    assert_eq!(end_count, 1);
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_dispatch_emits_tool_blocked_on_action_outcome_channel() {
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".to_string(),
            confidence: 1.0,
            raw_text: "track while scan".to_string(),
        })),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let blocked_events: Vec<_> = events
        .iter()
        .filter(|(ch, payload)| {
            ch == "action-outcome"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_blocked")
        })
        .collect();
    assert!(!blocked_events.is_empty());
    assert!(blocked_events[0].1.get("blocked_reason").is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn blocked_flow_orders_final_before_blocked() {
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".to_string(),
            confidence: 1.0,
            raw_text: "track while scan".to_string(),
        })),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let final_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("recognition_final")
        })
        .expect("expected recognition_final");
    let blocked_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "action-outcome"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_blocked")
        })
        .expect("expected tool_blocked");

    assert!(final_idx < blocked_idx);
}

#[tokio::test(flavor = "current_thread")]
async fn emits_voice_session_channel_events_for_local_ptt_flow() {
    let (ctx, handles) = make_test_context();
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    assert!(events.iter().any(|(ch, payload)| {
        ch == "voice-session"
            && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_begin")
    }));
    assert!(events.iter().any(|(ch, payload)| {
        ch == "voice-session"
            && payload.get("kind").and_then(|v| v.as_str()) == Some("ptt_session_end")
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn recognition_final_precedes_action_outcome_on_new_channels() {
    let config = TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "JESTER.RADAR_TWS".to_string(),
            confidence: 1.0,
            raw_text: "track while scan".to_string(),
        })),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;

    let events = handles.event_sink.events();
    let final_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("recognition_final")
        })
        .expect("expected recognition_final on voice-session");
    let action_idx = events
        .iter()
        .position(|(ch, payload)| {
            ch == "action-outcome"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("tool_dispatched")
        })
        .expect("expected tool_dispatched on action-outcome");

    assert!(final_idx < action_idx);
}

#[tokio::test(flavor = "current_thread")]
async fn partials_emit_on_voice_session_channel() {
    assert_partial_delivery_before_release(false).await;
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn partials_emit_on_voice_session_channel_after_delayed_recognition() {
    assert_partial_delivery_before_release(true).await;
}

async fn assert_partial_delivery_before_release(delay_recognition: bool) {
    let backend = PartialEmittingBackend::new(vec!["hello".to_string(), "hello world".to_string()]);
    let (backend, checkpoint) = if delay_recognition {
        let (checkpoint, entered, release) = DeterministicCheckpoint::new();
        (
            backend.with_partial_checkpoint(checkpoint),
            Some((entered, release)),
        )
    } else {
        (backend, None)
    };
    let config = TestContextConfig {
        backend: Box::new(backend),
        ..Default::default()
    };
    let (ctx, mut handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    let session_id = state
        .active_session
        .as_ref()
        .expect("PTT session should be active")
        .session_state
        .session_id
        .clone();
    for _ in 0..4 {
        handles
            .audio_chunk_16k_tx
            .send(vec![2000; 640])
            .await
            .expect("speech actor should accept audio");
    }

    // This feedback is sent after the same task emits the voice-session payload.
    // Wait for delivery, not for an assumed amount of scheduler progress.
    let partial_delivery = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let super::super::feedback_event::PttFeedbackEvent::RecognitionPartial {
                session_id: observed_session,
                text,
            } = handles
                .feedback_rx
                .recv()
                .await
                .expect("PTT feedback should remain available")
            {
                if observed_session == session_id {
                    break text;
                }
            }
        }
    });
    tokio::pin!(partial_delivery);

    if let Some((entered, release)) = checkpoint {
        tokio::time::timeout(Duration::from_secs(2), entered)
            .await
            .expect("recognizer should reach the partial checkpoint")
            .expect("partial checkpoint should remain connected");
        assert!(futures_util::poll!(&mut partial_delivery).is_pending());
        // Elapsed time alone must not satisfy delivery while recognition is held.
        tokio::time::advance(Duration::from_millis(100)).await;
        assert!(futures_util::poll!(&mut partial_delivery).is_pending());
        release
            .send(())
            .expect("recognizer should still be waiting");
    }

    let partial_text = partial_delivery
        .await
        .expect("expected partial delivery before PTT release");
    assert_eq!(partial_text, "hello");

    let partial_events: Vec<_> = handles
        .event_sink
        .events()
        .into_iter()
        .filter(|(ch, payload)| {
            ch == "voice-session"
                && payload.get("kind").and_then(|v| v.as_str()) == Some("recognition_partial")
        })
        .collect();

    assert!(partial_events.iter().any(|(_, payload)| {
        payload["session_id"] == session_id && payload["text"] == partial_text
    }));

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
}

#[tokio::test(flavor = "current_thread")]
async fn partials_stop_after_session_end() {
    let config = TestContextConfig {
        backend: Box::new(PartialEmittingBackend::new(vec![
            "hello".to_string(),
            "hello world".to_string(),
        ])),
        ..Default::default()
    };
    let (ctx, handles) = make_test_context_with_config(config);
    setup_comms_for_jester(&ctx).await;
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();

    press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
    assert!(state.active_session.is_some());

    release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
    assert!(state.active_session.is_none());

    let events_at_end = handles.event_sink.events().len();
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;

    assert_eq!(handles.event_sink.events().len(), events_at_end);
}

/// A supplied recognition result enters the real PTT path. The final command is
/// serialized by VAICOM on loopback so these assertions need no running DCS.
#[tokio::test]
async fn flight_radio_check_release_audience_and_wire_packet() {
    use kiki_core::comms::CommsRecipient;
    use kiki_dcs::dcs_lua::{protocol::CommAudience, DcsCommand};
    use kiki_dcs::vaicom::{intents::execute_queued_comm, CommResult, VaicomClient, VaicomState};

    let catalog = kiki_core::intents::catalog::IntentCatalog::load_default().unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        check_legacy_mission_start_radio_packets(),
    )
    .await
    .unwrap();
    let mut literal_packet = None;
    #[derive(Clone, Copy, PartialEq)]
    enum Replacement {
        None,
        MissionAtRelease,
        PlayerAtRelease,
        MissionAfterQueue,
        PlayerAfterQueue,
        OtherMemberOnly,
        ReusedCallsign,
        RenamedMember,
        OffFrequencyMember,
        OtherMemberLeft,
        QualifiedExpired,
        LegacyOnly,
    }
    const PLAYER_ID: u64 = 11;
    const SAME_LABEL_WINGMAN_ID: u64 = 111;
    let same_label_flight = &[PLAYER_ID, SAME_LABEL_WINGMAN_ID][..];
    let ordinary = [
        (
            "flight radio check",
            same_label_flight,
            251.0,
            Some((true, 0)),
        ),
        (
            "enfield radio check",
            same_label_flight,
            251.0,
            Some((true, 0)),
        ),
        ("flight radio check", same_label_flight, 259.0, None),
        ("enfield radio check", same_label_flight, 259.0, None),
        ("flight radio check", &[12, 13][..], 251.0, Some((true, 0))),
        ("enfield radio check", &[12, 13][..], 251.0, Some((true, 0))),
        ("enfield radio check", &[13, 12][..], 251.0, Some((true, 0))),
        ("enfield radio check", &[12][..], 251.0, Some((true, 0))),
        (
            "enfield one two radio check",
            &[12, 13][..],
            251.0,
            Some((false, 12)),
        ),
        ("radio check", &[12][..], 251.0, Some((false, 12))),
        ("enfield radio check", &[22][..], 251.0, Some((true, 0))),
        ("enfield one two radio check", &[22][..], 251.0, None),
        ("enfield radio check", &[12, 13][..], 261.0, None),
        ("enfield one two radio check", &[12, 13][..], 261.0, None),
        ("enfield radio check", &[12, 13][..], 262.0, None),
        ("enfield one two radio check", &[12, 13][..], 262.0, None),
        ("enfield radio check", &[12, 13][..], 260.0, Some((true, 0))),
        (
            "enfield one two radio check",
            &[12, 13][..],
            260.0,
            Some((false, 12)),
        ),
    ]
    .into_iter()
    .map(|(words, members, mhz, expected)| (words, members, mhz, expected, Replacement::None));
    let replacement_cases = ["flight radio check", "enfield radio check"]
        .into_iter()
        .flat_map(|words| {
            [
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    None,
                    Replacement::MissionAtRelease,
                ),
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    None,
                    Replacement::PlayerAtRelease,
                ),
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    Some((true, 0)),
                    Replacement::MissionAfterQueue,
                ),
                (
                    words,
                    &[12, 13][..],
                    251.0,
                    Some((true, 0)),
                    Replacement::PlayerAfterQueue,
                ),
            ]
        });
    let numbered_cases = [
        Replacement::OtherMemberOnly,
        Replacement::ReusedCallsign,
        Replacement::RenamedMember,
        Replacement::OffFrequencyMember,
        Replacement::OtherMemberLeft,
        Replacement::QualifiedExpired,
        Replacement::LegacyOnly,
    ]
    .map(|change| {
        (
            "enfield one two radio check",
            &[12, 13][..],
            251.0,
            Some((false, 12)),
            change,
        )
    });
    for (words, members, release_mhz, expected, replacement) in
        ordinary.chain(replacement_cases).chain(numbered_cases)
    {
        let config = TestContextConfig {
            backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
                id: "COMMS.FLIGHT_RADIO_CHECK".into(),
                confidence: 1.0,
                raw_text: words.into(),
            })),
            ..Default::default()
        };
        let (ctx, mut handles) = make_test_context_with_config(config);
        setup_comms_for_jester(&ctx).await;
        let (binding, fence) = {
            let mut model = ctx.world_model.write().await;
            model.context.active("mission", Some("pilot"));
            let comms = model.comms.as_mut().unwrap();
            comms.roster_observed = true;
            comms.player.callsign = Some("Enfield11".into());
            comms.player.unit_id = Some(PLAYER_ID);
            comms.recipients.clear();
            for &id in members {
                comms.recipients.entry("Flight".into()).or_default().insert(
                    id,
                    CommsRecipient {
                        id,
                        callsign: if id == SAME_LABEL_WINGMAN_ID {
                            "Enfield 1-1".into()
                        } else {
                            format!("Enfield{id}")
                        },
                        freq: Some(251.0),
                        altfreq: match id {
                            PLAYER_ID => Some(vec![259.0]),
                            12 => Some(vec![260.0]),
                            _ => None,
                        },
                        ..Default::default()
                    },
                );
            }
            comms.recipients.entry("Allies".into()).or_default().insert(
                31,
                CommsRecipient {
                    id: 31,
                    callsign: "Springfield31".into(),
                    freq: Some(262.0),
                    ..Default::default()
                },
            );
            (
                model.context.lifecycle.binding(),
                model.context.dispatch_fence.clone(),
            )
        };
        ctx.core_runtime.write().await.context_fence = Some(fence.clone());

        let dispatcher = make_dispatcher(&ctx);
        let mut state = PttMutableState::default();
        press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
        assert!(state.active_session.is_some());
        ctx.world_model.write().await.comms.as_mut().unwrap().radios[0].frequency_mhz = release_mhz;
        {
            let mut model = ctx.world_model.write().await;
            match replacement {
                Replacement::MissionAtRelease => {
                    model.context.active("next mission", Some("pilot"));
                }
                Replacement::PlayerAtRelease => {
                    model.context.player_changed(Some("next player"));
                }
                _ => {}
            }
        }
        release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
        ctx.speech_handle.shutdown().await;
        let command = handles.dcs_cmd_rx.try_recv().ok();
        let Some((group, unit)) = expected else {
            assert!(command.is_none(), "{words} on {release_mhz}: {command:?}");
            continue;
        };
        let (command, expected_context) = match command {
            Some(DcsCommand::Bound {
                expected_context,
                command,
            }) => {
                assert!(group);
                assert_eq!(expected_context, binding);
                (Some(*command), Some(expected_context))
            }
            command => {
                assert!(!group);
                (command, None)
            }
        };
        let Some(DcsCommand::CommSend { payload, .. }) = command else {
            panic!("missing {words} on {release_mhz}");
        };
        assert!(handles.dcs_cmd_rx.try_recv().is_err(), "duplicate command");
        assert_eq!(
            payload.intent_id.as_deref(),
            Some("COMMS.FLIGHT_RADIO_CHECK")
        );
        let expected_audience = if group {
            Some(CommAudience::OwnFlight)
        } else if words == "enfield one two radio check" {
            Some(CommAudience::NumberedRadioCheck { unit_id: unit })
        } else {
            None
        };
        assert_eq!(payload.audience, expected_audience);
        assert!(serde_json::to_value(&payload)
            .unwrap()
            .get("audience")
            .is_none());

        let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client = VaicomClient::with_target(capture.local_addr().unwrap())
            .await
            .unwrap();
        let client = match expected_context {
            Some(expected) => client.with_context(fence, expected),
            None => client,
        };
        {
            let mut model = ctx.world_model.write().await;
            match replacement {
                Replacement::MissionAfterQueue => {
                    model.context.active("next mission", Some("pilot"));
                }
                Replacement::PlayerAfterQueue => {
                    model.context.player_changed(Some("next player"));
                }
                _ => {}
            }
            let comms = model.comms.as_mut().unwrap();
            let flight = comms.recipients.get_mut("Flight").unwrap();
            match replacement {
                Replacement::OtherMemberOnly => {
                    flight.remove(&12).unwrap();
                }
                Replacement::ReusedCallsign => {
                    let mut substitute = flight.remove(&12).unwrap();
                    substitute.id = 112;
                    flight.insert(112, substitute);
                }
                Replacement::RenamedMember => {
                    flight.get_mut(&12).unwrap().callsign = "Enfield14".into()
                }
                Replacement::OffFrequencyMember => {
                    let member = flight.get_mut(&12).unwrap();
                    member.freq = Some(299.0);
                    member.altfreq = None;
                }
                Replacement::OtherMemberLeft => {
                    flight.remove(&13).unwrap();
                }
                _ => {}
            }
            model.producer_context_enabled = replacement != Replacement::LegacyOnly;
            let source = model
                .sources
                .get_mut(kiki_api::world_model::SOURCE_VAICOM_STATE)
                .unwrap();
            source.connected = true;
            source.stale = false;
            let now = std::time::Instant::now();
            source.last_seen_at = Some(if replacement == Replacement::QualifiedExpired {
                now - Duration::from_secs(60)
            } else {
                now
            });
        }
        // A separately delivered legacy frame still contains the release-time member.
        let mut legacy: VaicomState = serde_json::from_value(serde_json::json!({
            "chunk2": {"radios": [{"name": "UHF", "freq": 251.0}], "playerunitid": PLAYER_ID},
            "chunk4": {"availablerecipients": {"Flight": [{"id_": 12, "callsign": "Enfield12", "freq": 251.0}]}}
        })).unwrap();
        legacy.last_update = Some(std::time::Instant::now());
        let legacy = (replacement != Replacement::OtherMemberLeft).then_some(&legacy);
        let (radio, registry, player_unit) =
            crate::runtime::worker_comm_snapshot(group, payload.audience, &ctx.world_model, legacy)
                .await;
        let result = execute_queued_comm(
            &client,
            &catalog,
            payload.intent_id.as_deref().unwrap(),
            &payload,
            &radio,
            &registry,
            player_unit,
        )
        .await;
        if matches!(
            replacement,
            Replacement::OtherMemberOnly
                | Replacement::ReusedCallsign
                | Replacement::RenamedMember
                | Replacement::OffFrequencyMember
                | Replacement::QualifiedExpired
        ) {
            let mut buf = [0; 8192];
            if matches!(result, Ok(CommResult::Executed)) {
                let len = tokio::time::timeout(Duration::from_secs(1), capture.recv(&mut buf))
                    .await
                    .unwrap()
                    .unwrap();
                panic!(
                    "unexpected radio-check packet: {}",
                    String::from_utf8_lossy(&buf[..len])
                );
            }
            assert!(matches!(result, Ok(CommResult::Blocked { .. })));
            assert!(
                matches!(capture.try_recv(&mut buf), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
            );
            continue;
        }
        if matches!(
            replacement,
            Replacement::MissionAfterQueue | Replacement::PlayerAfterQueue
        ) {
            assert!(
                matches!(result, Err(kiki_dcs::vaicom::CommError::VaicomError(ref reason)) if reason == "context_changed")
            );
            assert!(
                matches!(capture.try_recv(&mut [0; 8192]), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
            );
            continue;
        }
        assert_eq!(result.unwrap(), CommResult::Executed);
        let mut buf = [0; 8192];
        let size = tokio::time::timeout(Duration::from_secs(1), capture.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let packet: serde_json::Value = serde_json::from_slice(&buf[..size]).unwrap();
        assert_eq!(packet["selectunit"], unit);
        assert_eq!(packet["command"], 4021);
        assert_eq!(packet["parameters"], serde_json::json!([]));
        if group {
            assert_eq!(packet["selectrecipient"], "");
            assert_eq!(
                literal_packet.get_or_insert_with(|| packet.clone()),
                &packet
            );
        } else {
            assert_eq!(packet["selectrecipient"], "Enfield12");
        }
        assert!(
            matches!(capture.try_recv(&mut buf), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock)
        );
    }
}

async fn check_legacy_mission_start_radio_packets() {
    use crate::runtime::{run_vaicom_manager, VaicomManagerContext};
    use kiki_api::StreamBroadcaster;
    use kiki_dcs::dcs_bios::{DcsBiosParser, DcsControlCatalog};
    use kiki_dcs::dcs_lua::{protocol::CommAudience, DcsCommand};
    use kiki_dcs::vaicom::{MissionLifecycleEvent, VaicomClient, VaicomState, VaicomStateUpdate};
    use tokio::sync::{broadcast, mpsc};

    let words = "enfield one two radio check";
    let (ctx, mut handles) = make_test_context_with_config(TestContextConfig {
        backend: Box::new(IntentReturningBackend::new(RecognitionOutcome::Intent {
            id: "COMMS.FLIGHT_RADIO_CHECK".into(),
            confidence: 1.0,
            raw_text: words.into(),
        })),
        ..Default::default()
    });
    let capture = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = VaicomClient::with_target(capture.local_addr().unwrap())
        .await
        .unwrap();
    let (command_tx, command_rx) = mpsc::channel(1);
    let (updates, state_rx) = mpsc::channel(1);
    let (_events, event_rx) = mpsc::channel(1);
    let (radio_tx, _radio) = mpsc::channel(1);
    let (shutdown, shutdown_rx) = broadcast::channel(1);
    let stream = StreamBroadcaster::new(
        Box::new(DcsBiosParser::new()),
        "F-14B".into(),
        Box::new(DcsControlCatalog::new(Default::default())),
    );
    let mut frames = stream.subscribe();
    let manager = tokio::spawn(run_vaicom_manager(VaicomManagerContext {
        catalog: Arc::new(kiki_core::intents::catalog::IntentCatalog::load_default().unwrap()),
        vaicom_client: Arc::new(client),
        command_rx,
        state_rx,
        event_rx,
        world_model: ctx.world_model.clone(),
        stream_broadcaster: stream,
        radio_tx,
        shutdown: shutdown_rx,
    }));
    let dispatcher = make_dispatcher(&ctx);
    let mut state = PttMutableState::default();
    let mut frame: VaicomState = serde_json::from_value(serde_json::json!({
        "chunk1": {}, "chunk2": {"radios":[{"name":"UHF","freq":251.0}],
            "playercallsign":"Enfield11","playerunitid":11},
        "chunk3": {"missiontitle":"Offline fixture"},
        "chunk4":{"availablerecipients":{"Flight":[{"id_":12,"callsign":"Enfield12","freq":251.0}]}},
        "chunk5":{}, "chunk6":{}, "chunk7":{}, "chunk8":{}, "chunk9":{}, "chunk10":{}, "chunk11":{}
    })).unwrap();
    for retire_after_release in [true, false] {
        frame.last_update = Some(std::time::Instant::now());
        updates
            .send(VaicomStateUpdate::Snapshot(Box::new(frame.clone())))
            .await
            .unwrap();
        loop {
            let payload = frames.recv().await.unwrap().payload;
            if payload["kind"] == "comms" && payload["comms"]["roster_observed"] == true {
                break;
            }
        }
        press::handle_pressed(&ctx, PttTxSlot::TX1, &mut state, None).await;
        release::handle_released(&ctx, &dispatcher, PttTxSlot::TX1, &mut state).await;
        let command = handles.dcs_cmd_rx.try_recv().expect("numbered release");
        assert!(
            matches!(&command, DcsCommand::CommSend { payload, .. } if payload.audience == Some(CommAudience::NumberedRadioCheck { unit_id: 12 }))
        );
        if retire_after_release {
            updates
                .send(VaicomStateUpdate::Lifecycle(
                    MissionLifecycleEvent::MissionStart,
                ))
                .await
                .unwrap();
            while frames.recv().await.unwrap().payload["kind"] != "mission_start" {}
            let model = ctx.world_model.read().await;
            let comms = model.comms.as_ref().unwrap();
            assert!(!comms.roster_observed);
            assert_eq!(comms.recipients["Flight"][&12].callsign, "Enfield12");
            assert!(frame.is_fresh());
        }
        command_tx.send(command).await.unwrap();
        // Consuming the FIFO marker proves the worker finished the preceding command.
        command_tx
            .send(DcsCommand::Ping {
                id: "fixture-marker".into(),
            })
            .await
            .unwrap();
        drop(command_tx.reserve().await.unwrap());
        let mut packets = Vec::new();
        let mut buf = [0; 8192];
        while let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_millis(40), capture.recv(&mut buf)).await
        {
            let packet: serde_json::Value = serde_json::from_slice(&buf[..n]).unwrap();
            if packet["command"] == 4021 {
                packets.push(packet);
            }
        }
        if retire_after_release {
            assert!(packets.is_empty(), "retired roster emitted {packets:?}");
        } else {
            assert_eq!(packets.len(), 1);
            assert_eq!(packets[0]["selectunit"], 12);
            assert_eq!(packets[0]["selectrecipient"], "Enfield12");
        }
    }
    ctx.speech_handle.shutdown().await;
    shutdown.send(()).unwrap();
    manager.await.unwrap();
}

#[cfg(feature = "audio-hardware")]
#[allow(unused_mut, unused_variables)]
async fn cockpit_red_diagnostic(case: &str) {
    use crate::audio::capture::TaggedProducer;
    use crate::ptt::{JoystickButton, PttBinding};
    use crate::runtime::rio_v3_attachment::{decode_pcm, Attachment};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (client_reader, client_writer) = client.into_split();
    let (server, _) = listener.accept().await.unwrap();
    let (server_reader, mut server_writer) = server.into_split();
    let mut server_reader = BufReader::new(server_reader);
    let local_backend = IntentReturningBackend::new(RecognitionOutcome::Unknown {
        raw_text: "unrecognised".into(),
    });
    let local_outcome = local_backend.outcome_handle();
    let (mut ctx, mut handles) = make_test_context_with_config(TestContextConfig {
        backend: Box::new(local_backend),
        ..Default::default()
    });
    setup_comms_for_jester(&ctx).await;
    let bridge_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fallback_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    ctx.bridge_client
        .lock()
        .await
        .set_test_connect_url(format!("ws://{}", bridge_listener.local_addr().unwrap()));
    crate::bridge::stream::BridgeClient::connect_in_background(&ctx.bridge_client).await;
    let (bridge_socket, _) = tokio::time::timeout(Duration::from_secs(2), bridge_listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut bridge_socket = tokio_tungstenite::accept_async(bridge_socket)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if ctx.bridge_client.lock().await.is_connected_and_alive() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let handler = ctx.ptt_handler.clone();
    let edges = handler.test_edge_receiver();
    let button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 4,
    };
    handler.set_binding(
        PttTxSlot::TX4,
        Some(PttBinding {
            button: button.clone(),
            display_name: "test".into(),
        }),
    );
    let radio_button = JoystickButton {
        device_uuid: Some("test-device".into()),
        device_name: "test".into(),
        button_code: 1,
    };
    handler.set_binding(
        PttTxSlot::TX1,
        Some(PttBinding {
            button: radio_button.clone(),
            display_name: "radio".into(),
        }),
    );
    let (producer, mut source_batches) = TaggedProducer::new(16);
    let (relay, batches) = tokio::sync::mpsc::channel(16);
    let relay_copy = relay.clone();
    // Model an old callback tail outside the acknowledged Start prefix. It is
    // never fed to phrase recognition and retains its original epoch/sequence.
    let held_old = crate::audio::capture::TaggedBatch::Samples(2, 1, vec![0.2; 480]);
    let hold_epoch = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let hold_epoch_peer = hold_epoch.clone();
    let (holding, mut held) = tokio::sync::mpsc::channel(2);
    let relay_resume = Arc::new(tokio::sync::Notify::new());
    let relay_resume_peer = relay_resume.clone();
    let pass_after_hold = case == "queued_b" || case == "living_b" || case == "collector";
    let preserve_held = case == "collector";
    let observed_epoch = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let observed_peer = observed_epoch.clone();
    let (forwarded_tx, mut forwarded_rx) = tokio::sync::mpsc::channel(1);
    let relay_task = tokio::spawn(async move {
        while let Some(batch) = source_batches.recv().await {
            if matches!(&batch, crate::audio::capture::TaggedBatch::Finished(id, _, _)
                if *id == hold_epoch_peer.load(std::sync::atomic::Ordering::Acquire))
            {
                if holding.send(()).await.is_err() {
                    break;
                }
                if pass_after_hold {
                    if preserve_held {
                        let relay = relay_copy.clone();
                        let resume = relay_resume_peer.clone();
                        tokio::spawn(async move {
                            resume.notified().await;
                            let _ = relay.send(batch).await;
                        });
                    }
                    continue;
                }
                relay_resume_peer.notified().await;
            }
            let finished_observed = matches!(&batch, crate::audio::capture::TaggedBatch::Finished(id, _, _) if *id == observed_peer.load(std::sync::atomic::Ordering::Acquire));
            if relay_copy.send(batch).await.is_err() {
                break;
            }
            if finished_observed {
                let _ = forwarded_tx.send(()).await;
            }
        }
    });
    let producer = Arc::new(producer);
    let (progress, mut phases) = tokio::sync::mpsc::channel(4);
    let (opened, open) = tokio::sync::oneshot::channel();
    let backend = super::test_support::ExactStartBackend(RecognitionOutcome::Intent {
        id: "start conversation".into(),
        raw_text: "start conversation".into(),
        confidence: 0.9,
    });
    let (drained, mut drained_rx) = tokio::sync::mpsc::channel(4);
    let (collected_tx, mut collected_rx) = tokio::sync::mpsc::channel(2);
    let (playback_tx, playback_rx) = tokio::sync::mpsc::channel(1);
    let (output_notice, mut output_events) = tokio::sync::mpsc::channel(2);
    let (end_tx, end_rx) = tokio::sync::mpsc::channel(1);
    let (idle_tx, mut idle) = tokio::sync::oneshot::channel();
    let (reconnect_tx, reconnect_rx) = tokio::sync::mpsc::channel(1);
    let (reconnect_notice, mut reconnected) = tokio::sync::mpsc::channel(2);
    let (disconnect_notice, mut disconnected) = tokio::sync::mpsc::channel(2);
    ctx.fixture_input = Some(Arc::new(TokioMutex::new(
        super::fixture_input::InputFixture {
            edges,
            ready_edge: None,
            resolved_edge: 0,
            producer: producer.clone(),
            batches: Arc::new(TokioMutex::new(batches)),
            batch_backlog: Default::default(),
            collected_notice: Some(collected_tx),
            backend: Arc::new(backend),
            attachment: Attachment::new(1),
            sink: Arc::new(super::fixture_input::Sink::default()),
            writer: client_writer,
            write_hold: None,
            peer: Some(super::fixture_input::PeerInput::new(BufReader::new(
                client_reader,
            ))),
            end_rx: Some(Arc::new(TokioMutex::new(end_rx))),
            drain_rx: Some(Arc::new(TokioMutex::new(playback_rx))),
            output_notice: Some(output_notice),
            playback_done: None,
            reconnect_rx: Some(Arc::new(TokioMutex::new(reconnect_rx))),
            reconnect_notice: Some(reconnect_notice),
            disconnect_notice: Some(disconnect_notice),
            idle: Some(idle_tx),
            opened: Some(opened),
            operation: None,
            accepted_operation: Arc::new(parking_lot::Mutex::new(Some((None, 1)))),
            owner_handler: None,
            active_v3: None,
            wire_presses: Vec::new(),
            direct_drain: None,
            direct_released: false,
            deferred_press: None,
            deferred_release: None,
            deferred_peer: Default::default(),
            pending_direct_edge: None,
            finish_deadline: None,
            drained: Some(drained),
            radio_context: None,
            pending_fallback: None,
            fallback_rx: super::test_support::install_fixture_fallback(
                &mut handles,
                format!("ws://{}", fallback_listener.local_addr().unwrap()),
            ),
            local_stop: None,
            local_task: None,
            direct_done: None,
            fallback_done: None,
            last_request: None,
            request_kinds: Default::default(),
            fallback_ids: Default::default(),
            progress,
            press: None,
            start_mailbox: super::fixture_input::StartMailbox::new(),
            start_authority: None,
            lifecycle: 0,
            recognition_task: None,
            confidence: crate::settings::resolve_speech_confidence_threshold(
                &crate::settings::Settings {
                    speech_recognition_confidence_threshold: 0.7,
                    ..Default::default()
                },
            ),
        },
    )));
    super::fixture_input::install_acceptance(&ctx).await;
    let fixture_gate = ctx.fixture_input.as_ref().unwrap().clone();
    let task = tokio::spawn(run_ptt_event_loop(ctx));
    handler.on_joystick_button_down(&button).unwrap();
    assert_eq!(phases.recv().await, Some(true));
    producer.callback(&[0.0]);
    producer.callback(&vec![0.1; 480]);
    assert!(tokio::time::timeout(
        Duration::from_millis(50),
        server_reader.read_line(&mut String::new())
    )
    .await
    .is_err());
    handler.on_joystick_button_up(&button);
    assert_eq!(phases.recv().await, Some(false));
    producer.callback(&[0.0]);
    let mut line = String::new();
    server_reader.read_line(&mut line).await.unwrap();
    let start: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(start["type"], "start");
    let op = "0123456789abcdef0123456789abcdef";
    let reply = serde_json::json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"});
    let status = serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":1,"input_active":false,"output_active":false,"reason":"connected","mode":"general"});
    for frame in [reply, status] {
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        server_writer.write_all(&bytes).await.unwrap();
    }
    assert_eq!(open.await.unwrap(), op);
    async fn frame(
        reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
        ms: u64,
    ) -> serde_json::Value {
        let mut line = String::new();
        let n = tokio::time::timeout(Duration::from_millis(ms), reader.read_line(&mut line))
            .await
            .expect("timed out before expected wire frame")
            .unwrap();
        assert!(n > 0, "unexpected TCP EOF");
        serde_json::from_str(&line).unwrap()
    }
    async fn send(writer: &mut (impl tokio::io::AsyncWrite + Unpin), value: serde_json::Value) {
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        writer.write_all(&bytes).await.unwrap();
    }
    async fn phase(rx: &mut tokio::sync::mpsc::Receiver<bool>, expected: bool) {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap(),
            Some(expected)
        );
    }
    if case == "collector" {
        handler.on_joystick_button_down(&radio_button).unwrap();
        phase(&mut phases, true).await;
        let radio_id = handler.test_latest_edge();
        producer.callback(&[0.0]);
        producer.callback(&vec![0.4; 480]);
        hold_epoch.store(radio_id, std::sync::atomic::Ordering::Release);
        handler.on_joystick_button_up(&radio_button);
        phase(&mut phases, false).await;
        producer.callback(&[0.0]);
        tokio::time::timeout(Duration::from_secs(2), held.recv())
            .await
            .unwrap()
            .unwrap();
        handler.on_joystick_button_down(&button).unwrap();
        let tx_id = handler.test_latest_edge();
        observed_epoch.store(tx_id, std::sync::atomic::Ordering::Release);
        relay
            .send(crate::audio::capture::TaggedBatch::Boundary(999999))
            .await
            .unwrap();
        relay
            .send(crate::audio::capture::TaggedBatch::Samples(
                999999,
                0,
                vec![0.99; 480],
            ))
            .await
            .unwrap();
        producer.callback(&[0.0]);
        producer.callback(&vec![0.7; 480]);
        handler.on_joystick_button_up(&button);
        producer.callback(&[0.0]);
        tokio::time::timeout(Duration::from_secs(2), forwarded_rx.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while relay.capacity() != 16 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        relay_resume.notify_one();
        let (id, radio_pcm) = tokio::time::timeout(Duration::from_secs(2), collected_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(id, radio_id);
        assert_eq!(radio_pcm, vec![(0.4_f32 * 32767.0) as i16; 480]);
        phase(&mut phases, true).await;
        phase(&mut phases, false).await;
        let start = frame(&mut server_reader, 2000).await;
        assert_eq!(start["type"], "utterance_start");
        send(&mut server_writer, serde_json::json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"})).await;
        let audio = frame(&mut server_reader, 1500).await;
        assert_eq!(audio["type"], "input_audio");
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
            vec![(0.7_f32 * 32767.0) as i16; 480]
        );
        let end = frame(&mut server_reader, 1500).await;
        assert_eq!(end["type"], "utterance_end");
        assert_eq!(end["final_samples"], 480);
    } else if case == "reconnect" || case == "reconnect_end" {
        if case == "reconnect_end" {
            end_tx.send(()).await.unwrap();
            assert_eq!(frame(&mut server_reader, 1500).await["type"], "end");
        }
        let address = listener.local_addr().unwrap();
        reconnect_tx.send(address).await.unwrap();
        let (replacement, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let (reader, mut writer) = replacement.into_split();
        let mut reader = BufReader::new(reader);
        let hello = frame(&mut reader, 1500).await;
        assert_eq!(hello["type"], "hello");
        // The mailbox is inside reconnect and the old peer is still live.
        // Freeze it at handshake while a complete old-epoch press is accepted.
        if case == "reconnect" {
            handler.on_joystick_button_down(&button).unwrap();
            producer.callback(&[0.0]);
            producer.callback(&[0.4; 480]);
            handler.on_joystick_button_up(&button);
            producer.callback(&[0.0]);
        }
        send(&mut writer, serde_json::json!({"type":"hello_reply","request_id":hello["request_id"],"version":3,"result":"ok","mode":"general","reason":"accepted"})).await;
        send(&mut writer, serde_json::json!({"type":"status","provider":"ready","core":"not_applicable","operation_id":op,"next_utterance_id":3,"input_active":false,"output_active":false,"reason":"connected","mode":"general"})).await;
        let ready = frame(&mut reader, 1500).await;
        assert_eq!(ready["type"], "media_ready");
        let state = tokio::time::timeout(Duration::from_secs(2), reconnected.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            state.as_deref(),
            if case == "reconnect_end" {
                None
            } else {
                Some(op)
            }
        );
        if case == "reconnect_end" {
            let end = frame(&mut reader, 1500).await;
            assert_eq!(end["type"], "end");
            assert_eq!(end["operation_id"], op);
            server_writer.shutdown().await.unwrap();
        } else {
            phase(&mut phases, true).await;
            phase(&mut phases, false).await;
        }
        let mut unexpected = String::new();
        let result = tokio::time::timeout(
            Duration::from_millis(400),
            reader.read_line(&mut unexpected),
        )
        .await;
        if let Ok(Ok(n)) = &result {
            assert!(*n > 0, "replacement disconnected before observation");
            let stale: serde_json::Value = serde_json::from_str(&unexpected).unwrap();
            assert_eq!(stale["type"], "utterance_start");
            send(&mut writer, serde_json::json!({"type":"reply","request_id":stale["request_id"],"result":"ok","operation_id":op,"reason":"accepted"})).await;
            let audio = frame(&mut reader, 1500).await;
            let end = frame(&mut reader, 1500).await;
            assert_eq!(audio["type"], "input_audio");
            assert_eq!(
                decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
                vec![(0.4_f32 * 32767.0) as i16; 480]
            );
            assert_eq!(end["type"], "utterance_end");
            assert_eq!(end["final_samples"], 480);
            panic!("RED reconnect with old EOF undelivered: replacement emitted stale utterance_start, 480 old PCM samples, and utterance_end");
        }
        assert!(
            result.is_err(),
            "replacement read failed rather than suppressing old input"
        );
    } else {
        handler.on_joystick_button_down(&button).unwrap();
        let a = frame(&mut server_reader, 1500).await;
        assert_eq!(a["type"], "utterance_start");
        phase(&mut phases, true).await;
        send(&mut server_writer, serde_json::json!({"type":"reply","request_id":a["request_id"],"result":"ok","operation_id":op,"reason":"accepted"})).await;
        if case == "first_byte" {
            let hold = Arc::new(super::fixture_input::WriteHold::default());
            hold.armed.store(true, std::sync::atomic::Ordering::Release);
            fixture_gate.lock().await.write_hold = Some(hold.clone());
            producer.callback(&[0.0]);
            producer.callback(&vec![0.3; 480]);
            tokio::time::timeout(Duration::from_secs(2), hold.entered.notified())
                .await
                .unwrap();
            handler.release_all();
            hold.release.notify_one();
            let actual = frame(&mut server_reader, 1700).await;
            assert_eq!(
                actual["type"], "input_abort",
                "RED first byte: exact accepted physical retirement after final validity read"
            );
        } else {
            producer.callback(&[0.0]);
            producer.callback(&vec![0.5; 480]);
            let audio = frame(&mut server_reader, 1500).await;
            assert_eq!(audio["type"], "input_audio");
            let a_edge = fixture_gate.lock().await.active_v3.as_ref().unwrap().edge;
            if case == "consume" || case == "control" {
                hold_epoch.store(a_edge, std::sync::atomic::Ordering::Release);
                handler.on_joystick_button_up(&button);
                phase(&mut phases, false).await;
                producer.callback(&[0.0]);
                tokio::time::timeout(Duration::from_secs(2), held.recv())
                    .await
                    .unwrap()
                    .unwrap();
                if case == "consume" {
                    handler.on_joystick_button_down(&radio_button).unwrap();
                    phase(&mut phases, true).await;
                    producer.callback(&[0.0]);
                    producer.callback(&vec![0.6; 480]);
                    handler.on_joystick_button_up(&radio_button);
                    phase(&mut phases, false).await;
                }
                relay_resume.notify_one();
                if case == "consume" {
                    producer.callback(&[0.0]);
                }
                let actual = frame(&mut server_reader, 2500).await;
                assert_eq!(
                    actual["type"], "utterance_end",
                    "RED TX1 release consumes TX4 Finished; TX4 should commit normally"
                );
                assert_eq!(actual["final_samples"], 480);
            } else {
                assert!(matches!(
                    case,
                    "timeout" | "timeout_invalid" | "queued_b" | "replace_b" | "living_b"
                ));
                handler.on_joystick_button_up(&button);
                phase(&mut phases, false).await;
                handler.on_joystick_button_down(&button).unwrap();
                phase(&mut phases, true).await;
                if case == "timeout_invalid" || case == "replace_b" {
                    handler.release_all();
                    phase(&mut phases, false).await;
                }
                if case == "replace_b" {
                    handler.on_joystick_button_down(&button).unwrap();
                    phase(&mut phases, true).await;
                }
                if case == "queued_b" || case == "living_b" {
                    hold_epoch.store(a_edge, std::sync::atomic::Ordering::Release);
                    producer.callback(&[0.0]);
                    producer.callback(&vec![0.7; 480]);
                    handler.on_joystick_button_up(&button);
                    phase(&mut phases, false).await;
                    producer.callback(&[0.0]);
                    if case == "living_b" {
                        handler.on_joystick_button_down(&button).unwrap();
                        phase(&mut phases, true).await;
                        producer.callback(&[0.0]);
                        producer.callback(&vec![0.2; 480]);
                        handler.on_joystick_button_up(&button);
                        producer.callback(&[0.0]);
                    }
                    tokio::time::timeout(Duration::from_secs(2), async {
                        loop {
                            if fixture_gate.lock().await.batch_backlog.len() >= 3 {
                                break;
                            }
                            tokio::task::yield_now().await;
                        }
                    })
                    .await
                    .unwrap();
                }
                let abort = frame(&mut server_reader, 2500).await;
                assert_eq!(
                    abort["type"], "input_abort",
                    "A producer Finished is intentionally withheld"
                );
                if case == "timeout_invalid" {
                    assert!(tokio::time::timeout(
                        Duration::from_millis(150),
                        server_reader.read_line(&mut String::new())
                    )
                    .await
                    .is_err());
                    handler.on_joystick_button_down(&button).unwrap();
                    phase(&mut phases, true).await;
                }
                if case != "queued_b" && case != "living_b" {
                    producer.callback(&[0.0]);
                    producer.callback(&vec![0.7; 480]);
                }
                let mut line = String::new();
                let result = tokio::time::timeout(
                    Duration::from_millis(400),
                    server_reader.read_line(&mut line),
                )
                .await;
                assert!(result.is_ok(), "RED A timeout leaves valid matching physical B deferred without a new utterance_start");
                let start: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(start["type"], "utterance_start");
                if case == "queued_b" || case == "replace_b" || case == "living_b" {
                    send(&mut server_writer, serde_json::json!({"type":"reply","request_id":start["request_id"],"result":"ok","operation_id":op,"reason":"accepted"})).await;
                    if case == "replace_b" {
                        handler.on_joystick_button_up(&button);
                        phase(&mut phases, false).await;
                        producer.callback(&[0.0]);
                    }
                    let audio = frame(&mut server_reader, 1500).await;
                    assert_eq!(audio["type"], "input_audio");
                    assert_eq!(
                        decode_pcm(audio["pcm_base64"].as_str().unwrap()).unwrap(),
                        vec![(0.7_f32 * 32767.0) as i16; 480]
                    );
                    let end = frame(&mut server_reader, 1500).await;
                    assert_eq!(end["type"], "utterance_end");
                    assert_eq!(end["final_samples"], 480);
                    if case == "living_b" {
                        assert!(tokio::time::timeout(
                            Duration::from_millis(100),
                            server_reader.read_line(&mut String::new())
                        )
                        .await
                        .is_err());
                    }
                }
            }
        }
    }
    task.abort();
    relay_task.abort();
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_red_control_normal_finish() {
    cockpit_red_diagnostic("control").await;
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_red_radio_consumes_direct_finish() {
    cockpit_red_diagnostic("consume").await;
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_red_timeout_strands_accepted_press() {
    cockpit_red_diagnostic("timeout").await;
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_red_final_check_then_forced_retire() {
    cockpit_red_diagnostic("first_byte").await;
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_red_mailbox_reattaches_before_old_eof() {
    cockpit_red_diagnostic("reconnect").await;
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_retired_deferred_press_allows_fresh_press() {
    cockpit_red_diagnostic("timeout_invalid").await;
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn cockpit_pending_end_survives_mailbox_reconnect_and_old_eof() {
    cockpit_red_diagnostic("reconnect_end").await;
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn deferred_press_drains_authentic_pre_timeout_fifo() {
    cockpit_red_diagnostic("queued_b").await;
}
#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn invalid_deferred_press_yields_slot_before_timeout() {
    cockpit_red_diagnostic("replace_b").await;
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn collector_preserves_predispatch_physical_tx4_and_rejects_unknown_epoch() {
    cockpit_red_diagnostic("collector").await;
}

#[cfg(feature = "audio-hardware")]
#[tokio::test]
async fn valid_deferred_press_keeps_single_slot() {
    cockpit_red_diagnostic("living_b").await;
}
