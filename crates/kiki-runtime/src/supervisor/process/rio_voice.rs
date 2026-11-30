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

        let inherited = RioPreferences::read(&other_owner).unwrap();
        assert_eq!(RioPreferences::read(&owner).unwrap(), inherited);
        let synthetic_path = root.join("fixture auth.json");
        for provider in [RioProvider::OpenAi, RioProvider::Grok] {
            let preferences = RioPreferences {
                provider,
                openai_auth_path: Some(synthetic_path.clone()),
            };
            preferences.save(&owner).unwrap();
            assert_eq!(RioPreferences::read(&owner).unwrap(), preferences);
        }
        assert_eq!(RioPreferences::read(&other_owner).unwrap(), inherited);
        assert_eq!(std::fs::read(settings).unwrap(), saved);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_legacy_openai_environment_reaches_the_owned_command() {
        const FIXTURE: &str = "KIKI_TEST_LEGACY_OPENAI_PREFERENCES";
        const AUTH: &str = "/private/fixture/absent-auth.json";
        if std::env::var_os(FIXTURE).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "supervisor::process::rio_voice::tests::macos_legacy_openai_environment_reaches_the_owned_command",
                    "--test-threads=1",
                ])
                .env(FIXTURE, "1")
                .env("RIO_PROVIDER", "openai")
                .env("RIO_CODEX_AUTH_PATH", AUTH)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        }

        use crate::supervisor::process::{owned_rio, RioForegroundMode};
        let (_profile, root, owner) = profile();
        assert!(owner.read_rio_preferences().unwrap().is_none());
        let restored = RioPreferences::read(&owner).unwrap();
        let command = owned_rio::command(
            &root.join("fixture-go-rio"),
            RioForegroundMode::Dcs,
            &restored,
            None,
            Some("fixture-ipc-token"),
        )
        .unwrap();
        let args = command.get_args().collect::<Vec<_>>();
        assert!(args.windows(2).any(|pair| pair == ["-provider", "openai"]));
        assert!(command.get_envs().any(|(key, value)| {
            key == "RIO_CODEX_AUTH_PATH" && value == Some(std::ffi::OsStr::new(AUTH))
        }));
        assert!(owner.read_rio_preferences().unwrap().is_none());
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
        let stored = owner
            .read_rio_preferences()
            .map_err(|_| ProcessError::RioPreferencesUnavailable)?
            .map(|bytes| {
                serde_json::from_slice::<Self>(&bytes)
                    .map_err(|_| ProcessError::RioPreferencesUnavailable)
            })
            .transpose()?;
        #[cfg(target_os = "macos")]
        let preferences = macos_preferences(stored, std::env::var_os::<&str>);
        #[cfg(not(target_os = "macos"))]
        let preferences = stored.unwrap_or_default();
        Ok(preferences.with_default_auth_path())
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

#[cfg(target_os = "macos")]
fn macos_preferences(
    stored: Option<RioPreferences>,
    mut lookup: impl FnMut(&'static str) -> Option<std::ffi::OsString>,
) -> RioPreferences {
    stored.unwrap_or_else(|| {
        if lookup("RIO_PROVIDER").as_deref() == Some(std::ffi::OsStr::new("openai")) {
            RioPreferences {
                provider: RioProvider::OpenAi,
                openai_auth_path: lookup("RIO_CODEX_AUTH_PATH").map(PathBuf::from),
            }
        } else {
            RioPreferences::default()
        }
    })
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn macos_saved_preferences_override_legacy_openai_environment() {
    let read = |key| match key {
        "RIO_PROVIDER" => Some("openai".into()),
        "RIO_CODEX_AUTH_PATH" => Some("/private/fixture/auth.json".into()),
        _ => panic!("unexpected Rio environment lookup"),
    };
    let effective = macos_preferences(None, read);
    assert_eq!(effective.provider, RioProvider::OpenAi);
    assert_eq!(
        effective.openai_auth_path.as_deref(),
        Some(std::path::Path::new("/private/fixture/auth.json"))
    );
    let saved = RioPreferences::default();
    assert_eq!(
        macos_preferences(Some(saved.clone()), |_| panic!(
            "saved preferences are authoritative"
        )),
        saved
    );
    assert_eq!(
        macos_preferences(None, |key| {
            assert_eq!(key, "RIO_PROVIDER");
            None
        }),
        RioPreferences::default()
    );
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
