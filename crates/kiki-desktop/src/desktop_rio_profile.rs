use crate::{
    bootstrap::{BootstrapState, DeploymentMode},
    protected_rio::{self, AuthenticatedStream, Invitation, PairingError, SavedPairings},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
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
    let profile = Profile::open(folder, app, false)?;
    let mut saved = profile.load()?.ok_or(PairingError::Storage)?;
    let label = address.to_string();
    let recovering = saved.recovering(&label);
    let pairing = if recovering {
        &saved.staged
    } else {
        &saved.active
    };
    let connected = protected_rio::reconnect(
        address,
        pairing.as_ref().ok_or(PairingError::Storage)?,
        device_identity::load_or_create()?,
    );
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
        let _access = PROFILE_ACCESS.lock();
        let invitation = Invitation::decode(&code)?;
        let device_id = device_identity::load_or_create()?;
        let profile = Profile::open(&folder, role, true)?;
        let old = profile.load()?;
        let mut replace = old.is_some();
        let mut saved = old.unwrap_or_default();
        let device = device_name();
        saved.pair_for_app(
            address,
            &invitation,
            &device,
            profile.app.label(),
            device_id,
            |value| {
                profile.save(value, replace)?;
                replace = true;
                Ok(())
            },
        )?;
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
