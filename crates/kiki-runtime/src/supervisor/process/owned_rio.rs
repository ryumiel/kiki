use std::{io, net::SocketAddr, path::Path, process::Command, sync::Arc};
use tokio::{net::TcpStream, sync::watch};

use super::rio_voice::{provider_name, RioPreferences, RioProvider, RioVoiceLaunch};

pub(super) fn command(
    executable: &Path,
    preferences: &RioPreferences,
    grok_key: Option<&str>,
) -> io::Result<Command> {
    let mut command = provider_command(executable, preferences, grok_key);
    command.arg("--frontend-supervised");
    Ok(command)
}

pub(super) fn dcs_command(
    executable: &Path,
    preferences: &RioPreferences,
    grok_key: Option<&str>,
    ipc_token: Option<&str>,
) -> io::Result<Command> {
    let token = ipc_token
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Core IPC authorization is unavailable",
            )
        })?;
    let mut command = provider_command(executable, preferences, grok_key);
    command
        .arg("--connect-core")
        .env("KIKI_IPC_TOKEN", token)
        .env("KIKI_RIO_OWNED_DCS", "1");
    Ok(command)
}

pub(super) fn supervised_dcs_command(
    executable: &Path,
    preferences: &RioPreferences,
    grok_key: Option<&str>,
) -> Command {
    let mut command = provider_command(executable, preferences, grok_key);
    command
        .arg("--integration-supervised-dcs")
        .env("KIKI_RIO_OWNED_DCS", "1");
    command
}

