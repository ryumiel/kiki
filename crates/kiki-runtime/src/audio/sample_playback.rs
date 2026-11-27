//! Windows settings sample adapter. The retained worker owns allocation and
//! contribution retirement; the settings observer never owns native custody.

use futures_util::future::BoxFuture;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::{
    io::Cursor,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};
use tokio::sync::watch;

use super::{
    codec::decode_ogg_opus_pcm16_mono_48khz,
    discovery::{SampleOutput, SelectedSampleOutput},
    AudioClaim, AudioMixer, IntegrationAudio,
};
use crate::application::settings_session::{
    LeaseResult, SettingsAdapters, SettingsChoice, SettingsChoiceAvailability,
    SettingsChoiceCategory, SettingsSelection, SettingsSessionCode, TemporaryActivation,
    TemporaryDevice, TemporaryDeviceCompletion, TemporarySettingsKind, TemporarySettingsParameters,
};

const POLL: Duration = Duration::from_millis(5);
const SOURCE_RATE: u32 = 48_000;
const SAMPLES: [(&str, &[u8]); 5] = [
    (
        "Ara",
        include_bytes!("../../../../desktop/src/assets/voices/Ara.opus"),
    ),
    (
        "Eve",
        include_bytes!("../../../../desktop/src/assets/voices/Eve.opus"),
    ),
    (
        "Leo",
        include_bytes!("../../../../desktop/src/assets/voices/Leo.opus"),
    ),
    (
        "Rex",
        include_bytes!("../../../../desktop/src/assets/voices/Rex.opus"),
    ),
    (
        "Sal",
        include_bytes!("../../../../desktop/src/assets/voices/Sal.opus"),
    ),
];

struct Catalog {
    generation: String,
}

impl Catalog {
    fn resolve(&self, selection: &SettingsSelection) -> Result<&'static [u8], SettingsSessionCode> {
        if selection.generation != self.generation {
            return Err(SettingsSessionCode::StaleRevision);
        }
        SAMPLES
            .iter()
            .find(|(id, _)| *id == selection.id)
            .map(|(_, bytes)| *bytes)
            .filter(|bytes| bytes.starts_with(b"OggS"))
            .ok_or(SettingsSessionCode::Unavailable)
    }
}

pub(super) fn register(
    audio: &Arc<IntegrationAudio>,
    adapters: &mut SettingsAdapters,
) -> Result<(), SettingsSessionCode> {
    let catalog = Arc::new(Catalog {
        generation: uuid::Uuid::new_v4().to_string(),
    });
    let choices = catalog.clone();
    adapters.register_choices(SettingsChoiceCategory::VoiceSample, move |emit| {
        for (id, bytes) in SAMPLES {
            emit(SettingsChoice {
                id: id.into(),
                label: id.into(),
                saved_selection: None,
                is_default: id == "Sal",
                availability: if bytes.starts_with(b"OggS") {
                    SettingsChoiceAvailability::Available
                } else {
                    SettingsChoiceAvailability::Unavailable
                },
            })?;
        }
        Ok(choices.generation.clone())
    })?;
    let validate = catalog.clone();
    let audio = audio.clone();
    adapters.register_device(
        TemporarySettingsKind::SamplePlayback,
        move |parameters| {
            let TemporarySettingsParameters::SamplePlayback { sample, .. } = parameters else {
                return Err(SettingsSessionCode::InvalidRequest);
            };
            validate.resolve(sample).map(|_| ())
        },
        move |parameters| {
            let TemporarySettingsParameters::SamplePlayback { sample, output } = parameters else {
                return Err(SettingsSessionCode::InvalidRequest);
            };
            let bytes = catalog.resolve(sample)?;
            let selected = audio.reserve_sample(output)?;
            Ok(Box::new(Playback::new(
                selected,
                bytes,
                LeaseResult::Sample {
                    sample_id: sample.id.clone(),
                    output_id: output.id.clone(),
                },
            )))
        },
    )
}

#[derive(Clone, Copy)]
enum Progress {
    Starting,
    Running,
    Drained,
    Cancelled,
    Failed(SettingsSessionCode),
}

struct Retirement {
    claim: AudioClaim,
    confirmed: bool,
}

struct Playback {
    selected: Option<SelectedSampleOutput>,
    bytes: &'static [u8],
    result: LeaseResult,
    cancel: Arc<AtomicBool>,
    progress: watch::Receiver<Progress>,
    worker: Option<tokio::task::JoinHandle<Retirement>>,
    retirement: Option<Retirement>,
    #[cfg(test)]
    first_submission_observed: Option<tokio::sync::oneshot::Sender<()>>,
}

