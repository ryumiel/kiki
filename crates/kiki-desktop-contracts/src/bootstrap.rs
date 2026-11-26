use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    #[default]
    LocalRuntime,
    RioClient,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct BootstrapSnapshot {
    pub current_mode: Option<DeploymentMode>,
    pub pending_restart_mode: Option<DeploymentMode>,
    pub restart_required: bool,
    pub error: Option<String>,
    pub config_path: String,
}
