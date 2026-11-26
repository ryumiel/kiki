use serde::{Deserialize, Serialize};
#[cfg(test)]
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(test, derive(TS))]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    #[default]
    LocalRuntime,
    RioClient,
}

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(TS))]
pub struct BootstrapSnapshot {
    pub current_mode: Option<DeploymentMode>,
    pub pending_restart_mode: Option<DeploymentMode>,
    pub restart_required: bool,
    pub error: Option<String>,
    pub config_path: String,
}
