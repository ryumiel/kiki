use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(tag = "action", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
pub enum ConfirmationOperation {
    Availability,
    Get,
    Set { value: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
// Native transport is macOS-only; retain modes in the all-platform DTO shape.
pub enum ConversationMode {
    Dcs,
    General,
    Training,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum TranscriptRole {
    Pilot,
    Rio,
    Tower,
    Instructor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct TranscriptEntry {
    pub id: String,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub role: TranscriptRole,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ClientSnapshot {
    pub endpoint: String,
    pub service_ready: bool,
    pub authorized: bool,
    pub provider_ready: bool,
    pub input_ready: bool,
    pub output_ready: bool,
    pub core_ready: bool,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub conversation_mode: Option<ConversationMode>,
    pub core_applicable: Option<bool>,
    pub operation_active: bool,
    pub operation_generation: u32,
    pub ptt_pressed: bool,
    pub selected_input: Option<String>,
    pub selected_output: Option<String>,
    pub available_inputs: Vec<String>,
    pub available_outputs: Vec<String>,
    pub device_names: std::collections::BTreeMap<String, String>,
    #[cfg_attr(feature = "typegen", ts(inline))]
    pub transcript: Vec<TranscriptEntry>,
    pub observed_actions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", ts(optional))]
    pub shared_conversation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", ts(optional, inline))]
    pub shared_voice_role: Option<crate::voice_handoff::VoiceRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", ts(optional))]
    pub shared_activity: Option<crate::activity::Snapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", ts(optional))]
    pub general_definition_required: Option<bool>,
    pub recovery: String,
    pub restart_required: bool,
}

/// Identity of a native state observation. A change retires old callbacks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct NativeStateIdentity {
    pub target_id: String,
    pub worker_instance_id: String,
    /// None means no authenticated Rio attachment, not General or Training.
    pub rio_attachment_id: Option<String>,
    pub connection_id: String,
    pub subscription_id: String,
}

/// Acknowledges source registration after the UI listener is installed. This
/// observation-only acknowledgement grants no device or conversation authority.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct NativeStateSubscription {
    pub identity: NativeStateIdentity,
}

/// Current native UI state at one serialized owner revision. Subscription
/// reads use this shape. Revisions compare only under identical
/// identity. Exhaustion retires the identity before another publication.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct NativeStateEnvelope {
    pub identity: NativeStateIdentity,
    pub revision: u32,
    pub snapshot: ClientSnapshot,
}

/// Unordered notifications carry no replacement state. Consumers coalesce a
/// fresh query and retain dirty invalidations arriving during that query.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct NativeStateInvalidation {
    pub identity: NativeStateIdentity,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum NativeOwnedEffectKind {
    Start,
    Press,
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
#[serde(tag = "action", rename_all = "lowercase")]
#[serde(deny_unknown_fields)]
pub enum NativeOwnedEffectRequest {
    Reserve { effect: NativeOwnedEffectKind },
    Begin { token: String },
    Cleanup { token: String },
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct NativeOwnedEffectReservation {
    pub token: String,
}
