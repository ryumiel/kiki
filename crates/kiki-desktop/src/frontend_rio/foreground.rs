//! Process ownership for the Frontend's explicitly launched General Rio.

use kiki_core::config_registry::NetworkConfig;
use kiki_desktop_contracts::rio_voice::{RioPreferences, RioProvider};
use kiki_runtime::{
    supervisor::process::{OwnedRioConnection, ProcessManager, RioForegroundHandle},
    ProcessError, RuntimeError,
};
use parking_lot::Mutex;
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const ATTACH_WAIT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub(super) struct GeneralRio {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    sealed: bool,
    supervisor: Option<Arc<ProcessManager>>,
    launch: Option<RioForegroundHandle>,
}

impl GeneralRio {
    fn supervisor(&self) -> io::Result<Arc<ProcessManager>> {
        let mut state = self.state.lock();
        if state.sealed {
            return Err(retiring());
        }
        if let Some(supervisor) = &state.supervisor {
            return Ok(supervisor.clone());
        }
        let executable = std::env::current_exe()?;
        let binary = super::cli::binary_from(&executable)?;
        let workspace = workspace_for(&executable, &binary)?;
        let supervisor = Arc::new(
            ProcessManager::new(workspace, NetworkConfig::default()).map_err(process_error)?,
        );
        state.supervisor = Some(supervisor.clone());
        Ok(supervisor)
    }

    pub(super) async fn start(&self, provider: RioProvider) -> io::Result<OwnedRioConnection> {
        let supervisor = self.supervisor()?;
        let launch = supervisor.clone();
        let preferences = host_preferences(provider);
        let handle = tokio::task::spawn_blocking(move || {
            launch
                .start_general_rio(&preferences)
                .map_err(process_error)
        })
        .await
        .map_err(io::Error::other)??;
        {
            let mut state = self.state.lock();
            if state.sealed {
                return Err(retiring());
            }
            state.launch = Some(handle.clone());
        }

        let error = match self.attach(&supervisor, &handle).await {
            Ok(connection) => return Ok(connection),
            Err(error) => error,
        };
        let cleanup_handle = handle.clone();
        let stop =
            tokio::task::spawn_blocking(move || supervisor.stop_foreground_rio(&cleanup_handle))
                .await
                .map_err(io::Error::other)
                .and_then(|result| result.map_err(process_error));
        match stop {
            Ok(()) => {
                self.clear_launch(&handle);
                Err(error)
            }
            Err(stop_error) => Err(io::Error::other(format!(
                "{error}\n\nGeneral Rio shutdown could not be confirmed: {stop_error}"
            ))),
        }
    }

    pub(super) async fn recover(&self) -> io::Result<OwnedRioConnection> {
        let (supervisor, handle) = {
            let state = self.state.lock();
            if state.sealed {
                return Err(retiring());
            }
            let supervisor = state.supervisor.clone().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Use Run General Rio to start a provider",
                )
            })?;
            let handle = state.launch.clone().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Use Run General Rio to start a provider",
                )
            })?;
            (supervisor, handle)
        };
        self.attach(&supervisor, &handle).await
    }

    async fn attach(
        &self,
        supervisor: &ProcessManager,
        handle: &RioForegroundHandle,
    ) -> io::Result<OwnedRioConnection> {
        let socket = tokio::time::timeout(ATTACH_WAIT, supervisor.connect_foreground_rio(handle))
            .await
            .map_err(|_| {
                io::Error::new(io::ErrorKind::TimedOut, "General Rio did not become ready")
            })??;
        if self.state.lock().sealed {
            return Err(retiring());
        }
        Ok(socket)
    }

    pub(super) fn seal(&self) {
        let mut state = self.state.lock();
        state.sealed = true;
        if let Some(supervisor) = &state.supervisor {
            supervisor.begin_retirement();
        }
    }

    pub(super) fn retire(&self) -> io::Result<()> {
        self.seal();
        let supervisor = self.state.lock().supervisor.clone();
        if let Some(supervisor) = supervisor {
            // Quit owns this sealed supervisor even if the desktop has not
            // received the handle from a concurrent start.
            supervisor.stop_rio().map_err(process_error)?;
            self.state.lock().launch.take();
        }
        Ok(())
    }

    fn clear_launch(&self, handle: &RioForegroundHandle) {
        let mut state = self.state.lock();
        if state
            .launch
            .as_ref()
            .is_some_and(|current| current.same_launch(handle))
        {
            state.launch.take();
        }
    }

    pub(super) fn stop(&self) -> io::Result<()> {
        let (supervisor, handle) = {
            let state = self.state.lock();
            (state.supervisor.clone(), state.launch.clone())
        };
        if let (Some(supervisor), Some(handle)) = (supervisor, handle) {
            supervisor
                .stop_foreground_rio(&handle)
                .map_err(process_error)?;
            self.clear_launch(&handle);
        }
        Ok(())
    }
}

