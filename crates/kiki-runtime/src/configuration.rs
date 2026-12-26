//! Integration configuration authority. All resource mutations share root custody,
//! revision admission and commit; neither a UI nor a CLI owns writable files.
#[cfg(test)]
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

use kiki_desktop_contracts::configuration::{document_value, require_complete};
pub use kiki_desktop_contracts::configuration::{
    ConfigurationApplication, ConfigurationCommit, ConfigurationDocument, ConfigurationError,
    ConfigurationProjection, ConfigurationResource, ConfigurationSnapshot, ConfigurationUpdate,
    CredentialStatus, FieldApplication,
};

pub(crate) fn is_pending_startup_ptt(field: &FieldApplication) -> bool {
    field.key == "ptt.bindings"
        && matches!(
            field.application,
            ConfigurationApplication::ApplyFailed | ConfigurationApplication::NotApplicable
        )
}

const UNSUPPORTED_SETTINGS: &str = "unsupported_settings";

pub(crate) fn settings_diagnostic(code: &str) -> Option<&'static str> {
    match code {
        UNSUPPORTED_SETTINGS => Some("Support for v1, v2 and unversioned settings has ended; initialization of v3 settings is required"),
        "recovery_required" => Some("recovery_required: preserve the existing files and repair the configuration before retrying"),
        _ => None,
    }
}

impl From<ConfigurationError> for crate::SettingsError {
    fn from(error: ConfigurationError) -> Self {
        Self::ValueParse {
            key: "configuration".into(),
            message: settings_diagnostic(&error.code)
                .map_or_else(|| error.to_string(), String::from),
        }
    }
}

fn storage_error(e: StorageError) -> ConfigurationError {
    ConfigurationError::new(if matches!(e, StorageError::Busy) {
        "busy"
    } else {
        "persistence_failed"
    })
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
            CommitFailure::Replacement(error) => storage_error(error),
        }
    }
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

// A retained original is evidence only. Validate its historical shape without
// ever returning settings, copying bindings, or making it a write candidate.
fn validate_settings_recovery(bytes: &[u8]) -> Result<(), ConfigurationError> {
    let invalid = || ConfigurationError::new("invalid_request");
    let mut value = strict_json(bytes)?;
    generation(&value)?;
    let object = value.as_object_mut().ok_or_else(invalid)?;
    object.remove("_kiki_configuration");
    let version = match object.get("version") {
        None => 1,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=2).contains(n))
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
    let ptt = object
        .get_mut("ptt")
        .and_then(Value::as_object_mut)
        .ok_or_else(invalid)?;
    if version == 1 {
        if ptt.contains_key("bindings") {
            return Err(invalid());
        }
        if let Some(v) = ptt.remove("binding").filter(|v| !v.is_null()) {
            if v.as_object().is_none_or(|obj| obj.len() != 2)
                || !matches!(
                    v["binding_type"].as_str(),
                    Some("keyboard" | "mouse" | "gamepad")
                )
                || v["key"]
                    .as_str()
                    .is_none_or(|key| key.is_empty() || key.len() > 256)
            {
                return Err(invalid());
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
                if !valid_ptt_binding_fields(
                    &parsed.device_name,
                    &parsed.display_name,
                    parsed.device_uuid.as_deref(),
                ) {
                    return Err(invalid());
                }
            }
        }
    }
    object.entry("version").or_insert(version.into());
    validate_raw_settings_numbers(&value, false)?;
    let settings: Settings = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    reject_unknown(
        &value,
        &serde_json::to_value(&settings).map_err(|_| invalid())?,
    )?;
    validate_settings_fields(&settings)
}

fn check_settings_recovery(
    authority: Option<&[u8]>,
    recovery: Option<&[u8]>,
) -> Result<(), ConfigurationError> {
    if let Some(bytes) = recovery {
        if authority.is_none() || validate_settings_recovery(bytes).is_err() {
            return Err(ConfigurationError::new("recovery_required"));
        }
    }
    Ok(())
}

/// Inspect fixed persisted settings without acquiring writer custody.
pub fn read_persisted_settings(root: &Path) -> Result<(Settings, bool), ConfigurationError> {
    let files = kiki_core::configuration_storage::read_persisted_settings(root)
        .map_err(|_| ConfigurationError::new("unavailable"))?;
    let bytes = files.authority.as_deref();
    let settings = decode_settings(bytes)?;
    check_settings_recovery(bytes, files.recovery.as_deref())?;
    Ok((settings, bytes.is_none()))
}

