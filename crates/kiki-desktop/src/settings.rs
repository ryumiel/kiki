//! Direct host adapter for the shared Integration-owned configuration authority.
use crate::error::DesktopCommandError;
use kiki_core::conversation_prompts::{ConversationPrompts, PromptPair};
use kiki_desktop_contracts::settings::DcsPromptPair;
use kiki_runtime::configuration::*;
pub use kiki_runtime::settings::{PttBindingConfig, Settings};

pub use kiki_desktop_contracts::presentation::SettingsPresentationVisibility;

#[tauri::command]
pub fn get_settings() -> Result<Settings, DesktopCommandError> {
    let snapshot = ConfigurationOwner::active()
        .and_then(|owner| owner.read(ConfigurationResource::RuntimeSettings))
        .map_err(|e| DesktopCommandError::from(kiki_runtime::SettingsError::from(e)))?;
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
    if let Some(integration) = window.try_state::<Arc<IntegrationHost>>() {
        integration.close_settings_session(session);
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
    if let Some(integration) = window.try_state::<Arc<IntegrationHost>>() {
        integration.settings_request(session, action).await
    } else {
        Err(unavailable())
    }
}

use kiki_desktop_contracts::general_settings::{Editor, Reply, Target, Update};

async fn current_editor(window: &WebviewWindow, session: Uuid) -> Option<Editor> {
    require_settings_window(window, None).ok()?;
    #[cfg(any(windows, target_os = "macos"))]
    {
        if let Some(frontend) = window.try_state::<FrontendPreferences>() {
            let client = window.try_state::<crate::client::ClientState>()?;
            let editor = client.general_editor().await?;
            return frontend.settings_active(session).then_some(editor);
        }
        let integration = window.try_state::<Arc<IntegrationHost>>()?;
        if integration.settings_active(session) {
            return window
                .try_state::<kiki_runtime::protected_rio_transport::ConversationRestart>()?
                .general_editor();
        }
    }
    let _ = session;
    None
}

#[tauri::command]
pub async fn general_settings_target(window: WebviewWindow, session: Uuid) -> Option<Target> {
    Some(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            current_editor(&window, session),
        )
        .await
        .ok()??
        .target,
    )
}

#[tauri::command]
pub async fn general_settings_request(
    window: WebviewWindow,
    session: Uuid,
    target: Target,
    update: Option<Update>,
) -> Result<Reply, &'static str> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let editor = current_editor(&window, session).await?;
        let reply = editor.request(&target, update).await?;
        (current_editor(&window, session).await?.target == target).then_some(reply)
    })
    .await
    .ok()
    .flatten()
    .ok_or("Rio settings unconfirmed")
}

#[tauri::command]
pub fn conversation_prompt_settings(
    window: WebviewWindow,
    session: Uuid,
    update: Option<DcsPromptPair>,
) -> Result<DcsPromptPair, &'static str> {
    require_settings_window(&window, None)?;
    let local = |change: Option<ConversationPrompts>| {
        if let Some(frontend) = window.try_state::<FrontendPreferences>() {
            return frontend.conversation_prompts(session, change);
        }
        window
            .try_state::<Arc<IntegrationHost>>()
            .ok_or("Settings is unavailable")?
            .local_conversation_prompts(session, change)
    };
    let mut prompts = local(None)?;
    if let Some(dcs) = update {
        prompts.dcs = local_pair(dcs);
        prompts = local(Some(prompts))?;
    }
    Ok(editor_pair(prompts.dcs))
}

fn local_pair(
    DcsPromptPair::Fields {
        user_profile,
        ai_persona,
    }: DcsPromptPair,
) -> PromptPair {
    PromptPair {
        user_profile,
        ai_persona,
    }
}

fn editor_pair(pair: PromptPair) -> DcsPromptPair {
    DcsPromptPair::Fields {
        user_profile: pair.user_profile,
        ai_persona: pair.ai_persona,
    }
}

#[test]
fn dcs_prompt_pair_matches_local_storage_and_round_trips() {
    use serde_json::{from_value, json, to_value};
    for input in [
        json!({}),
        json!({"ai_persona":"B"}),
        json!({"user_profile":"A"}),
        json!({"user_profile":"한","ai_persona":"B"}),
        json!({"general":{}}),
        json!({"ai_persona":null}),
        json!(["A", "B"]),
        json!(null),
    ] {
        let native = from_value::<PromptPair>(input.clone());
        let editor = from_value::<DcsPromptPair>(input.clone());
        assert_eq!(native.is_ok(), editor.is_ok(), "{input}");
        if let (Ok(native), Ok(editor)) = (native, editor) {
            let expected = to_value(native).unwrap();
            let local = local_pair(editor);
            assert_eq!(to_value(&local).unwrap(), expected);
            assert_eq!(to_value(editor_pair(local)).unwrap(), expected);
        }
    }
}

pub(crate) fn retire_active_view(app: &tauri::AppHandle) {
    crate::frontend_preferences::retire_settings(app);
    if let Some(integration) = app.try_state::<Arc<IntegrationHost>>() {
        integration.retire_settings_view(None);
    }
}
