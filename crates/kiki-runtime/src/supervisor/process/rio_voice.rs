use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use uuid::Uuid;

use crate::configuration::ConfigurationOwner;
use crate::ProcessError;

pub use kiki_desktop_contracts::rio_voice::{
    RioPreferences, RioProvider, RioVoiceState, RioVoiceStatus,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn profile() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        Arc<ConfigurationOwner>,
    ) {
        use kiki_core::paths::{AppMode, AppPaths};

        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root: root.clone(),
        };
        use crate::application::{identity, integration::windows_tests::fixture};
        fixture::dir(&paths.root);
        fixture::dir(&paths.config);
        identity::run_stopped_identity_action(&paths, identity::IdentityAction::InitializeLegacy)
            .unwrap();
        let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        (temp, root, owner)
    }

    #[cfg(not(windows))]
    fn profile() -> (
        tempfile::TempDir,
        std::path::PathBuf,
        Arc<ConfigurationOwner>,
    ) {
        let temp = crate::configuration::test_fixture::storage_test_directory();
        let root = temp.path().to_owned();
        let owner = Arc::new(ConfigurationOwner::open(&root).unwrap());
        (temp, root, owner)
    }

    #[test]
    fn preferences_are_profile_local_and_leave_runtime_settings_untouched() {
        let (_profile, root, owner) = profile();
        let (_other, _, other_owner) = profile();
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        let settings = config.join("settings.json");
        let saved = br#"{"audio":{"output_volume":0.4},"ptt":{"binding":"fixture"}}"#;
        std::fs::write(&settings, saved).unwrap();

        assert_eq!(
            RioPreferences::read(&owner).unwrap().provider,
            RioProvider::Grok
        );
        let synthetic_path = root.join("fixture auth.json");
        for provider in [RioProvider::OpenAi, RioProvider::Grok] {
            let preferences = RioPreferences {
                provider,
                openai_auth_path: Some(synthetic_path.clone()),
            };
            preferences.save(&owner).unwrap();
            assert_eq!(RioPreferences::read(&owner).unwrap(), preferences);
        }
        assert_eq!(
            RioPreferences::read(&other_owner).unwrap(),
            RioPreferences::default().with_default_auth_path()
        );
        assert_eq!(std::fs::read(settings).unwrap(), saved);
    }

    #[test]
    fn status_requires_the_current_launch_and_provider() {
        let mut command = Command::new("unused");
        let launch = |cmd: &mut Command, provider| {
            RioVoiceLaunch::configure(
                cmd,
                &RioPreferences {
                    provider,
                    ..RioPreferences::default()
                },
            )
        };
        let first = launch(&mut command, RioProvider::Grok);
        let second = launch(&mut command, RioProvider::OpenAi);
        let third = launch(&mut command, RioProvider::Grok);

        let first_ready = format!(
            "KIKI_RIO_VOICE {} grok ready",
            first.status().unwrap().launch
        );
        assert!(!third.receive("ordinary logging"));
        assert!(first.receive(&first_ready));
        assert_eq!(first.status().unwrap().state, RioVoiceState::Ready);
        assert!(third.receive(&first_ready));
        assert!(second.receive(&format!(
            "KIKI_RIO_VOICE {} grok ready",
            second.status().unwrap().launch
        )));
        assert_eq!(third.status().unwrap().state, RioVoiceState::Starting);
        assert_eq!(second.status().unwrap().state, RioVoiceState::Starting);
        assert!(second.receive(&format!(
            "KIKI_RIO_VOICE {} openai openai_auth_required",
            second.status().unwrap().launch
        )));
        assert_eq!(
            second.status().unwrap().state,
            RioVoiceState::OpenAiAuthRequired
        );
        assert_eq!(
            serde_json::to_value(second.status()).unwrap()["state"],
            "openai_auth_required"
        );
        assert!(third.receive(&format!(
            "KIKI_RIO_VOICE {} grok waiting_for_audio",
            third.status().unwrap().launch
        )));
        assert_eq!(
            third.status().unwrap().state,
            RioVoiceState::WaitingForAudio
        );
    }
}

pub(super) fn provider_name(provider: RioProvider) -> &'static str {
    match provider {
        RioProvider::Grok => "grok",
        RioProvider::OpenAi => "openai",
    }
}

pub(super) trait RioPreferencesExt: Sized {
    fn with_default_auth_path(self) -> Self;
    fn read(owner: &ConfigurationOwner) -> Result<Self, ProcessError>;
    fn save(&self, owner: &ConfigurationOwner) -> Result<(), ProcessError>;
}

