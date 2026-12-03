use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use parking_lot::Mutex;
#[cfg(any(windows, target_os = "macos"))]
use tokio::sync::Notify;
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
    #[cfg(any(windows, target_os = "macos"))]
    closed: Notify,
    application: Option<HeadlessAdmission>,
    #[cfg(windows)]
    audio: Option<Arc<super::IntegrationAudio>>,
}

impl Default for DesktopAdmission {
    fn default() -> Self {
        Self {
            decision: Mutex::new(()),
            open: Arc::new(AtomicBool::new(true)),
            #[cfg(any(windows, target_os = "macos"))]
            closed: Notify::new(),
            application: None,
            #[cfg(windows)]
            audio: None,
        }
    }
}

impl DesktopAdmission {
    pub(crate) fn new(
        application: Option<HeadlessAdmission>,
        #[cfg(windows)] audio: Option<Arc<super::IntegrationAudio>>,
    ) -> Self {
        Self {
            application,
            #[cfg(windows)]
            audio,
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
        let was_open = self.open.swap(false, Ordering::AcqRel);
        #[cfg(any(windows, target_os = "macos"))]
        if was_open {
            self.closed.notify_waiters();
        }
        was_open
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) async fn closed(&self) {
        let closed = self.closed.notified();
        if self.open.load(Ordering::Acquire) {
            closed.await;
        }
    }

    pub(crate) fn publish<T>(&self, operation: impl FnOnce() -> T) -> Option<T> {
        let _decision = self.decision.lock();
        self.allow(false, operation)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) async fn wait_for_protected_attach(&self) -> bool {
        if let Some(mut application) = self.application.clone() {
            if !application.wait_until_ready().await {
                return false;
            }
        }
        self.open.load(Ordering::Acquire)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) async fn wait_for_protected_retirement(&self) {
        if let Some(mut application) = self.application.clone() {
            application.wait_for_device_retirement().await;
        } else {
            self.closed().await;
        }
    }
}

impl AudioAdmission {
    #[cfg(windows)]
    pub(crate) fn integration_audio(&self) -> Option<&super::IntegrationAudio> {
        match self {
            Self::Desktop(owner) => owner.audio.as_deref(),
            Self::Headless(_) => None,
        }
    }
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
        #[cfg(windows)]
        mixer.lock().publish_sample_output();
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
            #[cfg(windows)]
            {
                let incumbent = self.0.mixer.lock().claim_id();
                AudioMixer::new_with_incumbent(device, Some(admission), failed, incumbent)
            }
            #[cfg(not(windows))]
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
                self.0.gate.publish(|| {
                    std::mem::swap(&mut *mixer, &mut candidate);
                    #[cfg(windows)]
                    mixer.publish_sample_output();
                    std::mem::swap(&mut *bank, &mut sfx);
                    std::mem::replace(current, writer)
                })
            })
        };
        replacement.cleanup_failed |= !candidate.stop_confirmed();
        if !published {
            return Err(closed());
        }
        Ok(())
    }
}
#[cfg(windows)]
mod claims {
    use std::{
        collections::HashMap,
        sync::{Arc, Weak},
    };

    use parking_lot::Mutex;
    use uuid::Uuid;

    use crate::application::settings_session::SettingsChoiceAvailability;

    use super::super::discovery::{AudioDirection, SelectionError};
    use super::super::sample::SampleFeed;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Use {
        Flight(AudioDirection),
        Temporary,
        Sample(Uuid),
    }

    struct Claim {
        endpoint: String,
        usage: Use,
        quarantined: bool,
        replaces: Option<Uuid>,
        output: Option<Weak<SampleFeed>>,
    }

    #[derive(Default)]
    pub(in crate::audio) struct AudioClaims(Mutex<HashMap<Uuid, Claim>>);

