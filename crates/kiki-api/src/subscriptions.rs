use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::{Number, Value};
use thiserror::Error;
use tokio::sync::mpsc;

use kiki_core::comms::BiosMemorySource;
use kiki_core::contracts::DELTA_SCHEMA_VERSION;
use kiki_core::control_catalog::{ControlCatalog, ControlValue};

pub const MAX_SUBSCRIBED_IDS: usize = 256;
pub const MAX_DELTA_BYTES: usize = 16_384;
pub const DELTA_COALESCE_MS: u64 = 100;

#[derive(Debug, Error)]
pub enum SubscriptionError {
    #[error("client already registered: {0}")]
    DuplicateClient(String),
    #[error("unknown client: {0}")]
    UnknownClient(String),
    #[error("internal subscription error: {0}")]
    Internal(String),
}

#[derive(Debug, Clone, Default)]
pub struct SubscriptionSet {
    ids: HashSet<String>,
}

impl SubscriptionSet {
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    fn insert(&mut self, id: String) -> bool {
        self.ids.insert(id)
    }

    fn remove(&mut self, id: &str) -> bool {
        self.ids.remove(id)
    }

    fn iter(&self) -> impl Iterator<Item = &String> {
        self.ids.iter()
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SubscriptionUpdateResult {
    pub client_id: String,
    pub subscribed: Vec<String>,
    pub unsubscribed: Vec<String>,
    pub rejected_unknown: Vec<String>,
    pub rejected_limit: Vec<String>,
    pub total_subscribed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DcsBiosDeltaPayload {
    pub version: String,
    pub aircraft: String,
    pub seq: u64,
    pub snapshot_seq: Option<u64>,
    pub epoch: u64,
    pub observed_at: Option<String>,
    pub ops: Vec<DcsBiosDeltaOp>,
    pub checksum: Option<DeltaChecksum>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeltaChecksum {
    pub algo: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum DcsBiosDeltaOp {
    Upsert { id: String, value: Value },
    Remove { id: String },
}

#[derive(Debug, Clone)]
pub struct DeltaMeta {
    pub snapshot_seq: Option<u64>,
    pub observed_at: Option<String>,
    pub epoch: u64,
}

#[derive(Debug, Clone)]
pub struct ClientDelta {
    pub client_id: String,
    pub payload: DcsBiosDeltaPayload,
}

struct SubscriptionClient {
    subscriptions: SubscriptionSet,
    pending_removals: HashSet<String>,
    last_values: HashMap<String, Value>,
    delta_seq: u64,
    tx: mpsc::UnboundedSender<DcsBiosDeltaPayload>,
}

pub struct SubscriptionManager {
    aircraft: String,
    catalog: Box<dyn ControlCatalog>,
    clients: HashMap<String, SubscriptionClient>,
}

impl SubscriptionManager {
    pub fn new() -> Self {
        Self {
            aircraft: String::new(),
            catalog: Box::new(EmptyControlCatalog),
            clients: HashMap::new(),
        }
    }

    pub fn from_catalog(aircraft: String, catalog: Box<dyn ControlCatalog>) -> Self {
        Self {
            aircraft,
            catalog,
            clients: HashMap::new(),
        }
    }

    pub fn register_client(
        &mut self,
        client_id: String,
        tx: mpsc::UnboundedSender<DcsBiosDeltaPayload>,
        initial_subscribe: &[String],
    ) -> Result<SubscriptionUpdateResult, SubscriptionError> {
        if self.clients.contains_key(&client_id) {
            return Err(SubscriptionError::DuplicateClient(client_id));
        }

        self.clients.insert(
            client_id.clone(),
            SubscriptionClient {
                subscriptions: SubscriptionSet::default(),
                pending_removals: HashSet::new(),
                last_values: HashMap::new(),
                delta_seq: 0,
                tx,
            },
        );

        self.update_client(&client_id, initial_subscribe, &[])
    }

    pub fn unregister_client(&mut self, client_id: &str) {
        self.clients.remove(client_id);
    }

    pub fn update_client(
        &mut self,
        client_id: &str,
        subscribe: &[String],
        unsubscribe: &[String],
    ) -> Result<SubscriptionUpdateResult, SubscriptionError> {
        let catalog = &self.catalog;

        let Some(client) = self.clients.get_mut(client_id) else {
            return Err(SubscriptionError::UnknownClient(client_id.to_string()));
        };

        let subscribe_ids = dedupe_ids(subscribe);
        let unsubscribe_ids = dedupe_ids(unsubscribe);

        let mut result = SubscriptionUpdateResult {
            client_id: client_id.to_string(),
            ..SubscriptionUpdateResult::default()
        };

        for id in unsubscribe_ids {
            if client.subscriptions.remove(&id) {
                result.unsubscribed.push(id.clone());
                if client.last_values.remove(&id).is_some() {
                    client.pending_removals.insert(id);
                }
            }
        }

        for id in subscribe_ids {
            if !catalog.contains(&id) {
                result.rejected_unknown.push(id);
                continue;
            }

            if client.subscriptions.contains(&id) {
                continue;
            }

            if client.subscriptions.len() >= MAX_SUBSCRIBED_IDS {
                result.rejected_limit.push(id);
                continue;
            }

            if client.subscriptions.insert(id.clone()) {
                client.pending_removals.remove(&id);
                result.subscribed.push(id);
            }
        }

        result.total_subscribed = client.subscriptions.len();
        Ok(result)
    }

    pub fn build_deltas(&mut self, memory: &[u8], meta: DeltaMeta) -> Vec<ClientDelta> {
        let catalog = &self.catalog;
        let mut client_ids: Vec<String> = self.clients.keys().cloned().collect();
        client_ids.sort();

        let mut out = Vec::new();

        for client_id in client_ids {
            let Some(client) = self.clients.get_mut(&client_id) else {
                continue;
            };

            let mut ops = Vec::new();

            let mut removals: Vec<String> = client.pending_removals.drain().collect();
            removals.sort();
            for id in removals {
                ops.push(DcsBiosDeltaOp::Remove { id });
            }

            let mut subscribed_ids: Vec<String> = client.subscriptions.iter().cloned().collect();
            subscribed_ids.sort();

            for id in subscribed_ids {
                match catalog.read_value(&id, memory).map(control_value_to_json) {
                    Some(value) => {
                        let changed = client
                            .last_values
                            .get(&id)
                            .map(|previous| previous != &value)
                            .unwrap_or(true);

                        if changed {
                            client.last_values.insert(id.clone(), value.clone());
                            ops.push(DcsBiosDeltaOp::Upsert { id, value });
                        }
                    }
                    None => {
                        if client.last_values.remove(&id).is_some() {
                            ops.push(DcsBiosDeltaOp::Remove { id });
                        }
                    }
                }
            }

            if ops.is_empty() {
                continue;
            }

            let mut payload = DcsBiosDeltaPayload {
                version: DELTA_SCHEMA_VERSION.to_string(),
                aircraft: self.aircraft.clone(),
                seq: client.delta_seq,
                snapshot_seq: meta.snapshot_seq,
                epoch: meta.epoch,
                observed_at: meta.observed_at.clone(),
                ops,
                checksum: None,
                kind: None,
            };

            truncate_payload_to_max_bytes(&mut payload);

            if payload.ops.is_empty() {
                continue;
            }

            client.delta_seq = client.delta_seq.saturating_add(1);
            out.push(ClientDelta {
                client_id: client_id.clone(),
                payload,
            });
        }

        out
    }

    pub fn dispatch_deltas(&mut self, deltas: Vec<ClientDelta>) {
        for delta in deltas {
            let client_id = delta.client_id;
            let send_failed = if let Some(client) = self.clients.get(&client_id) {
                client.tx.send(delta.payload).is_err()
            } else {
                false
            };

            if send_failed {
                self.clients.remove(&client_id);
            }
        }
    }

    pub fn is_subscribed(&self, client_id: &str, id: &str) -> bool {
        self.clients
            .get(client_id)
            .map(|client| client.subscriptions.contains(id))
            .unwrap_or(false)
    }
}

impl Default for SubscriptionManager {
    fn default() -> Self {
        Self::new()
    }
}

pub struct DeltaEngine {
    source: Box<dyn BiosMemorySource>,
}

impl DeltaEngine {
    pub fn new(source: Box<dyn BiosMemorySource>) -> Self {
        Self { source }
    }

    pub fn process_packet(&mut self, packet: &[u8]) {
        self.source.parse_packet(packet);
    }

    pub fn collect_deltas(
        &self,
        manager: &mut SubscriptionManager,
        meta: DeltaMeta,
    ) -> Vec<ClientDelta> {
        manager.build_deltas(self.source.memory(), meta)
    }
}

fn dedupe_ids(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for id in ids {
        let normalized = id.trim();
        if normalized.is_empty() {
            continue;
        }

        let owned = normalized.to_string();
        if seen.insert(owned.clone()) {
            out.push(owned);
        }
    }

    out
}

fn control_value_to_json(value: ControlValue) -> Value {
    match value {
        ControlValue::Bool(value) => Value::Bool(value),
        ControlValue::Integer(value) => Value::Number(Number::from(value)),
        ControlValue::String(value) => Value::String(value),
    }
}

struct EmptyControlCatalog;

impl ControlCatalog for EmptyControlCatalog {
    fn contains(&self, _id: &str) -> bool {
        false
    }

    fn read_value(&self, _id: &str, _memory: &[u8]) -> Option<ControlValue> {
        None
    }
}

fn truncate_payload_to_max_bytes(payload: &mut DcsBiosDeltaPayload) {
    loop {
        let payload_size = serde_json::to_vec(payload)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        if payload_size <= MAX_DELTA_BYTES {
            break;
        }

        if payload.ops.pop().is_none() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use kiki_dcs::dcs_bios::{ControlDef, DcsBiosParser, DcsControlCatalog, OutputDef};

    fn bool_control(id: &str, address: u16, mask: u16, shift: u8) -> ControlDef {
        ControlDef {
            identifier: id.to_string(),
            category: String::new(),
            description: String::new(),
            outputs: vec![OutputDef::Integer {
                address,
                mask,
                shift_by: shift,
                max_value: 1,
            }],
        }
    }

    fn u16_control(id: &str, address: u16) -> ControlDef {
        ControlDef {
            identifier: id.to_string(),
            category: String::new(),
            description: String::new(),
            outputs: vec![OutputDef::Integer {
                address,
                mask: u16::MAX,
                shift_by: 0,
                max_value: u16::MAX,
            }],
        }
    }

    fn manager_with_controls(controls: Vec<ControlDef>) -> SubscriptionManager {
        let mut catalog = HashMap::new();
        for control in controls {
            catalog.insert(control.identifier.clone(), control);
        }
        SubscriptionManager::from_catalog(
            "F-14B".to_string(),
            Box::new(DcsControlCatalog::new(catalog)),
        )
    }

    #[derive(Clone, Default)]
    struct FakeCatalog {
        values: Arc<Mutex<HashMap<String, Option<ControlValue>>>>,
    }

    impl FakeCatalog {
        fn with_values(values: impl IntoIterator<Item = (String, Option<ControlValue>)>) -> Self {
            Self {
                values: Arc::new(Mutex::new(values.into_iter().collect())),
            }
        }

        fn set(&self, id: &str, value: Option<ControlValue>) {
            self.values
                .lock()
                .expect("fake catalog lock should not be poisoned")
                .insert(id.to_string(), value);
        }
    }

    impl ControlCatalog for FakeCatalog {
        fn contains(&self, id: &str) -> bool {
            self.values
                .lock()
                .expect("fake catalog lock should not be poisoned")
                .contains_key(id)
        }

        fn read_value(&self, id: &str, _memory: &[u8]) -> Option<ControlValue> {
            self.values
                .lock()
                .expect("fake catalog lock should not be poisoned")
                .get(id)
                .cloned()
                .flatten()
        }
    }

    #[test]
    fn fake_catalog_preserves_admission_and_delta_lifecycle() {
        let fake = FakeCatalog::with_values([
            ("BOOL".to_string(), Some(ControlValue::Bool(true))),
            ("INTEGER".to_string(), Some(ControlValue::Integer(42))),
            (
                "STRING".to_string(),
                Some(ControlValue::String("Tomcat".to_string())),
            ),
            ("INPUT_ONLY".to_string(), None),
        ]);
        let mut manager =
            SubscriptionManager::from_catalog("F-14B".to_string(), Box::new(fake.clone()));
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client".to_string(), tx, &[])
            .expect("client registration should succeed");

        let update = manager
            .update_client(
                "client",
                &[
                    " BOOL ".to_string(),
                    "BOOL".to_string(),
                    "INTEGER".to_string(),
                    "STRING".to_string(),
                    "INPUT_ONLY".to_string(),
                    "UNKNOWN".to_string(),
                ],
                &[],
            )
            .expect("subscription update should succeed");
        assert_eq!(update.subscribed.len(), 4);
        assert_eq!(update.rejected_unknown, vec!["UNKNOWN"]);
        assert!(manager.is_subscribed("client", "INPUT_ONLY"));

        let first = manager.build_deltas(&[], delta_meta());
        assert_eq!(first.len(), 1);
        assert_eq!(
            first[0].payload.ops,
            vec![
                DcsBiosDeltaOp::Upsert {
                    id: "BOOL".to_string(),
                    value: Value::Bool(true),
                },
                DcsBiosDeltaOp::Upsert {
                    id: "INTEGER".to_string(),
                    value: Value::Number(Number::from(42)),
                },
                DcsBiosDeltaOp::Upsert {
                    id: "STRING".to_string(),
                    value: Value::String("Tomcat".to_string()),
                },
            ]
        );
        assert!(manager.build_deltas(&[], delta_meta()).is_empty());

        fake.set("INTEGER", Some(ControlValue::Integer(43)));
        fake.set("BOOL", None);
        let changed = manager.build_deltas(&[], delta_meta());
        assert_eq!(
            changed[0].payload.ops,
            vec![
                DcsBiosDeltaOp::Remove {
                    id: "BOOL".to_string(),
                },
                DcsBiosDeltaOp::Upsert {
                    id: "INTEGER".to_string(),
                    value: Value::Number(Number::from(43)),
                },
            ]
        );
    }

    #[test]
    fn fake_catalog_enforces_subscription_limit() {
        let fake = FakeCatalog::with_values(
            (0..=MAX_SUBSCRIBED_IDS).map(|index| (format!("CTRL_{index}"), None)),
        );
        let mut manager = SubscriptionManager::from_catalog(String::new(), Box::new(fake));
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client".to_string(), tx, &[])
            .expect("client registration should succeed");

        let ids = (0..=MAX_SUBSCRIBED_IDS)
            .map(|index| format!("CTRL_{index}"))
            .collect::<Vec<_>>();
        let update = manager
            .update_client("client", &ids, &[])
            .expect("subscription update should succeed");
        assert_eq!(update.subscribed.len(), MAX_SUBSCRIBED_IDS);
        assert_eq!(
            update.rejected_limit,
            vec![format!("CTRL_{MAX_SUBSCRIBED_IDS}")]
        );
    }

    fn packet(address: u16, value: u16) -> Vec<u8> {
        let mut out = vec![0x55, 0x55, 0x55, 0x55];
        out.extend_from_slice(&address.to_le_bytes());
        out.extend_from_slice(&(2u16).to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
        out
    }

    fn frame(address: u16, value: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&address.to_le_bytes());
        out.extend_from_slice(&(2u16).to_le_bytes());
        out.extend_from_slice(&value.to_le_bytes());
        out
    }

    fn delta_meta() -> DeltaMeta {
        DeltaMeta {
            snapshot_seq: Some(42),
            observed_at: Some("2026-02-15T00:00:00Z".to_string()),
            epoch: 7,
        }
    }

    #[test]
    fn subscription_accepts_valid_catalog_ids() {
        let mut manager =
            manager_with_controls(vec![bool_control("PLT_GEAR_LEVER", 0x1200, 0x8000, 15)]);
        let (tx, _rx) = mpsc::unbounded_channel();

        manager
            .register_client("client-1".to_string(), tx, &[])
            .expect("client registration should succeed");

        let result = manager
            .update_client("client-1", &["PLT_GEAR_LEVER".to_string()], &[])
            .expect("subscription update should succeed");

        assert_eq!(result.subscribed, vec!["PLT_GEAR_LEVER".to_string()]);
        assert!(manager.is_subscribed("client-1", "PLT_GEAR_LEVER"));
    }

    #[test]
    fn subscription_rejects_unknown_ids() {
        let mut manager = manager_with_controls(vec![bool_control("KNOWN", 0x1200, 0x0001, 0)]);
        let (tx, _rx) = mpsc::unbounded_channel();

        manager
            .register_client("client-1".to_string(), tx, &[])
            .expect("client registration should succeed");

        let result = manager
            .update_client(
                "client-1",
                &["KNOWN".to_string(), "UNKNOWN".to_string()],
                &[],
            )
            .expect("subscription update should succeed");

        assert_eq!(result.subscribed, vec!["KNOWN".to_string()]);
        assert_eq!(result.rejected_unknown, vec!["UNKNOWN".to_string()]);
        assert!(!manager.is_subscribed("client-1", "UNKNOWN"));
    }

    #[test]
    fn max_subscribed_ids_is_enforced() {
        let controls: Vec<ControlDef> = (0..300)
            .map(|index| u16_control(&format!("CTRL_{:03}", index), 0x2000 + (index as u16 * 2)))
            .collect();

        let mut manager = manager_with_controls(controls);
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client-1".to_string(), tx, &[])
            .expect("client registration should succeed");

        let subscribe: Vec<String> = (0..300).map(|index| format!("CTRL_{:03}", index)).collect();

        let result = manager
            .update_client("client-1", &subscribe, &[])
            .expect("subscription update should succeed");

        assert_eq!(result.subscribed.len(), MAX_SUBSCRIBED_IDS);
        assert_eq!(result.rejected_limit.len(), 300 - MAX_SUBSCRIBED_IDS);
        assert_eq!(result.total_subscribed, MAX_SUBSCRIBED_IDS);
    }

    #[test]
    fn unsubscribe_removes_ids() {
        let controls = vec![
            bool_control("CTRL_A", 0x1200, 0x0001, 0),
            bool_control("CTRL_B", 0x1200, 0x0002, 1),
        ];
        let mut manager = manager_with_controls(controls);
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client-1".to_string(), tx, &[])
            .expect("client registration should succeed");

        manager
            .update_client(
                "client-1",
                &["CTRL_A".to_string(), "CTRL_B".to_string()],
                &[],
            )
            .expect("subscription update should succeed");

        let result = manager
            .update_client("client-1", &[], &["CTRL_A".to_string()])
            .expect("unsubscribe should succeed");

        assert_eq!(result.unsubscribed, vec!["CTRL_A".to_string()]);
        assert!(!manager.is_subscribed("client-1", "CTRL_A"));
        assert!(manager.is_subscribed("client-1", "CTRL_B"));
    }

    #[test]
    fn deltas_contain_only_subscribed_control_changes() {
        let controls = vec![
            bool_control("CTRL_A", 0x1200, 0x0001, 0),
            bool_control("CTRL_B", 0x1202, 0x0001, 0),
        ];
        let mut manager = manager_with_controls(controls);
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client-1".to_string(), tx, &["CTRL_A".to_string()])
            .expect("client registration should succeed");

        let mut engine = DeltaEngine::new(Box::new(DcsBiosParser::new()));
        engine.process_packet(&packet(0x1200, 1));
        engine.process_packet(&packet(0x1202, 1));

        let deltas = engine.collect_deltas(&mut manager, delta_meta());
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].payload.version, DELTA_SCHEMA_VERSION);
        assert_eq!(deltas[0].payload.ops.len(), 1);

        match &deltas[0].payload.ops[0] {
            DcsBiosDeltaOp::Upsert { id, value } => {
                assert_eq!(id, "CTRL_A");
                assert_eq!(value, &Value::Bool(true));
            }
            _ => panic!("expected upsert op"),
        }
    }

    #[test]
    fn delta_ops_match_upsert_and_remove_schema_shape() {
        let controls = vec![bool_control("CTRL_A", 0x1200, 0x0001, 0)];
        let mut manager = manager_with_controls(controls);
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client-1".to_string(), tx, &["CTRL_A".to_string()])
            .expect("client registration should succeed");

        let mut engine = DeltaEngine::new(Box::new(DcsBiosParser::new()));
        engine.process_packet(&packet(0x1200, 1));
        let deltas = engine.collect_deltas(&mut manager, delta_meta());
        assert_eq!(deltas.len(), 1);

        match &deltas[0].payload.ops[0] {
            DcsBiosDeltaOp::Upsert { id, value } => {
                assert_eq!(id, "CTRL_A");
                assert_eq!(value, &Value::Bool(true));
            }
            _ => panic!("expected upsert op"),
        }

        manager
            .update_client("client-1", &[], &["CTRL_A".to_string()])
            .expect("unsubscribe should succeed");

        let deltas = engine.collect_deltas(&mut manager, delta_meta());
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].payload.ops.len(), 1);
        assert_eq!(
            deltas[0].payload.ops[0],
            DcsBiosDeltaOp::Remove {
                id: "CTRL_A".to_string()
            }
        );
    }

    #[test]
    fn rapid_changes_coalesce_to_single_delta_payload() {
        let controls = vec![u16_control("CTRL_A", 0x1200)];
        let mut manager = manager_with_controls(controls);
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client-1".to_string(), tx, &["CTRL_A".to_string()])
            .expect("client registration should succeed");

        let mut engine = DeltaEngine::new(Box::new(DcsBiosParser::new()));
        let mut burst = packet(0x1200, 10);
        burst.extend(frame(0x1200, 20));
        burst.extend(frame(0x1200, 30));
        engine.process_packet(&burst);

        let deltas = engine.collect_deltas(&mut manager, delta_meta());
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].payload.ops.len(), 1);

        match &deltas[0].payload.ops[0] {
            DcsBiosDeltaOp::Upsert { id, value } => {
                assert_eq!(id, "CTRL_A");
                assert_eq!(value.as_u64(), Some(30));
            }
            _ => panic!("expected upsert op"),
        }
    }

