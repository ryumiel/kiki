use crate::error::{DesktopCommandError, DesktopErrorCode};
use crate::RuntimeState;
use crate::SessionOwner;
use kiki_runtime::audio::AudioSource;
use kiki_runtime::{CallabilityEntry, IntentEntry, RecipientClass, RecognitionResult};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, MutexGuard};

#[derive(serde::Serialize, Clone)]
pub struct TestRecognitionResult {
    status: String,
    intent_id: Option<String>,
    raw_transcript: Option<String>,
    recipient_class: RecipientClass,
}

#[tauri::command]
pub fn list_recipient_classes(state: RuntimeState) -> Vec<RecipientClass> {
    state.intent_catalog.loaded_classes()
}

#[tauri::command]
pub fn list_intents_for_class(state: RuntimeState, class: RecipientClass) -> Vec<IntentEntry> {
    state.intent_catalog.intents_for_class(class).to_vec()
}

#[tauri::command]
pub async fn list_capabilities(
    state: RuntimeState,
    class: Option<RecipientClass>,
) -> Result<Vec<CallabilityEntry>, DesktopCommandError> {
    let validation_ctx = {
        let world_model = state.world_model.read().await;
        world_model.validation_context()
    };

    let runtime = state.core_runtime.read().await;
    Ok(runtime.resolve_capabilities(&validation_ctx, class))
}

#[tauri::command]
pub async fn start_test_recognition(
    state: RuntimeState,
    app: AppHandle,
    class: RecipientClass,
) -> Result<(), DesktopCommandError> {
    let operation = state.test_recognition_operation.lock().await;
    if !state.audio_capture.allows_capture() {
        return Err(DesktopCommandError::runtime(
            DesktopErrorCode::StartAudioCapture,
            "Capture admission closed".to_string(),
        ));
    }
    let (generation, stale) = {
        let mut owner = state.session_owner.lock();
        let stale = match *owner {
            SessionOwner::Idle => false,
            SessionOwner::Test(_) => true,
            ref other => {
                return Err(DesktopCommandError::state(
                    DesktopErrorCode::TestSessionOwned,
                    format!("Cannot start test: session owned by {other:?}"),
                ));
            }
        };
        *owner = SessionOwner::Test(class);
        let generation = state.test_session_generation.fetch_add(1, Ordering::SeqCst) + 1;
        (generation, stale)
    };

    if stale {
        state.audio_capture.on_ptt_release();
        let _ = state.speech_handle.stop_test().await;
    }
    if let Err(error) = state.speech_handle.start_test(class).await {
        *state.session_owner.lock() = SessionOwner::Idle;
        return Err(DesktopCommandError::runtime(
            DesktopErrorCode::StartTestRecognition,
            format!("Failed to start recognition: {error}"),
        ));
    }
    drop(operation);

    // Start audio capture (ensure running, then gate mic input).
    let capture = &state.audio_capture;
    let start = async {
        if capture.is_running() {
            return Ok(());
        }
        let capture = capture.clone();
        tauri::async_runtime::spawn_blocking(move || capture.start(None))
            .await
            .unwrap_or_else(|error| {
                Err(kiki_runtime::AudioError::Hardware(error.to_string()).into())
            })
    };
    let Some((_operation, start)) = await_current_capture(
        start,
        &state.test_recognition_operation,
        &state.test_session_generation,
        generation,
    )
    .await
    else {
        return Err(DesktopCommandError::state(
            DesktopErrorCode::NoActiveTestSession,
            "Recognition test ended while capture was starting",
        ));
    };
    let preroll_samples = match start
        .map_err(|error| {
            DesktopCommandError::runtime(
                DesktopErrorCode::StartAudioCapture,
                format!("Failed to start audio capture: {error}"),
            )
        })
        .and_then(|()| claim_test_capture(capture.as_ref()))
    {
        Ok(samples) => samples,
        Err(error) => {
            let _ = state.speech_handle.stop_test().await;
            *state.session_owner.lock() = SessionOwner::Idle;
            return Err(error);
        }
    };
    if !preroll_samples.is_empty() {
        let _ = state.speech_handle.push_audio_chunk_24k(&preroll_samples);
    }

    // Spawn direct audio-to-speech actor loop.
    let generation_ref = state.test_session_generation.clone();
    let audio_capture_for_test = state.audio_capture.clone();
    let speech_handle_for_audio = state.speech_handle.clone();
    tauri::async_runtime::spawn(async move {
        log::info!("[TestRecognition:gen={generation}] Audio producer started");
        if generation_ref.load(Ordering::SeqCst) != generation
            || !audio_capture_for_test.allows_capture()
        {
            return;
        }
        let chunk_rx_opt = audio_capture_for_test.take_chunk_receiver();
        let Some(mut chunk_rx) = chunk_rx_opt else {
            log::warn!("[TestRecognition:gen={generation}] chunk receiver unavailable \u{2014} skipping audio producer");
            return;
        };
        let mut chunk_count: u64 = 0;
        loop {
            if generation_ref.load(Ordering::SeqCst) != generation {
                log::info!("[TestRecognition:gen={generation}] Superseded by newer session, exiting after {chunk_count} chunks");
                break;
            }
            let chunk = chunk_rx.recv().await;
            let Some(audio_chunk) = chunk else {
                log::info!(
                    "[TestRecognition:gen={generation}] Channel closed after {chunk_count} chunks"
                );
                break;
            };
            if generation_ref.load(Ordering::SeqCst) != generation
                || !audio_capture_for_test.allows_capture()
            {
                break;
            }
            chunk_count += 1;
            if chunk_count <= 3 || chunk_count.is_multiple_of(50) {
                log::debug!(
                    "[TestRecognition:gen={generation}] Audio chunk #{chunk_count}: {} samples",
                    audio_chunk.len()
                );
            }
            let _ = speech_handle_for_audio.push_audio_chunk_24k(&audio_chunk);
        }
        audio_capture_for_test.return_chunk_receiver(chunk_rx);
        log::info!("[TestRecognition:gen={generation}] Audio producer exited (total chunks: {chunk_count})");
    });

    // Spawn partial update task
    let mut partial_rx = state.speech_handle.subscribe_partials();
    let app_handle = app.clone();
    let generation_ref = state.test_session_generation.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            if generation_ref.load(Ordering::SeqCst) != generation {
                break;
            }
            if partial_rx.changed().await.is_err() {
                break;
            }
            if generation_ref.load(Ordering::SeqCst) != generation {
                break;
            }
            let partial = partial_rx.borrow().clone();
            if let Some(text) = partial {
                let _ = app_handle.emit("test-recognition-partial", &text);
            }
        }
    });

    Ok(())
}

