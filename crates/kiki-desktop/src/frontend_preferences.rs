use kiki_core::{
    configuration_storage::ExclusiveConfigurationRoot,
    frontend_preferences::{decode, Preferences, View},
    paths::AppPaths,
};
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use uuid::Uuid;

pub(crate) struct FrontendPreferences {
    paths: AppPaths,
    current: Mutex<Selection>,
    pub(crate) device_selection: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone, Copy, Default)]
struct Selection {
    selected_target_id: Option<Uuid>,
    revision: u64,
    last_view: Option<View>,
    settings_session: Option<Uuid>,
}

impl Selection {
    fn settings_target(&self, session: Uuid) -> Result<Option<Uuid>, &'static str> {
        if self.settings_session != Some(session) {
            return Err("Open Frontend Settings before selecting Integration");
        }
        Ok(self.selected_target_id)
    }
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct SelectionResult {
    selected: bool,
    changed: bool,
}

#[derive(Default)]
pub(crate) struct InitialPreferences {
    pub(crate) loaded: bool,
    pub(crate) input: Option<String>,
    pub(crate) output: Option<String>,
}

impl FrontendPreferences {
    pub(crate) fn load(paths: AppPaths) -> (Self, InitialPreferences) {
        let preferences = Self::read_preferences(&paths);
        let current = preferences
            .as_ref()
            .map_or_else(Selection::default, |prefs| Selection {
                selected_target_id: prefs.selected_target_id,
                revision: 0,
                last_view: Some(prefs.presentation.last_view),
                settings_session: None,
            });
        let initial = Self::initial_devices(preferences);
        (
            Self {
                paths,
                current: Mutex::new(current),
                device_selection: Arc::new(tokio::sync::Mutex::new(())),
            },
            initial,
        )
    }

    fn read_preferences(paths: &AppPaths) -> Option<Preferences> {
        let bytes = ExclusiveConfigurationRoot::read_frontend_preferences(&paths.root).ok()??;
        decode(Some(&bytes)).ok()
    }

    fn initial_devices(preferences: Option<Preferences>) -> InitialPreferences {
        preferences.map_or_else(InitialPreferences::default, |prefs| InitialPreferences {
            loaded: true,
            input: prefs.input_device,
            output: prefs.output_device,
        })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn connect_preferences(&self) -> (std::path::PathBuf, InitialPreferences) {
        (
            crate::client::endpoint(&self.paths.root),
            Self::initial_devices(Self::read_preferences(&self.paths)),
        )
    }

    pub(crate) fn save_view(&self, view: View) -> Result<(), &'static str> {
        let mut current = self.current.lock();
        if matches!(view, View::Observation) {
            current.settings_session = None;
        }
        let storage = ExclusiveConfigurationRoot::frontend_preferences(&self.paths.root)
            .map_err(|_| "Frontend preferences could not be saved")?;
        let bytes = storage
            .read()
            .map_err(|_| "Frontend preferences could not be read")?;
        let mut preferences = decode(bytes.as_deref())?;
        preferences.presentation.last_view = view;
        let bytes = serde_json::to_vec_pretty(&preferences)
            .map_err(|_| "Frontend preferences could not be saved")?;
        storage
            .replace(&bytes)
            .map_err(|_| "Frontend preferences could not be saved")?;
        current.last_view = Some(view);
        Ok(())
    }

