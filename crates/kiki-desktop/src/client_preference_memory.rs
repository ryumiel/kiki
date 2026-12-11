use kiki_memory::{Admission, Capture, Config, MemoryError, PreferenceReader, Snapshot};
use parking_lot::Mutex;
use std::{
    path::Path,
    sync::Arc,
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

#[cfg(not(test))]
const CONFIG_SETTING: &str = "KIKI_MEMORY_CONFIG";
#[cfg(test)]
const CONFIG_SETTING: &str = "KIKI_FIXTURE_PREFERENCE_MEMORY_CONFIG";

const REFRESH_INTERVAL: Duration = Duration::from_secs(10);

type AdmittedPreference = (Admission, Snapshot);

#[derive(Debug, thiserror::Error)]
enum StartError {
    #[error(transparent)]
    Config(#[from] MemoryError),
    #[error("start native preference worker")]
    Worker(#[from] std::io::Error),
}

pub(super) struct Source {
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    admissions: mpsc::Sender<AdmittedPreference>,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Source {
    pub(super) fn configured() -> Option<Self> {
        if cfg!(target_os = "ios") {
            return None;
        }
        let path = std::env::var_os(CONFIG_SETTING)?;
        match Self::start(Path::new(&path)) {
            Ok(source) => Some(source),
            Err(_) => {
                log::warn!("Native preference memory could not start");
                None
            }
        }
    }

    fn start(path: &Path) -> Result<Self, StartError> {
        let config = Config::load(path)?;
        let capture = Capture::new(&config);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let snapshot = Arc::new(Mutex::new(None));
        let (admissions, receiver) = mpsc::channel(64);
        let (shutdown, stopping) = oneshot::channel();
        let latest = Arc::clone(&snapshot);
        let worker = thread::Builder::new()
            .name("kiki-preference-memory".into())
            .spawn(move || {
                let mut reader = None;
                runtime.block_on(run(&capture, receiver, stopping, async || {
                    refresh(&config, &capture, &latest, &mut reader).await
                }));
            })?;
        Ok(Self {
            snapshot,
            admissions,
            shutdown: Some(shutdown),
            worker: Some(worker),
        })
    }

    pub(super) fn snapshot(&self) -> Option<Snapshot> {
        self.snapshot.lock().clone()
    }

    pub(super) fn record(&self, admission: Admission, snapshot: Snapshot) {
        if self.admissions.try_send((admission, snapshot)).is_err() {
            log::warn!("Native preference memory admission queue is unavailable");
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                log::warn!("Native preference memory worker stopped unexpectedly");
            }
        }
    }
}

async fn next_refresh(interval: &mut tokio::time::Interval) {
    #[cfg(all(test, windows))]
    if let Some(device) = crate::native_media::file_audio::device() {
        device.events.refresh.notified().await;
        return;
    }
    interval.tick().await;
}

async fn run(
    capture: &Capture,
    mut admissions: mpsc::Receiver<AdmittedPreference>,
    mut stopping: oneshot::Receiver<()>,
    mut refresh: impl AsyncFnMut() -> kiki_memory::Result<()>,
) {
    let mut refresh_timer = tokio::time::interval(REFRESH_INTERVAL);
    let mut reported_unavailable = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut stopping => break,
            admission = admissions.recv() => match admission {
                Some(admission) => persist_admission(capture, admission),
                None => break,
            },
            _ = next_refresh(&mut refresh_timer) => {
                let unavailable = tokio::select! {
                    biased;
                    _ = &mut stopping => break,
                    result = refresh() => result.is_err(),
                };
                if unavailable && !reported_unavailable {
                    log::warn!("Native preference memory refresh is unavailable");
                }
                reported_unavailable = unavailable;
                refresh_timer.reset();
            }
        }
    }
    admissions.close();
    while let Some(admission) = admissions.recv().await {
        persist_admission(capture, admission);
    }
}

async fn refresh<'a>(
    config: &'a Config,
    capture: &Capture,
    latest: &Mutex<Option<Snapshot>>,
    reader: &mut Option<PreferenceReader<'a>>,
) -> kiki_memory::Result<()> {
    let previous = capture.snapshot()?;
    if latest.lock().is_none() {
        *latest.lock() = previous.clone();
    }
    let result = async {
        if reader.is_none() {
            *reader = Some(PreferenceReader::open(config).await?);
        }
        reader
            .as_mut()
            .expect("initialized preference reader")
            .refresh(previous.as_ref())
            .await
    }
    .await;
    match result {
        Ok(accepted) => {
            capture.accept_snapshot(previous.as_ref(), accepted.clone())?;
            *latest.lock() = Some(accepted);
            #[cfg(all(test, windows))]
            if let Some(device) = crate::native_media::file_audio::device() {
                device.events.captured.notify_one();
            }
            Ok(())
        }
        Err(error) => {
            capture.record_refresh_failure(previous.as_ref(), &error)?;
            Err(error)
        }
    }
}