fn claim_test_capture(capture: &impl AudioSource) -> Result<Vec<i16>, DesktopCommandError> {
    let preroll = capture.on_ptt_press();
    let failure = if !capture.allows_capture() {
        "Capture admission closed"
    } else if !capture.is_running() || !capture.is_active() {
        "Capture did not remain active after starting"
    } else {
        return Ok(preroll);
    };
    let _ = capture.on_ptt_release();
    Err(DesktopCommandError::runtime(
        DesktopErrorCode::StartAudioCapture,
        failure.to_owned(),
    ))
}

async fn await_current_capture<'a, T>(
    acquisition: impl Future<Output = T>,
    operation: &'a Mutex<()>,
    generation: &AtomicU64,
    expected: u64,
) -> Option<(MutexGuard<'a, ()>, T)> {
    let result = acquisition.await;
    let guard = operation.lock().await;
    (generation.load(Ordering::SeqCst) == expected).then_some((guard, result))
}

#[tauri::command]
pub async fn stop_test_recognition(
    state: RuntimeState,
) -> Result<TestRecognitionResult, DesktopCommandError> {
    let _operation = state.test_recognition_operation.lock().await;
    let class = {
        let owner = state.session_owner.lock();
        match *owner {
            SessionOwner::Test(class) => {
                state.test_session_generation.fetch_add(1, Ordering::SeqCst);
                state.audio_capture.on_ptt_release();
                class
            }
            _ => {
                return Err(DesktopCommandError::state(
                    DesktopErrorCode::NoActiveTestSession,
                    "No active test session",
                ));
            }
        }
    };

    let result = state.speech_handle.stop_test().await;
    *state.session_owner.lock() = SessionOwner::Idle;
    log::info!("[TestRecognition] Recognition result: {:?}", result);

    Ok(recognition_result_to_dto(result, class))
}

