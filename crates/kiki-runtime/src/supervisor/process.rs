use std::path::PathBuf;
#[cfg(unix)]
use std::process::Child;
use std::process::Command;
#[cfg(any(unix, test))]
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Instant;

use kiki_core::config_registry::NetworkConfig;
use kiki_core::dotenv;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::time::sleep;

use crate::{
    bridge::stream::BridgeClient, configuration::ConfigurationOwner, ProcessError, RuntimeError,
};

#[path = "process/rio_voice.rs"]
mod rio_voice;
use rio_voice::RioPreferencesExt;
use rio_voice::RioVoiceLaunch;
pub use rio_voice::{RioPreferences, RioVoiceState, RioVoiceStatus};

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub(crate) enum VoiceStatusUpdate {
    Clear,
    ClearReady,
    Report(RioVoiceState),
}

#[cfg(test)]
#[path = "process/foreground_output.rs"]
mod foreground_output;

#[cfg(target_os = "macos")]
#[path = "process/macos_rio_peer.rs"]
mod macos_rio_peer;

#[path = "process/owned_rio.rs"]
mod owned_rio;
use owned_rio::ForegroundLaunch;
pub use owned_rio::{OwnedRioConnection, RioLaunchRetirement};

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE};
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

#[cfg(unix)]
use nix::sys::signal::{killpg, Signal};
#[cfg(unix)]
use nix::unistd::{setpgid, Pid};
#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(windows)]
#[path = "process/windows_child.rs"]
pub(crate) mod windows_child;
#[cfg(windows)]
use windows_child::Child;
#[cfg(windows)]
#[path = "process/windows_output.rs"]
mod windows_output;
#[cfg(windows)]
#[path = "process/windows_rio_peer.rs"]
mod windows_rio_peer;
#[cfg(windows)]
pub use windows_rio_peer::{verify_windows_rio_stream, LocalRioPortConflict};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ProcessState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcessStatus {
    pub name: String,
    pub state: ProcessState,
    pub pid: Option<u32>,
    pub uptime_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rio_voice: Option<RioVoiceStatus>,
}

const STOP_WAIT: Duration = Duration::from_secs(5);
const FOREGROUND_RIO_BINARY: &str = if cfg!(windows) {
    "kiki-rio.exe"
} else {
    "kiki-rio"
};

struct ManagedProcess {
    child: Child,
    started_at: Instant,
    voice: Option<RioVoiceLaunch>,
    foreground: Option<Arc<ForegroundLaunch>>,
}

impl ManagedProcess {
    fn new(child: Child) -> Self {
        Self {
            child,
            started_at: Instant::now(),
            voice: None,
            foreground: None,
        }
    }
}

#[cfg(unix)]
struct UnixGroup {
    id: i32,
    anchor: Option<Child>,
    signal_attempted: bool,
}

#[derive(Clone)]
pub struct RioForegroundHandle(Arc<ForegroundLaunch>);

impl RioForegroundHandle {
    pub fn same_launch(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(all(windows, feature = "audio-hardware"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IntegrationRioPath {
    Protected,
    Foreground,
    Managed,
}

pub struct ProcessManager {
    operation: Mutex<()>,
    retiring: Mutex<bool>,
    application: Option<crate::application::HeadlessAdmission>,
    #[cfg(test)]
    before_spawn: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    on_stop_contention: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_stop_admission: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(all(unix, test))]
    before_exec: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(all(unix, test))]
    after_permission: Mutex<Option<std::os::unix::net::UnixStream>>,
    #[cfg(all(unix, test))]
    after_permission_sent: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    after_spawn: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    rio_process: Arc<Mutex<Option<ManagedProcess>>>,
    foreground: Mutex<Option<Arc<ForegroundLaunch>>>,
    core_ipc_token: OnceLock<Arc<str>>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    integration_dcs_issuer: OnceLock<Arc<crate::runtime::dcs_attachment::DcsAttachmentIssuer>>,
    #[cfg(all(windows, feature = "audio-hardware"))]
    integration_rio_path: OnceLock<IntegrationRioPath>,
    rio_state: Arc<Mutex<ProcessState>>,
    managed_capture: OnceLock<Weak<tokio::sync::Mutex<BridgeClient>>>,
    workspace_path: PathBuf,
    network: NetworkConfig,
    #[cfg(windows)]
    job_handle: HANDLE,
    #[cfg(unix)]
    process_group: Mutex<Option<UnixGroup>>,
}

// SAFETY: The only non-Send field is `job_handle: HANDLE` (a raw Windows handle).
// The HANDLE is created once in `new()`, is immutable for the lifetime of the
// struct, and is closed in `Drop`. Windows HANDLEs are plain pointer-sized values
// that are safe to use from any thread. The HANDLE is never aliased or sent to
// another thread independently.
#[cfg(windows)]
unsafe impl Send for ProcessManager {}
// SAFETY: All mutable state is behind Arc<Mutex<..>>. The `job_handle` field is
// immutable after construction and Windows HANDLEs are safe to use concurrently
// from multiple threads, so concurrent `&ProcessManager` access is safe.
#[cfg(windows)]
unsafe impl Sync for ProcessManager {}

impl ProcessManager {
    /// Diagnose a confirmed listener after a protected local Rio Start fails.
    /// The current generation's Core settings let the caller identify its audio listener.
    #[cfg(windows)]
    pub fn local_rio_port_conflict(
        current: Option<&Self>,
        address: std::net::SocketAddr,
    ) -> Option<LocalRioPortConflict> {
        windows_rio_peer::local_rio_port_conflict(address, current.map(|manager| &manager.network))
            .ok()
            .flatten()
    }

    fn recover_cleanup_lock<'a, T>(
        mutex: &'a Mutex<T>,
        name: &'static str,
    ) -> std::sync::MutexGuard<'a, T> {
        match mutex.lock() {
            Ok(guard) => guard,
            Err(poisoned) => {
                log::error!(
                    "[Supervisor] {} mutex poisoned during cleanup; recovering inner state",
                    name
                );
                poisoned.into_inner()
            }
        }
    }

    fn reset_starting_state(&self) {
        *Self::recover_cleanup_lock(&self.rio_state, "rio state") = ProcessState::Stopped;
    }

    fn set_cleanup_state(&self, state: ProcessState) {
        *Self::recover_cleanup_lock(&self.rio_state, "rio state") = state;
    }

    fn cleanup_failed_managed_start(&self) {
        if let Err(error) = self.stop_owned_child(Instant::now() + STOP_WAIT) {
            log::warn!("[Supervisor] Rio startup cleanup incomplete: {error}");
        }
    }

    pub fn new(workspace_path: PathBuf, network: NetworkConfig) -> Result<Self, RuntimeError> {
        #[cfg(windows)]
        let job_handle = unsafe {
            let job = CreateJobObjectW(None, None).map_err(|e| {
                ProcessError::ProcessJobObject(format!("failed to create job object: {e}"))
            })?;

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| {
                let _ = CloseHandle(job);
                ProcessError::ProcessJobObject(format!("failed to configure job object: {e}"))
            })?;

            job
        };