fn persist_admission(capture: &Capture, (admission, snapshot): AdmittedPreference) {
    if capture.observe(admission, snapshot).is_err() {
        log::warn!("Could not record native preference memory admission");
    }
    #[cfg(all(test, windows))]
    if let Some(device) = crate::native_media::file_audio::device() {
        device.events.persisted.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicBool, Ordering};

    // The external Git fixture drives explicit ticks. Exercise the unmodified
    // interval separately, including a slow cycle that misses its next tick.
    #[tokio::test(start_paused = true)]
    async fn automatic_refresh_rearms_after_each_completed_cycle() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::load(&write_config(root.path())).unwrap();
        let capture = Capture::new(&config);
        let (_admissions, receiver) = mpsc::channel(1);
        let (shutdown, stopping) = oneshot::channel();
        let mut shutdown = Some(shutdown);
        let mut completions = Vec::new();
        let worker = run(&capture, receiver, stopping, async || {
            let started = tokio::time::Instant::now();
            if let Some(previous) = completions.last() {
                assert!(started.duration_since(*previous) >= REFRESH_INTERVAL);
            } else {
                tokio::time::advance(REFRESH_INTERVAL * 2).await;
            }
            completions.push(tokio::time::Instant::now());
            if completions.len() == 3 {
                shutdown.take().unwrap().send(()).unwrap();
            }
            Ok(())
        });
        tokio::time::timeout(REFRESH_INTERVAL * 5, worker)
            .await
            .expect("expected three automatic refreshes");
        assert_eq!(completions.len(), 3);
    }

    #[test]
    fn shutdown_joins_the_worker_and_persists_admissions() {
        let root = tempfile::tempdir().unwrap();
        let config = write_config(root.path());
        let source = Source::start(&config).unwrap();
        let (admission, snapshot) = preference();
        let id = admission.observation_id();
        source.record(admission, snapshot);
        drop(source);
        assert_recorded(root.path(), &id);
    }

    #[tokio::test]
    async fn shutdown_cancels_an_active_refresh_before_draining_admissions() {
        struct RefreshGuard(Arc<AtomicBool>);

        impl Drop for RefreshGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let root = tempfile::tempdir().unwrap();
        let config = Config::load(&write_config(root.path())).unwrap();
        let capture = Capture::new(&config);
        let (admissions, receiver) = mpsc::channel(64);
        let (shutdown, stopping) = oneshot::channel();
        let (started, active) = oneshot::channel();
        let mut started = Some(started);
        let cancelled = Arc::new(AtomicBool::new(false));
        let guard = Arc::clone(&cancelled);
        let worker = run(&capture, receiver, stopping, async || {
            let _guard = RefreshGuard(Arc::clone(&guard));
            started.take().unwrap().send(()).unwrap();
            std::future::pending().await
        });
        let (admission, snapshot) = preference();
        let id = admission.observation_id();
        let stop_active = async {
            active.await.unwrap();
            admissions.try_send((admission, snapshot)).unwrap();
            shutdown.send(()).unwrap();
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(worker, stop_active);
        })
        .await
        .expect("shutdown must cancel the in-flight refresh");

        assert!(cancelled.load(Ordering::Acquire));
        assert_recorded(root.path(), &id);
    }

    fn write_config(root: &Path) -> std::path::PathBuf {
        let config = root.join("config.json");
        let state = root.join("memory.json");
        std::fs::write(
            &config,
            serde_json::to_vec(&json!({
                "repository": root.join("unavailable.git"),
                "branch": "main",
                "path": "preferences.md",
                "state_file": state,
            }))
            .unwrap(),
        )
        .unwrap();
        config
    }

    fn preference() -> AdmittedPreference {
        (
            Admission {
                conversation_id: "conversation".into(),
                incarnation: "incarnation".into(),
                revision: "definition".into(),
                source_token: "source-token".into(),
                turn: "1".into(),
                input_id: 2,
            },
            Snapshot {
                path: "preferences.md".into(),
                revision: "a".repeat(40),
                detail: kiki_memory::Detail::Brief,
                accepted_at: chrono::Utc::now(),
            },
        )
    }

    fn assert_recorded(root: &Path, id: &str) {
        let recorded: Value =
            serde_json::from_slice(&std::fs::read(root.join("memory.json.capture")).unwrap())
                .unwrap();
        assert_eq!(recorded["observations"][0]["id"], id);
        assert_eq!(recorded["observations"][0]["revision"], "a".repeat(40));
    }
}
