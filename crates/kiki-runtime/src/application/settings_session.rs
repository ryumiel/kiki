//! Temporary settings authority belongs to a visible presentation or a ready
//! administration subscription. The presentation generation is correlation.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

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

fn valid_settings_id(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= 128
}

impl SettingsSelection {
    fn valid(&self) -> bool {
        valid_settings_id(&self.id) && valid_settings_id(&self.generation)
    }
}

impl TemporarySettingsParameters {
    fn kind(&self) -> TemporarySettingsKind {
        match self {
            Self::CaptureTest { .. } => TemporarySettingsKind::CaptureTest,
            Self::BindingListen { .. } => TemporarySettingsKind::BindingListen,
            Self::SamplePlayback { .. } => TemporarySettingsKind::SamplePlayback,
            Self::VrPreview { .. } => TemporarySettingsKind::VrPreview,
            Self::VrHeadsetDemo { .. } => TemporarySettingsKind::VrHeadsetDemo,
        }
    }

    fn valid(&self) -> bool {
        match self {
            Self::CaptureTest { input } => input.valid(),
            Self::BindingListen {
                gamepad,
                aircraft_key,
                draft_id,
                expected_revision,
                ..
            } => {
                crate::configuration::valid_aircraft_key(aircraft_key)
                    && gamepad.valid()
                    && valid_settings_id(draft_id)
                    && valid_settings_id(expected_revision)
            }
            Self::SamplePlayback { output, sample } => output.valid() && sample.valid(),
            Self::VrPreview { draft_id, settings } | Self::VrHeadsetDemo { draft_id, settings } => {
                valid_settings_id(draft_id) && settings.is_object()
            }
        }
    }
}

/// Window-scoped admission. Callers serialize this with native hide, target
/// replacement, and publication of a ready session.
pub(super) struct ViewGate<T> {
    newest: u32,
    current: Option<View<T>>,
}

struct View<T> {
    generation: u32,
    id: Uuid,
    ready: Option<T>,
}

impl<T> Default for ViewGate<T> {
    fn default() -> Self {
        Self {
            newest: 0,
            current: None,
        }
    }
}

impl<T> ViewGate<T> {
    /// Register before any asynchronous work. Replacing a view returns the
    /// previous ready attachment for retirement outside the admission gate.
    pub(super) fn open(&mut self, generation: u32) -> Option<(Uuid, Option<T>)> {
        if generation <= self.newest {
            return None;
        }
        self.newest = generation;
        let id = Uuid::new_v4();
        let previous = self.current.replace(View {
            generation,
            id,
            ready: None,
        });
        Some((id, previous.and_then(|view| view.ready)))
    }

    pub(super) fn publish(&mut self, id: Uuid, ready: T) -> Result<(), T> {
        let Some(current) = self.current.as_mut().filter(|view| view.id == id) else {
            return Err(ready);
        };
        if current.ready.is_some() {
            return Err(ready);
        }
        current.ready = Some(ready);
        Ok(())
    }

    pub(super) fn get(&self, id: Uuid) -> Option<&T> {
        self.current
            .as_ref()
            .filter(|view| view.id == id)
            .and_then(|view| view.ready.as_ref())
    }

    pub(super) fn close(&mut self, id: Uuid) -> Option<T> {
        if self.current.as_ref().is_some_and(|view| view.id == id) {
            return self.hide();
        }
        None
    }

    pub(super) fn retire(&mut self, generation: u32) -> Option<T> {
        self.newest = self.newest.max(generation);
        if self
            .current
            .as_ref()
            .is_some_and(|view| view.generation == generation)
        {
            return self.hide();
        }
        None
    }

    pub(super) fn hide(&mut self) -> Option<T> {
        self.current.take().and_then(|view| view.ready)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_before_registration_or_readiness_discards_only_older_work() {
        let mut views = ViewGate::default();
        assert_eq!(views.retire(1), None);
        assert_eq!(views.open(1), None);
        let (second, _) = views.open(2).unwrap();
        assert_eq!(views.retire(1), None);
        views.publish(second, "second").unwrap();

        let (third, previous) = views.open(3).unwrap();
        assert_eq!(previous, Some("second"));
        assert_eq!(views.close(second), None);
        assert_eq!(views.retire(2), None);
        assert_eq!(views.hide(), None);
        assert_eq!(views.publish(third, "late"), Err("late"));
        assert_eq!(views.open(3), None);

        let (fourth, _) = views.open(4).unwrap();
        views.publish(fourth, "fourth").unwrap();
        assert_ne!(fourth, third);
        assert_eq!(views.get(fourth), Some(&"fourth"));
        assert_eq!(views.close(fourth), Some("fourth"));
        assert_eq!(views.close(fourth), None);
    }
}

use futures_util::future::BoxFuture;
#[cfg(any(any(target_os = "macos", windows), test))]
use kiki_api::integration_admin::Identity;
use kiki_api::integration_admin::Limits;
use parking_lot::Mutex;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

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
    fn outcome(self) -> LeaseOutcome {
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

type EnumerateChoices = dyn Fn(
        &mut dyn FnMut(SettingsChoice) -> Result<(), SettingsSessionCode>,
    ) -> Result<String, SettingsSessionCode>
    + Send
    + Sync;

const MAX_STATUS_REVISION: u64 = (1 << 53) - 1;

pub(crate) fn choice_entry_budget(limits: &Limits) -> usize {
    // Reserve room for bounded scope IDs, escaping, and reply keys.
    const ENVELOPE_BYTES: usize = 8192;
    limits
        .max_frame_bytes_including_lf
        .saturating_sub(ENVELOPE_BYTES)
}

pub(crate) fn choice_entry_bytes(entry: &SettingsChoice) -> Result<usize, SettingsSessionCode> {
    if !valid_settings_id(&entry.id) || entry.label.is_empty() || entry.label.chars().count() > 256
    {
        return Err(SettingsSessionCode::Unavailable);
    }
    if let Some(SavedSelection::Name { name }) = &entry.saved_selection {
        if name.is_empty() || name.chars().count() > 256 {
            return Err(SettingsSessionCode::Unavailable);
        }
    }
    serde_json::to_vec(entry)
        .map(|json| json.len() + 1)
        .map_err(|_| SettingsSessionCode::Unavailable)
}

pub enum TemporaryDeviceCompletion {
    Succeeded(LeaseResult),
    Cancelled,
}

/// Owner-controlled admission for the final native activation/publication step.
/// Clones may travel with blocking or queued work; none can reopen a retired lease.
#[derive(Clone)]
pub struct TemporaryActivation(Arc<Mutex<watch::Sender<Option<Instant>>>>);

impl TemporaryActivation {
    fn new(deadline: watch::Sender<Option<Instant>>) -> Self {
        Self(Arc::new(Mutex::new(deadline)))
    }

    /// Serialize a short synchronous activation with revocation. Do native
    /// allocation, queue waits and cleanup outside this closure. Never await,
    /// reenter this handle, or call settings-owner APIs from the closure.
    /// For a backend with a private command queue, this fences submission, not
    /// its later physical execution. Retain custody through native retirement.
    pub fn activate<T>(&self, activate: impl FnOnce() -> T) -> Result<T, SettingsSessionCode> {
        let deadline = self.0.lock();
        if deadline
            .borrow()
            .is_none_or(|until| until <= Instant::now())
        {
            return Err(SettingsSessionCode::Unavailable);
        }
        let result = activate();
        drop(deadline);
        Ok(result)
    }

    fn close(&self) -> Option<Instant> {
        self.0.lock().send_replace(None)
    }

    fn renew(&self, span: Duration, maximum: Instant) -> Result<Instant, SettingsSessionCode> {
        let deadline = self.0.lock();
        // Contention may have crossed expiry. Sample time only after the lock.
        let now = Instant::now();
        let current = deadline
            .borrow()
            .filter(|until| *until > now)
            .ok_or(SettingsSessionCode::Unavailable)?;
        let renewed = current.max((now + span).min(maximum));
        deadline.send_replace(Some(renewed));
        Ok(renewed)
    }
}

/// In-process native-adapter tests use the real fence without opening storage
/// or an administration endpoint. Production creation and revocation stay private.
#[cfg(test)]
pub(crate) fn temporary_activation_fixture(
    span: Duration,
) -> (TemporaryActivation, impl FnOnce() + Send) {
    let activation = TemporaryActivation::new(watch::channel(Some(Instant::now() + span)).0);
    let revocation = activation.clone();
    (activation, move || {
        let _ = revocation.close();
    })
}

/// Preparation allocates only an isolated cleanup handle. The handle must
/// remain sufficient to stop the operation if start is cancelled mid-poll.
pub trait TemporaryDevice: Send {
    /// Retain the activation handle with any queued/blocking work and use it
    /// at the actual native effect, not merely when scheduling that work.
    fn start(
        &mut self,
        activation: TemporaryActivation,
    ) -> BoxFuture<'_, Result<(), SettingsSessionCode>>;
    fn observe<'a>(
        &'a mut self,
        _report: &'a mut (dyn FnMut(LeaseResult) + Send),
    ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, SettingsSessionCode>> {
        Box::pin(std::future::pending())
    }

    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>>;

    /// Observe a late native retirement after an unconfirmed cleanup receipt.
    fn confirm_retirement(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(std::future::pending())
    }
}

type ValidateDevice =
    dyn Fn(&TemporarySettingsParameters) -> Result<(), SettingsSessionCode> + Send + Sync;

type PrepareDevice = dyn Fn(&TemporarySettingsParameters) -> Result<Box<dyn TemporaryDevice>, SettingsSessionCode>
    + Send
    + Sync;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SessionScope {
    Local(Uuid),
    #[cfg(any(any(target_os = "macos", windows), test))]
    Remote {
        identity: Identity,
        admission: Uuid,
    },
}

enum LeaseResultScope {
    Capture,
    Binding {
        draft_id: String,
        aircraft_key: String,
        slot: crate::ptt::PttTxSlot,
        expected_revision: String,
    },
    Sample {
        output_id: String,
        sample_id: String,
    },
    HeadsetDemo {
        draft_id: String,
    },
    Vr {
        draft_id: String,
    },
}

impl From<TemporarySettingsParameters> for LeaseResultScope {
    fn from(parameters: TemporarySettingsParameters) -> Self {
        match parameters {
            TemporarySettingsParameters::CaptureTest { .. } => Self::Capture,
            TemporarySettingsParameters::BindingListen {
                draft_id,
                aircraft_key,
                slot,
                expected_revision,
                ..
            } => Self::Binding {
                draft_id,
                aircraft_key,
                slot,
                expected_revision,
            },
            TemporarySettingsParameters::SamplePlayback { output, sample } => Self::Sample {
                output_id: output.id,
                sample_id: sample.id,
            },
            TemporarySettingsParameters::VrPreview { draft_id, .. } => Self::Vr { draft_id },
            TemporarySettingsParameters::VrHeadsetDemo { draft_id, .. } => {
                Self::HeadsetDemo { draft_id }
            }
        }
    }
}

impl LeaseResultScope {
    fn matches_progress(&self, result: &LeaseResult) -> bool {
        match (self, result) {
            (
                Self::HeadsetDemo { draft_id },
                LeaseResult::HeadsetDemo {
                    draft_id: observed, ..
                },
            ) => draft_id == observed,
            (Self::Capture, LeaseResult::Capture { rms, peak }) => {
                (0.0..=1.0).contains(rms) && (0.0..=1.0).contains(peak)
            }
            (
                Self::Vr { draft_id },
                LeaseResult::Vr {
                    draft_id: observed, ..
                },
            ) => draft_id == observed,
            _ => false,
        }
    }

    fn matches_completion(&self, result: &LeaseResult) -> bool {
        match (self, result) {
            (
                Self::Binding {
                    draft_id,
                    aircraft_key,
                    slot,
                    expected_revision,
                },
                LeaseResult::Binding {
                    draft_id: observed_draft,
                    aircraft_key: observed_aircraft,
                    slot: observed_slot,
                    expected_revision: observed_revision,
                    candidate,
                },
            ) => {
                draft_id == observed_draft
                    && aircraft_key == observed_aircraft
                    && slot == observed_slot
                    && expected_revision == observed_revision
                    && crate::configuration::valid_ptt_binding_fields(
                        &candidate.button.device_name,
                        &candidate.display_name,
                        candidate.button.device_uuid.as_deref(),
                    )
            }
            (
                Self::Sample {
                    output_id,
                    sample_id,
                },
                LeaseResult::Sample {
                    output_id: observed_output,
                    sample_id: observed_sample,
                },
            ) => output_id == observed_output && sample_id == observed_sample,
            _ => false,
        }
    }
}

struct Operation {
    scope: SessionScope,
    acquire_request_id: String,
    runtime: Option<String>,
    kind: TemporarySettingsKind,
    maximum: Instant,
    deadline: watch::Sender<Option<Instant>>,
    activation: TemporaryActivation,
    ready: bool,
    reason: Option<LeaseReason>,
    succeeded: bool,
    result: Option<LeaseResult>,
    result_scope: LeaseResultScope,
    cleanup: watch::Receiver<Option<Result<(), SettingsSessionCode>>>,
    quarantined: bool,
}

#[derive(Default)]
struct State {
    local: ViewGate<()>,
    #[cfg(any(any(target_os = "macos", windows), test))]
    remote: HashMap<String, SessionScope>,
    operations: HashMap<Uuid, Operation>,
    retired: VecDeque<Uuid>,
    revision: u64,
    runtime_retirement: Uuid,
    stopped: bool,
    application: Weak<super::DesktopApplication>,
}

#[derive(Default)]
pub struct SettingsAdapters {
    #[cfg(windows)]
    pub(super) headset_demo_application: Arc<Mutex<Weak<super::DesktopApplication>>>,
    devices: HashMap<TemporarySettingsKind, RegisteredDevice>,
    providers: HashMap<SettingsChoiceCategory, Box<EnumerateChoices>>,
    #[cfg(all(windows, feature = "audio-hardware"))]
    pub(crate) audio: Option<Arc<crate::audio::IntegrationAudio>>,
}

struct RegisteredDevice {
    validate: Box<ValidateDevice>,
    prepare: Box<PrepareDevice>,
}

impl SettingsAdapters {
    #[cfg(all(windows, feature = "audio-hardware"))]
    pub fn register_integration_audio(&mut self) -> Result<(), SettingsSessionCode> {
        let audio = Arc::new(crate::audio::IntegrationAudio::new());
        audio.register(self)?;
        self.audio = Some(audio);
        Ok(())
    }
    #[cfg(windows)]
    pub fn register_vr_preview(&mut self) -> Result<(), SettingsSessionCode> {
        super::vr_preview::register(self)?;
        super::vr_headset_demo::register(self)
    }

    pub fn register_device(
        &mut self,
        kind: TemporarySettingsKind,
        validate: impl Fn(&TemporarySettingsParameters) -> Result<(), SettingsSessionCode>
            + Send
            + Sync
            + 'static,
        prepare: impl Fn(
                &TemporarySettingsParameters,
            ) -> Result<Box<dyn TemporaryDevice>, SettingsSessionCode>
            + Send
            + Sync
            + 'static,
    ) -> Result<(), SettingsSessionCode> {
        match self.devices.entry(kind) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(RegisteredDevice {
                    validate: Box::new(validate),
                    prepare: Box::new(prepare),
                });
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                Err(SettingsSessionCode::InvalidRequest)
            }
        }
    }