fn provider_command(
    executable: &Path,
    preferences: &RioPreferences,
    grok_key: Option<&str>,
) -> Command {
    let mut command = Command::new(executable);
    command
        .args([
            "-listen",
            "127.0.0.1:0",
            "-provider",
            provider_name(preferences.provider),
        ])
        .env_remove("XAI_API_KEY")
        .env_remove("RIO_CODEX_AUTH_PATH")
        .env_remove("KIKI_IPC_TOKEN")
        .env_remove("KIKI_RIO_OWNED_DCS");
    match preferences.provider {
        RioProvider::OpenAi => {
            if let Some(path) = &preferences.openai_auth_path {
                command.env("RIO_CODEX_AUTH_PATH", path);
            }
        }
        RioProvider::Grok => {
            if let Some(key) = grok_key {
                command.env("XAI_API_KEY", key);
            }
        }
    }
    command
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
enum Endpoint {
    Starting,
    Listening(SocketAddr),
    Retired,
}

pub(super) fn parse_listener(line: &str) -> Option<SocketAddr> {
    line.strip_prefix("Kiki Rio v3 listening on ")?
        .parse::<SocketAddr>()
        .ok()
        .filter(|address| address.ip().is_loopback() && address.port() != 0)
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(super) fn core_socket_matches_config(
    local: SocketAddr,
    peer: SocketAddr,
    configured: SocketAddr,
) -> bool {
    let (SocketAddr::V4(local), SocketAddr::V4(peer), SocketAddr::V4(configured)) =
        (local, peer, configured)
    else {
        return false;
    };
    let ip = configured.ip();
    local == configured
        && configured.port() != 0
        && peer.port() != 0
        && peer.port() != configured.port()
        && !ip.is_unspecified()
        && !ip.is_broadcast()
        && !ip.is_multicast()
        && (peer.ip() == ip || (ip.is_loopback() && peer.ip().is_loopback()))
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[test]
fn supervised_core_tuple_requires_same_local_ipv4_and_configured_port() {
    let local = "192.0.2.3:7201".parse().unwrap();
    assert!(core_socket_matches_config(
        local,
        "192.0.2.3:52341".parse().unwrap(),
        local
    ));
    assert!(!core_socket_matches_config(
        local,
        "192.0.2.4:52341".parse().unwrap(),
        local
    ));
    assert!(!core_socket_matches_config(local, local, local));
    assert!(!core_socket_matches_config(
        local,
        "192.0.2.3:52341".parse().unwrap(),
        "192.0.2.3:7202".parse().unwrap()
    ));
    assert!(core_socket_matches_config(
        "127.0.0.2:7201".parse().unwrap(),
        "127.0.0.1:52341".parse().unwrap(),
        "127.0.0.2:7201".parse().unwrap()
    ));
}

pub(super) struct ForegroundLaunch {
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) core_bound_dcs: bool,
    endpoint: watch::Sender<Endpoint>,
    instance: String,
    voice: Option<RioVoiceLaunch>,
    lifetime: std::sync::Mutex<(bool, Option<Box<dyn Send>>)>,
    active: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for ForegroundLaunch {
    fn drop(&mut self) {
        self.retire();
    }
}

impl ForegroundLaunch {
    pub(super) fn new(provider: Option<RioProvider>, core_bound_dcs: bool) -> Arc<Self> {
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let _ = core_bound_dcs;
        let instance = uuid::Uuid::new_v4().simple().to_string();
        Arc::new(Self {
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            core_bound_dcs,
            endpoint: watch::Sender::new(Endpoint::Starting),
            voice: provider.map(|provider| RioVoiceLaunch::new(instance.clone(), provider)),
            instance,
            lifetime: std::sync::Mutex::new((false, None)),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        })
    }

    pub(super) fn voice(&self) -> Option<RioVoiceLaunch> {
        self.voice.clone()
    }

    #[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) fn endpoint_observation(&self) -> String {
        format!("{:?}", *self.endpoint.borrow())
    }

    pub(super) fn observe_stdout(&self, line: &str) {
        if let Some(address) = parse_listener(line) {
            self.endpoint.send_if_modified(|endpoint| match *endpoint {
                Endpoint::Starting => {
                    *endpoint = Endpoint::Listening(address);
                    true
                }
                Endpoint::Listening(current) if current != address => {
                    self.active
                        .store(false, std::sync::atomic::Ordering::Release);
                    *endpoint = Endpoint::Retired;
                    true
                }
                _ => false,
            });
        }
    }

    pub(super) fn set_lifetime(&self, writer: impl Send + 'static) {
        let mut lifetime = self.lifetime.lock().unwrap_or_else(|e| e.into_inner());
        if !lifetime.0 {
            lifetime.1 = Some(Box::new(writer));
        }
    }

    pub(super) fn retire(&self) {
        let mut lifetime = self.lifetime.lock().unwrap_or_else(|e| e.into_inner());
        lifetime.0 = true;
        self.endpoint.send_modify(|endpoint| {
            self.active
                .store(false, std::sync::atomic::Ordering::Release);
            *endpoint = Endpoint::Retired;
        });
        lifetime.1.take();
    }

    pub(super) async fn address(&self) -> io::Result<SocketAddr> {
        let mut endpoint = self.endpoint.subscribe();
        let current = *endpoint
            .wait_for(|endpoint| *endpoint != Endpoint::Starting)
            .await
            .map_err(|_| retired())?;
        match current {
            Endpoint::Listening(address) => Ok(address),
            _ => Err(retired()),
        }
    }

    pub(super) fn connection(&self, stream: TcpStream) -> io::Result<OwnedRioConnection> {
        let retirement = RioLaunchRetirement {
            endpoint: self.endpoint.subscribe(),
            active: self.active.clone(),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            dcs_lease: None,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            dcs_voice: None,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            voice: self.voice(),
        };
        retirement.while_active(|| Ok(()))?;
        Ok(OwnedRioConnection {
            stream,
            instance: self.instance.clone(),
            retirement,
        })
    }

    pub(super) fn while_listening<T>(
        &self,
        address: SocketAddr,
        effect: impl FnOnce() -> T,
    ) -> io::Result<T> {
        let endpoint = self.endpoint.borrow();
        if *endpoint == Endpoint::Listening(address) {
            Ok(effect())
        } else {
            Err(retired())
        }
    }
}

/// An already connected socket verified against the current supervisor child.
pub struct OwnedRioConnection {
    stream: TcpStream,
    instance: String,
    retirement: RioLaunchRetirement,
}

impl OwnedRioConnection {
    pub fn into_parts(self) -> (TcpStream, String, RioLaunchRetirement) {
        (self.stream, self.instance, self.retirement)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) fn socket_addrs(&self) -> io::Result<(SocketAddr, SocketAddr)> {
        Ok((self.stream.local_addr()?, self.stream.peer_addr()?))
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) async fn bind_dcs(
        mut self,
        issuer: &crate::runtime::dcs_attachment::DcsAttachmentIssuer,
        verify_peer: impl Fn(SocketAddr, SocketAddr, crate::runtime::dcs_attachment::CoreDcsEndpoint) -> bool
            + Send
            + Sync
            + 'static,
    ) -> io::Result<Self> {
        let lease = issuer.issue(self.retirement.clone(), verify_peer)?;
        let preface = format!("{}\n", lease.token());
        tokio::time::timeout(std::time::Duration::from_secs(1), async {
            let mut remaining = preface.as_bytes();
            while !remaining.is_empty() {
                self.stream.writable().await?;
                match self
                    .retirement
                    .while_active(|| self.stream.try_write(remaining))
                {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(count) => remaining = &remaining[count..],
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                    Err(error) => return Err(error),
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        self.retirement.dcs_voice = Some(lease.weak_grant());
        self.retirement.dcs_lease = Some(lease);
        Ok(self)
    }
}

/// Launch-scoped admission for the verified socket and its received results.
pub struct RioLaunchRetirement {
    endpoint: watch::Receiver<Endpoint>,
    active: Arc<std::sync::atomic::AtomicBool>,
    // Only the stream owner holds the lease. Watches used by capture and
    // playback cannot keep the attachment authorized after socket teardown.
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    dcs_lease: Option<crate::runtime::dcs_attachment::DcsAttachmentLease>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    dcs_voice: Option<std::sync::Weak<crate::runtime::dcs_attachment::DcsAttachmentGrant>>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    voice: Option<RioVoiceLaunch>,
}

impl Clone for RioLaunchRetirement {
    fn clone(&self) -> Self {
        Self {
            endpoint: self.endpoint.clone(),
            active: self.active.clone(),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            dcs_lease: None,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            dcs_voice: self.dcs_voice.clone(),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            voice: self.voice.clone(),
        }
    }
}

impl RioLaunchRetirement {
    pub fn active_signal(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.active.clone()
    }

    pub async fn retired(&mut self) {
        let _ = self
            .endpoint
            .wait_for(|endpoint| *endpoint == Endpoint::Retired)
            .await;
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn publish_voice_state(&self, update: super::VoiceStatusUpdate) -> io::Result<()> {
        self.while_active(|| {
            if let Some(voice) = &self.voice {
                voice.publish(update);
            }
            Ok(())
        })
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn publish_dcs_voice_message(
        &self,
        message: &serde_json::Value,
        operation: Option<&str>,
    ) -> io::Result<()> {
        if let Some(grant) = self.dcs_voice.as_ref().and_then(std::sync::Weak::upgrade) {
            grant.report_voice_message(message, operation)?;
        }
        Ok(())
    }

    /// Linearize a nonblocking I/O or state publication with launch retirement.
    /// The effect must not wait for or initiate retirement of this launch.
    pub fn while_active<T>(&self, effect: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        let endpoint = self.endpoint.borrow();
        if *endpoint != Endpoint::Retired {
            effect()
        } else {
            Err(retired())
        }
    }
}

pub(super) fn retired() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "supervised Rio launch has retired",
    )
}

#[cfg(test)]
#[tokio::test]
async fn retirement_fences_a_previously_read_address() {
    let launch = ForegroundLaunch::new(None, false);
    launch.observe_stdout("Kiki Rio v3 listening on 127.0.0.1:7202");
    let address = launch.address().await.unwrap();
    assert!(launch.while_listening(address, || ()).is_ok());
    launch.retire();
    launch.observe_stdout("Kiki Rio v3 listening on 127.0.0.1:7202");
    assert_eq!(
        launch
            .while_listening(address, || panic!("retired launch dialed"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected
    );
}

#[cfg(test)]
#[test]
fn general_command_selects_provider_and_its_credentials() {
    for provider in [RioProvider::OpenAi, RioProvider::Grok] {
        let preferences = RioPreferences {
            provider,
            openai_auth_path: Some("fixture-auth.json".into()),
        };
        let cmd = command(Path::new("fixture-rio"), &preferences, Some("fixture-grok")).unwrap();
        let args = cmd
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            [
                "-listen",
                "127.0.0.1:0",
                "-provider",
                provider_name(provider),
                "--frontend-supervised"
            ]
        );
        let env = |key| {
            cmd.get_envs()
                .find(|(name, _)| *name == std::ffi::OsStr::new(key))
                .unwrap()
                .1
        };
        assert_eq!(env("XAI_API_KEY").is_some(), provider == RioProvider::Grok);
        assert_eq!(
            env("RIO_CODEX_AUTH_PATH").is_some(),
            provider == RioProvider::OpenAi
        );
        assert!(env("KIKI_IPC_TOKEN").is_none());
        assert!(env("KIKI_RIO_OWNED_DCS").is_none());
    }
}

#[cfg(test)]
#[tokio::test]
async fn retired_verified_connection_rejects_old_effect() {
    let launch = ForegroundLaunch::new(Some(RioProvider::OpenAi), false);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    launch.observe_stdout(&format!("Kiki Rio v3 listening on {endpoint}"));
    let stream = TcpStream::connect(endpoint).await.unwrap();
    let (_, instance, retirement) = launch.connection(stream).unwrap().into_parts();
    assert_eq!(instance, launch.voice().unwrap().status().unwrap().launch);
    assert_eq!(retirement.while_active(|| Ok(1)).unwrap(), 1);
    let signal = retirement.active_signal();
    assert!(signal.load(std::sync::atomic::Ordering::Acquire));
    launch.retire();
    assert!(!signal.load(std::sync::atomic::Ordering::Acquire));
    assert_eq!(
        retirement
            .while_active::<()>(|| panic!("retired effect ran"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected
    );
}
#[cfg(test)]
#[test]
fn retirement_drops_lifetime_once_and_rejects_late_writer() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Writer(Arc<AtomicUsize>);
    impl Drop for Writer {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let dropped = Arc::new(AtomicUsize::new(0));
    let launch = ForegroundLaunch::new(None, false);
    launch.set_lifetime(Writer(dropped.clone()));
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    launch.retire();
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    launch.set_lifetime(Writer(dropped.clone()));
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
    launch.retire();
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[tokio::test]
#[ignore = "requires the staged Go sidecar and uses no usable credentials"]
async fn owned_dcs_reports_local_credentials_on_its_verified_start_reply() {
    use crate::runtime::rio_v3_attachment::Framed;
    use serde_json::{json, Value};
    use std::time::Duration;

    async fn reply(peer: &mut Framed, kind: &str, id: u64) -> Value {
        loop {
            let message = peer.read().await.unwrap();
            if message["type"] == kind && message["request_id"] == id {
                return message;
            }
        }
    }

    let executable = std::env::var_os("KIKI_TEST_OWNED_RIO_EXE").unwrap();
    let profile = tempfile::tempdir().unwrap();
    let core = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = core.local_addr().unwrap();
    let manager = super::ProcessManager::new(profile.path().into(), Default::default()).unwrap();
    for (provider, reason) in [
        (RioProvider::OpenAi, "openai_auth_required"),
        (RioProvider::Grok, "grok_key_required"),
    ] {
        let preferences = RioPreferences {
            provider,
            openai_auth_path: Some(profile.path().join("absent-fixture-auth.json")),
        };
        let mut launch = dcs_command(
            executable.as_ref(),
            &preferences,
            None,
            Some("synthetic-core-token"),
        )
        .unwrap();
        launch.env("KIKI_DATA_DIR", profile.path());
        launch.env("CORE_WS_URL", format!("ws://{address}"));
        launch.env("CORE_HTTP_URL", format!("http://{address}"));
        manager
            .start_foreground_locked(launch, Some(provider), false)
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(10), async {
            let (stream, _, retirement) = manager
                .connect_integration_foreground_rio()
                .await
                .unwrap()
                .into_parts();
            let mut peer = Framed::from_owned_stream(stream, retirement);
            peer.send(&json!({"type":"hello","request_id":1,"version":3}))
                .await
                .unwrap();
            let hello = reply(&mut peer, "hello_reply", 1).await;
            assert_eq!(hello["result"], "ok");
            assert_eq!(hello["mode"], "dcs");
            let status = peer.read().await.unwrap();
            assert_eq!(status["type"], "status");
            assert!(status["operation_id"].is_null());
            peer.send(&json!({"type":"media_ready","request_id":2,"ready":true}))
                .await
                .unwrap();
            assert_eq!(reply(&mut peer, "reply", 2).await["result"], "ok");
            peer.send(&json!({"type":"start","request_id":3}))
                .await
                .unwrap();
            reply(&mut peer, "reply", 3).await
        })
        .await;
        manager.stop_rio().unwrap();
        let answer = result.unwrap();
        assert_eq!(answer["result"], "not_ready");
        assert_eq!(answer["reason"], reason);
        assert!(answer["operation_id"].is_null());
    }
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[tokio::test]
#[ignore = "requires a staged Go sidecar and an isolated credential-free startup profile"]
async fn integration_grok_reads_its_profile_while_unmarked_dcs_uses_defaults() {
    use crate::configuration::ConfigurationOwner;
    use crate::runtime::rio_v3_attachment::Framed;
    use serde_json::json;
    use std::path::PathBuf;
    use std::time::Duration;

    let profile = PathBuf::from(std::env::var_os("KIKI_DATA_DIR").unwrap());
    assert!(profile.join("isolated-rio-startup-fixture").is_file());
    assert!(std::env::var_os("XAI_API_KEY").is_none() && !profile.join(".env").exists());
    let settings = profile.join("config/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        br#"{"xai":{"model":"grok-fixture","voice":"Ara","reasoning_effort":"none"}}"#,
    )
    .unwrap();

    let core = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = core.local_addr().unwrap();
    let network = super::NetworkConfig {
        bind_host: address.ip().to_string(),
        ws_port: address.port(),
        http_port: address.port(),
        ..Default::default()
    };
    let manager = super::ProcessManager::new(profile.clone(), network).unwrap();
    #[cfg(windows)]
    manager.select_integration_rio_path(super::IntegrationRioPath::Foreground);
    manager.set_core_ipc_token("synthetic-core-token".into());
    let configuration = ConfigurationOwner::fixture();
    let preferences = RioPreferences {
        provider: RioProvider::Grok,
        openai_auth_path: None,
    };
    configuration
        .replace_rio_preferences(&serde_json::to_vec(&preferences).unwrap())
        .unwrap();

    async fn hello(manager: &super::ProcessManager) -> io::Result<Framed> {
        let (socket, _, retirement) = manager
            .connect_integration_foreground_rio()
            .await?
            .into_parts();
        let mut peer = Framed::from_owned_stream(socket, retirement);
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await?;
        let response = peer.read().await?;
        assert_eq!(response["type"], "hello_reply");
        assert_eq!(response["mode"], "dcs");
        assert_eq!(response["result"], "ok");
        Ok(peer)
    }

    let wait = Duration::from_secs(8);
    manager.start_integration_rio(&configuration).unwrap();
    let mut previous = tokio::time::timeout(wait, hello(&manager))
        .await
        .unwrap()
        .unwrap();
    std::fs::write(&settings, br#"{"xai":{"reasoning_effort":"low"}}"#).unwrap();
    manager.restart_integration_rio(&configuration).unwrap();
    assert_eq!(
        previous
            .send(&json!({"type":"heartbeat","request_id":2}))
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected
    );
    assert!(tokio::time::timeout(wait, hello(&manager))
        .await
        .unwrap()
        .is_err());
    manager.stop_rio().unwrap();

    let executable =
        super::ProcessManager::foreground_executable_beside(&std::env::current_exe().unwrap());
    let mut direct = Command::new(executable);
    direct
        .args(["-provider", "grok", "--connect-core"])
        .env("KIKI_DATA_DIR", profile)
        .env("CORE_WS_URL", format!("ws://{address}"))
        .env("CORE_HTTP_URL", format!("http://{address}"))
        .env("KIKI_IPC_TOKEN", "synthetic-core-token")
        .env_remove("KIKI_RIO_DCS_PROFILE_OPTIONS")
        .env_remove("KIKI_RIO_OWNED_DCS");
    manager
        .start_foreground_locked(direct, Some(RioProvider::Grok), false)
        .unwrap();
    tokio::time::timeout(wait, hello(&manager))
        .await
        .unwrap()
        .unwrap();
    manager.stop_rio().unwrap();
}
