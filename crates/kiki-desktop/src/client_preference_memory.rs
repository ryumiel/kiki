use kiki_memory::{Admission, Capture, Config, PreferenceReader, Snapshot};
use parking_lot::Mutex;
use std::{
    path::Path,
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

#[cfg(not(test))]
const CONFIG_SETTING: &str = "KIKI_MEMORY_CONFIG";
#[cfg(test)]
const CONFIG_SETTING: &str = "KIKI_FIXTURE_PREFERENCE_MEMORY_CONFIG";

const REFRESH_INTERVAL: Duration = Duration::from_secs(10);

pub(super) struct Source {
    snapshot: Arc<Mutex<Option<Snapshot>>>,
    admissions: mpsc::SyncSender<(Admission, Snapshot)>,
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

    fn start(path: &Path) -> anyhow::Result<Self> {
        let config = Config::load(path)?;
        let capture = Capture::new(&config);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let snapshot = Arc::new(Mutex::new(None));
        let (admissions, rx) = mpsc::sync_channel(64);
        let latest = Arc::clone(&snapshot);
        thread::Builder::new()
            .name("kiki-preference-memory".into())
            .spawn(move || {
                let mut reader = None;
                let mut next_refresh = Instant::now();
                let mut reported_unavailable = false;
                loop {
                    if Instant::now() >= next_refresh {
                        let refresh = async {
                            let previous = capture.snapshot()?;
                            if latest.lock().is_none() {
                                *latest.lock() = previous.clone();
                            }
                            if reader.is_none() {
                                reader = Some(PreferenceReader::open(&config).await?);
                            }
                            let accepted = reader
                                .as_mut()
                                .expect("initialized preference reader")
                                .refresh(previous.as_ref())
                                .await?;
                            capture.accept_snapshot(previous.as_ref(), accepted.clone())?;
                            *latest.lock() = Some(accepted);
                            Ok::<_, anyhow::Error>(())
                        };
                        let unavailable = runtime.block_on(refresh).is_err();
                        if unavailable && !reported_unavailable {
                            log::warn!("Native preference memory refresh is unavailable");
                        }
                        reported_unavailable = unavailable;
                        next_refresh = Instant::now() + REFRESH_INTERVAL;
                    }
                    match rx.recv_timeout(next_refresh.saturating_duration_since(Instant::now())) {
                        Ok((admission, snapshot)) => {
                            if capture.observe(admission, snapshot).is_err() {
                                log::warn!("Could not record native preference memory admission");
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })?;
        Ok(Self {
            snapshot,
            admissions,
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
