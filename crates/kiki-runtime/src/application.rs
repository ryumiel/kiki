//! Application lifecycle custody.

pub mod frontend_activation;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub mod integration;
pub mod settings_session;
#[cfg(windows)]
mod vr_headset_demo;
#[cfg(windows)]
mod vr_preview;

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub mod identity;

use std::future::Future;
use std::io;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::configuration::ConfigurationOwner;
use crate::event_bus::RuntimeEventBus;
use crate::runtime::CriticalListeners;
use crate::supervisor::ProcessManager;
use crate::ux_events::UxEventSink;
use crate::wiring::{HeadlessResources, RuntimeWiring};
use kiki_core::config_registry::NetworkConfig;
use parking_lot::Mutex;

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
    #[error("required configuration unavailable ({0})")]
    Configuration(String),
    #[error("runtime startup worker failed")]
    Worker,
    #[error("a critical Core listener stopped")]
    CoreUnavailable,
}

impl HeadlessStartupError {
    fn configuration(error: crate::configuration::ConfigurationError) -> Self {
        let diagnostic = crate::configuration::settings_diagnostic(&error.code);
        Self::Configuration(diagnostic.map(String::from).unwrap_or(error.code))
    }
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
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    fixture_startup_stage: Option<&'static str>,
    critical: Option<[AbortHandle; 2]>,
    critical_stopped: bool,
    wiring: Option<Arc<RuntimeWiring>>,
    quit_at: Option<Instant>,
    retirement: Option<HeadlessRetirement>,
}

struct Owner {
    // The watch sender serializes the decision and the published observation.
    state: watch::Sender<State>,
}

/// Internal view of the owner's admission decision for Core.
#[derive(Clone)]
pub(crate) struct HeadlessAdmission(watch::Receiver<State>, watch::Sender<State>);

/// Registers a critical listener's terminal event even when its task unwinds
/// or is cancelled before its first poll.
pub(crate) struct CriticalListenerGuard(watch::Sender<State>);

impl Drop for CriticalListenerGuard {
    fn drop(&mut self) {
        self.0.send_if_modified(|state| {
            if state.quit_at.is_some() || state.critical_stopped {
                return false;
            }
            state.critical_stopped = true;
            state.wiring = None;
            if matches!(state.startup, Some(HeadlessStartup::Ready)) {
                state.startup = Some(HeadlessStartup::Failed(Arc::new(
                    HeadlessStartupError::CoreUnavailable,
                )));
            }
            true
        });
    }
}

impl HeadlessAdmission {
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    pub(crate) fn record_fixture_startup_stage(&self, stage: &'static str) {
        self.1
            .send_modify(|state| state.fixture_startup_stage = Some(stage));
    }

    #[cfg(test)]
    pub(crate) fn retiring_for_test() -> Self {
        let (state, admission) = watch::channel(State {
            quit_at: Some(Instant::now()),
            ..State::default()
        });
        Self(admission, state)
    }

    #[cfg(all(test, feature = "audio-hardware"))]
    pub(crate) fn startup_for_test() -> (Self, impl FnOnce()) {
        let (state, admission) = watch::channel(State::default());
        let sender = state.clone();
        let quit = move || {
            sender.send_modify(|current| current.quit_at = Some(Instant::now()));
        };
        (Self(admission, state), quit)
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
        let sender = state.clone();
        let quit = move || {
            sender.send_modify(|current| current.quit_at = Some(Instant::now()));
            task.abort();
        };
        (Self(admission, state), quit)
    }