    #[test]
    fn delta_payload_is_truncated_to_max_delta_bytes() {
        let original_ops: Vec<DcsBiosDeltaOp> = (0..1_024)
            .map(|index| DcsBiosDeltaOp::Upsert {
                id: format!("CTRL_{:04}", index),
                value: Value::String(format!("VALUE_{:04}", index)),
            })
            .collect();

        let mut payload = DcsBiosDeltaPayload {
            version: DELTA_SCHEMA_VERSION.to_string(),
            aircraft: "F-14B".to_string(),
            seq: 0,
            snapshot_seq: Some(1),
            epoch: 1,
            observed_at: Some("2026-02-15T00:00:00Z".to_string()),
            ops: original_ops.clone(),
            checksum: None,
            kind: None,
        };

        let oversized_before = serde_json::to_vec(&payload)
            .map(|bytes| bytes.len())
            .expect("payload should serialize");
        assert!(oversized_before > MAX_DELTA_BYTES);

        truncate_payload_to_max_bytes(&mut payload);

        let size_after = serde_json::to_vec(&payload)
            .map(|bytes| bytes.len())
            .expect("payload should serialize after truncation");

        assert!(size_after <= MAX_DELTA_BYTES);
        assert!(payload.ops.len() < original_ops.len());
        assert!(!payload.ops.is_empty());
    }

