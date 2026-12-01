use std::{io, net::SocketAddr, path::Path, process::Command, sync::Arc};
use tokio::{net::TcpStream, sync::watch};

use super::rio_voice::{provider_name, RioPreferences, RioProvider, RioVoiceLaunch};

pub(super) fn command(
    executable: &Path,
    preferences: &RioPreferences,
    grok_key: Option<&str>,
) -> io::Result<Command> {
    let mut command = Command::new(executable);
    command
        .args([
            "-listen",
            "127.0.0.1:0",
            "-provider",
            provider_name(preferences.provider),
            "--frontend-supervised",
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
    lifetime: std::sync::Mutex<(bool, Option<Box<dyn Send>>)>,
    active: Arc<std::sync::atomic::AtomicBool>,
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
            lifetime: std::sync::Mutex::new((false, None)),
            active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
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
    active: Arc<std::sync::atomic::AtomicBool>,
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
    let launch = ForegroundLaunch::new(Some(RioProvider::OpenAi));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = listener.local_addr().unwrap();
    launch.observe_stdout(&format!("Kiki Rio v3 listening on {endpoint}"));
    let stream = TcpStream::connect(endpoint).await.unwrap();
    let (_, instance, retirement) = launch.connection(stream).unwrap().into_parts();
    assert_eq!(instance, launch.voice().unwrap().status().launch);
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
    let launch = ForegroundLaunch::new(None);
    launch.set_lifetime(Writer(dropped.clone()));
    assert_eq!(dropped.load(Ordering::SeqCst), 0);
    launch.retire();
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    launch.set_lifetime(Writer(dropped.clone()));
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
    launch.retire();
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
}