        Ok(Self {
            operation: Mutex::new(()),
            retiring: Mutex::new(false),
            application: None,
            #[cfg(test)]
            before_spawn: Mutex::new(None),
            #[cfg(test)]
            on_stop_contention: Mutex::new(None),
            #[cfg(test)]
            after_stop_admission: Mutex::new(None),
            #[cfg(all(unix, test))]
            before_exec: Mutex::new(None),
            #[cfg(all(unix, test))]
            after_permission: Mutex::new(None),
            #[cfg(all(unix, test))]
            after_permission_sent: Mutex::new(None),
            #[cfg(test)]
            after_spawn: Mutex::new(None),
            rio_process: Arc::new(Mutex::new(None)),
            foreground: Mutex::new(None),
            core_ipc_token: OnceLock::new(),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            integration_dcs_issuer: OnceLock::new(),
            #[cfg(all(windows, feature = "audio-hardware"))]
            integration_rio_path: OnceLock::new(),
            rio_state: Arc::new(Mutex::new(ProcessState::Stopped)),
            managed_capture: OnceLock::new(),
            workspace_path,
            network,
            #[cfg(windows)]
            job_handle,
            #[cfg(unix)]
            process_group: Mutex::new(None),
        })
    }

    #[cfg(all(unix, test))]
    fn assign_to_job(&self, pid: u32) -> Result<(), RuntimeError> {
        let pid_i32 = pid as i32;
        let nix_pid = Pid::from_raw(pid_i32);

        // Best-effort from parent side; child already called setpgid(0,0) in pre_exec.
        // EACCES/ESRCH is expected if child already exec'd — that's fine.
        let _ = setpgid(nix_pid, nix_pid);

        let mut pg = self
            .process_group
            .lock()
            .map_err(|_| ProcessError::ProcessLockPoisoned("process group"))?;
        *pg = Some(UnixGroup {
            id: pid_i32,
            anchor: None,
            signal_attempted: false,
        });

        Ok(())
    }

    pub(crate) fn set_application_admission(
        &mut self,
        admission: crate::application::HeadlessAdmission,
    ) {
        self.application = Some(admission);
    }

    // The caller holds Rio's retirement lock. Hold the application decision
    // through the short operation that can release or publish the child.
    fn with_launch_admission<T>(&self, effect: impl FnOnce() -> T) -> Option<T> {
        match &self.application {
            Some(application) => application.with_ready(effect),
            None => Some(effect()),
        }
    }

    pub fn start_rio(&self) -> Result<(), RuntimeError> {
        let _operation = self.lock_rio_operation()?;
        self.start_rio_locked(None)
    }

    fn lock_rio_operation(&self) -> Result<std::sync::MutexGuard<'_, ()>, ProcessError> {
        self.operation.try_lock().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => ProcessError::RioAlreadyRunning,
            std::sync::TryLockError::Poisoned(_) => {
                ProcessError::ProcessLockPoisoned("Rio operation")
            }
        })
    }

    fn profile_paths() -> Result<kiki_core::paths::AppPaths, ProcessError> {
        kiki_core::paths::AppPaths::resolve().map_err(|source| ProcessError::AppPaths {
            context: None,
            source,
        })
    }

    pub fn rio_preferences(
        &self,
        owner: &ConfigurationOwner,
    ) -> Result<RioPreferences, RuntimeError> {
        Ok(RioPreferences::read(owner)?)
    }

    pub fn start_integration_rio(&self, owner: &ConfigurationOwner) -> Result<(), RuntimeError> {
        let _operation = self.lock_rio_operation()?;
        self.start_integration_rio_locked(&self.rio_preferences(owner)?)
    }

    pub fn apply_rio_preferences(
        &self,
        owner: &ConfigurationOwner,
        next: RioPreferences,
        restart_if_running: bool,
    ) -> Result<RioPreferences, RuntimeError> {
        self.apply_preferences_with(owner, next, restart_if_running, |preferences| {
            self.replace_integration_rio_locked(preferences)
        })
    }

    fn apply_preferences_with(
        &self,
        owner: &ConfigurationOwner,
        next: RioPreferences,
        restart_if_running: bool,
        replace: impl FnOnce(&RioPreferences) -> Result<(), RuntimeError>,
    ) -> Result<RioPreferences, RuntimeError> {
        let _operation = self.lock_rio_operation()?;
        if self.is_retiring() || self.with_launch_admission(|| ()).is_none() {
            return Err(Self::retiring_error());
        }
        let previous = RioPreferences::read(owner)?;
        let next = next.with_default_auth_path();
        let changed = next != previous;
        #[cfg(target_os = "macos")]
        let should_save = changed
            || owner
                .read_rio_preferences()
                .map_err(|_| ProcessError::RioPreferencesUnavailable)?
                .is_none();
        #[cfg(not(target_os = "macos"))]
        let should_save = changed;
        if should_save {
            next.save(owner)?;
        }
        let restart = (changed
            && (next.provider != previous.provider
                || next.provider == rio_voice::RioProvider::OpenAi))
            || (restart_if_running && next.provider == rio_voice::RioProvider::Grok);
        if restart {
            let live = {
                let mut owned = Self::recover_cleanup_lock(&self.rio_process, "rio process");
                match owned.as_mut() {
                    Some(process) => !child_exited(&mut process.child)?,
                    None => false,
                }
            };
            if live {
                replace(&next)?;
            }
        }
        Ok(if changed { next } else { previous })
    }

    pub fn restart_integration_rio(&self, owner: &ConfigurationOwner) -> Result<(), RuntimeError> {
        let _operation = self.lock_rio_operation()?;
        self.replace_integration_rio_locked(&self.rio_preferences(owner)?)
    }

    fn replace_integration_rio_locked(
        &self,
        preferences: &RioPreferences,
    ) -> Result<(), RuntimeError> {
        #[cfg(all(windows, feature = "audio-hardware"))]
        self.require_supervised_integration_rio()?;
        self.stop_owned_child(Instant::now() + STOP_WAIT)?;
        self.start_integration_rio_locked(preferences)
    }

    fn start_integration_rio_locked(
        &self,
        preferences: &RioPreferences,
    ) -> Result<(), RuntimeError> {
        #[cfg(target_os = "macos")]
        {
            self.start_configured_foreground(preferences, true)
        }
        #[cfg(not(target_os = "macos"))]
        {
            #[cfg(all(windows, feature = "audio-hardware"))]
            {
                self.require_supervised_integration_rio()?;
                if self.integration_rio_path.get() == Some(&IntegrationRioPath::Foreground) {
                    return self.start_configured_foreground(preferences, true);
                }
            }
            self.start_rio_locked(Some(preferences))
        }
    }

    fn start_rio_locked(&self, preferences: Option<&RioPreferences>) -> Result<(), RuntimeError> {
        self.admit_rio_start()?;

        let rio_path = self.workspace_path.join("rio");
        #[cfg(windows)]
        let mut cmd = rio_command("node", ["src/managed-entry.cjs"]);
        #[cfg(unix)]
        let mut cmd = rio_command("npm", ["run", "dev"]);
        cmd.current_dir(&rio_path);

        // Determine if running in dev mode
        let is_dev = std::env::var("KIKI_DEV").is_ok();
        let inherit_rio_log = is_dev
            && preferences.is_none()
            && kiki_core::paths::AppPaths::log_directory_override().is_none();
        #[cfg(unix)]
        if inherit_rio_log {
            cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
            log::info!("[Supervisor] Rio stdio: inherited (dev mode)");
        } else {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            log::info!("[Supervisor] Rio stdio: piped with forwarding (prod mode)");
        }

        let app_paths = Self::profile_paths().inspect_err(|_| {
            self.reset_starting_state();
        })?;
        cmd.env("KIKI_DATA_DIR", &app_paths.root);

        // Inject xAI API key from the shared app-data .env (core-managed secrets)
        if let Ok(Some(api_key)) = dotenv::get_env_value(&app_paths.env_file(), "XAI_API_KEY") {
            if !api_key.trim().is_empty() {
                cmd.env("XAI_API_KEY", api_key);
            }
        }

        // Note: xai.model / xai.voice are user preferences in settings.json.

        if let Ok(dev_val) = std::env::var("KIKI_DEV") {
            cmd.env("KIKI_DEV", dev_val);
        }

        // xai.voice / xai.model are preferences in settings.json (rio reads them directly).

        // Inject Core's resolved NetworkConfig snapshot so Rio dials the same
        // host/ports Core bound to, even when the override lives only in the
        // app-data `.env` (which the parent shell does not see). Dial-host
        // rule: `0.0.0.0` rewrites to `127.0.0.1` (wildcard is not dialable);
        // every other bind host (loopback or LAN) passes through so Rio
        // connects to the interface Core is actually listening on.
        //
        // Handshake/env consistency: the handshake-advertised `audio_ws_port`
        // and the injected `CORE_AUDIO_WS_URL` derive from the same snapshot
        // value, so the *port numbers* always agree. Behaviorally they can
        // still differ: if Core's audio listener fails to bind, the handshake
        // omits `audio_ws_port`, but `CORE_AUDIO_WS_URL` is injected
        // unconditionally — Rio will dial a URL whose port never bound and
        // see a connect error. The bind failure surfaces in Core's logs;
        // env absence is not the signal. Future edits must keep both sides
        // reading from the same snapshot so the port values cannot drift.
        inject_core_network_env(&mut cmd, &self.network);

        let voice = preferences.map(|preferences| RioVoiceLaunch::configure(&mut cmd, preferences));
        self.spawn_owned_child(cmd, inherit_rio_log, voice, true, None)
    }

    fn admit_rio_start(&self) -> Result<(), RuntimeError> {
        if self.is_retiring() || self.with_launch_admission(|| ()).is_none() {
            return Err(Self::retiring_error());
        }
        let mut state = self
            .rio_state
            .lock()
            .map_err(|_| ProcessError::ProcessLockPoisoned("Rio state"))?;
        if *state != ProcessState::Stopped {
            return Err(ProcessError::RioAlreadyRunning.into());
        }
        *state = ProcessState::Starting;
        Ok(())
    }

    pub(crate) fn set_core_ipc_token(&self, token: Arc<str>) {
        let _ = self.core_ipc_token.set(token);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn set_integration_dcs_issuer(
        &self,
        issuer: Arc<crate::runtime::dcs_attachment::DcsAttachmentIssuer>,
    ) {
        let _ = self.integration_dcs_issuer.set(issuer);
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    pub(crate) fn select_integration_rio_path(&self, path: IntegrationRioPath) {
        let _ = self.integration_rio_path.set(path);
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    fn require_supervised_integration_rio(&self) -> Result<(), ProcessError> {
        match self.integration_rio_path.get() {
            Some(IntegrationRioPath::Protected) => Err(ProcessError::ProtectedRioConnectOnly),
            Some(IntegrationRioPath::Managed) => Err(ProcessError::ProcessSpawn {
                source: std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Use the managed Rio service controls for this Integration session",
                ),
            }),
            Some(IntegrationRioPath::Foreground) | None => Ok(()),
        }
    }

    pub fn start_general_rio(
        &self,
        preferences: &RioPreferences,
    ) -> Result<RioForegroundHandle, RuntimeError> {
        let _operation = self.lock_rio_operation()?;
        self.start_configured_foreground(preferences, false)?;
        let launch = Self::recover_cleanup_lock(&self.rio_process, "Rio process")
            .as_ref()
            .and_then(|process| process.foreground.clone());
        match launch {
            Some(launch) => Ok(RioForegroundHandle(launch)),
            None => {
                self.stop_owned_child(Instant::now() + STOP_WAIT)?;
                Err(Self::retiring_error())
            }
        }
    }

    fn start_configured_foreground(
        &self,
        preferences: &RioPreferences,
        integration: bool,
    ) -> Result<(), RuntimeError> {
        if !cfg!(any(windows, target_os = "macos")) {
            return Err(ProcessError::ProcessSpawn {
                source: std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "foreground Rio ownership verification is unavailable",
                ),
            }
            .into());
        }
        let app_paths = Self::profile_paths()?;
        let executable = self
            .foreground_executable()
            .map_err(|source| ProcessError::ProcessSpawn { source })?;
        let (grok_key, grok_key_read_failed) = if preferences.provider
            == rio_voice::RioProvider::Grok
        {
            let (stored_key, read_failed) = match std::fs::read_to_string(app_paths.env_file()) {
                Ok(contents) => (
                    dotenv::parse_env_entries(&contents).into_iter().find_map(
                        |entry| match entry {
                            dotenv::EnvEntry::KeyValue { key, value } if key == "XAI_API_KEY" => {
                                Some(value)
                            }
                            _ => None,
                        },
                    ),
                    false,
                ),
                Err(error) => (None, error.kind() != std::io::ErrorKind::NotFound),
            };
            let key = stored_key
                .filter(|key| !key.trim().is_empty())
                .or_else(|| std::env::var("XAI_API_KEY").ok());
            let unreadable = read_failed && key.as_ref().is_none_or(|key| key.trim().is_empty());
            (key, unreadable)
        } else {
            (None, false)
        };
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let core_bound_dcs = integration && self.integration_dcs_issuer.get().is_some();
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let core_bound_dcs = false;
        if core_bound_dcs && self.core_ipc_token.get().is_none() {
            return Err(ProcessError::ProcessSpawn {
                source: std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "Core IPC authentication is unavailable for supervised Rio",
                ),
            }
            .into());
        }
        let mut command = if core_bound_dcs {
            Ok(owned_rio::supervised_dcs_command(
                &executable,
                preferences,
                grok_key.as_deref(),
            ))
        } else if integration {
            owned_rio::dcs_command(
                &executable,
                preferences,
                grok_key.as_deref(),
                self.core_ipc_token.get().map(AsRef::as_ref),
            )
        } else {
            owned_rio::command(&executable, preferences, grok_key.as_deref())
        }
        .map_err(|source| ProcessError::ProcessSpawn { source })?;
        command.env("KIKI_DATA_DIR", &app_paths.root);
        configure_grok_dcs_profile(&mut command, integration, preferences.provider);
        if integration {
            // The existing diagnostic opt-in only applies to definite absence.
            if grok_key_read_failed {
                command.env_remove("KIKI_RIO_OWNED_DCS");
            }
            inject_core_network_env(&mut command, &self.network);
        }
        self.start_foreground_locked(command, Some(preferences.provider), core_bound_dcs)
    }

    fn foreground_executable(&self) -> std::io::Result<PathBuf> {
        let adjacent = Self::foreground_executable_beside(&std::env::current_exe()?);
        let developer = self
            .workspace_path
            .join("kiki-rio")
            .join(FOREGROUND_RIO_BINARY);
        [adjacent, developer]
            .into_iter()
            .find(|path| path.is_file())
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "build or install the standalone Kiki Rio executable",
                )
            })
    }

    pub(crate) fn foreground_executable_beside(app: &std::path::Path) -> PathBuf {
        app.with_file_name(FOREGROUND_RIO_BINARY)
    }

    fn start_foreground_locked(
        &self,
        mut command: Command,
        provider: Option<rio_voice::RioProvider>,
        core_bound_dcs: bool,
    ) -> Result<(), RuntimeError> {
        let prior_child_exited = {
            let mut process = Self::recover_cleanup_lock(&self.rio_process, "rio process");
            match process
                .as_mut()
                .filter(|process| process.foreground.is_some())
            {
                Some(process) => child_exited(&mut process.child)?,
                None => false,
            }
        };
        if prior_child_exited {
            self.stop_owned_child(Instant::now() + STOP_WAIT)?;
        }
        #[cfg(unix)]
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        command.stdin(std::process::Stdio::null());
        self.admit_rio_start()?;
        let launch = ForegroundLaunch::new(provider, core_bound_dcs);
        self.spawn_owned_child(command, false, launch.voice(), false, Some(launch))
    }

    #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn start_voice_test_fixture(&self, command: Command) -> Result<(), RuntimeError> {
        self.start_foreground_locked(command, Some(rio_voice::RioProvider::OpenAi), false)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) async fn connect_integration_foreground_rio(
        &self,
    ) -> std::io::Result<OwnedRioConnection> {
        use std::io;

        let launch = Self::recover_cleanup_lock(&self.foreground, "Rio foreground launch")
            .clone()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "no supervised foreground Rio")
            })?;
        let connection = self
            .connect_foreground_rio(&RioForegroundHandle(launch.clone()))
            .await?;
        match self
            .integration_dcs_issuer
            .get()
            .filter(|_| launch.core_bound_dcs)
        {
            Some(issuer) => {
                let process = Arc::downgrade(&self.rio_process);
                let launch = Arc::downgrade(&launch);
                let voice = connection.socket_addrs()?;
                let ip = self
                    .network
                    .dial_host()
                    .parse::<std::net::Ipv4Addr>()
                    .map_err(io::Error::other)?;
                let control = std::net::SocketAddr::from((ip, self.network.ws_port));
                let state = std::net::SocketAddr::from((ip, self.network.http_port));
                connection
                    .bind_dcs(issuer, move |local, peer, endpoint| {
                        use crate::runtime::dcs_attachment::CoreDcsEndpoint;
                        let core = match endpoint {
                            CoreDcsEndpoint::Control => control,
                            CoreDcsEndpoint::State => state,
                        };
                        if !owned_rio::core_socket_matches_config(local, peer, core) {
                            return false;
                        }
                        let (Some(process), Some(launch)) = (process.upgrade(), launch.upgrade())
                        else {
                            return false;
                        };
                        let mut process = Self::recover_cleanup_lock(&process, "rio process");
                        let Some(child) = process.as_mut().filter(|child| {
                            child
                                .foreground
                                .as_ref()
                                .is_some_and(|current| Arc::ptr_eq(current, &launch))
                        }) else {
                            return false;
                        };
                        #[cfg(windows)]
                        {
                            let process = child.child.process_handle();
                            windows_rio_peer::verify_owned_tcp_tuple(process, local, peer).is_ok()
                                && windows_rio_peer::verify_windows_rio_tuple(
                                    process, voice.0, voice.1,
                                )
                                .is_ok()
                        }
                        #[cfg(target_os = "macos")]
                        {
                            macos_rio_peer::verify_owned_tcp_tuple(&mut child.child, local, peer)
                                .unwrap_or(false)
                                && macos_rio_peer::verify_macos_rio_tuple(
                                    &mut child.child,
                                    voice.0,
                                    voice.1,
                                )
                                .unwrap_or(false)
                        }
                    })
                    .await
            }
            None => Ok(connection),
        }
    }

    pub async fn connect_foreground_rio(
        &self,
        handle: &RioForegroundHandle,
    ) -> std::io::Result<OwnedRioConnection> {
        use std::io;

        let launch = Arc::clone(&handle.0);
        tokio::time::timeout(Duration::from_secs(5), async {
            let address = launch.address().await?;
            use std::{future::Future, task::Poll};
            let mut connect = std::pin::pin!(tokio::net::TcpStream::connect(address));
            let stream = std::future::poll_fn(|cx| {
                launch
                    .while_listening(address, || connect.as_mut().poll(cx))
                    .unwrap_or_else(|error| Poll::Ready(Err(error)))
            })
            .await?;
            loop {
                let verified = self.verify_foreground_connection(&launch, address, &stream)?;
                if verified {
                    return launch.connection(stream);
                }
                // On macOS the peer's accepted descriptor can appear after connect returns.
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "supervised Rio connection timed out",
            )
        })?
    }

    fn verify_foreground_connection(
        &self,
        launch: &Arc<ForegroundLaunch>,
        address: std::net::SocketAddr,
        stream: &tokio::net::TcpStream,
    ) -> std::io::Result<bool> {
        let mut process = Self::recover_cleanup_lock(&self.rio_process, "rio process");
        let active = Self::recover_cleanup_lock(&self.foreground, "Rio foreground launch");
        let owned = process
            .as_mut()
            .filter(|managed| {
                managed
                    .foreground
                    .as_ref()
                    .is_some_and(|owner| Arc::ptr_eq(owner, launch))
                    && active
                        .as_ref()
                        .is_some_and(|owner| Arc::ptr_eq(owner, launch))
            })
            .ok_or_else(owned_rio::retired)?;
        drop(active);
        if child_exited(&mut owned.child).map_err(std::io::Error::other)? {
            launch.retire();
            return Err(owned_rio::retired());
        }
        #[cfg(windows)]
        {
            verify_windows_rio_stream(owned.child.process_handle(), address, stream)?;
            Ok(true)
        }
        #[cfg(target_os = "macos")]
        {
            macos_rio_peer::verify_macos_rio_stream(&mut owned.child, address, stream)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = (address, stream);
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "foreground Rio ownership verification is unavailable",
            ))
        }
    }

    fn is_retiring(&self) -> bool {
        *Self::recover_cleanup_lock(&self.retiring, "Rio retirement")
    }

    fn retiring_error() -> RuntimeError {
        ProcessError::ProcessSpawn {
            source: std::io::Error::other("Rio supervisor is retiring"),
        }
        .into()
    }

    /// Close launch admission permanently for this application runtime.
    /// The lifecycle owner then calls stop to confirm cleanup.
    pub fn begin_retirement(&self) {
        *Self::recover_cleanup_lock(&self.retiring, "Rio retirement") = true;
        self.retire_foreground();
    }

    fn retire_foreground(&self) {
        if let Some(launch) =
            Self::recover_cleanup_lock(&self.foreground, "Rio foreground launch").take()
        {
            launch.retire();
        }
    }

    // The caller holds the operation mutex through setup and any failed-start
    // cleanup. Quit can still close admission while spawn is in progress.
    fn spawn_owned_child(
        &self,
        cmd: Command,
        inherit_rio_log: bool,
        voice: Option<RioVoiceLaunch>,
        #[cfg_attr(unix, allow(unused_variables))] managed_output: bool,
        foreground: Option<Arc<ForegroundLaunch>>,
    ) -> Result<(), RuntimeError> {
        #[cfg(test)]
        if let Some(hook) = self.before_spawn.lock().unwrap().take() {
            hook();
        }
        if self.is_retiring() {
            self.reset_starting_state();
            return Err(Self::retiring_error());
        }

        #[cfg(unix)]
        let spawned = self
            .start_unix_group()
            .and_then(|pgid| self.spawn_before_exec(cmd, pgid));
        #[cfg(windows)]
        let (spawned, foreground_stdout) = if let Some(launch) = &foreground {
            match windows_child::spawn_foreground(&cmd, self.job_handle) {
                Ok((child, stdout, lifetime)) => {
                    launch.set_lifetime(lifetime);
                    (Ok((child, None)), Some(stdout))
                }
                Err(error) => (Err(error), None),
            }
        } else {
            (
                windows_child::spawn(cmd, self.job_handle, managed_output)
                    .map(|child| (child, None)),
                None,
            )
        };
        let (child, gate_error) = spawned.map_err(|source| {
            self.cleanup_failed_managed_start();
            ProcessError::ProcessSpawn { source }
        })?;
        let pid = child.id();
        let mut managed = ManagedProcess::new(child);
        managed.voice = voice;
        managed.foreground = foreground;
        #[cfg(unix)]
        let missing_lifetime = if let Some(launch) = &managed.foreground {
            match managed.child.stdin.take() {
                Some(stdin) => {
                    launch.set_lifetime(stdin);
                    false
                }
                None => true,
            }
        } else {
            false
        };
        *Self::recover_cleanup_lock(&self.rio_process, "rio process") = Some(managed);
        #[cfg(unix)]
        if missing_lifetime {
            self.cleanup_failed_managed_start();
            return Err(ProcessError::ProcessSpawn {
                source: std::io::Error::other("foreground lifetime pipe unavailable"),
            }
            .into());
        }

        let result = self.configure_owned_child(
            pid,
            inherit_rio_log,
            gate_error,
            #[cfg(windows)]
            foreground_stdout,
        );
        if result.is_err() {
            self.cleanup_failed_managed_start();
        }
        result
    }

    #[cfg(unix)]
    fn start_unix_group(&self) -> std::io::Result<i32> {
        // Keep the group leader unreaped so its numeric identity is reserved
        // even if Command::spawn internally reaps an unsuccessful Rio child.
        let anchor = Command::new("/bin/sh")
            .args(["-c", "IFS= read -r unused"])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let id = anchor.id() as i32;
        *Self::recover_cleanup_lock(&self.process_group, "process group") = Some(UnixGroup {
            id,
            anchor: Some(anchor),
            signal_attempted: false,
        });
        Ok(id)
    }

    #[cfg(unix)]
    fn spawn_before_exec(
        &self,
        mut cmd: Command,
        pgid: i32,
    ) -> std::io::Result<(Child, Option<std::io::Error>)> {
        use std::io::{Read, Write};
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixStream;

        let (mut parent, child) = UnixStream::pair()?;
        let parent_fd = parent.as_raw_fd();
        #[cfg(test)]
        let after_permission = self.after_permission.lock().unwrap().take();
        // SAFETY: The post-fork closure uses only async-signal-safe operations
        // on the child's copies of these descriptors, and never takes a lock.
        unsafe {
            cmd.pre_exec(move || {
                nix::libc::close(parent_fd);
                setpgid(Pid::from_raw(0), Pid::from_raw(pgid))
                    .map_err(|error| std::io::Error::from_raw_os_error(error as i32))?;
                child_exec_gate(child.as_raw_fd())?;
                #[cfg(test)]
                if let Some(gate) = &after_permission {
                    child_exec_gate(gate.as_raw_fd())?;
                }
                Ok(())
            });
        }

        // Command::spawn waits for exec's outcome. The calling thread can
        // release the pre-exec gate while that wait runs on a scoped worker.
        std::thread::scope(|scope| {
            let spawn = std::thread::Builder::new()
                .name("rio-spawn".into())
                .spawn_scoped(scope, move || cmd.spawn())?;
            let gate = parent.read_exact(&mut [0]).and_then(|()| {
                #[cfg(test)]
                if let Some(hook) = self.before_exec.lock().unwrap().take() {
                    hook();
                }
                let retiring = Self::recover_cleanup_lock(&self.retiring, "Rio retirement");
                if *retiring {
                    return Err(std::io::Error::from_raw_os_error(nix::libc::ECANCELED));
                }
                self.with_launch_admission(|| parent.write_all(&[1]))
                    .unwrap_or_else(|| Err(std::io::Error::from_raw_os_error(nix::libc::ECANCELED)))
            });
            #[cfg(test)]
            if let Some(hook) = self.after_permission_sent.lock().unwrap().take() {
                hook();
            }
            // A different fork may briefly hold a duplicate endpoint. Shut
            // down this direction at the socket rather than relying on EOF
            // from closing the last descriptor.
            let _ = parent.shutdown(std::net::Shutdown::Write);
            drop(parent);
            let child = spawn
                .join()
                .map_err(|_| std::io::Error::other("Rio spawn worker panicked"))??;
            Ok((child, gate.err()))
        })
    }

    fn configure_owned_child(
        &self,
        pid: u32,
        inherit_rio_log: bool,
        gate_error: Option<std::io::Error>,
        #[cfg(windows)] foreground_stdout: Option<std::io::PipeReader>,
    ) -> Result<(), RuntimeError> {
        if let Some(source) = gate_error {
            return Err(ProcessError::ProcessSpawn { source }.into());
        }

        #[cfg(test)]
        if let Some(hook) = self.after_spawn.lock().unwrap().take() {
            hook();
        }
        if self.is_retiring() {
            return Err(Self::retiring_error());
        }

        let mut process = Self::recover_cleanup_lock(&self.rio_process, "rio process");
        let managed = process.as_mut().expect("spawned Rio child is retained");
        let child = &mut managed.child;
        #[cfg(windows)]
        {
            child
                .confirm_job(self.job_handle)
                .map_err(|error| ProcessError::ProcessJobObject(error.to_string()))?;
            let voice = managed
                .voice
                .clone()
                .filter(|_| managed.foreground.is_none());
            child
                .watch_output(
                    move |line| {
                        if let Some(line) = line {
                            if inherit_rio_log {
                                use std::io::Write;
                                let _ = writeln!(std::io::stdout().lock(), "{line}");
                            } else {
                                log::info!("[Rio] {line}");
                            }
                        }
                    },
                    move |line| {
                        if let Some(voice) = &voice {
                            match line {
                                Some(line) => {
                                    voice.receive(line);
                                }
                                None => voice.stream_closed(),
                            }
                        }
                    },
                )
                .map_err(|source| ProcessError::ProcessThreadSpawn {
                    stream: "managed output",
                    source,
                })?;
            if let (Some(stdout), Some(launch)) = (foreground_stdout, managed.foreground.clone()) {
                watch_foreground_stdout(stdout, launch)?;
            }
        }
        #[cfg(unix)]
        if !inherit_rio_log {
            if let Some(stdout) = child.stdout.take() {
                let voice = managed.voice.clone();
                if let Some(launch) = managed.foreground.clone() {
                    watch_foreground_stdout(stdout, launch)?;
                } else {
                    forward_stream(stdout, "stdout", move |line| match line {
                        Some(line) if !voice.as_ref().is_some_and(|voice| voice.receive(line)) => {
                            log::info!("[Rio] {line}");
                        }
                        None => {
                            if let Some(voice) = &voice {
                                voice.stream_closed();
                            }
                        }
                        Some(_) => {}
                    })?;
                }
            }
            if let Some(stderr) = child.stderr.take() {
                forward_stream(stderr, "stderr", |line| {
                    if let Some(line) = line {
                        log::warn!("[Agent:err] {line}");
                    }
                })?;
            }
        }

        let retiring = Self::recover_cleanup_lock(&self.retiring, "Rio retirement");
        if *retiring {
            return Err(Self::retiring_error());
        }
        self.with_launch_admission(|| -> Result<(), RuntimeError> {
            #[cfg(windows)]
            child.resume().map_err(|error| {
                ProcessError::ProcessJobObject(format!(
                    "failed to resume contained Rio child: {error}"
                ))
            })?;
            if let Some(launch) = &managed.foreground {
                *Self::recover_cleanup_lock(&self.foreground, "Rio foreground launch") =
                    Some(launch.clone());
            }
            self.set_cleanup_state(ProcessState::Running);
            Ok(())
        })
        .ok_or_else(Self::retiring_error)??;
        drop(retiring);
        log::info!("[Supervisor] Started Rio with PID {pid}");
        Ok(())
    }

    pub fn stop_foreground_rio(&self, handle: &RioForegroundHandle) -> Result<(), RuntimeError> {
        let _operation = self.lock_rio_operation()?;
        let current = Self::recover_cleanup_lock(&self.rio_process, "Rio process");
        if !current
            .as_ref()
            .and_then(|process| process.foreground.as_ref())
            .is_some_and(|launch| Arc::ptr_eq(launch, &handle.0))
        {
            return Err(ProcessError::ProcessSpawn {
                source: owned_rio::retired(),
            }
            .into());
        }
        drop(current);
        self.stop_owned_child(Instant::now() + STOP_WAIT)
    }

    pub fn stop_rio(&self) -> Result<(), RuntimeError> {
        self.stop_until(Instant::now() + STOP_WAIT)
    }

    pub(crate) fn stop_until(&self, deadline: Instant) -> Result<(), RuntimeError> {
        #[cfg(unix)]
        if self.is_retiring() {
            // The launch operation may still be waiting for exec. Signal the
            // pinned group without waiting for that operation to return.
            if let Err(error) = self.signal_unix_group(true) {
                log::warn!("[Supervisor] Rio group retirement signal failed: {error}");
            }
        }
        let _operation = loop {
            match self.operation.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(error)) => break error.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    #[cfg(test)]
                    if let Some(hook) = self.on_stop_contention.lock().unwrap().take() {
                        hook();
                    }
                    wait_for_stop(deadline)?;
                }
            }
        };
        #[cfg(test)]
        if let Some(hook) = self.after_stop_admission.lock().unwrap().take() {
            hook();
        }
        self.stop_owned_child(deadline)
    }

    fn stop_owned_child(&self, deadline: Instant) -> Result<(), RuntimeError> {
        self.retire_foreground();
        let mut process = Self::recover_cleanup_lock(&self.rio_process, "rio process");
        let result = match process.as_mut() {
            Some(managed) => {
                self.set_cleanup_state(ProcessState::Stopping);
                if managed.foreground.is_some() {
                    // Give the inherited EOF time to retire Go admission and
                    // cancel provider work before falling back to termination.
                    let grace = (Instant::now() + Duration::from_millis(500)).min(deadline);
                    while !child_exited(&mut managed.child)? && Instant::now() < grace {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                self.terminate_owned_child(&mut managed.child, deadline)
            }
            None => {
                #[cfg(windows)]
                let result = self.stop_job_without_child(deadline);
                #[cfg(unix)]
                let result = self.stop_unix_group_without_child(deadline);
                result
            }
        };
        match result {
            Ok(()) => {
                if process.take().is_some() {
                    log::info!("[Supervisor] Stopped Rio");
                }
                #[cfg(unix)]
                Self::recover_cleanup_lock(&self.process_group, "process group").take();
                self.reset_starting_state();
                Ok(())
            }
            Err(error) => {
                self.set_cleanup_state(ProcessState::Failed(error.to_string()));
                Err(error)
            }
        }
    }

    #[cfg(unix)]
    fn signal_unix_group(&self, anchored_only: bool) -> Result<(), ProcessError> {
        let mut state = Self::recover_cleanup_lock(&self.process_group, "process group");
        let Some(group) = state.as_mut() else {
            return Ok(());
        };
        // Retries may observe the group after the anchor has been reaped.
        // Never send another signal to a numeric ID that could be reused.
        if group.signal_attempted || (anchored_only && group.anchor.is_none()) {
            return Ok(());
        }
        group.signal_attempted = true;
        match killpg(Pid::from_raw(group.id), Signal::SIGKILL) {
            Ok(()) | Err(nix::errno::Errno::ESRCH) => Ok(()),
            Err(error) => Err(ProcessError::ProcessKill {
                source: std::io::Error::from_raw_os_error(error as i32),
            }),
        }
    }

    #[cfg(unix)]
    fn unix_group_exited(&self) -> Result<bool, ProcessError> {
        let mut state = Self::recover_cleanup_lock(&self.process_group, "process group");
        let Some(group) = state.as_mut() else {
            return Ok(true);
        };
        if let Some(anchor) = group.anchor.as_mut() {
            if !child_exited(anchor)? {
                return Ok(false);
            }
            group.anchor = None;
        }
        match killpg(Pid::from_raw(group.id), None) {
            Err(nix::errno::Errno::ESRCH) => Ok(true),
            // macOS can report EPERM while a process group is exiting.
            Ok(()) | Err(nix::errno::Errno::EPERM) => Ok(false),
            Err(error) => Err(ProcessError::ProcessWait {
                source: std::io::Error::from_raw_os_error(error as i32),
            }),
        }
    }

    #[cfg(unix)]
    fn stop_unix_group_without_child(&self, deadline: Instant) -> Result<(), RuntimeError> {
        self.signal_unix_group(false)?;
        while !self.unix_group_exited()? {
            wait_for_stop(deadline)?;
        }
        Ok(())
    }

    fn terminate_owned_child(
        &self,
        child: &mut Child,
        deadline: Instant,
    ) -> Result<(), RuntimeError> {
        #[cfg(unix)]
        let group_stop = self.signal_unix_group(false);
        #[cfg(windows)]
        let contained = child.confirm_job(self.job_handle).is_ok();
        #[cfg(windows)]
        // SAFETY: self owns this live job throughout the operation.
        let group_stop = unsafe { TerminateJobObject(self.job_handle, 1) };

        // A successfully terminated job owns cleanup of a confirmed member.
        // Otherwise retain the direct kill for an unconfirmed child.
        #[cfg(windows)]
        let direct_kill = !contained || group_stop.is_err();
        #[cfg(unix)]
        let direct_kill = true;
        if direct_kill && !child_exited(child)? {
            if let Err(source) = child.kill() {
                if !child_exited(child)? {
                    return Err(ProcessError::ProcessKill { source }.into());
                }
            }
        }
        #[cfg(unix)]
        group_stop?;
        loop {
            let exited = child_exited(child)?;
            #[cfg(unix)]
            let empty = self.unix_group_exited()?;
            #[cfg(windows)]
            let empty = self.job_is_empty()?;
            if exited && empty {
                return Ok(());
            }
            #[cfg(windows)]
            if let Err(ref error) = group_stop {
                if !empty {
                    return Err(ProcessError::ProcessJobObject(format!(
                        "failed to terminate Rio job: {error}"
                    ))
                    .into());
                }
            }
            wait_for_stop(deadline)?;
        }
    }

    #[cfg(windows)]
    fn stop_job_without_child(&self, deadline: Instant) -> Result<(), RuntimeError> {
        if self.job_is_empty()? {
            return Ok(());
        }
        // SAFETY: the supervisor owns this live job and must reconcile any
        // remaining members before another launch.
        let result = unsafe { TerminateJobObject(self.job_handle, 1) };
        while !self.job_is_empty()? {
            if let Err(ref error) = result {
                return Err(ProcessError::ProcessJobObject(format!(
                    "failed to terminate Rio launch job: {error}"
                ))
                .into());
            }
            wait_for_stop(deadline)?;
        }
        Ok(())
    }

    #[cfg(windows)]
    fn job_is_empty(&self) -> Result<bool, RuntimeError> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the job is live and info is writable for the supplied size.
        unsafe {
            QueryInformationJobObject(
                self.job_handle,
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
                None,
            )
        }
        .map_err(|error| {
            ProcessError::ProcessJobObject(format!("failed to query Rio job: {error}"))
        })?;
        Ok(info.ActiveProcesses == 0)
    }

    pub async fn restart_rio(&self) -> Result<(), RuntimeError> {
        self.stop_rio()?;
        sleep(Duration::from_millis(500)).await;
        self.start_rio()
    }

    pub(crate) fn attach_managed_capture(&self, bridge: &Arc<tokio::sync::Mutex<BridgeClient>>) {
        self.managed_capture.get_or_init(|| Arc::downgrade(bridge));
    }

    pub(crate) async fn warm_managed_capture(&self, status: &ProcessStatus) {
        let Some(bridge) = self.managed_capture.get().and_then(Weak::upgrade) else {
            return;
        };
        if status.state != ProcessState::Running {
            bridge.lock().await.select_managed_launch(None);
            return;
        }
        // An unavailable process lock can also produce a snapshot with no voice
        // detail. Keep the current writer until an actual lifecycle change.
        let Some(voice) = &status.rio_voice else {
            return;
        };
        if voice.state == RioVoiceState::ProcessExited {
            bridge.lock().await.select_managed_launch(None);
            return;
        }
        bridge
            .lock()
            .await
            .select_managed_launch(Some(&voice.launch));
        if matches!(
            voice.state,
            RioVoiceState::WaitingForAudio | RioVoiceState::Ready
        ) {
            BridgeClient::connect_in_background(&bridge).await;
        }
    }

    pub fn get_status(&self) -> Vec<ProcessStatus> {
        let mut rio_state = match self.rio_state.lock() {
            Ok(state) => state.clone(),
            Err(_) => ProcessState::Failed("Rio state lock poisoned".to_string()),
        };

        // Cleanup may hold custody while waiting for OS exit. Status readers
        // can still observe the supervisor state without waiting for the child.
        let mut rio_process = self.rio_process.try_lock().ok();
        if rio_state == ProcessState::Running {
            if let Some(managed) = rio_process.as_deref_mut().and_then(Option::as_mut) {
                if let Some(launch) = &managed.foreground {
                    if child_exited(&mut managed.child).unwrap_or(true) {
                        launch.retire();
                        rio_state = ProcessState::Failed("Supervised Rio exited".into());
                    }
                }
            }
        }
        let rio_voice = rio_process
            .as_deref_mut()
            .and_then(Option::as_mut)
            .and_then(|process| {
                if rio_state != ProcessState::Running {
                    return None;
                }
                let mut status = process.voice.as_ref()?.status()?;
                if child_exited(&mut process.child).unwrap_or(true) {
                    status.state = RioVoiceState::ProcessExited;
                } else if status.state == RioVoiceState::Ready
                    && self.managed_capture.get().is_some_and(|bridge| {
                        !bridge.upgrade().is_some_and(|bridge| {
                            bridge
                                .try_lock()
                                .is_ok_and(|bridge| bridge.capture_ready_for(&status.launch))
                        })
                    })
                {
                    status.state = RioVoiceState::WaitingForAudio;
                }
                Some(status)
            });

        vec![ProcessStatus {
            name: "Rio".to_string(),
            state: rio_state,
            pid: rio_process
                .as_ref()
                .and_then(|process| process.as_ref().map(|m| m.child.id())),
            uptime_seconds: rio_process
                .as_ref()
                .and_then(|process| process.as_ref().map(|m| m.started_at.elapsed().as_secs())),
            rio_voice,
        }]
    }

    pub fn stop_all(&self) {
        let _ = self.stop_rio();
    }
}