impl Playback {
    fn new(selected: SelectedSampleOutput, bytes: &'static [u8], result: LeaseResult) -> Self {
        let (_, progress) = watch::channel(Progress::Starting);
        Self {
            selected: Some(selected),
            bytes,
            result,
            cancel: Arc::new(AtomicBool::new(false)),
            progress,
            worker: None,
            retirement: None,
            #[cfg(test)]
            first_submission_observed: None,
        }
    }
}

impl TemporaryDevice for Playback {
    fn start(
        &mut self,
        activation: TemporaryActivation,
    ) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        let selected = self.selected.take().expect("sample startup once");
        let cancel = self.cancel.clone();
        let bytes = self.bytes;
        let (progress, receiver) = watch::channel(Progress::Starting);
        self.progress = receiver;
        #[cfg(test)]
        let first_submission_observed = self.first_submission_observed.take();
        self.worker = Some(tokio::task::spawn_blocking(move || {
            run(
                selected,
                bytes,
                activation,
                cancel,
                progress,
                #[cfg(test)]
                first_submission_observed,
            )
        }));
        Box::pin(async {
            let ready = self
                .progress
                .wait_for(|status| !matches!(status, Progress::Starting))
                .await
                .map_err(|_| SettingsSessionCode::Unavailable)?;
            match *ready {
                Progress::Running | Progress::Drained => Ok(()),
                Progress::Failed(code) => Err(code),
                _ => Err(SettingsSessionCode::Unavailable),
            }
        })
    }

    fn observe<'a>(
        &'a mut self,
        _report: &'a mut (dyn FnMut(LeaseResult) + Send),
    ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, SettingsSessionCode>> {
        Box::pin(async {
            let terminal = self
                .progress
                .wait_for(|status| !matches!(status, Progress::Starting | Progress::Running))
                .await
                .map_err(|_| SettingsSessionCode::Unavailable)?;
            match *terminal {
                Progress::Drained => Ok(TemporaryDeviceCompletion::Succeeded(self.result.clone())),
                Progress::Cancelled => Ok(TemporaryDeviceCompletion::Cancelled),
                Progress::Failed(code) => Err(code),
                _ => unreachable!(),
            }
        })
    }

    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        self.cancel.store(true, Ordering::Release);
        Box::pin(async {
            if let Some(selected) = self.selected.take() {
                // Admission can retire before the common worker calls start.
                // No native work has been submitted for this reservation.
                selected.claim.finish(true);
            }
            if let Some(worker) = &mut self.worker {
                self.retirement = Some(
                    worker
                        .await
                        .map_err(|_| SettingsSessionCode::CleanupUnconfirmed)?,
                );
                self.worker = None;
            }
            if self
                .retirement
                .as_ref()
                .is_some_and(|retirement| !retirement.confirmed)
            {
                return Err(SettingsSessionCode::CleanupUnconfirmed);
            }
            if let Some(retirement) = self.retirement.take() {
                // Keep the claim through the actual blocking-worker join.
                retirement.claim.finish(true);
            }
            Ok(())
        })
    }
}

