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

use crate::frontend_preferences::{
    require_settings_window, settings_window_snapshot, FrontendPreferences,
};
use kiki_runtime::application::{
    integration::IntegrationHost,
    settings_session::{SettingsAction, SettingsOutcome, SettingsSession, SettingsSessionCode},
};
use std::sync::Arc;
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;

#[tauri::command]
pub async fn open_settings_session(
    window: WebviewWindow,
    view_generation: u32,
    presentation_revision: u32,
) -> Result<SettingsSession, SettingsSessionCode> {
    if let Some(frontend) = window.try_state::<FrontendPreferences>() {
        let expected_revision = Some(presentation_revision);
        let presentation = require_settings_window(&window, expected_revision)
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        let session = frontend.open_attachment(view_generation).await?;
        if require_settings_window(&window, expected_revision) != Ok(presentation) {
            retire_settings_view(window, view_generation);
            return Err(SettingsSessionCode::Unavailable);
        }
        return Ok(session);
    }

    // Serialize local registration with native hide and show callbacks.
    let (reply, result) = tokio::sync::oneshot::channel();
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            if !reply.is_closed() {
                let session = open_local_view(&target, view_generation, presentation_revision);
                let _ = reply.send(session);
            }
        })
        .map_err(|_| SettingsSessionCode::Unavailable)?;
    result.await.map_err(|_| SettingsSessionCode::Unavailable)?
}

fn open_local_view(
    window: &WebviewWindow,
    view_generation: u32,
    presentation_revision: u32,
) -> Result<SettingsSession, SettingsSessionCode> {
    let expected_revision = Some(presentation_revision);
    let presentation = require_settings_window(window, expected_revision)
        .map_err(|_| SettingsSessionCode::Unavailable)?;
    let integration = window
        .try_state::<Arc<IntegrationHost>>()
        .ok_or(SettingsSessionCode::Unavailable)?;
    let session = integration.open_settings_view(view_generation)?;
    if require_settings_window(window, expected_revision) != Ok(presentation) {
        integration.retire_settings_view(Some(view_generation));
        return Err(SettingsSessionCode::Unavailable);
    }
    Ok(session)
}

#[tauri::command]
pub fn get_settings_presentation_visibility(
    window: WebviewWindow,
) -> Result<SettingsPresentationVisibility, &'static str> {
    settings_window_snapshot(&window).map(|(visibility, _)| visibility)
}

#[tauri::command]
pub fn retire_settings_view(window: WebviewWindow, view_generation: u32) {
    if window.label() != "main" {
        return;
    }
    if let Some(frontend) = window.try_state::<FrontendPreferences>() {
        frontend.retire_settings(Some(view_generation));
    } else if let Some(integration) = window.try_state::<Arc<IntegrationHost>>() {
        integration.retire_settings_view(Some(view_generation));
    }
}

#[tauri::command]
pub fn close_settings_session(window: WebviewWindow, session: Uuid) {
    if window.label() != "main" {
        return;
    }
    if let Some(frontend) = window.try_state::<FrontendPreferences>() {
        frontend.settings.close_settings_session(session);
    } else if let Some(integration) = window.try_state::<Arc<IntegrationHost>>() {
        integration.close_settings_session(session);
    }
}

#[tauri::command]
pub async fn wait_settings_disconnect(window: WebviewWindow, session: Uuid) {
    if window.label() == "main" {
        if let Some(frontend) = window.try_state::<FrontendPreferences>() {
            frontend.settings.wait_for_disconnect(session).await;
        }
    }
}

#[tauri::command]
pub async fn settings_action(
    window: WebviewWindow,
    session: Uuid,
    action: SettingsAction,
) -> Result<SettingsOutcome, ConfigurationError> {
    let unavailable = || ConfigurationError {
        code: "unavailable".into(),
    };
    require_settings_window(&window, None).map_err(|_| unavailable())?;
    if let Some(frontend) = window.try_state::<FrontendPreferences>() {
        frontend.settings.request(session, action).await
    } else if let Some(integration) = window.try_state::<Arc<IntegrationHost>>() {
        integration.settings_request(session, action).await
    } else {
        Err(unavailable())
    }
}

pub(crate) fn retire_active_view(app: &tauri::AppHandle) {
    crate::frontend_preferences::retire_settings(app);
    if let Some(integration) = app.try_state::<Arc<IntegrationHost>>() {
        integration.retire_settings_view(None);
    }
}

#[derive(Clone, serde::Serialize, ts_rs::TS)]
pub struct SettingsPresentationVisibility {
    pub visible: bool,
    pub revision: u32,
}

impl SettingsPresentationVisibility {
    pub(crate) fn admit(&self, expected: Option<u32>) -> Result<u32, &'static str> {
        if self.visible && expected.is_none_or(|expected| expected == self.revision) {
            Ok(self.revision)
        } else {
            Err("Settings presentation is unavailable")
        }
    }
}