    pub fn register_choices(
        &mut self,
        category: SettingsChoiceCategory,
        enumerate: impl Fn(
                &mut dyn FnMut(SettingsChoice) -> Result<(), SettingsSessionCode>,
            ) -> Result<String, SettingsSessionCode>
            + Send
            + Sync
            + 'static,
    ) -> Result<(), SettingsSessionCode> {
        if category == SettingsChoiceCategory::Capabilities {
            return Err(SettingsSessionCode::InvalidRequest);
        }
        match self.providers.entry(category) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(Box::new(enumerate));
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                Err(SettingsSessionCode::InvalidRequest)
            }
        }
    }
}

pub(super) struct SettingsSessionOwner {
    state: Mutex<State>,
    adapters: SettingsAdapters,
    vr_admission: tokio::sync::Mutex<()>,
    supported_kinds: Vec<TemporarySettingsKind>,
    capability_generation: Uuid,
    limits: Limits,
}

impl Default for SettingsSessionOwner {
    fn default() -> Self {
        Self::new(SettingsAdapters::default())
    }
}

impl SettingsSessionOwner {
    #[cfg(all(windows, feature = "audio-hardware"))]
    pub(super) fn audio(&self) -> Option<Arc<crate::audio::IntegrationAudio>> {
        self.adapters.audio.clone()
    }

    pub(super) fn new(adapters: SettingsAdapters) -> Self {
        let supported_kinds = [
            TemporarySettingsKind::CaptureTest,
            TemporarySettingsKind::BindingListen,
            TemporarySettingsKind::SamplePlayback,
            TemporarySettingsKind::VrPreview,
            TemporarySettingsKind::VrHeadsetDemo,
        ]
        .into_iter()
        .filter(|kind| adapters.devices.contains_key(kind))
        .collect();
        Self {
            state: Mutex::default(),
            adapters,
            vr_admission: tokio::sync::Mutex::new(()),
            supported_kinds,
            capability_generation: Uuid::new_v4(),
            limits: Limits::default(),
        }
    }
}

impl State {
    fn runtime_identity(&self) -> Option<String> {
        let application = self.application.upgrade()?;
        Some(application.wiring()?.runtime_instance_id.clone())
    }

    fn active(&self, scope: &SessionScope) -> bool {
        !self.stopped
            && match scope {
                SessionScope::Local(id) => self.local.get(*id).is_some(),
                #[cfg(any(any(target_os = "macos", windows), test))]
                SessionScope::Remote { identity, .. } => {
                    self.remote.get(&identity.connection_id) == Some(scope)
                }
            }
    }

    fn fence(&mut self, reason: LeaseReason, revoke: impl Fn(&SessionScope) -> bool) {
        let mut changed = false;
        for operation in self.operations.values_mut().filter(|op| revoke(&op.scope)) {
            changed |= operation.revoke(reason);
        }
        if changed {
            self.advance_revision();
        }
    }

    fn advance_revision(&mut self) {
        if self.revision < MAX_STATUS_REVISION {
            self.revision += 1;
        }
        if self.revision == MAX_STATUS_REVISION && !self.stopped {
            self.stopped = true;
            for operation in self.operations.values_mut() {
                operation.revoke(LeaseReason::RuntimeRetired);
            }
        }
    }
}

impl Operation {
    fn revoke(&mut self, reason: LeaseReason) -> bool {
        let deadline = self.activation.close();
        if self.reason.is_some() || self.succeeded {
            return false;
        }
        let elapsed = deadline.is_some_and(|until| until <= Instant::now());
        self.reason = Some(if elapsed {
            LeaseReason::Expired
        } else {
            reason
        });
        true
    }

