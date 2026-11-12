use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use parking_lot::Mutex;
use tokio::{runtime::Handle, sync::watch};

use crate::{application::HeadlessAdmission, error::AudioError, RuntimeError};

use super::{resolve_sfx_dir, AudioCapture, AudioMixer, MixerHandle, RioWriteState, SfxBank};

#[derive(Clone)]
pub(crate) enum AudioAdmission {
    Headless(HeadlessAdmission),
    Desktop(Arc<DesktopAdmission>),
}

pub(crate) struct DesktopAdmission {
    decision: Mutex<()>,
    open: Arc<AtomicBool>,
}

impl Default for DesktopAdmission {
    fn default() -> Self {
        Self {
            decision: Mutex::new(()),
            open: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl AudioAdmission {
    pub(crate) fn desktop_callback_gate(&self) -> Option<Arc<AtomicBool>> {
        match self {
            Self::Desktop(owner) => Some(owner.open.clone()),
            Self::Headless(_) => None,
        }
    }

    pub(crate) fn allows_work(&self) -> bool {
        match self {
            Self::Headless(owner) => owner.allows_work(),
            Self::Desktop(owner) => owner.open.load(Ordering::Acquire),
        }
    }

    pub(crate) fn allows_startup_acquisition(&self) -> bool {
        match self {
            Self::Headless(owner) => owner.allows_startup_acquisition(),
            Self::Desktop(owner) => owner.open.load(Ordering::Acquire),
        }
    }

    pub(crate) fn admit_audio_callback(&self, active: &AtomicBool, during_startup: bool) -> bool {
        match self {
            Self::Headless(owner) => owner.admit_audio_callback(active, during_startup),
            Self::Desktop(owner) => {
                let _decision = owner.decision.lock();
                let open = owner.open.load(Ordering::Acquire);
                if open {
                    active.store(true, Ordering::Release);
                }
                open
            }
        }
    }
}

/// Runtime-owned Desktop capture and output retirement.
#[derive(Clone)]
pub struct DesktopAudioLifecycle(Arc<DesktopAudio>);

struct DesktopAudio {
    runtime: Handle,
    gate: Arc<DesktopAdmission>,
    capture: Arc<AudioCapture>,
    mixer: Arc<Mutex<AudioMixer>>,
    writer: Arc<MixerHandle>,
    sfx: Arc<Mutex<SfxBank>>,
    replacement: Mutex<Replacement>,
    completion: watch::Receiver<Option<bool>>,
    complete: watch::Sender<Option<bool>>,
}

#[derive(Default)]
struct Replacement {
    cleanup_failed: bool,
}

/// Failure stage of a Desktop output change.
#[derive(Debug)]
pub enum OutputReplacementError {
    Device(RuntimeError),
    SoundEffects(AudioError),
}

impl DesktopAudioLifecycle {
    pub(crate) fn new(
        runtime: Handle,
        gate: Arc<DesktopAdmission>,
        capture: Arc<AudioCapture>,
        mixer: Arc<Mutex<AudioMixer>>,
        writer: Arc<MixerHandle>,
        sfx: Arc<Mutex<SfxBank>>,
    ) -> Self {
        let (complete, completion) = watch::channel(None);
        Self(Arc::new(DesktopAudio {
            runtime,
            gate,
            capture,
            mixer,
            writer,
            sfx,
            replacement: Mutex::default(),
            completion,
            complete,
        }))
    }

    /// Close admission immediately and schedule cleanup once.
    pub fn begin_retirement(&self) {
        let _decision = self.0.gate.decision.lock();
        if !self.0.gate.open.swap(false, Ordering::AcqRel) {
            return;
        }
        let owner = self.clone();
        self.0.runtime.spawn(async move {
            let capture = owner.0.capture.clone();
            let capture_stop = tokio::task::spawn_blocking(move || capture.stop_confirmed());
            let output = owner.clone();
            let mixer_stop = tokio::task::spawn_blocking(move || {
                let replacement = output.0.replacement.lock();
                let stop = output.0.mixer.lock().take_stop();
                stop.finish() && !replacement.cleanup_failed
            });
            let (capture, mixer) = tokio::join!(capture_stop, mixer_stop);
            owner.0.complete.send_replace(Some(
                matches!(capture, Ok(true)) && matches!(mixer, Ok(true)),
            ));
        });
    }

    /// Observe the same result across callers. Dropping this future leaves cleanup running.
    pub async fn wait_for_retirement(&self) -> bool {
        let mut completion = self.0.completion.clone();
        completion
            .wait_for(Option::is_some)
            .await
            .is_ok_and(|result| *result == Some(true))
    }

    /// Replace output using the same admission and cleanup owner as Quit.
    pub fn replace_output(&self, device: Option<&str>) -> Result<(), OutputReplacementError> {
        self.replace_output_with(|admission, failed| {
            AudioMixer::new_with_admission(device, Some(admission), failed)
        })
    }

    pub(crate) fn replace_output_with(
        &self,
        acquire: impl FnOnce(
            &AudioAdmission,
            &mut bool,
        ) -> Result<(AudioMixer, RioWriteState), RuntimeError>,
    ) -> Result<(), OutputReplacementError> {
        let closed = || {
            OutputReplacementError::Device(
                AudioError::Hardware("playback admission closed".into()).into(),
            )
        };
        let admission = AudioAdmission::Desktop(self.0.gate.clone());
        let mut replacement = self.0.replacement.lock();
        if !admission.allows_work() {
            return Err(closed());
        }

        let (mut candidate, writer) = acquire(&admission, &mut replacement.cleanup_failed)
            .map_err(OutputReplacementError::Device)?;
        let sfx = match SfxBank::load(&resolve_sfx_dir(), candidate.device_sample_rate()) {
            Ok(sfx) => sfx,
            Err(error) => {
                replacement.cleanup_failed |= !candidate.stop_confirmed();
                return Err(OutputReplacementError::SoundEffects(error));
            }
        };

        {
            let mut bank = self.0.sfx.lock();
            let mut mixer = self.0.mixer.lock();
            let decision = self.0.gate.decision.lock();
            if self.0.gate.open.load(Ordering::Acquire) {
                self.0.writer.swap_state(writer);
                std::mem::swap(&mut *mixer, &mut candidate);
                *bank = sfx;
            } else {
                drop(decision);
                drop(mixer);
                drop(bank);
                replacement.cleanup_failed |= !candidate.stop_confirmed();
                return Err(closed());
            }
        }
        replacement.cleanup_failed |= !candidate.stop_confirmed();
        Ok(())
    }
}
