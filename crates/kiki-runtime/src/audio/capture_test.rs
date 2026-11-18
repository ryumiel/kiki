//! Lease-owned microphone measurement. No samples leave the native callback.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};

use cpal::traits::{DeviceTrait, StreamTrait};
use futures_util::future::BoxFuture;
use tokio::{sync::watch, task::JoinHandle};

use crate::application::settings_session::{
    LeaseResult, SettingsAdapters, SettingsSelection, SettingsSessionCode, TemporaryActivation,
    TemporaryDevice, TemporaryDeviceCompletion, TemporarySettingsKind, TemporarySettingsParameters,
};

use super::{release_native_stream, AudioClaim, AudioDirection, IntegrationAudio, NativeStream};

// Publish at the administration profile's existing refresh budget. The native
// callback retains two scalars and a sequence word, never a media queue.
#[derive(Default)]
struct Meter {
    levels: AtomicU64,
    sequence: AtomicU64,
    failed: AtomicBool,
}

impl Meter {
    fn measure(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let mut square = 0.0_f64;
        let mut peak = 0.0_f32;
        for &sample in samples {
            if !sample.is_finite() {
                self.failed.store(true, Ordering::Release);
                return;
            }
            let sample = sample.clamp(-1.0, 1.0);
            square += f64::from(sample).powi(2);
            peak = peak.max(sample.abs());
        }
        let rms = (square / samples.len() as f64).sqrt() as f32;
        self.levels.store(
            (u64::from(rms.to_bits()) << 32) | u64::from(peak.to_bits()),
            Ordering::Release,
        );
        self.sequence.fetch_add(1, Ordering::Release);
    }

    fn result(&self) -> LeaseResult {
        let levels = self.levels.load(Ordering::Acquire);
        LeaseResult::Capture {
            rms: f32::from_bits((levels >> 32) as u32),
            peak: f32::from_bits(levels as u32),
        }
    }
}

fn input(
    parameters: &TemporarySettingsParameters,
) -> Result<&SettingsSelection, SettingsSessionCode> {
    match parameters {
        TemporarySettingsParameters::CaptureTest { input } => Ok(input),
        _ => Err(SettingsSessionCode::InvalidRequest),
    }
}

pub(super) fn register(
    audio: &Arc<IntegrationAudio>,
    adapters: &mut SettingsAdapters,
) -> Result<(), SettingsSessionCode> {
    let validate = audio.clone();
    let prepare = audio.clone();
    adapters.register_device(
        TemporarySettingsKind::CaptureTest,
        move |parameters| {
            // Admission has no native stream effects. Actual acquisition repeats
            // this same resolver/gate in the retained worker, closing the race.
            let selected = validate.reserve_selection(AudioDirection::Input, input(parameters)?)?;
            selected.claim.finish(true);
            Ok(())
        },
        move |parameters| {
            Ok(Box::new(CaptureTest {
                audio: prepare.clone(),
                selection: input(parameters)?.clone(),
                meter: Arc::default(),
                stop: None,
                worker: None,
                retired: None,
            }))
        },
    )
}

struct CaptureTest {
    audio: Arc<IntegrationAudio>,
    selection: SettingsSelection,
    meter: Arc<Meter>,
    stop: Option<std::sync::mpsc::Sender<()>>,
    worker: Option<JoinHandle<CaptureRetirement>>,
    retired: Option<bool>,
}

struct CaptureRetirement {
    claim: Option<AudioClaim>,
    confirmed: bool,
}

impl CaptureRetirement {
    fn finish(self) -> bool {
        if let Some(claim) = self.claim {
            claim.finish(self.confirmed);
        }
        self.confirmed
    }
}

fn run_native(
    audio: Arc<IntegrationAudio>,
    selection: SettingsSelection,
    meter: Arc<Meter>,
    activation: TemporaryActivation,
    started: watch::Sender<Option<Result<(), SettingsSessionCode>>>,
    stop: std::sync::mpsc::Receiver<()>,
) -> CaptureRetirement {
    let selected = match audio.reserve_selection(AudioDirection::Input, &selection) {
        Ok(selected) => selected,
        Err(error) => {
            started.send_replace(Some(Err(error.into())));
            return CaptureRetirement {
                claim: None,
                confirmed: true,
            };
        }
    };
    let samples = meter.clone();
    let errors = meter.clone();
    let confirmed = run_stream(
        activation,
        started,
        stop,
        || {
            selected
                .device
                .build_input_stream(
                    &selected.config.into(),
                    move |data: &[f32], _| samples.measure(data),
                    move |error| {
                        log::warn!("Settings microphone stream failed: {error}");
                        errors.failed.store(true, Ordering::Release);
                    },
                    None,
                )
                .map_err(|_| SettingsSessionCode::Unavailable)
        },
        |native| native.play().map_err(|_| SettingsSessionCode::Unavailable),
    );
    // The completed blocking task retains the claim in its result until the
    // cleanup owner joins it. A dropped/unobserved result quarantines the claim.
    CaptureRetirement {
        claim: Some(selected.claim),
        confirmed,
    }
}

