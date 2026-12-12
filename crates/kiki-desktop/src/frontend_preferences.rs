use kiki_core::{
    configuration_storage::{ExclusiveConfigurationRoot, FrontendPreferenceStorage, StorageError},
    conversation_prompts::ConversationPrompts,
    frontend_preferences::{decode, Preferences, View},
    paths::{AppPaths, SettingsApp},
};
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use uuid::Uuid;

pub(crate) struct FrontendPreferences {
    paths: AppPaths,
    current: Mutex<Selection>,
    #[cfg(any(target_os = "macos", windows))]
    observation: tokio::sync::watch::Sender<Option<Uuid>>,
    #[cfg(any(target_os = "macos", windows))]
    observation_order: Mutex<(u64, u32)>,
    #[cfg(any(target_os = "macos", windows))]
    observation_connection: tokio::sync::Mutex<()>,
    #[cfg(windows)]
    observation_unconfirmed: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "macos", windows))]
    observation_delivery: Mutex<ObservationDelivery>,
    pub(crate) device_selection: Arc<tokio::sync::Mutex<()>>,
}

#[cfg(windows)]
struct ObservationReceipt<'a> {
    unconfirmed: &'a std::sync::atomic::AtomicBool,
    completed: bool,
}
#[cfg(windows)]
impl Drop for ObservationReceipt<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.unconfirmed
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
struct ObservationDelivery {
    state: Option<serde_json::Value>,
    history: Option<serde_json::Value>,
    hinted: bool,
}

#[cfg(any(target_os = "macos", windows))]
impl ObservationDelivery {
    fn enqueue(&mut self, value: serde_json::Value) -> bool {
        if value["kind"] == "history" {
            self.history = Some(value);
        } else {
            self.state = Some(value);
        }
        !std::mem::replace(&mut self.hinted, true)
    }

    fn read(&mut self) -> Vec<serde_json::Value> {
        self.hinted = false;
        self.state
            .take()
            .into_iter()
            .chain(self.history.take())
            .collect()
    }
}