    #[test]
    fn catalog_constructor_populates_catalog() {
        let mut controls = HashMap::new();
        let ctrl = bool_control("PLT_GEAR_LEVER", 0x1200, 0x8000, 15);
        controls.insert(ctrl.identifier.clone(), ctrl);
        let mut manager = SubscriptionManager::from_catalog(
            "F-14B".to_string(),
            Box::new(DcsControlCatalog::new(controls)),
        );

        let (tx, _rx) = mpsc::unbounded_channel();
        let result = manager
            .register_client("c1".to_string(), tx, &["PLT_GEAR_LEVER".to_string()])
            .expect("register should succeed");
        assert!(result.rejected_unknown.is_empty());
        assert_eq!(result.subscribed, vec!["PLT_GEAR_LEVER".to_string()]);
    }

    #[test]
    fn duplicate_client_registration_returns_typed_error() {
        let mut manager = manager_with_controls(vec![bool_control("KNOWN", 0x1200, 0x0001, 0)]);
        let (tx_a, _rx_a) = mpsc::unbounded_channel();
        let (tx_b, _rx_b) = mpsc::unbounded_channel();

        manager
            .register_client("client-1".to_string(), tx_a, &[])
            .expect("first registration should succeed");

        let error = manager
            .register_client("client-1".to_string(), tx_b, &[])
            .expect_err("duplicate registration should fail");

        assert!(matches!(
            error,
            SubscriptionError::DuplicateClient(ref client_id) if client_id == "client-1"
        ));
    }