    fn status(&self, id: Uuid, now: Instant) -> LeaseStatus {
        let deadline = (*self.deadline.borrow()).filter(|until| *until > now);
        let reason = self.reason;
        let (state, cleanup) = match *self.cleanup.borrow() {
            Some(Ok(())) => (LeaseState::Retired, LeaseCleanup::Confirmed),
            Some(Err(_)) => (LeaseState::Retiring, LeaseCleanup::Unconfirmed),
            None if reason.is_some() || self.succeeded => {
                (LeaseState::Retiring, LeaseCleanup::Pending)
            }
            None if self.ready => (LeaseState::Running, LeaseCleanup::NotStarted),
            None => (LeaseState::Starting, LeaseCleanup::NotStarted),
        };
        LeaseStatus {
            lease_id: id.to_string(),
            acquire_request_id: self.acquire_request_id.clone(),
            kind: self.kind,
            state,
            outcome: if self.succeeded {
                LeaseOutcome::Succeeded
            } else {
                reason.map_or(LeaseOutcome::Pending, LeaseReason::outcome)
            },
            reason,
            cleanup,
            remaining_ms: deadline.map_or(0, |until| {
                until.saturating_duration_since(now).as_millis() as u32
            }),
            maximum_remaining_ms: self.maximum.saturating_duration_since(now).as_millis() as u32,
            result: self.result.clone(),
        }
    }
}

impl SettingsSessionOwner {
    pub(super) fn bind_application(&self, application: &Arc<super::DesktopApplication>) {
        self.state.lock().application = Arc::downgrade(application);
        #[cfg(windows)]
        {
            *self.adapters.headset_demo_application.lock() = Arc::downgrade(application);
        }
    }

    pub(super) fn local_active(&self, id: Uuid) -> bool {
        self.state.lock().active(&SessionScope::Local(id))
    }

    pub(super) fn open_local(&self, generation: u32) -> Result<Uuid, SettingsSessionCode> {
        let mut state = self.state.lock();
        if state.stopped {
            return Err(SettingsSessionCode::Unavailable);
        }
        let (id, _) = state
            .local
            .open(generation)
            .ok_or(SettingsSessionCode::Unavailable)?;
        state.fence(LeaseReason::ViewRetired, |scope| {
            matches!(scope, SessionScope::Local(_))
        });
        state
            .local
            .publish(id, ())
            .map_err(|_| SettingsSessionCode::Unavailable)?;
        Ok(id)
    }

    pub(super) fn retire_local(&self, generation: Option<u32>) {
        let mut state = self.state.lock();
        let retired = match generation {
            Some(generation) => state.local.retire(generation),
            None => state.local.hide(),
        };
        if retired.is_some() {
            state.fence(LeaseReason::ViewRetired, |scope| {
                matches!(scope, SessionScope::Local(_))
            });
        }
    }

    pub(super) fn close_local(&self, id: Uuid) {
        let mut state = self.state.lock();
        state.local.close(id);
        state.fence(LeaseReason::ViewRetired, |scope| {
            scope == &SessionScope::Local(id)
        });
    }

    #[cfg(any(any(target_os = "macos", windows), test))]
    pub(super) fn attach(
        &self,
        identity: &Identity,
        admission: Uuid,
    ) -> Result<(), SettingsSessionCode> {
        let mut state = self.state.lock();
        if state.stopped || state.remote.contains_key(&identity.connection_id) {
            return Err(SettingsSessionCode::Unavailable);
        }
        state.remote.insert(
            identity.connection_id.clone(),
            SessionScope::Remote {
                identity: identity.clone(),
                admission,
            },
        );
        Ok(())
    }

    #[cfg(any(any(target_os = "macos", windows), test))]
    pub(super) fn detach(&self, identity: &Identity, admission: Uuid) {
        let mut state = self.state.lock();
        let retired = SessionScope::Remote {
            identity: identity.clone(),
            admission,
        };
        if state.remote.get(&identity.connection_id) == Some(&retired) {
            state.remote.remove(&identity.connection_id);
            state.fence(LeaseReason::Disconnected, |scope| scope == &retired);
        }
    }

    pub(super) fn stop(&self) {
        let mut state = self.state.lock();
        state.stopped = true;
        state.local.hide();
        #[cfg(any(any(target_os = "macos", windows), test))]
        state.remote.clear();
        state.fence(LeaseReason::Quit, |_| true);
    }

    #[cfg(test)]
    pub(super) async fn wait_for_retirement(&self) -> bool {
        let operations: Vec<_> = self
            .state
            .lock()
            .operations
            .values()
            .map(|operation| operation.cleanup.clone())
            .collect();
        let cleanup =
            futures_util::future::join_all(operations.into_iter().map(|mut result| async move {
                result
                    .wait_for(Option::is_some)
                    .await
                    .is_ok_and(|result| *result == Some(Ok(())))
            }));
        tokio::time::timeout(
            Duration::from_millis(self.limits.cleanup_timeout_ms),
            cleanup,
        )
        .await
        .is_ok_and(|results| results.into_iter().all(|confirmed| confirmed))
    }

    pub(super) async fn confirm_retirement(&self) -> bool {
        let receipts: Vec<_> = self
            .state
            .lock()
            .operations
            .values()
            .map(|operation| operation.cleanup.clone())
            .collect();
        futures_util::future::join_all(receipts.into_iter().map(|mut receipt| async move {
            receipt
                .wait_for(|status| *status == Some(Ok(())))
                .await
                .is_ok()
        }))
        .await
        .into_iter()
        .all(|confirmed| confirmed)
    }

    pub(super) fn retire_runtime<R>(&self, retire: impl FnOnce() -> R) -> R {
        let mut state = self.state.lock();
        state.runtime_retirement = Uuid::new_v4();
        state.fence(LeaseReason::RuntimeRetired, |_| true);
        retire()
    }

    pub(super) async fn acquire_for_session(
        self: &Arc<Self>,
        scope: SessionScope,
        parameters: TemporarySettingsParameters,
        acquire_request_id: String,
    ) -> Result<SettingsLease, SettingsSessionCode> {
        let kind = parameters.kind();
        if !matches!(
            kind,
            TemporarySettingsKind::VrPreview | TemporarySettingsKind::VrHeadsetDemo
        ) {
            return self.acquire(scope, parameters, acquire_request_id);
        }

        let _admission = self
            .vr_admission
            .try_lock()
            .map_err(|_| SettingsSessionCode::Busy)?;
        let (runtime_retirement, previous) = {
            let mut state = self.state.lock();
            Self::validate_acquisition(&state, &scope, &parameters, &acquire_request_id)?;
            let adapter = self
                .adapters
                .devices
                .get(&kind)
                .ok_or(SettingsSessionCode::Unsupported)?;
            (adapter.validate)(&parameters)?;
            let active = state.operations.values_mut().find(|operation| {
                operation.kind == kind && *operation.cleanup.borrow() != Some(Ok(()))
            });
            let previous = if let Some(previous) = active {
                if previous.quarantined {
                    return Err(SettingsSessionCode::CleanupUnconfirmed);
                }
                if previous.scope != scope {
                    return Err(SettingsSessionCode::Busy);
                }
                let cleanup = previous.cleanup.clone();
                if previous.revoke(LeaseReason::UserCancel) {
                    state.advance_revision();
                }
                Some(cleanup)
            } else {
                None
            };
            (state.runtime_retirement, previous)
        };
        if let Some(mut cleanup) = previous {
            let budget = Duration::from_millis(self.limits.cleanup_timeout_ms);
            let confirmed = tokio::time::timeout(budget, cleanup.wait_for(Option::is_some))
                .await
                .is_ok_and(|value| value.is_ok_and(|receipt| *receipt == Some(Ok(()))));
            if !confirmed {
                return Err(SettingsSessionCode::CleanupUnconfirmed);
            }
        }
        let mut state = self.state.lock();
        if state.runtime_retirement != runtime_retirement {
            return Err(SettingsSessionCode::Unavailable);
        }
        self.acquire_locked(&mut state, scope, parameters, acquire_request_id)
    }

    fn validate_acquisition(
        state: &State,
        scope: &SessionScope,
        parameters: &TemporarySettingsParameters,
        acquire_request_id: &str,
    ) -> Result<(), SettingsSessionCode> {
        if !state.active(scope) {
            return Err(SettingsSessionCode::Unavailable);
        }
        if !valid_settings_id(acquire_request_id)
            || !parameters.valid()
            || state.operations.values().any(|operation| {
                &operation.scope == scope && operation.acquire_request_id == acquire_request_id
            })
        {
            return Err(SettingsSessionCode::InvalidRequest);
        }
        Ok(())
    }

    fn acquire(
        self: &Arc<Self>,
        scope: SessionScope,
        parameters: TemporarySettingsParameters,
        acquire_request_id: String,
    ) -> Result<SettingsLease, SettingsSessionCode> {
        self.acquire_locked(
            &mut self.state.lock(),
            scope,
            parameters,
            acquire_request_id,
        )
    }