#[cfg(unix)]
fn child_exec_gate(fd: std::os::fd::RawFd) -> std::io::Result<()> {
    use nix::libc;
    use std::io::Error;

    let ready = 1_u8;
    loop {
        // SAFETY: The child owns fd, and ready is readable for one byte.
        if unsafe { libc::write(fd, (&ready as *const u8).cast(), 1) } == 1 {
            break;
        }
        let error = Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINTR) {
            return Err(error);
        }
    }
    loop {
        let mut permission = 0_u8;
        // SAFETY: The child owns fd, and permission is writable for one byte.
        let count = unsafe { libc::read(fd, (&mut permission as *mut u8).cast(), 1) };
        if count == 1 && permission == 1 {
            return Ok(());
        }
        if count >= 0 {
            return Err(Error::from_raw_os_error(libc::ECANCELED));
        }
        let error = Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINTR) {
            return Err(error);
        }
    }
}

fn rio_command(
    program: impl AsRef<std::ffi::OsStr>,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    command
}

fn watch_foreground_stdout(
    stream: impl std::io::Read + Send + 'static,
    launch: Arc<ForegroundLaunch>,
) -> Result<(), ProcessError> {
    std::thread::Builder::new()
        .name("rio-foreground-stdout".into())
        .spawn(move || {
            use std::io::{BufRead, Read};
            const MAX_LINE: usize = 512;
            let mut reader = std::io::BufReader::new(stream);
            let mut line = Vec::with_capacity(MAX_LINE);
            loop {
                line.clear();
                let count = reader
                    .by_ref()
                    .take((MAX_LINE + 1) as u64)
                    .read_until(b'\n', &mut line);
                if !matches!(count, Ok(1..=MAX_LINE)) || !line.ends_with(b"\n") {
                    break;
                }
                let Ok(line) = std::str::from_utf8(&line) else {
                    break;
                };
                launch.observe_stdout(line.trim_end_matches(['\r', '\n']));
            }
            launch.retire();
        })
        .map_err(|source| ProcessError::ProcessThreadSpawn {
            stream: "foreground stdout",
            source,
        })?;
    Ok(())
}

