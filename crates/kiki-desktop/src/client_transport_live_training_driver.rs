//! Explicitly invoked live qualification through the production desktop worker.
//! Input uses the capture callback/ring/resampler; output uses real CPAL devices.
use super::*;
use std::fs;
use std::io::{self, BufRead};

fn emit(value: Value) {
    println!("\n{value}");
    io::stdout().flush().expect("flush live event");
}
fn wait_reply<T>(mut rx: oneshot::Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(95);
    loop {
        match rx.try_recv() {
            Ok(value) => return value,
            Err(oneshot::error::TryRecvError::Closed) => panic!("worker reply closed"),
            Err(oneshot::error::TryRecvError::Empty) => {
                assert!(Instant::now() < deadline, "worker reply deadline");
                thread::sleep(TICK);
            }
        }
    }
}
fn media(worker: &ClientTransport) -> Value {
    let (tx, rx) = oneshot::channel();
    worker
        .send(Command::InspectMedia(tx))
        .expect("inspect media");
    wait_reply(rx)
}
fn action(worker: &ClientTransport, op: &str) {
    let (tx, rx) = oneshot::channel();
    worker
        .send(match op {
            "start" => Command::Start(tx),
            "press" => Command::Ptt(true, tx),
            "release" => Command::Ptt(false, tx),
            "end" => {
                worker.mark_end();
                Command::End(Some(tx))
            }
            _ => panic!("unsupported action"),
        })
        .expect("send live action");
    wait_reply(rx).expect("live action rejected");
}

