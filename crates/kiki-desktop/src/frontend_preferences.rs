use kiki_core::{
    configuration_storage::ExclusiveConfigurationRoot,
    frontend_preferences::{decode, View},
    paths::AppPaths,
};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::State;
use uuid::Uuid;

pub(crate) struct FrontendPreferences {
    paths: AppPaths,
    current: Mutex<Selection>,
}

#[derive(Clone, Copy, Default, Serialize)]
pub(crate) struct Selection {
    selected_target_id: Option<Uuid>,
    revision: u64,
    available: bool,
    last_view: Option<View>,
    #[serde(skip)]
    settings_open: bool,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct SelectionResult {
    selected: bool,
    changed: bool,
}

pub(crate) struct InitialPreferences {
    pub(crate) input: Option<String>,
    pub(crate) output: Option<String>,
}

impl FrontendPreferences {
    pub(crate) fn load(paths: AppPaths) -> (Self, InitialPreferences) {
        let preferences = ExclusiveConfigurationRoot::read_frontend_preferences(&paths.root)
            .ok()
            .and_then(|bytes| decode(bytes.as_deref()).ok());
        let current = preferences
            .as_ref()
            .map_or_else(Selection::default, |prefs| Selection {
                selected_target_id: prefs.selected_target_id,
                revision: 0,
                available: true,
                last_view: Some(prefs.presentation.last_view),
                settings_open: false,
            });
        let initial = preferences.map_or(
            InitialPreferences {
                input: None,
                output: None,
            },
            |prefs| InitialPreferences {
                input: prefs.input_device,
                output: prefs.output_device,
            },
        );
        (
            Self {
                paths,
                current: Mutex::new(current),
            },
            initial,
        )
    }

    pub(crate) fn save_view(&self, view: View) -> Result<(), &'static str> {
        let mut current = self.current.lock();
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

    pub(crate) fn save_devices(
        &self,
        input: Option<String>,
        output: Option<String>,
    ) -> Result<(), &'static str> {
        let _current = self.current.lock();
        let unavailable = |_| "Frontend preferences could not be saved";
        let storage = ExclusiveConfigurationRoot::frontend_preferences(&self.paths.root)
            .map_err(unavailable)?;
        let bytes = storage.read().map_err(unavailable)?;
        let mut preferences = decode(bytes.as_deref())?;
        if (
            preferences.input_device.as_ref(),
            preferences.output_device.as_ref(),
        ) == (input.as_ref(), output.as_ref())
        {
            return Ok(());
        }
        preferences.input_device = input;
        preferences.output_device = output;
        let bytes = serde_json::to_vec_pretty(&preferences)
            .map_err(|_| "Frontend preferences could not be saved")?;
        storage.replace(&bytes).map_err(unavailable)
    }

    fn select(&self) -> Result<SelectionResult, &'static str> {
        let mut current = self.current.lock();
        if !current.settings_open {
            return Err("Open Frontend Settings before selecting Integration");
        }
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
        let changed = current.selected_target_id != Some(target);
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
            available: true,
            last_view: current.last_view,
            settings_open: current.settings_open && !changed,
        };
        Ok(SelectionResult {
            selected: true,
            changed,
        })
    }
}

#[tauri::command]
pub(crate) fn get_frontend_selection(state: State<'_, FrontendPreferences>) -> Selection {
    *state.current.lock()
}

#[tauri::command]
pub(crate) fn save_frontend_view(
    state: State<'_, FrontendPreferences>,
    view: View,
) -> Result<(), &'static str> {
    state.save_view(view)
}

#[tauri::command]
pub(crate) fn frontend_settings_visibility(state: State<'_, FrontendPreferences>, visible: bool) {
    state.current.lock().settings_open = visible;
}

#[tauri::command]
pub(crate) fn select_local_integration_target(
    state: State<'_, FrontendPreferences>,
) -> Result<SelectionResult, &'static str> {
    state.select()
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use kiki_core::paths::AppMode;
    use kiki_runtime::{
        application::identity::{run_stopped_identity_action, IdentityAction},
        configuration::ConfigurationOwner,
    };

    #[test]
    fn bootstrap_selects_committed_target_under_separate_lock_and_reselects_after_rekey() {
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
        let (integration, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        let original = kiki_runtime::application::integration::local_target(&paths).unwrap();

        preferences.current.lock().settings_open = true;
        let selected = preferences.select().unwrap();
        assert!(selected.selected && selected.changed);
        let current = *preferences.current.lock();
        assert_eq!(current.selected_target_id, Some(original));
        assert_eq!(current.revision, 1);
        assert!(preferences.select().is_err());
        preferences.current.lock().settings_open = true;
        assert!(!preferences.select().unwrap().changed);
        drop(integration);

        let replacement = run_stopped_identity_action(
            &paths,
            IdentityAction::ResetAndRekey {
                expected_target: Some(original),
            },
        )
        .unwrap();
        assert!(preferences.select().unwrap().changed);
        let selected = *preferences.current.lock();
        assert_eq!(selected.selected_target_id, Some(replacement));
        assert_eq!(selected.revision, 2);
        let file = paths.config.join("frontend.json");
        let malformed = br#"{"format_version":1,"format_version":2}"#;
        std::fs::write(&file, malformed).unwrap();
        assert!(preferences.select().is_err());
        assert_eq!(std::fs::read(file).unwrap(), malformed);
    }
}