#[derive(Clone, Copy, Default)]
struct Selection {
    selected_target_id: Option<Uuid>,
    revision: u64,
    last_view: Option<View>,
    settings_session: Option<Uuid>,
    settings_generation: u32,
    retired_through: u32,
    quitting: bool,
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
                settings_generation: 0,
                retired_through: 0,
                quitting: false,
            });
        let initial = Self::initial_devices(preferences);
        (
            Self {
                paths,
                current: Mutex::new(current),
                #[cfg(any(target_os = "macos", windows))]
                observation: tokio::sync::watch::channel(None).0,
                #[cfg(any(target_os = "macos", windows))]
                observation_order: Mutex::new((0, 0)),
                #[cfg(any(target_os = "macos", windows))]
                observation_connection: tokio::sync::Mutex::new(()),
                #[cfg(windows)]
                observation_unconfirmed: std::sync::atomic::AtomicBool::new(false),
                #[cfg(any(target_os = "macos", windows))]
                observation_delivery: Mutex::new(ObservationDelivery::default()),
                device_selection: Arc::new(tokio::sync::Mutex::new(())),
            },
            initial,
        )
    }

    fn read_preference_bytes(paths: &AppPaths) -> Result<Option<Vec<u8>>, StorageError> {
        let root = paths
            .protected_settings_root(SettingsApp::Frontend)
            .map_err(StorageError::Io)?;
        ExclusiveConfigurationRoot::read_frontend_preferences(root)
    }

    fn read_preferences(paths: &AppPaths) -> Option<Preferences> {
        let bytes = Self::read_preference_bytes(paths).ok()??;
        decode(Some(&bytes)).ok()
    }

    fn storage(&self) -> Result<FrontendPreferenceStorage, StorageError> {
        let root = self
            .paths
            .protected_settings_root(SettingsApp::Frontend)
            .map_err(StorageError::Io)?;
        ExclusiveConfigurationRoot::frontend_preferences(root)
    }

    fn initial_devices(preferences: Option<Preferences>) -> InitialPreferences {
        preferences.map_or_else(InitialPreferences::default, |prefs| InitialPreferences {
            loaded: true,
            input: prefs.input_device,
            output: prefs.output_device,
        })
    }

    #[cfg(any(windows, target_os = "macos"))]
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
        let storage = self
            .storage()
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
        let storage = self.storage().map_err(|_| unavailable)?;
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

    fn read_conversation_prompts(paths: &AppPaths) -> Result<ConversationPrompts, &'static str> {
        let bytes = Self::read_preference_bytes(paths).map_err(|_| "Could not read prompts")?;
        let prompts = Self::decode_prompt_preferences(bytes.as_deref())?.conversation_prompts;
        prompts.validate()?;
        Ok(prompts)
    }

    fn decode_prompt_preferences(bytes: Option<&[u8]>) -> Result<Preferences, &'static str> {
        let bytes = bytes.filter(|bytes| !bytes.is_empty());
        if bytes.is_some_and(|record| !record.trim_ascii_start().starts_with(b"{")) {
            return Err("Frontend preferences are invalid");
        }
        decode(bytes)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub(crate) fn prompt_source(&self) -> crate::client_transport::PromptSource {
        use crate::client::ConversationMode;

        let paths = self.paths.clone();
        Arc::new(move |mode| {
            Self::read_conversation_prompts(&paths).map(|prompts| match mode {
                Some(ConversationMode::General) => None,
                Some(ConversationMode::Dcs) => prompts.snapshot("dcs"),
                Some(ConversationMode::Training) => None,
                None => Some(serde_json::json!({"general":{},"dcs":prompts.dcs})),
            })
        })
    }

    pub(crate) fn settings_active(&self, session: Uuid) -> bool {
        self.current.lock().settings_target(session).is_ok()
    }

    pub(crate) fn conversation_prompts(
        &self,
        session: Uuid,
        update: Option<ConversationPrompts>,
    ) -> Result<ConversationPrompts, &'static str> {
        let current = self.current.lock();
        current.settings_target(session)?;

        let Some(prompts) = update else {
            return Self::read_conversation_prompts(&self.paths);
        };

        prompts.validate()?;
        let unavailable = "Could not save prompts";
        let storage = self.storage()
            .map_err(|_| unavailable)?;
        let bytes = storage.read().map_err(|_| unavailable)?;
        let mut preferences = Self::decode_prompt_preferences(bytes.as_deref())?;
        preferences.conversation_prompts = prompts;
        let bytes = serde_json::to_vec_pretty(&preferences).map_err(|_| unavailable)?;
        storage.replace(&bytes).map_err(|_| unavailable)?;
        Ok(preferences.conversation_prompts)
    }

    fn open_settings(&self, generation: u32) -> Result<Uuid, &'static str> {
        let mut current = self.current.lock();
        if current.quitting
            || generation <= current.settings_generation.max(current.retired_through)
        {
            return Err("Frontend Settings presentation has retired");
        }
        current.settings_session = None;
        current.settings_generation = generation;
        let session = Uuid::new_v4();
        current.settings_session = Some(session);
        Ok(session)
    }

    pub(crate) fn retire_settings(&self, generation: Option<u32>) {
        let mut current = self.current.lock();
        if let Some(generation) = generation {
            current.retired_through = current.retired_through.max(generation);
            if generation != current.settings_generation {
                return;
            }
        }
        current.settings_session = None;
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn fence_settings_for_quit(&self) {
        let mut current = self.current.lock();
        current.quitting = true;
        current.settings_session = None;
        self.observation.send_replace(None);
    }

    #[cfg(windows)]
    pub(crate) async fn wait_for_observation_retirement(&self) -> bool {
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            self.observation_connection.lock(),
        )
        .await
        .is_ok()
            && !self
                .observation_unconfirmed
                .load(std::sync::atomic::Ordering::Acquire)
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
        let storage = self
            .storage()
            .map_err(|_| "Frontend preferences could not be saved")?;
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
        if changed {
            #[cfg(any(target_os = "macos", windows))]
            self.observation.send_replace(None);
            current.settings_session = None;
        }
        *current = Selection {
            selected_target_id: Some(target),
            revision,
            last_view: current.last_view,
            settings_session: current.settings_session,
            settings_generation: current.settings_generation,
            retired_through: current.retired_through,
            quitting: current.quitting,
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

#[cfg(any(target_os = "macos", windows))]
pub(crate) fn retire_observation(app: &AppHandle) {
    if let Some(state) = app.try_state::<FrontendPreferences>() {
        let _selection = state.current.lock();
        let epoch = app
            .state::<crate::client_state::DocumentGate>()
            .settings_epoch();
        if epoch.is_err() || epoch.is_ok_and(|epoch| state.observation_order.lock().0 < epoch) {
            state.observation.send_replace(None);
        }
    }
}

pub(crate) fn retire_settings(app: &AppHandle) {
    if let Some(preferences) = app.try_state::<FrontendPreferences>() {
        preferences.retire_settings(None);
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

pub(crate) fn settings_window_snapshot(
    window: &WebviewWindow,
) -> Result<(crate::settings::SettingsPresentationVisibility, u64), &'static str> {
    let revision = window.state::<crate::commands::process::PresentationRevision>();
    let document = window.state::<crate::client_state::DocumentGate>();
    let identity = (revision.current(), document.settings_epoch()?);
    if window.label() != "main" {
        return Err("Settings window is unavailable");
    }
    let visible = revision
        .window_visibility(window)
        .ok_or("Settings visibility is unavailable")?;
    if identity != (revision.current(), document.settings_epoch()?) {
        return Err("Settings presentation has changed");
    }
    Ok((
        crate::settings::SettingsPresentationVisibility {
            visible,
            revision: identity.0,
        },
        identity.1,
    ))
}

pub(crate) fn require_settings_window(
    window: &WebviewWindow,
    expected_revision: Option<u32>,
) -> Result<(u32, u64), &'static str> {
    let (visibility, document) = settings_window_snapshot(window)?;
    Ok((visibility.admit(expected_revision)?, document))
}

#[tauri::command]
pub(crate) fn open_frontend_settings(
    state: State<'_, FrontendPreferences>,
    window: WebviewWindow,
    view_generation: u32,
    presentation_revision: u32,
) -> Result<Uuid, &'static str> {
    let expected_revision = Some(presentation_revision);
    let presentation = require_settings_window(&window, expected_revision)?;
    let session = state.open_settings(view_generation)?;
    if require_settings_window(&window, expected_revision) != Ok(presentation) {
        state.retire_settings(Some(view_generation));
        return Err("Frontend Settings presentation has retired");
    }
    Ok(session)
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
    require_settings_window(&window, None)?;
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

    #[test]
    fn observation_delivery_keeps_one_hint_and_replaces_pending_state() {
        let mut delivery = ObservationDelivery::default();
        assert!(delivery.enqueue(json!({"kind":"state","revision":1})));
        assert!(!delivery.enqueue(json!({"kind":"state","revision":2})));
        assert!(!delivery.enqueue(json!({"kind":"history","entries":[1]})));
        assert_eq!(
            delivery.read(),
            [
                json!({"kind":"state","revision":2}),
                json!({"kind":"history","entries":[1]})
            ]
        );
        assert!(delivery.enqueue(json!({"kind":"state","revision":3})));
    }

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
                "version": 5,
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
        let root = directory.path().join("i");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: directory.path().join("f"),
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

        let first = preferences.open_settings(1).unwrap();
        let selected = preferences.select(first).unwrap();
        assert!(selected.selected && selected.changed);
        let current = *preferences.current.lock();
        assert_eq!(current.selected_target_id, Some(original));
        assert_eq!(current.revision, 1);
        assert!(preferences.select(first).is_err());
        let hidden = preferences.open_settings(2).unwrap();
        preferences.save_view(View::Observation).unwrap();
        assert!(preferences.select(hidden).is_err());
        let replaced = preferences.open_settings(3).unwrap();
        preferences.retire_settings(None);
        assert!(preferences.select(replaced).is_err());
        let reopened = preferences.open_settings(4).unwrap();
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
        let current = preferences.open_settings(5).unwrap();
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
        let file = paths.frontend_settings_root.join("config/frontend.json");
        let malformed = br#"{"format_version":1,"format_version":2}"#;
        std::fs::write(&file, malformed).unwrap();
        assert!(preferences.select(current).is_err());
        assert_eq!(std::fs::read(file).unwrap(), malformed);
    }
}