    fn acquire_locked(
        self: &Arc<Self>,
        state: &mut State,
        scope: SessionScope,
        parameters: TemporarySettingsParameters,
        acquire_request_id: String,
    ) -> Result<SettingsLease, SettingsSessionCode> {
        Self::validate_acquisition(state, &scope, &parameters, &acquire_request_id)?;
        let kind = parameters.kind();
        if let Some(operation) = state
            .operations
            .values()
            .find(|op| op.kind == kind && *op.cleanup.borrow() != Some(Ok(())))
        {
            return Err(if operation.quarantined {
                SettingsSessionCode::CleanupUnconfirmed
            } else {
                SettingsSessionCode::Busy
            });
        }
        let at_capacity = state.operations.len() >= self.limits.max_retained_operations;
        if at_capacity && state.retired.is_empty() {
            return Err(SettingsSessionCode::Busy);
        }
        let adapter = self
            .adapters
            .devices
            .get(&kind)
            .ok_or(SettingsSessionCode::Unsupported)?;
        (adapter.validate)(&parameters)?;
        let device = (adapter.prepare)(&parameters)?;
        if at_capacity {
            let oldest = state
                .retired
                .pop_front()
                .expect("confirmed terminal record");
            state.operations.remove(&oldest);
        }
        let id = Uuid::new_v4();
        let now = Instant::now();
        let expires = now + self.lease_span();
        let (deadline, retirement) = watch::channel(Some(expires));
        let activation = TemporaryActivation::new(deadline.clone());
        let (finished, cleanup) = watch::channel(None);
        let runtime = state.runtime_identity();
        state.operations.insert(
            id,
            Operation {
                scope,
                acquire_request_id,
                runtime,
                kind,
                maximum: now + Duration::from_millis(self.limits.max_lease_acquisition_ms),
                deadline,
                activation: activation.clone(),
                ready: false,
                reason: None,
                succeeded: false,
                result: None,
                result_scope: parameters.into(),
                cleanup,
                quarantined: false,
            },
        );
        state.advance_revision();
        tokio::spawn(
            self.clone()
                .run(id, device, activation, retirement, finished),
        );
        Ok(lease(id, &state.operations[&id], expires, now))
    }

    fn lease_span(&self) -> Duration {
        Duration::from_millis(self.limits.temporary_lease_ms)
    }

    pub(super) fn renew(
        &self,
        scope: &SessionScope,
        id: Uuid,
    ) -> Result<SettingsLease, SettingsSessionCode> {
        let mut state = self.state.lock();
        if !state.active(scope) {
            return Err(SettingsSessionCode::Unavailable);
        }
        let operation = state
            .operations
            .get(&id)
            .filter(|op| {
                &op.scope == scope && !op.quarantined && op.runtime == state.runtime_identity()
            })
            .ok_or(SettingsSessionCode::Unavailable)?;
        let deadline = operation
            .activation
            .renew(self.lease_span(), operation.maximum)?;
        let receipt = lease(id, operation, deadline, Instant::now());
        state.advance_revision();
        Ok(receipt)
    }

    pub(super) fn release(
        &self,
        scope: &SessionScope,
        id: Uuid,
    ) -> Result<(), SettingsSessionCode> {
        let mut state = self.state.lock();
        if !state.active(scope) {
            return Err(SettingsSessionCode::Unavailable);
        }
        let operation = state
            .operations
            .get_mut(&id)
            .filter(|op| &op.scope == scope)
            .ok_or(SettingsSessionCode::Unavailable)?;
        if operation.revoke(LeaseReason::UserCancel) {
            state.advance_revision();
        }
        Ok(())
    }

    pub(super) fn choices(
        &self,
        scope: &SessionScope,
        category: SettingsChoiceCategory,
    ) -> Result<SettingsChoices, SettingsSessionCode> {
        let admission_health = {
            let state = self.state.lock();
            if !state.active(scope) {
                return Err(SettingsSessionCode::Unavailable);
            }
            let mut health = SettingsAdmissionHealth::Available;
            for operation in state.operations.values() {
                if *operation.cleanup.borrow() == Some(Ok(())) {
                    continue;
                }
                if operation.quarantined {
                    health = SettingsAdmissionHealth::CleanupUnconfirmed;
                    break;
                }
                health = SettingsAdmissionHealth::Busy;
            }
            health
        };

        let mut response = SettingsChoices {
            category,
            generation: self.capability_generation.to_string(),
            supported_kinds: self.supported_kinds.clone(),
            admission_health,
            entries: Vec::new(),
        };
        if category != SettingsChoiceCategory::Capabilities {
            let provider = self
                .adapters
                .providers
                .get(&category)
                .ok_or(SettingsSessionCode::Unsupported)?;
            let mut remaining = choice_entry_budget(&self.limits);
            let mut exceeded = false;
            response.generation = provider(&mut |entry| {
                if entry.saved_selection.is_some()
                    && !matches!(
                        category,
                        SettingsChoiceCategory::AudioInput | SettingsChoiceCategory::AudioOutput
                    )
                {
                    exceeded = true;
                    return Err(SettingsSessionCode::Unavailable);
                }
                let next = choice_entry_bytes(&entry)
                    .ok()
                    .and_then(|bytes| remaining.checked_sub(bytes));
                match next {
                    Some(next) if !exceeded => remaining = next,
                    _ => {
                        exceeded = true;
                        return Err(SettingsSessionCode::Unavailable);
                    }
                }
                response.entries.push(entry);
                Ok(())
            })?;
            if exceeded || !valid_settings_id(&response.generation) {
                return Err(SettingsSessionCode::Unavailable);
            }
        }
        if !self.state.lock().active(scope) {
            return Err(SettingsSessionCode::Unavailable);
        }
        Ok(response)
    }

    pub(super) fn lease_status(
        &self,
        scope: &SessionScope,
        id: Option<Uuid>,
    ) -> Result<LeaseStatusSnapshot, SettingsSessionCode> {
        let state = self.state.lock();
        if !state.active(scope) {
            return Err(SettingsSessionCode::Unavailable);
        }
        let now = Instant::now();
        let leases: Vec<_> = state
            .operations
            .iter()
            .filter(|(lease_id, operation)| {
                &operation.scope == scope && id.is_none_or(|id| id == **lease_id)
            })
            .map(|(id, operation)| operation.status(*id, now))
            .collect();
        if id.is_some() && leases.is_empty() {
            return Err(SettingsSessionCode::Unavailable);
        }
        Ok(LeaseStatusSnapshot {
            revision: state.revision,
            leases,
        })
    }

    fn revoke_operation(&self, id: Uuid, reason: LeaseReason) {
        let mut state = self.state.lock();
        if state
            .operations
            .get_mut(&id)
            .is_some_and(|operation| operation.revoke(reason))
        {
            state.advance_revision();
        }
    }

    async fn run(
        self: Arc<Self>,
        id: Uuid,
        mut device: Box<dyn TemporaryDevice>,
        activation: TemporaryActivation,
        mut retirement: watch::Receiver<Option<Instant>>,
        finished: watch::Sender<Option<Result<(), SettingsSessionCode>>>,
    ) {
        let cleanup_budget = Duration::from_millis(self.limits.cleanup_timeout_ms);
        let mut cleanup_deadline = None;
        let can_start = retirement
            .borrow()
            .is_some_and(|until| until > Instant::now());
        if can_start {
            let mut start = device.start(activation);
            let started = tokio::select! {
                biased;
                result = &mut start => match result {
                    Ok(()) => true,
                    Err(code) => {
                        let reason = if matches!(code, SettingsSessionCode::Unavailable) {
                            LeaseReason::DeviceUnavailable
                        } else {
                            LeaseReason::NativeFailed
                        };
                        self.revoke_operation(id, reason);
                        false
                    }
                },
                _ = expired(&mut retirement) => {
                    self.revoke_operation(id, LeaseReason::Expired);
                    let until = Instant::now() + cleanup_budget;
                    cleanup_deadline = Some(until);
                    if tokio::time::timeout_at(until, &mut start).await.is_err() {
                        self.mark_cleanup_unconfirmed(id, &finished);
                        let _ = (&mut start).await;
                    }
                    false
                }
            };
            drop(start);
            if started && self.mark_running(id) {
                let mut report = |result| self.report_progress(id, result);
                tokio::select! {
                    biased;
                    _ = expired(&mut retirement) => {}
                    completion = device.observe(&mut report) => {
                        self.receive_completion(id, completion);
                    }
                }
            }
        }
        // Revoke before cleanup. Renewal and reacquisition must fail while
        // cleanup is in progress, even after an adapter start error.
        self.revoke_operation(id, LeaseReason::Expired);
        let mut cleanup = device.cleanup();
        let result = match tokio::time::timeout_at(
            cleanup_deadline.unwrap_or_else(|| Instant::now() + cleanup_budget),
            &mut cleanup,
        )
        .await
        {
            Ok(result) => result,
            Err(_) => {
                self.mark_cleanup_unconfirmed(id, &finished);
                // The timeout bounds observation. Keep the same native
                // cleanup future alive so it can confirm retirement later.
                (&mut cleanup).await
            }
        };
        drop(cleanup);
        if result.is_err() {
            self.mark_cleanup_unconfirmed(id, &finished);
            device.confirm_retirement().await;
        }
        let mut state = self.state.lock();
        finished.send_replace(Some(Ok(())));
        state.retired.push_back(id);
        state.advance_revision();
    }

    fn report_progress(&self, id: Uuid, result: LeaseResult) {
        let mut state = self.state.lock();
        let operation = state
            .operations
            .get_mut(&id)
            .expect("worker owns reservation");
        if operation
            .deadline
            .borrow()
            .is_none_or(|until| until <= Instant::now())
        {
            return;
        }
        if operation.result_scope.matches_progress(&result) {
            operation.result = Some(result);
            state.advance_revision();
        }
    }

    fn receive_completion(
        &self,
        id: Uuid,
        completion: Result<TemporaryDeviceCompletion, SettingsSessionCode>,
    ) {
        let mut state = self.state.lock();
        let operation = state
            .operations
            .get_mut(&id)
            .expect("worker owns reservation");
        if operation
            .deadline
            .borrow()
            .is_none_or(|until| until <= Instant::now())
        {
            return;
        }
        match completion {
            Ok(TemporaryDeviceCompletion::Succeeded(result))
                if operation.result_scope.matches_completion(&result) =>
            {
                operation.result = Some(result);
                let _ = operation.activation.close();
                operation.succeeded = true;
            }
            Ok(TemporaryDeviceCompletion::Cancelled) => {
                operation.revoke(LeaseReason::UserCancel);
            }
            Err(SettingsSessionCode::Unavailable) => {
                operation.revoke(LeaseReason::DeviceUnavailable);
            }
            _ => {
                operation.revoke(LeaseReason::NativeFailed);
            }
        }
        state.advance_revision();
    }