fn run(
    selected: SelectedSampleOutput,
    bytes: &[u8],
    activation: TemporaryActivation,
    cancel: Arc<AtomicBool>,
    progress: watch::Sender<Progress>,
    #[cfg(test)] mut first_submission_observed: Option<tokio::sync::oneshot::Sender<()>>,
) -> Retirement {
    let SelectedSampleOutput { claim, output } = selected;
    let mut mixer = None;
    let mut contribution = None;
    let mut cleanup_failed = false;
    let result = (|| {
        let pcm = decode_ogg_opus_pcm16_mono_48khz(Cursor::new(bytes))
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        if pcm.is_empty() {
            return Err(SettingsSessionCode::Unavailable);
        }
        let feed = match output {
            SampleOutput::Shared(feed) => feed,
            SampleOutput::Native(device) => {
                let (output, _unused_rio_writer) =
                    AudioMixer::new_on_device(&device, None, &mut cleanup_failed)
                        .map_err(|_| SettingsSessionCode::Unavailable)?;
                let feed = output.sample_feed();
                mixer = Some(output);
                feed
            }
        };
        let samples = resample(&pcm, feed.rate)?;
        let owner = activation.activate(|| feed.begin())??;
        contribution = Some((feed.clone(), owner));
        #[cfg(test)]
        let submitted = std::cell::Cell::new(false);
        let mut running = false;
        let mut observe_start = || {
            // Startup may be waiting on a stalled native callback. Observe
            // revocation here so the retained start can reach cleanup too.
            activation.activate(|| ())?;
            if cancel.load(Ordering::Acquire) || !feed.live_or_drained(owner) {
                return Err(SettingsSessionCode::Unavailable);
            }
            if !running && feed.started(owner) {
                running = true;
                progress.send_replace(Progress::Running);
            }
            #[cfg(test)]
            if submitted.get() {
                // Report the observation after the native-start check above.
                if let Some(observed) = first_submission_observed.take() {
                    let _ = observed.send(());
                }
            }
            Ok(())
        };
        let mut offset = 0;
        while offset < samples.len() {
            observe_start()?;
            let written = feed.write(owner, &samples[offset..])?;
            #[cfg(test)]
            if written > 0 {
                submitted.set(true);
            }
            offset += written;
            if written == 0 {
                thread::sleep(POLL);
            }
        }
        loop {
            observe_start()?;
            if feed.finish(owner)? {
                break;
            }
            thread::sleep(POLL);
        }
        loop {
            observe_start()?;
            match feed.outcome(owner) {
                Some(true) => return Ok(()),
                Some(false) => return Err(SettingsSessionCode::Unavailable),
                None => thread::sleep(POLL),
            }
        }
    })();
    progress.send_replace(match result {
        Ok(()) => Progress::Drained,
        Err(_) if cancel.load(Ordering::Acquire) => Progress::Cancelled,
        Err(code) => Progress::Failed(code),
    });
    if let Some((feed, owner)) = &contribution {
        feed.cancel(*owner);
    }
    if let Some(mixer) = &mut mixer {
        cleanup_failed |= !mixer.stop_confirmed();
    }
    if let Some((feed, owner)) = contribution {
        while !feed.removed(owner) {
            thread::sleep(POLL);
        }
    }
    Retirement {
        claim,
        confirmed: !cleanup_failed,
    }
}