#[cfg(unix)]
fn forward_stream(
    stream: impl std::io::Read + Send + 'static,
    name: &'static str,
    on_line: impl Fn(Option<&str>) + Send + 'static,
) -> Result<(), ProcessError> {
    std::thread::Builder::new()
        .name(format!("rio-{name}-forwarder"))
        .spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stream)
                .lines()
                .map_while(Result::ok)
            {
                on_line(Some(&line));
            }
            on_line(None);
        })
        .map_err(|source| ProcessError::ProcessThreadSpawn {
            stream: name,
            source,
        })?;
    Ok(())
}

fn child_exited(child: &mut Child) -> Result<bool, ProcessError> {
    #[cfg(unix)]
    let result = child.try_wait().map(|status| status.is_some());
    #[cfg(windows)]
    let result = child.has_exited();
    result.map_err(|source| ProcessError::ProcessWait { source })
}

fn wait_for_stop(deadline: Instant) -> Result<(), ProcessError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(ProcessError::ProcessWait {
            source: std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Rio cleanup deadline elapsed",
            ),
        });
    }
    std::thread::sleep(remaining.min(Duration::from_millis(10)));
    Ok(())
}

fn configure_grok_dcs_profile(
    command: &mut Command,
    integration: bool,
    provider: rio_voice::RioProvider,
) {
    const PROFILE_OPTIONS: &str = "KIKI_RIO_DCS_PROFILE_OPTIONS";
    command.env_remove(PROFILE_OPTIONS);
    if integration && provider == rio_voice::RioProvider::Grok {
        command.env(PROFILE_OPTIONS, "1");
    }
}