/// Convert a [`RecognitionResult`] into the frontend-facing DTO.
fn recognition_result_to_dto(
    result: RecognitionResult,
    class: RecipientClass,
) -> TestRecognitionResult {
    match result {
        RecognitionResult::Dispatched {
            intent_id,
            raw_transcript,
            session_id: _,
        } => TestRecognitionResult {
            status: "matched".to_string(),
            intent_id: Some(intent_id),
            raw_transcript: Some(raw_transcript),
            recipient_class: class,
        },
        RecognitionResult::DispatchedWithParameter {
            intent_id,
            parameter,
            session_id: _,
        } => TestRecognitionResult {
            status: "matched".to_string(),
            intent_id: Some(format!("{intent_id} ({parameter})")),
            raw_transcript: Some(parameter),
            recipient_class: class,
        },
        RecognitionResult::DispatchedStructured {
            intent_id,
            resolved_class,
            command,
            session_id: _,
        } => TestRecognitionResult {
            status: "matched".to_string(),
            intent_id: Some(intent_id),
            raw_transcript: Some(command.raw_text),
            recipient_class: resolved_class,
        },
        RecognitionResult::Fallback => TestRecognitionResult {
            status: "no_match".to_string(),
            intent_id: None,
            raw_transcript: None,
            recipient_class: class,
        },
        RecognitionResult::Error(msg) => TestRecognitionResult {
            status: "error".to_string(),
            intent_id: None,
            raw_transcript: Some(msg),
            recipient_class: class,
        },
    }
}

// ── WAV fixture testing ──────────────────────────────────────────────────────

#[derive(serde::Serialize, Clone)]
pub(crate) struct WavFixture {
    /// Filename stem, e.g. "atc_request_takeoff_24k"
    name: String,
}

/// List WAV fixture files available for the given recipient class.
/// Scans `test-data/speech-fixtures/` for files whose stem starts with the
/// lowercase class prefix (e.g. "atc_" for ATC).
#[tauri::command]
pub fn list_wav_fixtures(state: RuntimeState, class: RecipientClass) -> Vec<WavFixture> {
    let fixtures_dir = state
        .workspace_path
        .join("test-data")
        .join("speech-fixtures");
    if !fixtures_dir.is_dir() {
        return vec![];
    }

    let prefix = match class {
        RecipientClass::ATC => "atc_",
        RecipientClass::AWACS => "awacs_",
        RecipientClass::Carrier => "carrier_",
        RecipientClass::GroundCrew => "ground_crew_",
        RecipientClass::Flight => "flight_",
        RecipientClass::Jester => "jester_",
        RecipientClass::JTAC => "jtac_",
        RecipientClass::Tanker => "tanker_",
    };

    let mut fixtures = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&fixtures_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("wav") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if stem.starts_with(prefix) {
                        fixtures.push(WavFixture {
                            name: stem.to_string(),
                        });
                    }
                }
            }
        }
    }
    fixtures.sort_by(|a, b| a.name.cmp(&b.name));
    fixtures
}

