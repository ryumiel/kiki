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
    application: Option<HeadlessAdmission>,
}

impl Default for DesktopAdmission {
    fn default() -> Self {
        Self {
            decision: Mutex::new(()),
            open: Arc::new(AtomicBool::new(true)),
            application: None,
        }
    }
}

impl DesktopAdmission {
    pub(crate) fn new(application: Option<HeadlessAdmission>) -> Self {
        Self {
            application,
            ..Self::default()
        }
    }

    fn allow<T>(&self, during_startup: bool, operation: impl FnOnce() -> T) -> Option<T> {
        if !self.open.load(Ordering::Acquire) {
            return None;
        }
        match &self.application {
            Some(application) => application.allow_desktop_audio(during_startup, operation),
            None => Some(operation()),
        }
    }

    pub(crate) fn close(&self) -> bool {
        let _decision = self.decision.lock();
        self.open.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn publish<T>(&self, operation: impl FnOnce() -> T) -> Option<T> {
        let _decision = self.decision.lock();
        self.allow(false, operation)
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
            Self::Desktop(owner) => owner.allow(false, || ()).is_some(),
        }
    }

    pub(crate) fn allows_startup_acquisition(&self) -> bool {
        match self {
            Self::Headless(owner) => owner.allows_startup_acquisition(),
            Self::Desktop(owner) => owner.allow(true, || ()).is_some(),
        }
    }

    pub(crate) fn admit_audio_callback(&self, active: &AtomicBool, during_startup: bool) -> bool {
        match self {
            Self::Headless(owner) => owner.admit_audio_callback(active, during_startup),
            Self::Desktop(owner) => {
                let _decision = owner.decision.lock();
                owner
                    .allow(during_startup, || active.store(true, Ordering::Release))
                    .is_some()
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
    retiring: watch::Sender<bool>,
    ptt: Mutex<Option<tokio::task::JoinHandle<bool>>>,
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
            retiring: watch::channel(false).0,
            ptt: Mutex::default(),
            completion,
            complete,
        }))
    }

    pub(crate) fn admission(&self) -> Arc<DesktopAdmission> {
        self.0.gate.clone()
    }

    pub(crate) fn retirement_signal(&self) -> watch::Receiver<bool> {
        self.0.retiring.subscribe()
    }

    // Wiring registers the loop before Desktop exposes its commands or Quit.
    pub(crate) fn track_ptt_retirement(&self, task: tokio::task::JoinHandle<bool>) {
        *self.0.ptt.lock() = Some(task);
    }

    /// Close admission immediately and schedule cleanup once.
    pub fn begin_retirement(&self) {
        if !self.0.gate.close() {
            return;
        }
        self.0.retiring.send_replace(true);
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
            let ptt = owner.0.ptt.lock().take();
            let ptt_stop = async {
                match ptt {
                    Some(task) => matches!(task.await, Ok(true)),
                    None => true,
                }
            };
            let (capture, mixer, ptt) = tokio::join!(capture_stop, mixer_stop, ptt_stop);
            owner.0.complete.send_replace(Some(
                matches!(capture, Ok(true)) && matches!(mixer, Ok(true)) && ptt,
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
        let mut sfx = match SfxBank::load(&resolve_sfx_dir(), candidate.device_sample_rate()) {
            Ok(sfx) => sfx,
            Err(error) => {
                replacement.cleanup_failed |= !candidate.stop_confirmed();
                return Err(OutputReplacementError::SoundEffects(error));
            }
        };

        let published = {
            let mut bank = self.0.sfx.lock();
            let mut mixer = self.0.mixer.lock();
            self.0.writer.swap_state_with(|current| {
                let _decision = self.0.gate.decision.lock();
                if !self.0.gate.open.load(Ordering::Acquire) {
                    return None;
                }
                std::mem::swap(&mut *mixer, &mut candidate);
                std::mem::swap(&mut *bank, &mut sfx);
                Some(std::mem::replace(current, writer))
            })
        };
        replacement.cleanup_failed |= !candidate.stop_confirmed();
        if !published {
            return Err(closed());
        }
        Ok(())
    }
}