fn workspace_for(executable: &Path, binary: &Path) -> io::Result<PathBuf> {
    let workspace = if executable.parent() == binary.parent() {
        executable.parent()
    } else {
        binary.parent().and_then(Path::parent)
    };
    workspace.map(Path::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Cannot locate the General Rio executable",
        )
    })
}

fn host_preferences(provider: RioProvider) -> RioPreferences {
    let openai_auth_path = (provider == RioProvider::OpenAi)
        .then(|| {
            let home = if cfg!(target_os = "macos") {
                "HOME"
            } else {
                "USERPROFILE"
            };
            openai_auth_path(
                std::env::var_os("RIO_CODEX_AUTH_PATH"),
                std::env::var_os(home),
            )
        })
        .flatten();
    RioPreferences {
        provider,
        openai_auth_path,
    }
}

fn openai_auth_path(explicit: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    explicit
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".codex").join("auth.json"))
        })
}

fn retiring() -> io::Error {
    io::Error::new(
        io::ErrorKind::Interrupted,
        "Frontend is closing General Rio",
    )
}

fn process_error(error: RuntimeError) -> io::Error {
    match error {
        RuntimeError::Process(ProcessError::ProcessSpawn { source }) => source,
        error => io::Error::other(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_host_auth_path_takes_precedence_over_the_host_default() {
        let dir = tempfile::tempdir().unwrap();
        let provided = dir.path().join("personal.json");
        let home = dir.path().as_os_str().to_owned();
        assert_eq!(
            openai_auth_path(Some(provided.as_os_str().to_owned()), Some(home.clone())),
            Some(provided)
        );
        assert_eq!(
            openai_auth_path(Some(OsString::new()), Some(home)),
            Some(dir.path().join(".codex").join("auth.json"))
        );
        assert!(openai_auth_path(None, Some(OsString::from("relative"))).is_none());
    }

    #[test]
    fn retirement_before_first_launch_closes_supervisor_admission() {
        let owner = GeneralRio::default();
        owner.seal();
        assert!(matches!(
            owner.supervisor(),
            Err(error) if error.kind() == io::ErrorKind::Interrupted
        ));
        assert!(owner.retire().is_ok());
        assert!(owner.state.lock().supervisor.is_none());
    }

    #[tokio::test]
    async fn recovery_without_a_launch_does_not_create_a_supervisor() {
        let owner = GeneralRio::default();
        assert!(
            matches!(owner.recover().await, Err(error) if error.kind() == io::ErrorKind::NotFound)
        );
        assert!(owner.state.lock().supervisor.is_none());
        owner.seal();
        assert!(
            matches!(owner.recover().await, Err(error) if error.kind() == io::ErrorKind::Interrupted)
        );
    }

    #[tokio::test]
    #[ignore = "requires a staged Frontend test executable and matching Go sidecar"]
    async fn general_recovery_reuses_the_child_after_device_selection_and_disconnect() {
        use crate::{
            client::{ClientSnapshot, ClientState},
            client_state::SnapshotSource,
            client_transport::{ClientTransport, Command, OWNED_GENERAL_LABEL},
        };

        async fn wait_for_general(worker: &ClientTransport) -> ClientSnapshot {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let status = worker.snapshot();
                    if status.service_ready && status.authorized {
                        return status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("General did not recover: {}", worker.snapshot().recovery))
        }

        let root = PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
        assert!(root.is_absolute() && root.join("frontend-sidecar-fixture").is_file());
        let auth = root.join("missing-fixture-auth.json");
        assert_eq!(
            std::env::var_os("RIO_CODEX_AUTH_PATH"),
            Some(auth.clone().into_os_string())
        );
        assert!(!auth.exists());

        let general = GeneralRio::default();
        let state = ClientState::transport_fixture(OWNED_GENERAL_LABEL.into());
        let mut initial = state.snapshot();
        #[cfg(windows)]
        let native_output = std::env::var_os("KIKI_TEST_GENERAL_NATIVE_OUTPUT").is_some();
        #[cfg(windows)]
        let (input, output) = if native_output {
            use crate::native_media::{available_devices, DeviceMedia};

            let inputs = available_devices(true);
            let outputs = available_devices(false);
            let (input, output) = inputs
                .iter()
                .find_map(|input| {
                    outputs.iter().find_map(|output| {
                        DeviceMedia::ready(input, output)
                            .ok()
                            .map(|_| (input.clone(), output.clone()))
                    })
                })
                .expect("a usable Windows capture configuration and playback device");
            (input, output)
        } else {
            ("owned test input".into(), "owned test output".into())
        };
        #[cfg(target_os = "macos")]
        let (input, output) = ("fixture mic".to_owned(), "fixture speaker".to_owned());
        initial.available_inputs = vec![input.clone()];
        initial.selected_output = Some(output);
        let spawn = |connection, initial| {
            ClientTransport::spawn_owned_general(
                connection,
                Arc::new(SnapshotSource::new(initial)),
                None,
            )
            .unwrap()
        };
        let first = spawn(
            general.start(RioProvider::OpenAi).await.unwrap(),
            initial.clone(),
        );
        wait_for_general(&first).await;
        let (reply, confirmation_available) = tokio::sync::oneshot::channel();
        first
            .send(Command::ConfirmationSetting(
                first.snapshot_source().attachment_epoch(),
                kiki_desktop_contracts::client::ConfirmationOperation::Availability,
                reply,
            ))
            .unwrap();
        assert!(!confirmation_available.await.unwrap().unwrap());

        let supervisor = general.state.lock().supervisor.clone().unwrap();
        let pid = || {
            supervisor
                .get_status()
                .into_iter()
                .find(|status| status.name == "Rio")
                .unwrap()
                .pid
        };
        let child = pid().unwrap();

        let (reply, selected) = tokio::sync::oneshot::channel();
        first
            .send(Command::Select("input".into(), input.clone(), reply))
            .unwrap();
        let selected = selected.await.unwrap().unwrap();
        assert!(!selected.service_ready);
        assert_eq!(selected.selected_input.as_deref(), Some(input.as_str()));
        assert!(first
            .detach_selected(first.snapshot_source().attachment_epoch())
            .unwrap());
        assert!(first.cleanup_complete());

        initial.selected_input = selected.selected_input;
        let recovered = spawn(general.recover().await.unwrap(), initial.clone());
        let status = wait_for_general(&recovered).await;
        assert_eq!(status.selected_input.as_deref(), Some(input.as_str()));
        assert!(!status.operation_active && !status.provider_ready);
        assert_eq!(pid(), Some(child));

        assert!(recovered
            .detach_selected(recovered.snapshot_source().attachment_epoch())
            .unwrap());
        assert!(recovered.cleanup_complete());
        let reconnected = spawn(general.recover().await.unwrap(), initial.clone());
        assert!(!wait_for_general(&reconnected).await.operation_active);
        assert_eq!(pid(), Some(child));

        #[cfg(windows)]
        let reconnected = {
            let reconnected = Arc::new(reconnected);
            state.set_transport_fixture(reconnected.clone());
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let snapshot = state.snapshot();
                    if snapshot.input_ready && snapshot.output_ready {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(super::super::prepare_general_recovery(&state)
                .unwrap()
                .is_none());
            let (observation, fault) = tokio::sync::oneshot::channel();
            reconnected
                .send(Command::FailGeneralPlayback {
                    native: native_output,
                    observed: observation,
                })
                .unwrap();
            fault.await.unwrap().unwrap();
            assert!(state.snapshot().service_ready);
            assert!(!state.snapshot().output_ready);
            assert!(super::super::prepare_general_recovery(&state)
                .unwrap()
                .is_some());
            assert!(reconnected.cleanup_complete());
            let replacement = spawn(general.recover().await.unwrap(), initial);
            assert!(!wait_for_general(&replacement).await.operation_active);
            assert_eq!(pid(), Some(child));
            replacement
        };
        reconnected.stop();
        // Exercise Quit in the gap between OS child custody and the desktop
        // publishing its handle, with the actual supervisor and Go child.
        assert!(general.state.lock().launch.take().is_some());
        assert_eq!(pid(), Some(child));
        general.retire().unwrap();
        assert_eq!(pid(), None);
        assert!(
            matches!(general.recover().await, Err(error) if error.kind() == io::ErrorKind::Interrupted)
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires a staged Frontend test executable and matching Go sidecar"]
    async fn general_worker_uses_owned_sidecar_without_starting_a_provider() {
        use crate::{
            client::{
                dispatch_owned_effect, ClientState, ConversationMode, NativeOwnedEffectRequest,
            },
            client_state::SnapshotSource,
            client_transport::{ClientTransport, OWNED_GENERAL_LABEL},
        };
        use kiki_desktop_contracts::client::NativeOwnedEffectKind;

        let root = PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
        let auth = PathBuf::from(std::env::var_os("RIO_CODEX_AUTH_PATH").unwrap());
        assert!(root.is_absolute() && root.join("frontend-sidecar-fixture").is_file());
        assert_eq!(auth, root.join("missing-fixture-auth.json"));
        assert!(!auth.exists());
        assert!(std::env::var_os("XAI_API_KEY").is_none());
        assert!(!root.join(".env").exists());
        assert!(std::env::current_exe()
            .unwrap()
            .with_file_name("kiki-rio.exe")
            .is_file());

        let general = GeneralRio::default();
        let mut workers: Vec<Arc<ClientTransport>> = Vec::new();
        let mut previous_token: Option<String> = None;
        for provider in [RioProvider::OpenAi, RioProvider::Grok] {
            let state = ClientState::transport_fixture(OWNED_GENERAL_LABEL.into());
            let mut initial = state.snapshot();
            initial.selected_input = Some("owned test input".into());
            initial.selected_output = Some("owned test output".into());
            let snapshot = Arc::new(SnapshotSource::new(initial));
            let connection = general.start(provider).await.unwrap();
            let worker =
                Arc::new(ClientTransport::spawn_owned_general(connection, snapshot, None).unwrap());
            let hello = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let status = worker.snapshot();
                    if status.service_ready
                        && status.authorized
                        && status.input_ready
                        && status.output_ready
                    {
                        break status;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(workers.iter().all(|old| !old.snapshot().service_ready));
            assert_eq!(hello.conversation_mode, Some(ConversationMode::General));
            assert!(!hello.operation_active && !hello.provider_ready);
            if let Some(token) = previous_token.take() {
                let stale = dispatch_owned_effect(
                    NativeOwnedEffectRequest::Begin { token },
                    Some(worker.clone()),
                )
                .await
                .unwrap_err();
                assert_eq!(stale.message, "owned reservation is retired");
            }
            let reserve = |effect| NativeOwnedEffectRequest::Reserve { effect };
            assert!(
                dispatch_owned_effect(reserve(NativeOwnedEffectKind::Start), None)
                    .await
                    .is_err()
            );
            let token =
                dispatch_owned_effect(reserve(NativeOwnedEffectKind::Start), Some(worker.clone()))
                    .await
                    .unwrap()["token"]
                    .as_str()
                    .unwrap()
                    .to_owned();
            let setup = tokio::time::timeout(
                Duration::from_secs(5),
                dispatch_owned_effect(
                    NativeOwnedEffectRequest::Begin { token },
                    Some(worker.clone()),
                ),
            )
            .await
            .unwrap()
            .unwrap_err();
            assert!(
                setup.message.contains("provider_unavailable"),
                "{}",
                setup.message
            );
            let token =
                dispatch_owned_effect(reserve(NativeOwnedEffectKind::Press), Some(worker.clone()))
                    .await
                    .unwrap()["token"]
                    .as_str()
                    .unwrap()
                    .to_owned();
            let (entered, resume) = worker.pause_owned_begin_for_test();
            let pending = tokio::spawn(dispatch_owned_effect(
                NativeOwnedEffectRequest::Begin {
                    token: token.clone(),
                },
                Some(worker.clone()),
            ));
            tokio::task::spawn_blocking(move || entered.recv_timeout(Duration::from_secs(5)))
                .await
                .unwrap()
                .unwrap();
            general.stop().unwrap();
            resume.send(()).unwrap();
            let retired = pending.await.unwrap().unwrap_err();
            assert_eq!(retired.message, "General Rio has stopped");
            assert!(dispatch_owned_effect(
                NativeOwnedEffectRequest::Begin {
                    token: token.clone()
                },
                Some(worker.clone())
            )
            .await
            .is_err());
            assert!(dispatch_owned_effect(
                reserve(NativeOwnedEffectKind::Start),
                Some(worker.clone())
            )
            .await
            .is_err());
            previous_token = Some(token);
            tokio::time::timeout(Duration::from_secs(5), async {
                while worker.snapshot().service_ready {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            workers.push(worker);
        }
        general.retire().unwrap();
        for worker in workers {
            worker.stop();
            assert!(worker.cleanup_complete());
        }
        assert!(!auth.exists());
    }
}