/// Run intent recognition on a pre-recorded WAV fixture.
/// Loads the file, feeds audio through the orchestrator in realistic chunks,
/// and returns the recognition result synchronously (no microphone needed).
#[tauri::command]
pub async fn test_recognition_with_wav(
    state: RuntimeState,
    class: RecipientClass,
    fixture_name: String,
) -> Result<TestRecognitionResult, DesktopCommandError> {
    #[cfg(not(feature = "vosk-recognition"))]
    return Err(DesktopCommandError::platform(
        DesktopErrorCode::VoskRecognitionNotAvailable,
        "Vosk recognition not available. Rebuild with: cargo tauri dev --features vosk-recognition",
    ));

    // 1. Validate fixture name (prevent path traversal)
    if fixture_name.contains("..")
        || fixture_name.contains('/')
        || fixture_name.contains('\\')
        || fixture_name.contains('\0')
        || fixture_name.contains(':')
    {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::InvalidFixtureName,
            "Invalid fixture name",
        ));
    }

    let wav_path = state
        .workspace_path
        .join("test-data")
        .join("speech-fixtures")
        .join(format!("{fixture_name}.wav"));

    if !wav_path.is_file() {
        return Err(DesktopCommandError::io(
            DesktopErrorCode::FixtureNotFound,
            format!("Fixture not found: {fixture_name}"),
        ));
    }

    // 2. Load WAV samples (24 kHz mono 16-bit PCM, skip 44-byte header)
    const MAX_WAV_BYTES: u64 = 10 * 1024 * 1024; // 10 MB guard against OOM
    let file_size = std::fs::metadata(&wav_path)
        .map_err(|e| {
            DesktopCommandError::io(
                DesktopErrorCode::StatWav,
                format!("Failed to stat WAV: {e}"),
            )
        })?
        .len();
    if file_size > MAX_WAV_BYTES {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::WavFixtureTooLarge,
            format!(
                "WAV fixture too large ({} bytes > {} byte limit)",
                file_size, MAX_WAV_BYTES
            ),
        ));
    }
    let data = std::fs::read(&wav_path).map_err(|e| {
        DesktopCommandError::io(
            DesktopErrorCode::ReadWav,
            format!("Failed to read WAV: {e}"),
        )
    })?;
    if data.len() <= 44 {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::WavFileTooSmall,
            "WAV file too small",
        ));
    }
    if &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(DesktopCommandError::validation(
            DesktopErrorCode::InvalidWavHeader,
            "Invalid WAV file: missing RIFF/WAVE header",
        ));
    }
    let samples: Vec<i16> = data[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
        .collect();

    // 3. Acquire test session + run recognition through speech actor
    {
        let mut owner = state.session_owner.lock();
        match *owner {
            SessionOwner::Idle => {}
            SessionOwner::Test(_) => {
                log::warn!("[TestRecognition:WAV] Cleaning up stale test session");
            }
            ref other => {
                return Err(DesktopCommandError::state(
                    DesktopErrorCode::TestSessionOwned,
                    format!("Cannot test: session owned by {:?}", other),
                ));
            }
        }
        *owner = SessionOwner::Test(class);
    }

    if let Err(error) = state.speech_handle.start_test(class).await {
        *state.session_owner.lock() = SessionOwner::Idle;
        return Err(DesktopCommandError::runtime(
            DesktopErrorCode::StartTestRecognition,
            format!("Failed to start recognition: {error}"),
        ));
    }

    let chunk_size = 960;
    for chunk in samples.chunks(chunk_size) {
        let _ = state.speech_handle.push_audio_chunk_24k(chunk);
    }

    let result = state.speech_handle.stop_test().await;
    log::info!("[TestRecognition:WAV] fixture={fixture_name} class={class:?} result={result:?}");

    *state.session_owner.lock() = SessionOwner::Idle;

    Ok(recognition_result_to_dto(result, class))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognition_releases_press_if_native_capture_is_missing() {
        let capture = kiki_runtime::audio::AudioCapture::new();
        assert!(claim_test_capture(&capture).is_err());
        assert!(!capture.is_active());
        assert!(!capture.is_running());
    }

    #[tokio::test]
    async fn canceled_recognition_cannot_commit_delayed_capture() {
        let operation = Mutex::new(());
        let generation = AtomicU64::new(1);
        let (entered_tx, entered) = tokio::sync::oneshot::channel();
        let (resume, wait) = tokio::sync::oneshot::channel();
        let delayed = await_current_capture(
            async {
                entered_tx.send(()).unwrap();
                wait.await.unwrap();
            },
            &operation,
            &generation,
            1,
        );

        let cancel = async {
            entered.await.unwrap();
            let _operation = operation.lock().await;
            generation.fetch_add(1, Ordering::SeqCst);
            resume.send(()).unwrap();
        };
        let (result, ()) = tokio::join!(delayed, cancel);
        assert!(result.is_none());
        assert!(await_current_capture(async {}, &operation, &generation, 2)
            .await
            .is_some());
    }
}