    impl AudioClaims {
        fn sample_target(
            claims: &HashMap<Uuid, Claim>,
            endpoint: &str,
        ) -> Result<Option<(Uuid, Arc<SampleFeed>)>, SelectionError> {
            let mut matching = claims
                .iter()
                .filter(|(_, claim)| claim.endpoint == endpoint);
            if claims
                .values()
                .any(|claim| claim.endpoint == endpoint && claim.quarantined)
            {
                return Err(SelectionError::CleanupUnconfirmed);
            }
            let Some((id, claim)) = matching.next() else {
                return Ok(None);
            };
            if matching.next().is_some()
                || claim.usage != Use::Flight(AudioDirection::Output)
                || claims
                    .values()
                    .any(|candidate| candidate.replaces == Some(*id))
            {
                return Err(SelectionError::Busy);
            }
            let output = claim
                .output
                .as_ref()
                .and_then(Weak::upgrade)
                .filter(|output| output.live())
                .ok_or(SelectionError::Busy)?;
            Ok(Some((*id, output)))
        }

        pub(in crate::audio) fn sample_availability(
            &self,
            endpoint: &str,
        ) -> SettingsChoiceAvailability {
            match Self::sample_target(&self.0.lock(), endpoint) {
                Ok(_) => SettingsChoiceAvailability::Available,
                Err(SelectionError::CleanupUnconfirmed) => {
                    SettingsChoiceAvailability::CleanupUnconfirmed
                }
                Err(_) => SettingsChoiceAvailability::Busy,
            }
        }

        pub(in crate::audio) fn reserve_sample(
            self: &Arc<Self>,
            endpoint: String,
        ) -> Result<(AudioClaim, Option<Arc<SampleFeed>>), SelectionError> {
            let mut claims = self.0.lock();
            let target = Self::sample_target(&claims, &endpoint)?;
            let id = Uuid::new_v4();
            claims.insert(
                id,
                Claim {
                    endpoint,
                    usage: target
                        .as_ref()
                        .map_or(Use::Temporary, |(parent, _)| Use::Sample(*parent)),
                    quarantined: false,
                    replaces: None,
                    output: None,
                },
            );
            Ok((
                AudioClaim {
                    owner: self.clone(),
                    id,
                },
                target.map(|(_, output)| output),
            ))
        }

        pub(in crate::audio) fn availability(&self, endpoint: &str) -> SettingsChoiceAvailability {
            let claims = self.0.lock();
            let mut status = SettingsChoiceAvailability::Available;
            for claim in claims.values().filter(|claim| claim.endpoint == endpoint) {
                if claim.quarantined {
                    return SettingsChoiceAvailability::CleanupUnconfirmed;
                }
                status = SettingsChoiceAvailability::Busy;
            }
            status
        }

        pub(in crate::audio) fn reserve(
            self: &Arc<Self>,
            endpoint: String,
        ) -> Result<AudioClaim, SelectionError> {
            self.admit(endpoint, Use::Temporary, None)
        }

        pub(in crate::audio) fn reserve_flight(
            self: &Arc<Self>,
            endpoint: String,
            direction: AudioDirection,
            incumbent: Option<Uuid>,
        ) -> Result<AudioClaim, SelectionError> {
            self.admit(endpoint, Use::Flight(direction), incumbent)
        }

        fn admit(
            self: &Arc<Self>,
            endpoint: String,
            usage: Use,
            incumbent: Option<Uuid>,
        ) -> Result<AudioClaim, SelectionError> {
            let mut claims = self.0.lock();
            if let Some(incumbent) = incumbent {
                let previous = claims.get(&incumbent).ok_or(SelectionError::Unavailable)?;
                if previous.quarantined {
                    return Err(SelectionError::CleanupUnconfirmed);
                }
                if previous.usage != usage
                    || claims.values().any(|claim| {
                        claim.usage == Use::Sample(incumbent) || claim.replaces == Some(incumbent)
                    })
                {
                    return Err(SelectionError::Busy);
                }
            }
            // Wasapi enumerations prove native endpoint identity before reaching
            // here. A different endpoint is independent. The same endpoint
            // aliases across directions and always shares this conflict check.
            let conflicts = || {
                claims
                    .iter()
                    .filter(|(_, claim)| claim.endpoint == endpoint)
            };
            if conflicts().any(|(_, claim)| claim.quarantined) {
                return Err(SelectionError::CleanupUnconfirmed);
            }
            if conflicts().any(|(token, claim)| Some(*token) != incumbent || claim.usage != usage) {
                return Err(SelectionError::Busy);
            }

            let id = Uuid::new_v4();
            claims.insert(
                id,
                Claim {
                    endpoint,
                    usage,
                    quarantined: false,
                    replaces: incumbent,
                    output: None,
                },
            );
            Ok(AudioClaim {
                owner: self.clone(),
                id,
            })
        }
    }

