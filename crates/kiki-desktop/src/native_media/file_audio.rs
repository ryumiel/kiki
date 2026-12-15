//! File devices used only by the owned Windows Frontend acceptance child.

use super::*;
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
    sync::OnceLock,
};
use tokio::sync::Notify;

pub(crate) const INPUT: &str = "file WAV input";
pub(crate) const OUTPUT: &str = "file PCM output";
static DEVICE: OnceLock<FileAudio> = OnceLock::new();

pub(crate) fn install(wav: PathBuf, pcm: PathBuf) -> std::io::Result<()> {
    let sink = OpenOptions::new().write(true).create_new(true).open(pcm)?;
    DEVICE
        .set(FileAudio {
            events: Events::default(),
            wav,
            state: Mutex::new(State {
                sink,
                captures: 0,
                captured_samples: 0,
                played_samples: 0,
                preparations: 0,
                failed_preparations: 0,
                clock: 1_000_000_000,
                stages: Vec::new(),
            }),
        })
        .map_err(|_| std::io::Error::other("file devices already installed"))
}

pub(crate) fn device() -> Option<&'static FileAudio> {
    DEVICE.get()
}

// One consumer per signal in the owned child. A permit survives a publication
// before the driver starts waiting, and concurrent changes coalesce: the
// consumer always reads the latest authoritative snapshot and file counters.
#[derive(Default)]
pub(crate) struct Events {
    pub(crate) changed: Notify,
    pub(crate) published: Notify,
    pub(crate) refresh: Notify,
    pub(crate) captured: Notify,
    pub(crate) replaced: Notify,
    pub(crate) persisted: Notify,
}

pub(crate) struct FileAudio {
    pub(crate) events: Events,
    wav: PathBuf,
    state: Mutex<State>,
}

struct State {
    sink: File,
    captures: usize,
    captured_samples: usize,
    played_samples: u64,
    preparations: usize,
    failed_preparations: usize,
    clock: u64,
    stages: Vec<Value>,
}

impl FileAudio {
    pub(crate) fn stage(&self, stage: Value) {
        self.state.lock().stages.push(stage);
        self.events.changed.notify_one();
    }

    pub(crate) fn report(&self) -> Value {
        let state = self.state.lock();
        json!({
            "captures": state.captures,
            "captured_samples": state.captured_samples,
            "played_samples": state.played_samples,
            "preparations": state.preparations,
            "failed_preparations": state.failed_preparations,
            "stages": state.stages,
        })
    }

    pub(super) fn input_available(&self) -> bool {
        fs::metadata(&self.wav).is_ok_and(|metadata| metadata.is_file())
    }

    pub(super) fn prepare(&self, input: &str, output: &str) -> Result<DeviceMedia, MediaError> {
        let ready = input == INPUT && output == OUTPUT && self.read_wav().is_ok();
        let mut state = self.state.lock();
        state.preparations += 1;
        state.failed_preparations += usize::from(!ready);
        state
            .stages
            .push(json!({"stage": "device_preparation", "ready": ready}));
        if !ready {
            return Err(MediaError::Device);
        }
        Ok(DeviceMedia {
            policy: OperationPolicy::ready(),
            input_id: input.into(),
            output_id: output.into(),
            input: None,
            output: None,
            effects: None,
            recorded_effects: Vec::new(),
            fixture_effects_enabled: Some(true),
            physical_cleanup_failed: false,
        })
    }

    pub(super) fn capture(
        &self,
        operation: &str,
        utterance: &str,
        defer_samples: bool,
        launch_active: Option<Arc<AtomicBool>>,
    ) -> Result<CaptureSession, MediaError> {
        if defer_samples || launch_active.is_some() {
            return Err(MediaError::Device);
        }
        let samples = self.read_wav()?;
        let capture = CaptureSession::test_admitted(operation, utterance, WIRE_RATE as u32, 1)?;
        capture.callback().on_samples(&samples);
        let mut state = self.state.lock();
        state.captures += 1;
        state.captured_samples += samples.len();
        state
            .stages
            .push(json!({"stage": "capture_admission", "samples": samples.len()}));
        Ok(capture)
    }

    fn read_wav(&self) -> Result<Vec<f32>, MediaError> {
        // The runner generates canonical PCM WAVs with a 44-byte header.
        let max = 44 + 2 * RAW_CALLBACK_CAP;
        let mut wav = Vec::new();
        File::open(&self.wav)
            .and_then(|file| file.take((max + 1) as u64).read_to_end(&mut wav))
            .map_err(|_| MediaError::Device)?;
        if !(46..=max).contains(&wav.len())
            || !wav.len().is_multiple_of(2)
            || &wav[0..4] != b"RIFF"
            || u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize != wav.len() - 8
            || &wav[8..24] != b"WAVEfmt \x10\0\0\0\x01\0\x01\0"
            || wav[24..28] != (WIRE_RATE as u32).to_le_bytes()
            || wav[28..32] != (WIRE_RATE as u32 * 2).to_le_bytes()
            || &wav[32..40] != b"\x02\0\x10\0data"
            || u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize != wav.len() - 44
        {
            return Err(MediaError::Device);
        }
        Ok(wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&sample| f32::from(i16::from_le_bytes(sample)) / f32::from(i16::MAX))
            .collect())
    }

    pub(super) fn drain(&self, output: &PlaybackSession) -> Result<Progress, MediaError> {
        let mut state = self.state.lock();
        let cursor = output.queue.lock().policy.rendered;
        let mut buffer = [0.0; FRAME];
        output
            .callback_for_test()
            .render(&mut buffer, 1, state.clock);
        // Advance beyond the estimated delivery time for this file callback.
        state.clock += 100_000_000;
        let progress = output.poll_estimated(state.clock)?;
        let count = usize::try_from(progress.cursor - cursor).map_err(|_| MediaError::Overflow)?;
        let rendered = buffer.get(..count).ok_or(MediaError::Loss)?;
        let pcm: Vec<u8> = rendered
            .iter()
            .flat_map(|sample| ((*sample * 32768.0).round() as i16).to_le_bytes())
            .collect();
        state.sink.write_all(&pcm).map_err(|_| MediaError::Device)?;
        state.played_samples += count as u64;
        if count > 0 {
            self.events.changed.notify_one();
        }
        if progress.complete && count > 0 {
            state
                .stages
                .push(json!({"stage": "playback_drain", "samples": progress.cursor}));
        }
        Ok(progress)
    }
}