pub(crate) fn decode_settings(bytes: Option<&[u8]>) -> Result<Settings, ConfigurationError> {
    let (document, _) = decode(&ConfigurationResource::RuntimeSettings, bytes)?;
    match document {
        ConfigurationDocument::RuntimeSettings(settings) => Ok(*settings),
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
    #[cfg(all(test, windows, feature = "audio-hardware"))]
    pub(crate) fixture_ephemeral_core: std::sync::atomic::AtomicBool,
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
    pub(crate) fn conversation_prompts(
        &self,
        update: Option<kiki_core::conversation_prompts::ConversationPrompts>,
    ) -> Result<kiki_core::conversation_prompts::ConversationPrompts, &'static str> {
        use kiki_core::conversation_prompts::{ConversationPrompts, INTEGRATION_PATH};

        let _admission = self.admission.lock();
        let path = Path::new(INTEGRATION_PATH);
        if let Some(prompts) = update {
            prompts.validate()?;
            let bytes = serde_json::to_vec(&prompts).map_err(|_| "Could not save prompts")?;
            self.storage
                .replace(path, &bytes)
                .map_err(|_| "Could not save prompts")?;
            return Ok(prompts);
        }

        let Some(bytes) = self
            .storage
            .read(path)
            .map_err(|_| "Could not read prompts")?
            .filter(|bytes| !bytes.is_empty())
        else {
            return Ok(ConversationPrompts::default());
        };
        let prompts: ConversationPrompts =
            serde_json::from_slice(&bytes).map_err(|_| "Saved prompts are invalid")?;
        prompts.validate()?;
        Ok(prompts)
    }

    #[cfg(all(windows, any(test, feature = "desktop-lifecycle-test")))]
    pub(crate) fn fixture_ipc_token_dir(&self) -> PathBuf {
        self.storage.root().join("runtime")
    }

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
        ExclusiveConfigurationRoot::try_acquire(root)
            .map(Self::from_storage)
            .map_err(storage_error)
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
        let observed = kiki_core::configuration_storage::IdentityRoot::inspect(root)
            .map_err(storage_error)?
            .ok_or_else(|| ConfigurationError::new("unavailable"))?;
        observed
            .verify_custody(&self.storage)
            .map_err(storage_error)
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
            #[cfg(all(test, windows, feature = "audio-hardware"))]
            fixture_ephemeral_core: std::sync::atomic::AtomicBool::new(false),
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
        let temp = test_fixture::storage_test_directory();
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
            ConfigurationDocument::RuntimeSettings(_) => {
                validate_settings_recovery(&bytes).map_err(|_| required())?;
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
            };
            let parsed = self
                .storage
                .read(&relative)
                .map_err(storage_error)
                .and_then(|bytes| {
                    let Some(bytes) = bytes else {
                        report.recovery_location = self
                            .observed_recovery_location(&resource)
                            .map_err(storage_error)?;
                        if report.recovery_location.is_some() {
                            return Err(ConfigurationError::new("recovery_required"));
                        }
                        decode(&resource, None)?;
                        report.code = Some("defaults".into());
                        return Ok(None);
                    };
                    let (document, migrate) = match &resource {
                        ConfigurationResource::RuntimeSettings => {
                            (decode(&resource, Some(&bytes))?.0, false)
                        }
                        ConfigurationResource::AircraftBindings { .. } => {
                            let value = strict_json(&bytes)?;
                            let (doc, _) = decode(&resource, Some(&bytes))?;
                            (doc, value.get("format_version").is_none())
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
                    Ok(migrate.then_some((bytes, document)))
                });
            match parsed {
                Ok(candidate) => candidates.push((report, candidate)),
                Err(error) => {
                    report.status = "blocked".into();
                    if report.recovery_location.is_none() {
                        report.recovery_location = self
                            .observed_recovery_location(&report.resource)
                            .ok()
                            .flatten();
                    }
                    report.code = Some(
                        if error.code == UNSUPPORTED_SETTINGS {
                            UNSUPPORTED_SETTINGS
                        } else if report.recovery_location.is_some() {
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
            let Some((original, document)) = candidate else {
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
                    report.code = if report.revision.is_none() {
                        Some("readback_failed".into())
                    } else if !durable {
                        Some("durability_unconfirmed".into())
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
        let identity = self.identity(&self.storage.path(&relative).map_err(storage_error)?);
        let (document, generation) = decode(resource, bytes.as_deref())?;
        if matches!(resource, ConfigurationResource::RuntimeSettings) {
            let recovery = self
                .storage
                .read_legacy_recovery(RecoveryResource::Settings)
                .map_err(|_| ConfigurationError::new("recovery_required"))?;
            check_settings_recovery(bytes.as_deref(), recovery.as_deref())?;
        }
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
                        .map_err(storage_error)?;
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
                    && result.fields.iter().any(is_pending_startup_ptt)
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
            let object = value.as_object().ok_or_else(invalid)?;
            match object.get("version").map(Value::as_u64) {
                None | Some(Some(1 | 2)) => {
                    return Err(ConfigurationError::new(UNSUPPORTED_SETTINGS))
                }
                Some(Some(3)) => (),
                _ => return Err(invalid()),
            }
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
            // Narrowing to f32 can round an out-of-range value back into range.
            validate_raw_settings_numbers(&value, true)?;
            let settings: Settings =
                serde_json::from_value(value.clone()).map_err(|_| invalid())?;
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

fn validate_settings_fields(s: &Settings) -> Result<(), ConfigurationError> {
    validate_settings_registry(s, |_| true)?;
    for selection in [&s.audio.input_device, &s.audio.output_device]
        .into_iter()
        .flatten()
    {
        if let kiki_desktop_contracts::settings::AudioDeviceSelection::WindowsEndpoint {
            wasapi_endpoint_id,
        } = selection
        {
            if !cfg!(windows)
                || !kiki_desktop_contracts::settings::valid_windows_endpoint_id(wasapi_endpoint_id)
            {
                return Err(ConfigurationError::new("invalid_request"));
            }
        }
    }
    validate_vr_fields(&s.vr)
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
            validate_settings_fields(s)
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
        if matches!(path.as_str(), "audio.input_device" | "audio.output_device") {
            keys.push(path);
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
pub(crate) mod test_fixture;
#[cfg(test)]
mod tests;
