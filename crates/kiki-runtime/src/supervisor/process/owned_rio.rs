use std::{io, net::SocketAddr, path::Path, process::Command, sync::Arc};
use tokio::{net::TcpStream, sync::watch};

use super::rio_voice::{provider_name, RioPreferences, RioProvider, RioVoiceLaunch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RioForegroundMode {
    General,
    Dcs,
    Training,
}

pub(super) fn command(
    executable: &Path,
    mode: RioForegroundMode,
    preferences: &RioPreferences,
    grok_key: Option<&str>,
    ipc_token: Option<&str>,
) -> io::Result<Command> {
    if mode == RioForegroundMode::Training && preferences.provider != RioProvider::OpenAi {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Rio Training requires OpenAI",
        ));
    }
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
        .env_remove("KIKI_IPC_TOKEN");
    match mode {
        RioForegroundMode::General => {}
        RioForegroundMode::Dcs => {
            let token = ipc_token
                .filter(|token| !token.trim().is_empty())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Core IPC authorization is unavailable",
                    )
                })?;
            command.arg("-dcs").env("KIKI_IPC_TOKEN", token);
        }
        RioForegroundMode::Training => {
            command.args(["-mode", "training"]);
        }
    }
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
    Ok(command)
}

#[derive(Clone, Copy, PartialEq, Eq)]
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

pub(super) struct ForegroundLaunch {
    endpoint: watch::Sender<Endpoint>,
    instance: String,
    voice: Option<RioVoiceLaunch>,
}

impl Drop for ForegroundLaunch {
    fn drop(&mut self) {
        self.retire();
    }
}

impl ForegroundLaunch {
    pub(super) fn new(provider: Option<RioProvider>) -> Arc<Self> {
        let instance = uuid::Uuid::new_v4().simple().to_string();
        Arc::new(Self {
            endpoint: watch::Sender::new(Endpoint::Starting),
            voice: provider.map(|provider| RioVoiceLaunch::new(instance.clone(), provider)),
            instance,
        })
    }

    pub(super) fn voice(&self) -> Option<RioVoiceLaunch> {
        self.voice.clone()
    }

    pub(super) fn observe_stdout(&self, line: &str) {
        if let Some(address) = parse_listener(line) {
            self.endpoint.send_if_modified(|endpoint| match *endpoint {
                Endpoint::Starting => {
                    *endpoint = Endpoint::Listening(address);
                    true
                }
                Endpoint::Listening(current) if current != address => {
                    *endpoint = Endpoint::Retired;
                    true
                }
                _ => false,
            });
        }
    }

    pub(super) fn retire(&self) {
        self.endpoint.send_replace(Endpoint::Retired);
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
}

/// Launch-scoped admission for the verified socket and its received results.
#[derive(Clone)]
pub struct RioLaunchRetirement {
    endpoint: watch::Receiver<Endpoint>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    voice: Option<RioVoiceLaunch>,
}

impl RioLaunchRetirement {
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
    let launch = ForegroundLaunch::new(None);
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
fn selects_the_foreground_mode_and_only_its_host_credentials() {
    let mut preferences = RioPreferences {
        openai_auth_path: Some("fixture-auth.json".into()),
        ..RioPreferences::default()
    };
    for (provider, mode, suffix) in [
        (RioProvider::OpenAi, RioForegroundMode::General, &[][..]),
        (RioProvider::OpenAi, RioForegroundMode::Dcs, &["-dcs"]),
        (
            RioProvider::OpenAi,
            RioForegroundMode::Training,
            &["-mode", "training"],
        ),
        (RioProvider::Grok, RioForegroundMode::General, &[]),
        (RioProvider::Grok, RioForegroundMode::Dcs, &["-dcs"]),
    ] {
        preferences.provider = provider;
        let command = command(
            Path::new("fixture-rio"),
            mode,
            &preferences,
            Some("fixture-grok"),
            Some("fixture-ipc"),
        )
        .unwrap();
        let args = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            &args[..4],
            [
                "-listen",
                "127.0.0.1:0",
                "-provider",
                provider_name(provider)
            ]
        );
        assert_eq!(&args[4..], suffix);
        let env = |key| {
            command
                .get_envs()
                .find(|(name, _)| *name == std::ffi::OsStr::new(key))
                .unwrap()
                .1
        };
        assert_eq!(env("XAI_API_KEY").is_some(), provider == RioProvider::Grok);
        assert_eq!(
            env("RIO_CODEX_AUTH_PATH").is_some(),
            provider == RioProvider::OpenAi
        );
        assert_eq!(
            env("KIKI_IPC_TOKEN").is_some(),
            mode == RioForegroundMode::Dcs
        );
    }
    assert!(command(
        Path::new("fixture-rio"),
        RioForegroundMode::Training,
        &preferences,
        None,
        None
    )
    .is_err());
    assert!(command(
        Path::new("fixture-rio"),
        RioForegroundMode::Dcs,
        &preferences,
        None,
        None
    )
    .is_err());
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
#[tokio::test]
async fn retired_verified_connection_cannot_set_replacement_voice_state() {
    use super::{RioVoiceState, VoiceStatusUpdate};
    let first = ForegroundLaunch::new(Some(RioProvider::OpenAi));
    let replacement = ForegroundLaunch::new(Some(RioProvider::OpenAi));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    first.observe_stdout(&format!("Kiki Rio v3 listening on {endpoint}"));
    let stream = TcpStream::connect(endpoint).await.unwrap();
    let (_, instance, retirement) = first.connection(stream).unwrap().into_parts();
    assert_eq!(instance, first.voice().unwrap().status().unwrap().launch);
    retirement
        .publish_voice_state(VoiceStatusUpdate::Report(RioVoiceState::Ready))
        .unwrap();
    assert_eq!(
        first.voice().unwrap().status().unwrap().state,
        RioVoiceState::Ready
    );
    first.retire();
    assert_eq!(
        retirement
            .publish_voice_state(VoiceStatusUpdate::Report(
                RioVoiceState::ProviderUnavailable
            ))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotConnected,
    );
    assert_eq!(
        replacement.voice().unwrap().status().unwrap().state,
        RioVoiceState::Starting
    );
}
