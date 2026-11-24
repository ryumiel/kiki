//! Integration configuration authority. All resource mutations share root custody,
//! revision admission and commit; neither a UI nor a CLI owns writable files.
use crate::ptt::PttTxSlot;
use crate::settings::{PttBindingConfig, Settings, VrSettingsCompat};
use kiki_core::configuration_storage::{
    ExclusiveConfigurationRoot, RecoveryResource, StorageError,
};
use kiki_core::{config_registry, dotenv};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "resource", rename_all = "snake_case")]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum ConfigurationResource {
    RuntimeSettings,
    AircraftBindings { resource_key: String },
    RuntimeEnvironment,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum ConfigurationDocument {
    RuntimeSettings(Box<Settings>),
    AircraftBindings(HashMap<PttTxSlot, PttBindingConfig>),
    RuntimeEnvironment(BTreeMap<String, Option<String>>),
}

impl<'de> Deserialize<'de> for ConfigurationDocument {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            kind: String,
            value: Value,
        }
        let input = Input::deserialize(deserializer)?;
        let document = match input.kind.as_str() {
            "runtime_settings" => Self::RuntimeSettings(
                serde_json::from_value(input.value.clone()).map_err(serde::de::Error::custom)?,
            ),
            "aircraft_bindings" => Self::AircraftBindings(
                serde_json::from_value(input.value.clone()).map_err(serde::de::Error::custom)?,
            ),
            "runtime_environment" => Self::RuntimeEnvironment(
                serde_json::from_value(input.value.clone()).map_err(serde::de::Error::custom)?,
            ),
            _ => return Err(serde::de::Error::custom("invalid configuration document")),
        };
        require_complete(&input.value, &document_value(&document))
            .map_err(|_| serde::de::Error::custom("unknown configuration field"))?;
        Ok(document)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationSnapshot {
    pub resource: ConfigurationResource,
    pub revision: String,
    pub document: ConfigurationDocument,
    pub defaults: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationUpdate {
    pub resource: ConfigurationResource,
    pub expected_revision: String,
    pub document: ConfigurationDocument,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub enum ConfigurationApplication {
    Applied,
    RestartRequired,
    ApplyFailed,
    NotApplicable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct FieldApplication {
    pub applied_revision: Option<String>,
    pub key: String,
    pub application: ConfigurationApplication,
}

impl FieldApplication {
    pub(crate) fn is_pending_startup_ptt(&self) -> bool {
        self.key == "ptt.bindings"
            && matches!(
                self.application,
                ConfigurationApplication::ApplyFailed | ConfigurationApplication::NotApplicable
            )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationCommit {
    pub resource: ConfigurationResource,
    pub status: String,
    pub revision: Option<String>,
    pub application: ConfigurationApplication,
    pub error: Option<ConfigurationError>,
    pub fields: Vec<FieldApplication>,
}

#[derive(Debug, Clone, Serialize, Deserialize, thiserror::Error)]
#[error("configuration {code}; reload before retrying a rejected edit")]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationError {
    pub code: String,
}
impl ConfigurationError {
    fn new(code: &str) -> Self {
        Self { code: code.into() }
    }
    pub fn settings(self) -> crate::SettingsError {
        crate::SettingsError::ValueParse {
            key: "configuration".into(),
            message: self.to_string(),
        }
    }
}
impl From<StorageError> for ConfigurationError {
    fn from(e: StorageError) -> Self {
        Self::new(if matches!(e, StorageError::Busy) {
            "busy"
        } else {
            "persistence_failed"
        })
    }
}

enum CommitFailure {
    Rejected(ConfigurationError),
    Replacement(StorageError),
}

impl From<ConfigurationError> for CommitFailure {
    fn from(error: ConfigurationError) -> Self {
        Self::Rejected(error)
    }
}

impl From<CommitFailure> for ConfigurationError {
    fn from(failure: CommitFailure) -> Self {
        match failure {
            CommitFailure::Rejected(error) => error,
            CommitFailure::Replacement(error) => error.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct CredentialStatus {
    pub key: String,
    pub configured: bool,
    pub available: bool,
    pub revision: String,
}

/// Snapshot/change source for host coordinators. Registration and snapshot share
/// owner serialization; lag requires a fresh observation, never effect replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "typegen", derive(ts_rs::TS))]
pub struct ConfigurationProjection {
    pub instance_id: String,
    pub revision: u32,
    pub applications: Vec<ConfigurationCommit>,
}

struct Observation {
    bytes: Option<Vec<u8>>,
    identity: String,
    revision: String,
}
#[derive(Default)]
struct OwnerState {
    observations: BTreeMap<ConfigurationResource, Observation>,
    applications: BTreeMap<ConfigurationResource, ConfigurationCommit>,
    projection_revision: u32,
}
type ApplicationHandler = dyn Fn(&ConfigurationResource, &ConfigurationDocument, &[String]) -> Vec<FieldApplication>
    + Send
    + Sync;

#[derive(Debug, Clone, Serialize)]
pub struct MigrationReport {
    pub resources: Vec<MigrationResourceReport>,
}
#[derive(Debug, Clone, Serialize)]
pub struct MigrationResourceReport {
    pub resource: ConfigurationResource,
    pub location: String,
    pub status: String,
    pub code: Option<String>,
    pub revision: Option<String>,
    pub generation: Option<String>,
    pub durability_confirmed: Option<bool>,
    pub recovery_location: Option<String>,
    pub ptt_rebind_required: bool,
}

// Parse objects before constructing Value so no duplicate key can disappear.
struct StrictValue(Value);
impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = StrictValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| StrictValue(Value::Number(n)))
                    .ok_or_else(|| E::custom("nonfinite number"))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(StrictValue(v.into()))
            }
            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> Result<Self::Value, A::Error> {
                let mut v = Vec::new();
                while let Some(x) = a.next_element::<StrictValue>()? {
                    v.push(x.0);
                }
                Ok(StrictValue(Value::Array(v)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> Result<Self::Value, A::Error> {
                let mut v = serde_json::Map::new();
                while let Some((key, value)) = a.next_entry::<String, StrictValue>()? {
                    if v.insert(key, value.0).is_some() {
                        return Err(serde::de::Error::custom("duplicate key"));
                    }
                }
                Ok(StrictValue(Value::Object(v)))
            }
        }
        d.deserialize_any(Visitor)
    }
}
fn strict_json(bytes: &[u8]) -> Result<Value, ConfigurationError> {
    serde_json::from_slice::<StrictValue>(bytes)
        .map(|v| v.0)
        .map_err(|_| ConfigurationError::new("invalid_request"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyBinding {
    binding_type: String,
    key: String,
}

pub(crate) fn valid_ptt_binding_fields(
    device_name: &str,
    display_name: &str,
    device_uuid: Option<&str>,
) -> bool {
    !device_name.is_empty()
        && device_name.len() <= 256
        && display_name.len() <= 256
        && device_uuid.is_none_or(|uuid| uuid.len() <= 128)
}

pub(crate) fn valid_aircraft_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    key.len() <= 64
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        && kiki_core::aircraft::AircraftDefinition::load_by_id(key)
            .is_some_and(|definition| definition.id == key)
}

fn validate_raw_settings_numbers(value: &Value, current: bool) -> Result<(), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    for (path, key) in [
        ("/audio/input_volume", "audio.input-volume"),
        ("/audio/output_volume", "audio.output-volume"),
        ("/audio/rio_volume", "audio.rio-volume"),
        ("/audio/sfx_volume", "audio.sfx-volume"),
        ("/audio/system_volume", "audio.system-volume"),
        (
            "/speech_recognition_confidence_threshold",
            "speech.recognition-confidence-threshold",
        ),
        ("/speech_session_timeout_secs", "speech.session-timeout"),
    ] {
        if let Some(value) = value.pointer(path) {
            let number = value.as_number().ok_or_else(invalid)?;
            config_registry::validate_value(key, &number.to_string()).map_err(|_| invalid())?;
        }
    }
    if let Some(vr) = value.get("vr") {
        validate_raw_vr_numbers(vr, current)?;
    }
    Ok(())
}

fn validate_raw_vr_numbers(value: &Value, current: bool) -> Result<(), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    for (path, key) in [
        ("/safe_zone_deg", "vr.safe-zone-deg"),
        ("/cylinder_radius_m", "vr.cylinder-radius"),
        ("/cylinder_vertical_offset_m", "vr.cylinder-vertical-offset"),
        ("/subtitle/max_stack", "vr.subtitle.max-stack"),
        ("/subtitle/dismiss_ms", "vr.subtitle.dismiss-ms"),
        ("/comms_card/max_stack", "vr.comms.max-stack"),
        ("/comms_card/dismiss_ms", "vr.comms.dismiss-ms"),
        ("/checklist/max_stack", "vr.checklist.max-stack"),
        ("/checklist/dismiss_ms", "vr.checklist.dismiss-ms"),
    ] {
        if let Some(v) = value.pointer(path) {
            let n = v.as_number().ok_or_else(invalid)?;
            // The current writer widens the DTO's f32 offset to f64 when it
            // builds JSON. Preserve the exact canonical representation at each bound.
            let canonical_offset = current
                && key == "vr.cylinder-vertical-offset"
                && config_registry::find_key(key).is_some_and(|field| {
                    let config_registry::FieldSpec::Float { min, max } = field.spec else {
                        return false;
                    };
                    [min, max]
                        .into_iter()
                        .any(|bound| n.as_f64() == Some(f64::from(bound as f32)))
                });
            if !canonical_offset {
                config_registry::validate_value(key, &n.to_string()).map_err(|_| invalid())?;
            }
        }
    }
    for (path, max, exclusive) in [
        ("/earcons/volume", Some(1.0), false),
        ("/style_overrides/opacity", Some(1.0), false),
        ("/style_overrides/subtitle_font_size", None, false),
        ("/style_overrides/comms_font_size", None, false),
        ("/style_overrides/checklist_font_size", None, false),
        ("/style_overrides/padding_px", None, false),
        ("/subtitle/width_m", None, true),
        ("/subtitle/depth_m", None, true),
        ("/comms_card/width_m", None, true),
        ("/comms_card/depth_m", None, true),
        ("/checklist/width_m", None, true),
        ("/checklist/depth_m", None, true),
    ] {
        if let Some(v) = value.pointer(path).filter(|v| !v.is_null()) {
            let n = v.as_f64().filter(|n| n.is_finite()).ok_or_else(invalid)?;
            if n < 0.0
                || (exclusive && n <= 0.0)
                || max.is_some_and(|max| n > max)
                || !(n as f32).is_finite()
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn classify_settings(
    bytes: &[u8],
) -> Result<(ConfigurationDocument, bool, bool), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    let mut value = strict_json(bytes)?;
    generation(&value)?;
    let object = value.as_object_mut().ok_or_else(invalid)?;
    object.remove("_kiki_configuration");
    let version = match object.get("version") {
        None => 1,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=3).contains(n))
            .ok_or_else(invalid)?,
    };
    let audio = object
        .get_mut("audio")
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)?;
    if audio.contains_key("agent_volume") && audio.contains_key("rio_volume") {
        return Err(invalid());
    }
    if let Some(v) = audio.remove("agent_volume") {
        audio.insert("rio_volume".into(), v);
    }
    if version == 3 {
        validate_raw_settings_numbers(&value, true)?;
        let (doc, _) = decode(&ConfigurationResource::RuntimeSettings, Some(bytes))?;
        return Ok((doc, false, false));
    }
    let ptt = object
        .get_mut("ptt")
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)?;
    let mut rebind = false;
    if version == 1 {
        if ptt.contains_key("bindings") {
            return Err(invalid());
        }
        if let Some(v) = ptt.remove("binding") {
            if !v.is_null() {
                if !v.is_object() {
                    return Err(invalid());
                }
                let binding: LegacyBinding = serde_json::from_value(v).map_err(|_| invalid())?;
                if !["keyboard", "mouse", "gamepad"].contains(&binding.binding_type.as_str())
                    || binding.key.is_empty()
                    || binding.key.len() > 256
                {
                    return Err(invalid());
                }
                rebind = true;
            }
        }
    } else {
        if ptt.contains_key("binding") {
            return Err(invalid());
        }
        if let Some(v) = ptt.remove("bindings") {
            let map = v.as_object().ok_or_else(invalid)?;
            if map.contains_key("JarvisDirect") && map.contains_key("KikiDirect") {
                return Err(invalid());
            }
            for (channel, binding) in map {
                if ![
                    "Radio1",
                    "Radio2",
                    "Ics",
                    "JarvisDirect",
                    "KikiDirect",
                    "ReservedMp",
                ]
                .contains(&channel.as_str())
                {
                    return Err(invalid());
                }
                if !binding.is_object() {
                    return Err(invalid());
                }
                let parsed: PttBindingConfig =
                    serde_json::from_value(binding.clone()).map_err(|_| invalid())?;
                reject_unknown(
                    binding,
                    &serde_json::to_value(&parsed).map_err(|_| invalid())?,
                )?;
                let one = ConfigurationDocument::AircraftBindings(
                    [(PttTxSlot::TX1, parsed)].into_iter().collect(),
                );
                validate(
                    &ConfigurationResource::AircraftBindings {
                        resource_key: "F-14".into(),
                    },
                    &one,
                    None,
                )?;
                rebind = true;
            }
        }
    }
    ptt.insert("bindings".into(), serde_json::json!({}));
    object.insert("version".into(), 3.into());
    validate_raw_settings_numbers(&value, false)?;
    let settings: Settings = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let doc = ConfigurationDocument::RuntimeSettings(Box::new(settings));
    reject_unknown(&value, &document_value(&doc))?;
    validate(&ConfigurationResource::RuntimeSettings, &doc, None)?;
    Ok((doc, true, rebind))
}

/// Inspect fixed persisted settings without acquiring writer custody.
pub fn read_persisted_settings(root: &Path) -> Result<(Settings, bool), ConfigurationError> {
    let bytes = kiki_core::configuration_storage::read_persisted_settings(root)
        .map_err(|_| ConfigurationError::new("unavailable"))?;
    let defaults = bytes.is_none();
    let document = match bytes.as_deref() {
        Some(bytes) => classify_settings(bytes)?.0,
        None => decode(&ConfigurationResource::RuntimeSettings, None)?.0,
    };
    match document {
        ConfigurationDocument::RuntimeSettings(settings) => Ok((*settings, defaults)),
        _ => unreachable!(),
    }
}

#[cfg(test)]
type MigrationReplaceHook = Box<dyn FnOnce() + Send>;

pub struct ConfigurationOwner {
    storage: ExclusiveConfigurationRoot,
    #[cfg(windows)]
    guarded_integration: bool,
    incarnation: Uuid,
    changes: tokio::sync::broadcast::Sender<ConfigurationProjection>,
    state: Mutex<OwnerState>,
    // Serializes configuration mutations, live application, and outcome publication.
    admission: Mutex<()>,
    handler: RwLock<Option<Arc<ApplicationHandler>>>,
    #[cfg(test)]
    fail_next_commit: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    fail_migration_readback: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    unconfirm_migration_durability: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    after_migration_replace: Mutex<Option<MigrationReplaceHook>>,
    #[cfg(all(test, windows))]
    after_migration_retention: Mutex<Option<MigrationReplaceHook>>,
    #[cfg(all(test, windows))]
    after_consumed_recovery_read: Mutex<Option<MigrationReplaceHook>>,
    #[cfg(test)]
    _fixture: Option<tempfile::TempDir>,
}
static OWNERS: OnceLock<Mutex<HashMap<PathBuf, Weak<ConfigurationOwner>>>> = OnceLock::new();
const RIO_PREFERENCES_PATH: &str = "config/rio-provider.json";

impl ConfigurationOwner {
    pub(crate) fn read_rio_preferences(&self) -> Result<Option<Vec<u8>>, StorageError> {
        self.storage.read(Path::new(RIO_PREFERENCES_PATH))
    }

    pub(crate) fn replace_rio_preferences(&self, bytes: &[u8]) -> Result<(), StorageError> {
        self.storage.replace(Path::new(RIO_PREFERENCES_PATH), bytes)
    }

    /// Reuse the one in-process owner. A live runtime retains the Arc; offline
    /// tools cannot obtain another process's OS lock through this registry.
    pub fn shared(root: &Path) -> Result<Arc<Self>, ConfigurationError> {
        std::fs::create_dir_all(root).map_err(|_| ConfigurationError::new("unavailable"))?;
        let canonical = root
            .canonicalize()
            .map_err(|_| ConfigurationError::new("unavailable"))?;
        let mut registry = OWNERS.get_or_init(Default::default).lock();
        if let Some(owner) = registry.get(&canonical).and_then(Weak::upgrade) {
            return Ok(owner);
        }
        let owner = Arc::new(Self::open(root)?);
        registry.insert(canonical, Arc::downgrade(&owner));
        Ok(owner)
    }
    pub fn open(root: &Path) -> Result<Self, ConfigurationError> {
        Ok(Self::from_storage(ExclusiveConfigurationRoot::try_acquire(
            root,
        )?))
    }

    /// Admit Integration identity before making a configuration owner available.
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    pub fn open_integration(
        paths: &kiki_core::paths::AppPaths,
    ) -> Result<
        (Arc<Self>, crate::application::identity::IdentityAdmission),
        crate::application::identity::IdentityError,
    > {
        use crate::application::identity::admit_identity;
        use kiki_core::configuration_storage::IdentityRoot;

        let mut registry = OWNERS.get_or_init(Default::default).lock();
        let (root, storage) = IdentityRoot::acquire(&paths.root)?;
        let owner = Self::from_storage(storage);
        #[cfg(windows)]
        let owner = {
            let mut owner = owner;
            owner.guarded_integration = true;
            owner
        };
        let owner = Arc::new(owner);
        let identity = {
            let _admission = owner.admission.lock();
            admit_identity(&root, &owner.storage)?
        };
        registry.insert(owner.storage.root().to_owned(), Arc::downgrade(&owner));
        Ok((owner, identity))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn verify_integration_custody(&self, root: &Path) -> Result<(), ConfigurationError> {
        let observed = kiki_core::configuration_storage::IdentityRoot::inspect(root)?
            .ok_or_else(|| ConfigurationError::new("unavailable"))?;
        observed.verify_custody(&self.storage)?;
        Ok(())
    }

    fn from_storage(storage: ExclusiveConfigurationRoot) -> Self {
        Self {
            storage,
            #[cfg(windows)]
            guarded_integration: false,
            incarnation: Uuid::new_v4(),
            changes: tokio::sync::broadcast::channel(64).0,
            state: Mutex::new(OwnerState::default()),
            admission: Mutex::new(()),
            handler: RwLock::new(None),
            #[cfg(test)]
            fail_next_commit: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_migration_readback: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            unconfirm_migration_durability: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            after_migration_replace: Mutex::new(None),
            #[cfg(all(test, windows))]
            after_migration_retention: Mutex::new(None),
            #[cfg(all(test, windows))]
            after_consumed_recovery_read: Mutex::new(None),
            #[cfg(test)]
            _fixture: None,
        }
    }
    #[cfg(all(test, windows))]
    pub(crate) fn fail_migration_confirmation_and_readback_for_test(&self) {
        use std::sync::atomic::Ordering;
        self.unconfirm_migration_durability
            .store(true, Ordering::SeqCst);
        self.fail_migration_readback.store(true, Ordering::SeqCst);
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn after_migration_replace_for_test(&self, hook: impl FnOnce() + Send + 'static) {
        *self.after_migration_replace.lock() = Some(Box::new(hook));
    }
    #[cfg(test)]
    pub(crate) fn fixture() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let mut owner = Self::open(temp.path()).unwrap();
        owner._fixture = Some(temp);
        owner
    }
    /// UI observation/mutation never creates a new runtime configuration owner.
    pub fn active() -> Result<Arc<Self>, ConfigurationError> {
        let paths = kiki_core::paths::AppPaths::resolve()
            .map_err(|_| ConfigurationError::new("unavailable"))?;
        let root = paths
            .root
            .canonicalize()
            .map_err(|_| ConfigurationError::new("unavailable"))?;
        OWNERS
            .get_or_init(Default::default)
            .lock()
            .get(&root)
            .and_then(Weak::upgrade)
            .ok_or_else(|| ConfigurationError::new("unavailable"))
    }
    pub fn current() -> Result<Arc<Self>, ConfigurationError> {
        let paths = kiki_core::paths::AppPaths::resolve()
            .map_err(|_| ConfigurationError::new("unavailable"))?;
        Self::shared(&paths.root)
    }
    fn migration_recovery(
        resource: &ConfigurationResource,
    ) -> Option<(RecoveryResource<'_>, String)> {
        match resource {
            ConfigurationResource::RuntimeSettings => Some((
                RecoveryResource::Settings,
                "config/settings.legacy-recovery.json".into(),
            )),
            ConfigurationResource::AircraftBindings { resource_key } => Some((
                RecoveryResource::Aircraft(resource_key),
                format!("aircraft/{resource_key}/ptt-bindings.legacy-recovery.json"),
            )),
            ConfigurationResource::RuntimeEnvironment => None,
        }
    }

    fn observed_recovery_location(
        &self,
        resource: &ConfigurationResource,
    ) -> Result<Option<String>, StorageError> {
        let Some((selector, location)) = Self::migration_recovery(resource) else {
            return Ok(None);
        };
        Ok(self
            .storage
            .has_legacy_recovery(selector)?
            .then_some(location))
    }

    fn inspect_consumed_recovery(
        &self,
        current: &ConfigurationDocument,
        current_bytes: &[u8],
        report: &mut MigrationResourceReport,
    ) -> Result<(), ConfigurationError> {
        let Some((selector, location)) = Self::migration_recovery(&report.resource) else {
            return Ok(());
        };
        let recovery = self.storage.read_legacy_recovery(selector);
        if matches!(recovery, Ok(None)) {
            return Ok(());
        }
        report.recovery_location = Some(location);
        let required = || ConfigurationError::new("recovery_required");
        let bytes = recovery.map_err(|_| required())?.ok_or_else(required)?;
        #[cfg(all(test, windows))]
        if let Some(hook) = self.after_consumed_recovery_read.lock().take() {
            hook();
        }
        match current {
            ConfigurationDocument::RuntimeSettings(settings) => {
                let (_, legacy, rebind) = classify_settings(&bytes).map_err(|_| required())?;
                if !legacy {
                    return Err(required());
                }
                if rebind && settings.ptt.bindings.is_empty() {
                    report.ptt_rebind_required = true;
                    report.code = Some("ptt_rebind_required".into());
                }
            }
            ConfigurationDocument::AircraftBindings(_) => {
                if !strict_json(&bytes).is_ok_and(|value| value.get("format_version").is_none())
                    || decode(&report.resource, Some(&bytes)).is_err()
                {
                    return Err(required());
                }
            }
            ConfigurationDocument::RuntimeEnvironment(_) => unreachable!(),
        }
        #[cfg(windows)]
        if self.guarded_integration {
            if bytes == current_bytes {
                return Err(required());
            }
            let (selector, _) = Self::migration_recovery(&report.resource).ok_or_else(required)?;
            self.storage
                .retain_legacy(selector, &bytes)
                .map_err(|_| required())?;
            let relative = Self::relative(&report.resource).map_err(|_| required())?;
            if self
                .storage
                .read(&relative)
                .map_err(|_| required())?
                .as_deref()
                != Some(current_bytes)
            {
                return Err(required());
            }
        }
        #[cfg(not(windows))]
        let _ = current_bytes;
        Ok(())
    }

    /// Validate the fixed inventory first, then independently commit recognized legacy resources.
    pub fn prepare_migration(&self) -> MigrationReport {
        let _admission = self.admission.lock();
        let mut resources = vec![
            ConfigurationResource::RuntimeSettings,
            ConfigurationResource::RuntimeEnvironment,
        ];
        resources.extend(
            kiki_core::aircraft::AircraftDefinition::available()
                .into_iter()
                .map(|d| ConfigurationResource::AircraftBindings {
                    resource_key: d.id.clone(),
                }),
        );
        let mut candidates = Vec::new();
        for resource in resources {
            let relative = Self::relative(&resource).expect("catalog resource");
            let location = relative.to_string_lossy().replace('\\', "/");
            let mut report = MigrationResourceReport {
                resource: resource.clone(),
                location,
                status: "unchanged".into(),
                code: None,
                revision: None,
                generation: None,
                durability_confirmed: None,
                recovery_location: None,
                ptt_rebind_required: false,
            };
            let parsed = self
                .storage
                .read(&relative)
                .map_err(ConfigurationError::from)
                .and_then(|bytes| {
                    let Some(bytes) = bytes else {
                        report.recovery_location = self.observed_recovery_location(&resource)?;
                        if report.recovery_location.is_some() {
                            return Err(ConfigurationError::new("recovery_required"));
                        }
                        decode(&resource, None)?;
                        report.code = Some("defaults".into());
                        return Ok(None);
                    };
                    let (document, migrate, rebind) = match &resource {
                        ConfigurationResource::RuntimeSettings => classify_settings(&bytes)?,
                        ConfigurationResource::AircraftBindings { .. } => {
                            let value = strict_json(&bytes)?;
                            let (doc, _) = decode(&resource, Some(&bytes))?;
                            (doc, value.get("format_version").is_none(), false)
                        }
                        ConfigurationResource::RuntimeEnvironment => {
                            decode(&resource, Some(&bytes))?;
                            validate_environment_for_migration(&bytes)?;
                            return Ok(None);
                        }
                    };
                    if !migrate {
                        self.inspect_consumed_recovery(&document, &bytes, &mut report)?;
                    }
                    Ok(migrate.then_some((bytes, document, rebind)))
                });
            match parsed {
                Ok(candidate) => candidates.push((report, candidate)),
                Err(_) => {
                    report.status = "blocked".into();
                    if report.recovery_location.is_none() {
                        report.recovery_location = self
                            .observed_recovery_location(&report.resource)
                            .ok()
                            .flatten();
                    }
                    report.code = Some(
                        if report.recovery_location.is_some() {
                            "recovery_required"
                        } else {
                            "invalid_resource"
                        }
                        .into(),
                    );
                    candidates.push((report, None));
                }
            }
        }
        for (report, candidate) in &mut candidates {
            let Some((original, document, rebind)) = candidate else {
                continue;
            };
            let relative = Self::relative(&report.resource).expect("validated resource");
            let (selector, location) =
                Self::migration_recovery(&report.resource).expect("migration resource");
            report.recovery_location = Some(location);
            let mut state = self.state.lock();
            let prepared = encode(&report.resource, document, Some(original), None);
            let result = prepared.and_then(|bytes| {
                self.storage
                    .retain_legacy(selector, original)
                    .map_err(|_| ConfigurationError::new("recovery_required"))?;
                #[cfg(all(test, windows))]
                if let Some(hook) = self.after_migration_retention.lock().take() {
                    hook();
                }

                #[cfg(windows)]
                if self.guarded_integration
                    && self
                        .storage
                        .read(&relative)
                        .map_err(|_| ConfigurationError::new("recovery_required"))?
                        .as_deref()
                        != Some(original.as_slice())
                {
                    return Err(ConfigurationError::new("recovery_required"));
                }
                let generated = generation(&strict_json(&bytes)?)?;
                #[cfg(test)]
                if self
                    .fail_next_commit
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    return Err(ConfigurationError::new("persistence_failed"));
                }
                self.storage
                    .replace_with_durability(&relative, &bytes)
                    .map(|durable| (durable, generated, bytes))
                    .map_err(|_| ConfigurationError::new("persistence_failed"))
            });
            match result {
                Err(error) => {
                    report.status = "blocked".into();
                    report.code = Some(error.code);
                }
                Ok((durable, generated, committed)) => {
                    #[cfg(test)]
                    let durable = durable
                        && !self
                            .unconfirm_migration_durability
                            .swap(false, std::sync::atomic::Ordering::SeqCst);
                    report.generation = Some(generated);
                    state.observations.remove(&report.resource);
                    #[cfg(test)]
                    if let Some(hook) = self.after_migration_replace.lock().take() {
                        hook();
                    }
                    #[cfg(test)]
                    let readback = if self
                        .fail_migration_readback
                        .swap(false, std::sync::atomic::Ordering::SeqCst)
                    {
                        Err(ConfigurationError::new("unavailable"))
                    } else {
                        self.read_locked(&report.resource, &mut state)
                    };
                    #[cfg(not(test))]
                    let readback = self.read_locked(&report.resource, &mut state);
                    if state
                        .observations
                        .get(&report.resource)
                        .is_some_and(|o| o.bytes.as_deref() == Some(committed.as_slice()))
                    {
                        report.revision = readback.ok().map(|s| s.revision);
                    } else {
                        state.observations.remove(&report.resource);
                    }
                    report.status = "migrated".into();
                    report.durability_confirmed = Some(durable);
                    report.ptt_rebind_required = *rebind;
                    report.code = if report.revision.is_none() {
                        Some("readback_failed".into())
                    } else if !durable {
                        Some("durability_unconfirmed".into())
                    } else if *rebind {
                        Some("ptt_rebind_required".into())
                    } else {
                        None
                    };
                }
            }
        }
        MigrationReport {
            resources: candidates.into_iter().map(|(r, _)| r).collect(),
        }
    }
    pub fn set_application_handler(&self, handler: Arc<ApplicationHandler>) {
        *self.handler.write() = Some(handler);
    }
    pub(crate) fn clear_application_handler(&self) {
        *self.handler.write() = None;
    }
    fn relative(resource: &ConfigurationResource) -> Result<PathBuf, ConfigurationError> {
        Ok(match resource {
            ConfigurationResource::RuntimeSettings => "config/settings.json".into(),
            ConfigurationResource::RuntimeEnvironment => "config/.env".into(),
            ConfigurationResource::AircraftBindings { resource_key } => {
                if !valid_aircraft_key(resource_key) {
                    return Err(ConfigurationError::new("invalid_request"));
                }
                PathBuf::from("aircraft")
                    .join(resource_key)
                    .join("ptt-bindings.json")
            }
        })
    }
    fn identity(&self, path: &Path) -> String {
        match std::fs::metadata(path) {
            Ok(m) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    format!(
                        "{}:{}:{}:{}:{}",
                        m.dev(),
                        m.ino(),
                        m.ctime(),
                        m.ctime_nsec(),
                        m.len()
                    )
                }
                #[cfg(not(unix))]
                {
                    format!("{:?}:{:?}:{}", m.created(), m.modified(), m.len())
                }
            }
            Err(_) => "absent".into(),
        }
    }
    fn read_locked(
        &self,
        resource: &ConfigurationResource,
        state: &mut OwnerState,
    ) -> Result<ConfigurationSnapshot, ConfigurationError> {
        let relative = Self::relative(resource)?;
        let bytes = self
            .storage
            .read(&relative)
            .map_err(|_| ConfigurationError::new("unavailable"))?;
        let identity = self.identity(&self.storage.path(&relative)?);
        let (document, generation) = decode(resource, bytes.as_deref())?;
        let observation = state
            .observations
            .entry(resource.clone())
            .or_insert_with(|| Observation {
                bytes: bytes.clone(),
                identity: identity.clone(),
                revision: format!("{}:{}:{}", self.incarnation, Uuid::new_v4(), generation),
            });
        if observation.bytes != bytes || observation.identity != identity {
            *observation = Observation {
                bytes: bytes.clone(),
                identity,
                revision: format!("{}:{}:{}", self.incarnation, Uuid::new_v4(), generation),
            };
        }
        Ok(ConfigurationSnapshot {
            resource: resource.clone(),
            revision: observation.revision.clone(),
            document,
            defaults: bytes.is_none(),
        })
    }
    pub fn read(
        &self,
        resource: ConfigurationResource,
    ) -> Result<ConfigurationSnapshot, ConfigurationError> {
        self.read_locked(&resource, &mut self.state.lock())
    }
    pub fn observe(
        &self,
    ) -> (
        ConfigurationProjection,
        tokio::sync::broadcast::Receiver<ConfigurationProjection>,
    ) {
        let state = self.state.lock();
        let receiver = self.changes.subscribe();
        (self.projection(&state), receiver)
    }
    fn projection(&self, state: &OwnerState) -> ConfigurationProjection {
        ConfigurationProjection {
            instance_id: self.incarnation.to_string(),
            revision: state.projection_revision,
            applications: state.applications.values().cloned().collect(),
        }
    }
    pub fn application_state(&self) -> Vec<ConfigurationCommit> {
        self.state.lock().applications.values().cloned().collect()
    }
    pub fn update(&self, update: ConfigurationUpdate) -> ConfigurationCommit {
        let _admission = self.admission.lock();
        let resource = update.resource.clone();
        match self.commit(&update, None, true) {
            Ok(result) => result,
            Err(error) => ConfigurationCommit {
                resource,
                status: "rejected".into(),
                revision: self
                    .state
                    .lock()
                    .observations
                    .get(&update.resource)
                    .map(|o| o.revision.clone()),
                application: ConfigurationApplication::NotApplicable,
                error: Some(error),
                fields: vec![],
            },
        }
    }
    fn commit(
        &self,
        update: &ConfigurationUpdate,
        secret: Option<(&str, Option<&str>)>,
        retry_failed: bool,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        self.commit_with_failure(update, secret, retry_failed, None)
            .map_err(ConfigurationError::from)
    }

    fn commit_with_failure(
        &self,
        update: &ConfigurationUpdate,
        secret: Option<(&str, Option<&str>)>,
        retry_failed: bool,
        startup_aircraft_apply: Option<&ApplicationHandler>,
    ) -> Result<ConfigurationCommit, CommitFailure> {
        let mut state = self.state.lock();
        if state.projection_revision == u32::MAX {
            return Err(ConfigurationError::new("unavailable").into());
        }
        let previous = self.read_locked(&update.resource, &mut state)?;
        if previous.revision != update.expected_revision {
            return Err(ConfigurationError::new("stale_revision").into());
        }
        validate(&update.resource, &update.document, Some(&previous.document))?;
        if let (
            ConfigurationDocument::RuntimeSettings(old),
            ConfigurationDocument::RuntimeSettings(new),
        ) = (&previous.document, &update.document)
        {
            if old.settings_folder != new.settings_folder {
                return Err(ConfigurationError::new("invalid_request").into());
            }
        }
        let old = state
            .observations
            .get(&update.resource)
            .and_then(|o| o.bytes.clone());
        let relative = Self::relative(&update.resource)?;
        let mut changed = if startup_aircraft_apply.is_some() {
            vec!["bindings".into()]
        } else {
            changed_fields(&previous.document, &update.document)
        };
        // A no-op full-document submission is an explicit application retry.
        // Unrelated edits and automatic field changes never replay failed effects.
        if retry_failed && changed.is_empty() {
            if let Some(previous) = state.applications.get(&update.resource) {
                changed.extend(
                    previous
                        .fields
                        .iter()
                        .filter(|f| f.application == ConfigurationApplication::ApplyFailed)
                        .map(|f| f.key.clone()),
                );
            }
        }
        // Persist spelling-only edits without creating or clearing application work.
        // Check after no-op retry selection so the edit never replays failed fields.
        if let (
            ConfigurationDocument::RuntimeSettings(old),
            ConfigurationDocument::RuntimeSettings(new),
        ) = (&previous.document, &update.document)
        {
            if old.xai.model != new.xai.model
                && effective_grok_model(old.xai.model.as_deref())
                    == effective_grok_model(new.xai.model.as_deref())
            {
                changed.retain(|key| key != "xai.model");
            }
        }
        if let Some((key, _)) = secret {
            changed.push(key.to_string());
        }
        let bytes = encode(&update.resource, &update.document, old.as_deref(), secret)?;
        if matches!(
            update.resource,
            ConfigurationResource::AircraftBindings { .. }
        ) {
            if let Some(old) = &old {
                let parsed: Value = serde_json::from_slice(old)
                    .map_err(|_| ConfigurationError::new("invalid_request"))?;
                if parsed.get("format_version").is_none() {
                    self.storage
                        .retain_legacy_aircraft(&relative, old)
                        .map_err(ConfigurationError::from)?;
                }
            }
        }
        #[cfg(test)]
        if self
            .fail_next_commit
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ConfigurationError::new("persistence_failed").into());
        }
        self.storage
            .replace(&relative, &bytes)
            .map_err(CommitFailure::Replacement)?;
        // A new observation also renews revision for a same-value commit.
        state.observations.remove(&update.resource);
        let committed = self.read_locked(&update.resource, &mut state);
        // Replacement succeeded: never return an uncommitted failure afterward.
        let revision = committed.map(|s| s.revision).unwrap_or_else(|_| {
            format!("{}:{}:{}", self.incarnation, Uuid::new_v4(), Uuid::new_v4())
        });
        drop(state);
        Ok(self.apply_snapshot(
            update,
            revision,
            changed,
            "committed",
            startup_aircraft_apply,
        ))
    }

    /// Startup applies only the fields with live restoration effects.
    pub(crate) fn restore_runtime_settings(
        &self,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        self.apply_current(
            ConfigurationResource::RuntimeSettings,
            &[
                "ptt.bindings",
                "audio.rio_volume",
                "audio.sfx_volume",
                "audio.system_volume",
            ],
        )
    }

    pub(crate) fn activate_ptt(
        &self,
        resource: ConfigurationResource,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        let key = match resource {
            ConfigurationResource::RuntimeSettings => "ptt.bindings",
            ConfigurationResource::AircraftBindings { .. } => "bindings",
            _ => return Err(ConfigurationError::new("invalid_request")),
        };
        self.apply_current(resource, &[key])
    }

    /// The first aircraft may already be active when global startup restore runs.
    /// Seed from the owner's global document even when it cannot apply live.
    pub(crate) fn activate_startup_aircraft_ptt(
        &self,
        resource_key: &str,
        apply: &ApplicationHandler,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        let _admission = self.admission.lock();
        let resource = ConfigurationResource::AircraftBindings {
            resource_key: resource_key.into(),
        };
        let aircraft = self.read(resource.clone())?;
        if aircraft.defaults {
            let global = self.read(ConfigurationResource::RuntimeSettings)?;
            let ConfigurationDocument::RuntimeSettings(settings) = global.document else {
                unreachable!("runtime settings resource has a settings document");
            };
            let update = ConfigurationUpdate {
                resource: resource.clone(),
                expected_revision: aircraft.revision,
                document: ConfigurationDocument::AircraftBindings(settings.ptt.bindings),
            };
            let validation = validate(&resource, &update.document, None);
            let validation_rejected = validation.is_err();
            let seed = validation
                .map_err(CommitFailure::from)
                .and_then(|()| self.commit_with_failure(&update, None, false, Some(apply)));
            return seed.map_err(|failure| {
                let may_use_temporary_bindings = validation_rejected
                    || matches!(&failure, CommitFailure::Replacement(StorageError::Io(_)));
                if may_use_temporary_bindings
                    && self.read(resource.clone()).is_ok_and(|snapshot| {
                        snapshot.defaults && snapshot.revision == update.expected_revision
                    })
                {
                    // Keep temporary bindings outside the persisted aircraft projection.
                    let handler = self.handler.read();
                    let application = handler
                        .as_ref()
                        .map(|_| {
                            summarize(&apply(&resource, &update.document, &["bindings".into()]))
                        })
                        .unwrap_or(ConfigurationApplication::RestartRequired);
                    log::warn!(
                        "[PTT] Startup aircraft seed failed. Temporary binding application: {application:?}"
                    );
                }
                failure.into()
            });
        }
        self.apply_current_admitted(resource, &["bindings"], Some(apply))
    }

    #[cfg(test)]
    pub(crate) fn admission_is_locked(&self) -> bool {
        self.admission.is_locked()
    }

    /// Read and apply under the same admission gate as editor commits.
    fn apply_current(
        &self,
        resource: ConfigurationResource,
        keys: &[&str],
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        let _admission = self.admission.lock();
        self.apply_current_admitted(resource, keys, None)
    }

    fn apply_current_admitted(
        &self,
        resource: ConfigurationResource,
        keys: &[&str],
        startup_apply: Option<&ApplicationHandler>,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        let mut state = self.state.lock();
        if state.projection_revision == u32::MAX {
            return Err(ConfigurationError::new("unavailable"));
        }
        let snapshot = self.read_locked(&resource, &mut state)?;
        if snapshot.defaults && matches!(resource, ConfigurationResource::AircraftBindings { .. }) {
            // The aircraft seed must commit before it can replace flight bindings.
            // A failed seed must not turn an absent resource into an empty map.
            return Err(ConfigurationError::new("unavailable"));
        }
        drop(state);
        let status = if snapshot.defaults {
            "unattempted"
        } else {
            "committed"
        };
        let revision = snapshot.revision;
        Ok(self.apply_snapshot(
            &ConfigurationUpdate {
                resource,
                expected_revision: revision.clone(),
                document: snapshot.document,
            },
            revision,
            keys.iter().map(|key| (*key).into()).collect(),
            status,
            startup_apply,
        ))
    }

    /// Complete one deferred startup binding restore while its revision is current.
    pub(crate) fn retry_startup_ptt(
        &self,
        expected_revision: &str,
        apply: &ApplicationHandler,
    ) -> Result<(), ConfigurationError> {
        let _admission = self.admission.lock();
        let resource = ConfigurationResource::RuntimeSettings;
        let mut state = self.state.lock();
        let snapshot = self.read_locked(&resource, &mut state)?;
        let pending = snapshot.revision == expected_revision
            && state.applications.get(&resource).is_some_and(|result| {
                result.revision.as_deref() == Some(expected_revision)
                    && result
                        .fields
                        .iter()
                        .any(FieldApplication::is_pending_startup_ptt)
            });
        if !pending {
            return Ok(());
        }
        if state.projection_revision == u32::MAX {
            return Err(ConfigurationError::new("unavailable"));
        }
        drop(state);

        // Retirement clears the handler under its write lock.
        let handler = self.handler.read();
        if handler.is_some() {
            let status = if snapshot.defaults {
                "unattempted"
            } else {
                "committed"
            };
            self.apply_snapshot_admitted(
                &ConfigurationUpdate {
                    resource,
                    expected_revision: snapshot.revision.clone(),
                    document: snapshot.document,
                },
                snapshot.revision,
                vec!["ptt.bindings".into()],
                status,
                Some(apply),
            );
        }
        Ok(())
    }

    /// The caller holds admission through application and outcome publication.
    fn apply_snapshot(
        &self,
        update: &ConfigurationUpdate,
        revision: String,
        changed: Vec<String>,
        status: &str,
        startup_apply: Option<&ApplicationHandler>,
    ) -> ConfigurationCommit {
        let handler = self.handler.read();
        let apply = handler
            .as_deref()
            .map(|handler| startup_apply.unwrap_or(handler));
        self.apply_snapshot_admitted(update, revision, changed, status, apply)
    }

    /// The caller holds admission and the handler read guard.
    fn apply_snapshot_admitted(
        &self,
        update: &ConfigurationUpdate,
        revision: String,
        changed: Vec<String>,
        status: &str,
        handler: Option<&ApplicationHandler>,
    ) -> ConfigurationCommit {
        let current = self
            .state
            .lock()
            .observations
            .get(&update.resource)
            .is_some_and(|o| o.revision == revision);
        let mut fields: Vec<FieldApplication> = if !current {
            changed
                .iter()
                .map(|key| FieldApplication {
                    applied_revision: None,
                    key: key.clone(),
                    application: ConfigurationApplication::ApplyFailed,
                })
                .collect()
        } else if let Some(handler) = handler {
            handler(&update.resource, &update.document, &changed)
        } else {
            changed
                .iter()
                .map(|key| FieldApplication {
                    applied_revision: None,
                    key: key.clone(),
                    application: if key.starts_with("services.") || key == "ptt.enabled" {
                        ConfigurationApplication::NotApplicable
                    } else {
                        ConfigurationApplication::RestartRequired
                    },
                })
                .collect()
        };
        for field in &mut fields {
            if field.application == ConfigurationApplication::Applied {
                field.applied_revision = Some(revision.clone());
            }
        }
        if let Some(previous) = self.state.lock().applications.get(&update.resource) {
            for field in &previous.fields {
                if let Some(current) = fields.iter_mut().find(|f| f.key == field.key) {
                    if current.applied_revision.is_none() {
                        current.applied_revision = field.applied_revision.clone();
                    }
                } else if let Some(parent) = fields
                    .iter()
                    .find(|current| field.key.starts_with(&format!("{}.", current.key)))
                {
                    fields.push(FieldApplication {
                        key: field.key.clone(),
                        application: parent.application,
                        applied_revision: parent
                            .applied_revision
                            .clone()
                            .or_else(|| field.applied_revision.clone()),
                    });
                } else {
                    fields.push(field.clone());
                }
            }
        }
        let application = summarize(&fields);
        let result = ConfigurationCommit {
            resource: update.resource.clone(),
            status: status.into(),
            revision: Some(revision),
            application,
            error: (application == ConfigurationApplication::ApplyFailed)
                .then(|| ConfigurationError::new("apply_failed")),
            fields,
        };
        let mut state = self.state.lock();
        state
            .applications
            .insert(update.resource.clone(), result.clone());
        state.projection_revision += 1; // admission checked exhaustion before effects
        let _ = self.changes.send(self.projection(&state));

        result
    }
    /// A shortcut reads and changes one field within the same owner transaction.
    /// Admission serializes shortcuts with full-document editor commits.
    pub fn change_settings(
        &self,
        change: impl FnOnce(&mut Settings) -> Result<(), crate::SettingsError>,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        let _admission = self.admission.lock();
        // Explicit revision admission still rejects if another editor wins between
        // this read and commit. Never retry a stale automatic operation.
        let snapshot = self.read(ConfigurationResource::RuntimeSettings)?;
        let ConfigurationDocument::RuntimeSettings(mut settings) = snapshot.document else {
            unreachable!()
        };
        change(&mut settings).map_err(|_| ConfigurationError::new("invalid_request"))?;
        self.commit(
            &ConfigurationUpdate {
                resource: snapshot.resource,
                expected_revision: snapshot.revision,
                document: ConfigurationDocument::RuntimeSettings(settings),
            },
            None,
            false,
        )
    }
    pub fn credential_status(&self, key: &str) -> Result<CredentialStatus, ConfigurationError> {
        let variable = credential_variable(key)?;
        let mut state = self.state.lock();
        let snapshot = self.read_locked(&ConfigurationResource::RuntimeEnvironment, &mut state)?;
        let bytes = state
            .observations
            .get(&snapshot.resource)
            .and_then(|o| o.bytes.as_deref());
        let entries = environment_entries(bytes)?;
        let configured = entries.iter().any(|e| matches!(e, dotenv::EnvEntry::KeyValue {key,value} if key == variable && !value.is_empty()));
        Ok(CredentialStatus {
            key: key.into(),
            configured,
            available: true,
            revision: snapshot.revision,
        })
    }
    pub fn credential(
        &self,
        key: &str,
        expected_revision: String,
        value: Option<&str>,
    ) -> ConfigurationCommit {
        let _admission = self.admission.lock();
        let resource = ConfigurationResource::RuntimeEnvironment;
        let result = (|| {
            credential_variable(key)?;
            if value.is_some_and(|v| {
                v.is_empty() || !valid_environment_value(v) || v.contains('*') || v.contains('•')
            }) {
                return Err(ConfigurationError::new("invalid_request"));
            }
            let snapshot = self.read(resource.clone())?;
            self.commit(
                &ConfigurationUpdate {
                    resource: resource.clone(),
                    expected_revision,
                    document: snapshot.document,
                },
                Some((key, value)),
                false,
            )
        })();
        result.unwrap_or_else(|error| ConfigurationCommit {
            resource,
            status: "rejected".into(),
            revision: None,
            application: ConfigurationApplication::NotApplicable,
            error: Some(error),
            fields: vec![],
        })
    }
}

