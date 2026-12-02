use crate::configuration::{
    ConfigurationCommit, ConfigurationDocument, ConfigurationResource, ConfigurationSnapshot,
    ConfigurationUpdate, CredentialStatus,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum TemporarySettingsKind {
    CaptureTest,
    BindingListen,
    SamplePlayback,
    VrPreview,
    VrHeadsetDemo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsSelection {
    pub id: String,
    pub generation: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "parameters", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum TemporarySettingsParameters {
    CaptureTest {
        input: SettingsSelection,
    },
    BindingListen {
        gamepad: SettingsSelection,
        aircraft_key: String,
        slot: crate::ptt::PttTxSlot,
        draft_id: String,
        expected_revision: String,
    },
    SamplePlayback {
        output: SettingsSelection,
        sample: SettingsSelection,
    },
    VrPreview {
        draft_id: String,
        #[cfg_attr(feature = "typegen", ts(as = "crate::settings::VrSettingsCompat"))]
        settings: serde_json::Value,
    },
    VrHeadsetDemo {
        draft_id: String,
        #[cfg_attr(feature = "typegen", ts(as = "crate::settings::VrSettingsCompat"))]
        settings: serde_json::Value,
    },
}

impl TemporarySettingsParameters {
    pub fn kind(&self) -> TemporarySettingsKind {
        match self {
            Self::CaptureTest { .. } => TemporarySettingsKind::CaptureTest,
            Self::BindingListen { .. } => TemporarySettingsKind::BindingListen,
            Self::SamplePlayback { .. } => TemporarySettingsKind::SamplePlayback,
            Self::VrPreview { .. } => TemporarySettingsKind::VrPreview,
            Self::VrHeadsetDemo { .. } => TemporarySettingsKind::VrHeadsetDemo,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsSessionCode {
    Unsupported,
    Unavailable,
    Busy,
    CleanupUnconfirmed,
    InvalidRequest,
    StaleRevision,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsLease {
    pub lease_id: String,
    pub acquire_request_id: String,
    pub admission: LeaseAdmission,
    pub kind: TemporarySettingsKind,
    pub remaining_ms: u32,
    pub maximum_remaining_ms: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum LeaseAdmission {
    Accepted,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum LeaseState {
    Starting,
    Running,
    Retiring,
    Retired,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum LeaseOutcome {
    Pending,
    Succeeded,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum LeaseReason {
    UserCancel,
    ViewRetired,
    Disconnected,
    Expired,
    RuntimeRetired,
    Quit,
    DeviceUnavailable,
    NativeFailed,
}

impl LeaseReason {
    pub fn outcome(self) -> LeaseOutcome {
        match self {
            Self::DeviceUnavailable | Self::NativeFailed => LeaseOutcome::Failed,
            _ => LeaseOutcome::Cancelled,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum LeaseCleanup {
    NotStarted,
    Pending,
    Confirmed,
    Unconfirmed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct LeaseStatus {
    pub lease_id: String,
    pub acquire_request_id: String,
    pub kind: TemporarySettingsKind,
    pub state: LeaseState,
    pub outcome: LeaseOutcome,
    pub reason: Option<LeaseReason>,
    pub cleanup: LeaseCleanup,
    pub remaining_ms: u32,
    pub maximum_remaining_ms: u32,
    pub result: Option<LeaseResult>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum LeaseResult {
    Capture {
        rms: f32,
        peak: f32,
    },
    Binding {
        draft_id: String,
        aircraft_key: String,
        slot: crate::ptt::PttTxSlot,
        expected_revision: String,
        candidate: crate::ptt::PttBinding,
    },
    Sample {
        sample_id: String,
        output_id: String,
    },
    HeadsetDemo {
        draft_id: String,
        published: bool,
    },
    Vr {
        draft_id: String,
        rendered: bool,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct LeaseStatusSnapshot {
    #[cfg_attr(feature = "typegen", ts(type = "number"))]
    pub revision: u64,
    pub leases: Vec<LeaseStatus>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsChoiceCategory {
    Capabilities,
    AudioInput,
    AudioOutput,
    Gamepad,
    VoiceSample,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsAdmissionHealth {
    Available,
    Busy,
    CleanupUnconfirmed,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsChoiceAvailability {
    Available,
    Unavailable,
    Busy,
    CleanupUnconfirmed,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SavedSelection {
    Name { name: String },
    WindowsEndpoint { endpoint_id: String },
    Ambiguous,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsChoice {
    pub id: String,
    pub label: String,
    pub is_default: bool,
    pub availability: SettingsChoiceAvailability,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", ts(optional))]
    pub saved_selection: Option<SavedSelection>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsChoices {
    pub category: SettingsChoiceCategory,
    pub generation: String,
    pub supported_kinds: Vec<TemporarySettingsKind>,
    pub admission_health: SettingsAdmissionHealth,
    pub entries: Vec<SettingsChoice>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsAction {
    Read {
        resource: ConfigurationResource,
    },
    Update {
        update: ConfigurationUpdate,
    },
    ApplicationState {
        resource: Option<ConfigurationResource>,
        revision: Option<String>,
    },
    CredentialStatus {
        key: String,
    },
    ReplaceCredential {
        key: String,
        expected_revision: String,
        value: String,
    },
    RemoveCredential {
        key: String,
        expected_revision: String,
    },
    Acquire {
        parameters: TemporarySettingsParameters,
        acquire_request_id: String,
    },
    Choices {
        category: SettingsChoiceCategory,
    },
    LeaseRead {
        lease_id: Option<String>,
    },
    Renew {
        lease_id: String,
    },
    Release {
        lease_id: String,
    },
}

/// A scoped settings read carries provenance only when the owner supplies it.
#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsRead {
    pub resource: ConfigurationResource,
    pub revision: String,
    pub document: ConfigurationDocument,
    pub defaults: Option<bool>,
}

impl From<ConfigurationSnapshot> for SettingsRead {
    fn from(snapshot: ConfigurationSnapshot) -> Self {
        Self {
            resource: snapshot.resource,
            revision: snapshot.revision,
            document: snapshot.document,
            defaults: Some(snapshot.defaults),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "result", content = "value", rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum SettingsOutcome {
    Read(SettingsRead),
    Commit(ConfigurationCommit),
    ApplicationState(Vec<ConfigurationCommit>),
    CredentialStatus(CredentialStatus),
    Lease(SettingsLease),
    LeaseStatus(LeaseStatusSnapshot),
    Choices(SettingsChoices),
    Released,
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct SettingsSession {
    pub session_id: String,
    pub temporary: SettingsSessionCode,
}
