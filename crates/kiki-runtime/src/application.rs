//! Application lifecycle custody.

pub mod frontend_activation;

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub mod identity;

use std::future::Future;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::{watch, Notify};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::configuration::ConfigurationOwner;
use crate::runtime::CriticalListeners;
use crate::supervisor::ProcessManager;
use crate::wiring::HeadlessResources;
use kiki_core::config_registry::NetworkConfig;

const QUIT_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum HeadlessStartupError {
    #[error("could not bind the {endpoint} listener")]
    Bind {
        endpoint: &'static str,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Wiring(#[from] crate::WiringError),
    #[error("headless startup worker failed")]
    Worker,
    #[error("a critical Core listener stopped during startup")]
    CoreUnavailable,
}

#[derive(Clone, Debug)]
pub enum HeadlessStartup {
    Ready,
    Failed(Arc<HeadlessStartupError>),
    Retiring,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadlessRetirement {
    Complete,
    Incomplete,
}

#[derive(Default)]
struct State {
    startup: Option<HeadlessStartup>,
    critical: Option<[AbortHandle; 2]>,
    quit_at: Option<Instant>,
    retirement: Option<HeadlessRetirement>,
}

struct Owner {
    // The watch sender serializes the decision and the published observation.
    state: watch::Sender<State>,
    quit: Notify,
}

/// Internal view of the owner's admission decision for Core.
#[derive(Clone)]
pub(crate) struct HeadlessAdmission(watch::Receiver<State>);

impl HeadlessAdmission {
    #[cfg(test)]
    pub(crate) fn retiring_for_test() -> Self {
        Self(
            watch::channel(State {
                quit_at: Some(Instant::now()),
                ..State::default()
            })
            .1,
        )
    }

    #[cfg(all(test, feature = "audio-hardware"))]
    pub(crate) fn startup_for_test() -> (Self, impl FnOnce()) {
        let (state, admission) = watch::channel(State::default());
        let quit = move || {
            state.send_modify(|current| current.quit_at = Some(Instant::now()));
        };
        (Self(admission), quit)
    }

    #[cfg(test)]
    pub(crate) fn ready_for_test() -> (Self, impl FnOnce()) {
        let task = tokio::spawn(std::future::pending::<()>());
        let critical = task.abort_handle();
        let (state, admission) = watch::channel(State {
            startup: Some(HeadlessStartup::Ready),
            critical: Some([critical.clone(), critical]),
            ..State::default()
        });
        let quit = move || {
            state.send_modify(|current| current.quit_at = Some(Instant::now()));
            task.abort();
        };
        (Self(admission), quit)
    }

    pub(crate) async fn wait_until_ready(&mut self) -> bool {
        self.0
            .wait_for(|state| state.quit_at.is_some() || state.startup.is_some())
            .await
            .is_ok_and(|state| ready(&state))
    }

    #[cfg(feature = "audio-hardware")]
    pub(crate) async fn wait_for_device_retirement(&mut self) {
        let _ = self
            .0
            .wait_for(|state| {
                state.quit_at.is_some() || matches!(state.startup, Some(HeadlessStartup::Failed(_)))
            })
            .await;
    }

    #[cfg(any(windows, feature = "audio-hardware"))]
    pub(crate) fn allows_startup_acquisition(&self) -> bool {
        let state = self.0.borrow();
        state.quit_at.is_none() && state.startup.is_none()
    }

    #[cfg(feature = "audio-hardware")]
    pub(crate) fn admit_audio_callback(
        &self,
        active: &std::sync::atomic::AtomicBool,
        during_startup: bool,
    ) -> bool {
        let state = self.0.borrow();
        let admitted = if during_startup {
            state.quit_at.is_none() && state.startup.is_none()
        } else {
            ready(&state)
        };
        if admitted {
            active.store(true, std::sync::atomic::Ordering::Release);
        }
        admitted
    }

    pub(crate) fn allows_speech_acquisition(&self) -> bool {
        let state = self.0.borrow();
        state.quit_at.is_none() && !matches!(state.startup, Some(HeadlessStartup::Failed(_)))
    }

    pub(crate) fn allows_work(&self) -> bool {
        ready(&self.0.borrow())
    }

    #[cfg(windows)]
    pub(crate) fn forward_vr_work(&self, forward: impl FnOnce()) -> bool {
        let state = self.0.borrow();
        if !ready(&state) {
            return false;
        }
        forward();
        true
    }
}

/// Owns configuration custody and observes one headless runtime's lifecycle.
pub struct HeadlessApplication {
    owner: Arc<Owner>,
    _configuration: Arc<ConfigurationOwner>,
    _unconfirmed_rio: Arc<OnceLock<Arc<ProcessManager>>>,
}

impl HeadlessApplication {
    /// Reserve the aggregate acquisition before scheduling it on the active runtime.
    /// The returned handle is available immediately, including during startup.
    pub fn start(configuration: Arc<ConfigurationOwner>, network: NetworkConfig) -> Self {
        let startup_configuration = configuration.clone();
        let retirement_configuration = configuration.clone();
        let unconfirmed_rio = Arc::new(OnceLock::new());
        let rio_custody = Arc::clone(&unconfirmed_rio);
        Self {
            owner: supervise(
                move |admission| acquire(startup_configuration, network, admission),
                move |resources, deadline| async move {
                    let rio = resources.rio_supervisor().cloned();
                    let stop_rio = rio.as_ref().map(|manager| {
                        manager.begin_retirement();
                        let manager = Arc::clone(manager);
                        tokio::task::spawn_blocking(move || manager.stop_until(deadline.into_std()))
                    });
                    let resources_complete = resources.retire().await;
                    let rio_complete = match stop_rio {
                        Some(stop) => match stop.await {
                            Ok(Ok(())) => true,
                            Ok(Err(error)) => {
                                log::warn!("[shutdown] Rio retirement incomplete: {error}");
                                false
                            }
                            Err(error) => {
                                log::warn!("[shutdown] Rio retirement worker failed: {error}");
                                false
                            }
                        },
                        None => true,
                    };
                    if let Some(manager) = rio.filter(|_| !rio_complete) {
                        // Retain the child and containment through process exit.
                        let _ = rio_custody.set(manager);
                    }
                    drop(retirement_configuration);
                    resources_complete && rio_complete
                },
            ),
            _configuration: configuration,
            _unconfirmed_rio: unconfirmed_rio,
        }
    }

    /// Decide readiness at the lifecycle gate. An earlier observation of Ready
    /// cannot authorize a later action after Quit closes admission.
    pub fn ready(&self) -> bool {
        ready(&self.owner.state.borrow())
    }

    /// Observe the startup result. Use `ready` for a current admission decision.
    pub async fn startup(&self) -> HeadlessStartup {
        let mut state = self.owner.state.subscribe();
        loop {
            {
                let current = state.borrow_and_update();
                if let Some(HeadlessStartup::Failed(error)) = &current.startup {
                    return HeadlessStartup::Failed(error.clone());
                }
                if current.quit_at.is_some() {
                    return HeadlessStartup::Retiring;
                }
                if let Some(startup) = &current.startup {
                    return startup.clone();
                }
            }
            state.changed().await.expect("lifecycle owns its sender");
        }
    }

    /// Fence admission immediately, even if the returned observation is dropped
    /// before its first poll.
    pub fn quit(&self) -> QuitObservation {
        request_quit(&self.owner, QUIT_WAIT)
    }
}

pub struct QuitObservation {
    state: watch::Receiver<State>,
    deadline: Instant,
}

impl QuitObservation {
    pub async fn wait(mut self) -> HeadlessRetirement {
        let observed = tokio::time::timeout_at(self.deadline, async {
            loop {
                if let Some(result) = self.state.borrow_and_update().retirement {
                    return result;
                }
                if self.state.changed().await.is_err() {
                    return HeadlessRetirement::Incomplete;
                }
            }
        })
        .await;
        observed.unwrap_or(HeadlessRetirement::Incomplete)
    }
}

fn ready(state: &State) -> bool {
    state.quit_at.is_none()
        && matches!(state.startup, Some(HeadlessStartup::Ready))
        && critical_available(state.critical.as_ref())
}

fn critical_available(critical: Option<&[AbortHandle; 2]>) -> bool {
    critical.is_some_and(|tasks| tasks.iter().all(|task| !task.is_finished()))
}

fn request_quit(owner: &Owner, wait: Duration) -> QuitObservation {
    let state = owner.state.subscribe();
    let mut deadline = Instant::now() + wait;
    let first_quit = owner.state.send_if_modified(|state| {
        if let Some(existing) = state.quit_at {
            deadline = existing;
            false
        } else {
            state.quit_at = Some(deadline);
            true
        }
    });
    if first_quit {
        owner.quit.notify_one();
    }
    QuitObservation { state, deadline }
}

struct Acquired<R> {
    resources: R,
    critical: Option<[AbortHandle; 2]>,
    result: Result<(), HeadlessStartupError>,
}

fn supervise<R, Acquire, Retire>(
    acquire: impl FnOnce(HeadlessAdmission) -> Acquire + Send + 'static,
    retire: impl FnOnce(R, Instant) -> Retire + Send + 'static,
) -> Arc<Owner>
where
    R: Send + 'static,
    Acquire: Future<Output = Acquired<R>> + Send,
    Retire: Future<Output = bool> + Send,
{
    let owner = Arc::new(Owner {
        state: watch::channel(State::default()).0,
        quit: Notify::new(),
    });
    let worker = owner.clone();
    tokio::spawn(async move {
        let acquired = acquire(HeadlessAdmission(worker.state.subscribe())).await;
        let mut wait_for_quit = false;
        worker.state.send_modify(|state| {
            let result = acquired.result.and_then(|()| {
                critical_available(acquired.critical.as_ref())
                    .then_some(())
                    .ok_or(HeadlessStartupError::CoreUnavailable)
            });
            state.startup = Some(match result {
                Ok(()) if state.quit_at.is_none() => {
                    wait_for_quit = true;
                    state.critical = acquired.critical;
                    HeadlessStartup::Ready
                }
                Ok(()) => HeadlessStartup::Retiring,
                Err(error) => HeadlessStartup::Failed(Arc::new(error)),
            });
        });
        if wait_for_quit {
            worker.quit.notified().await;
        }
        let deadline = worker
            .state
            .borrow()
            .quit_at
            .unwrap_or_else(|| Instant::now() + QUIT_WAIT);
        let complete = retire(acquired.resources, deadline).await;
        worker.state.send_modify(|state| {
            state.retirement = Some(if complete {
                HeadlessRetirement::Complete
            } else {
                HeadlessRetirement::Incomplete
            });
        });
    });
    owner
}

async fn acquire(
    configuration: Arc<ConfigurationOwner>,
    network: NetworkConfig,
    admission: HeadlessAdmission,
) -> Acquired<HeadlessResources> {
    async fn bind(
        network: &NetworkConfig,
        admission: HeadlessAdmission,
    ) -> Result<CriticalListeners, HeadlessStartupError> {
        let listener = |port| TcpListener::bind((network.bind_host.as_str(), port));
        let control =
            listener(network.ws_port)
                .await
                .map_err(|source| HeadlessStartupError::Bind {
                    endpoint: "Core control",
                    source,
                })?;
        let http =
            listener(network.http_port)
                .await
                .map_err(|source| HeadlessStartupError::Bind {
                    endpoint: "HTTP",
                    source,
                })?;
        if let Ok(address) = http.local_addr() {
            if !address.ip().is_loopback() {
                log::warn!("Headless Core listeners are accessible at {}", address.ip());
            }
        }
        Ok(CriticalListeners {
            control,
            http,
            admission,
        })
    }

    let listeners = match bind(&network, admission).await {
        Ok(listeners) => listeners,
        Err(error) => {
            return Acquired {
                resources: HeadlessResources::default(),
                critical: None,
                result: Err(error),
            }
        }
    };
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut resources = HeadlessResources::default();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            resources.start(runtime, network, configuration, listeners)
        }))
        .map_err(|_| HeadlessStartupError::Worker)
        .and_then(|result| result.map_err(Into::into));
        Acquired {
            critical: resources.critical_tasks(),
            resources,
            result,
        }
    })
    .await
    .expect("startup worker catches unwinds and the runtime owns its lifetime")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn application_pending_core_http_does_not_serve_after_quit() {
        use crate::runtime::{CoreRuntime, CoreRuntimeConfig};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::sync::broadcast;

        let network = NetworkConfig {
            bind_host: "127.0.0.1".into(),
            audio_ws_port: 0,
            ..NetworkConfig::default()
        };
        let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = http.local_addr().unwrap();
        let (core_started, started) = oneshot::channel();
        let (handback, release) = oneshot::channel();
        let owner = supervise(
            |admission| async move {
                let (stop, shutdown) = broadcast::channel(1);
                let (handles, critical) = CoreRuntime::start_with_listeners(
                    CoreRuntimeConfig {
                        vaicom_mode: false,
                        session_dir: None,
                        data_dir: None,
                        dcs_bios_dir: None,
                        dcs_install_dir: None,
                        network,
                    },
                    shutdown,
                    Some(CriticalListeners {
                        control,
                        http,
                        admission,
                    }),
                )
                .await;
                core_started.send(()).unwrap();
                release.await.unwrap();
                Acquired {
                    resources: (stop, handles.task_handles),
                    critical: Some(critical),
                    result: Ok(()),
                }
            },
            |(stop, tasks), _| async move {
                let _ = stop.send(());
                for task in tasks {
                    if task.await.is_err() {
                        return false;
                    }
                }
                true
            },
        );
        tokio::time::timeout(Duration::from_secs(3), started)
            .await
            .unwrap()
            .unwrap();
        let quit = request_quit(&owner, QUIT_WAIT);
        let response = tokio::time::timeout(Duration::from_millis(250), async {
            let mut stream = tokio::net::TcpStream::connect(addr).await?;
            stream
                .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await?;
            stream.read_u8().await
        })
        .await;
        handback.send(()).unwrap();
        assert_eq!(quit.wait().await, HeadlessRetirement::Complete);
        assert!(
            !matches!(response, Ok(Ok(_))),
            "pending Core served after Quit"
        );
    }

    #[tokio::test]
    async fn application_quit_fences_late_acquisition_and_outlives_observer() {
        let (acquired_tx, acquired_rx) = oneshot::channel();
        let (retiring_tx, retiring_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let core = tokio::spawn(std::future::pending::<()>());
        let critical = core.abort_handle();
        let owner = supervise(
            |_| async move {
                Acquired {
                    resources: acquired_rx.await.unwrap(),
                    critical: Some([critical.clone(), critical]),
                    result: Ok(()),
                }
            },
            move |resource, deadline| async move {
                retiring_tx.send((resource, deadline)).unwrap();
                release_rx.await.unwrap()
            },
        );

        let quit = request_quit(&owner, Duration::ZERO);
        let original_deadline = quit.deadline;
        drop(quit);
        assert!(!ready(&owner.state.borrow()));
        assert_eq!(
            request_quit(&owner, QUIT_WAIT).wait().await,
            HeadlessRetirement::Incomplete,
        );
        acquired_tx.send("late aggregate").unwrap();
        assert_eq!(
            retiring_rx.await.unwrap(),
            ("late aggregate", original_deadline)
        );
        assert!(matches!(
            owner.state.borrow().startup,
            Some(HeadlessStartup::Retiring)
        ));
        assert_eq!(
            request_quit(&owner, QUIT_WAIT).wait().await,
            HeadlessRetirement::Incomplete,
        );

        let mut observations = owner.state.subscribe();
        release_tx.send(true).unwrap();
        observations
            .wait_for(|state| state.retirement.is_some())
            .await
            .unwrap();
        assert_eq!(
            request_quit(&owner, QUIT_WAIT).wait().await,
            HeadlessRetirement::Complete,
        );
        core.abort();
    }

    #[cfg(windows)]
    #[test]
    fn application_retirement_joins_wired_vr_worker() {
        use crate::wiring::{event_bus_test_wiring, wired_vr_retirement_fixture};

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let wiring = event_bus_test_wiring(&rt);
        rt.block_on(async {
            let (finish_acquisition, acquired) = oneshot::channel();
            let (started, forwarding_held) = oneshot::channel();
            let (release, join_held) = std::sync::mpsc::channel();
            let (report, late_worker) = oneshot::channel();
            let (retiring, retirement_entered) = oneshot::channel();
            let core = tokio::spawn(std::future::pending::<()>());
            let critical = core.abort_handle();
            let owner = supervise(
                |admission| async move {
                    acquired.await.unwrap();
                    assert!(!admission.forward_vr_work(|| panic!("Quit admitted VR work")));
                    let (resources, observer) = tokio::task::spawn_blocking(move || {
                        wired_vr_retirement_fixture(wiring, admission, join_held, started)
                    })
                    .await
                    .unwrap();
                    forwarding_held.await.unwrap();
                    report.send(observer).unwrap();
                    Acquired {
                        resources,
                        critical: Some([critical.clone(), critical]),
                        result: Ok(()),
                    }
                },
                |resources, _| async move {
                    retiring.send(()).unwrap();
                    resources.retire().await
                },
            );

            let first = request_quit(&owner, Duration::ZERO);
            finish_acquisition.send(()).unwrap();
            assert_eq!(first.wait().await, HeadlessRetirement::Incomplete);
            let observer = tokio::time::timeout(Duration::from_secs(5), late_worker)
                .await
                .unwrap()
                .unwrap();
            retirement_entered.await.unwrap();
            assert!(matches!(
                owner.state.borrow().startup,
                Some(HeadlessStartup::Retiring)
            ));
            assert!(observer.upgrade().is_some());
            assert_eq!(
                request_quit(&owner, QUIT_WAIT).wait().await,
                HeadlessRetirement::Incomplete
            );

            let mut completion = owner.state.subscribe();
            release.send(()).unwrap();
            tokio::time::timeout(
                Duration::from_secs(5),
                completion.wait_for(|state| state.retirement.is_some()),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                request_quit(&owner, QUIT_WAIT).wait().await,
                HeadlessRetirement::Complete
            );
            assert!(observer.upgrade().is_none());
            core.abort();
        });
    }

    #[tokio::test]
    async fn application_ready_clears_before_stop_and_repeated_quit_joins_once() {
        let core = tokio::spawn(std::future::pending::<()>());
        let critical = core.abort_handle();
        let (retire_tx, retire_rx) = oneshot::channel();
        let owner = supervise(
            |_| async move {
                Acquired {
                    resources: core,
                    critical: Some([critical.clone(), critical]),
                    result: Ok(()),
                }
            },
            move |core, _| async move {
                retire_tx.send(()).unwrap();
                core.abort();
                core.await.unwrap_err().is_cancelled()
            },
        );
        let mut observations = owner.state.subscribe();
        observations.wait_for(ready).await.unwrap();
        let first = request_quit(&owner, QUIT_WAIT);
        assert!(!ready(&owner.state.borrow()));
        let second = request_quit(&owner, QUIT_WAIT);
        retire_rx.await.unwrap();
        let (first, second) = tokio::join!(first.wait(), second.wait());
        assert_eq!(first, HeadlessRetirement::Complete);
        assert_eq!(first, second);
    }

    #[tokio::test]
    async fn application_retires_partial_startup_without_a_quit_request() {
        let (retire_tx, retire_rx) = oneshot::channel();
        let owner = supervise(
            |_| async {
                Acquired {
                    resources: "partial aggregate",
                    critical: None,
                    result: Err(HeadlessStartupError::Worker),
                }
            },
            move |resource, _| async move { retire_tx.send(resource).is_ok() },
        );
        assert_eq!(retire_rx.await.unwrap(), "partial aggregate");
        let state = owner.state.borrow();
        assert!(matches!(state.startup, Some(HeadlessStartup::Failed(_))));
        assert!(state.quit_at.is_none());
        assert!(!ready(&state));
    }

    #[tokio::test]
    async fn application_reports_occupied_http_bind_without_publishing_ready() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let configuration = Arc::new(ConfigurationOwner::fixture());
        let application = HeadlessApplication::start(
            configuration,
            NetworkConfig {
                bind_host: "127.0.0.1".into(),
                ws_port: 0,
                http_port: occupied.local_addr().unwrap().port(),
                ..NetworkConfig::default()
            },
        );
        let HeadlessStartup::Failed(error) = application.startup().await else {
            panic!("occupied HTTP bind must fail startup");
        };
        assert!(matches!(
            error.as_ref(),
            HeadlessStartupError::Bind {
                endpoint: "HTTP",
                ..
            }
        ));
        assert!(!application.ready());
        assert_eq!(
            application.quit().wait().await,
            HeadlessRetirement::Complete
        );
    }
}
