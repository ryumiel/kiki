use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum RioProvider {
    #[default]
    Grok,
    #[serde(rename = "openai")]
    OpenAi,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct RioPreferences {
    pub provider: RioProvider,
    #[serde(default)]
    pub openai_auth_path: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum RioVoiceState {
    Starting,
    WaitingForAudio,
    Ready,
    #[serde(rename = "openai_auth_required")]
    OpenAiAuthRequired,
    GrokKeyRequired,
    ProviderUnavailable,
    ProcessExited,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct RioVoiceStatus {
    pub launch: String,
    pub provider: RioProvider,
    pub state: RioVoiceState,
}