#[tauri::command]
pub(crate) async fn observe_frontend_dcs(
    state: State<'_, FrontendPreferences>,
    window: tauri::Webview,
    document_id: Option<String>,
    token: Uuid,
    attempt: u32,
    channel: tauri::ipc::Channel<()>,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        use crate::client_state::DocumentGate;
        let document = window
            .state::<DocumentGate>()
            .verify_frontend_document(&window, document_id)
            .await
            .map_err(|error| error.to_string())?;
        let (target, selection) = {
            let current = state.current.lock();
            if current.quitting {
                return Err("Frontend is shutting down.".into());
            }
            if window.state::<DocumentGate>().settings_epoch() != Ok(document) {
                return Err("DCS observation document has retired.".into());
            }
            let target = current
                .selected_target_id
                .ok_or("Select local Integration in Settings.")?;
            let mut order = state.observation_order.lock();
            if (document, attempt) <= *order {
                return Err("DCS observation attempt has retired.".into());
            }
            *order = (document, attempt);
            *state.observation_delivery.lock() = ObservationDelivery::default();
            state.observation.send_replace(Some(token));
            (target, state.observation.subscribe())
        };
        let _connection = state.observation_connection.lock().await;
        #[cfg(windows)]
        let mut receipt = ObservationReceipt {
            unconfirmed: &state.observation_unconfirmed,
            completed: false,
        };
        let result = kiki_runtime::application::integration::observe_dcs(
            &state.paths,
            target,
            selection.clone(),
            token,
            |value| {
                let _selected = state.current.lock();
                if *selection.borrow() != Some(token)
                    || window.state::<DocumentGate>().settings_epoch() != Ok(document)
                {
                    return false;
                }
                !state.observation_delivery.lock().enqueue(value) || channel.send(()).is_ok()
            },
        )
        .await;
        #[cfg(windows)]
        if !result
            .as_ref()
            .is_err_and(|error| error == "DCS observation local retirement unconfirmed.")
        {
            receipt.completed = true;
        }
        let _selection = state.current.lock();
        if *state.observation.borrow() == Some(token) {
            state.observation.send_replace(None);
            *state.observation_delivery.lock() = ObservationDelivery::default();
        }
        result
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = (state, window, document_id, token, attempt, channel);
        Err("Local Integration observation is unavailable on this platform.".into())
    }
}

