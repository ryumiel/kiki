use crate::{
    bootstrap::{BootstrapState, DeploymentMode},
    protected_rio::{self, AuthenticatedStream, PairingError, SavedPairings},
};
use kiki_runtime::protected_rio_transport::ProtectedRioConnectAdmission;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tauri::{AppHandle, Manager};
use zeroize::Zeroizing;

#[path = "device_identity.rs"]
mod device_identity;
#[cfg(windows)]
#[path = "desktop_rio_profile_windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "desktop_rio_profile_macos.rs"]
mod platform;

const MAX_PROFILE: usize = 4096;
static PROFILE_ACCESS: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[derive(Clone, Copy)]
enum AppProfile {
    Frontend,
    Integration,
}

impl AppProfile {
    fn for_app(app: &AppHandle) -> Result<Self, PairingError> {
        match app.state::<BootstrapState>().mode() {
            Some(DeploymentMode::RioClient) => Ok(Self::Frontend),
            Some(DeploymentMode::LocalRuntime) => Ok(Self::Integration),
            _ => Err(PairingError::Storage),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Frontend => "Kiki Frontend",
            Self::Integration => "Kiki Integration",
        }
    }

    fn namespace(&self) -> &'static str {
        match self {
            Self::Frontend => "org.kiki.rio.desktop.frontend.v1",
            Self::Integration => "org.kiki.rio.desktop.integration.v1",
        }
    }
}

pub(crate) fn folder(app: &AppHandle) -> Result<PathBuf, PairingError> {
    let bootstrap = app.state::<BootstrapState>();
    let context = bootstrap.pairing_context().ok_or(PairingError::Storage)?;
    let namespace = Sha256::digest(context.as_os_str().as_encoded_bytes());
    // The protected settings context distinguishes packaged and development installations.
    app.path()
        .app_local_data_dir()
        .map(|p| p.join("rio-pairing").join(format!("{namespace:x}")))
        .map_err(|_| PairingError::Storage)
}

struct Profile<'a> {
    folder: &'a Path,
    app: AppProfile,
    account: [u8; 22],
}

impl<'a> Profile<'a> {
    fn open(folder: &'a Path, app: AppProfile, create: bool) -> Result<Self, PairingError> {
        #[cfg(all(test, target_os = "macos"))]
        platform::fixture::check_installation(folder)?;
        if create {
            fs::create_dir_all(folder).map_err(|_| PairingError::Storage)?;
        }
        Ok(Self {
            folder,
            app,
            account: protected_rio::account(folder, create)?,
        })
    }

    fn load(&self) -> Result<Option<SavedPairings>, PairingError> {
        platform::load(self.folder, self.app.namespace(), &self.account)?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| PairingError::Storage))
            .transpose()
    }

    fn save(&self, saved: &SavedPairings, replace: bool) -> Result<(), PairingError> {
        let bytes = Zeroizing::new(serde_json::to_vec(saved).map_err(|_| PairingError::Storage)?);
        if bytes.len() > MAX_PROFILE {
            return Err(PairingError::Storage);
        }
        platform::save(
            self.folder,
            self.app.namespace(),
            &self.account,
            &bytes,
            replace,
        )
    }
}

fn connect(
    folder: &Path,
    app: AppProfile,
    address: SocketAddr,
) -> Result<AuthenticatedStream, PairingError> {
    let _access = PROFILE_ACCESS.lock();
    connect_locked(folder, app, address, None)
}

fn connect_locked(
    folder: &Path,
    app: AppProfile,
    address: SocketAddr,
    submission: Option<CredentialSubmission<'_>>,
) -> Result<AuthenticatedStream, PairingError> {
    let profile = Profile::open(folder, app, false)?;
    let mut saved = profile.load()?.ok_or(PairingError::Storage)?;
    let label = address.to_string();
    let recovering = saved.recovering(&label);
    let pairing = if recovering {
        &saved.staged
    } else {
        &saved.active
    };
    let pairing = pairing.as_ref().ok_or(PairingError::Storage)?;
    let connected = match &submission {
        Some(submission) => protected_rio::reconnect_integration(
            address,
            pairing,
            device_identity::load_or_create,
            submission,
        ),
        None => protected_rio::reconnect(address, pairing, device_identity::load_or_create),
    };
    if submission.is_some_and(|submission| !submission.is_live()) {
        return Err(PairingError::Unavailable);
    }
    if recovering && matches!(connected, Err(PairingError::CredentialRejected)) {
        saved.staged = None;
        profile.save(&saved, true)?;
        return connected;
    }
    let stream = connected?;
    if recovering {
        saved.active = saved.staged.take();
    }
    if let Some(active) = saved.active.as_mut() {
        if recovering || active.address != label {
            active.address = label;
            profile.save(&saved, true)?;
        }
    }
    Ok(stream)
}

pub(crate) fn connect_frontend(
    folder: &Path,
    address: SocketAddr,
) -> Result<AuthenticatedStream, PairingError> {
    connect(folder, AppProfile::Frontend, address)
}

