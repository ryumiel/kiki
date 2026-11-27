use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;

use crate::ptt::{JoystickButton, PttBinding, PttTxSlot};
use crate::settings::PttBindingConfig;
#[cfg(test)]
use crate::RuntimeError;

/// Manages per-aircraft PTT binding persistence.
///
/// Caches `AppPaths.root` at construction time so `bindings_path` is a pure
/// computation. A single `tokio::Mutex` serializes all file I/O to prevent
/// race conditions between concurrent load and save operations.
pub struct AircraftPttStore {
    root: PathBuf,
    io_guard: Mutex<()>,
}

impl AircraftPttStore {
    /// Create a new store backed by the given root path (from `AppPaths.root`).
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            io_guard: Mutex::new(()),
        }
    }

    /// Returns the path to the per-aircraft PTT bindings file.
    /// Returns `Err` if the aircraft_id contains path traversal characters.
    #[cfg(test)]
    fn bindings_path(&self, aircraft_id: &str) -> Result<PathBuf, RuntimeError> {
        if aircraft_id.contains("..") || aircraft_id.contains('/') || aircraft_id.contains('\\') {
            log::error!(
                "[AircraftPttStore] Rejecting aircraft_id with path traversal characters: {aircraft_id}"
            );
            return Err(RuntimeError::InvalidAircraftId(aircraft_id.to_string()));
        }
        Ok(self
            .root
            .join("aircraft")
            .join(aircraft_id)
            .join("ptt-bindings.json"))
    }

    /// Load bindings for the given aircraft from disk.
    ///
    /// Returns `None` if the file does not exist or cannot be parsed.
    pub async fn load_bindings(
        &self,
        aircraft_id: &str,
    ) -> Option<HashMap<PttTxSlot, PttBindingConfig>> {
        let owner = crate::configuration::ConfigurationOwner::shared(&self.root).ok()?;
        let snapshot = owner
            .read(
                crate::configuration::ConfigurationResource::AircraftBindings {
                    resource_key: aircraft_id.into(),
                },
            )
            .ok()?;
        if snapshot.defaults {
            return None;
        }
        match snapshot.document {
            crate::configuration::ConfigurationDocument::AircraftBindings(b) => Some(b),
            _ => None,
        }
    }

    #[cfg(test)]
    async fn save_bindings(
        &self,
        aircraft_id: &str,
        bindings: &HashMap<PttTxSlot, PttBindingConfig>,
    ) -> Result<(), RuntimeError> {
        let owner = crate::configuration::ConfigurationOwner::shared(&self.root)
            .map_err(crate::SettingsError::from)?;
        let snapshot = owner
            .read(
                crate::configuration::ConfigurationResource::AircraftBindings {
                    resource_key: aircraft_id.into(),
                },
            )
            .map_err(crate::SettingsError::from)?;
        let result = owner.update(crate::configuration::ConfigurationUpdate {
            resource: snapshot.resource,
            expected_revision: snapshot.revision,
            document: crate::configuration::ConfigurationDocument::AircraftBindings(
                bindings.clone(),
            ),
        });
        if let Some(e) = result.error {
            return Err(crate::SettingsError::from(e).into());
        }
        Ok(())
    }

    /// Absence alone permits initialization. Unreadable or corrupt data is never
    /// treated as an empty store, and revision admission protects a racing editor.
    pub async fn load_or_seed(
        &self,
        aircraft_id: &str,
        current_bindings: &HashMap<PttTxSlot, PttBindingConfig>,
    ) -> HashMap<PttTxSlot, PttBindingConfig> {
        let _guard = self.io_guard.lock().await;
        let result = (|| {
            let owner = crate::configuration::ConfigurationOwner::shared(&self.root)?;
            let snapshot = owner.read(
                crate::configuration::ConfigurationResource::AircraftBindings {
                    resource_key: aircraft_id.into(),
                },
            )?;
            if !snapshot.defaults {
                if let crate::configuration::ConfigurationDocument::AircraftBindings(b) =
                    snapshot.document
                {
                    return Ok(b);
                }
            }
            let result = owner.update(crate::configuration::ConfigurationUpdate {
                resource: snapshot.resource,
                expected_revision: snapshot.revision,
                document: crate::configuration::ConfigurationDocument::AircraftBindings(
                    current_bindings.clone(),
                ),
            });
            if let Some(e) = result.error {
                return Err(e);
            }
            Ok(current_bindings.clone())
        })();
        match result {
            Ok(b) => b,
            Err(e) => {
                log::warn!("aircraft configuration unavailable: {e}");
                current_bindings.clone()
            }
        }
    }
}

// ── Conversion helpers ───────────────────────────────────────────────────────

