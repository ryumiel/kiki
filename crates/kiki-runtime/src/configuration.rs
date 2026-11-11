//! Integration configuration authority. All resource mutations share root custody,
//! revision admission and commit; neither a UI nor a CLI owns writable files.
use crate::ptt::PttTxSlot;
use crate::settings::{PttBindingConfig, Settings};
use kiki_core::configuration_storage::{ExclusiveConfigurationRoot, StorageError};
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

pub struct ConfigurationOwner {
    storage: ExclusiveConfigurationRoot,
    incarnation: Uuid,
    changes: tokio::sync::broadcast::Sender<ConfigurationProjection>,
    state: Mutex<OwnerState>,
    admission: Mutex<()>,
    application_order: Mutex<()>,
    handler: RwLock<Option<Arc<ApplicationHandler>>>,
    #[cfg(test)]
    fail_next_commit: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    _fixture: Option<tempfile::TempDir>,
}
static OWNERS: OnceLock<Mutex<HashMap<PathBuf, Weak<ConfigurationOwner>>>> = OnceLock::new();

impl ConfigurationOwner {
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
        Ok(Self {
            storage: ExclusiveConfigurationRoot::try_acquire(root)?,
            incarnation: Uuid::new_v4(),
            changes: tokio::sync::broadcast::channel(64).0,
            state: Mutex::new(OwnerState::default()),
            admission: Mutex::new(()),
            application_order: Mutex::new(()),
            handler: RwLock::new(None),
            #[cfg(test)]
            fail_next_commit: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            _fixture: None,
        })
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
                if resource_key.is_empty()
                    || resource_key.len() > 64
                    || !resource_key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    || !resource_key.as_bytes()[0].is_ascii_alphanumeric()
                {
                    return Err(ConfigurationError::new("invalid_request"));
                }
                // IDs are validated against the same catalog used by the runtime.
                if kiki_core::aircraft::AircraftDefinition::load_by_id(resource_key)
                    .is_none_or(|d| d.id != *resource_key)
                {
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
        let mut state = self.state.lock();
        if state.projection_revision == u32::MAX {
            return Err(ConfigurationError::new("unavailable"));
        }
        let previous = self.read_locked(&update.resource, &mut state)?;
        if previous.revision != update.expected_revision {
            return Err(ConfigurationError::new("stale_revision"));
        }
        validate(&update.resource, &update.document, Some(&previous.document))?;
        if let (
            ConfigurationDocument::RuntimeSettings(old),
            ConfigurationDocument::RuntimeSettings(new),
        ) = (&previous.document, &update.document)
        {
            if old.settings_folder != new.settings_folder {
                return Err(ConfigurationError::new("invalid_request"));
            }
        }
        let old = state
            .observations
            .get(&update.resource)
            .and_then(|o| o.bytes.clone());
        let relative = Self::relative(&update.resource)?;
        let mut changed = changed_fields(&previous.document, &update.document);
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
                    self.storage.retain_legacy_aircraft(&relative, old)?;
                }
            }
        }
        #[cfg(test)]
        if self
            .fail_next_commit
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(ConfigurationError::new("persistence_failed"));
        }
        self.storage.replace(&relative, &bytes)?;
        // A new observation also renews revision for a same-value commit.
        state.observations.remove(&update.resource);
        let committed = self.read_locked(&update.resource, &mut state);
        // Replacement succeeded: never return an uncommitted failure afterward.
        let revision = committed.map(|s| s.revision).unwrap_or_else(|_| {
            format!("{}:{}:{}", self.incarnation, Uuid::new_v4(), Uuid::new_v4())
        });
        drop(state);
        Ok(self.apply_snapshot(update, revision, changed, "committed"))
    }

    /// Context activation observes the resource inside the same admission gate
    /// as editor commits. Detached prefetch values never become application input.
    pub(crate) fn activate_ptt(
        &self,
        resource: ConfigurationResource,
    ) -> Result<ConfigurationCommit, ConfigurationError> {
        let _admission = self.admission.lock();
        let key = match resource {
            ConfigurationResource::RuntimeSettings => "ptt.bindings",
            ConfigurationResource::AircraftBindings { .. } => "bindings",
            _ => return Err(ConfigurationError::new("invalid_request")),
        };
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
            vec![key.into()],
            status,
        ))
    }

    fn apply_snapshot(
        &self,
        update: &ConfigurationUpdate,
        revision: String,
        changed: Vec<String>,
        status: &str,
    ) -> ConfigurationCommit {
        let _application_order = self.application_order.lock();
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
        } else if let Some(handler) = self.handler.read().clone() {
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
    /// The outer gate serializes shortcuts with full-document editor commits.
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
                Some(bytes) => serde_json::from_slice::<Value>(bytes).map_err(|_| invalid())?,
                None => serde_json::to_value(Settings {
                    version: 3,
                    ..Settings::default()
                })
                .map_err(|_| invalid())?,
            };
            let generation = generation(&value)?;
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
                Some(b) => serde_json::from_slice(b).map_err(|_| invalid())?,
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
    if let (Some(input), Some(shape)) = (input.as_object(), shape.as_object()) {
        for (key, value) in input {
            let expected = shape
                .get(key)
                .ok_or_else(|| ConfigurationError::new("invalid_request"))?;
            reject_unknown(value, expected)?;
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
            for key in config_registry::all_keys()
                .iter()
                .filter(|k| k.file == config_registry::ConfigFile::Settings)
            {
                if let Ok(Some(value)) = crate::settings_accessor::get_field(s, key.key) {
                    config_registry::validate_value(key.key, &value).map_err(|_| invalid())?;
                    if value.parse::<f64>().is_ok_and(|v| !v.is_finite()) {
                        return Err(invalid());
                    }
                }
            }
            // Additional VR fields outside the flat registry still have finite,
            // bounded owning settings semantics.
            if !s.vr.extra.is_empty() {
                return Err(invalid());
            }
            if !["glance", "readable", "fine", "custom"]
                .contains(&s.vr.accessibility.font_size_preset.as_str())
            {
                return Err(invalid());
            }
            if s.vr
                .style_overrides
                .opacity
                .is_some_and(|v| !(0.0..=1.0).contains(&v))
            {
                return Err(invalid());
            }
            for value in [
                s.vr.style_overrides.subtitle_font_size,
                s.vr.style_overrides.comms_font_size,
                s.vr.style_overrides.checklist_font_size,
                s.vr.style_overrides.padding_px,
            ]
            .into_iter()
            .flatten()
            {
                if !value.is_finite() || value < 0.0 {
                    return Err(invalid());
                }
            }
            if !(0.0..=1.0).contains(&s.vr.earcons.volume) {
                return Err(invalid());
            }
            for zone in [&s.vr.subtitle, &s.vr.comms_card, &s.vr.checklist] {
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
        (
            ConfigurationResource::AircraftBindings { .. },
            ConfigurationDocument::AircraftBindings(b),
        ) => {
            if b.values().any(|v| {
                v.device_name.is_empty()
                    || v.device_name.len() > 256
                    || v.display_name.len() > 256
                    || v.device_uuid.as_ref().is_some_and(|s| s.len() > 128)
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