    pub(crate) fn critical_listener(&self) -> CriticalListenerGuard {
        CriticalListenerGuard(self.1.clone())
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
                state.quit_at.is_some()
                    || state.critical_stopped
                    || matches!(state.startup, Some(HeadlessStartup::Failed(_)))
            })
            .await;
    }

    pub(crate) fn allows_startup_acquisition(&self) -> bool {
        let state = self.0.borrow();
        state.quit_at.is_none() && !state.critical_stopped && state.startup.is_none()
    }

    #[cfg(feature = "audio-hardware")]
    pub(crate) fn admit_audio_callback(
        &self,
        active: &std::sync::atomic::AtomicBool,
        during_startup: bool,
    ) -> bool {
        let state = self.0.borrow();
        let admitted = if during_startup {
            state.quit_at.is_none() && !state.critical_stopped && state.startup.is_none()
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
        state.quit_at.is_none()
            && !state.critical_stopped
            && !matches!(state.startup, Some(HeadlessStartup::Failed(_)))
    }

    #[cfg(feature = "audio-hardware")]
    pub(crate) fn allow_desktop_audio<T>(
        &self,
        during_startup: bool,
        effect: impl FnOnce() -> T,
    ) -> Option<T> {
        let state = self.0.borrow();
        let starting =
            state.quit_at.is_none() && !state.critical_stopped && state.startup.is_none();
        (ready(&state) || (during_startup && starting)).then(effect)
    }

    pub(crate) fn with_ready<T>(&self, effect: impl FnOnce() -> T) -> Option<T> {
        let state = self.0.borrow();
        ready(&state).then(effect)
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

/// Why an explicit request could not admit a fresh runtime.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RuntimeRestartError {
    #[error("application Quit has started")]
    Quitting,
    #[error("runtime retirement has not been confirmed")]
    RetirementUnconfirmed,
}

#[derive(Clone)]
pub(crate) struct DesktopAdapters {
    pub sink: Arc<dyn UxEventSink>,
    pub bus: Arc<dyn RuntimeEventBus>,
    #[cfg(all(windows, feature = "audio-hardware"))]
    pub audio: Option<Arc<crate::audio::IntegrationAudio>>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub direct_inputs: Option<DirectInputs>,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForegroundSelection {
    #[cfg(all(test, windows))]
    Existing,
    OnManagedAbsence,
    Owned,
}

#[cfg(all(windows, feature = "audio-hardware"))]
impl ForegroundSelection {
    fn for_integration(value: Option<&std::ffi::OsStr>) -> Self {
        if value.is_some_and(|value| value == "v4") {
            Self::Owned
        } else {
            Self::OnManagedAbsence
        }
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[derive(Clone)]
pub(crate) struct DirectInputs {
    pub(crate) attachment_owner: Option<Arc<crate::ptt::event_loop::ProtectedAttachmentOwner>>,
    pub(crate) protected: Option<(
        crate::protected_rio_transport::ProtectedRioConnector,
        crate::protected_rio_transport::ConversationRestart,
    )>,
    pub(crate) foreground: ForegroundSelection,
    pub endpoint: Option<std::net::SocketAddr>,
    pub(crate) managed: Option<ManagedRioConnector>,
    #[cfg(test)]
    pub(crate) controls: Option<Arc<crate::ptt::event_loop::DirectTestControls>>,
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) type ManagedRioConnector = Arc<
    dyn Fn() -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = std::io::Result<(tokio::net::TcpStream, String)>>
                    + Send,
            >,
        > + Send
        + Sync,
>;

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
impl DirectInputs {
    pub(crate) fn uses_owned_foreground(&self) -> bool {
        self.foreground == ForegroundSelection::Owned
    }

    pub(crate) fn selected(&self) -> bool {
        self.protected.is_some()
            || self.uses_owned_foreground()
            || self.managed.is_some()
            || self.endpoint.is_some()
    }

    #[cfg(windows)]
    pub(crate) fn integration_rio_path(
        &self,
    ) -> Option<crate::supervisor::process::IntegrationRioPath> {
        use crate::supervisor::process::IntegrationRioPath;
        if self.protected.is_some() {
            Some(IntegrationRioPath::Protected)
        } else if self.uses_owned_foreground() {
            Some(IntegrationRioPath::Foreground)
        } else if self.managed.is_some() {
            Some(IntegrationRioPath::Managed)
        } else {
            None
        }
    }

    pub(crate) fn loopback_endpoint(&self) -> Option<std::net::SocketAddr> {
        self.endpoint
            .filter(|endpoint| endpoint.ip().is_loopback() && endpoint.port() != 0)
    }

    async fn select_for_generation(mut self) -> Option<Self> {
        if self.protected.is_some() {
            return Some(self);
        }
        if self.uses_owned_foreground() {
            self.managed = None;
            return Some(self);
        }
        let Some(connect) = self.managed.as_ref().cloned() else {
            return Some(self);
        };
        let first_attempt = match tokio::time::timeout(Duration::from_secs(1), connect()).await {
            Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => {
                if self.foreground != ForegroundSelection::OnManagedAbsence {
                    return None;
                }
                self.foreground = ForegroundSelection::Owned;
                self.managed = None;
                return Some(self);
            }
            Ok(result) => result,
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "managed Rio startup verification timed out",
            )),
        };
        // Reuse the verified stream, or give the managed retry loop the first
        // failure so it can report it before a later attempt sees absence.
        let first = Mutex::new(Some(first_attempt));
        self.managed = Some(Arc::new(move || {
            let initial = first.lock().take();
            match initial {
                Some(initial) => Box::pin(std::future::ready(initial)),
                None => connect(),
            }
        }));
        Some(self)
    }
}

#[derive(Clone)]
enum StartupConfiguration {
    Supplied(NetworkConfig),
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    GuardedIntegration,
    #[cfg(all(windows, feature = "desktop-lifecycle-test"))]
    DesktopLifecycleFixture,
}

impl StartupConfiguration {
    fn isolated_desktop(&self) -> bool {
        #[cfg(all(windows, feature = "desktop-lifecycle-test"))]
        {
            matches!(self, Self::DesktopLifecycleFixture)
        }
        #[cfg(not(all(windows, feature = "desktop-lifecycle-test")))]
        {
            false
        }
    }

    #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
    fn fixture_ipc_token_dir(&self, owner: &ConfigurationOwner) -> Option<std::path::PathBuf> {
        let isolated = self.isolated_desktop();
        #[cfg(test)]
        let isolated = isolated || matches!(self, Self::GuardedIntegration);
        isolated.then(|| owner.fixture_ipc_token_dir())
    }
}

struct Application {
    current: Mutex<Arc<Owner>>,
    generation: watch::Sender<bool>,
    executor: tokio::runtime::Handle,
    configuration: Arc<ConfigurationOwner>,
    startup: StartupConfiguration,
    desktop: Option<DesktopAdapters>,
    rio_custody: Arc<OnceLock<Arc<ProcessManager>>>,
}

impl Application {
    fn start(
        configuration: Arc<ConfigurationOwner>,
        startup: StartupConfiguration,
        desktop: Option<DesktopAdapters>,
    ) -> Self {
        let executor = tokio::runtime::Handle::current();
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let desktop = desktop.map(|mut desktop| {
            if let Some(inputs) = desktop
                .direct_inputs
                .as_mut()
                .filter(|inputs| inputs.protected.is_some())
            {
                inputs.attachment_owner = Some(Arc::default());
            }
            desktop
        });
        let rio_custody = Arc::new(OnceLock::new());
        let current = Self::launch(&executor, &configuration, &startup, &desktop, &rio_custody);
        Self {
            current: Mutex::new(current),
            generation: watch::channel(false).0,
            executor,
            configuration,
            startup,
            desktop,
            rio_custody,
        }
    }

    fn launch(
        executor: &tokio::runtime::Handle,
        configuration: &Arc<ConfigurationOwner>,
        startup: &StartupConfiguration,
        desktop: &Option<DesktopAdapters>,
        rio_custody: &Arc<OnceLock<Arc<ProcessManager>>>,
    ) -> Arc<Owner> {
        let retirement_configuration = configuration.clone();
        let configuration = configuration.clone();
        let startup = startup.clone();
        let desktop = desktop.clone();
        let rio_custody = rio_custody.clone();
        supervise_on(
            executor,
            move |admission| acquire(configuration, startup, admission, desktop),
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
                    let _ = rio_custody.set(manager);
                }
                drop(retirement_configuration);
                resources_complete && rio_complete
            },
        )
    }

    fn restart(&self) -> Result<(), RuntimeRestartError> {
        self.restart_retired(None)
    }

    fn restart_retired(&self, previous: Option<&Arc<Owner>>) -> Result<(), RuntimeRestartError> {
        let mut current = self.current.lock();
        if *self.generation.borrow() {
            return Err(RuntimeRestartError::Quitting);
        }
        if previous.is_some_and(|previous| !Arc::ptr_eq(previous, &current)) {
            // A concurrent restart already replaced the same retired attempt.
            return Ok(());
        }
        {
            let state = current.state.borrow();
            if state.retirement != Some(HeadlessRetirement::Complete) {
                return Err(RuntimeRestartError::RetirementUnconfirmed);
            }
        }
        *current = Self::launch(
            &self.executor,
            &self.configuration,
            &self.startup,
            &self.desktop,
            &self.rio_custody,
        );
        self.generation.send_modify(|_| {});
        Ok(())
    }

    fn ready(&self) -> bool {
        ready(&self.current.lock().state.borrow())
    }

    async fn startup(&self) -> HeadlessStartup {
        let mut state = self.current.lock().state.subscribe();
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

    fn quit(&self) -> QuitObservation {
        let current = self.current.lock();
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        if let Some(owner) = self.protected_attachment() {
            owner.close();
        }
        let quit = request_quit(&current, QUIT_WAIT);
        self.generation.send_replace(true);
        quit
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    fn protected_attachment(&self) -> Option<&crate::ptt::event_loop::ProtectedAttachmentOwner> {
        self.desktop
            .as_ref()?
            .direct_inputs
            .as_ref()?
            .attachment_owner
            .as_deref()
    }
}

/// Owns configuration custody and supervises the headless runtime.
pub struct HeadlessApplication(Application);

impl HeadlessApplication {
    pub fn start(configuration: Arc<ConfigurationOwner>, network: NetworkConfig) -> Self {
        Self(Application::start(
            configuration,
            StartupConfiguration::Supplied(network),
            None,
        ))
    }

    /// Begin a fresh attempt after confirmed retirement.
    pub fn restart(&self) -> Result<(), RuntimeRestartError> {
        self.0.restart()
    }

    pub fn ready(&self) -> bool {
        self.0.ready()
    }

    pub async fn startup(&self) -> HeadlessStartup {
        self.0.startup().await
    }

    /// Observe loss of the running generation's critical Core services.
    pub async fn runtime_failure(&self) -> Option<Arc<HeadlessStartupError>> {
        let mut observation = self.0.current.lock().state.subscribe();
        let state = observation
            .wait_for(|state| {
                state.quit_at.is_some() || matches!(state.startup, Some(HeadlessStartup::Failed(_)))
            })
            .await
            .ok()?;
        match &state.startup {
            Some(HeadlessStartup::Failed(error)) => Some(error.clone()),
            _ => None,
        }
    }

    pub fn quit(&self) -> QuitObservation {
        self.0.quit()
    }
}

/// Owns configuration custody and supervises the desktop runtime.
pub struct DesktopApplication(
    Application,
    Option<Arc<settings_session::SettingsSessionOwner>>,
);

impl DesktopApplication {
    /// Current lifecycle facts only; does not await startup or acquire resources.
    #[cfg(windows)]
    pub(crate) fn lifecycle_snapshot(&self) -> (Option<String>, &'static str) {
        let owner = self.0.current.lock();
        let state = owner.state.borrow();
        let phase = if state.quit_at.is_some() {
            "stopped"
        } else {
            match &state.startup {
                Some(HeadlessStartup::Ready) if ready(&state) => "ready",
                Some(HeadlessStartup::Failed(_)) => "failed",
                Some(HeadlessStartup::Retiring) => "stopped",
                _ => "starting",
            }
        };
        (
            state.wiring.as_ref().map(|w| w.runtime_instance_id.clone()),
            phase,
        )
    }
    pub fn start(
        configuration: Arc<ConfigurationOwner>,
        network: NetworkConfig,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
    ) -> Self {
        Self(
            Application::start(
                configuration,
                StartupConfiguration::Supplied(network),
                Some(DesktopAdapters {
                    sink,
                    bus,
                    #[cfg(all(windows, feature = "audio-hardware"))]
                    audio: None,
                    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
                    direct_inputs: None,
                }),
            ),
            None,
        )
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn start_integration(
        configuration: Arc<ConfigurationOwner>,
        settings: Arc<settings_session::SettingsSessionOwner>,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
        startup: StartupConfiguration,
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        direct_inputs: Option<DirectInputs>,
    ) -> Self {
        Self(
            Application::start(
                configuration,
                startup,
                Some(DesktopAdapters {
                    sink,
                    bus,
                    #[cfg(all(windows, feature = "audio-hardware"))]
                    audio: settings.audio(),
                    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
                    direct_inputs,
                }),
            ),
            Some(settings),
        )
    }

    /// Begin a fresh attempt after confirmed retirement.
    pub fn restart(&self) -> Result<(), RuntimeRestartError> {
        self.0.restart()
    }

    pub fn ready(&self) -> bool {
        self.0.ready()
    }

    pub async fn startup(&self) -> HeadlessStartup {
        self.0.startup().await
    }

    pub fn quit(&self) -> QuitObservation {
        if let Some(settings) = &self.1 {
            settings.stop();
        }
        self.0.quit()
    }

    /// Retire the current flight attempt before starting its replacement.
    pub async fn restart_runtime(&self) -> Result<(), RuntimeRestartError> {
        let (previous, mut retirement) = self.retire_runtime(|| {
            let current = self.0.current.lock();
            if *self.0.generation.borrow() {
                return Err(RuntimeRestartError::Quitting);
            }
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            if let Some(owner) = self.0.protected_attachment() {
                owner.prepare_restart();
            }
            Ok((current.clone(), request_quit(&current, QUIT_WAIT)))
        })?;
        if retirement.wait().await != HeadlessRetirement::Complete {
            return Err(RuntimeRestartError::RetirementUnconfirmed);
        }
        self.0.restart_retired(Some(&previous))
    }

    /// Close admission for the current runtime and begin its retirement.
    /// The application can restart after that retirement is confirmed.
    pub fn stop_runtime(&self) {
        self.retire_runtime(|| {
            let current = self.0.current.lock();
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            if let Some(owner) = self.0.protected_attachment() {
                owner.cancel_restart();
            }
            request_quit(&current, QUIT_WAIT)
        });
    }

    fn retire_runtime<R>(&self, retire: impl FnOnce() -> R) -> R {
        if let Some(settings) = &self.1 {
            settings.retire_runtime(retire)
        } else {
            retire()
        }
    }

    /// Subscribe to replacement attempts and application Quit. Each update
    /// with a false value identifies a new attempt. True indicates Quit.
    pub fn observe_generations(&self) -> watch::Receiver<bool> {
        self.0.generation.subscribe()
    }

    /// Capture the ready generation for a native command.
    pub fn wiring(&self) -> Option<Arc<RuntimeWiring>> {
        let current = self.0.current.lock();
        let state = current.state.borrow();
        if ready(&state) {
            state.wiring.clone()
        } else {
            None
        }
    }
}

pub struct QuitObservation {
    state: watch::Receiver<State>,
    deadline: Instant,
}

impl QuitObservation {
    /// Observe retirement until the original Quit deadline.
    pub async fn wait(&mut self) -> HeadlessRetirement {
        tokio::time::timeout_at(self.deadline, self.wait_for_completion())
            .await
            .unwrap_or(HeadlessRetirement::Incomplete)
    }

    /// Observe final cleanup independently of the bounded Quit wait.
    pub async fn wait_for_completion(&mut self) -> HeadlessRetirement {
        loop {
            if let Some(result) = self.state.borrow_and_update().retirement {
                return result;
            }
            if self.state.changed().await.is_err() {
                return HeadlessRetirement::Incomplete;
            }
        }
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
    owner.state.send_if_modified(|state| {
        if let Some(existing) = state.quit_at {
            deadline = existing;
            false
        } else {
            state.quit_at = Some(deadline);
            state.wiring = None;
            true
        }
    });
    QuitObservation { state, deadline }
}

struct Acquired<R> {
    resources: R,
    wiring: Option<Arc<RuntimeWiring>>,
    critical: Option<[AbortHandle; 2]>,
    result: Result<(), HeadlessStartupError>,
}

#[cfg(test)]
fn supervise<R, Acquire, Retire>(
    acquire: impl FnOnce(HeadlessAdmission) -> Acquire + Send + 'static,
    retire: impl FnOnce(R, Instant) -> Retire + Send + 'static,
) -> Arc<Owner>
where
    R: Send + 'static,
    Acquire: Future<Output = Acquired<R>> + Send,
    Retire: Future<Output = bool> + Send,
{
    supervise_on(&tokio::runtime::Handle::current(), acquire, retire)
}

fn supervise_on<R, Acquire, Retire>(
    executor: &tokio::runtime::Handle,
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
    });
    let worker = owner.clone();
    executor.spawn(async move {
        let mut observation = worker.state.subscribe();
        let acquired = acquire(HeadlessAdmission(observation.clone(), worker.state.clone())).await;
        worker.state.send_modify(|state| {
            state.startup = Some(match acquired.result {
                Ok(()) if state.quit_at.is_some() => HeadlessStartup::Retiring,
                Ok(())
                    if !state.critical_stopped
                        && critical_available(acquired.critical.as_ref()) =>
                {
                    state.critical = acquired.critical;
                    state.wiring = acquired.wiring;
                    HeadlessStartup::Ready
                }
                Ok(()) => HeadlessStartup::Failed(Arc::new(HeadlessStartupError::CoreUnavailable)),
                Err(error) => HeadlessStartup::Failed(Arc::new(error)),
            });
        });
        let _ = observation
            .wait_for(|state| {
                state.quit_at.is_some() || matches!(state.startup, Some(HeadlessStartup::Failed(_)))
            })
            .await;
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

pub(crate) async fn bind_core_listeners(
    network: &NetworkConfig,
) -> Result<(TcpListener, TcpListener), HeadlessStartupError> {
    let listener = |port| TcpListener::bind((network.bind_host.as_str(), port));
    let control = listener(network.ws_port)
        .await
        .map_err(|source| HeadlessStartupError::Bind {
            endpoint: "Core control",
            source,
        })?;
    let http = listener(network.http_port)
        .await
        .map_err(|source| HeadlessStartupError::Bind {
            endpoint: "HTTP",
            source,
        })?;
    if let Ok(address) = http.local_addr() {
        if !address.ip().is_loopback() {
            log::warn!("Core listeners are accessible at {}", address.ip());
        }
    }
    Ok((control, http))
}

async fn acquire(
    configuration: Arc<ConfigurationOwner>,
    startup: StartupConfiguration,
    admission: HeadlessAdmission,
    desktop: Option<DesktopAdapters>,
) -> Acquired<HeadlessResources> {
    async fn bind(
        network: &NetworkConfig,
        admission: HeadlessAdmission,
        isolated_desktop: bool,
        #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
        fixture_ipc_token_dir: Option<std::path::PathBuf>,
    ) -> Result<CriticalListeners, HeadlessStartupError> {
        let (control, http) = bind_core_listeners(network).await?;
        Ok(CriticalListeners {
            control,
            http,
            admission,
            isolated_desktop,
            #[cfg(test)]
            isolate_external_adapters: false,
            #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
            fixture_ipc_token_dir,
        })
    }

    let isolated_desktop = startup.isolated_desktop();
    let ephemeral_core = isolated_desktop;
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    let ephemeral_core = ephemeral_core
        || configuration
            .fixture_ephemeral_core
            .load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    let integration = !matches!(&startup, StartupConfiguration::Supplied(_));
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let integration = false;

    #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
    let fixture_ipc_token_dir = startup.fixture_ipc_token_dir(&configuration);

    let (mut network, model_input) = match startup {
        StartupConfiguration::Supplied(network) => {
            let owner = configuration.clone();
            let validation = tokio::task::spawn_blocking(move || {
                owner
                    .read(crate::configuration::ConfigurationResource::RuntimeSettings)
                    .map_err(HeadlessStartupError::configuration)
            })
            .await
            .unwrap_or(Err(HeadlessStartupError::Worker));
            if let Err(error) = validation {
                return Acquired {
                    resources: HeadlessResources::default(),
                    wiring: None,
                    critical: None,
                    result: Err(error),
                };
            }
            (network, None)
        }
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        _ => {
            let owner = configuration.clone();
            match tokio::task::spawn_blocking(move || integration::validate_resources(&owner))
                .await
                .unwrap_or(Err(HeadlessStartupError::Worker))
            {
                Ok((mut network, model)) => {
                    if ephemeral_core {
                        // Let the actual Core listeners own their loopback ports from bind onward.
                        network.bind_host = "127.0.0.1".into();
                        network.ws_port = 0;
                        network.http_port = 0;
                        network.audio_ws_port = 0;
                    }
                    (network, Some(model))
                }
                Err(error) => {
                    return Acquired {
                        resources: HeadlessResources::default(),
                        wiring: None,
                        critical: None,
                        result: Err(error),
                    }
                }
            }
        }
    };
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    admission.record_fixture_startup_stage("configuration loaded");
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    let desktop = if let Some(mut adapters) = desktop {
        if let Some(inputs) = adapters.direct_inputs.take() {
            assert!(
                !isolated_desktop,
                "isolated desktop selected a voice connector"
            );
            let mut retiring = admission.clone();
            adapters.direct_inputs = tokio::select! {
                biased;
                _ = retiring.wait_for_device_retirement() => None,
                selected = inputs.select_for_generation() => selected,
            };
        }
        Some(adapters)
    } else {
        None
    };
    if !admission.allows_startup_acquisition() {
        return Acquired {
            resources: HeadlessResources::default(),
            wiring: None,
            critical: None,
            result: Ok(()),
        };
    }
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    admission.record_fixture_startup_stage("connector selected");
    let listeners = match bind(
        &network,
        admission,
        isolated_desktop,
        #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
        fixture_ipc_token_dir,
    )
    .await
    {
        Ok(listeners) => listeners,
        Err(error) => {
            return Acquired {
                resources: HeadlessResources::default(),
                wiring: None,
                critical: None,
                result: Err(error),
            }
        }
    };
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    listeners
        .admission
        .record_fixture_startup_stage("Core listeners bound");
    if ephemeral_core {
        network.ws_port = listeners
            .control
            .local_addr()
            .expect("bound loopback Core")
            .port();
        network.http_port = listeners
            .http
            .local_addr()
            .expect("bound loopback HTTP")
            .port();
    }
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut resources = HeadlessResources::default();
        resources.admitted_model = model_input;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            resources.start(
                runtime,
                network,
                configuration,
                listeners,
                desktop,
                integration,
            )
        }))
        .map_err(|_| HeadlessStartupError::Worker)
        .and_then(|result| result.map_err(Into::into));
        Acquired {
            critical: resources.critical_tasks(),
            wiring: resources.desktop_wiring(),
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

    #[cfg(windows)]
    #[test]
    fn guarded_voice_fixtures_own_their_ipc_tokens() {
        use crate::configuration::test_fixture::storage_test_directory;
        use kiki_core::ipc_token::{read_token_file, remove_token_file, write_token_file};

        let first_root = storage_test_directory();
        let second_root = storage_test_directory();
        let first_owner = ConfigurationOwner::open(first_root.path()).unwrap();
        let second_owner = ConfigurationOwner::open(second_root.path()).unwrap();
        let startup = StartupConfiguration::GuardedIntegration;
        let first_dir = startup.fixture_ipc_token_dir(&first_owner).unwrap();
        let second_dir = startup.fixture_ipc_token_dir(&second_owner).unwrap();
        assert_ne!(first_dir, second_dir);

        let first_token = write_token_file("first fixture", &first_dir).unwrap();
        let second_token = write_token_file("second fixture", &second_dir).unwrap();
        remove_token_file(&first_dir).unwrap();
        assert!(!first_token.exists());
        assert_eq!(read_token_file(&second_dir).unwrap(), "second fixture");

        write_token_file("first fixture", &first_dir).unwrap();
        remove_token_file(&second_dir).unwrap();
        assert!(!second_token.exists());
        assert_eq!(read_token_file(&first_dir).unwrap(), "first fixture");
        remove_token_file(&first_dir).unwrap();
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[test]
    fn private_direct_endpoint_requires_nonzero_loopback() {
        for (address, accepted) in [
            ("127.0.0.1:1234", true),
            ("[::1]:1234", true),
            ("127.0.0.1:0", false),
            ("192.0.2.1:1234", false),
            ("0.0.0.0:1234", false),
        ] {
            let inputs = DirectInputs {
                attachment_owner: None,
                protected: None,
                foreground: ForegroundSelection::Existing,
                managed: None,
                controls: None,
                endpoint: Some(address.parse().unwrap()),
            };
            assert_eq!(inputs.loopback_endpoint().is_some(), accepted, "{address}");
        }
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn protected_integration_rejects_supervised_commands_without_owning_a_child() {
        use crate::supervisor::process::{IntegrationRioPath, ProcessManager, ProcessState};
        use crate::{ProcessError, RuntimeError};

        let inputs = DirectInputs {
            attachment_owner: None,
            protected: Some((
                Arc::new(|_| panic!("process commands cannot dial protected Rio")),
                crate::protected_rio_transport::ConversationRestart::default(),
            )),
            foreground: ForegroundSelection::OnManagedAbsence,
            managed: None,
            endpoint: None,
            controls: None,
        };
        let selected = inputs.select_for_generation().await.unwrap();
        let path = selected.integration_rio_path().unwrap();
        assert_eq!(path, IntegrationRioPath::Protected);
        let directory = tempfile::tempdir().unwrap();
        let manager =
            ProcessManager::new(directory.path().to_owned(), NetworkConfig::default()).unwrap();
        manager.select_integration_rio_path(path);
        let owner = ConfigurationOwner::fixture();
        for result in [
            manager.start_integration_rio(&owner),
            manager.restart_integration_rio(&owner),
        ] {
            assert!(matches!(
                result,
                Err(RuntimeError::Process(ProcessError::ProtectedRioConnectOnly))
            ));
        }
        manager.stop_rio().unwrap();
        let status = manager.get_status();
        let rio = status
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case("rio"))
            .unwrap();
        assert_eq!(rio.state, ProcessState::Stopped);
        assert_eq!(rio.pid, None);
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn foreground_selection_never_probes_the_external_managed_instance() {
        let inputs = DirectInputs {
            attachment_owner: None,
            protected: None,
            foreground: ForegroundSelection::Owned,
            endpoint: None,
            managed: Some(Arc::new(|| panic!("unexpected external managed probe"))),
            controls: None,
        };
        let selected = inputs.select_for_generation().await.unwrap();
        assert!(selected.selected());
        assert!(selected.managed.is_none());
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn integration_selects_foreground_only_after_confirmed_managed_absence() {
        use std::ffi::OsStr;

        assert_eq!(
            ForegroundSelection::for_integration(Some(OsStr::new("v2"))),
            ForegroundSelection::OnManagedAbsence
        );
        assert_eq!(
            ForegroundSelection::for_integration(Some(OsStr::new("v4"))),
            ForegroundSelection::Owned
        );

        let preference = ForegroundSelection::for_integration(None);
        assert_eq!(preference, ForegroundSelection::OnManagedAbsence);
        for kind in [
            io::ErrorKind::NotFound,
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::InvalidData,
            io::ErrorKind::TimedOut,
        ] {
            let inputs = DirectInputs {
                attachment_owner: None,
                protected: None,
                foreground: preference,
                endpoint: None,
                managed: Some(Arc::new(move || {
                    Box::pin(std::future::ready(Err(kind.into())))
                })),
                controls: None,
            };
            let selected = inputs.select_for_generation().await.unwrap();
            if kind == io::ErrorKind::NotFound {
                assert!(selected.uses_owned_foreground());
                assert!(selected.managed.is_none());
            } else {
                assert!(!selected.uses_owned_foreground());
                assert_eq!(selected.managed.unwrap()().await.unwrap_err().kind(), kind);
            }
        }
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[test]
    #[ignore = "requires a Windows NSIS payload extracted without running the installer"]
    fn shipped_integration_defaults_to_bundled_rio_even_with_stale_v2_override() {
        let executable = std::path::PathBuf::from(
            std::env::var_os("KIKI_TEST_WINDOWS_INTEGRATION_EXE")
                .expect("provide the extracted Windows Integration executable"),
        );
        assert!(executable.is_file());
        assert!(ProcessManager::foreground_executable_beside(&executable).is_file());
        assert_eq!(
            ForegroundSelection::for_integration(None),
            ForegroundSelection::OnManagedAbsence
        );
        assert_eq!(
            ForegroundSelection::for_integration(Some(std::ffi::OsStr::new("v2"))),
            ForegroundSelection::OnManagedAbsence
        );
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn only_confirmed_managed_absence_selects_legacy_voice() {
        use std::sync::atomic::{AtomicBool, Ordering};

        for kind in [
            io::ErrorKind::NotFound,
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::InvalidData,
            io::ErrorKind::TimedOut,
        ] {
            let first = AtomicBool::new(true);
            let inputs = DirectInputs {
                attachment_owner: None,
                protected: None,
                foreground: ForegroundSelection::Existing,
                endpoint: None,
                managed: Some(Arc::new(move || {
                    let error = if first.swap(false, Ordering::Relaxed) {
                        kind
                    } else {
                        io::ErrorKind::NotFound
                    };
                    Box::pin(std::future::ready(Err(io::Error::from(error))))
                })),
                controls: None,
            };
            let selected = inputs.select_for_generation().await;
            if kind == io::ErrorKind::NotFound {
                assert!(selected.is_none());
            } else {
                let connect = selected.unwrap().managed.unwrap();
                assert_eq!(connect().await.unwrap_err().kind(), kind);
                assert_eq!(connect().await.unwrap_err().kind(), io::ErrorKind::NotFound);
            }
        }
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn managed_selection_passes_the_verified_socket_before_dialing_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::net::TcpStream;

        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = server.local_addr().unwrap();
        let dials = Arc::new(AtomicUsize::new(0));
        let attempts = dials.clone();
        let inputs = DirectInputs {
            attachment_owner: None,
            protected: None,
            foreground: ForegroundSelection::OnManagedAbsence,
            endpoint: None,
            managed: Some(Arc::new(move || {
                attempts.fetch_add(1, Ordering::Relaxed);
                Box::pin(async move { Ok((TcpStream::connect(endpoint).await?, "fixture".into())) })
            })),
            controls: None,
        };
        let selected = inputs.select_for_generation().await.unwrap();
        assert!(!selected.uses_owned_foreground());
        let (_, accepted_client) = server.accept().await.unwrap();
        let connect = selected.managed.unwrap();
        let (stream, instance) = connect().await.unwrap();
        assert_eq!(stream.local_addr().unwrap(), accepted_client);
        assert_eq!(instance, "fixture");
        assert_eq!(dials.load(Ordering::Relaxed), 1);
        let _ = connect().await.unwrap();
        assert_eq!(dials.load(Ordering::Relaxed), 2);
    }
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
                        isolated_desktop: false,
                        isolate_external_adapters: true,
                        #[cfg(windows)]
                        fixture_ipc_token_dir: None,
                    }),
                )
                .await;
                core_started.send(()).unwrap();
                release.await.unwrap();
                Acquired {
                    wiring: None,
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
        let mut quit = request_quit(&owner, QUIT_WAIT);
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
                    wiring: None,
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

    #[tokio::test]
    async fn quit_observer_can_wait_for_completion_after_timeout() {
        let (release_tx, release_rx) = oneshot::channel();
        let owner = supervise(
            |_| async {
                Acquired {
                    wiring: None,
                    resources: (),
                    critical: None,
                    result: Ok(()),
                }
            },
            |(), _| async { release_rx.await.unwrap() },
        );

        let mut quit = request_quit(&owner, Duration::ZERO);
        assert_eq!(quit.wait().await, HeadlessRetirement::Incomplete);

        release_tx.send(true).unwrap();
        let result = tokio::time::timeout(Duration::from_secs(3), quit.wait_for_completion())
            .await
            .expect("retirement completed after cleanup was released");
        assert_eq!(result, HeadlessRetirement::Complete);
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
            let (exiting, native_exit_held) = oneshot::channel();
            let (allow_acquisition_return, acquisition_return_allowed) = oneshot::channel();
            let (release, join_held) = std::sync::mpsc::channel();
            let core = tokio::spawn(std::future::pending::<()>());
            let critical = core.abort_handle();
            let owner = supervise(
                |admission| async move {
                    acquired.await.unwrap();
                    assert!(!admission.forward_vr_work(|| panic!("Quit admitted VR work")));
                    let resources = tokio::task::spawn_blocking(move || {
                        wired_vr_retirement_fixture(wiring, admission, join_held, exiting)
                    })
                    .await
                    .unwrap();
                    acquisition_return_allowed.await.unwrap();
                    Acquired {
                        wiring: None,
                        resources,
                        critical: Some([critical.clone(), critical]),
                        result: Ok(()),
                    }
                },
                |resources, _| resources.retire(),
            );

            let mut first = request_quit(&owner, Duration::ZERO);
            finish_acquisition.send(()).unwrap();
            assert_eq!(first.wait().await, HeadlessRetirement::Incomplete);
            tokio::time::timeout(Duration::from_secs(5), native_exit_held)
                .await
                .unwrap()
                .unwrap();
            let mut completion = owner.state.subscribe();
            {
                // The worker reached its exit barrier before acquisition returned.
                let state = completion.borrow();
                assert!(state.startup.is_none());
                assert!(state.retirement.is_none());
            }
            allow_acquisition_return.send(()).unwrap();
            tokio::time::timeout(
                Duration::from_secs(5),
                completion
                    .wait_for(|state| matches!(state.startup, Some(HeadlessStartup::Retiring))),
            )
            .await
            .expect("supervisor did not publish Retiring after acquisition returned")
            .unwrap();
            assert_eq!(
                request_quit(&owner, QUIT_WAIT).wait().await,
                HeadlessRetirement::Incomplete
            );

            assert!(
                tokio::time::timeout(
                    Duration::from_millis(100),
                    completion.wait_for(|state| state.retirement.is_some()),
                )
                .await
                .is_err(),
                "retirement completed while the native thread was held"
            );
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
                    wiring: None,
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
        let mut first = request_quit(&owner, QUIT_WAIT);
        assert!(!ready(&owner.state.borrow()));
        let mut second = request_quit(&owner, QUIT_WAIT);
        retire_rx.await.unwrap();
        let (first, second) = tokio::join!(first.wait(), second.wait());
        assert_eq!(first, HeadlessRetirement::Complete);
        assert_eq!(first, second);
    }

    #[tokio::test]
    async fn critical_listener_fence_prevents_ready_even_before_task_returns() {
        let (fenced_tx, fenced_rx) = oneshot::channel();
        let (retired_tx, retired_rx) = oneshot::channel();
        let owner = supervise(
            |admission| async move {
                let guard = admission.critical_listener();
                let task = tokio::spawn(async move {
                    drop(guard);
                    fenced_tx.send(()).unwrap();
                    std::future::pending::<()>().await;
                });
                fenced_rx.await.unwrap();
                let handle = task.abort_handle();
                assert!(!handle.is_finished());
                Acquired {
                    wiring: None,
                    resources: task,
                    critical: Some([handle.clone(), handle]),
                    result: Ok(()),
                }
            },
            |task, _| async move {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
                retired_tx.send(()).is_ok()
            },
        );
        retired_rx.await.unwrap();
        let state = owner.state.borrow();
        assert!(matches!(
            &state.startup,
            Some(HeadlessStartup::Failed(error))
                if matches!(error.as_ref(), HeadlessStartupError::CoreUnavailable)
        ));
        assert!(!ready(&state));
    }

    #[tokio::test]
    async fn critical_listener_failure_after_ready_retires_without_quit() {
        let (exit_tx, exit_rx) = oneshot::channel();
        let (retired_tx, retired_rx) = oneshot::channel();
        let owner = supervise(
            |admission| async move {
                let guard = admission.critical_listener();
                let task = tokio::spawn(async move {
                    let _guard = guard;
                    exit_rx.await.unwrap();
                });
                let handle = task.abort_handle();
                Acquired {
                    wiring: None,
                    resources: task,
                    critical: Some([handle.clone(), handle]),
                    result: Ok(()),
                }
            },
            |task, _| async move {
                let joined = task.await.is_ok();
                retired_tx.send(()).is_ok() && joined
            },
        );
        let mut observation = owner.state.subscribe();
        observation.wait_for(ready).await.unwrap();
        exit_tx.send(()).unwrap();
        retired_rx.await.unwrap();
        let state = owner.state.borrow();
        assert!(matches!(
            &state.startup,
            Some(HeadlessStartup::Failed(error))
                if matches!(error.as_ref(), HeadlessStartupError::CoreUnavailable)
        ));
        assert!(state.quit_at.is_none());
        assert!(!ready(&state));
    }

    #[tokio::test]
    async fn application_retires_partial_startup_without_a_quit_request() {
        let (retire_tx, retire_rx) = oneshot::channel();
        let owner = supervise(
            |_| async {
                Acquired {
                    wiring: None,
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

    #[cfg(target_os = "macos")]
    #[test]
    fn launchers_restart_after_http_bind_failure() {
        const CHILD: &str = "KIKI_TEST_STARTUP_RESTART_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let data = tempfile::tempdir().unwrap();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "application::tests::launchers_restart_after_http_bind_failure",
                ])
                .env(CHILD, "1")
                .env("KIKI_DATA_DIR", data.path())
                .env("KIKI_DISABLE_JOYSTICK_LISTENER", "1")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr),
            );
            return;
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        for desktop in [false, true] {
            let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = occupied.local_addr().unwrap();
            let network = NetworkConfig {
                bind_host: "127.0.0.1".into(),
                http_port: addr.port(),
                ws_port: 0,
                audio_ws_port: 0,
                ..NetworkConfig::default()
            };
            let configuration = ConfigurationOwner::current().unwrap();
            let configuration_witness = Arc::downgrade(&configuration);
            let application = {
                // Match Tauri setup: entered on an OS thread, outside the executor.
                let _entered = runtime.enter();
                if desktop {
                    DesktopApplication::start(
                        configuration,
                        network,
                        Arc::new(crate::headless::NullUxEventSink),
                        Arc::new(crate::event_bus::LoggingEventBus),
                    )
                    .0
                } else {
                    HeadlessApplication::start(configuration, network).0
                }
            };
            runtime.block_on(async {
                let restart_and_retire = async {
                assert!(matches!(
                    application.startup().await,
                    HeadlessStartup::Failed(error)
                    if matches!(error.as_ref(), HeadlessStartupError::Bind { endpoint: "HTTP", .. })
                ));
                let mut state = application.current.lock().state.subscribe();
                state
                    .wait_for(|state| state.retirement == Some(HeadlessRetirement::Complete))
                    .await
                    .unwrap();
                assert!(Arc::ptr_eq(
                    &configuration_witness.upgrade().unwrap(),
                    &ConfigurationOwner::active().unwrap()
                ));
                drop(occupied);
                application.restart().unwrap();
                assert_eq!(
                    application.restart(),
                    Err(RuntimeRestartError::RetirementUnconfirmed)
                );
                assert!(matches!(
                    application.startup().await,
                    HeadlessStartup::Ready
                ));
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut connection = tokio::net::TcpStream::connect(addr).await.unwrap();
                connection
                    .write_all(
                        b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                    )
                    .await
                    .unwrap();
                let mut response = String::new();
                tokio::time::timeout(
                    Duration::from_secs(3),
                    connection.read_to_string(&mut response),
                )
                .await
                .unwrap()
                .unwrap();
                assert!(response.starts_with("HTTP/1.1 200"));
                if desktop {
                    let application = DesktopApplication(application, None);
                    application.stop_runtime();
                    assert!(!application.ready());
                    assert!(application.wiring().is_none());
                    let mut state = application.0.current.lock().state.subscribe();
                    state.wait_for(|state| state.retirement.is_some()).await.unwrap();
                    assert!(TcpListener::bind(addr).await.is_ok());
                    application.restart().unwrap();
                    assert!(matches!(application.startup().await, HeadlessStartup::Ready));
                    let mut quit = application.quit();
                    assert_eq!(application.restart(), Err(RuntimeRestartError::Quitting));
                    assert_eq!(quit.wait().await, HeadlessRetirement::Complete);
                    return;
                }
                let mut quit = application.quit();
                assert_eq!(application.restart(), Err(RuntimeRestartError::Quitting));
                assert_eq!(quit.wait().await, HeadlessRetirement::Complete);
                assert!(TcpListener::bind(addr).await.is_ok());
                };
                tokio::time::timeout(Duration::from_secs(45), restart_and_retire)
                    .await
                    .expect("launcher restart and retirement deadline");
            });
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[tokio::test]
    async fn headless_and_integration_check_settings_before_binding() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = crate::configuration::test_fixture::storage_test_directory();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let authority = config.join("settings.json");
        let recovery = config.join("settings.legacy-recovery.json");
        let owner = Arc::new(ConfigurationOwner::open(root.path()).unwrap());
        let current = serde_json::to_vec(&crate::settings::Settings {
            version: 3,
            ..Default::default()
        })
        .unwrap();
        let legacy = br#"{"version":2,"audio":{"input_volume":0.6,"output_volume":0.8},"ptt":{"enabled":true},"dcs":{"auto_detect":false},"services":{"auto_start":true,"start_on_boot":false}}"#;
        for (input, retained, failure) in [
            (None, false, None),
            (Some(current.as_slice()), false, None),
            (
                Some(br#"{"version":1}"#.as_slice()),
                false,
                Some("initialization"),
            ),
            (Some(legacy.as_slice()), false, Some("initialization")),
            (Some(b"{}".as_slice()), false, Some("initialization")),
            (Some(b"{broken".as_slice()), false, Some("invalid_request")),
            (None, true, Some("recovery_required")),
            (Some(legacy.as_slice()), true, Some("initialization")),
            (Some(current.as_slice()), true, None),
        ] {
            if let Some(bytes) = input {
                std::fs::write(&authority, bytes).unwrap();
            } else if authority.exists() {
                std::fs::remove_file(&authority).unwrap();
            }
            if retained && !recovery.exists() {
                std::fs::write(&recovery, legacy).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600))
                        .unwrap();
                }
            }
            let inspected = crate::configuration::read_persisted_settings(root.path());
            assert_eq!(inspected.is_err(), failure.is_some(), "{inspected:?}");
            if let Ok((_, defaults)) = inspected {
                assert_eq!(defaults, input.is_none());
            }
            let validated = integration::validate_resources(&owner);
            let application = HeadlessApplication::start(
                owner.clone(),
                NetworkConfig {
                    bind_host: "127.0.0.1".into(),
                    ws_port: 0,
                    http_port: occupied.local_addr().unwrap().port(),
                    ..NetworkConfig::default()
                },
            );
            let HeadlessStartup::Failed(error) = application.startup().await else {
                panic!("occupied HTTP port must prevent readiness")
            };
            if let Some(message) = failure {
                for diagnostic in [validated.unwrap_err().to_string(), error.to_string()] {
                    assert!(diagnostic.contains(message), "{diagnostic}");
                    if message == "initialization" {
                        assert!(diagnostic.contains("has ended"));
                    }
                }
            } else {
                validated.unwrap();
                assert!(matches!(
                    error.as_ref(),
                    HeadlessStartupError::Bind {
                        endpoint: "HTTP",
                        ..
                    }
                ));
            }
            assert_eq!(
                application.quit().wait().await,
                HeadlessRetirement::Complete
            );
            assert_eq!(std::fs::read(&authority).ok().as_deref(), input);
            assert_eq!(
                std::fs::read(&recovery).ok().as_deref(),
                retained.then_some(legacy.as_slice())
            );
        }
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