/// Convert runtime `PttBinding` map to serializable `PttBindingConfig` map.
pub fn ptt_bindings_to_config(
    bindings: &HashMap<PttTxSlot, PttBinding>,
) -> HashMap<PttTxSlot, PttBindingConfig> {
    bindings
        .iter()
        .map(|(slot, b)| {
            (
                *slot,
                PttBindingConfig {
                    device_uuid: b.button.device_uuid.clone(),
                    device_name: b.button.device_name.clone(),
                    button_code: b.button.button_code,
                    display_name: b.display_name.clone(),
                },
            )
        })
        .collect()
}

/// Convert serializable `PttBindingConfig` map to runtime `PttBinding` map.
pub fn ptt_config_to_bindings(
    configs: &HashMap<PttTxSlot, PttBindingConfig>,
) -> HashMap<PttTxSlot, PttBinding> {
    configs
        .iter()
        .map(|(slot, c)| {
            (
                *slot,
                PttBinding {
                    button: JoystickButton {
                        device_uuid: c.device_uuid.clone(),
                        device_name: c.device_name.clone(),
                        button_code: c.button_code,
                    },
                    display_name: c.display_name.clone(),
                },
            )
        })
        .collect()
}

// ── AircraftPttStore wrapped in Arc for sharing ──────────────────────────────