    /// A reservation belongs to one native use, including its pending stop.
    /// Commit the cleanup result after the native stream and workers retire.
    #[must_use]
    pub struct AudioClaim {
        owner: Arc<AudioClaims>,
        id: Uuid,
    }

    impl AudioClaim {
        /// Only lifecycle publication makes a flight output shareable. The
        /// incumbent reservation fences sample attachment even across endpoints.
        pub(in crate::audio) fn publish_output(&self, output: &Arc<SampleFeed>) {
            let mut claims = self.owner.0.lock();
            let previous = claims.get(&self.id).and_then(|claim| claim.replaces);
            if let Some(previous) = previous.and_then(|id| claims.get_mut(&id)) {
                if let Some(output) = previous.output.take().and_then(|output| output.upgrade()) {
                    output.retire();
                }
            }
            if let Some(claim) = claims.get_mut(&self.id) {
                claim.output = Some(Arc::downgrade(output));
            }
        }

        pub(in crate::audio) fn id(&self) -> Uuid {
            self.id
        }

        pub fn finish(self, confirmed: bool) {
            if confirmed {
                let mut claims = self.owner.0.lock();
                claims.remove(&self.id);
                for claim in claims
                    .values_mut()
                    .filter(|claim| claim.replaces == Some(self.id))
                {
                    claim.replaces = None;
                }
            }
        }
    }