#[tauri::command]
pub(crate) fn read_frontend_dcs(
    state: State<'_, FrontendPreferences>,
    window: tauri::Webview,
    token: Uuid,
) -> Result<Vec<serde_json::Value>, String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        let _selection = state.current.lock();
        let document = state.observation_order.lock().0;
        if window.label() == "main"
            && window
                .state::<crate::client_state::DocumentGate>()
                .settings_epoch()
                == Ok(document)
            && *state.observation.borrow() == Some(token)
        {
            return Ok(state.observation_delivery.lock().read());
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (state, window, token);
    Err("DCS observation has retired.".into())
}

#[tauri::command]
pub(crate) async fn stop_frontend_dcs(
    state: State<'_, FrontendPreferences>,
    window: tauri::Webview,
    document_id: Option<String>,
    token: Uuid,
    attempt: u32,
) -> Result<(), String> {
    #[cfg(any(target_os = "macos", windows))]
    {
        let gate = window.state::<crate::client_state::DocumentGate>();
        if let Ok(document) = gate.verify_frontend_document(&window, document_id).await {
            let _selection = state.current.lock();
            if gate.settings_epoch() != Ok(document) {
                return Ok(());
            }
            let mut order = state.observation_order.lock();
            *order = (*order).max((document, attempt));
            if *state.observation.borrow() == Some(token) {
                state.observation.send_replace(None);
                *state.observation_delivery.lock() = ObservationDelivery::default();
            }
        }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (state, window, document_id, token, attempt);
    Ok(())
}

#[cfg(all(test, windows))]
mod receipt_tests {
    use super::ObservationReceipt;
    use std::sync::atomic::{AtomicBool, Ordering};
    #[test]
    fn abandoned_observation_retains_unconfirmed_state() {
        let uncertain = AtomicBool::new(false);
        {
            let _receipt = ObservationReceipt {
                unconfirmed: &uncertain,
                completed: false,
            };
        }
        assert!(uncertain.load(Ordering::Acquire));
        {
            let _receipt = ObservationReceipt {
                unconfirmed: &uncertain,
                completed: true,
            };
        }
        assert!(uncertain.load(Ordering::Acquire));
    }
}

#[cfg(all(test, windows))]
mod prompt_storage_tests {
    use super::*;
    use kiki_core::paths::AppMode;

    #[test]
    fn frontend_prompt_storage_initializes_only_empty_files() {
        let profile = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let root = profile.path().join("integration");
        let frontend_root = profile.path().join("frontend");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: frontend_root.clone(),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        };
        let (preferences, _) = FrontendPreferences::load(paths.clone());
        preferences.storage().unwrap().replace(b"").unwrap();
        let session = preferences.open_settings(1).unwrap();
        let mut prompts = preferences.conversation_prompts(session, None).unwrap();
        assert!(prompts.snapshot("general").is_none());
        prompts.general.user_profile = "Synthetic profile".into();
        preferences
            .conversation_prompts(session, Some(prompts))
            .unwrap();
        assert!(frontend_root.join("config/frontend.json").is_file());
        assert!(!paths.config.join("frontend.json").exists());
        drop(preferences);

        let (preferences, _) = FrontendPreferences::load(paths);
        let session = preferences.open_settings(1).unwrap();
        let prompts = preferences.conversation_prompts(session, None).unwrap();
        assert_eq!(prompts.general.user_profile, "Synthetic profile");
        let source = preferences.prompt_source();
        assert!(source(Some(crate::client::ConversationMode::General)).unwrap().is_none());
        let sets = source(None).unwrap().unwrap();
        assert_eq!(sets["general"], serde_json::json!({}));
        assert!(!sets.to_string().contains("Synthetic profile"));

        for invalid in [
            br#"[1,null,null,null,{"last_view":"native"},{}]"#.as_slice(),
            br#"{
                "format_version":1,
                "selected_target_id":null,
                "input_device":null,
                "output_device":null,
                "presentation":{"last_view":"native"},
                "conversation_prompts":[]
            }"#
            .as_slice(),
        ] {
            preferences.storage().unwrap().replace(invalid).unwrap();
            assert!(preferences.conversation_prompts(session, None).is_err());
            assert!(preferences
                .conversation_prompts(session, Some(ConversationPrompts::default()))
                .is_err());
            assert_eq!(
                preferences.storage().unwrap().read().unwrap().as_deref(),
                Some(invalid)
            );
        }
    }
}
