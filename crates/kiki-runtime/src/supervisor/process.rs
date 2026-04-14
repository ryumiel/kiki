use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kiki_core::config_registry::NetworkConfig;
use kiki_core::dotenv;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::time::sleep;

use crate::RuntimeError;

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE};
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

#[cfg(unix)]
use nix::sys::signal::{killpg, Signal};
#[cfg(unix)]
use nix::unistd::{setpgid, Pid};
#[cfg(unix)]
use std::os::unix::process::CommandExt;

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
}

struct ManagedProcess {
    child: Child,
    started_at: Instant,
}

pub struct ProcessManager {
    rio_process: Arc<Mutex<Option<ManagedProcess>>>,
    rio_state: Arc<Mutex<ProcessState>>,
    workspace_path: PathBuf,
    network: NetworkConfig,
    #[cfg(windows)]
    job_handle: HANDLE,
    #[cfg(unix)]
    process_group: Arc<Mutex<Option<i32>>>,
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

    fn take_managed_process_for_cleanup(&self) -> Option<ManagedProcess> {
        Self::recover_cleanup_lock(&self.rio_process, "rio process").take()
    }

    #[cfg(unix)]
    fn take_process_group(&self) -> Option<i32> {
        Self::recover_cleanup_lock(&self.process_group, "process group").take()
    }

    fn cleanup_failed_start(&self, child: &mut Child) {
        #[cfg(unix)]
        {
            if let Some(pgid) = self.take_process_group() {
                let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        self.reset_starting_state();
    }

    fn cleanup_failed_managed_start(&self) {
        if let Some(mut managed) = self.take_managed_process_for_cleanup() {
            self.cleanup_failed_start(&mut managed.child);
            return;
        }

        #[cfg(unix)]
        {
            if let Some(pgid) = self.take_process_group() {
                let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
            }
        }
        self.reset_starting_state();
    }

    pub fn new(workspace_path: PathBuf, network: NetworkConfig) -> Result<Self, RuntimeError> {
        #[cfg(windows)]
        let job_handle = unsafe {
            let job = CreateJobObjectW(None, None).map_err(|e| {
                RuntimeError::ProcessJobObject(format!("failed to create job object: {e}"))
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
                RuntimeError::ProcessJobObject(format!("failed to configure job object: {e}"))
            })?;

            job
        };

        Ok(Self {
            rio_process: Arc::new(Mutex::new(None)),
            rio_state: Arc::new(Mutex::new(ProcessState::Stopped)),
            workspace_path,
            network,
            #[cfg(windows)]
            job_handle,
            #[cfg(unix)]
            process_group: Arc::new(Mutex::new(None)),
        })
    }

    #[cfg(windows)]
    fn assign_to_job(&self, pid: u32) -> Result<(), RuntimeError> {
        unsafe {
            let process_handle =
                match OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) {
                    Ok(handle) => handle,
                    Err(error) => {
                        if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
                            log::warn!(
                            "[Supervisor] Access denied assigning process {} to job; continuing",
                            pid
                        );
                            return Ok(());
                        }

                        return Err(RuntimeError::ProcessJobObject(format!(
                            "failed to open process {pid}: {error}"
                        )));
                    }
                };

            let assign_result = AssignProcessToJobObject(self.job_handle, process_handle);
            let _ = CloseHandle(process_handle);

            if let Err(error) = assign_result {
                if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
                    log::warn!(
                        "[Supervisor] Access denied assigning process {} to job; continuing",
                        pid
                    );
                    return Ok(());
                }

                return Err(RuntimeError::ProcessJobObject(format!(
                    "failed to assign process to job: {error}"
                )));
            }
        }

