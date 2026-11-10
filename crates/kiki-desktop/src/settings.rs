//! Direct host adapter for the shared Integration-owned configuration authority.
use crate::error::DesktopCommandError;
use kiki_runtime::configuration::*;
pub use kiki_runtime::settings::{PttBindingConfig, Settings};

#[tauri::command]
pub fn get_settings() -> Result<Settings, DesktopCommandError> {
    let snapshot = ConfigurationOwner::active()
        .and_then(|owner| owner.read(ConfigurationResource::RuntimeSettings))
        .map_err(|e| DesktopCommandError::from(e.settings()))?;
    match snapshot.document {
        ConfigurationDocument::RuntimeSettings(settings) => Ok(*settings),
        _ => unreachable!(),
    }
}

#[tauri::command]
pub fn configuration_read(
    resource: ConfigurationResource,
) -> Result<ConfigurationSnapshot, ConfigurationError> {
    ConfigurationOwner::active()?.read(resource)
}
#[tauri::command]
pub fn configuration_update(
    update: ConfigurationUpdate,
) -> Result<ConfigurationCommit, ConfigurationError> {
    Ok(ConfigurationOwner::active()?.update(update))
}
#[tauri::command]
pub fn configuration_application_state() -> Result<Vec<ConfigurationCommit>, ConfigurationError> {
    Ok(ConfigurationOwner::active()?.application_state())
}
#[tauri::command]
pub fn configuration_credential_status(
    key: String,
) -> Result<CredentialStatus, ConfigurationError> {
    ConfigurationOwner::active()?.credential_status(&key)
}
#[tauri::command]
pub fn configuration_credential_replace(
    key: String,
    expected_revision: String,
    value: String,
) -> Result<ConfigurationCommit, ConfigurationError> {
    Ok(ConfigurationOwner::active()?.credential(&key, expected_revision, Some(&value)))
}
#[tauri::command]
pub fn configuration_credential_remove(
    key: String,
    expected_revision: String,
) -> Result<ConfigurationCommit, ConfigurationError> {
    Ok(ConfigurationOwner::active()?.credential(&key, expected_revision, None))
}