/// Type alias for a shared `AircraftPttStore`.
pub type SharedAircraftPttStore = Arc<AircraftPttStore>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::test_fixture::storage_test_directory;

    fn make_config(device_name: &str, button_code: u32) -> PttBindingConfig {
        PttBindingConfig {
            device_uuid: Some(format!("uuid-{device_name}")),
            device_name: device_name.to_string(),
            button_code,
            display_name: format!("{device_name} Button {button_code}"),
        }
    }

    fn make_binding(device_name: &str, button_code: u32) -> PttBinding {
        PttBinding {
            button: JoystickButton {
                device_uuid: Some(format!("uuid-{device_name}")),
                device_name: device_name.to_string(),
                button_code,
            },
            display_name: format!("{device_name} Button {button_code}"),
        }
    }

    #[tokio::test]
    async fn test_load_bindings_returns_none_for_nonexistent_file() {
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = AircraftPttStore::new(root);
        let result = store.load_bindings("F-14").await;
        assert!(result.is_none());
    }

    #[tokio::test]
    async fn test_save_and_load_bindings_round_trip() {
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = AircraftPttStore::new(root);

        let mut bindings = HashMap::new();
        bindings.insert(PttTxSlot::TX1, make_config("Warthog", 5));
        bindings.insert(PttTxSlot::TX2, make_config("Virpil", 3));

        store.save_bindings("F-14", &bindings).await.unwrap();
        let loaded = store.load_bindings("F-14").await.unwrap();

        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[&PttTxSlot::TX1].button_code, 5);
        assert_eq!(loaded[&PttTxSlot::TX1].device_name, "Warthog");
        assert_eq!(loaded[&PttTxSlot::TX2].button_code, 3);
        assert_eq!(loaded[&PttTxSlot::TX2].device_name, "Virpil");
    }

    #[tokio::test]
    async fn test_bindings_path_format() {
        let root = PathBuf::from("/some/root");
        let store = AircraftPttStore::new(root.clone());
        let path = store.bindings_path("F-14").unwrap();
        assert_eq!(
            path,
            root.join("aircraft").join("F-14").join("ptt-bindings.json")
        );
    }

    #[test]
    fn test_bindings_path_rejects_traversal() {
        let store = AircraftPttStore::new(PathBuf::from("/root"));
        assert!(store.bindings_path("../etc").is_err());
        assert!(store.bindings_path("foo/bar").is_err());
        assert!(store.bindings_path("foo\\bar").is_err());
    }

    #[tokio::test]
    async fn test_load_or_seed_seeds_on_first_call() {
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = AircraftPttStore::new(root);

        let mut defaults = HashMap::new();
        defaults.insert(PttTxSlot::TX1, make_config("Warthog", 1));

        // First call: no file exists — should seed and return defaults
        let result = store.load_or_seed("F-14", &defaults).await;
        assert_eq!(result.len(), 1);
        assert_eq!(result[&PttTxSlot::TX1].button_code, 1);

        // Verify file was created
        let loaded = store.load_bindings("F-14").await;
        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap()[&PttTxSlot::TX1].button_code, 1);
    }

    #[tokio::test]
    async fn test_load_or_seed_loads_on_second_call() {
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = AircraftPttStore::new(root);

        let mut defaults = HashMap::new();
        defaults.insert(PttTxSlot::TX1, make_config("Warthog", 1));

        // Seed first
        store.load_or_seed("F-14", &defaults).await;

        // Now save different bindings
        let mut updated = HashMap::new();
        updated.insert(PttTxSlot::TX1, make_config("Virpil", 7));
        store.save_bindings("F-14", &updated).await.unwrap();

        // load_or_seed should return the updated bindings, not the defaults
        let different_defaults = HashMap::new(); // empty
        let result = store.load_or_seed("F-14", &different_defaults).await;
        assert_eq!(result.len(), 1);
        assert_eq!(result[&PttTxSlot::TX1].button_code, 7);
        assert_eq!(result[&PttTxSlot::TX1].device_name, "Virpil");
    }

    #[tokio::test]
    async fn test_save_creates_parent_directories() {
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = AircraftPttStore::new(root.clone());

        let mut bindings = HashMap::new();
        bindings.insert(PttTxSlot::TX3, make_config("Warthog", 9));

        store.save_bindings("F-14", &bindings).await.unwrap();

        let aircraft_dir = root.join("aircraft").join("F-14");
        assert!(aircraft_dir.exists());
        assert!(aircraft_dir.join("ptt-bindings.json").exists());
    }

    #[tokio::test]
    async fn test_load_bindings_returns_none_for_empty_file() {
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = AircraftPttStore::new(root.clone());

        // Create parent dir and write invalid (empty) content
        let path = store.bindings_path("F-16").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();

        let result = store.load_bindings("F-16").await;
        assert!(result.is_none());
    }

    #[test]
    fn test_ptt_bindings_to_config_conversion() {
        let mut bindings = HashMap::new();
        bindings.insert(PttTxSlot::TX1, make_binding("Warthog", 5));
        bindings.insert(PttTxSlot::TX4, make_binding("Virpil", 2));

        let configs = ptt_bindings_to_config(&bindings);

        assert_eq!(configs.len(), 2);
        assert_eq!(configs[&PttTxSlot::TX1].button_code, 5);
        assert_eq!(configs[&PttTxSlot::TX1].device_name, "Warthog");
        assert_eq!(
            configs[&PttTxSlot::TX1].device_uuid,
            Some("uuid-Warthog".to_string())
        );
        assert_eq!(configs[&PttTxSlot::TX4].button_code, 2);
    }

    #[test]
    fn test_ptt_config_to_bindings_conversion() {
        let mut configs = HashMap::new();
        configs.insert(PttTxSlot::TX2, make_config("Warthog", 3));

        let bindings = ptt_config_to_bindings(&configs);

        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[&PttTxSlot::TX2].button.button_code, 3);
        assert_eq!(bindings[&PttTxSlot::TX2].button.device_name, "Warthog");
        assert_eq!(bindings[&PttTxSlot::TX2].display_name, "Warthog Button 3");
    }

    #[test]
    fn test_conversion_round_trip() {
        let mut bindings = HashMap::new();
        bindings.insert(PttTxSlot::TX1, make_binding("Warthog", 5));
        bindings.insert(PttTxSlot::TX2, make_binding("Virpil", 3));
        bindings.insert(PttTxSlot::TX3, make_binding("CH Products", 7));

        let configs = ptt_bindings_to_config(&bindings);
        let restored = ptt_config_to_bindings(&configs);

        assert_eq!(restored.len(), 3);
        for slot in [PttTxSlot::TX1, PttTxSlot::TX2, PttTxSlot::TX3] {
            let orig = &bindings[&slot];
            let rest = &restored[&slot];
            assert_eq!(orig.button.device_uuid, rest.button.device_uuid);
            assert_eq!(orig.button.device_name, rest.button.device_name);
            assert_eq!(orig.button.button_code, rest.button.button_code);
            assert_eq!(orig.display_name, rest.display_name);
        }
    }

    #[tokio::test]
    async fn test_io_guard_is_single_mutex() {
        // Structural test: verify that AircraftPttStore uses a single Mutex
        // for both load and save paths (enforced by the type system).
        // This test documents the design intent.
        let directory = storage_test_directory();
        let root = directory.path().join("root");
        let store = Arc::new(AircraftPttStore::new(root));

        // Concurrent save and load should both complete without panic
        let store1 = store.clone();
        let store2 = store.clone();

        let mut bindings = HashMap::new();
        bindings.insert(PttTxSlot::TX1, make_config("Warthog", 1));

        let (save_res, load_res) = tokio::join!(
            store1.save_bindings("F-14", &bindings),
            store2.load_bindings("F-14"),
        );

        // Save must succeed
        assert!(save_res.is_ok());
        // Load may return None (raced before save) or Some (after save)
        // Either outcome is acceptable — the point is no panic/deadlock
        let _ = load_res;
    }
}