/// Inject Core's resolved `NetworkConfig` into a Rio child-process command.
///
/// Rio must dial the exact address Core listens on. The dial target itself
/// comes from `NetworkConfig::dial_host()`, which owns the
/// wildcard-bind → loopback rewrite (`0.0.0.0` is valid to bind but not to
/// dial) and preserves specific LAN IPs unchanged. `CORE_HTTP_URL` (added
/// for issue #138) uses the same helper because `axum::serve` binds via
/// `TcpListener::bind("{host}:{port}")` with no scheme-dependent routing —
/// the HTTP and WS listeners share the same bind/dial semantics.
fn inject_core_network_env(cmd: &mut Command, network: &NetworkConfig) {
    cmd.env("CORE_BIND_ADDR", &network.bind_host);
    let dial_host = network.dial_host();
    cmd.env(
        "CORE_WS_URL",
        format!("ws://{dial_host}:{}", network.ws_port),
    );
    cmd.env(
        "CORE_AUDIO_WS_URL",
        format!("ws://{dial_host}:{}", network.audio_ws_port),
    );
    cmd.env(
        "CORE_HTTP_URL",
        format!("http://{dial_host}:{}", network.http_port),
    );
    cmd.env(
        "RIO_ENABLE_CAPABILITY_STREAM",
        if network.capability_stream_enabled {
            "true"
        } else {
            "false"
        },
    );
}

impl Drop for ProcessManager {
    fn drop(&mut self) {
        let now = Instant::now();
        let deadline = if self.is_retiring() {
            now
        } else {
            now + STOP_WAIT
        };
        self.begin_retirement();
        let _ = self.stop_until(deadline);

        #[cfg(windows)]
        unsafe {
            let _ = CloseHandle(self.job_handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{self, AssertUnwindSafe};
    use std::path::PathBuf;

    #[test]
    fn grok_dcs_profile_opt_in_is_scoped_to_integration() {
        use rio_voice::RioProvider::{Grok, OpenAi};
        const PROFILE: &str = "KIKI_RIO_DCS_PROFILE_OPTIONS";
        const DIAGNOSTICS: &str = "KIKI_RIO_OWNED_DCS";
        for (integration, provider, diagnostics, expected_profile) in [
            (true, Grok, Some("1"), Some("1")),
            (true, Grok, None, Some("1")),
            (true, OpenAi, Some("1"), None),
            (false, Grok, Some("1"), None),
            (false, Grok, None, None),
        ] {
            let mut command = Command::new("fixture");
            command.env(PROFILE, "inherited");
            if let Some(diagnostics) = diagnostics {
                command.env(DIAGNOSTICS, diagnostics);
            }
            configure_grok_dcs_profile(&mut command, integration, provider);
            let env = |name| {
                command
                    .get_envs()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.and_then(std::ffi::OsStr::to_str))
            };
            assert_eq!(env(PROFILE), Some(expected_profile));
            assert_eq!(env(DIAGNOSTICS), diagnostics.map(Some));
        }
    }

    fn test_child_command() -> Command {
        #[cfg(unix)]
        {
            let mut cmd = Command::new("sleep");
            cmd.arg("60");
            cmd
        }
        #[cfg(windows)]
        {
            let mut cmd = Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ]);
            cmd
        }
    }

    fn start_test_child(manager: &ProcessManager) -> Result<(), RuntimeError> {
        start_test_command(manager, test_child_command())
    }

    fn start_test_command(manager: &ProcessManager, cmd: Command) -> Result<(), RuntimeError> {
        let _operation = manager.operation.lock().unwrap();
        manager.set_cleanup_state(ProcessState::Starting);
        manager.spawn_owned_child(cmd, true, None, false, None)
    }