pub(crate) fn connect_training_observer(
    folder: &Path,
    address: SocketAddr,
) -> Result<AuthenticatedStream, PairingError> {
    connect(folder, AppProfile::Integration, address)
}

const INTEGRATION_PROFILE_LOCK_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Default)]
enum ConnectState {
    #[default]
    Live,
    Exchanging,
    Retired,
}

#[derive(Default)]
struct IntegrationConnectAttempt {
    state: parking_lot::Mutex<ConnectState>,
    retired: tokio::sync::Notify,
}

impl IntegrationConnectAttempt {
    fn is_live(&self) -> bool {
        !matches!(*self.state.lock(), ConnectState::Retired)
    }

    fn begin_exchange(&self) -> bool {
        let mut state = self.state.lock();
        if matches!(*state, ConnectState::Live) {
            *state = ConnectState::Exchanging;
            true
        } else {
            false
        }
    }

    async fn retired(&self) {
        let retired = self.retired.notified();
        if self.is_live() {
            retired.await;
        }
    }
}

pub(super) struct CredentialSubmission<'a> {
    attempt: &'a IntegrationConnectAttempt,
    admission: &'a ProtectedRioConnectAdmission,
}

impl CredentialSubmission<'_> {
    pub(super) fn is_live(&self) -> bool {
        self.admission.authorize(|| self.attempt.is_live()) == Some(true)
    }

    pub(super) fn begin_exchange(&self) -> bool {
        self.admission.authorize(|| self.attempt.begin_exchange()) == Some(true)
    }

    pub(super) fn submit<T>(&self, write: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
        self.admission
            .authorize(|| {
                let state = self.attempt.state.lock();
                if matches!(*state, ConnectState::Exchanging) {
                    write()
                } else {
                    Err(io::ErrorKind::NotConnected.into())
                }
            })
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?
    }

    pub(super) async fn retired(&self) {
        tokio::select! {
            _ = self.admission.retired() => {}
            _ = self.attempt.retired() => {}
        }
    }

    #[cfg(all(test, windows))]
    pub(super) fn fixture<T>(
        admission: &ProtectedRioConnectAdmission,
        check: impl FnOnce(&CredentialSubmission<'_>) -> T,
    ) -> T {
        let attempt = IntegrationConnectAttempt::default();
        check(&CredentialSubmission {
            attempt: &attempt,
            admission,
        })
    }
}

struct RetireIntegrationConnect {
    attempt: Arc<IntegrationConnectAttempt>,
    worker: tokio::task::AbortHandle,
}

impl Drop for RetireIntegrationConnect {
    fn drop(&mut self) {
        *self.attempt.state.lock() = ConnectState::Retired;
        self.attempt.retired.notify_waiters();
        self.worker.abort();
    }
}

async fn run_integration_connect<T: Send + 'static>(
    connect: impl FnOnce(&IntegrationConnectAttempt) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let attempt = Arc::new(IntegrationConnectAttempt::default());
    let worker_attempt = Arc::clone(&attempt);
    let worker = tokio::task::spawn_blocking(move || connect(&worker_attempt));
    let _retire = RetireIntegrationConnect {
        attempt,
        worker: worker.abort_handle(),
    };
    worker.await
}

fn with_integration_profile_access<T>(
    attempt: &IntegrationConnectAttempt,
    connect: impl FnOnce() -> Result<T, PairingError>,
) -> Result<T, PairingError> {
    let _access = PROFILE_ACCESS
        .try_lock_for(INTEGRATION_PROFILE_LOCK_TIMEOUT)
        .ok_or(PairingError::Unavailable)?;
    if !attempt.is_live() {
        return Err(PairingError::Unavailable);
    }
    connect()
}

pub(super) async fn connect_integration(
    folder: PathBuf,
    address: SocketAddr,
    admission: ProtectedRioConnectAdmission,
) -> Result<Result<AuthenticatedStream, PairingError>, tokio::task::JoinError> {
    run_integration_connect(move |attempt| {
        with_integration_profile_access(attempt, || {
            let submission = CredentialSubmission {
                attempt,
                admission: &admission,
            };
            if !submission.is_live() {
                return Err(PairingError::Unavailable);
            }
            connect_locked(&folder, AppProfile::Integration, address, Some(submission))
        })
    })
    .await
}

fn device_name() -> String {
    #[cfg(windows)]
    let (name, fallback) = (std::env::var("COMPUTERNAME").ok(), "Windows PC");
    #[cfg(target_os = "macos")]
    let (name, fallback) = (platform::host_name(), "Mac");
    name.filter(|name| (1..=128).contains(&name.len()) && !name.chars().any(char::is_control))
        .unwrap_or_else(|| fallback.into())
}

fn parse(address: &str) -> Result<SocketAddr, String> {
    crate::client_transport::Endpoint::protected_address(address)
        .ok_or_else(|| "Enter a numeric Rio host address and a nonzero port.".into())
}