    fn string_control(id: &str, address: u16, max_length: u16) -> ControlDef {
        ControlDef {
            identifier: id.to_string(),
            category: String::new(),
            description: String::new(),
            outputs: vec![OutputDef::Str {
                address,
                max_length,
            }],
        }
    }

    #[test]
    fn delta_extracts_string_control_value() {
        let controls = vec![string_control("_ACFT_NAME", 0x0000, 24)];
        let mut manager = manager_with_controls(controls);
        let (tx, _rx) = mpsc::unbounded_channel();
        manager
            .register_client("client-1".to_string(), tx, &["_ACFT_NAME".to_string()])
            .expect("client registration should succeed");

        let mut engine = DeltaEngine::new(Box::new(DcsBiosParser::new()));
        // Write "F-14B" at address 0x0000
        let mut packet = vec![0x55, 0x55, 0x55, 0x55]; // sync
        packet.extend_from_slice(&0x0000u16.to_le_bytes()); // address
        packet.extend_from_slice(&5u16.to_le_bytes()); // length 5
        packet.extend_from_slice(b"F-14B"); // data
        engine.process_packet(&packet);

        let deltas = engine.collect_deltas(&mut manager, delta_meta());
        assert_eq!(deltas.len(), 1);
        match &deltas[0].payload.ops[0] {
            DcsBiosDeltaOp::Upsert { id, value } => {
                assert_eq!(id, "_ACFT_NAME");
                assert_eq!(value, &Value::String("F-14B".to_string()));
            }
            _ => panic!("expected upsert op for string control"),
        }
    }
}