/// Full-asset conversion with explicit failures. Remove only resampler delay
/// and algorithmic padding; never fall back to original-rate samples.
fn resample(pcm: &[u8], rate: u32) -> Result<Vec<f32>, SettingsSessionCode> {
    if !pcm.len().is_multiple_of(2) || rate == 0 {
        return Err(SettingsSessionCode::Unavailable);
    }
    let input: Vec<f64> = pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|sample| i16::from_le_bytes([sample[0], sample[1]]) as f64 / 32768.0)
        .collect();
    if rate == SOURCE_RATE {
        return Ok(input.into_iter().map(|value| value as f32).collect());
    }
    let params = SincInterpolationParameters {
        sinc_len: 256,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 256,
        window: WindowFunction::BlackmanHarris2,
    };
    const CHUNK: usize = 960;
    let mut converter =
        SincFixedIn::<f64>::new(rate as f64 / SOURCE_RATE as f64, 2.0, params, CHUNK, 1)
            .map_err(|_| SettingsSessionCode::Unavailable)?;
    let delay = converter.output_delay();
    let expected = (input.len() as u64 * rate as u64).div_ceil(SOURCE_RATE as u64) as usize;
    let mut converted = Vec::new();
    let mut offset = 0;
    while offset < input.len() || converted.len() < expected + delay {
        let mut chunk = vec![0.0; CHUNK];
        let count = CHUNK.min(input.len().saturating_sub(offset));
        chunk[..count].copy_from_slice(&input[offset..offset + count]);
        offset += count;
        let output = converter
            .process(&[chunk], None)
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        converted.extend(
            output
                .into_iter()
                .next()
                .ok_or(SettingsSessionCode::Unavailable)?,
        );
    }
    Ok(converted[delay..delay + expected]
        .iter()
        .map(|value| *value as f32)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (
        AudioMixer,
        Playback,
        Arc<super::super::lifecycle::AudioClaims>,
        AudioClaim,
    ) {
        let claims = Arc::new(super::super::lifecycle::AudioClaims::default());
        let (mixer, _writer) = AudioMixer::new_test(48_000);
        let flight = claims
            .reserve_flight("render".into(), super::super::AudioDirection::Output, None)
            .unwrap();
        flight.publish_output(&mixer.sample_feed());
        let (claim, shared) = claims.reserve_sample("render".into()).unwrap();
        let playback = Playback::new(
            SelectedSampleOutput {
                claim,
                output: SampleOutput::Shared(shared.unwrap()),
            },
            SAMPLES[4].1,
            LeaseResult::Sample {
                sample_id: "Sal".into(),
                output_id: "render".into(),
            },
        );
        (mixer, playback, claims, flight)
    }

    async fn start_with_callbacks(
        mixer: &AudioMixer,
        playback: &mut Playback,
        activation: TemporaryActivation,
    ) {
        let mut startup = playback.start(activation);
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let std::task::Poll::Ready(result) = futures_util::poll!(&mut startup) {
                    break result;
                }
                mixer.mix_for_test(128);
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap()
        .unwrap();
    }

    async fn cleanup_with_callbacks(mixer: &AudioMixer, playback: &mut Playback) {
        let mut cleanup = playback.cleanup();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let std::task::Poll::Ready(result) = futures_util::poll!(&mut cleanup) {
                    break result;
                }
                mixer.mix_for_test(4096);
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap()
        .unwrap();
    }

    #[tokio::test]
    #[serial_test::serial(sample_decode_and_callback)]
    async fn sample_start_remains_pending_until_its_output_callback_consumes_a_frame() {
        let (mixer, mut playback, _claims, flight) = fixture();
        let (notify, observed) = tokio::sync::oneshot::channel();
        playback.first_submission_observed = Some(notify);
        let (activation, revoke) =
            crate::application::settings_session::temporary_activation_fixture(
                Duration::from_secs(30),
            );
        let mut startup = playback.start(activation);
        let observed = tokio::time::timeout(Duration::from_secs(3), observed)
            .await
            .is_ok_and(|signal| signal.is_ok());
        let pending = observed && futures_util::poll!(&mut startup).is_pending();
        let started = if pending {
            mixer.mix_for_test(128);
            tokio::time::timeout(Duration::from_secs(3), &mut startup)
                .await
                .is_ok_and(|result| result.is_ok())
        } else {
            false
        };
        drop(startup);
        revoke();
        cleanup_with_callbacks(&mixer, &mut playback).await;
        flight.finish(true);
        assert!(
            observed,
            "worker must observe startup after submitting a frame"
        );
        assert!(pending, "logical submission is not a native-start receipt");
        assert!(started, "the first callback must complete startup");
    }

    #[tokio::test]
    async fn cancellation_and_native_failure_before_first_callback_fail_startup() {
        for native_failure in [false, true] {
            let (mixer, mut playback, _claims, flight) = fixture();
            let (activation, revoke) =
                crate::application::settings_session::temporary_activation_fixture(
                    Duration::from_secs(30),
                );
            let mut revoke = Some(revoke);
            let mut startup = playback.start(activation);
            let premature = tokio::time::timeout(Duration::from_millis(30), &mut startup)
                .await
                .is_ok();
            if native_failure {
                mixer.sample_feed().fail();
            } else {
                (revoke.take().unwrap())();
            }
            let failed = !premature
                && tokio::time::timeout(Duration::from_secs(3), &mut startup)
                    .await
                    .is_ok_and(|result| result.is_err());
            drop(startup);
            if let Some(revoke) = revoke {
                revoke();
            }
            cleanup_with_callbacks(&mixer, &mut playback).await;
            flight.finish(true);
            assert!(!premature, "startup completed without a callback");
            assert!(failed, "revoked or failed startup must reach cleanup");
        }
    }

    #[tokio::test]
    async fn stalled_callback_retains_the_real_sample_worker_and_claim_until_removal() {
        let (mixer, mut playback, claims, flight) = fixture();
        let (activation, revoke) =
            crate::application::settings_session::temporary_activation_fixture(
                Duration::from_secs(30),
            );
        start_with_callbacks(&mixer, &mut playback, activation).await;
        revoke();
        let mut cleanup = playback.cleanup();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut cleanup)
                .await
                .is_err()
        );
        assert!(matches!(
            claims.reserve("render".into()),
            Err(super::super::SelectionError::Busy)
        ));
        assert!(mixer.sample_feed().live());
        // Simulate callbacks resuming after the cleanup observer timed out.
        for _ in 0..64 {
            mixer.mix_for_test(1024);
        }
        tokio::time::timeout(Duration::from_secs(3), cleanup)
            .await
            .unwrap()
            .unwrap();
        let (next, shared) = claims.reserve_sample("render".into()).unwrap();
        assert!(Arc::ptr_eq(&shared.unwrap(), &mixer.sample_feed()));
        next.finish(true);
        flight.finish(true);
    }

    #[tokio::test]
    async fn revoked_sample_start_does_not_publish_and_unstarted_cleanup_releases_reservation() {
        for start in [false, true] {
            let (mixer, mut playback, claims, flight) = fixture();
            let (activation, revoke) =
                crate::application::settings_session::temporary_activation_fixture(
                    Duration::from_secs(30),
                );
            revoke();
            if start {
                assert!(playback.start(activation).await.is_err());
            }
            playback.cleanup().await.unwrap();
            assert!(mixer.mix_for_test(8).iter().all(|value| *value == 0.0));
            let (next, _) = claims.reserve_sample("render".into()).unwrap();
            next.finish(true);
            flight.finish(true);
        }
    }

    #[tokio::test]
    async fn actual_sample_worker_reports_success_only_after_mixer_confirmed_removal() {
        let (mixer, mut playback, claims, flight) = fixture();
        let (activation, _revoke) =
            crate::application::settings_session::temporary_activation_fixture(
                Duration::from_secs(30),
            );
        start_with_callbacks(&mixer, &mut playback, activation).await;
        assert!(matches!(*playback.progress.borrow(), Progress::Running));
        let mut report = |_| {};
        let mut completion = playback.observe(&mut report);
        let result = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let std::task::Poll::Ready(result) = futures_util::poll!(&mut completion) {
                    break result;
                }
                // Drain one second per callback so scheduling does not dominate this test.
                mixer.mix_for_test(48_000);
                tokio::time::sleep(POLL).await;
            }
        })
        .await
        .unwrap()
        .unwrap();
        drop(completion);
        assert!(
            matches!(result, TemporaryDeviceCompletion::Succeeded(LeaseResult::Sample { sample_id, output_id }) if sample_id == "Sal" && output_id == "render")
        );
        playback.cleanup().await.unwrap();
        assert!(mixer.sample_feed().live());
        let replacement = claims
            .reserve_flight(
                "next".into(),
                super::super::AudioDirection::Output,
                Some(flight.id()),
            )
            .unwrap();
        replacement.finish(true);
        flight.finish(true);
    }

    #[test]
    #[serial_test::serial(sample_decode_and_callback)]
    fn all_production_embedded_samples_decode_without_loose_assets_or_cwd_lookup() {
        thread::scope(|scope| {
            for (id, bytes) in SAMPLES {
                scope.spawn(move || {
                    let pcm = decode_ogg_opus_pcm16_mono_48khz(Cursor::new(bytes))
                        .unwrap_or_else(|error| panic!("{id}: {error}"));
                    assert!(!pcm.is_empty(), "{id} decoded to empty PCM");
                    assert!(
                        pcm.as_chunks::<2>()
                            .0
                            .iter()
                            .any(|sample| i16::from_le_bytes(*sample).unsigned_abs() > 32),
                        "{id} decoded to silent PCM"
                    );
                });
            }
        });
    }

    #[test]
    fn resample_preserves_length_and_the_last_partial_block() {
        // Silence for one full block makes the final sample the only signal.
        let mut pcm = vec![0; 960 * 2];
        pcm.extend_from_slice(&i16::MAX.to_le_bytes());
        for (rate, expected_frames) in [(24_000, 481), (44_100, 883), (48_000, 961), (96_000, 1922)]
        {
            let output = resample(&pcm, rate).unwrap();
            assert_eq!(output.len(), expected_frames, "{rate} Hz");
            assert!(
                output.iter().any(|sample| sample.abs() > 0.001),
                "{rate} Hz lost the final sample"
            );
        }
        assert!(resample(&[0], 44_100).is_err());
        assert!(resample(&[0, 0], 0).is_err());
    }

    #[test]
    fn catalog_rejects_stale_unknown_and_path_shaped_sample_choices() {
        let catalog = Catalog {
            generation: "current".into(),
        };
        for id in ["missing", "../Sal", "Sal.opus"] {
            assert!(catalog
                .resolve(&SettingsSelection {
                    id: id.into(),
                    generation: "current".into()
                })
                .is_err());
        }
        assert!(matches!(
            catalog.resolve(&SettingsSelection {
                id: "Sal".into(),
                generation: "old".into()
            }),
            Err(SettingsSessionCode::StaleRevision)
        ));
    }
}