    #[cfg(windows)]
    #[test]
    fn equivalent_openai_path_returns_persisted_spelling_without_write_or_restart() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let owner = ConfigurationOwner::fixture();
        let saved = RioPreferences {
            provider: rio_voice::RioProvider::OpenAi,
            openai_auth_path: Some(PathBuf::from(r"C:\fixture\auth.json")),
        };
        // Compact JSON differs from save() output even for the original spelling.
        let bytes = serde_json::to_vec(&saved).unwrap();
        owner.replace_rio_preferences(&bytes).unwrap();
        start_test_child(&manager).unwrap();
        let alias = RioPreferences {
            openai_auth_path: Some(PathBuf::from(r"C:\fixture\.\auth.json")),
            ..saved
        };
        let result = manager
            .apply_preferences_with(&owner, alias, false, |_| panic!("replaced unchanged child"))
            .unwrap();
        manager.stop_rio().unwrap();
        assert_eq!(owner.read_rio_preferences().unwrap().unwrap(), bytes);
        assert_eq!(serde_json::to_vec(&result).unwrap(), bytes);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apply_persists_matching_inherited_openai_without_replacing_child() {
        use rio_voice::RioProvider;
        const PHASE: &str = "KIKI_TEST_RIO_APPLY_PHASE";
        const PROFILE: &str = "KIKI_TEST_RIO_APPLY_PROFILE";
        const AUTH: &str = "/private/fixture/absent-auth.json";

        let Some(phase) = std::env::var_os(PHASE) else {
            let profile = crate::configuration::test_fixture::storage_test_directory();
            for phase in ["apply", "read"] {
                let mut command = Command::new(std::env::current_exe().unwrap());
                command
                    .args([
                        "--exact",
                        "supervisor::process::tests::apply_persists_matching_inherited_openai_without_replacing_child",
                        "--test-threads=1",
                    ])
                    .env(PHASE, phase)
                    .env(PROFILE, profile.path());
                if phase == "apply" {
                    command
                        .env("RIO_PROVIDER", "openai")
                        .env("RIO_CODEX_AUTH_PATH", AUTH);
                } else {
                    command
                        .env_remove("RIO_PROVIDER")
                        .env_remove("RIO_CODEX_AUTH_PATH");
                }
                let output = command.output().unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stdout)
                );
            }
            return;
        };

        let root = PathBuf::from(std::env::var_os(PROFILE).unwrap());
        let owner = ConfigurationOwner::open(&root).unwrap();
        let expected = RioPreferences {
            provider: RioProvider::OpenAi,
            openai_auth_path: Some(PathBuf::from(AUTH)),
        };
        if phase == "read" {
            assert!(std::env::var_os("RIO_PROVIDER").is_none());
            assert!(std::env::var_os("RIO_CODEX_AUTH_PATH").is_none());
            assert_eq!(RioPreferences::read(&owner).unwrap(), expected);
            return;
        }

        let manager = ProcessManager::new(root, NetworkConfig::default()).unwrap();
        assert!(owner.read_rio_preferences().unwrap().is_none());
        assert_eq!(RioPreferences::read(&owner).unwrap(), expected);
        start_test_child(&manager).unwrap();
        let pid = manager.get_status()[0].pid.unwrap();
        let applied = manager
            .apply_preferences_with(&owner, expected.clone(), false, |_| {
                panic!("replaced child for unchanged effective OpenAI preferences")
            })
            .unwrap();
        assert_eq!(applied, expected);
        assert_eq!(manager.get_status()[0].pid, Some(pid));
        assert!(owner.read_rio_preferences().unwrap().is_some());
        manager.stop_rio().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apply_propagates_preference_read_failure() {
        let profile = crate::configuration::test_fixture::storage_test_directory();
        let root = profile.path();
        let owner = ConfigurationOwner::open(root).unwrap();
        std::fs::create_dir_all(root.join("config/rio-provider.json")).unwrap();
        assert!(owner.read_rio_preferences().is_err());

        let manager = ProcessManager::new(root.into(), NetworkConfig::default()).unwrap();
        let error = manager
            .apply_preferences_with(&owner, RioPreferences::default(), true, |_| {
                panic!("replaced child after preference read failure")
            })
            .unwrap_err();
        assert!(matches!(
            error,
            RuntimeError::Process(ProcessError::RioPreferencesUnavailable)
        ));
        assert!(root.join("config/rio-provider.json").is_dir());
    }

    #[test]
    fn apply_skips_noop_exited_stopped_and_failed_save() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let owner = ConfigurationOwner::fixture();
        let prefs = RioPreferences::read(&owner).unwrap();
        let no_replace = |_: &RioPreferences| -> Result<(), RuntimeError> {
            panic!("unexpected replacement");
        };
        manager
            .apply_preferences_with(&owner, prefs.clone(), true, no_replace)
            .unwrap();
        let stored = owner.read_rio_preferences().unwrap();
        #[cfg(target_os = "macos")]
        assert!(stored.is_some());
        #[cfg(not(target_os = "macos"))]
        assert!(stored.is_none());
        start_test_child(&manager).unwrap();
        manager
            .apply_preferences_with(&owner, prefs.clone(), false, no_replace)
            .unwrap();
        assert_eq!(owner.read_rio_preferences().unwrap(), stored);
        let invalid = RioPreferences {
            openai_auth_path: Some(PathBuf::from("relative")),
            ..prefs.clone()
        };
        assert!(manager
            .apply_preferences_with(&owner, invalid, true, no_replace)
            .is_err());
        manager.stop_rio().unwrap();

        #[cfg(windows)]
        let cmd = rio_command("cmd", ["/C", "exit", "0"]);
        #[cfg(unix)]
        let cmd = rio_command("sh", ["-c", "exit 0"]);
        start_test_command(&manager, cmd).unwrap();
        let deadline = Instant::now() + STOP_WAIT;
        while !child_exited(&mut manager.rio_process.lock().unwrap().as_mut().unwrap().child)
            .unwrap()
        {
            wait_for_stop(deadline).unwrap();
        }
        manager
            .apply_preferences_with(&owner, prefs, true, no_replace)
            .unwrap();
        manager.stop_rio().unwrap();
    }

    #[test]
    fn apply_replaces_live_child_for_grok_only_change() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let owner = ConfigurationOwner::fixture();
        let grok = RioPreferences {
            provider: rio_voice::RioProvider::Grok,
            ..RioPreferences::default()
        }
        .with_default_auth_path();
        let stored = serde_json::to_vec(&grok).unwrap();
        owner.replace_rio_preferences(&stored).unwrap();
        start_test_child(&manager).unwrap();
        let old_pid = manager.get_status()[0].pid.unwrap();
        manager
            .apply_preferences_with(&owner, grok, true, |_| {
                manager.stop_owned_child(Instant::now() + STOP_WAIT)?;
                manager.set_cleanup_state(ProcessState::Starting);
                manager.spawn_owned_child(test_child_command(), true, None, false, None)
            })
            .unwrap();
        assert_ne!(manager.get_status()[0].pid.unwrap(), old_pid);
        assert_eq!(
            owner.read_rio_preferences().unwrap().as_deref(),
            Some(stored.as_slice())
        );
        manager.stop_rio().unwrap();
    }

    #[test]
    fn apply_and_stop_serialize_the_restart_decision() {
        use std::sync::mpsc::channel;
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let owner = ConfigurationOwner::fixture();
        let grok = RioPreferences {
            provider: rio_voice::RioProvider::Grok,
            ..RioPreferences::default()
        }
        .with_default_auth_path();
        RioPreferences {
            provider: rio_voice::RioProvider::OpenAi,
            ..grok.clone()
        }
        .save(&owner)
        .unwrap();
        start_test_child(&manager).unwrap();

        // Stop is issued while Apply holds the operation lock. A provider switch
        // and a confirmed Grok change enter one replacement.
        std::thread::scope(|scope| {
            let (entered, ready) = channel();
            let (stopping, requested) = channel();
            let held = &manager;
            scope.spawn(move || {
                ready.recv_timeout(STOP_WAIT).unwrap();
                *held.on_stop_contention.lock().unwrap() =
                    Some(Box::new(move || stopping.send(()).unwrap()));
                held.stop_rio().unwrap();
            });
            manager
                .apply_preferences_with(&owner, grok.clone(), true, |_| {
                    assert!(manager.operation.try_lock().is_err());
                    entered.send(()).unwrap();
                    requested.recv_timeout(STOP_WAIT).unwrap();
                    manager.stop_owned_child(Instant::now() + STOP_WAIT)?;
                    manager.set_cleanup_state(ProcessState::Starting);
                    manager.spawn_owned_child(test_child_command(), true, None, false, None)
                })
                .unwrap();
        });
        assert_eq!(manager.get_status()[0].pid, None);

        // Stop owns the lock first. Apply follows the existing busy admission
        // policy. An explicit retry after Stop observes the absent child.
        start_test_child(&manager).unwrap();
        std::thread::scope(|scope| {
            let (entered, admitted) = channel();
            let (release, resume) = channel();
            *manager.after_stop_admission.lock().unwrap() = Some(Box::new(move || {
                entered.send(()).unwrap();
                resume.recv_timeout(STOP_WAIT).unwrap();
            }));
            let stop = scope.spawn(|| manager.stop_rio());
            admitted.recv_timeout(STOP_WAIT).unwrap();
            let result = manager.apply_preferences_with(&owner, grok.clone(), true, |_| {
                panic!("restarted during stop")
            });
            release.send(()).unwrap();
            stop.join().unwrap().unwrap();
            assert!(matches!(
                result,
                Err(RuntimeError::Process(ProcessError::RioAlreadyRunning))
            ));
        });
        manager
            .apply_preferences_with(&owner, grok, true, |_| panic!("restarted after stop"))
            .unwrap();
        assert_eq!(manager.get_status()[0].pid, None);
    }

    #[tokio::test]
    async fn rio_voice_status_is_replaced_with_the_owned_child() {
        use rio_voice::RioProvider;

        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut bridge = BridgeClient::new(Arc::new(crate::audio::AudioCapture::new()), None);
        bridge.set_test_connect_url(format!("ws://{}", listener.local_addr().unwrap()));
        let bridge = Arc::new(tokio::sync::Mutex::new(bridge));
        manager.attach_managed_capture(&bridge);
        let fixture = tempfile::tempdir().unwrap();
        let auth_path = fixture.path().join("fixture auth.json");
        std::fs::write(&auth_path, br#"{"tokens":{"access_token":"fixture-only"}}"#).unwrap();
        let mut prior_launch = None;
        for (index, provider) in [RioProvider::Grok, RioProvider::OpenAi, RioProvider::Grok]
            .into_iter()
            .enumerate()
        {
            #[cfg(windows)]
            let mut command = windows_output_fixture_command("voice");
            #[cfg(unix)]
            let mut command = rio_command(
                "sh",
                ["-c", "if [ \"$RIO_PROVIDER\" = openai ]; then [ \"$RIO_CODEX_AUTH_PATH\" = \"$KIKI_TEST_AUTH_PATH\" ] && grep -q fixture-only \"$RIO_CODEX_AUTH_PATH\" || exit 1; else [ -z \"${RIO_CODEX_AUTH_PATH+x}\" ] || exit 1; fi; printf 'KIKI_RIO_VOICE %s %s ready\\n' \"$KIKI_RIO_VOICE_LAUNCH\" \"$RIO_PROVIDER\"; exec sleep 60"],
            );
            command
                .env("KIKI_TEST_AUTH_PATH", &auth_path)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let voice = RioVoiceLaunch::configure(
                &mut command,
                &RioPreferences {
                    provider,
                    openai_auth_path: Some(auth_path.clone()),
                },
            );
            assert_eq!(
                command
                    .get_envs()
                    .find_map(|(key, value)| (key == "RIO_CLOUD_SOURCE").then_some(value))
                    .flatten(),
                Some(std::ffi::OsStr::new("kiki_integration")),
            );
            let launch = voice.status().unwrap().launch;
            assert_ne!(prior_launch.as_deref(), Some(launch.as_str()));
            {
                let _operation = manager.lock_rio_operation().unwrap();
                manager.set_cleanup_state(ProcessState::Starting);
                manager
                    .spawn_owned_child(command, false, Some(voice.clone()), true, None)
                    .unwrap_or_else(|error| {
                        let report = anyhow::Error::new(error);
                        panic!(
                            "Rio fixture launch {} ({provider:?}) failed: {report:#}",
                            index + 1
                        );
                    });
            }
            tokio::time::timeout(STOP_WAIT, async {
                while voice.status().unwrap().state != RioVoiceState::Ready {
                    assert_ne!(voice.status().unwrap().state, RioVoiceState::ProcessExited);
                    voice.state_changed().notified().await;
                }
            })
            .await
            .expect("synthetic Rio readiness marker");
            let status = manager.get_status().remove(0);
            let current = status.rio_voice.as_ref().unwrap();
            assert_eq!(current.launch, launch);
            assert_eq!(current.provider, provider);
            assert_eq!(current.state, RioVoiceState::WaitingForAudio);
            manager.warm_managed_capture(&status).await;
            let connection = bridge.lock().await.take_test_connection_task().unwrap();
            let (socket, _) = tokio::time::timeout(STOP_WAIT, listener.accept())
                .await
                .unwrap()
                .unwrap();
            let _peer = tokio::time::timeout(STOP_WAIT, tokio_tungstenite::accept_async(socket))
                .await
                .unwrap()
                .unwrap();
            tokio::time::timeout(STOP_WAIT, connection)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                manager.get_status()[0].rio_voice.as_ref().unwrap().state,
                RioVoiceState::Ready
            );
            manager.stop_rio().unwrap();
            assert_eq!(manager.get_status()[0].rio_voice, None);
            prior_launch = Some(launch);
        }
    }

    #[test]
    fn quit_before_spawn_fences_acquisition() {
        let manager =
            Arc::new(ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap());
        let (reached, blocked) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        *manager.before_spawn.lock().unwrap() = Some(Box::new(move || {
            reached.send(()).unwrap();
            resume.recv_timeout(STOP_WAIT).unwrap();
        }));
        let launch = {
            let manager = manager.clone();
            std::thread::spawn(move || start_test_child(&manager))
        };
        blocked.recv_timeout(STOP_WAIT).unwrap();
        manager.begin_retirement();
        release.send(()).unwrap();
        assert!(launch.join().unwrap().is_err());
        assert!(manager.get_status()[0].pid.is_none());
        assert!(manager.start_rio().is_err());
    }

    #[test]
    fn quit_after_spawn_retains_child_when_stop_times_out_and_cleans_up_late() {
        let manager =
            Arc::new(ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap());
        let (reached, blocked) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        *manager.after_spawn.lock().unwrap() = Some(Box::new(move || {
            reached.send(()).unwrap();
            resume.recv_timeout(STOP_WAIT).unwrap();
        }));
        let launch = {
            let manager = manager.clone();
            std::thread::spawn(move || start_test_child(&manager))
        };
        blocked.recv_timeout(STOP_WAIT).unwrap();
        let pending = manager.get_status()[0].pid;
        assert_eq!(manager.get_status()[0].state, ProcessState::Starting);
        assert!(pending.is_some());
        manager.begin_retirement();
        assert!(manager.stop_until(Instant::now()).is_err());
        assert_eq!(manager.get_status()[0].pid, pending);
        assert_eq!(manager.get_status()[0].state, ProcessState::Starting);

        release.send(()).unwrap();
        assert!(launch.join().unwrap().is_err());
        let retired = &manager.get_status()[0];
        assert_eq!(retired.state, ProcessState::Stopped);
        assert!(retired.pid.is_none());
        assert!(manager.start_rio().is_err());
    }

    #[test]
    fn quit_during_setup_never_executes_the_spawned_command() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("started");
        let manager =
            Arc::new(ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap());
        let (reached, blocked) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        #[cfg(unix)]
        let gate = &manager.before_exec;
        #[cfg(windows)]
        let gate = &manager.after_spawn;
        *gate.lock().unwrap() = Some(Box::new(move || {
            reached.send(()).unwrap();
            resume.recv_timeout(STOP_WAIT).unwrap();
        }));
        let launch = {
            let marker = marker.clone();
            let manager = manager.clone();
            std::thread::spawn(move || {
                #[cfg(unix)]
                let cmd = rio_command(
                    "/bin/sh",
                    [
                        std::ffi::OsStr::new("-c"),
                        std::ffi::OsStr::new(r#"printf started > "$1""#),
                        std::ffi::OsStr::new("rio-test"),
                        marker.as_os_str(),
                    ],
                );
                #[cfg(windows)]
                let cmd = {
                    let path = marker.to_string_lossy().replace("'", "''");
                    let script = format!("[IO.File]::WriteAllText('{path}', 'started')");
                    rio_command(
                        "powershell",
                        ["-NoProfile", "-NonInteractive", "-Command", &script],
                    )
                };
                start_test_command(&manager, cmd)
            })
        };
        blocked.recv_timeout(STOP_WAIT).unwrap();
        manager.begin_retirement();
        release.send(()).unwrap();
        assert!(launch.join().unwrap().is_err());
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn unix_quit_signals_pending_group_after_permission_before_host_exit() {
        use std::io::{Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};

        const SOCKET: &str = "KIKI_RIO_UNIX_PENDING_EXIT_TEST_SOCKET";
        if let Some(socket) = std::env::var_os(SOCKET).map(PathBuf::from) {
            let manager = Arc::new(
                ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap(),
            );
            *manager.after_permission.lock().unwrap() = Some(UnixStream::connect(&socket).unwrap());
            *manager.after_permission_sent.lock().unwrap() = Some(Box::new(|| loop {
                std::thread::park();
            }));
            let marker = socket.with_extension("started");
            let owner = Arc::clone(&manager);
            std::thread::spawn(move || {
                let mut command = Command::new("/bin/sh");
                command
                    .args(["-c", r#"printf started > "$1""#, "rio-test"])
                    .arg(marker);
                let _ = start_test_command(&owner, command);
            });
            let deadline = Instant::now() + STOP_WAIT;
            while !socket.with_extension("quit").is_file() {
                wait_for_stop(deadline).expect("parent test did not request Quit");
            }
            manager.begin_retirement();
            assert!(manager.stop_until(Instant::now()).is_err());
            // Exit while launch still owns the operation lock.
            std::process::exit(0);
        }

        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("rio.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut host = Command::new(std::env::current_exe().unwrap())
            .arg("unix_quit_signals_pending_group_after_permission_before_host_exit")
            .env(SOCKET, &socket)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + STOP_WAIT;
        let mut child_gate = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    wait_for_stop(deadline).expect("host test did not connect");
                }
                Err(error) => panic!("accept test child gate: {error}"),
            }
        };
        child_gate.set_read_timeout(Some(STOP_WAIT)).unwrap();
        let mut ready = [0];
        child_gate.read_exact(&mut ready).unwrap();
        assert_eq!(ready, [1]);
        std::fs::write(socket.with_extension("quit"), b"").unwrap();
        assert!(host.wait().unwrap().success());

        // This peer outlives the host, so EOF proves the child was stopped
        // while it was still past the real permission gate.
        let closed = child_gate.read(&mut ready);
        if !matches!(closed, Ok(0)) {
            let _ = child_gate.write_all(&[1]);
        }
        assert!(
            matches!(closed, Ok(0)),
            "pending child survived Quit: {closed:?}"
        );
        assert!(!socket.with_extension("started").exists());
    }

    #[cfg(unix)]
    #[test]
    fn shutting_down_gate_cancels_even_with_a_duplicate_endpoint() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::os::unix::net::UnixStream;

        let (mut parent, child) = UnixStream::pair().unwrap();
        let duplicate = parent.try_clone().unwrap();
        let waiting = std::thread::spawn(move || child_exec_gate(child.as_raw_fd()));
        parent.read_exact(&mut [0]).unwrap();
        parent.shutdown(std::net::Shutdown::Write).unwrap();
        let error = waiting.join().unwrap().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(nix::libc::ECANCELED));
        drop(duplicate);
    }

    #[cfg(unix)]
    #[test]
    fn exec_failure_resets_starting_without_publishing_running() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let executable = directory.path().join("npm");
        std::fs::write(&executable, "#!/unavailable-rio-test-interpreter\n").unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let error = start_test_command(&manager, Command::new(executable)).unwrap_err();
        assert!(matches!(
            error,
            RuntimeError::Process(ProcessError::ProcessSpawn { source })
                if source.kind() == std::io::ErrorKind::NotFound
        ));
        assert_eq!(manager.get_status()[0].state, ProcessState::Stopped);
        assert!(manager.get_status()[0].pid.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_terminates_suspended_child_after_parent_exit() {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
            PROCESS_TERMINATE,
        };

        use std::io::{BufRead, BufReader, Write};

        const CHILD: &str = "KIKI_RIO_WINDOWS_EXIT_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let manager =
                ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
            let child = windows_child::spawn(test_child_command(), manager.job_handle, true)
                .expect("create suspended child in job");
            println!("KIKI_PID={}", child.id());
            std::io::stdout().flush().unwrap();
            assert_eq!(std::io::stdin().lines().next().unwrap().unwrap(), "exit");
            // Deliberately bypass destructors and supervisor publication.
            std::process::exit(0);
        }

        let mut host = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "supervisor::process::tests::windows_job_terminates_suspended_child_after_parent_exit", "--nocapture"])
            .env(CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(host.stdout.take().unwrap());
        let (send, ready) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if let Some(pid) = line.strip_prefix("KIKI_PID=") {
                    let _ = send.send(pid.parse::<u32>());
                    break;
                }
            }
        });
        let pid = ready
            .recv_timeout(STOP_WAIT)
            .expect("child was not created")
            .unwrap();
        // SAFETY: the PID is the suspended test child. The test retains the
        // handle to wait and to clean up the child if containment regresses.
        let child = unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid).unwrap();
            OwnedHandle::from_raw_handle(handle.0)
        };
        writeln!(host.stdin.take().unwrap(), "exit").unwrap();
        assert!(host.wait().unwrap().success());
        use std::os::windows::io::AsRawHandle;
        // SAFETY: child is the retained synchronization handle above.
        let stopped = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 5000) };
        if stopped != WAIT_OBJECT_0 {
            // SAFETY: the test owns a termination handle for this child.
            let _ = unsafe { TerminateProcess(HANDLE(child.as_raw_handle()), 1) };
        }
        assert_eq!(stopped, WAIT_OBJECT_0);
    }

    #[cfg(windows)]
    fn windows_output_fixture_command(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "supervisor::process::tests::windows_managed_output_child",
            ])
            .env("KIKI_MANAGED_OUTPUT_FIXTURE", mode);
        command
    }

    #[cfg(windows)]
    #[test]
    fn windows_managed_output_child() {
        use std::io::{Read, Write};
        let Ok(mode) = std::env::var("KIKI_MANAGED_OUTPUT_FIXTURE") else {
            return;
        };
        let connect = |key| {
            let mut pipe = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(std::env::var_os(key).unwrap())
                .unwrap();
            let mut acknowledgement = [0];
            pipe.read_exact(&mut acknowledgement).unwrap();
            assert_eq!(acknowledgement, [1]);
            pipe
        };
        let mut logs = connect("KIKI_MANAGED_RIO_LOG_PIPE");
        let mut status = connect("KIKI_MANAGED_RIO_STATUS_PIPE");
        if mode == "voice" {
            let provider = std::env::var("RIO_PROVIDER").unwrap();
            if provider == "openai" {
                let auth = std::env::var_os("RIO_CODEX_AUTH_PATH").unwrap();
                assert_eq!(Some(auth.clone()), std::env::var_os("KIKI_TEST_AUTH_PATH"));
                let value: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(auth).unwrap()).unwrap();
                assert_eq!(value["tokens"]["access_token"], "fixture-only");
            } else {
                assert!(std::env::var_os("RIO_CODEX_AUTH_PATH").is_none());
            }
            let launch = std::env::var("KIKI_RIO_VOICE_LAUNCH").unwrap();
            writeln!(status, "KIKI_RIO_VOICE {launch} {provider} ready").unwrap();
        } else {
            writeln!(logs, "{}", std::env::var("KIKI_TEST_RIO_LAUNCH").unwrap()).unwrap();
            writeln!(status, "{}", std::env::current_dir().unwrap().display()).unwrap();
        }
        // Wait for host closure or owned-process termination.
        let _ = status.read(&mut [0]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_job_launch_preserves_environment_working_directory_and_output() {
        let directory = tempfile::Builder::new()
            .prefix("kiki Rio launch é ")
            .tempdir()
            .unwrap();
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let mut command = windows_output_fixture_command("output");
        command
            .current_dir(directory.path())
            .env("KIKI_TEST_RIO_LAUNCH", "env é value");
        let mut unrelated = None;
        let mut child = windows_child::spawn_prepared(command, manager.job_handle, true, || {
            unrelated = Some(
                Command::new("cmd")
                    .args(["/D", "/Q"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .spawn()
                    .unwrap(),
            );
        })
        .unwrap();
        let mut unrelated = unrelated.unwrap();
        let (logs, log_lines) = std::sync::mpsc::channel();
        let (status, status_lines) = std::sync::mpsc::channel();
        child
            .watch_output(
                move |line| {
                    let _ = logs.send(line.map(str::to_owned));
                },
                move |line| {
                    let _ = status.send(line.map(str::to_owned));
                },
            )
            .unwrap();
        child.resume().unwrap();
        let stdout = log_lines.recv_timeout(STOP_WAIT).unwrap().unwrap();
        let output_directory = status_lines.recv_timeout(STOP_WAIT).unwrap().unwrap();
        assert_eq!(stdout, "env é value");
        let leaf = directory.path().file_name().unwrap().to_string_lossy();
        assert!(output_directory.ends_with(leaf.as_ref()));

        // A concurrently live child created by this test process must not keep
        // either pipe open after the Job-owned child is stopped.
        let stopped = manager.terminate_owned_child(&mut child, Instant::now() + STOP_WAIT);
        let closed = (
            log_lines.recv_timeout(STOP_WAIT),
            status_lines.recv_timeout(STOP_WAIT),
        );
        let unrelated_alive = unrelated.try_wait().unwrap().is_none();
        let _ = unrelated.kill();
        let _ = unrelated.wait();
        stopped.unwrap();
        assert_eq!(closed.0.unwrap(), None);
        assert_eq!(closed.1.unwrap(), None);
        assert!(unrelated_alive);
    }

    #[test]
    fn repeated_stop_leaves_an_unrelated_child_running() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let mut unrelated = test_child_command().spawn().unwrap();
        let result = (|| {
            start_test_child(&manager)?;
            assert_ne!(manager.get_status()[0].pid, Some(unrelated.id()));
            manager.stop_rio()?;
            manager.stop_rio()?;
            Ok::<_, RuntimeError>(unrelated.try_wait().unwrap().is_none())
        })();
        let _ = unrelated.kill();
        let _ = unrelated.wait();
        assert!(result.unwrap());
        assert_eq!(manager.get_status()[0].state, ProcessState::Stopped);
        assert!(manager.get_status()[0].pid.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn retry_observes_an_unconfirmed_group_without_signalling_it() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        start_test_child(&manager).unwrap();
        let mut unrelated = test_child_command().process_group(0).spawn().unwrap();

        // Model the old numeric group being reused after an uncertain stop.
        manager.signal_unix_group(false).unwrap();
        let deadline = Instant::now() + STOP_WAIT;
        loop {
            let mut state = manager.process_group.lock().unwrap();
            let group = state.as_mut().unwrap();
            if child_exited(group.anchor.as_mut().unwrap()).unwrap() {
                group.anchor = None;
                group.id = unrelated.id() as i32;
                break;
            }
            drop(state);
            wait_for_stop(deadline).unwrap();
        }
        manager.set_cleanup_state(ProcessState::Failed("unconfirmed stop".into()));
        let result = manager.stop_until(Instant::now());
        let retained = manager.rio_process.lock().unwrap().is_some();
        let unrelated_running = unrelated.try_wait().unwrap().is_none();

        let _ = unrelated.kill();
        unrelated.wait().unwrap();
        manager.stop_rio().unwrap();
        assert!(result.is_err());
        assert!(retained);
        assert!(unrelated_running);
        assert!(manager.get_status()[0].pid.is_none());
    }

    #[cfg(windows)]
    fn spawn_long_running_child(manager: &ProcessManager) -> Child {
        let mut child = windows_child::spawn(test_child_command(), manager.job_handle, false)
            .expect("spawn contained test child");
        child.resume().expect("resume contained test child");
        child
    }

    #[cfg(unix)]
    fn spawn_long_running_child() -> Child {
        unsafe {
            Command::new("bash")
                .args(["-c", "sleep 300"])
                .pre_exec(|| {
                    setpgid(Pid::from_raw(0), Pid::from_raw(0)).map_err(std::io::Error::other)?;
                    Ok(())
                })
                .spawn()
                .expect("Failed to spawn bash sleep process")
        }
    }

    fn env_string(cmd: &Command, key: &str) -> Option<String> {
        cmd.get_envs().find_map(|(k, v)| {
            if k == std::ffi::OsStr::new(key) {
                v.map(|val| val.to_string_lossy().into_owned())
            } else {
                None
            }
        })
    }

    #[test]
    fn inject_core_network_env_loopback_bind() {
        let network = NetworkConfig {
            bind_host: "127.0.0.1".to_string(),
            ws_port: 7200,
            http_port: 7201,
            audio_ws_port: 7202,
            capability_stream_enabled: false,
        };
        let mut cmd = Command::new("echo");
        inject_core_network_env(&mut cmd, &network);
        assert_eq!(
            env_string(&cmd, "CORE_BIND_ADDR").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            env_string(&cmd, "CORE_WS_URL").as_deref(),
            Some("ws://127.0.0.1:7200")
        );
        assert_eq!(
            env_string(&cmd, "CORE_AUDIO_WS_URL").as_deref(),
            Some("ws://127.0.0.1:7202")
        );
        assert_eq!(
            env_string(&cmd, "CORE_HTTP_URL").as_deref(),
            Some("http://127.0.0.1:7201")
        );
        assert_eq!(
            env_string(&cmd, "RIO_ENABLE_CAPABILITY_STREAM").as_deref(),
            Some("false")
        );
    }

    #[test]
    fn inject_core_network_env_wildcard_bind_dials_loopback() {
        // Load-bearing: proves we materialize a dial URL, not a bind address.
        // `0.0.0.0` is valid to bind but invalid to dial; Rio is co-located
        // with Core so loopback is always the correct dial target.
        //
        // Ports are chosen distinct (7300/7301/7303) so a cross-field
        // copy-paste bug that emitted `ws_port` for the HTTP URL (or vice
        // versa) would surface as a port mismatch in these assertions.
        let network = NetworkConfig {
            bind_host: "0.0.0.0".to_string(),
            ws_port: 7300,
            http_port: 7301,
            audio_ws_port: 7303,
            capability_stream_enabled: true,
        };
        let mut cmd = Command::new("echo");
        inject_core_network_env(&mut cmd, &network);
        assert_eq!(
            env_string(&cmd, "CORE_BIND_ADDR").as_deref(),
            Some("0.0.0.0")
        );
        assert_eq!(
            env_string(&cmd, "CORE_WS_URL").as_deref(),
            Some("ws://127.0.0.1:7300")
        );
        assert_eq!(
            env_string(&cmd, "CORE_AUDIO_WS_URL").as_deref(),
            Some("ws://127.0.0.1:7303")
        );
        assert_eq!(
            env_string(&cmd, "CORE_HTTP_URL").as_deref(),
            Some("http://127.0.0.1:7301")
        );
        assert_eq!(
            env_string(&cmd, "RIO_ENABLE_CAPABILITY_STREAM").as_deref(),
            Some("true")
        );
    }

    #[test]
    fn inject_core_network_env_lan_bind_dials_lan_ip() {
        // Locks in the LAN pass-through rule: a socket bound to a specific
        // LAN interface only accepts connections arriving on that interface,
        // so Rio must dial the LAN IP — rewriting to loopback would fail.
        // CORE_BIND_ADDR and the dial URLs all use the same LAN address.
        let network = NetworkConfig {
            bind_host: "192.168.1.50".to_string(),
            ws_port: 7300,
            http_port: 7301,
            audio_ws_port: 7303,
            capability_stream_enabled: false,
        };
        let mut cmd = Command::new("echo");
        inject_core_network_env(&mut cmd, &network);
        assert_eq!(
            env_string(&cmd, "CORE_BIND_ADDR").as_deref(),
            Some("192.168.1.50")
        );
        assert_eq!(
            env_string(&cmd, "CORE_WS_URL").as_deref(),
            Some("ws://192.168.1.50:7300")
        );
        assert_eq!(
            env_string(&cmd, "CORE_AUDIO_WS_URL").as_deref(),
            Some("ws://192.168.1.50:7303")
        );
        assert_eq!(
            env_string(&cmd, "CORE_HTTP_URL").as_deref(),
            Some("http://192.168.1.50:7301")
        );
    }

    #[test]
    fn inject_core_network_env_loopback_alias_bind_passes_through() {
        // A loopback alias like 127.0.0.2 must NOT rewrite to 127.0.0.1 —
        // operators who bind to a specific loopback IP expect Rio to dial
        // the same IP.
        let network = NetworkConfig {
            bind_host: "127.0.0.2".to_string(),
            ws_port: 7200,
            http_port: 7201,
            audio_ws_port: 7202,
            capability_stream_enabled: false,
        };
        let mut cmd = Command::new("echo");
        inject_core_network_env(&mut cmd, &network);
        assert_eq!(
            env_string(&cmd, "CORE_WS_URL").as_deref(),
            Some("ws://127.0.0.2:7200")
        );
        assert_eq!(
            env_string(&cmd, "CORE_AUDIO_WS_URL").as_deref(),
            Some("ws://127.0.0.2:7202")
        );
        assert_eq!(
            env_string(&cmd, "CORE_HTTP_URL").as_deref(),
            Some("http://127.0.0.2:7201")
        );
    }

    #[test]
    fn inject_core_network_env_http_custom_port() {
        // Guards against a copy-paste bug that would emit `ws://...:http_port`
        // instead of `http://...:http_port` — matching the port alone (as
        // the LAN / loopback-alias tests do) would not catch a scheme swap.
        let network = NetworkConfig {
            bind_host: "127.0.0.1".to_string(),
            ws_port: 7200,
            http_port: 9101,
            audio_ws_port: 7202,
            capability_stream_enabled: false,
        };
        let mut cmd = Command::new("echo");
        inject_core_network_env(&mut cmd, &network);
        let http_url = env_string(&cmd, "CORE_HTTP_URL")
            .expect("CORE_HTTP_URL must be injected for the custom-port scenario");
        assert!(
            http_url.starts_with("http://"),
            "CORE_HTTP_URL must use the http:// scheme; got {http_url:?}",
        );
        assert_eq!(http_url, "http://127.0.0.1:9101");
    }

    #[test]
    fn test_process_state_enum() {
        let stopped = ProcessState::Stopped;
        let failed = ProcessState::Failed("test error".to_string());

        assert!(matches!(stopped, ProcessState::Stopped));
        assert!(matches!(failed, ProcessState::Failed(_)));
    }

    #[test]
    fn test_process_status_serialization() {
        let status = ProcessStatus {
            name: "test".to_string(),
            state: ProcessState::Running,
            pid: Some(1234),
            uptime_seconds: Some(60),
            rio_voice: None,
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("Running"));
        assert!(json.contains("1234"));
    }

    #[test]
    fn test_process_manager_status_initial() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let status = manager.get_status();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0].name, "Rio");
    }

    #[cfg(unix)]
    #[test]
    fn test_process_manager_creates_on_linux() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default());
        assert!(
            manager.is_ok(),
            "ProcessManager::new() should succeed on Linux"
        );
        let manager = manager.unwrap();
        // Verify the process_group field is initialized to None
        let pg = manager.process_group.lock().unwrap();
        assert!(pg.is_none(), "process_group should be None initially");
    }

    #[cfg(unix)]
    #[test]
    fn test_assign_to_job_linux_sets_process_group() {
        use std::process::Command;

        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();

        let mut child = unsafe {
            Command::new("sleep")
                .arg("60")
                .pre_exec(|| {
                    setpgid(Pid::from_raw(0), Pid::from_raw(0)).map_err(std::io::Error::other)?;
                    Ok(())
                })
                .spawn()
                .expect("Failed to spawn sleep process")
        };
        let pid = child.id();

        let result = manager.assign_to_job(pid);
        assert!(
            result.is_ok(),
            "assign_to_job should succeed on Unix: {:?}",
            result
        );

        let pg = manager.process_group.lock().unwrap();
        assert!(
            pg.is_some(),
            "process_group should be set after assign_to_job"
        );
        let pgid = pg.as_ref().unwrap().id;
        assert_eq!(pgid, pid as i32, "pgid should equal child pid");

        drop(pg);
        let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[test]
    fn test_process_cleanup_kills_group() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        start_test_child(&manager).unwrap();
        let id = manager.process_group.lock().unwrap().as_ref().unwrap().id;
        drop(manager);
        assert_eq!(
            killpg(Pid::from_raw(id), None),
            Err(nix::errno::Errno::ESRCH)
        );
    }

    #[test]
    fn test_cleanup_failed_managed_start_recovers_poisoned_locks() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();

        #[cfg(unix)]
        let pid = {
            let child = spawn_long_running_child();
            let pid = child.id();
            let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                let mut process = manager.rio_process.lock().unwrap();
                *process = Some(ManagedProcess::new(child));
                panic!("poison rio process");
            }));
            pid
        };

        #[cfg(windows)]
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let child = spawn_long_running_child(&manager);
            let mut process = manager.rio_process.lock().unwrap();
            *process = Some(ManagedProcess::new(child));
            panic!("poison rio process");
        }));

        #[cfg(unix)]
        manager
            .assign_to_job(pid)
            .expect("assign_to_job should succeed");

        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut state = manager.rio_state.lock().unwrap();
            *state = ProcessState::Starting;
            panic!("poison rio state");
        }));

        manager.cleanup_failed_managed_start();

        let state = manager
            .rio_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        assert_eq!(state, ProcessState::Stopped);

        let leftover_process = {
            let mut process = manager
                .rio_process
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match process.take() {
                Some(mut managed) => {
                    let _ = managed.child.kill();
                    let _ = managed.child.wait();
                    true
                }
                None => false,
            }
        };
        assert!(
            !leftover_process,
            "cleanup_failed_managed_start should clear managed child even after poison"
        );

        #[cfg(unix)]
        {
            let leftover_process_group = {
                let mut process_group = manager
                    .process_group
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let leftover = process_group.is_some();
                if let Some(group) = process_group.take() {
                    let _ = killpg(Pid::from_raw(group.id), Signal::SIGKILL);
                }
                leftover
            };
            assert!(
                !leftover_process_group,
                "cleanup_failed_managed_start should clear process group even after poison"
            );
        }
    }

    #[test]
    fn test_start_rio_spawn_failure_resets_state_and_status() {
        let missing_workspace =
            std::env::temp_dir().join(format!("kiki-runtime-missing-rio-{}", uuid::Uuid::new_v4()));
        let manager = ProcessManager::new(missing_workspace, NetworkConfig::default()).unwrap();

        let error = manager
            .start_rio()
            .expect_err("missing rio workspace should fail to spawn");
        assert!(matches!(
            error,
            RuntimeError::Process(ProcessError::ProcessSpawn { .. })
        ));

        let status = manager.get_status();
        assert_eq!(status[0].state, ProcessState::Stopped);
        assert!(status[0].pid.is_none());
    }

    #[test]
    fn test_stop_rio_recovers_poisoned_cleanup_locks() {
        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();

        #[cfg(unix)]
        let pid = {
            let child = spawn_long_running_child();
            let pid = child.id();
            let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                let mut process = manager.rio_process.lock().unwrap();
                *process = Some(ManagedProcess::new(child));
                panic!("poison rio process");
            }));
            pid
        };

        #[cfg(windows)]
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let child = spawn_long_running_child(&manager);
            let mut process = manager.rio_process.lock().unwrap();
            *process = Some(ManagedProcess::new(child));
            panic!("poison rio process");
        }));

        #[cfg(unix)]
        manager
            .assign_to_job(pid)
            .expect("assign_to_job should succeed");

        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut state = manager.rio_state.lock().unwrap();
            *state = ProcessState::Running;
            panic!("poison rio state");
        }));

        manager
            .stop_rio()
            .expect("stop_rio should recover poisoned cleanup locks");

        let state = manager
            .rio_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        assert_eq!(state, ProcessState::Stopped);

        let leftover_process = {
            let process = manager
                .rio_process
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            process.is_some()
        };
        assert!(
            !leftover_process,
            "stop_rio should clear managed child even after poison"
        );

        #[cfg(unix)]
        {
            let leftover_process_group = {
                let process_group = manager
                    .process_group
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                process_group.is_some()
            };
            assert!(
                !leftover_process_group,
                "stop_rio should clear process group even after poison"
            );
        }
    }
}