#[test]
#[ignore = "explicit private live cloud/CPAL qualification only"]
fn live_desktop_training_driver() {
    struct MediaLog;
    impl log::Log for MediaLog {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target().contains("native_media")
        }
        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                eprintln!("{}", record.args());
            }
        }
        fn flush(&self) {}
    }
    static MEDIA_LOG: MediaLog = MediaLog;
    if std::env::var_os("KIKI_TEST_MEDIA_DIAGNOSTICS").is_some()
        && log::set_logger(&MEDIA_LOG).is_ok()
    {
        log::set_max_level(log::LevelFilter::Info);
    }
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    let outputs = crate::native_media::available_devices(false);
    emit(json!({"event":"inventory", "outputs":outputs}));
    if std::env::var("KIKI_TEST_INVENTORY_ONLY").as_deref() == Ok("1") {
        return;
    }
    let endpoint = std::env::var("KIKI_NATIVE_ENDPOINT").expect("explicit private endpoint");
    let output = std::env::var("KIKI_TEST_OUTPUT_ID").expect("explicit real output device");
    assert!(outputs.contains(&output), "explicit output unavailable");
    assert_ne!(output, "fixture speaker", "real output required");
    let pcm_root = PathBuf::from(std::env::var("KIKI_TEST_PCM_ROOT").expect("explicit PCM root"));
    assert!(
        pcm_root.is_absolute() && pcm_root.is_dir(),
        "absolute existing PCM root"
    );
    let pcm_root = pcm_root.canonicalize().expect("canonical PCM root");
    let path = PathBuf::from(&endpoint);
    assert!(path.is_absolute(), "absolute private endpoint");
    let configured = std::env::var("KIKI_RIO_CLIENT_ENDPOINT").unwrap_or_default();
    let selected = if let Some(address) = configured.strip_prefix("tls+v3://") {
        let address = Endpoint::protected_address(address).expect("protected address");
        #[cfg(windows)]
        if std::env::var("KIKI_TEST_ENROLL").as_deref() == Ok("1") {
            use crate::desktop_rio_profile::{enroll_file_audio_profile, setup_file_audio_profile};
            assert!(address.ip().is_loopback() && address.port() != 0);
            assert!(std::env::var_os("KIKI_FILE_AUDIO_INTEGRATION").is_none());
            if !setup_file_audio_profile(&path).expect("private test profile") {
                emit(json!({"event":"invite"}));
                let mut code = zeroize::Zeroizing::new(String::new());
                io::stdin()
                    .read_line(&mut code)
                    .expect("private enrollment");
                enroll_file_audio_profile(&path, address, code.trim(), "Live Training")
                    .expect("protected Frontend enrollment");
            }
        }
        Endpoint::ProtectedV3(address, path)
    } else {
        Endpoint::select(
            path,
            std::env::var_os("KIKI_RIO_CLIENT_ENDPOINT").as_deref(),
        )
        .expect("valid explicit test endpoint")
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
        selected_output: Some(output.clone()),
        available_inputs: vec!["fixture mic".into()],
        available_outputs: outputs,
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
    let _observation = crate::client_state::Observation::new(&snapshot);
    let worker = ClientTransport::spawn(selected, Arc::clone(&snapshot));
    let deadline = Instant::now() + Duration::from_secs(15);
    while !snapshot.lock().recovery.contains("Start is available") {
        assert!(
            Instant::now() < deadline,
            "worker readiness deadline: {}",
            snapshot.lock().recovery
        );
        thread::sleep(TICK);
    }
    emit(json!({"event":"ready", "snapshot":snapshot.lock().clone(), "output":output}));
    for line in io::stdin().lock().lines() {
        let line = line.expect("read live command");
        assert!(line.len() <= 4096, "bounded command");
        let command: Value = serde_json::from_str(&line).expect("live JSON command");
        let op = command["op"].as_str().expect("command op");
        match op {
            "training-start" | "training-end" => {
                let (conversation, activity_revision) = {
                    let state = snapshot.lock();
                    (
                        state.shared_conversation_id.clone().expect("conversation"),
                        state
                            .shared_activity
                            .as_ref()
                            .expect("activity")
                            .activity_revision
                            .to_string(),
                    )
                };
                let activity = activity::Activity::FlightTraining;
                let action = if op == "training-start" {
                    activity::Operation::Start {
                        activity,
                        activity_revision,
                        target: None,
                    }
                } else {
                    activity::Operation::End {
                        activity,
                        activity_revision,
                    }
                };
                let (tx, rx) = oneshot::channel();
                worker
                    .send(Command::Activity(
                        snapshot.attachment_epoch(),
                        conversation,
                        action,
                        tx,
                    ))
                    .expect("activity transport");
                emit(json!({"event":op,"activity":wait_reply(rx).expect("activity response")}));
            }
            "start" | "press" | "release" | "end" => {
                action(&worker, op);
                emit(json!({"event":op,"snapshot":snapshot.lock().clone(),"media":media(&worker)}));
            }
            "turn" => {
                let id = command["id"].as_str().expect("case id");
                let pcm_path = PathBuf::from(command["path"].as_str().expect("PCM path"));
                let actual = pcm_path.canonicalize().expect("existing PCM path");
                assert!(
                    actual.starts_with(&pcm_root) && actual.is_file(),
                    "PCM within declared root"
                );
                let metadata = fs::metadata(&actual).expect("PCM metadata");
                assert!(
                    (2..=960_000).contains(&metadata.len()) && metadata.len() % 2 == 0,
                    "bounded PCM16"
                );
                let bytes = fs::read(actual).expect("read PCM16");
                let source_rate = std::env::var("KIKI_TEST_CAPTURE_RATE")
                    .unwrap_or("24000".into())
                    .parse::<u32>()
                    .expect("source rate");
                assert!(
                    [24_000, 48_000].contains(&source_rate),
                    "supported source rate"
                );
                let repetitions = (source_rate / 24_000) as usize;
                let samples: Vec<f32> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .flat_map(|pair| {
                        let sample = i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0;
                        std::iter::repeat_n(sample, repetitions)
                    })
                    .collect();
                let before = snapshot.lock().transcript.len();
                action(&worker, "press");
                let began = Instant::now();
                let chunk = (source_rate / 50) as usize;
                let mut max_lateness_ms = 0.0_f64;
                for (index, values) in samples.chunks(chunk).enumerate() {
                    let due = began + Duration::from_millis(index as u64 * 20);
                    if let Some(wait) = due.checked_duration_since(Instant::now()) {
                        thread::sleep(wait);
                    }
                    max_lateness_ms = max_lateness_ms
                        .max(Instant::now().saturating_duration_since(due).as_secs_f64() * 1000.0);
                    worker
                        .send(Command::InjectSamples(values.to_vec()))
                        .expect("capture callback input");
                }
                let due =
                    began + Duration::from_secs_f64(samples.len() as f64 / source_rate as f64);
                if let Some(wait) = due.checked_duration_since(Instant::now()) {
                    thread::sleep(wait);
                }
                let release_requested = Instant::now();
                action(&worker, "release");
                let release_ack_ms = release_requested.elapsed().as_secs_f64() * 1000.0;
                emit(
                    json!({"event":"released","id":id,"pcm24k_samples":bytes.len()/2,"source_rate":source_rate,"source_samples":samples.len(),"capture_ms":began.elapsed().as_secs_f64()*1000.0,"max_lateness_ms":max_lateness_ms,"release_ack_ms":release_ack_ms}),
                );
                let deadline = Instant::now() + Duration::from_secs(95);
                let mut reported_handoff = false;
                loop {
                    let observed = media(&worker);
                    if !reported_handoff
                        && observed["live"]["first_non_silent_handoff_ms"].is_number()
                    {
                        emit(json!({
                            "event":"handoff", "id":id,
                            "handoff_ms":observed["live"]["first_non_silent_handoff_ms"],
                            "first_pcm_ms":observed["live"]["first_pcm_ms"],
                            "first_audio_frame_ms": observed["live"]["first_audio_frame_ms"],
                            "wire_first_pcm_ms": observed["live"]["wire_first_pcm_ms"],
                        }));
                        reported_handoff = true;
                    }
                    if command["interrupt"] == true && observed["live"]["first_pcm_ms"].is_number()
                    {
                        thread::sleep(Duration::from_millis(30));
                        action(&worker, "press");
                        emit(
                            json!({"event":"turn_interrupted","id":id,"media":observed,"release_ack_ms":release_ack_ms,"snapshot":snapshot.lock().clone()}),
                        );
                        break;
                    }
                    if observed["live"]["playback_unavailable"] == true {
                        let state = snapshot.lock().clone();
                        emit(
                            json!({"event":"turn_failed","id":id,"reason":"activity_playback_unavailable",
                            "transcript":state.transcript.iter().skip(before).collect::<Vec<_>>()}),
                        );
                        break;
                    }
                    if observed["live"]["completed"] == true {
                        let state = snapshot.lock().clone();
                        emit(
                            json!({"event":"turn_done","id":id,"media":observed,"release_ack_ms":release_ack_ms,"transcript":state.transcript.iter().skip(before).collect::<Vec<_>>(),"snapshot":state}),
                        );
                        break;
                    }
                    let state = snapshot.lock().clone();
                    assert!(
                        state.operation_active && state.output_ready,
                        "turn output became unavailable: {}",
                        state.recovery
                    );
                    assert!(
                        Instant::now() < deadline,
                        "turn playback deadline: {observed}"
                    );
                    thread::sleep(Duration::from_millis(20));
                }
            }
            "snapshot" => {
                emit(json!({"event":op,"snapshot":snapshot.lock().clone(),"media":media(&worker)}))
            }
            "quit" => break,
            _ => panic!("unsupported private live command"),
        }
    }
    worker.stop();
    assert!(
        !snapshot.lock().operation_active,
        "worker retained operation"
    );
}