fn run_stream<S: NativeStream>(
    activation: TemporaryActivation,
    started: watch::Sender<Option<Result<(), SettingsSessionCode>>>,
    stop: std::sync::mpsc::Receiver<()>,
    allocate: impl FnOnce() -> Result<S, SettingsSessionCode>,
    play: impl FnOnce(&S) -> Result<(), SettingsSessionCode>,
) -> bool {
    let native = match allocate() {
        Ok(native) => native,
        Err(error) => {
            started.send_replace(Some(Err(error)));
            return true;
        }
    };
    // Allocation and all waits remain outside the short activation fence.
    // Keep the stream even when revocation wins or native play fails.
    let result = activation
        .activate(|| play(&native))
        .and_then(|result| result);
    started.send_replace(Some(result));
    if result.is_ok() {
        let _ = stop.recv();
    }
    release_native_stream(Some(Box::new(native)), true)
}

impl TemporaryDevice for CaptureTest {
    fn start(
        &mut self,
        activation: TemporaryActivation,
    ) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        Box::pin(async move {
            let (started, mut ready) = watch::channel(None);
            let (stop, receiver) = std::sync::mpsc::channel();
            self.stop = Some(stop);
            let audio = self.audio.clone();
            let selection = self.selection.clone();
            let meter = self.meter.clone();
            self.worker = Some(tokio::task::spawn_blocking(move || {
                run_native(audio, selection, meter, activation, started, receiver)
            }));
            ready
                .wait_for(Option::is_some)
                .await
                .map_err(|_| SettingsSessionCode::Unavailable)?;
            let result = (*ready.borrow()).expect("ready result");
            result?;
            Ok(())
        })
    }

    fn observe<'a>(
        &'a mut self,
        report: &'a mut (dyn FnMut(LeaseResult) + Send),
    ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, SettingsSessionCode>> {
        Box::pin(async {
            let limits = kiki_api::integration_admin::Limits::default();
            let mut tick =
                tokio::time::interval(Duration::from_millis(limits.min_refresh_interval_ms));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut sequence = 0;
            let mut progress = tokio::time::Instant::now();
            loop {
                tick.tick().await;
                if self.meter.failed.load(Ordering::Acquire) {
                    return Err(SettingsSessionCode::Unavailable);
                }
                let next = self.meter.sequence.load(Ordering::Acquire);
                if next != sequence {
                    sequence = next;
                    progress = tokio::time::Instant::now();
                    report(self.meter.result());
                } else if progress.elapsed() >= Duration::from_millis(limits.attachment_timeout_ms)
                {
                    // A stalled stream cannot keep displaying a successful old
                    // level. This bounds missing native progress, not test time.
                    return Err(SettingsSessionCode::Unavailable);
                }
            }
        })
    }

    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        Box::pin(async {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(worker) = self.worker.as_mut() {
                self.retired = Some(match worker.await {
                    Ok(retirement) => retirement.finish(),
                    Err(_) => false,
                });
                self.worker = None;
            }
            if self.retired.unwrap_or(true) {
                Ok(())
            } else {
                Err(SettingsSessionCode::CleanupUnconfirmed)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::settings_session::temporary_activation_fixture;
    use std::sync::atomic::AtomicUsize;

    struct DelayedRelease {
        release_entered: parking_lot::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        finish_release: parking_lot::Mutex<std::sync::mpsc::Receiver<()>>,
        dropped: Arc<AtomicBool>,
    }

    impl NativeStream for DelayedRelease {
        fn stop_confirmed(&self) -> bool {
            if let Some(entered) = self.release_entered.lock().take() {
                let _ = entered.send(());
            }
            let _ = self.finish_release.lock().recv();
            true
        }
    }

    impl Drop for DelayedRelease {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::Release);
        }
    }

    fn idle() -> CaptureTest {
        CaptureTest {
            audio: Arc::new(IntegrationAudio::new()),
            selection: SettingsSelection {
                id: "input-0".into(),
                generation: "fixture".into(),
            },
            meter: Arc::default(),
            stop: None,
            worker: None,
            retired: None,
        }
    }

    #[tokio::test]
    async fn revoked_delayed_allocation_never_plays_and_retains_release_join_custody() {
        let (activation, revoke) = temporary_activation_fixture(Duration::from_secs(30));
        let activated = Arc::new(AtomicUsize::new(0));
        let dropped = Arc::new(AtomicBool::new(false));
        let (finish_release, release_allowed) = std::sync::mpsc::channel();
        let (entered, allocation_entered) = tokio::sync::oneshot::channel();
        let (proceed, allocation_allowed) = std::sync::mpsc::channel();
        let (release_entered, releasing) = tokio::sync::oneshot::channel();
        let (started, mut ready) = watch::channel(None);
        let (stop, stopped) = std::sync::mpsc::channel();
        let stream = DelayedRelease {
            release_entered: parking_lot::Mutex::new(Some(release_entered)),
            finish_release: parking_lot::Mutex::new(release_allowed),
            dropped: dropped.clone(),
        };
        let plays = activated.clone();
        let mut capture = idle();
        capture.stop = Some(stop);
        capture.worker = Some(tokio::task::spawn_blocking(move || {
            let confirmed = run_stream(
                activation,
                started,
                stopped,
                || {
                    let _ = entered.send(());
                    allocation_allowed.recv().unwrap();
                    Ok(stream)
                },
                |_| {
                    plays.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
            );
            CaptureRetirement {
                claim: None,
                confirmed,
            }
        }));
        allocation_entered.await.unwrap();
        revoke();
        proceed.send(()).unwrap();
        ready.wait_for(Option::is_some).await.unwrap();
        assert_eq!(*ready.borrow(), Some(Err(SettingsSessionCode::Unavailable)));
        releasing.await.unwrap();
        assert_eq!(activated.load(Ordering::SeqCst), 0);
        assert!(!dropped.load(Ordering::Acquire));
        let mut cleanup = capture.cleanup();
        tokio::select! {
            biased;
            result = &mut cleanup => panic!("retired before native release/join: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        drop(cleanup);
        assert!(capture.worker.is_some());
        assert_eq!(capture.retired, None);
        finish_release.send(()).unwrap();
        capture.cleanup().await.unwrap();
        assert!(dropped.load(Ordering::Acquire));
        assert_eq!(capture.retired, Some(true));
        assert_eq!(activated.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn meter_bounds_levels_and_rejects_nonfinite_native_samples() {
        let meter = Meter::default();
        meter.measure(&[]);
        assert_eq!(meter.sequence.load(Ordering::Acquire), 0);
        meter.measure(&[0.5, -0.5]);
        assert!(matches!(
            meter.result(),
            LeaseResult::Capture {
                rms: 0.5,
                peak: 0.5
            }
        ));
        meter.measure(&[2.0, -2.0]);
        assert!(matches!(
            meter.result(),
            LeaseResult::Capture {
                rms: 1.0,
                peak: 1.0
            }
        ));
        meter.measure(&[f32::NAN]);
        assert!(meter.failed.load(Ordering::Acquire));
        assert_eq!(meter.sequence.load(Ordering::Acquire), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn missing_native_progress_fails_instead_of_repeating_old_levels() {
        let mut capture = idle();
        capture.meter.measure(&[0.5]);
        let mut reports = Vec::new();
        let mut report = |result| reports.push(result);
        assert_eq!(
            capture.observe(&mut report).await.err(),
            Some(SettingsSessionCode::Unavailable)
        );
        assert_eq!(reports.len(), 1);
    }

    #[tokio::test]
    async fn cleanup_keeps_join_custody_when_its_observer_is_cancelled() {
        let mut capture = idle();
        let (stop, stopped) = std::sync::mpsc::channel();
        let (finish, waiting) = std::sync::mpsc::channel();
        let (ack, acknowledged) = tokio::sync::oneshot::channel();
        capture.stop = Some(stop);
        capture.worker = Some(tokio::task::spawn_blocking(move || {
            stopped.recv().unwrap();
            let _ = ack.send(());
            waiting.recv().unwrap();
            CaptureRetirement {
                claim: None,
                confirmed: true,
            }
        }));
        let mut cleanup = capture.cleanup();
        tokio::select! {
            result = &mut cleanup => panic!("retired before native worker: {result:?}"),
            _ = acknowledged => {}
        }
        drop(cleanup);
        assert!(capture.worker.is_some());
        finish.send(()).unwrap();
        capture.cleanup().await.unwrap();
        assert_eq!(capture.retired, Some(true));
        assert!(capture.worker.is_none());
    }

    #[tokio::test]
    async fn native_join_failure_cannot_claim_confirmed_cleanup() {
        let mut capture = idle();
        capture.worker = Some(tokio::task::spawn_blocking(|| CaptureRetirement {
            claim: None,
            confirmed: false,
        }));
        assert_eq!(
            capture.cleanup().await,
            Err(SettingsSessionCode::CleanupUnconfirmed)
        );
        assert_eq!(
            capture.cleanup().await,
            Err(SettingsSessionCode::CleanupUnconfirmed)
        );
    }
}