    impl Drop for AudioClaim {
        fn drop(&mut self) {
            if let Some(claim) = self.owner.0.lock().get_mut(&self.id) {
                claim.quarantined = true;
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use std::{sync::Barrier, thread};

        use super::*;

        #[test]
        fn only_committed_outputs_share_and_different_endpoint_replacement_is_fenced() {
            let claims = Arc::new(AudioClaims::default());
            let flight = claims
                .reserve_flight("first".into(), AudioDirection::Output, None)
                .unwrap();
            assert!(matches!(
                claims.reserve_sample("first".into()),
                Err(SelectionError::Busy)
            ));
            let (feed, _callback) = SampleFeed::new(48_000, 8);
            flight.publish_output(&feed);
            let (sample, shared) = claims.reserve_sample("first".into()).unwrap();
            assert!(Arc::ptr_eq(&shared.unwrap(), &feed));
            assert!(matches!(
                claims.reserve_flight("second".into(), AudioDirection::Output, Some(flight.id())),
                Err(SelectionError::Busy)
            ));
            sample.finish(true);
            let candidate = claims
                .reserve_flight("second".into(), AudioDirection::Output, Some(flight.id()))
                .unwrap();
            assert!(matches!(
                claims.reserve_sample("first".into()),
                Err(SelectionError::Busy)
            ));
            candidate.finish(true); // Failed candidate restores incumbent eligibility.
            let (sample, _) = claims.reserve_sample("first".into()).unwrap();
            sample.finish(true);
            let candidate = claims
                .reserve_flight("second".into(), AudioDirection::Output, Some(flight.id()))
                .unwrap();
            let (next, _next_callback) = SampleFeed::new(48_000, 8);
            candidate.publish_output(&next);
            assert!(!feed.live());
            assert!(matches!(
                claims.reserve_sample("first".into()),
                Err(SelectionError::Busy)
            ));
            let (sample, shared) = claims.reserve_sample("second".into()).unwrap();
            assert!(Arc::ptr_eq(&shared.unwrap(), &next));
            sample.finish(true);
            flight.finish(true);
            candidate.finish(true);
        }

        #[test]
        fn sample_attachment_races_replacement_through_the_same_incumbent_reservation() {
            let claims = Arc::new(AudioClaims::default());
            let flight = claims
                .reserve_flight("first".into(), AudioDirection::Output, None)
                .unwrap();
            let (feed, _callback) = SampleFeed::new(48_000, 8);
            flight.publish_output(&feed);
            let start = Barrier::new(2);
            thread::scope(|scope| {
                let sample = scope.spawn(|| {
                    start.wait();
                    claims.reserve_sample("first".into())
                });
                start.wait();
                let replacement = claims.reserve_flight(
                    "second".into(),
                    AudioDirection::Output,
                    Some(flight.id()),
                );
                match (sample.join().unwrap(), replacement) {
                    (Ok((claim, Some(_))), Err(SelectionError::Busy))
                    | (Err(SelectionError::Busy), Ok(claim)) => claim.finish(true),
                    _ => panic!("sample and incumbent replacement cannot both be admitted"),
                }
            });
            flight.finish(true);
        }

        #[test]
        fn aliases_conflict_across_directions_but_independent_duplex_can_coexist() {
            let owner = Arc::new(AudioClaims::default());
            let render = owner
                .reserve_flight("render".into(), AudioDirection::Output, None)
                .unwrap();
            assert!(matches!(
                owner.reserve_flight("render".into(), AudioDirection::Input, None),
                Err(SelectionError::Busy)
            ));
            assert!(matches!(
                owner.reserve("render".into()),
                Err(SelectionError::Busy)
            ));
            let capture = owner
                .reserve_flight("capture".into(), AudioDirection::Input, None)
                .unwrap();
            assert!(matches!(
                owner.reserve("capture".into()),
                Err(SelectionError::Busy)
            ));
            render.finish(true);
            capture.finish(true);
        }

        #[test]
        fn flight_and_temporary_acquisition_use_one_atomic_decision() {
            let owner = Arc::new(AudioClaims::default());
            let start = Barrier::new(2);
            let (flight, temporary) = thread::scope(|scope| {
                let flight = scope.spawn(|| {
                    start.wait();
                    owner.reserve_flight("capture".into(), AudioDirection::Input, None)
                });
                start.wait();
                let temporary = owner.reserve("capture".into());
                (flight.join().unwrap(), temporary)
            });
            match (flight, temporary) {
                (Ok(winner), Err(SelectionError::Busy))
                | (Err(SelectionError::Busy), Ok(winner)) => {
                    winner.finish(true);
                }
                _ => panic!("exactly one claimant must win"),
            }
            owner.reserve("capture".into()).unwrap().finish(true);
        }

        #[test]
        fn replacement_keeps_each_exact_token_until_its_own_cleanup() {
            let owner = Arc::new(AudioClaims::default());
            let old = owner
                .reserve_flight("old".into(), AudioDirection::Output, None)
                .unwrap();
            let same = owner
                .reserve_flight("old".into(), AudioDirection::Output, Some(old.id()))
                .unwrap();
            // Exempting one incumbent does not exempt an existing candidate.
            assert!(matches!(
                owner.reserve_flight("old".into(), AudioDirection::Output, Some(old.id())),
                Err(SelectionError::Busy)
            ));
            same.finish(true);
            assert!(matches!(
                owner.reserve("old".into()),
                Err(SelectionError::Busy)
            ));

            let new = owner
                .reserve_flight("new".into(), AudioDirection::Output, Some(old.id()))
                .unwrap();
            drop(old);
            assert!(matches!(
                owner.reserve("old".into()),
                Err(SelectionError::CleanupUnconfirmed)
            ));
            assert!(matches!(
                owner.reserve("new".into()),
                Err(SelectionError::Busy)
            ));
            new.finish(true);
            owner.reserve("new".into()).unwrap().finish(true);
        }
    }
}

#[cfg(windows)]
pub use claims::AudioClaim;
#[cfg(windows)]
pub(in crate::audio) use claims::AudioClaims;