impl RioPreferencesExt for RioPreferences {
    fn with_default_auth_path(mut self) -> Self {
        if self.openai_auth_path.is_none() {
            let home_variable = if cfg!(target_os = "macos") {
                "HOME"
            } else {
                "USERPROFILE"
            };
            self.openai_auth_path = std::env::var_os(home_variable)
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join(".codex").join("auth.json"));
        }
        self
    }

    fn read(owner: &ConfigurationOwner) -> Result<Self, ProcessError> {
        let bytes = owner
            .read_rio_preferences()
            .map_err(|_| ProcessError::RioPreferencesUnavailable)?;
        bytes
            .map_or_else(
                || Ok(Self::default()),
                |bytes| {
                    serde_json::from_slice(&bytes)
                        .map_err(|_| ProcessError::RioPreferencesUnavailable)
                },
            )
            .map(Self::with_default_auth_path)
    }

    fn save(&self, owner: &ConfigurationOwner) -> Result<(), ProcessError> {
        if self
            .openai_auth_path
            .as_ref()
            .is_some_and(|path| !path.is_absolute())
        {
            return Err(ProcessError::RioOpenAiAuthPathNotAbsolute);
        }
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|_| ProcessError::RioPreferencesUnavailable)?;
        owner
            .replace_rio_preferences(&bytes)
            .map_err(|_| ProcessError::RioPreferencesUnavailable)
    }
}

struct VoiceLaunchSnapshot {
    launch: String,
    provider: RioProvider,
    state: Option<RioVoiceState>,
}

/// The status cell lives with exactly one owned child. Its stream reader can
/// drain after stop without touching the replacement child's state.
#[derive(Clone)]
pub(super) struct RioVoiceLaunch(
    Arc<Mutex<VoiceLaunchSnapshot>>,
    #[cfg(test)] Arc<tokio::sync::Notify>,
);

impl RioVoiceLaunch {
    pub(super) fn configure(command: &mut Command, preferences: &RioPreferences) -> Self {
        let id = Uuid::new_v4().to_string();
        command
            .env("RIO_CONVERSATION_MODE", "dcs")
            .env("RIO_CLOUD_SOURCE", "kiki_integration")
            .env("RIO_PROVIDER", provider_name(preferences.provider))
            .env("KIKI_RIO_VOICE_LAUNCH", &id)
            .env_remove("RIO_CODEX_AUTH_PATH");
        if preferences.provider == RioProvider::OpenAi {
            if let Some(path) = &preferences.openai_auth_path {
                command.env("RIO_CODEX_AUTH_PATH", path);
            }
        }
        Self::new(id, preferences.provider)
    }

    pub(super) fn new(launch: String, provider: RioProvider) -> Self {
        Self(
            Arc::new(Mutex::new(VoiceLaunchSnapshot {
                launch,
                provider,
                state: Some(RioVoiceState::Starting),
            })),
            #[cfg(test)]
            Arc::new(tokio::sync::Notify::new()),
        )
    }

    pub(super) fn status(&self) -> Option<RioVoiceStatus> {
        let status = self.0.lock().expect("Rio voice status lock");
        let state = status.state?;
        Some(RioVoiceStatus {
            launch: status.launch.clone(),
            provider: status.provider,
            state,
        })
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(super) fn publish(&self, update: super::VoiceStatusUpdate) {
        use super::VoiceStatusUpdate;
        let mut status = self.0.lock().expect("Rio voice status lock");
        match update {
            VoiceStatusUpdate::Clear => status.state = None,
            VoiceStatusUpdate::ClearReady if status.state == Some(RioVoiceState::Ready) => {
                status.state = None;
            }
            VoiceStatusUpdate::ClearReady => {}
            VoiceStatusUpdate::Report(state) => status.state = Some(state),
        }
    }

    #[cfg(test)]
    pub(super) fn state_changed(&self) -> &tokio::sync::Notify {
        &self.1
    }

    pub(super) fn stream_closed(&self) {
        self.0.lock().expect("Rio voice status lock").state = Some(RioVoiceState::ProcessExited);
        #[cfg(test)]
        self.1.notify_one();
    }

    /// Marker lines are private control data and never forwarded to the logs.
    pub(super) fn receive(&self, line: &str) -> bool {
        let Some(marker) = line.strip_prefix("KIKI_RIO_VOICE ") else {
            return false;
        };
        let mut fields = marker.split(' ');
        let (Some(launch), Some(provider), Some(state), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return true;
        };
        let mut status = self.0.lock().expect("Rio voice status lock");
        if launch == status.launch && provider == provider_name(status.provider) {
            status.state = Some(match state {
                "starting" => RioVoiceState::Starting,
                "waiting_for_audio" => RioVoiceState::WaitingForAudio,
                "ready" => RioVoiceState::Ready,
                "openai_auth_required" if status.provider == RioProvider::OpenAi => {
                    RioVoiceState::OpenAiAuthRequired
                }
                "grok_key_required" if status.provider == RioProvider::Grok => {
                    RioVoiceState::GrokKeyRequired
                }
                "provider_unavailable" => RioVoiceState::ProviderUnavailable,
                _ => return true,
            });
            #[cfg(test)]
            self.1.notify_one();
        }
        true
    }
}