    fn mark_running(&self, id: Uuid) -> bool {
        let mut state = self.state.lock();
        let runtime = state.runtime_identity();
        let operation = state
            .operations
            .get_mut(&id)
            .expect("worker owns reservation");
        if operation.runtime != runtime
            || operation
                .deadline
                .borrow()
                .is_none_or(|until| until <= Instant::now())
        {
            return false;
        }
        operation.ready = true;
        state.advance_revision();
        true
    }

    fn mark_cleanup_unconfirmed(
        &self,
        id: Uuid,
        finished: &watch::Sender<Option<Result<(), SettingsSessionCode>>>,
    ) {
        let mut state = self.state.lock();
        if let Some(operation) = state.operations.get_mut(&id).filter(|op| !op.quarantined) {
            operation.quarantined = true;
            finished.send_replace(Some(Err(SettingsSessionCode::CleanupUnconfirmed)));
            log::warn!(
                "Temporary settings cleanup unconfirmed for {:?}",
                operation.kind
            );
            state.advance_revision();
        }
    }
}

fn lease(id: Uuid, op: &Operation, deadline: Instant, now: Instant) -> SettingsLease {
    SettingsLease {
        lease_id: id.to_string(),
        acquire_request_id: op.acquire_request_id.clone(),
        admission: LeaseAdmission::Accepted,
        kind: op.kind,
        remaining_ms: deadline.saturating_duration_since(now).as_millis() as u32,
        maximum_remaining_ms: op.maximum.saturating_duration_since(now).as_millis() as u32,
    }
}