fn summarize(fields: &[FieldApplication]) -> ConfigurationApplication {
    use ConfigurationApplication::*;
    for status in [ApplyFailed, RestartRequired, Applied] {
        if fields.iter().any(|f| f.application == status) {
            return status;
        }
    }
    NotApplicable
}
fn generation(value: &Value) -> Result<String, ConfigurationError> {
    match value.get("_kiki_configuration") {
        None => Ok(Uuid::new_v4().to_string()),
        Some(meta) => {
            let object = meta
                .as_object()
                .ok_or_else(|| ConfigurationError::new("invalid_request"))?;
            if object.len() != 1 {
                return Err(ConfigurationError::new("invalid_request"));
            }
            let generation = object
                .get("generation")
                .and_then(Value::as_str)
                .ok_or_else(|| ConfigurationError::new("invalid_request"))?;
            Uuid::parse_str(generation).map_err(|_| ConfigurationError::new("invalid_request"))?;
            Ok(generation.into())
        }
    }
}
fn decode(
    resource: &ConfigurationResource,
    bytes: Option<&[u8]>,
) -> Result<(ConfigurationDocument, String), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    match resource {
        ConfigurationResource::RuntimeSettings => {
            let mut value = match bytes {
                Some(bytes) => strict_json(bytes)?,
                None => serde_json::to_value(Settings {
                    version: 3,
                    ..Settings::default()
                })
                .map_err(|_| invalid())?,
            };
            let generation = generation(&value)?;
            if let Some(audio) = value.get_mut("audio").and_then(Value::as_object_mut) {
                if audio.contains_key("agent_volume") && audio.contains_key("rio_volume") {
                    return Err(invalid());
                }
                if let Some(v) = audio.remove("agent_volume") {
                    audio.insert("rio_volume".into(), v);
                }
            }
            value
                .as_object_mut()
                .ok_or_else(invalid)?
                .remove("_kiki_configuration");
            let settings: Settings =
                serde_json::from_value(value.clone()).map_err(|_| invalid())?;
            if settings.version != 3 {
                return Err(invalid());
            }
            let doc = ConfigurationDocument::RuntimeSettings(Box::new(settings));
            validate(resource, &doc, None)?;
            // Unknown stored fields must not disappear during a subsequent edit.
            reject_unknown(&value, &document_value(&doc))?;
            Ok((doc, generation))
        }
        ConfigurationResource::AircraftBindings { .. } => {
            let value: Value = match bytes {
                Some(b) => strict_json(b)?,
                None => serde_json::json!({}),
            };
            let generation = generation(&value)?;
            let bindings = if let Some(version) = value.get("format_version") {
                if version != 1
                    || value
                        .as_object()
                        .is_none_or(|o| o.len() != 3 || !o.contains_key("_kiki_configuration"))
                {
                    return Err(invalid());
                }
                value.get("bindings").ok_or_else(invalid)?.clone()
            } else {
                value
            };
            let map = serde_json::from_value(bindings.clone()).map_err(|_| invalid())?;
            let doc = ConfigurationDocument::AircraftBindings(map);
            reject_unknown(&bindings, &document_value(&doc))?;
            validate(resource, &doc, None)?;
            Ok((doc, generation))
        }
        ConfigurationResource::RuntimeEnvironment => {
            let entries = environment_entries(bytes)?;
            let mut values = BTreeMap::new();
            for key in config_registry::all_keys()
                .iter()
                .filter(|k| k.file == config_registry::ConfigFile::Env && !k.secret)
            {
                let variable = config_registry::dot_key_to_env_var(key.key).ok_or_else(invalid)?;
                let value = entries.iter().find_map(|e| match e {
                    dotenv::EnvEntry::KeyValue { key, value } if key == variable => {
                        Some(value.clone())
                    }
                    _ => None,
                });
                values.insert(key.key.into(), value);
            }
            let text = bytes
                .map(std::str::from_utf8)
                .transpose()
                .map_err(|_| invalid())?
                .unwrap_or("");
            let generations: Vec<_> = text
                .lines()
                .filter(|line| {
                    line.trim_start()
                        .starts_with("# kiki-configuration-generation")
                })
                .map(|line| {
                    line.strip_prefix("# kiki-configuration-generation: ")
                        .ok_or_else(invalid)
                })
                .collect::<Result<Vec<_>, _>>()?;
            if generations.len() > 1 {
                return Err(invalid());
            }
            let generation = match generations.first() {
                Some(g) => {
                    Uuid::parse_str(g).map_err(|_| invalid())?;
                    g.to_string()
                }
                None => Uuid::new_v4().to_string(),
            };
            Ok((
                ConfigurationDocument::RuntimeEnvironment(values),
                generation,
            ))
        }
    }
}
fn environment_entries(bytes: Option<&[u8]>) -> Result<Vec<dotenv::EnvEntry>, ConfigurationError> {
    let text = bytes
        .map(std::str::from_utf8)
        .transpose()
        .map_err(|_| ConfigurationError::new("invalid_request"))?
        .unwrap_or("");
    let entries = dotenv::parse_env_entries(text);
    let mut seen = std::collections::HashSet::new();
    for entry in &entries {
        if let dotenv::EnvEntry::KeyValue { key, .. } = entry {
            if !seen.insert(key) {
                return Err(ConfigurationError::new("invalid_request"));
            }
        }
    }
    Ok(entries)
}
fn validate_environment_for_migration(bytes: &[u8]) -> Result<(), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    for entry in environment_entries(Some(bytes))? {
        if let dotenv::EnvEntry::KeyValue { key, value } = entry {
            if let Some(spec) = config_registry::all_keys().iter().find(|spec| {
                spec.file == config_registry::ConfigFile::Env
                    && config_registry::dot_key_to_env_var(spec.key) == Some(key.as_str())
            }) {
                // The reader trims values and treats blanks as absent before
                // applying process/file/default precedence.
                let value = value.trim();
                if value.is_empty() {
                    continue;
                }
                // The runtime reader accepts any value for this legacy boolean:
                // recognized truthy spellings enable it, all others disable it.
                // New writes still use the stricter registry validator.
                if spec.key != "core.enable-capability-stream"
                    && config_registry::validate_value(spec.key, value).is_err()
                {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}
fn valid_environment_value(value: &str) -> bool {
    if value.contains(['\r', '\n']) {
        return false;
    }
    matches!(dotenv::parse_env_entries(&format!("KIKI_VALUE={value}")).as_slice(),[dotenv::EnvEntry::KeyValue{value:parsed,..}] if parsed==value)
}
fn credential_variable(key: &str) -> Result<&'static str, ConfigurationError> {
    let spec =
        config_registry::find_key(key).ok_or_else(|| ConfigurationError::new("invalid_request"))?;
    if !spec.secret || spec.file != config_registry::ConfigFile::Env {
        return Err(ConfigurationError::new("invalid_request"));
    }
    config_registry::dot_key_to_env_var(key)
        .ok_or_else(|| ConfigurationError::new("invalid_request"))
}
fn document_value(document: &ConfigurationDocument) -> Value {
    match document {
        ConfigurationDocument::RuntimeSettings(s) => serde_json::to_value(s),
        ConfigurationDocument::AircraftBindings(b) => serde_json::to_value(b),
        ConfigurationDocument::RuntimeEnvironment(e) => serde_json::to_value(e),
    }
    .expect("serializable configuration document")
}
fn require_complete(input: &Value, shape: &Value) -> Result<(), ConfigurationError> {
    if let (Some(input), Some(shape)) = (input.as_object(), shape.as_object()) {
        if input.len() != shape.len() {
            return Err(ConfigurationError::new("invalid_request"));
        }
        for (key, value) in shape {
            require_complete(
                input
                    .get(key)
                    .ok_or_else(|| ConfigurationError::new("invalid_request"))?,
                value,
            )?;
        }
    }
    Ok(())
}
fn reject_unknown(input: &Value, shape: &Value) -> Result<(), ConfigurationError> {
    if let Some(shape) = shape.as_object() {
        let input = input
            .as_object()
            .ok_or_else(|| ConfigurationError::new("invalid_request"))?;
        for (key, value) in input {
            let expected = shape
                .get(key)
                .ok_or_else(|| ConfigurationError::new("invalid_request"))?;
            reject_unknown(value, expected)?;
        }
    }
    Ok(())
}
/// Decode the complete draft sent by either Settings host using the same
/// field rules as configuration admission, without opening the settings store.
pub fn validate_vr_preview_draft(value: &Value) -> Result<VrSettingsCompat, ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    let shape = serde_json::to_value(VrSettingsCompat::default()).map_err(|_| invalid())?;
    reject_unknown(value, &shape)?;
    require_complete(value, &shape)?;

    // Validate before narrowing to f32 so out-of-range values cannot round
    // onto an accepted bound. Canonical stored f32 offsets also round-trip.
    validate_raw_vr_numbers(value, true)?;
    let vr = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let settings = Settings {
        vr,
        ..Settings::default()
    };
    validate_settings_registry(&settings, |key| key.starts_with("vr."))?;
    validate_vr_fields(&settings.vr)?;
    Ok(settings.vr)
}

fn validate_settings_registry(
    settings: &Settings,
    include: impl Fn(&str) -> bool,
) -> Result<(), ConfigurationError> {
    for key in config_registry::all_keys()
        .iter()
        .filter(|key| key.file == config_registry::ConfigFile::Settings && include(key.key))
    {
        if let Ok(Some(value)) = crate::settings_accessor::get_field(settings, key.key) {
            config_registry::validate_value(key.key, &value)
                .map_err(|_| ConfigurationError::new("invalid_request"))?;
        }
    }
    Ok(())
}

fn validate_vr_fields(vr: &VrSettingsCompat) -> Result<(), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    // Additional VR fields outside the flat registry still have finite,
    // bounded owning settings semantics.
    if !vr.extra.is_empty() {
        return Err(invalid());
    }
    if !["glance", "readable", "fine", "custom"]
        .contains(&vr.accessibility.font_size_preset.as_str())
    {
        return Err(invalid());
    }
    if vr
        .style_overrides
        .opacity
        .is_some_and(|v| !(0.0..=1.0).contains(&v))
    {
        return Err(invalid());
    }
    for value in [
        vr.style_overrides.subtitle_font_size,
        vr.style_overrides.comms_font_size,
        vr.style_overrides.checklist_font_size,
        vr.style_overrides.padding_px,
    ]
    .into_iter()
    .flatten()
    {
        if !value.is_finite() || value < 0.0 {
            return Err(invalid());
        }
    }
    if !(0.0..=1.0).contains(&vr.earcons.volume) {
        return Err(invalid());
    }
    for zone in [&vr.subtitle, &vr.comms_card, &vr.checklist] {
        if !(1..=8).contains(&zone.max_stack)
            || !zone.width_m.is_finite()
            || zone.width_m <= 0.0
            || !zone.depth_m.is_finite()
            || zone.depth_m <= 0.0
            || !(1..=64).contains(&zone.slice_count)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

fn validate(
    resource: &ConfigurationResource,
    document: &ConfigurationDocument,
    previous: Option<&ConfigurationDocument>,
) -> Result<(), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    match (resource, document) {
        (ConfigurationResource::RuntimeSettings, ConfigurationDocument::RuntimeSettings(s)) => {
            if s.version != 3 {
                return Err(invalid());
            }
            validate_settings_registry(s, |_| true)?;
            validate_vr_fields(&s.vr)?;
            Ok(())
        }
        (
            ConfigurationResource::AircraftBindings { .. },
            ConfigurationDocument::AircraftBindings(b),
        ) => {
            if b.values().any(|v| {
                !valid_ptt_binding_fields(&v.device_name, &v.display_name, v.device_uuid.as_deref())
            }) {
                Err(invalid())
            } else {
                Ok(())
            }
        }
        (
            ConfigurationResource::RuntimeEnvironment,
            ConfigurationDocument::RuntimeEnvironment(e),
        ) => {
            let expected = config_registry::all_keys()
                .iter()
                .filter(|k| k.file == config_registry::ConfigFile::Env && !k.secret)
                .count();
            if e.len() != expected {
                return Err(invalid());
            }
            for (key, value) in e {
                let spec = config_registry::find_key(key).ok_or_else(invalid)?;
                if spec.secret || spec.file != config_registry::ConfigFile::Env {
                    return Err(invalid());
                }
                if let Some(value) = value {
                    if !valid_environment_value(value) {
                        return Err(invalid());
                    }
                    // Stored-reader compatibility is broader than new-write admission.
                    // Unrelated edits (including credential removal) preserve retained
                    // values; every newly changed value still uses the strict registry.
                    let retained = matches!(previous,
                        Some(ConfigurationDocument::RuntimeEnvironment(old))
                            if old.get(key) == Some(&Some(value.clone())));
                    if !retained {
                        config_registry::validate_value(key, value).map_err(|_| invalid())?;
                    }
                }
            }
            Ok(())
        }
        _ => Err(invalid()),
    }
}
fn encode(
    resource: &ConfigurationResource,
    document: &ConfigurationDocument,
    old: Option<&[u8]>,
    secret: Option<(&str, Option<&str>)>,
) -> Result<Vec<u8>, ConfigurationError> {
    let generation = Uuid::new_v4().to_string();
    match (resource, document) {
        (
            ConfigurationResource::RuntimeEnvironment,
            ConfigurationDocument::RuntimeEnvironment(values),
        ) => {
            let entries = environment_entries(old)?;
            let mut changes: BTreeMap<String, Option<String>> = values
                .iter()
                .filter_map(|(key, value)| {
                    let variable = config_registry::dot_key_to_env_var(key).unwrap();
                    let current = entries.iter().find_map(|e| match e {
                        dotenv::EnvEntry::KeyValue { key, value } if key == variable => {
                            Some(value.clone())
                        }
                        _ => None,
                    });
                    (current != *value).then(|| (variable.to_string(), value.clone()))
                })
                .collect();
            if let Some((key, value)) = secret {
                changes.insert(credential_variable(key)?.into(), value.map(str::to_owned));
            }
            let original = old
                .map(std::str::from_utf8)
                .transpose()
                .map_err(|_| ConfigurationError::new("invalid_request"))?
                .unwrap_or("");
            let mut text = String::new();
            for line in original.lines() {
                if line.starts_with("# kiki-configuration-generation:") {
                    continue;
                }
                let changed = line
                    .split_once('=')
                    .is_some_and(|(key, _)| changes.contains_key(key.trim()));
                if !changed {
                    text.push_str(line);
                    text.push('\n');
                }
            }
            for (key, value) in changes {
                if let Some(value) = value {
                    text.push_str(&key);
                    text.push('=');
                    text.push_str(&value);
                    text.push('\n');
                }
            }
            text.push_str(&format!("# kiki-configuration-generation: {generation}\n"));
            Ok(text.into_bytes())
        }
        _ => {
            let value = match document {
                ConfigurationDocument::RuntimeSettings(_) => {
                    let mut v = document_value(document);
                    v.as_object_mut().unwrap().insert(
                        "_kiki_configuration".into(),
                        serde_json::json!({"generation":generation}),
                    );
                    v
                }
                ConfigurationDocument::AircraftBindings(_) => {
                    serde_json::json!({"format_version":1,"_kiki_configuration":{"generation":generation},"bindings":document_value(document)})
                }
                _ => return Err(ConfigurationError::new("invalid_request")),
            };
            serde_json::to_vec_pretty(&value)
                .map_err(|_| ConfigurationError::new("invalid_request"))
        }
    }
}
// Mirrors Rio's resolveXaiModel default and legacy spelling.
fn effective_grok_model(model: Option<&str>) -> &str {
    // ECMAScript trim includes BOM and excludes NEXT LINE.
    let model = model
        .unwrap_or_default()
        .trim_matches(|c: char| c == '\u{feff}' || (c != '\u{0085}' && c.is_whitespace()));
    match model {
        "" | "grok-2-realtime" => "grok-voice-3.0",
        model => model,
    }
}

fn changed_fields(old: &ConfigurationDocument, new: &ConfigurationDocument) -> Vec<String> {
    fn visit(old: &Value, new: &Value, path: String, keys: &mut Vec<String>) {
        if old == new {
            return;
        }
        if let (Some(a), Some(b)) = (old.as_object(), new.as_object()) {
            for key in a
                .keys()
                .chain(b.keys())
                .collect::<std::collections::BTreeSet<_>>()
            {
                visit(
                    a.get(key).unwrap_or(&Value::Null),
                    b.get(key).unwrap_or(&Value::Null),
                    if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    },
                    keys,
                );
            }
        } else {
            keys.push(path);
        }
    }
    let mut keys = vec![];
    visit(
        &document_value(old),
        &document_value(new),
        if matches!(new, ConfigurationDocument::AircraftBindings(_)) {
            "bindings".into()
        } else {
            String::new()
        },
        &mut keys,
    );
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vr_preview_requires_the_complete_known_draft_tree() {
        let mut value = serde_json::to_value(VrSettingsCompat::default()).unwrap();
        value["cylinder_vertical_offset_m"] = serde_json::json!(f64::from(1.2_f32));
        value["comms_card"]["width_m"] = serde_json::json!(9.0);
        assert!(validate_vr_preview_draft(&value).is_ok());

        for (path, invalid) in [
            ("/cylinder_vertical_offset_m", serde_json::json!(1.20000001)),
            ("/cylinder_radius_m", serde_json::json!(0.4999999999)),
            ("/style_overrides/comms_font_size", serde_json::json!(1e100)),
            ("/subtitle/max_stack", serde_json::json!(0)),
            ("/comms_card/depth_m", serde_json::json!(0)),
            ("/checklist/slice_count", serde_json::json!(65)),
            ("/earcons", serde_json::json!([true, 1])),
        ] {
            let mut draft = value.clone();
            *draft.pointer_mut(path).unwrap() = invalid;
            assert!(validate_vr_preview_draft(&draft).is_err(), "{path}");
        }

        for path in [
            "",
            "/style_overrides",
            "/subtitle",
            "/earcons",
            "/accessibility",
        ] {
            let mut draft = value.clone();
            draft
                .pointer_mut(path)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unknown".into(), serde_json::json!(true));
            assert!(validate_vr_preview_draft(&draft).is_err(), "{path}");
        }

        value["style_overrides"]
            .as_object_mut()
            .unwrap()
            .remove("padding_px");
        assert!(validate_vr_preview_draft(&value).is_err());
    }

    #[cfg(windows)]
    fn windows_paths(root: std::path::PathBuf) -> kiki_core::paths::AppPaths {
        use kiki_core::paths::{AppMode, AppPaths};
        AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        }
    }

    #[cfg(windows)]
    #[test]
    fn migration_interrupted_child() {
        let Some(root) = std::env::var_os("KIKI_MIGRATION_CHILD_ROOT") else {
            return;
        };
        let paths = windows_paths(root.into());
        let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        *owner.after_migration_retention.lock() = Some(Box::new(move || {
            std::fs::write(paths.root.join("ready"), b"ready").unwrap();
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }));
        owner.prepare_migration();
    }

    #[cfg(windows)]
    #[test]
    fn killed_guarded_migration_retries_retained_original() {
        struct ChildGuard(std::process::Child);
        impl Drop for ChildGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let paths = windows_paths(temp.path().join("Kiki"));
        crate::application::integration::windows_tests::fixture::dir(&paths.root);
        crate::application::integration::windows_tests::fixture::dir(&paths.config);
        let original = serde_json::to_vec(&legacy_fixture()).unwrap();
        crate::application::integration::windows_tests::fixture::write(
            &paths.config.join("settings.json"),
            &original,
        );
        crate::application::identity::run_stopped_identity_action(
            &paths,
            crate::application::identity::IdentityAction::InitializeLegacy,
        )
        .unwrap();
        let mut child = ChildGuard(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "configuration::tests::migration_interrupted_child",
                ])
                .env("KIKI_MIGRATION_CHILD_ROOT", &paths.root)
                .spawn()
                .unwrap(),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !paths.root.join("ready").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "child readiness timed out"
            );
            assert!(child.0.try_wait().unwrap().is_none(), "child exited early");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        assert_eq!(
            std::fs::read(paths.config.join("settings.json")).unwrap(),
            original
        );
        assert_eq!(
            std::fs::read(paths.config.join("settings.legacy-recovery.json")).unwrap(),
            original
        );
        let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        assert_eq!(report.resources[0].durability_confirmed, Some(true));
        assert_ne!(
            std::fs::read(paths.config.join("settings.json")).unwrap(),
            original
        );
        assert_eq!(
            std::fs::read(paths.config.join("settings.legacy-recovery.json")).unwrap(),
            original
        );
    }

    #[cfg(windows)]
    #[test]
    fn guarded_windows_orphan_and_invalid_authority_preserve_repair_evidence() {
        for authority in [None, Some(b"{broken".as_slice())] {
            let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
            let paths = windows_paths(temp.path().join("Kiki"));
            crate::application::integration::windows_tests::fixture::dir(&paths.root);
            crate::application::integration::windows_tests::fixture::dir(&paths.config);
            let original = serde_json::to_vec(&legacy_fixture()).unwrap();
            let recovery = paths.config.join("settings.legacy-recovery.json");
            let current = paths.config.join("settings.json");
            crate::application::integration::windows_tests::fixture::write(&recovery, &original);
            if let Some(bytes) = authority {
                crate::application::integration::windows_tests::fixture::write(&current, bytes);
            }
            crate::application::identity::run_stopped_identity_action(
                &paths,
                crate::application::identity::IdentityAction::InitializeLegacy,
            )
            .unwrap();
            let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
            let report = owner.prepare_migration();
            let item = &report.resources[0];
            assert_eq!(item.status, "blocked");
            assert_eq!(item.code.as_deref(), Some("recovery_required"));
            assert_eq!(
                item.recovery_location.as_deref(),
                Some("config/settings.legacy-recovery.json")
            );
            assert_eq!(std::fs::read(&recovery).unwrap(), original);
            match authority {
                Some(bytes) => assert_eq!(std::fs::read(&current).unwrap(), bytes),
                None => assert!(!current.exists()),
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn guarded_windows_migration_retains_and_reconfirms_without_replay() {
        use kiki_core::paths::{AppMode, AppPaths};
        let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
        let root = temp.path().join("Kiki");
        let paths = AppPaths {
            config: root.join("config"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root: root.clone(),
        };
        crate::application::integration::windows_tests::fixture::dir(&root);
        crate::application::integration::windows_tests::fixture::dir(&root.join("config"));
        crate::application::integration::windows_tests::fixture::dir(&root.join("aircraft"));
        crate::application::integration::windows_tests::fixture::dir(&root.join("aircraft/F-14"));
        let old = br#"{ "version":2,"audio":{"input_volume":0.6,"output_volume":0.8,"agent_volume":0.7},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"auto_detect":false},"services":{"auto_start":false,"start_on_boot":true} }"#;
        let aircraft =
            br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
        crate::application::identity::run_stopped_identity_action(
            &paths,
            crate::application::identity::IdentityAction::InitializeLegacy,
        )
        .unwrap();
        let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        crate::application::integration::windows_tests::fixture::write(
            &root.join("config/settings.json"),
            old,
        );
        crate::application::integration::windows_tests::fixture::write(
            &root.join("aircraft/F-14/ptt-bindings.json"),
            aircraft,
        );
        let environment = b"CORE_HTTP_PORT=7201\nCORE_WS_PORT=7202\n";
        crate::application::integration::windows_tests::fixture::write(
            &root.join("config/.env"),
            environment,
        );
        let stale = owner
            .read(ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into(),
            })
            .unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        assert_eq!(report.resources[0].durability_confirmed, Some(true));
        assert!(report.resources[0].ptt_rebind_required);
        let aircraft_report = report.resources.iter().find(|r| matches!(&r.resource, ConfigurationResource::AircraftBindings { resource_key } if resource_key == "F-14")).unwrap();
        assert_eq!(
            aircraft_report.status, "migrated",
            "{:?}",
            aircraft_report.code
        );
        assert_eq!(aircraft_report.durability_confirmed, Some(true));
        let aircraft_installed =
            std::fs::read(root.join("aircraft/F-14/ptt-bindings.json")).unwrap();
        let aircraft_generation = serde_json::from_slice::<Value>(&aircraft_installed).unwrap()
            ["_kiki_configuration"]["generation"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(
            aircraft_report.generation.as_deref(),
            Some(aircraft_generation.as_str())
        );
        assert_eq!(
            std::fs::read(root.join("config/settings.legacy-recovery.json")).unwrap(),
            old
        );
        assert_eq!(
            std::fs::read(root.join("aircraft/F-14/ptt-bindings.legacy-recovery.json")).unwrap(),
            aircraft
        );
        let installed = std::fs::read(root.join("config/settings.json")).unwrap();
        let rejected = owner.update(ConfigurationUpdate {
            resource: stale.resource,
            expected_revision: stale.revision,
            document: stale.document,
        });
        assert_eq!(rejected.error.unwrap().code, "stale_revision");
        drop(owner);
        let (owner, _) = ConfigurationOwner::open_integration(&paths).unwrap();
        let retry = owner.prepare_migration();
        assert_eq!(retry.resources[0].status, "unchanged");
        assert!(retry.resources[0].ptt_rebind_required);
        let aircraft_retry = retry.resources.iter().find(|r| matches!(&r.resource, ConfigurationResource::AircraftBindings { resource_key } if resource_key == "F-14")).unwrap();
        assert_eq!(aircraft_retry.status, "unchanged");
        assert_eq!(
            std::fs::read(root.join("aircraft/F-14/ptt-bindings.json")).unwrap(),
            aircraft_installed
        );
        assert_eq!(
            std::fs::read(root.join("aircraft/F-14/ptt-bindings.legacy-recovery.json")).unwrap(),
            aircraft
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&aircraft_installed).unwrap()["_kiki_configuration"]
                ["generation"],
            aircraft_generation
        );
        assert_eq!(
            std::fs::read(root.join("config/settings.json")).unwrap(),
            installed
        );
        assert_eq!(
            std::fs::read(root.join("config/.env")).unwrap(),
            environment
        );
        let environment_entries: Vec<_> = std::fs::read_dir(root.join("config"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().starts_with(".env"))
            .collect();
        assert_eq!(environment_entries, vec![std::ffi::OsString::from(".env")]);
        let recovery = root.join("config/settings.legacy-recovery.json");
        *owner.after_consumed_recovery_read.lock() =
            Some(Box::new(move || std::fs::remove_file(recovery).unwrap()));
        let missing = owner.prepare_migration();
        assert_eq!(missing.resources[0].status, "blocked");
        assert_eq!(
            missing.resources[0].code.as_deref(),
            Some("recovery_required")
        );
        assert!(!root.join("config/settings.legacy-recovery.json").exists());
        assert_eq!(
            std::fs::read(root.join("config/settings.json")).unwrap(),
            installed
        );
    }

    #[test]
    fn v3_inspection_rejects_raw_out_of_range_value() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let config = root.join("config");
        std::fs::create_dir(&config).unwrap();
        let mut value = serde_json::to_value(Settings {
            version: 3,
            ..Settings::default()
        })
        .unwrap();
        value["audio"]["input_volume"] = serde_json::json!(1.00000001);
        let bytes = serde_json::to_vec(&value).unwrap();
        let path = config.join("settings.json");
        std::fs::write(&path, &bytes).unwrap();

        assert!(read_persisted_settings(&root).is_err());
        let owner = ConfigurationOwner::open(&root).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert!(!config.join("settings.legacy-recovery.json").exists());
    }

    #[test]
    fn current_global_bindings_keep_existing_admission() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let mut settings = Settings {
            version: 3,
            ..Settings::default()
        };
        settings.ptt.bindings.insert(
            PttTxSlot::TX1,
            PttBindingConfig {
                device_uuid: None,
                device_name: "joystick".into(),
                button_code: 1,
                display_name: "a".repeat(257),
            },
        );
        std::fs::write(
            config.join("settings.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(
            edit(&owner, &snapshot, |s| s.audio.rio_volume = 0.5).status,
            "committed"
        );
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(
            self::settings(&snapshot).ptt.bindings[&PttTxSlot::TX1].display_name,
            settings.ptt.bindings[&PttTxSlot::TX1].display_name
        );
    }

    #[test]
    fn invalid_authority_reports_existing_recovery_without_replay() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let resource_paths = [
            (
                ConfigurationResource::RuntimeSettings,
                "config/settings.json",
                "config/settings.legacy-recovery.json",
                serde_json::to_vec(&legacy_fixture()).unwrap(),
            ),
            (
                ConfigurationResource::AircraftBindings {
                    resource_key: "F-14".into(),
                },
                "aircraft/F-14/ptt-bindings.json",
                "aircraft/F-14/ptt-bindings.legacy-recovery.json",
                b"{}".to_vec(),
            ),
        ];
        for (resource, authority_path, recovery_path, original) in resource_paths {
            let authority = root.path().join(authority_path);
            let recovery = root.path().join(recovery_path);
            std::fs::create_dir_all(authority.parent().unwrap()).unwrap();
            std::fs::write(&authority, b"{broken").unwrap();
            let find = |report: MigrationReport| {
                report
                    .resources
                    .into_iter()
                    .find(|item| item.resource == resource)
                    .unwrap()
            };

            let without_copy = find(owner.prepare_migration());
            assert_eq!(without_copy.status, "blocked");
            assert_eq!(without_copy.code.as_deref(), Some("invalid_resource"));
            assert!(without_copy.recovery_location.is_none());
            assert!(!recovery.exists());
            assert_eq!(std::fs::read(&authority).unwrap(), b"{broken");

            std::fs::write(&recovery, &original).unwrap();
            let with_copy = find(owner.prepare_migration());
            assert_eq!(with_copy.status, "blocked");
            assert_eq!(with_copy.code.as_deref(), Some("recovery_required"));
            assert_eq!(with_copy.recovery_location.as_deref(), Some(recovery_path));
            assert!(with_copy.revision.is_none());
            assert!(with_copy.generation.is_none());
            assert_eq!(std::fs::read(authority).unwrap(), b"{broken");
            assert_eq!(std::fs::read(recovery).unwrap(), original);
        }
    }

    #[test]
    fn absent_authority_with_orphan_recovery_blocks_only_preparation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let owner = ConfigurationOwner::open(&root).unwrap();
        for (resource, authority_path, recovery_path, original) in [
            (
                ConfigurationResource::RuntimeSettings,
                "config/settings.json",
                "config/settings.legacy-recovery.json",
                serde_json::to_vec(&legacy_fixture()).unwrap(),
            ),
            (
                ConfigurationResource::AircraftBindings {
                    resource_key: "F-14".into(),
                },
                "aircraft/F-14/ptt-bindings.json",
                "aircraft/F-14/ptt-bindings.legacy-recovery.json",
                b"{}".to_vec(),
            ),
        ] {
            let recovery = root.join(recovery_path);
            std::fs::create_dir_all(recovery.parent().unwrap()).unwrap();
            for bytes in [original.as_slice(), b"{broken"] {
                std::fs::write(&recovery, bytes).unwrap();
                let item = owner
                    .prepare_migration()
                    .resources
                    .into_iter()
                    .find(|item| item.resource == resource)
                    .unwrap();
                assert_eq!(item.status, "blocked");
                assert_eq!(item.code.as_deref(), Some("recovery_required"));
                assert_eq!(item.recovery_location.as_deref(), Some(recovery_path));
                assert!(item.revision.is_none());
                assert!(owner.read(resource.clone()).unwrap().defaults);
                assert!(read_persisted_settings(&root).unwrap().1);
                assert!(!root.join(authority_path).exists());
                assert_eq!(std::fs::read(&recovery).unwrap(), bytes);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn current_authority_reports_malformed_recovery() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        std::fs::create_dir(&config).unwrap();
        let path = config.join("settings.json");
        let recovery = config.join("settings.legacy-recovery.json");
        let bytes = serde_json::to_vec(&Settings {
            version: 3,
            ..Settings::default()
        })
        .unwrap();
        std::fs::write(&path, &bytes).unwrap();
        std::fs::write(&recovery, b"{broken").unwrap();
        std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600)).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();

        let report = owner.prepare_migration();
        let resource = &report.resources[0];
        assert_eq!(resource.status, "blocked");
        assert_eq!(resource.code.as_deref(), Some("recovery_required"));
        assert_eq!(
            resource.recovery_location.as_deref(),
            Some("config/settings.legacy-recovery.json")
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read(&recovery).unwrap(), b"{broken");

        let older = serde_json::to_vec(&legacy_fixture()).unwrap();
        std::fs::write(&recovery, &older).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert_eq!(std::fs::read(recovery).unwrap(), older);
    }

    #[cfg(unix)]
    #[test]
    fn mismatching_migration_readback_has_no_revision() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::write(&path, serde_json::to_vec(&legacy_fixture()).unwrap()).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let changed_path = path.clone();
        *owner.after_migration_replace.lock() = Some(Box::new(move || {
            let mut value: Value =
                serde_json::from_slice(&std::fs::read(&changed_path).unwrap()).unwrap();
            value["audio"]["input_volume"] = serde_json::json!(0.4);
            std::fs::write(changed_path, serde_json::to_vec(&value).unwrap()).unwrap();
        }));
        let report = owner.prepare_migration();
        let item = &report.resources[0];
        assert_eq!(item.status, "migrated");
        assert_eq!(item.code.as_deref(), Some("readback_failed"));
        assert!(item.generation.is_some());
        assert!(item.revision.is_none());
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let update = edit(&owner, &snapshot, |settings| {
            settings.audio.rio_volume = 0.5
        });
        assert_eq!(update.status, "committed");
    }

    #[cfg(unix)]
    #[test]
    fn reader_waits_for_migration_observation_publication() {
        use std::sync::mpsc;
        use std::time::Duration;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("config")).unwrap();
        std::fs::write(
            root.path().join("config/settings.json"),
            serde_json::to_vec(&legacy_fixture()).unwrap(),
        )
        .unwrap();
        let owner = Arc::new(ConfigurationOwner::open(root.path()).unwrap());
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        *owner.after_migration_replace.lock() = Some(Box::new(move || {
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }));
        let migrating = owner.clone();
        let migration = std::thread::spawn(move || migrating.prepare_migration());
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            owner.state.try_lock().is_none(),
            "migration must hold observation lock after replacement"
        );
        let reading = owner.clone();
        let (read_tx, read_rx) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            read_tx
                .send(reading.read(ConfigurationResource::RuntimeSettings))
                .unwrap();
        });
        release_tx.send(()).unwrap();
        let report = migration.join().unwrap();
        let snapshot = read_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        reader.join().unwrap();
        assert_eq!(
            report.resources[0].revision.as_deref(),
            Some(snapshot.revision.as_str())
        );
    }

    #[cfg(unix)]
    #[test]
    fn committed_migration_readback_failure_has_no_fabricated_revision() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::write(&path, bytes).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        owner
            .fail_migration_readback
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let report = owner.prepare_migration();
        let item = &report.resources[0];
        assert_eq!(item.status, "migrated");
        assert_eq!(item.code.as_deref(), Some("readback_failed"));
        let installed = strict_json(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(item.generation, Some(generation(&installed).unwrap()));
        assert!(item.revision.is_none());
        assert_eq!(item.durability_confirmed, Some(true));
        assert!(item.ptt_rebind_required);
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let update = edit(&owner, &snapshot, |settings| {
            settings.audio.rio_volume = 0.5
        });
        assert_eq!(update.status, "committed");
    }

    #[cfg(unix)]
    #[test]
    fn fifo_migration_is_bounded_and_independent() {
        use std::time::{Duration, Instant};
        const CHILD: &str = "KIKI_FIFO_MIGRATION_CHILD";
        if let Some(root) = std::env::var_os(CHILD) {
            let owner = ConfigurationOwner::open(Path::new(&root)).unwrap();
            let report = owner.prepare_migration();
            assert_eq!(report.resources[0].status, "blocked");
            let aircraft = report
                .resources
                .iter()
                .find(|r| {
                    r.resource
                        == ConfigurationResource::AircraftBindings {
                            resource_key: "F-14".into(),
                        }
                })
                .unwrap();
            assert_eq!(aircraft.status, "migrated");
            return;
        }
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let fifo = root.path().join("config/settings.json");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let aircraft = root.path().join("aircraft/F-14/ptt-bindings.json");
        std::fs::create_dir_all(aircraft.parent().unwrap()).unwrap();
        std::fs::write(
            &aircraft,
            br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#,
        )
        .unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "configuration::tests::fifo_migration_is_bounded_and_independent",
            ])
            .env(CHILD, root.path())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("FIFO migration blocked");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!root
            .path()
            .join("config/settings.legacy-recovery.json")
            .exists());
        use std::os::unix::fs::FileTypeExt;
        assert!(std::fs::symlink_metadata(fifo)
            .unwrap()
            .file_type()
            .is_fifo());
    }

    #[cfg(unix)]
    #[test]
    fn later_recovery_mismatch_preserves_earlier_commit() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let settings_path = root.path().join("config/settings.json");
        let aircraft_path = root.path().join("aircraft/F-14/ptt-bindings.json");
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(aircraft_path.parent().unwrap()).unwrap();
        std::fs::write(
            &settings_path,
            serde_json::to_vec(&legacy_fixture()).unwrap(),
        )
        .unwrap();
        let original =
            br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
        std::fs::write(&aircraft_path, original).unwrap();
        let recovery = aircraft_path.with_file_name("ptt-bindings.legacy-recovery.json");
        std::fs::write(&recovery, b"partial").unwrap();
        std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600)).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        let aircraft = report
            .resources
            .iter()
            .find(|r| {
                r.resource
                    == ConfigurationResource::AircraftBindings {
                        resource_key: "F-14".into(),
                    }
            })
            .unwrap();
        assert_eq!(aircraft.status, "blocked");
        assert_eq!(std::fs::read(aircraft_path).unwrap(), original);
        assert_eq!(std::fs::read(recovery).unwrap(), b"partial");
        assert!(owner.read(ConfigurationResource::RuntimeSettings).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn direct_channel_spellings_retain_original_and_require_rebind() {
        for channel in ["JarvisDirect", "KikiDirect"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir(root.path().join("config")).unwrap();
            let mut input = legacy_fixture();
            let binding = input["ptt"]["bindings"]
                .as_object_mut()
                .unwrap()
                .remove("Radio1")
                .unwrap();
            input["ptt"]["bindings"][channel] = binding;
            let bytes = serde_json::to_vec(&input).unwrap();
            std::fs::write(root.path().join("config/settings.json"), &bytes).unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let report = owner.prepare_migration();
            assert_eq!(report.resources[0].status, "migrated");
            assert!(report.resources[0].ptt_rebind_required);
            assert_eq!(
                std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
                bytes
            );
            assert!(
                settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap())
                    .ptt
                    .bindings
                    .is_empty()
            );
            drop(owner);
            let reopened = ConfigurationOwner::open(root.path()).unwrap();
            assert_eq!(
                reopened.prepare_migration().resources[0].status,
                "unchanged"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn legacy_vr_f32_maximum_migrates_and_overflow_is_preserved() {
        let historical_max = serde_json::to_string(&f32::MAX).unwrap();
        assert_eq!(historical_max, "3.4028235e+38");
        for (number, should_migrate) in [(historical_max.as_str(), true), ("3.402824e38", false)] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("config/settings.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut value = legacy_fixture();
            value["vr"] = serde_json::json!({"subtitle":{"width_m":"NUMBER"},"style_overrides":{"padding_px":"NUMBER"}});
            let bytes = serde_json::to_string(&value)
                .unwrap()
                .replace("\"NUMBER\"", number)
                .into_bytes();
            std::fs::write(&path, &bytes).unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let report = owner.prepare_migration();
            if should_migrate {
                assert_eq!(report.resources[0].status, "migrated");
                let settings =
                    settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap());
                assert_eq!(settings.vr.subtitle.width_m, f32::MAX);
                assert_eq!(settings.vr.style_overrides.padding_px, Some(f32::MAX));
                assert_eq!(
                    std::fs::read(root.path().join("config/settings.legacy-recovery.json"))
                        .unwrap(),
                    bytes
                );
            } else {
                assert_eq!(report.resources[0].status, "blocked");
                assert_eq!(std::fs::read(path).unwrap(), bytes);
                assert!(!root
                    .path()
                    .join("config/settings.legacy-recovery.json")
                    .exists());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn legacy_and_current_boundary_offsets_round_trip() {
        for offset in [-1.2, 1.2] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("config/settings.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut value = legacy_fixture();
            value["vr"] = serde_json::json!({"cylinder_vertical_offset_m": offset});
            std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            assert_eq!(owner.prepare_migration().resources[0].status, "migrated");
            let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
            assert_eq!(
                settings(&snapshot).vr.cylinder_vertical_offset_m,
                offset as f32
            );
            assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
            let commit = edit(&owner, &snapshot, |s| s.audio.rio_volume = 0.5);
            assert_eq!(commit.status, "committed");
            assert_eq!(
                settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap())
                    .vr
                    .cylinder_vertical_offset_m,
                offset as f32
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn unconfirmed_migration_durability_reports_committed_generation_and_revision() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec(&legacy_fixture()).unwrap()).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        owner
            .unconfirm_migration_durability
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let report = owner.prepare_migration();
        let item = &report.resources[0];
        assert_eq!(item.status, "migrated");
        assert_eq!(item.durability_confirmed, Some(false));
        assert_eq!(item.code.as_deref(), Some("durability_unconfirmed"));
        assert!(item.ptt_rebind_required);
        let stored = strict_json(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(
            item.generation.as_ref(),
            Some(&generation(&stored).unwrap())
        );
        assert_eq!(
            item.revision.as_deref(),
            Some(
                owner
                    .read(ConfigurationResource::RuntimeSettings)
                    .unwrap()
                    .revision
                    .as_str()
            )
        );
    }

    #[test]
    fn raw_legacy_numeric_bounds_and_string_values() {
        let mut value = legacy_fixture();
        value["audio"]["input_volume"] = serde_json::json!(1.0);
        value["audio"]["input_device"] = serde_json::json!("inf");
        let (doc, _, _) = classify_settings(&serde_json::to_vec(&value).unwrap()).unwrap();
        let ConfigurationDocument::RuntimeSettings(settings) = doc else {
            panic!("settings")
        };
        assert_eq!(settings.audio.input_device.as_deref(), Some("inf"));
        value["audio"]["input_volume"] = serde_json::json!(1.0000000001);
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&value).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert!(!root
            .path()
            .join("config/settings.legacy-recovery.json")
            .exists());
    }

    #[test]
    fn aircraft_activation_replaces_obsolete_failed_field_results() {
        use crate::ptt::{ptt_config_to_bindings, PttHandler, PttTxSlot};
        let owner = ConfigurationOwner::fixture();
        let ptt = Arc::new(PttHandler::new());
        let applied = ptt.clone();
        owner.set_application_handler(Arc::new(move |_, document, keys| {
            let ConfigurationDocument::AircraftBindings(bindings) = document else {
                unreachable!()
            };
            let ok = applied.try_apply_bindings(ptt_config_to_bindings(bindings));
            keys.iter()
                .map(|key| FieldApplication {
                    key: key.clone(),
                    applied_revision: None,
                    application: if ok {
                        ConfigurationApplication::Applied
                    } else {
                        ConfigurationApplication::ApplyFailed
                    },
                })
                .collect()
        }));
        let resource = ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let initial = owner.read(resource.clone()).unwrap();
        let mut bindings = std::collections::HashMap::from([(
            PttTxSlot::TX1,
            crate::settings::PttBindingConfig {
                device_uuid: None,
                device_name: "HOTAS".into(),
                button_code: 1,
                display_name: "PTT".into(),
            },
        )]);
        let seed = owner.update(ConfigurationUpdate {
            resource: resource.clone(),
            expected_revision: initial.revision,
            document: ConfigurationDocument::AircraftBindings(bindings.clone()),
        });
        assert_eq!(seed.application, ConfigurationApplication::Applied);
        ptt.simulate_press(PttTxSlot::TX1).unwrap();
        bindings.get_mut(&PttTxSlot::TX1).unwrap().button_code = 2;
        let pending = owner.update(ConfigurationUpdate {
            resource: resource.clone(),
            expected_revision: seed.revision.unwrap(),
            document: ConfigurationDocument::AircraftBindings(bindings),
        });
        assert_eq!(pending.status, "committed");
        assert_eq!(pending.application, ConfigurationApplication::ApplyFailed);
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            1
        );
        ptt.simulate_release(PttTxSlot::TX1);
        let activated = owner.activate_ptt(resource).unwrap();
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            2
        );
        assert_eq!(activated.application, ConfigurationApplication::Applied);
        assert!(activated.fields.iter().all(|field| field.application
            == ConfigurationApplication::Applied
            && field.applied_revision == pending.revision));
    }
    #[test]
    fn delayed_automatic_application_cannot_undo_newer_commit() {
        use crate::ptt::{ptt_config_to_bindings, PttHandler, PttTxSlot};
        let owner = ConfigurationOwner::fixture();
        let ptt = Arc::new(PttHandler::new());
        let applied = ptt.clone();
        owner.set_application_handler(Arc::new(move |_, document, keys| {
            let ConfigurationDocument::RuntimeSettings(settings) = document else {
                unreachable!()
            };
            let ok = applied.try_apply_bindings(ptt_config_to_bindings(&settings.ptt.bindings));
            keys.iter()
                .map(|key| FieldApplication {
                    key: key.clone(),
                    application: if ok {
                        ConfigurationApplication::Applied
                    } else {
                        ConfigurationApplication::ApplyFailed
                    },
                    applied_revision: None,
                })
                .collect()
        }));
        let initial = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let binding = |button_code| crate::settings::PttBindingConfig {
            device_uuid: None,
            device_name: "HOTAS".into(),
            button_code,
            display_name: "PTT".into(),
        };
        assert_eq!(
            edit(&owner, &initial, |s| {
                s.ptt.bindings.insert(PttTxSlot::TX1, binding(1));
            })
            .status,
            "committed"
        );
        let delayed = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let newer = edit(&owner, &delayed, |s| {
            s.ptt.bindings.insert(PttTxSlot::TX1, binding(2));
        });
        assert_eq!(newer.application, ConfigurationApplication::Applied);
        // A delayed watcher activation must reobserve under owner admission.
        let activated = owner
            .activate_ptt(ConfigurationResource::RuntimeSettings)
            .unwrap();
        assert_eq!(activated.revision, newer.revision);
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            2
        );
        assert_eq!(
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision,
            newer.revision.unwrap()
        );
        assert!(owner
            .activate_ptt(ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into()
            })
            .is_err());
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            2
        );
    }
    fn settings(snapshot: &ConfigurationSnapshot) -> Settings {
        match &snapshot.document {
            ConfigurationDocument::RuntimeSettings(s) => (**s).clone(),
            _ => panic!("settings expected"),
        }
    }
    fn edit(
        owner: &ConfigurationOwner,
        snapshot: &ConfigurationSnapshot,
        change: impl FnOnce(&mut Settings),
    ) -> ConfigurationCommit {
        let mut settings = settings(snapshot);
        change(&mut settings);
        owner.update(ConfigurationUpdate {
            resource: snapshot.resource.clone(),
            expected_revision: snapshot.revision.clone(),
            document: ConfigurationDocument::RuntimeSettings(Box::new(settings)),
        })
    }
    #[cfg(unix)]
    #[test]
    fn preparation_retains_v2_and_never_replays_it() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = br#"{ "version":2,"audio":{"input_volume":0.6,"output_volume":0.8,"agent_volume":0.7},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"auto_detect":false},"services":{"auto_start":false,"start_on_boot":true} }"#;
        std::fs::write(&path, old).unwrap();
        let report = owner.prepare_migration();
        let item = report
            .resources
            .iter()
            .find(|r| r.resource == ConfigurationResource::RuntimeSettings)
            .unwrap();
        assert_eq!(item.status, "migrated");
        assert_eq!(item.code.as_deref(), Some("ptt_rebind_required"));
        assert_eq!(
            std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
            old
        );
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let settings = settings(&snapshot);
        assert_eq!(settings.audio.rio_volume, 0.7);
        assert!(settings.ptt.bindings.is_empty());
        let bytes = std::fs::read(&path).unwrap();
        drop(owner);
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let retry = owner.prepare_migration();
        let item = &retry.resources[0];
        assert_eq!(item.status, "unchanged");
        assert!(item.ptt_rebind_required);
        assert_eq!(item.code.as_deref(), Some("ptt_rebind_required"));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let update = edit(&owner, &snapshot, |settings| {
            settings.ptt.bindings.insert(
                PttTxSlot::TX1,
                PttBindingConfig {
                    device_uuid: None,
                    device_name: "stick".into(),
                    button_code: 4,
                    display_name: "trigger".into(),
                },
            );
        });
        assert_eq!(update.status, "committed");
        let rebound = owner.prepare_migration();
        assert_eq!(rebound.resources[0].status, "unchanged");
        assert!(!rebound.resources[0].ptt_rebind_required);
        assert!(rebound.resources[0].code.is_none());
        assert_eq!(
            std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
            old
        );
    }
    #[test]
    fn preparation_blocks_nested_duplicates_before_copy() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = br#"{"version":1,"audio":{"input_volume":1,"input_volume":1,"output_volume":1},"ptt":{"enabled":true},"dcs":{"auto_detect":true},"services":{"auto_start":true,"start_on_boot":false}}"#;
        std::fs::write(&path, old).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
        assert_eq!(std::fs::read(&path).unwrap(), old);
        assert!(!root
            .path()
            .join("config/settings.legacy-recovery.json")
            .exists());
    }
    #[cfg(unix)]
    #[test]
    fn recognized_empty_legacy_binding_forms_convert_without_rebind() {
        for (version, binding) in [(1, None), (1, Some(Value::Null)), (2, None)] {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let mut v = legacy_fixture();
            v["version"] = version.into();
            v["ptt"].as_object_mut().unwrap().remove("bindings");
            if let Some(binding) = binding {
                v["ptt"]["binding"] = binding;
            }
            let path = root.path().join("config/settings.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
            let report = owner.prepare_migration();
            assert_eq!(report.resources[0].status, "migrated");
            assert!(!report.resources[0].ptt_rebind_required);
            assert!(
                settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap())
                    .ptt
                    .bindings
                    .is_empty()
            );
        }
    }
    #[test]
    fn v3_binding_map_and_generation_are_not_rewritten() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let mut v = legacy_fixture();
        v["version"] = 3.into();
        v["ptt"]["bindings"]["TX1"] = v["ptt"]["bindings"]
            .as_object_mut()
            .unwrap()
            .remove("Radio1")
            .unwrap();
        v["_kiki_configuration"] =
            serde_json::json!({"generation":"e560cb8e-2686-4d94-b91c-ab3f838e5fd1"});
        let bytes = serde_json::to_vec(&v).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(owner.prepare_migration().resources[0].status, "unchanged");
        assert_eq!(
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision,
            snapshot.revision
        );
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    #[cfg(unix)]
    #[test]
    fn absent_version_v1_preserves_fields_and_reports_rebind() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let mut v = legacy_fixture();
        v.as_object_mut().unwrap().remove("version");
        v["ptt"] =
            serde_json::json!({"enabled":false,"binding":{"binding_type":"keyboard","key":"F1"}});
        v["vr"] = serde_json::json!({"subtitle":{"width_m":1.25},"earcons":{"volume":0.4},"accessibility":{"shape_coding":true}});
        v["speech_session_timeout_secs"] = 45.into();
        let bytes = serde_json::to_vec(&v).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        assert!(report.resources[0].ptt_rebind_required);
        let s = settings(&owner.read(ConfigurationResource::RuntimeSettings).unwrap());
        assert!(!s.ptt.enabled);
        assert_eq!(s.audio.input_device.as_deref(), Some("mic"));
        assert_eq!(s.vr.subtitle.width_m, 1.25);
        assert!(s.vr.accessibility.shape_coding);
        assert_eq!(s.speech_session_timeout_secs, 45);
        assert_eq!(
            std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
            bytes
        );
    }
    #[cfg(unix)]
    #[test]
    fn interruption_after_retention_retries_without_replacing_early() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        owner
            .fail_next_commit
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(
            std::fs::read(root.path().join("config/settings.legacy-recovery.json")).unwrap(),
            bytes
        );
        use std::os::unix::fs::PermissionsExt;
        let recovery = root.path().join("config/settings.legacy-recovery.json");
        std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o400)).unwrap();
        let retry = owner.prepare_migration();
        assert_eq!(retry.resources[0].status, "migrated");
        assert_eq!(std::fs::read(&recovery).unwrap(), bytes);
        assert_eq!(
            std::fs::metadata(recovery).unwrap().permissions().mode() & 0o777,
            0o400
        );
        assert!(retry.resources[0].generation.is_some());
        assert!(retry.resources[0].revision.is_some());
    }
    #[test]
    fn mismatched_recovery_blocks_and_keeps_both_inputs() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let recovery = root.path().join("config/settings.legacy-recovery.json");
        std::fs::write(&recovery, b"partial").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&recovery, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        assert_eq!(owner.prepare_migration().resources[0].status, "blocked");
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert_eq!(std::fs::read(recovery).unwrap(), b"partial");
    }
    #[cfg(unix)]
    #[test]
    fn aircraft_preparation_retires_existing_editor_revision() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("aircraft/F-14/ptt-bindings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
        std::fs::write(&path, bytes).unwrap();
        let resource = ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let before = owner.read(resource.clone()).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(
            report
                .resources
                .iter()
                .find(|r| r.resource == resource)
                .unwrap()
                .status,
            "migrated"
        );
        let stale = owner.update(ConfigurationUpdate {
            resource,
            expected_revision: before.revision,
            document: before.document,
        });
        assert_eq!(stale.error.unwrap().code, "stale_revision");
        assert_eq!(
            std::fs::read(
                root.path()
                    .join("aircraft/F-14/ptt-bindings.legacy-recovery.json")
            )
            .unwrap(),
            bytes
        );
    }
    #[cfg(windows)]
    #[test]
    fn unsupported_durability_blocks_legacy_without_retiring_revision() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let settings_path = root.path().join("config/settings.json");
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        let settings_bytes = serde_json::to_vec(&legacy_fixture()).unwrap();
        std::fs::write(&settings_path, &settings_bytes).unwrap();
        let aircraft_path = root.path().join("aircraft/F-14/ptt-bindings.json");
        std::fs::create_dir_all(aircraft_path.parent().unwrap()).unwrap();
        let aircraft_bytes =
            br#"{"TX1":{"device_name":"stick","button_code":1,"display_name":"trigger"}}"#;
        std::fs::write(&aircraft_path, aircraft_bytes).unwrap();
        let resource = ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let before = owner.read(resource.clone()).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "blocked");
        assert_eq!(
            report
                .resources
                .iter()
                .find(|r| r.resource == resource)
                .unwrap()
                .status,
            "blocked"
        );
        assert_eq!(std::fs::read(&settings_path).unwrap(), settings_bytes);
        assert_eq!(std::fs::read(&aircraft_path).unwrap(), aircraft_bytes);
        assert_eq!(
            owner.read(resource.clone()).unwrap().revision,
            before.revision
        );
        for (path, expected) in [
            (
                root.path().join("config/settings.legacy-recovery.json"),
                settings_bytes.as_slice(),
            ),
            (
                root.path()
                    .join("aircraft/F-14/ptt-bindings.legacy-recovery.json"),
                aircraft_bytes.as_slice(),
            ),
        ] {
            if path.exists() {
                assert_eq!(std::fs::read(path).unwrap(), expected);
            }
        }
        let result = owner.update(ConfigurationUpdate {
            resource,
            expected_revision: before.revision.clone(),
            document: before.document,
        });
        assert_eq!(result.status, "committed");
        assert_ne!(
            owner
                .read(ConfigurationResource::AircraftBindings {
                    resource_key: "F-14".into()
                })
                .unwrap()
                .revision,
            before.revision
        );
        let committed = strict_json(&std::fs::read(&aircraft_path).unwrap()).unwrap();
        assert_eq!(committed["format_version"], 1);
        assert_eq!(
            std::fs::read(aircraft_path.with_extension("legacy-recovery.json")).unwrap(),
            aircraft_bytes
        );
    }
    fn legacy_fixture() -> serde_json::Value {
        serde_json::json!({"version":2,"settings_folder":null,"audio":{"input_device":"mic","output_device":"headset","input_volume":0.6,"output_volume":0.8},"ptt":{"enabled":true,"bindings":{"Radio1":{"device_uuid":"id","device_name":"stick","button_code":4,"display_name":"trigger"}}},"dcs":{"install_path":"dcs","saved_games_path":"saved","auto_detect":false},"services":{"auto_start":false,"start_on_boot":true}})
    }
    #[test]
    fn preparation_rejects_each_unclassified_or_invalid_family() {
        let mut cases = Vec::new();
        let mut v = legacy_fixture();
        v["version"] = 4.into();
        cases.push(v);
        let mut v = legacy_fixture();
        v["version"] = Value::Null;
        cases.push(v);
        let mut v = legacy_fixture();
        v["audio"]["unknown"] = true.into();
        cases.push(v);
        let mut v = legacy_fixture();
        v["audio"]["input_volume"] = 2.into();
        cases.push(v);
        let mut v = legacy_fixture();
        v["audio"]["agent_volume"] = 1.into();
        v["audio"]["rio_volume"] = 1.into();
        cases.push(v);
        let mut v = legacy_fixture();
        v["ptt"]["bindings"]["JarvisDirect"] = v["ptt"]["bindings"]["Radio1"].clone();
        v["ptt"]["bindings"]["KikiDirect"] = v["ptt"]["bindings"]["Radio1"].clone();
        cases.push(v);
        let mut v = legacy_fixture();
        v["ptt"]["bindings"]["Radio1"]["secret"] = "do not copy".into();
        cases.push(v);
        let mut v = legacy_fixture();
        v["_kiki_configuration"] = serde_json::json!({"generation":"invalid"});
        cases.push(v);
        let mut v = legacy_fixture();
        v["services"]
            .as_object_mut()
            .unwrap()
            .remove("start_on_boot");
        cases.push(v);
        for v in cases {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let path = root.path().join("config/settings.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = serde_json::to_vec(&v).unwrap();
            std::fs::write(&path, &original).unwrap();
            assert_eq!(
                owner.prepare_migration().resources[0].status,
                "blocked",
                "{v}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), original);
            assert!(!root
                .path()
                .join("config/settings.legacy-recovery.json")
                .exists());
        }
    }
    #[test]
    fn preparation_preserves_v3_and_missing_and_environment_bytes() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let missing = owner.prepare_migration();
        assert_eq!(missing.resources[0].code.as_deref(), Some("defaults"));
        assert!(!root.path().join("config/settings.json").exists());
        let mut v = legacy_fixture();
        v["version"] = 3.into();
        v["ptt"]["bindings"] = serde_json::json!({});
        let bytes = serde_json::to_vec(&v).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let env = b"# preserved\nXAI_API_KEY=private\n";
        std::fs::write(root.path().join("config/.env"), env).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "unchanged");
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert_eq!(std::fs::read(root.path().join("config/.env")).unwrap(), env);
    }
    #[test]
    fn preparation_accepts_parsed_quoted_literal_environment_value() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/.env");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = b"XAI_API_KEY='\"quoted\"'\n";
        std::fs::write(&path, original).unwrap();
        assert_eq!(owner.prepare_migration().resources[1].status, "unchanged");
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
    #[test]
    fn preparation_blocks_struct_sequences_before_retention() {
        let mut v1 = legacy_fixture();
        v1["version"] = 1.into();
        v1["ptt"] = serde_json::json!({"enabled":true,"binding":["keyboard","F1"]});
        let mut v2 = legacy_fixture();
        v2["ptt"]["bindings"]["Radio1"] = serde_json::json!(["id", "stick", 4, "trigger"]);
        let mut services = legacy_fixture();
        services["services"] = serde_json::json!([false, true]);
        let mut vr = legacy_fixture();
        vr["vr"] = serde_json::json!({"accessibility":[true,"readable"]});
        let mut outcomes = Vec::new();
        for value in [v1, v2, services, vr] {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let path = root.path().join("config/settings.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = serde_json::to_vec(&value).unwrap();
            std::fs::write(&path, &original).unwrap();
            let status = owner.prepare_migration().resources[0].status.clone();
            outcomes.push((
                status,
                std::fs::read(&path).unwrap() == original,
                root.path()
                    .join("config/settings.legacy-recovery.json")
                    .exists(),
            ));
        }
        assert_eq!(outcomes, vec![("blocked".into(), true, false); 4]);
    }
    #[test]
    fn current_and_aircraft_struct_sequences_are_rejected_without_changes() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let mut current = legacy_fixture();
        current["version"] = 3.into();
        current["ptt"]["bindings"] = serde_json::json!({});
        current["dcs"] = serde_json::json!([null, null, true]);
        let settings_path = root.path().join("config/settings.json");
        std::fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        let settings_bytes = serde_json::to_vec(&current).unwrap();
        std::fs::write(&settings_path, &settings_bytes).unwrap();
        let aircraft_path = root.path().join("aircraft/F-14/ptt-bindings.json");
        std::fs::create_dir_all(aircraft_path.parent().unwrap()).unwrap();
        let aircraft_bytes = br#"{"TX1":["id","stick",4,"trigger"]}"#;
        std::fs::write(&aircraft_path, aircraft_bytes).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "blocked");
        assert_eq!(report.resources[2].status, "blocked");
        assert_eq!(std::fs::read(settings_path).unwrap(), settings_bytes);
        assert_eq!(std::fs::read(aircraft_path).unwrap(), aircraft_bytes);
        assert!(!root
            .path()
            .join("config/settings.legacy-recovery.json")
            .exists());
        assert!(!root
            .path()
            .join("aircraft/F-14/ptt-bindings.legacy-recovery.json")
            .exists());
    }
    #[test]
    fn preparation_accepts_reader_normalized_environment_values() {
        for value in ["", "   ", "\"   \"", "\" 7201 \"", "' 7201 '"] {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let path = root.path().join("config/.env");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let original = format!("CORE_HTTP_PORT={value}\n");
            std::fs::write(&path, &original).unwrap();
            assert_eq!(
                owner.prepare_migration().resources[1].status,
                "unchanged",
                "{value:?}"
            );
            assert_eq!(std::fs::read(path).unwrap(), original.as_bytes());
        }
    }
    #[test]
    fn preparation_preserves_historical_capability_stream_spellings() {
        for value in ["1", "yes", "on", "YES", "other"] {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let path = root.path().join("config/.env");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes = format!("CORE_ENABLE_CAPABILITY_STREAM={value}\n");
            std::fs::write(&path, &bytes).unwrap();
            let report = owner.prepare_migration();
            assert_eq!(report.resources[1].status, "unchanged", "{value}");
            assert_eq!(std::fs::read(&path).unwrap(), bytes.as_bytes());
        }
    }
    #[cfg(unix)]
    #[test]
    fn blocked_resource_does_not_undo_independent_commit() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let path = root.path().join("config/settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::to_vec(&legacy_fixture()).unwrap()).unwrap();
        let env = b"CORE_HTTP_PORT=not-a-port\n";
        std::fs::write(root.path().join("config/.env"), env).unwrap();
        let report = owner.prepare_migration();
        assert_eq!(report.resources[0].status, "migrated");
        assert_eq!(report.resources[1].status, "blocked");
        assert_eq!(std::fs::read(root.path().join("config/.env")).unwrap(), env);
        assert!(owner.read(ConfigurationResource::RuntimeSettings).is_ok());
    }
    #[test]
    fn two_editors_and_non_ui_writer_reject_stale_without_changes() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let a = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let b = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(a.revision, b.revision);
        assert!(!root.path().join("config/settings.json").exists());
        assert_eq!(
            edit(&owner, &a, |s| s.audio.rio_volume = 0.6).status,
            "committed"
        );
        let after = std::fs::read(root.path().join("config/settings.json")).unwrap();
        let stale = edit(&owner, &b, |s| s.dcs.auto_detect = false);
        assert_eq!(stale.error.unwrap().code, "stale_revision");
        assert_eq!(
            std::fs::read(root.path().join("config/settings.json")).unwrap(),
            after
        );
        let current = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(
            owner
                .change_settings(|s| {
                    s.audio.system_volume = 0.4;
                    Ok(())
                })
                .unwrap()
                .status,
            "committed"
        );
        assert_eq!(
            edit(&owner, &current, |s| s.services.auto_start = false)
                .error
                .unwrap()
                .code,
            "stale_revision"
        );
        let fresh = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(settings(&fresh).audio.rio_volume, 0.6);
        assert_eq!(settings(&fresh).audio.system_volume, 0.4);
    }
    #[test]
    fn equivalent_grok_model_persists_without_adding_restart_work() {
        for pending in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let read = || owner.read(ConfigurationResource::RuntimeSettings).unwrap();
            let initial = edit(&owner, &read(), |s| {
                s.xai.model = Some("grok-2-realtime".into());
                if pending {
                    s.xai.voice = Some("Ara".into());
                }
            });
            let canonical = edit(&owner, &read(), |s| {
                s.xai.model = Some("grok-voice-3.0".into());
            });
            assert_eq!(canonical.status, "committed");
            assert_ne!(canonical.revision, initial.revision);
            assert_eq!(
                settings(&read()).xai.model.as_deref(),
                Some("grok-voice-3.0")
            );
            assert_eq!(canonical.fields.len(), usize::from(pending));
            if pending {
                assert_eq!(canonical.fields[0].key, "xai.voice");
                assert_eq!(
                    canonical.application,
                    ConfigurationApplication::RestartRequired
                );
            } else {
                assert_eq!(
                    canonical.application,
                    ConfigurationApplication::NotApplicable
                );
            }
        }
    }

    #[test]
    fn grok_model_restart_matches_rio_whitespace() {
        for (model, application) in [
            (
                "\u{feff}grok-2-realtime",
                ConfigurationApplication::NotApplicable,
            ),
            (
                "\u{0085}grok-2-realtime",
                ConfigurationApplication::RestartRequired,
            ),
        ] {
            let root = tempfile::tempdir().unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let read = || owner.read(ConfigurationResource::RuntimeSettings).unwrap();
            let result = edit(&owner, &read(), |s| s.xai.model = Some(model.into()));
            assert_eq!(result.status, "committed");
            assert_eq!(settings(&read()).xai.model.as_deref(), Some(model));
            assert_eq!(result.application, application, "{model:?}");
        }
    }

    #[test]
    fn invalid_failed_save_and_failed_apply_are_distinct() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let read = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(
            edit(&owner, &read, |s| s.audio.rio_volume = 2.0)
                .error
                .unwrap()
                .code,
            "invalid_request"
        );
        assert_eq!(
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision,
            read.revision
        );
        owner
            .fail_next_commit
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            edit(&owner, &read, |s| s.audio.rio_volume = 0.7)
                .error
                .unwrap()
                .code,
            "persistence_failed"
        );
        assert!(!root.path().join("config/settings.json").exists());
        assert_eq!(
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision,
            read.revision
        );
        owner.set_application_handler(Arc::new(|_, _, keys| {
            keys.iter()
                .map(|key| FieldApplication {
                    applied_revision: None,
                    key: key.clone(),
                    application: if key == "audio.rio_volume" {
                        ConfigurationApplication::ApplyFailed
                    } else {
                        ConfigurationApplication::RestartRequired
                    },
                })
                .collect()
        }));
        let result = edit(&owner, &read, |s| {
            s.audio.rio_volume = 0.7;
            s.dcs.auto_detect = false;
        });
        assert_eq!(result.status, "committed");
        assert_eq!(result.application, ConfigurationApplication::ApplyFailed);
        assert!(result
            .fields
            .iter()
            .any(|f| f.application == ConfigurationApplication::RestartRequired));
        let current = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(current.revision, result.revision.unwrap());
        assert!(!settings(&current).dcs.auto_detect);
        owner.set_application_handler(Arc::new(|_, _, keys| {
            keys.iter()
                .map(|key| FieldApplication {
                    key: key.clone(),
                    application: ConfigurationApplication::Applied,
                    applied_revision: None,
                })
                .collect()
        }));
        let retried = edit(&owner, &current, |_| {});
        assert_eq!(retried.status, "committed");
        assert!(retried.fields.iter().any(|f| f.key == "audio.rio_volume"
            && f.application == ConfigurationApplication::Applied
            && f.applied_revision == retried.revision));
        assert!(retried.fields.iter().any(|f| f.key == "dcs.auto_detect"
            && f.application == ConfigurationApplication::RestartRequired));
    }
    #[test]
    fn restart_and_external_restoration_retire_tokens() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let read = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        edit(&owner, &read, |s| s.dcs.auto_detect = false);
        let first = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let bytes = std::fs::read(root.path().join("config/settings.json")).unwrap();
        edit(&owner, &first, |s| s.audio.sfx_volume = 0.3);
        std::fs::write(root.path().join("config/settings.json"), bytes).unwrap();
        let restored = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_ne!(first.revision, restored.revision);
        drop(owner);
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        assert_ne!(
            restored.revision,
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision
        );
    }
    #[test]
    fn retained_environment_values_do_not_block_unrelated_or_secret_updates() {
        for spelling in ["1", "yes", "on", "YES"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir(root.path().join("config")).unwrap();
            let path = root.path().join("config/.env");
            std::fs::write(&path, format!("CORE_ENABLE_CAPABILITY_STREAM={spelling}\nXAI_API_KEY=private-fixture\nCUSTOM_RAW=preserve\n")).unwrap();
            let owner = ConfigurationOwner::open(root.path()).unwrap();
            let read = owner
                .read(ConfigurationResource::RuntimeEnvironment)
                .unwrap();
            let ConfigurationDocument::RuntimeEnvironment(mut values) = read.document else {
                unreachable!()
            };
            values.insert("core.http-port".into(), Some("7301".into()));
            let unrelated = owner.update(ConfigurationUpdate {
                resource: read.resource.clone(),
                expected_revision: read.revision,
                document: ConfigurationDocument::RuntimeEnvironment(values),
            });
            assert_eq!(unrelated.status, "committed");
            let replaced = owner.credential(
                "xai.api-key",
                unrelated.revision.unwrap(),
                Some("replacement-fixture"),
            );
            assert_eq!(replaced.status, "committed");
            assert!(owner.credential_status("xai.api-key").unwrap().configured);
            let removed = owner.credential("xai.api-key", replaced.revision.unwrap(), None);
            assert_eq!(removed.status, "committed");
            assert!(!owner.credential_status("xai.api-key").unwrap().configured);
            let stored = std::fs::read_to_string(&path).unwrap();
            assert!(stored.contains(&format!("CORE_ENABLE_CAPABILITY_STREAM={spelling}\n")));
            assert!(stored.contains("CUSTOM_RAW=preserve\n"));
            assert!(!stored.contains("private-fixture"));
            assert!(!stored.contains("replacement-fixture"));
            let read = owner
                .read(ConfigurationResource::RuntimeEnvironment)
                .unwrap();
            assert!(!serde_json::to_string(&read).unwrap().contains("fixture"));
            let ConfigurationDocument::RuntimeEnvironment(mut values) = read.document else {
                unreachable!()
            };
            values.insert("core.enable-capability-stream".into(), Some("true".into()));
            let canonical = owner.update(ConfigurationUpdate {
                resource: read.resource.clone(),
                expected_revision: read.revision,
                document: ConfigurationDocument::RuntimeEnvironment(values.clone()),
            });
            assert_eq!(canonical.status, "committed");
            let before = std::fs::read(&path).unwrap();
            values.insert(
                "core.enable-capability-stream".into(),
                Some(spelling.into()),
            );
            let rejected = owner.update(ConfigurationUpdate {
                resource: read.resource,
                expected_revision: canonical.revision.clone().unwrap(),
                document: ConfigurationDocument::RuntimeEnvironment(values),
            });
            assert_eq!(rejected.status, "rejected");
            assert_eq!(rejected.error.unwrap().code, "invalid_request");
            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert_eq!(
                owner
                    .read(ConfigurationResource::RuntimeEnvironment)
                    .unwrap()
                    .revision,
                canonical.revision.unwrap()
            );
        }
    }

    #[test]
    fn secret_status_environment_preservation_and_corrupt_input() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("config")).unwrap();
        let original = "# unrelated\nXAI_API_KEY='private-fixture'\nCUSTOM_RAW = preserve-me\n";
        std::fs::write(root.path().join("config/.env"), original).unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let status = owner.credential_status("xai.api-key").unwrap();
        assert!(status.configured);
        let read = owner
            .read(ConfigurationResource::RuntimeEnvironment)
            .unwrap();
        assert!(!serde_json::to_string(&read)
            .unwrap()
            .contains("private-fixture"));
        assert_eq!(
            owner
                .credential("xai.api-key", status.revision.clone(), Some("***"))
                .error
                .unwrap()
                .code,
            "invalid_request"
        );
        assert_eq!(
            owner
                .update(ConfigurationUpdate {
                    resource: read.resource,
                    expected_revision: read.revision,
                    document: read.document
                })
                .status,
            "committed"
        );
        let stored = std::fs::read_to_string(root.path().join("config/.env")).unwrap();
        assert!(stored.starts_with(original));
        std::fs::write(root.path().join("config/settings.json"), "{broken").unwrap();
        assert!(owner.read(ConfigurationResource::RuntimeSettings).is_err());
        assert_eq!(
            std::fs::read_to_string(root.path().join("config/settings.json")).unwrap(),
            "{broken"
        );
        assert!(owner
            .read(ConfigurationResource::RuntimeEnvironment)
            .is_ok());
    }
    #[test]
    fn aircraft_envelope_recovery_and_explicit_identity() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("aircraft/F-14/ptt-bindings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{}").unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let resource = ConfigurationResource::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let read = owner.read(resource).unwrap();
        let result = owner.update(ConfigurationUpdate {
            resource: read.resource,
            expected_revision: read.revision,
            document: read.document,
        });
        assert_eq!(result.status, "committed");
        assert_eq!(
            std::fs::read(path.with_extension("legacy-recovery.json")).unwrap(),
            b"{}"
        );
        let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["format_version"], 1);
        for key in ["../F-14", "", "Unknown", "f-14"] {
            assert!(owner
                .read(ConfigurationResource::AircraftBindings {
                    resource_key: key.into()
                })
                .is_err());
        }
        std::fs::write(&path, "{broken").unwrap();
        assert!(owner
            .read(ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into()
            })
            .is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{broken");
    }
    #[test]
    fn automatic_writers_serialize_and_projection_registration_has_no_gap() {
        let root = tempfile::tempdir().unwrap();
        let owner = Arc::new(ConfigurationOwner::open(root.path()).unwrap());
        let (initial, mut receiver) = owner.observe();
        assert_eq!(initial.revision, 0);
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let handles: Vec<_> = (0..2)
            .map(|writer| {
                let owner = owner.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    owner
                        .change_settings(|s| {
                            if writer == 0 {
                                s.audio.rio_volume = 0.3;
                            } else {
                                s.dcs.auto_detect = false;
                            }
                            Ok(())
                        })
                        .unwrap()
                })
            })
            .collect();
        barrier.wait();
        for handle in handles {
            assert_eq!(handle.join().unwrap().status, "committed");
        }
        let a = receiver.try_recv().unwrap();
        let b = receiver.try_recv().unwrap();
        assert_eq!((a.revision, b.revision), (1, 2));
        assert_eq!(a.instance_id, initial.instance_id);
        let current = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        assert_eq!(settings(&current).audio.rio_volume, 0.3);
        assert!(!settings(&current).dcs.auto_detect);
        let prior = current.revision.clone();
        owner.state.lock().projection_revision = u32::MAX;
        assert_eq!(
            edit(&owner, &current, |s| s.audio.rio_volume = 0.4)
                .error
                .unwrap()
                .code,
            "unavailable"
        );
        assert_eq!(
            owner
                .read(ConfigurationResource::RuntimeSettings)
                .unwrap()
                .revision,
            prior
        );
    }
    #[test]
    fn unknown_mutation_fields_and_newer_storage_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let snapshot = owner.read(ConfigurationResource::RuntimeSettings).unwrap();
        let mut value = document_value(&snapshot.document);
        value["unregistered"] = serde_json::json!("untrusted");
        assert!(serde_json::from_value::<ConfigurationDocument>(
            serde_json::json!({"kind":"runtime_settings","value":value})
        )
        .is_err());
        let mut partial = document_value(&snapshot.document);
        partial.as_object_mut().unwrap().remove("vr");
        assert!(serde_json::from_value::<ConfigurationDocument>(
            serde_json::json!({"kind":"runtime_settings","value":partial})
        )
        .is_err());
        let mut value = document_value(&snapshot.document);
        value["version"] = serde_json::json!(4);
        let bytes = serde_json::to_vec(&value).unwrap();
        owner
            .storage
            .replace(Path::new("config/settings.json"), &bytes)
            .unwrap();
        assert!(owner.read(ConfigurationResource::RuntimeSettings).is_err());
        assert_eq!(
            std::fs::read(root.path().join("config/settings.json")).unwrap(),
            bytes
        );
    }

    #[test]
    fn malformed_private_metadata_never_becomes_legacy_defaults() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let aircraft = br#"{"format_version":1,"bindings":{},"unknown_metadata":"retain"}"#;
        owner
            .storage
            .replace(Path::new("aircraft/F-14/ptt-bindings.json"), aircraft)
            .unwrap();
        assert!(owner
            .read(ConfigurationResource::AircraftBindings {
                resource_key: "F-14".into()
            })
            .is_err());
        assert_eq!(
            owner
                .storage
                .read(Path::new("aircraft/F-14/ptt-bindings.json"))
                .unwrap()
                .unwrap(),
            aircraft
        );
        for malformed in [
            "# kiki-configuration-generation:not-a-uuid\n",
            " # kiki-configuration-generation: invalid\n",
            "# kiki-configuration-generation: \n",
        ] {
            owner
                .storage
                .replace(Path::new("config/.env"), malformed.as_bytes())
                .unwrap();
            assert!(owner
                .read(ConfigurationResource::RuntimeEnvironment)
                .is_err());
            assert_eq!(
                owner
                    .storage
                    .read(Path::new("config/.env"))
                    .unwrap()
                    .unwrap(),
                malformed.as_bytes()
            );
        }
        assert!(!valid_environment_value(" quoted "));
        assert!(!valid_environment_value("'quoted'"));
        assert!(valid_environment_value("plain-fixture"));
    }

    #[test]
    fn child_owner_probe() {
        if let Some(root) = std::env::var_os("KIKI_TEST_CONFIGURATION_ROOT") {
            let expected = std::env::var("KIKI_TEST_CONFIGURATION_BUSY").unwrap() == "1";
            assert_eq!(
                matches!(ConfigurationOwner::open(Path::new(&root)),Err(ConfigurationError{code}) if code=="busy"),
                expected
            );
        }
    }
    #[test]
    fn independent_process_cannot_bypass_owner_and_lock_releases() {
        let root = tempfile::tempdir().unwrap();
        let owner = ConfigurationOwner::open(root.path()).unwrap();
        let probe = |busy: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "configuration::tests::child_owner_probe"])
                .env("KIKI_TEST_CONFIGURATION_ROOT", root.path())
                .env("KIKI_TEST_CONFIGURATION_BUSY", busy)
                .output()
                .unwrap()
        };
        assert!(probe("1").status.success());
        drop(owner);
        assert!(probe("0").status.success());
    }
}