        Ok(())
    }

    #[cfg(unix)]
    fn assign_to_job(&self, pid: u32) -> Result<(), RuntimeError> {
        let pid_i32 = pid as i32;
        let nix_pid = Pid::from_raw(pid_i32);

        // Best-effort from parent side; child already called setpgid(0,0) in pre_exec.
        // EACCES/ESRCH is expected if child already exec'd — that's fine.
        let _ = setpgid(nix_pid, nix_pid);

        let mut pg = self
            .process_group
            .lock()
            .map_err(|_| RuntimeError::ProcessLockPoisoned("process group"))?;
        *pg = Some(pid_i32);

        Ok(())
    }

    pub fn start_rio(&self) -> Result<(), RuntimeError> {
        {
            let mut state = self
                .rio_state
                .lock()
                .map_err(|_| RuntimeError::ProcessLockPoisoned("rio state"))?;
            if *state == ProcessState::Running {
                return Err(RuntimeError::RioAlreadyRunning);
            }

            *state = ProcessState::Starting;
        }

        let rio_path = self.workspace_path.join("rio");
        let (program, base_args): (&str, &[&str]) = if cfg!(windows) {
            ("cmd", &["/C", "npm", "run", "dev"])
        } else {
            ("npm", &["run", "dev"])
        };
        let mut cmd = Command::new(program);
        cmd.args(base_args).current_dir(&rio_path);

        // Determine if running in dev mode
        let is_dev = std::env::var("KIKI_DEV").is_ok();
        if is_dev {
            cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
            log::info!("[Supervisor] Rio stdio: inherited (dev mode)");
        } else {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
            log::info!("[Supervisor] Rio stdio: piped with forwarding (prod mode)");
        }

        let app_paths = kiki_core::paths::AppPaths::resolve().map_err(|source| {
            self.reset_starting_state();
            RuntimeError::AppPaths { source }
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

        #[cfg(unix)]
        unsafe {
            cmd.pre_exec(|| {
                setpgid(Pid::from_raw(0), Pid::from_raw(0))
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
                Ok(())
            });
        }

        let mut child = cmd.spawn().map_err(|source| {
            self.reset_starting_state();
            RuntimeError::ProcessSpawn { source }
        })?;

        let pid = child.id();
        if let Err(error) = self.assign_to_job(pid) {
            self.cleanup_failed_start(&mut child);
            return Err(error);
        }

        // Spawn reader threads for piped output (prod mode only)
        if !is_dev {
            if let Some(stdout) = child.stdout.take() {
                std::thread::Builder::new()
                    .name("rio-stdout-forwarder".to_string())
                    .spawn(move || {
                        use std::io::BufRead;
                        let reader = std::io::BufReader::new(stdout);
                        for line in reader.lines().map_while(Result::ok) {
                            log::info!("[Rio] {}", line);
                        }
                    })
                    .map_err(|source| RuntimeError::ProcessThreadSpawn {
                        stream: "stdout",
                        source,
                    })
                    .inspect_err(|_| self.cleanup_failed_start(&mut child))?;
            }
            if let Some(stderr) = child.stderr.take() {
                std::thread::Builder::new()
                    .name("rio-stderr-forwarder".to_string())
                    .spawn(move || {
                        use std::io::BufRead;
                        let reader = std::io::BufReader::new(stderr);
                        for line in reader.lines().map_while(Result::ok) {
                            log::warn!("[Agent:err] {}", line);
                        }
                    })
                    .map_err(|source| RuntimeError::ProcessThreadSpawn {
                        stream: "stderr",
                        source,
                    })
                    .inspect_err(|_| self.cleanup_failed_start(&mut child))?;
            }
        }

        {
            let mut process = match self.rio_process.lock() {
                Ok(process) => process,
                Err(_) => {
                    self.cleanup_failed_start(&mut child);
                    return Err(RuntimeError::ProcessLockPoisoned("rio process"));
                }
            };
            *process = Some(ManagedProcess {
                child,
                started_at: Instant::now(),
            });
        }

        {
            let mut state = self.rio_state.lock().map_err(|_| {
                self.cleanup_failed_managed_start();
                RuntimeError::ProcessLockPoisoned("rio state")
            })?;
            *state = ProcessState::Running;
        }

        log::info!(
            "[Supervisor] Started rio with PID {} (assigned to job)",
            pid
        );
        Ok(())
    }

    pub fn stop_rio(&self) -> Result<(), RuntimeError> {
        if let Some(mut managed) = self.take_managed_process_for_cleanup() {
            self.set_cleanup_state(ProcessState::Stopping);

            #[cfg(unix)]
            {
                if let Some(pgid) = self.take_process_group() {
                    let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
                }
            }

            managed
                .child
                .kill()
                .map_err(|source| RuntimeError::ProcessKill { source })?;
            managed
                .child
                .wait()
                .map_err(|source| RuntimeError::ProcessWait { source })?;

            self.set_cleanup_state(ProcessState::Stopped);
            log::info!("[Supervisor] Stopped rio");
        }

        Ok(())
    }

    pub async fn restart_rio(&self) -> Result<(), RuntimeError> {
        self.stop_rio()?;
        sleep(Duration::from_millis(500)).await;
        self.start_rio()
    }

    pub fn get_status(&self) -> Vec<ProcessStatus> {
        let rio_state = match self.rio_state.lock() {
            Ok(state) => state.clone(),
            Err(_) => ProcessState::Failed("Rio state lock poisoned".to_string()),
        };

        let rio_process = self.rio_process.lock().ok();

        vec![ProcessStatus {
            name: "Rio".to_string(),
            state: rio_state,
            pid: rio_process
                .as_ref()
                .and_then(|process| process.as_ref().map(|m| m.child.id())),
            uptime_seconds: rio_process
                .as_ref()
                .and_then(|process| process.as_ref().map(|m| m.started_at.elapsed().as_secs())),
        }]
    }

    pub fn stop_all(&self) {
        let _ = self.stop_rio();
    }
}

/// Inject Core's resolved `NetworkConfig` into a Rio child-process command.
///
/// The dial-host rule below exists because `network.bind_host` is a bind
/// address, not a dial target. `0.0.0.0` is a listen wildcard — it is never
/// a valid destination for a TCP connect — so it must be translated to
/// loopback. Every other value (`127.*` loopback or a specific LAN IP) is
/// passed through as-is: a socket bound to `192.168.1.50:7200` will only
/// accept connections arriving on that interface, so rewriting to
/// `127.0.0.1` would make Rio fail to connect to a Core that is listening
/// only on the LAN interface.
///
/// The same dial-host rule governs `CORE_HTTP_URL` (added for issue #138)
/// because `axum::serve` binds via `TcpListener::bind("{host}:{port}")` with
/// no scheme-dependent routing — the HTTP and WS listeners share the same
/// bind/dial semantics.
///
/// IPv4-literal invariant: the string comparison `bind_host == "0.0.0.0"` is
/// only safe because `parse_bind_host` rejects IPv6 literals and hostnames
/// upstream (see `NetworkConfig::from_env`). A future widening of
/// `core.bind-addr` to accept IPv6 or hostnames must revisit this rewrite to
/// preserve the invariant — otherwise `::` (the IPv6 wildcard) would fall
/// through unrewritten and Rio would dial an unbound address.
fn inject_core_network_env(cmd: &mut Command, network: &NetworkConfig) {
    cmd.env("CORE_BIND_ADDR", &network.bind_host);
    let dial_host: &str = if network.bind_host == "0.0.0.0" {
        "127.0.0.1"
    } else {
        network.bind_host.as_str()
    };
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
        self.stop_all();

        #[cfg(windows)]
        unsafe {
            let _ = CloseHandle(self.job_handle);
        }

        #[cfg(unix)]
        {
            if let Some(pgid) = self.take_process_group() {
                let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{self, AssertUnwindSafe};
    use std::path::PathBuf;

    #[cfg(windows)]
    fn spawn_long_running_child() -> Child {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 300",
            ])
            .spawn()
            .expect("Failed to spawn PowerShell sleep process")
    }

    #[cfg(unix)]
    fn spawn_long_running_child() -> Child {
        unsafe {
            Command::new("bash")
                .args(["-c", "sleep 300"])
                .pre_exec(|| {
                    setpgid(Pid::from_raw(0), Pid::from_raw(0))
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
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

        let child = unsafe {
            Command::new("sleep")
                .arg("60")
                .pre_exec(|| {
                    setpgid(Pid::from_raw(0), Pid::from_raw(0))
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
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
        let pgid = pg.unwrap();
        assert_eq!(pgid, pid as i32, "pgid should equal child pid");

        drop(pg);
        let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
    }

    #[cfg(unix)]
    #[test]
    fn test_process_cleanup_kills_group() {
        use std::process::Command;

        let mut child = unsafe {
            Command::new("bash")
                .args(["-c", "sleep 300 & sleep 300 & wait"])
                .pre_exec(|| {
                    setpgid(Pid::from_raw(0), Pid::from_raw(0))
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
                    Ok(())
                })
                .spawn()
                .expect("Failed to spawn bash process")
        };
        let pid = child.id();

        let manager = ProcessManager::new(PathBuf::from("."), NetworkConfig::default()).unwrap();
        let _ = manager.assign_to_job(pid);

        {
            let pg = manager.process_group.lock().unwrap();
            assert!(pg.is_some(), "process_group should be set");
        }

        std::thread::sleep(std::time::Duration::from_millis(100));

        let pgid = {
            let pg = manager.process_group.lock().unwrap();
            pg.unwrap()
        };

        drop(manager);

        // Reap the direct child to avoid zombie; SIGKILL was sent by Drop
        let _ = child.wait();

        // /proc/<pid>/status won't exist if process is fully reaped
        let proc_path = format!("/proc/{}/status", pgid);
        assert!(
            !std::path::Path::new(&proc_path).exists(),
            "Process group leader {} should be dead after Drop",
            pgid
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
                *process = Some(ManagedProcess {
                    child,
                    started_at: Instant::now(),
                });
                panic!("poison rio process");
            }));
            pid
        };

        #[cfg(windows)]
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let child = spawn_long_running_child();
            let mut process = manager.rio_process.lock().unwrap();
            *process = Some(ManagedProcess {
                child,
                started_at: Instant::now(),
            });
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
                if let Some(pgid) = process_group.take() {
                    let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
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
        assert!(matches!(error, RuntimeError::ProcessSpawn { .. }));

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
                *process = Some(ManagedProcess {
                    child,
                    started_at: Instant::now(),
                });
                panic!("poison rio process");
            }));
            pid
        };

        #[cfg(windows)]
        let _ = panic::catch_unwind(AssertUnwindSafe(|| {
            let child = spawn_long_running_child();
            let mut process = manager.rio_process.lock().unwrap();
            *process = Some(ManagedProcess {
                child,
                started_at: Instant::now(),
            });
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