fn enroll_profile(
    folder: &Path,
    role: AppProfile,
    address: SocketAddr,
    code: &str,
    device: &str,
) -> Result<(), PairingError> {
    let _access = PROFILE_ACCESS.lock();
    let profile = Profile::open(folder, role, true)?;
    let old = profile.load()?;
    let mut replace = old.is_some();
    let mut saved = old.unwrap_or_default();
    saved.pair_from_code(
        address,
        code,
        device,
        profile.app.label(),
        device_identity::load_or_create,
        |value| {
            profile.save(value, replace)?;
            replace = true;
            Ok(())
        },
    )
}

#[cfg(all(test, windows))]
pub(crate) fn setup_file_audio_profile(folder: &Path) -> Result<bool, PairingError> {
    platform::create_private_device_directory(folder)?;
    device_identity::isolate_file_audio_identity(folder.join("device-identity"))?;
    let profile = Profile::open(folder, file_audio_role(), true)?;
    Ok(profile.load()?.is_some_and(|saved| saved.active.is_some()))
}

#[cfg(all(test, windows))]
pub(crate) fn enroll_file_audio_profile(
    folder: &Path,
    address: SocketAddr,
    code: &str,
    device: &str,
) -> Result<(), PairingError> {
    enroll_profile(folder, file_audio_role(), address, code, device)
}

#[cfg(all(test, windows))]
fn file_audio_role() -> AppProfile {
    if std::env::var_os("KIKI_FILE_AUDIO_INTEGRATION").is_some() {
        AppProfile::Integration
    } else {
        AppProfile::Frontend
    }
}

#[tauri::command]
pub(super) async fn desktop_pair_protected_rio(
    app: AppHandle,
    address: String,
    code: String,
) -> Result<String, String> {
    let address = parse(&address)?;
    let role = AppProfile::for_app(&app).map_err(|err| err.to_string())?;
    let folder = folder(&app).map_err(|err| err.to_string())?;
    let code = Zeroizing::new(code);
    tauri::async_runtime::spawn_blocking(move || {
        enroll_profile(&folder, role, address, &code, &device_name())?;
        Ok::<_, PairingError>(format!("tls+v3://{address}"))
    })
    .await
    .map_err(|_| "Desktop Rio pairing could not run.".to_owned())?
    .map_err(|err| err.to_string())
}

#[tauri::command]
pub(super) async fn desktop_reconnect_protected_rio(
    app: AppHandle,
    address: Option<String>,
) -> Result<String, String> {
    let role = AppProfile::for_app(&app).map_err(|err| err.to_string())?;
    let folder = folder(&app).map_err(|err| err.to_string())?;
    let address = address.as_deref().map(parse).transpose()?;
    tauri::async_runtime::spawn_blocking(move || {
        let address = match address {
            Some(address) => address,
            None => {
                let _access = PROFILE_ACCESS.lock();
                let profile = Profile::open(&folder, role, false)?;
                let saved = profile.load()?.ok_or(PairingError::Storage)?;
                saved
                    .active
                    .or(saved.staged)
                    .ok_or(PairingError::Storage)?
                    .address
                    .parse()
                    .map_err(|_| PairingError::Storage)?
            }
        };
        let _stream = connect(&folder, role, address)?;
        Ok::<_, PairingError>(format!("tls+v3://{address}"))
    })
    .await
    .map_err(|_| "Desktop Rio reconnect could not run.".to_owned())?
    .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    };
    use tokio::{sync::oneshot, time::timeout};

    #[tokio::test]
    async fn retired_integration_attempt_waiting_for_profile_never_starts_exchange() {
        let (locked, profile_locked) = oneshot::channel();
        let (release, release_lock) = mpsc::channel();
        let lock_holder = std::thread::spawn(move || {
            let _access = PROFILE_ACCESS.lock();
            locked.send(()).unwrap();
            let _ = release_lock.recv();
        });
        timeout(Duration::from_secs(2), profile_locked)
            .await
            .unwrap()
            .unwrap();
        let (entered, worker_entered) = oneshot::channel();
        let (finished, worker_finished) = oneshot::channel();
        let exchanges = Arc::new(AtomicUsize::new(0));
        let worker_exchanges = exchanges.clone();
        let mut connect = Box::pin(run_integration_connect(move |attempt| {
            entered.send(()).unwrap();
            let result = with_integration_profile_access(attempt, || {
                assert!(attempt.begin_exchange());
                worker_exchanges.fetch_add(1, Ordering::Relaxed);
                Ok(())
            });
            finished.send(result).unwrap();
        }));
        timeout(Duration::from_secs(2), async {
            tokio::select! {
                _ = &mut connect => panic!("profile worker completed while the lock was held"),
                started = worker_entered => started.unwrap(),
            }
        })
        .await
        .unwrap();
        drop(connect);
        release.send(()).unwrap();
        lock_holder.join().unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), worker_finished)
                .await
                .unwrap()
                .unwrap(),
            Err(PairingError::Unavailable)
        );
        assert_eq!(exchanges.load(Ordering::Relaxed), 0);

        let worker_exchanges = exchanges.clone();
        run_integration_connect(move |attempt| {
            with_integration_profile_access(attempt, || {
                assert!(attempt.begin_exchange());
                worker_exchanges.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(exchanges.load(Ordering::Relaxed), 1);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "desktop_rio_pairing_verification.rs"]
mod macos_verification;