    pub(crate) fn save_device(
        &self,
        input: bool,
        selected: Option<String>,
    ) -> Result<(), &'static str> {
        let _current = self.current.lock();
        let unavailable = "Frontend preferences could not be saved";
        let storage = ExclusiveConfigurationRoot::frontend_preferences(&self.paths.root)
            .map_err(|_| unavailable)?;
        let bytes = storage.read().map_err(|_| unavailable)?;
        let mut preferences = decode(bytes.as_deref())?;
        let device = if input {
            &mut preferences.input_device
        } else {
            &mut preferences.output_device
        };
        if *device == selected {
            return Ok(());
        }
        *device = selected;
        let bytes = serde_json::to_vec_pretty(&preferences).map_err(|_| unavailable)?;
        storage.replace(&bytes).map_err(|_| unavailable)
    }

    fn open_settings(&self) -> Uuid {
        let mut current = self.current.lock();
        let session = Uuid::new_v4();
        current.settings_session = Some(session);
        session
    }

    fn retire_settings(&self) {
        self.current.lock().settings_session = None;
    }

    fn close_settings(&self, session: Uuid) {
        let mut current = self.current.lock();
        if current.settings_session == Some(session) {
            current.settings_session = None;
        }
    }

    fn select(&self, session: Uuid) -> Result<SelectionResult, &'static str> {
        let mut current = self.current.lock();
        let previous_target = current.settings_target(session)?;
        let target = kiki_runtime::application::integration::local_target(&self.paths)
            .map_err(|_| "Local Integration target is unavailable")?;
        let unavailable = |_| "Local Integration target is unavailable";
        let storage = ExclusiveConfigurationRoot::frontend_preferences(&self.paths.root)
            .map_err(unavailable)?;
        let bytes = storage.read().map_err(unavailable)?;
        let mut preferences = decode(bytes.as_deref())?;
        let confirmed = kiki_runtime::application::integration::local_target(&self.paths)
            .map_err(|_| "Local Integration target is unavailable")?;
        if target != confirmed {
            return Err("Local Integration target changed");
        }
        let changed = previous_target != Some(target);
        let revision = if changed {
            current
                .revision
                .checked_add(1)
                .ok_or("Frontend preference revision exhausted")?
        } else {
            current.revision
        };
        if preferences.selected_target_id != Some(target) {
            preferences.selected_target_id = Some(target);
            let bytes = serde_json::to_vec_pretty(&preferences)
                .map_err(|_| "Frontend preferences could not be saved")?;
            storage.replace(&bytes).map_err(unavailable)?;
        }
        *current = Selection {
            selected_target_id: Some(target),
            revision,
            last_view: current.last_view,
            settings_session: if changed {
                None
            } else {
                current.settings_session
            },
        };
        Ok(SelectionResult {
            selected: true,
            changed,
        })
    }
}

#[derive(Serialize)]
pub(crate) struct Presentation {
    last_view: Option<View>,
}

pub(crate) fn retire_settings(app: &AppHandle) {
    if let Some(preferences) = app.try_state::<FrontendPreferences>() {
        preferences.retire_settings();
    }
}

#[tauri::command]
pub(crate) fn get_frontend_selection(state: State<'_, FrontendPreferences>) -> Presentation {
    Presentation {
        last_view: state.current.lock().last_view,
    }
}

#[tauri::command]
pub(crate) fn save_frontend_view(
    state: State<'_, FrontendPreferences>,
    view: View,
) -> Result<(), &'static str> {
    state.save_view(view)
}

fn require_settings_window(window: &WebviewWindow) -> Result<(), &'static str> {
    if window.label() != "main" || !window.is_visible().unwrap_or(false) {
        return Err("Frontend Settings is hidden");
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn open_frontend_settings(
    state: State<'_, FrontendPreferences>,
    window: WebviewWindow,
) -> Result<Uuid, &'static str> {
    require_settings_window(&window)?;
    Ok(state.open_settings())
}

#[tauri::command]
pub(crate) fn close_frontend_settings(state: State<'_, FrontendPreferences>, session: Uuid) {
    state.close_settings(session);
}