async fn expired(deadline: &mut watch::Receiver<Option<Instant>>) {
    loop {
        let Some(until) = *deadline.borrow_and_update() else {
            return;
        };
        tokio::select! {
            _ = tokio::time::sleep_until(until) => {
                if deadline.borrow().is_none_or(|current| current <= Instant::now()) {
                    return;
                }
            }
            changed = deadline.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

use crate::configuration::{
    ConfigurationCommit, ConfigurationDocument, ConfigurationError, ConfigurationOwner,
    ConfigurationResource, ConfigurationSnapshot, ConfigurationUpdate, CredentialStatus,
};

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

impl SettingsSession {
    pub(super) fn production(id: Uuid) -> Self {
        Self {
            session_id: id.to_string(),
            temporary: SettingsSessionCode::Unsupported,
        }
    }
}

fn session_error(code: SettingsSessionCode) -> ConfigurationError {
    ConfigurationError {
        code: match code {
            SettingsSessionCode::Unsupported => "unsupported",
            SettingsSessionCode::Unavailable => "unavailable",
            SettingsSessionCode::Busy => "busy",
            SettingsSessionCode::CleanupUnconfirmed => "cleanup_unconfirmed",
            SettingsSessionCode::InvalidRequest => "invalid_request",
            SettingsSessionCode::StaleRevision => "stale_revision",
        }
        .into(),
    }
}

pub(super) fn unavailable() -> ConfigurationError {
    session_error(SettingsSessionCode::Unavailable)
}

pub(super) fn parse_id(id: &str) -> Result<Uuid, ConfigurationError> {
    Uuid::parse_str(id).map_err(|_| unavailable())
}

impl SettingsSessionOwner {
    pub(super) async fn local_request(
        self: &Arc<Self>,
        session: Uuid,
        config: &ConfigurationOwner,
        action: SettingsAction,
    ) -> Result<SettingsOutcome, ConfigurationError> {
        use SettingsAction as Action;
        use SettingsOutcome as Outcome;
        if !self.local_active(session) {
            return Err(unavailable());
        }
        let scope = SessionScope::Local(session);
        Ok(match action {
            Action::Read { resource } => Outcome::Read(config.read(resource)?.into()),
            Action::Update { update } => Outcome::Commit(config.update(update)),
            Action::ApplicationState { resource, revision } => {
                let commits = config
                    .application_state()
                    .into_iter()
                    .filter(|commit| {
                        resource
                            .as_ref()
                            .is_none_or(|resource| &commit.resource == resource)
                            && revision
                                .as_ref()
                                .is_none_or(|revision| commit.revision.as_ref() == Some(revision))
                    })
                    .collect();
                Outcome::ApplicationState(commits)
            }
            Action::CredentialStatus { key } => {
                Outcome::CredentialStatus(config.credential_status(&key)?)
            }
            Action::ReplaceCredential {
                key,
                expected_revision,
                value,
            } => Outcome::Commit(config.credential(&key, expected_revision, Some(&value))),
            Action::RemoveCredential {
                key,
                expected_revision,
            } => Outcome::Commit(config.credential(&key, expected_revision, None)),
            Action::Acquire {
                parameters,
                acquire_request_id,
            } => Outcome::Lease(
                self.acquire_for_session(scope, parameters, acquire_request_id)
                    .await
                    .map_err(session_error)?,
            ),
            Action::Choices { category } => {
                Outcome::Choices(self.choices(&scope, category).map_err(session_error)?)
            }
            Action::LeaseRead { lease_id } => Outcome::LeaseStatus(
                self.lease_status(&scope, lease_id.as_deref().map(parse_id).transpose()?)
                    .map_err(session_error)?,
            ),
            Action::Renew { lease_id } => Outcome::Lease(
                self.renew(&scope, parse_id(&lease_id)?)
                    .map_err(session_error)?,
            ),
            Action::Release { lease_id } => {
                self.release(&scope, parse_id(&lease_id)?)
                    .map_err(session_error)?;
                Outcome::Released
            }
        })
    }
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    #[derive(Default)]
    struct Probe {
        entered: Notify,
        proceed: Notify,
        started: AtomicUsize,
        cleaned: AtomicUsize,
        cleanup_fails: bool,
        completes_sample: bool,
        cleanup_gate: Option<Notify>,
        activation: Mutex<Option<TemporaryActivation>>,
    }

    struct Device(Arc<Probe>);

    impl TemporaryDevice for Device {
        fn start(
            &mut self,
            activation: TemporaryActivation,
        ) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
            Box::pin(async move {
                *self.0.activation.lock() = Some(activation.clone());
                self.0.entered.notify_one();
                self.0.proceed.notified().await;
                activation.activate(|| self.0.started.fetch_add(1, Ordering::SeqCst))?;
                Ok(())
            })
        }

        fn observe<'a>(
            &'a mut self,
            _report: &'a mut (dyn FnMut(LeaseResult) + Send),
        ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, SettingsSessionCode>> {
            if self.0.completes_sample {
                Box::pin(async {
                    Ok(TemporaryDeviceCompletion::Succeeded(LeaseResult::Sample {
                        sample_id: "device".into(),
                        output_id: "device".into(),
                    }))
                })
            } else {
                Box::pin(std::future::pending())
            }
        }

        fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
            Box::pin(async {
                if let Some(gate) = &self.0.cleanup_gate {
                    gate.notified().await;
                }
                self.0.cleaned.fetch_add(1, Ordering::SeqCst);
                if self.0.cleanup_fails {
                    Err(SettingsSessionCode::CleanupUnconfirmed)
                } else {
                    Ok(())
                }
            })
        }
    }

    fn with_adapter(
        kinds: &[TemporarySettingsKind],
        prepare: impl Fn(
                &TemporarySettingsParameters,
            ) -> Result<Box<dyn TemporaryDevice>, SettingsSessionCode>
            + Send
            + Sync
            + 'static,
    ) -> Arc<SettingsSessionOwner> {
        let prepare = Arc::new(prepare);
        let mut adapters = SettingsAdapters::default();
        for &kind in kinds {
            let prepare = prepare.clone();
            adapters
                .register_device(kind, |_| Ok(()), move |parameters| prepare(parameters))
                .unwrap();
        }
        Arc::new(SettingsSessionOwner::new(adapters))
    }

    fn fixture(probe: Arc<Probe>) -> Arc<SettingsSessionOwner> {
        with_adapter(
            &[
                TemporarySettingsKind::CaptureTest,
                TemporarySettingsKind::BindingListen,
                TemporarySettingsKind::SamplePlayback,
                TemporarySettingsKind::VrPreview,
                TemporarySettingsKind::VrHeadsetDemo,
            ],
            move |_| Ok(Box::new(Device(probe.clone()))),
        )
    }

    fn parameters(kind: TemporarySettingsKind) -> TemporarySettingsParameters {
        let selection = || SettingsSelection {
            id: "device".into(),
            generation: "generation".into(),
        };
        match kind {
            TemporarySettingsKind::CaptureTest => {
                TemporarySettingsParameters::CaptureTest { input: selection() }
            }
            TemporarySettingsKind::BindingListen => TemporarySettingsParameters::BindingListen {
                gamepad: selection(),
                aircraft_key: "F-14".into(),
                slot: crate::ptt::PttTxSlot::TX1,
                draft_id: "draft".into(),
                expected_revision: "revision".into(),
            },
            TemporarySettingsKind::SamplePlayback => TemporarySettingsParameters::SamplePlayback {
                output: selection(),
                sample: selection(),
            },
            TemporarySettingsKind::VrHeadsetDemo => TemporarySettingsParameters::VrHeadsetDemo {
                draft_id: "headset-draft".into(),
                settings: serde_json::json!({}),
            },
            TemporarySettingsKind::VrPreview => TemporarySettingsParameters::VrPreview {
                draft_id: "draft".into(),
                settings: serde_json::json!({}),
            },
        }
    }

    impl SettingsSessionOwner {
        fn acquire_test_kind(
            self: &Arc<Self>,
            scope: SessionScope,
            kind: TemporarySettingsKind,
        ) -> Result<SettingsLease, SettingsSessionCode> {
            self.acquire(scope, parameters(kind), Uuid::new_v4().to_string())
        }
    }

    #[test]
    fn activation_and_revocation_serialize_both_orders_on_blocking_workers() {
        use std::sync::mpsc;

        let (gate, revoke) = temporary_activation_fixture(Duration::from_secs(10));
        let (entered, observed) = mpsc::sync_channel(1);
        let (release, proceed) = mpsc::sync_channel(1);
        std::thread::scope(|scope| {
            let worker_gate = gate.clone();
            let activation = scope.spawn(move || {
                worker_gate.activate(|| {
                    entered.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                })
            });
            observed.recv_timeout(Duration::from_secs(5)).unwrap();
            let (closing, attempted) = mpsc::sync_channel(1);
            let revocation = scope.spawn(move || {
                closing.send(()).unwrap();
                revoke();
            });
            attempted.recv_timeout(Duration::from_secs(5)).unwrap();
            // The activation already owns admission; revocation cannot return
            // until that final effect has finished.
            assert!(!revocation.is_finished());
            release.send(()).unwrap();
            activation.join().unwrap().unwrap();
            revocation.join().unwrap();
            let later = gate.clone();
            assert_eq!(
                scope
                    .spawn(move || later.activate(|| panic!("revoked activation")))
                    .join()
                    .unwrap(),
                Err(SettingsSessionCode::Unavailable)
            );
        });
    }

    #[test]
    fn revocation_fences_submission_without_retracting_accepted_backend_work() {
        let (activation, revoke) = temporary_activation_fixture(Duration::from_secs(30));
        let (submitted, backend) = std::sync::mpsc::sync_channel(1);
        activation
            .activate(|| submitted.try_send("accepted").unwrap())
            .unwrap();
        revoke();
        assert_eq!(
            activation.activate(|| submitted.try_send("late").unwrap()),
            Err(SettingsSessionCode::Unavailable)
        );
        // A private backend can process an earlier accepted command afterward.
        // Neither submission nor revocation is a physical-start/stop receipt.
        assert_eq!(
            std::thread::spawn(move || backend.recv().unwrap())
                .join()
                .unwrap(),
            "accepted"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn renewal_rechecks_expiry_after_waiting_for_activation() {
        use std::sync::mpsc;

        let start = Instant::now();
        let gate =
            TemporaryActivation::new(watch::channel(Some(start + Duration::from_secs(30))).0);
        let (entered, observed) = mpsc::sync_channel(1);
        let (release, proceed) = mpsc::sync_channel(1);
        let held = gate.clone();
        let holder = std::thread::spawn(move || {
            held.activate(|| {
                entered.send(()).unwrap();
                proceed.recv_timeout(Duration::from_secs(5)).unwrap();
            })
            .unwrap();
        });
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        let (waiting, attempted) = mpsc::sync_channel(1);
        let renewal_gate = gate.clone();
        let runtime = tokio::runtime::Handle::current();
        let renewal = std::thread::spawn(move || {
            let _runtime = runtime.enter();
            waiting.send(()).unwrap();
            renewal_gate.renew(Duration::from_secs(30), start + Duration::from_secs(300))
        });
        attempted.recv_timeout(Duration::from_secs(5)).unwrap();
        tokio::time::advance(Duration::from_secs(31)).await;
        release.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(
            renewal.join().unwrap(),
            Err(SettingsSessionCode::Unavailable)
        );
        assert_eq!(
            *gate.0.lock().borrow(),
            Some(start + Duration::from_secs(30))
        );
        assert_eq!(gate.activate(|| ()), Err(SettingsSessionCode::Unavailable));
    }

    #[tokio::test]
    async fn revoked_blocking_start_cannot_activate_after_cleanup_observation_expires() {
        use std::sync::mpsc;

        struct BlockingDevice {
            proceed: Option<mpsc::Receiver<()>>,
            probe: Arc<Probe>,
        }
        impl TemporaryDevice for BlockingDevice {
            fn start(
                &mut self,
                activation: TemporaryActivation,
            ) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
                let proceed = self.proceed.take().unwrap();
                let probe = self.probe.clone();
                // The retained start future owns the blocking task's result.
                // The worker carries the same fence to the actual effect.
                let worker = tokio::task::spawn_blocking(move || {
                    probe.entered.notify_one();
                    proceed.recv_timeout(Duration::from_secs(5)).unwrap();
                    activation.activate(|| probe.started.fetch_add(1, Ordering::SeqCst))?;
                    Ok(())
                });
                Box::pin(async move { worker.await.unwrap() })
            }
            fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
                self.probe.cleaned.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { Ok(()) })
            }
        }

        let (proceed, waiting) = mpsc::sync_channel(1);
        let waiting = Mutex::new(Some(waiting));
        let probe = Arc::new(Probe::default());
        let mut owner = with_adapter(&[TemporarySettingsKind::CaptureTest], {
            let probe = probe.clone();
            move |_| {
                Ok(Box::new(BlockingDevice {
                    proceed: waiting.lock().take(),
                    probe: probe.clone(),
                }))
            }
        });
        Arc::get_mut(&mut owner).unwrap().limits.cleanup_timeout_ms = 10;
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let lease = owner
            .acquire_test_kind(scope.clone(), TemporarySettingsKind::CaptureTest)
            .unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();
        probe.entered.notified().await;
        owner.release(&scope, id).unwrap();
        let mut cleanup = owner.state.lock().operations[&id].cleanup.clone();
        assert_eq!(
            *cleanup.wait_for(Option::is_some).await.unwrap(),
            Some(Err(SettingsSessionCode::CleanupUnconfirmed))
        );
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 0);
        assert_eq!(
            owner
                .acquire_test_kind(scope.clone(), TemporarySettingsKind::CaptureTest)
                .unwrap_err(),
            SettingsSessionCode::CleanupUnconfirmed
        );
        proceed.send(()).unwrap();
        cleanup
            .wait_for(|result| *result == Some(Ok(())))
            .await
            .unwrap();
        assert_eq!(probe.started.load(Ordering::SeqCst), 0);
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 1);
        let status = owner
            .lease_status(&scope, Some(id))
            .unwrap()
            .leases
            .remove(0);
        assert!(matches!(status.outcome, LeaseOutcome::Cancelled));
        assert!(matches!(status.reason, Some(LeaseReason::UserCancel)));
        assert!(matches!(status.cleanup, LeaseCleanup::Confirmed));
    }

    #[tokio::test]
    async fn retained_acquisition_correlation_cannot_be_reused_in_the_same_scope() {
        let probe = Arc::new(Probe::default());
        let owner = fixture(probe);
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let kind = TemporarySettingsKind::CaptureTest;
        let request = "one-action";
        let lease = owner
            .acquire(scope.clone(), parameters(kind), request.into())
            .unwrap();
        assert_eq!(lease.acquire_request_id, request);
        let lease_id = Uuid::parse_str(&lease.lease_id).unwrap();
        owner.release(&scope, lease_id).unwrap();
        assert!(owner.wait_for_retirement().await);
        assert_eq!(
            owner
                .acquire(scope, parameters(kind), request.into())
                .unwrap_err(),
            SettingsSessionCode::InvalidRequest
        );
        let successor = SessionScope::Local(owner.open_local(2).unwrap());
        assert!(owner
            .acquire(successor, parameters(kind), request.into())
            .is_ok());
    }

    #[tokio::test]
    async fn scoped_status_reconciles_an_unobserved_acquisition_and_hides_it_from_successors() {
        let owner = fixture(Arc::new(Probe::default()));
        let owner_scope = SessionScope::Local(owner.open_local(1).unwrap());
        let kind = TemporarySettingsKind::CaptureTest;
        let correlation = "lost-reply";
        let _ = owner
            .acquire(owner_scope.clone(), parameters(kind), correlation.into())
            .unwrap();

        let snapshot = owner.lease_status(&owner_scope, None).unwrap();
        assert_eq!(snapshot.leases.len(), 1);
        let status = &snapshot.leases[0];
        assert_eq!(status.acquire_request_id, correlation);
        assert!(matches!(status.state, LeaseState::Starting));
        let retained = Uuid::parse_str(&status.lease_id).unwrap();

        owner.release(&owner_scope, retained).unwrap();
        let released = owner.lease_status(&owner_scope, Some(retained)).unwrap();
        assert!(released.revision > snapshot.revision);
        assert!(matches!(
            released.leases[0].reason,
            Some(LeaseReason::UserCancel)
        ));
        assert!(owner.confirm_retirement().await);

        let successor = SessionScope::Local(owner.open_local(2).unwrap());
        assert!(owner.lease_status(&owner_scope, None).is_err());
        assert!(owner
            .lease_status(&successor, None)
            .unwrap()
            .leases
            .is_empty());
        for id in [retained, Uuid::new_v4()] {
            assert_eq!(
                owner.lease_status(&successor, Some(id)).unwrap_err(),
                SettingsSessionCode::Unavailable
            );
        }
    }

    #[tokio::test]
    async fn an_explicit_vr_replacement_retires_only_its_own_predecessor() {
        let owner = fixture(Arc::new(Probe::default()));
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let identity = Identity {
            target_id: "target".into(),
            instance_id: "instance".into(),
            connection_id: "connection".into(),
            subscription_id: "subscription".into(),
        };
        let admission = Uuid::new_v4();
        owner.attach(&identity, admission).unwrap();
        let remote = SessionScope::Remote {
            identity,
            admission,
        };
        let kind = TemporarySettingsKind::VrPreview;
        let previous = owner
            .acquire_for_session(scope.clone(), parameters(kind), "preview-one".into())
            .await
            .unwrap();
        assert_eq!(
            owner
                .acquire_for_session(remote, parameters(kind), "foreign".into())
                .await
                .unwrap_err(),
            SettingsSessionCode::Busy
        );
        let next = owner
            .acquire_for_session(scope.clone(), parameters(kind), "preview-two".into())
            .await
            .unwrap();
        assert_ne!(previous.lease_id, next.lease_id);
        let previous = Uuid::parse_str(&previous.lease_id).unwrap();
        assert!(matches!(
            owner.lease_status(&scope, Some(previous)).unwrap().leases[0].state,
            LeaseState::Retired
        ));
    }

    #[tokio::test]
    async fn an_explicit_headset_demo_replacement_retires_only_its_own_predecessor() {
        let owner = fixture(Arc::new(Probe::default()));
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let identity = Identity {
            target_id: "target".into(),
            instance_id: "instance".into(),
            connection_id: "connection".into(),
            subscription_id: "subscription".into(),
        };
        let admission = Uuid::new_v4();
        owner.attach(&identity, admission).unwrap();
        let remote = SessionScope::Remote {
            identity,
            admission,
        };
        let kind = TemporarySettingsKind::VrHeadsetDemo;
        let previous = owner
            .acquire_for_session(scope.clone(), parameters(kind), "preview-one".into())
            .await
            .unwrap();
        assert_eq!(
            owner
                .acquire_for_session(remote, parameters(kind), "foreign".into())
                .await
                .unwrap_err(),
            SettingsSessionCode::Busy
        );
        let next = owner
            .acquire_for_session(scope.clone(), parameters(kind), "preview-two".into())
            .await
            .unwrap();
        assert_ne!(previous.lease_id, next.lease_id);
        let previous = Uuid::parse_str(&previous.lease_id).unwrap();
        assert!(matches!(
            owner.lease_status(&scope, Some(previous)).unwrap().leases[0].state,
            LeaseState::Retired
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_retirement_fences_a_parked_vr_replacement() {
        let probe = Arc::new(Probe {
            cleanup_gate: Some(Notify::new()),
            ..Probe::default()
        });
        let owner = fixture(probe.clone());
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let kind = TemporarySettingsKind::VrPreview;
        let previous = owner
            .acquire_for_session(scope.clone(), parameters(kind), "previous".into())
            .await
            .unwrap();
        probe.entered.notified().await;
        probe.proceed.notify_one();

        let mut replacement = std::pin::pin!(owner.acquire_for_session(
            scope.clone(),
            parameters(kind),
            "stale-replacement".into(),
        ));
        assert!(futures_util::poll!(replacement.as_mut()).is_pending());
        owner.retire_runtime(|| {});
        probe.cleanup_gate.as_ref().unwrap().notify_one();

        assert!(matches!(
            replacement.await,
            Err(SettingsSessionCode::Unavailable)
        ));
        let snapshot = owner.lease_status(&scope, None).unwrap();
        assert_eq!(snapshot.leases.len(), 1);
        assert_eq!(snapshot.leases[0].lease_id, previous.lease_id);
        assert_eq!(probe.started.load(Ordering::SeqCst), 0);

        let fresh = owner
            .acquire_for_session(scope, parameters(kind), "fresh-preview".into())
            .await
            .unwrap();
        assert_ne!(fresh.lease_id, previous.lease_id);
    }

    #[tokio::test(start_paused = true)]
    async fn runtime_retirement_fences_a_parked_headset_demo_replacement() {
        let probe = Arc::new(Probe {
            cleanup_gate: Some(Notify::new()),
            ..Probe::default()
        });
        let owner = fixture(probe.clone());
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let kind = TemporarySettingsKind::VrHeadsetDemo;
        let previous = owner
            .acquire_for_session(scope.clone(), parameters(kind), "previous".into())
            .await
            .unwrap();
        probe.entered.notified().await;
        probe.proceed.notify_one();

        let mut replacement = std::pin::pin!(owner.acquire_for_session(
            scope.clone(),
            parameters(kind),
            "stale-replacement".into(),
        ));
        assert!(futures_util::poll!(replacement.as_mut()).is_pending());
        owner.retire_runtime(|| {});
        probe.cleanup_gate.as_ref().unwrap().notify_one();

        assert!(matches!(
            replacement.await,
            Err(SettingsSessionCode::Unavailable)
        ));
        let snapshot = owner.lease_status(&scope, None).unwrap();
        assert_eq!(snapshot.leases.len(), 1);
        assert_eq!(snapshot.leases[0].lease_id, previous.lease_id);
        assert_eq!(probe.started.load(Ordering::SeqCst), 0);

        let fresh = owner
            .acquire_for_session(scope, parameters(kind), "fresh-preview".into())
            .await
            .unwrap();
        assert_ne!(fresh.lease_id, previous.lease_id);
    }

    #[tokio::test(start_paused = true)]
    async fn a_sample_result_survives_unconfirmed_and_later_confirmed_cleanup() {
        let probe = Arc::new(Probe {
            cleanup_gate: Some(Notify::new()),
            completes_sample: true,
            ..Probe::default()
        });
        let owner = fixture(probe.clone());
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let kind = TemporarySettingsKind::SamplePlayback;
        probe.proceed.notify_one();
        let lease = owner.acquire_test_kind(scope.clone(), kind).unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();
        let mut cleanup = owner.state.lock().operations[&id].cleanup.clone();
        assert_eq!(
            *cleanup.wait_for(Option::is_some).await.unwrap(),
            Some(Err(SettingsSessionCode::CleanupUnconfirmed)),
        );
        let read = || {
            owner
                .lease_status(&scope, Some(id))
                .unwrap()
                .leases
                .remove(0)
        };
        let status = read();
        assert!(matches!(status.outcome, LeaseOutcome::Succeeded));
        assert!(status.reason.is_none());
        assert!(probe
            .activation
            .lock()
            .as_ref()
            .unwrap()
            .activate(|| ())
            .is_err());
        assert!(matches!(status.cleanup, LeaseCleanup::Unconfirmed));
        assert!(matches!(status.result, Some(LeaseResult::Sample { .. })));

        owner.release(&scope, id).unwrap();
        probe.cleanup_gate.as_ref().unwrap().notify_one();
        assert!(owner.confirm_retirement().await);
        let status = read();
        assert!(matches!(status.outcome, LeaseOutcome::Succeeded));
        assert!(matches!(status.state, LeaseState::Retired));
        assert!(status.reason.is_none());
    }

    #[tokio::test]
    async fn capability_discovery_tracks_registered_adapters_and_raw_choices_stay_bounded() {
        let mut adapters = SettingsAdapters::default();
        adapters
            .register_device(
                TemporarySettingsKind::CaptureTest,
                |_| Ok(()),
                |_| Err(SettingsSessionCode::Unavailable),
            )
            .unwrap();
        adapters
            .register_choices(SettingsChoiceCategory::AudioInput, |emit| {
                for id in ["first", "second"] {
                    emit(SettingsChoice {
                        id: id.into(),
                        label: "Same label".into(),
                        is_default: id == "first",
                        availability: SettingsChoiceAvailability::Available,
                        saved_selection: None,
                    })?;
                }
                Ok("generation".into())
            })
            .unwrap();
        let mut owner = SettingsSessionOwner::new(adapters);
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let capabilities = owner
            .choices(&scope, SettingsChoiceCategory::Capabilities)
            .unwrap();
        assert_eq!(
            capabilities.supported_kinds,
            vec![TemporarySettingsKind::CaptureTest]
        );
        assert!(capabilities.entries.is_empty());
        let input = owner
            .choices(&scope, SettingsChoiceCategory::AudioInput)
            .unwrap();
        assert_eq!(input.generation, "generation");
        assert_ne!(input.entries[0].id, input.entries[1].id);
        owner.limits.max_frame_bytes_including_lf = 8192 + 120;
        assert_eq!(
            owner
                .choices(&scope, SettingsChoiceCategory::AudioInput)
                .unwrap_err(),
            SettingsSessionCode::Unavailable
        );
    }

    #[test]
    fn choice_mapping_is_audio_only_bounded_and_included_in_budget() {
        let mut adapters = SettingsAdapters::default();
        for category in [
            SettingsChoiceCategory::AudioInput,
            SettingsChoiceCategory::Gamepad,
        ] {
            adapters
                .register_choices(category, |emit| {
                    emit(SettingsChoice {
                        id: "first".into(),
                        label: "Same label".into(),
                        is_default: false,
                        availability: SettingsChoiceAvailability::Unavailable,
                        saved_selection: Some(SavedSelection::Name {
                            name: "\"".repeat(200),
                        }),
                    })?;
                    Ok("generation".into())
                })
                .unwrap();
        }
        let mut owner = SettingsSessionOwner::new(adapters);
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let choices = owner
            .choices(&scope, SettingsChoiceCategory::AudioInput)
            .unwrap();
        assert!(matches!(
            choices.entries[0].saved_selection,
            Some(SavedSelection::Name { .. })
        ));
        let wire = serde_json::to_value(&choices).unwrap();
        assert_eq!(wire["entries"][0]["saved_selection"]["status"], "name");
        assert_eq!(
            wire["entries"][0]["saved_selection"]["name"],
            "\"".repeat(200)
        );
        let forwarded: SettingsChoices = serde_json::from_value(wire).unwrap();
        assert_eq!(
            forwarded.entries[0].saved_selection,
            choices.entries[0].saved_selection
        );
        assert_eq!(
            owner
                .choices(&scope, SettingsChoiceCategory::Gamepad)
                .unwrap_err(),
            SettingsSessionCode::Unavailable
        );
        owner.limits.max_frame_bytes_including_lf = 8192 + 300;
        assert_eq!(
            owner
                .choices(&scope, SettingsChoiceCategory::AudioInput)
                .unwrap_err(),
            SettingsSessionCode::Unavailable
        );
        let mut entry = choices.entries[0].clone();
        entry.saved_selection = Some(SavedSelection::Name {
            name: "x".repeat(257),
        });
        assert_eq!(
            choice_entry_bytes(&entry).unwrap_err(),
            SettingsSessionCode::Unavailable
        );
    }

    async fn cleaned(probe: &Probe, count: usize) {
        tokio::time::timeout(Duration::from_secs(3), async {
            while probe.cleaned.load(Ordering::SeqCst) < count {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn hide_fences_pending_work_and_old_close_cannot_affect_successor() {
        let probe = Arc::new(Probe::default());
        let owner = fixture(probe.clone());
        let first = owner.open_local(1).unwrap();
        let kind = TemporarySettingsKind::CaptureTest;
        let first_scope = SessionScope::Local(first);
        let accepted = owner.acquire_test_kind(first_scope.clone(), kind).unwrap();
        let accepted_id = Uuid::parse_str(&accepted.lease_id).unwrap();
        probe.entered.notified().await;
        owner.retire_local(None);
        owner.close_local(first);

        assert!(owner.renew(&first_scope, accepted_id).is_err());
        probe.proceed.notify_one();
        cleaned(&probe, 1).await;
        assert_eq!(probe.started.load(Ordering::SeqCst), 0);

        let successor = owner.open_local(2).unwrap();
        owner.retire_local(Some(1));
        owner.close_local(first);
        probe.proceed.notify_one();
        let scope = SessionScope::Local(successor);
        let granted = owner.acquire_test_kind(scope.clone(), kind).unwrap();
        let id = Uuid::parse_str(&granted.lease_id).unwrap();
        assert!(owner.renew(&scope, id).is_ok());
        while probe.started.load(Ordering::SeqCst) < 1 {
            tokio::task::yield_now().await;
        }
        owner.close_local(successor);
        owner.close_local(successor);
        assert!(owner.renew(&scope, id).is_err());
        cleaned(&probe, 2).await;
        assert_eq!(probe.started.load(Ordering::SeqCst), 1);
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn disconnect_quarantines_failed_cleanup_across_sessions() {
        let probe = Arc::new(Probe {
            cleanup_fails: true,
            ..Probe::default()
        });
        let owner = fixture(probe.clone());
        let remote = Identity {
            target_id: "target".into(),
            instance_id: "admin".into(),
            connection_id: "connection".into(),
            subscription_id: "first".into(),
        };
        let admission = Uuid::new_v4();
        owner.attach(&remote, admission).unwrap();
        let kind = TemporarySettingsKind::VrPreview;
        probe.proceed.notify_one();
        let scope = SessionScope::Remote {
            identity: remote.clone(),
            admission,
        };
        let lease = owner.acquire_test_kind(scope.clone(), kind).unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();

        let successor = Uuid::new_v4();
        owner.detach(&remote, successor);
        assert!(owner.renew(&scope, id).is_ok());
        owner.detach(&remote, admission);
        assert!(owner.renew(&scope, id).is_err());
        cleaned(&probe, 1).await;
        owner.attach(&remote, successor).unwrap();
        assert_eq!(
            owner.acquire_test_kind(scope, kind).unwrap_err(),
            SettingsSessionCode::Unavailable
        );
        assert_eq!(
            owner
                .acquire_test_kind(
                    SessionScope::Remote {
                        identity: remote,
                        admission: successor
                    },
                    kind
                )
                .unwrap_err(),
            SettingsSessionCode::CleanupUnconfirmed
        );
    }

    #[tokio::test(start_paused = true)]
    async fn cleanup_timeout_quarantines_until_the_same_worker_confirms_retirement() {
        let probe = Arc::new(Probe {
            cleanup_gate: Some(Notify::new()),
            ..Probe::default()
        });
        let owner = fixture(probe.clone());
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        let kind = TemporarySettingsKind::CaptureTest;
        probe.proceed.notify_one();
        let lease = owner.acquire_test_kind(scope.clone(), kind).unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();

        owner.release(&scope, id).unwrap();
        assert!(!owner.wait_for_retirement().await);
        let mut cleanup = owner.state.lock().operations[&id].cleanup.clone();
        assert_eq!(
            *cleanup.wait_for(Option::is_some).await.unwrap(),
            Some(Err(SettingsSessionCode::CleanupUnconfirmed))
        );
        owner.release(&scope, id).unwrap();
        assert_eq!(
            owner.acquire_test_kind(scope.clone(), kind).unwrap_err(),
            SettingsSessionCode::CleanupUnconfirmed
        );

        probe.cleanup_gate.as_ref().unwrap().notify_one();
        cleanup
            .wait_for(|status| *status == Some(Ok(())))
            .await
            .unwrap();
        owner.release(&scope, id).unwrap();
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 1);
        probe.proceed.notify_one();
        assert!(owner.acquire_test_kind(scope, kind).is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn renewal_never_outlives_the_acquisition_span() {
        let probe = Arc::new(Probe::default());
        let owner = fixture(probe.clone());
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        probe.proceed.notify_one();
        let lease = owner
            .acquire_test_kind(scope.clone(), TemporarySettingsKind::SamplePlayback)
            .unwrap();
        let id = Uuid::parse_str(&lease.lease_id).unwrap();
        assert_eq!(lease.remaining_ms, 30_000);
        assert_eq!(lease.maximum_remaining_ms, 300_000);
        for step in 1..=11 {
            tokio::time::advance(Duration::from_secs(25)).await;
            let renewed = owner.renew(&scope, id).unwrap();
            assert_eq!(renewed.maximum_remaining_ms, 300_000 - step * 25_000);
            assert!(renewed.remaining_ms <= 30_000);
        }
        tokio::time::advance(Duration::from_secs(25)).await;
        assert!(owner.renew(&scope, id).is_err());
        cleaned(&probe, 1).await;
    }

    #[tokio::test]
    async fn release_revokes_and_leaves_ordinary_flight_running() {
        let probe = Arc::new(Probe::default());
        let flight = Arc::new(AtomicUsize::new(1));
        let owner = with_adapter(
            &[
                TemporarySettingsKind::CaptureTest,
                TemporarySettingsKind::VrPreview,
            ],
            {
                let probe = probe.clone();
                let flight = flight.clone();
                move |parameters| {
                    if parameters.kind() == TemporarySettingsKind::CaptureTest
                        && flight.load(Ordering::SeqCst) > 0
                    {
                        return Err(SettingsSessionCode::Busy);
                    }
                    Ok(Box::new(Device(probe.clone())))
                }
            },
        );
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        assert_eq!(
            owner
                .acquire_test_kind(scope.clone(), TemporarySettingsKind::CaptureTest)
                .unwrap_err(),
            SettingsSessionCode::Busy
        );
        probe.proceed.notify_one();
        let lease = owner
            .acquire_test_kind(scope.clone(), TemporarySettingsKind::VrPreview)
            .unwrap();
        owner
            .release(&scope, Uuid::parse_str(&lease.lease_id).unwrap())
            .unwrap();
        assert!(owner.wait_for_retirement().await);
        assert_eq!(probe.cleaned.load(Ordering::SeqCst), 1);
        assert_eq!(flight.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn hide_retires_the_isolated_binding_listener_without_touching_flight_ptt() {
        let listener = Arc::new(Probe::default());
        use crate::ptt::handler::{PttHandler, PttTxSlot};
        let flight_ptt = PttHandler::new();
        flight_ptt.simulate_press(PttTxSlot::TX1).unwrap();
        let owner = with_adapter(&[TemporarySettingsKind::BindingListen], {
            let listener = listener.clone();
            move |parameters| {
                assert_eq!(parameters.kind(), TemporarySettingsKind::BindingListen);
                Ok(Box::new(Device(listener.clone())))
            }
        });
        let scope = SessionScope::Local(owner.open_local(1).unwrap());
        listener.proceed.notify_one();
        let lease = owner
            .acquire_test_kind(scope.clone(), TemporarySettingsKind::BindingListen)
            .unwrap();
        while listener.started.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
        owner.retire_local(Some(1));
        assert!(owner
            .renew(&scope, Uuid::parse_str(&lease.lease_id).unwrap())
            .is_err());
        cleaned(&listener, 1).await;
        assert_eq!(flight_ptt.active_channel(), Some(PttTxSlot::TX1));
        assert!(flight_ptt.is_pressed());
    }

    #[tokio::test]
    async fn production_has_no_temporary_device_adapters() {
        let owner = Arc::new(SettingsSessionOwner::default());
        let session = SessionScope::Local(owner.open_local(1).unwrap());
        for kind in [
            TemporarySettingsKind::CaptureTest,
            TemporarySettingsKind::BindingListen,
            TemporarySettingsKind::SamplePlayback,
            TemporarySettingsKind::VrPreview,
        ] {
            assert_eq!(
                owner.acquire_test_kind(session.clone(), kind).unwrap_err(),
                SettingsSessionCode::Unsupported,
            );
        }
        assert!(owner.state.lock().operations.is_empty());
    }
}