#[tauri::command]
pub(crate) fn select_local_integration_target(
    state: State<'_, FrontendPreferences>,
    session: Uuid,
    window: WebviewWindow,
) -> Result<SelectionResult, &'static str> {
    require_settings_window(&window)?;
    state.select(session)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use kiki_core::{
        configuration_storage::{IdentityRecord, IdentityRecordRead, IdentityRoot},
        paths::AppMode,
    };
    use kiki_runtime::application::{
        identity::{run_stopped_identity_action, IdentityAction},
        integration::{IntegrationAdmission, IntegrationHost},
    };

    use serde_json::{json, Value};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::UnixStream,
    };

    fn credential(paths: &AppPaths) -> String {
        let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
        let IdentityRecordRead::Bytes(bytes) = root.read(IdentityRecord::Credential).unwrap()
        else {
            panic!("expected a committed credential");
        };
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        record["secret"].as_str().unwrap().to_owned()
    }

    async fn attach(endpoint: &std::path::Path, target: Uuid, credential: &str) -> Value {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            let stream = UnixStream::connect(endpoint).await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut hello = serde_json::to_vec(&json!({
                "type": "hello",
                "request_id": "hello",
                "protocol": "integration-admin",
                "version": 1,
                "role": "frontend",
                "target_id": target,
                "credential": credential,
            }))
            .unwrap();
            hello.push(b'\n');
            stream.write_all(&hello).await.unwrap();
            let mut line = String::new();
            stream.read_line(&mut line).await.unwrap();
            serde_json::from_str(&line).unwrap()
        })
        .await
        .unwrap()
    }

    async fn admit(paths: &AppPaths) -> IntegrationHost {
        let IntegrationAdmission::Primary(host) =
            IntegrationHost::admit(paths, || Box::pin(async { true }))
                .await
                .unwrap()
        else {
            panic!("expected primary Integration");
        };
        host
    }

    #[tokio::test]
    async fn bootstrap_selects_committed_target_under_separate_lock_and_reselects_after_rekey() {
        let directory = tempfile::Builder::new()
            .prefix(".k549prefs")
            .tempdir_in(std::env::var_os("HOME").unwrap())
            .unwrap();
        let root = directory.path().to_owned();
        let paths = AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        };
        let (preferences, _) = FrontendPreferences::load(paths.clone());
        assert!(preferences.current.lock().selected_target_id.is_none());
        assert!(!paths.config.exists());
        let (_, first_run) = preferences.connect_preferences();
        assert!(!first_run.loaded);
        preferences
            .save_device(true, Some("input-b".into()))
            .unwrap();
        preferences
            .save_device(false, Some("output-b".into()))
            .unwrap();
        preferences
            .save_device(true, Some("input-c".into()))
            .unwrap();
        let (_, saved) = preferences.connect_preferences();
        assert!(saved.loaded);
        assert_eq!(saved.input.as_deref(), Some("input-c"));
        assert_eq!(saved.output.as_deref(), Some("output-b"));

        let integration = admit(&paths).await;
        let endpoint = paths.integration_admin_endpoint();
        let original_credential = credential(&paths);
        let original = kiki_runtime::application::integration::local_target(&paths).unwrap();

        let first = preferences.open_settings();
        let selected = preferences.select(first).unwrap();
        assert!(selected.selected && selected.changed);
        let current = *preferences.current.lock();
        assert_eq!(current.selected_target_id, Some(original));
        assert_eq!(current.revision, 1);
        assert!(preferences.select(first).is_err());
        let hidden = preferences.open_settings();
        preferences.save_view(View::Observation).unwrap();
        assert!(preferences.select(hidden).is_err());
        let replaced = preferences.open_settings();
        preferences.retire_settings();
        assert!(preferences.select(replaced).is_err());
        let reopened = preferences.open_settings();
        preferences.close_settings(hidden);
        preferences.close_settings(replaced);
        preferences.close_settings(first);
        assert!(!preferences.select(reopened).unwrap().changed);
        let target = preferences
            .current
            .lock()
            .settings_target(reopened)
            .unwrap()
            .unwrap();
        let attached = attach(&endpoint, target, &original_credential).await;
        assert_eq!(attached["type"], "hello_reply");
        assert_eq!(attached["target_id"], json!(original));
        assert!(integration.retire().await);
        drop(integration);

        let replacement = run_stopped_identity_action(
            &paths,
            IdentityAction::ResetAndRekey {
                expected_target: Some(original),
            },
        )
        .unwrap();
        let integration = admit(&paths).await;
        assert!(preferences.select(reopened).unwrap().changed);
        let selected = *preferences.current.lock();
        assert_eq!(selected.selected_target_id, Some(replacement));
        assert_eq!(selected.revision, 2);
        let current = preferences.open_settings();
        preferences.close_settings(reopened);
        assert!(preferences.select(reopened).is_err());
        assert!(!preferences.select(current).unwrap().changed);
        let target = preferences
            .current
            .lock()
            .settings_target(current)
            .unwrap()
            .unwrap();
        let attached = attach(&endpoint, target, &credential(&paths)).await;
        assert_eq!(attached["type"], "hello_reply");
        assert_eq!(attached["target_id"], json!(replacement));
        let stale = attach(&endpoint, original, &original_credential).await;
        assert_eq!(stale["type"], "error");
        assert_eq!(stale["code"], "target_mismatch");
        assert!(integration.retire().await);
        let file = paths.config.join("frontend.json");
        let malformed = br#"{"format_version":1,"format_version":2}"#;
        std::fs::write(&file, malformed).unwrap();
        assert!(preferences.select(current).is_err());
        assert_eq!(std::fs::read(file).unwrap(), malformed);
    }
}
