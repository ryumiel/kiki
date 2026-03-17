use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use tokio::sync::{mpsc, RwLock};
use tokio::task::JoinHandle;

use kiki_api::world_model::WorldModel;
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_dcs::transport::AgentEnvelope;

use super::CoreRuntime;

pub(super) fn capability_stream_enabled() -> bool {
    match std::env::var("CORE_ENABLE_CAPABILITY_STREAM") {
        Ok(value) => matches!(
            value.to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

fn compute_capability_digest(entries: &[CallabilityEntry]) -> String {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for entry in entries {
        entry.id.hash(&mut hasher);
        entry.callable.hash(&mut hasher);
        entry.blocked_reason.hash(&mut hasher);
        entry.cooldown_remaining_ms.hash(&mut hasher);
    }

    format!("{:016x}", hasher.finish())
}

pub(super) fn spawn_capability_stream_task(
    runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    response_tx: mpsc::Sender<String>,
    mut capability_request_rx: mpsc::Receiver<String>,
    capability_peer_supported: Arc<AtomicBool>,
) -> JoinHandle<()> {
    let capability_stream_enabled_for_session = capability_stream_enabled();

    tokio::spawn(async move {
        if !capability_stream_enabled_for_session {
            return;
        }

        let mut seq: u64 = 0;
        let mut last_digest = String::new();
        let mut last_entries: std::collections::HashMap<String, CallabilityEntry> =
            std::collections::HashMap::new();
        let mut force_snapshot = true;
        let mut ticker = tokio::time::interval(Duration::from_millis(500));

        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if !capability_peer_supported.load(Ordering::SeqCst) {
                        continue;
                    }

                    while capability_request_rx.try_recv().is_ok() {
                        force_snapshot = true;
                    }

                    let validation_ctx = {
                        let wm = world_model.read().await;
                        wm.validation_context()
                    };

                    let entries = {
                        let rt = runtime.read().await;
                        rt.resolve_capabilities(&validation_ctx, None)
                    };

                    let digest = compute_capability_digest(&entries);
                    if !force_snapshot && digest == last_digest {
                        continue;
                    }

                    if force_snapshot || last_digest.is_empty() {
                        seq = seq.saturating_add(1);
                        let envelope = AgentEnvelope::CapabilitySnapshot {
                            seq,
                            digest: digest.clone(),
                            entries: entries.clone(),
                        };
                        if let Ok(json) = serde_json::to_string(&envelope) {
                            let _ = response_tx.send(json).await;
                        }
                        last_entries = entries
                            .iter()
                            .cloned()
                            .map(|entry| (entry.id.clone(), entry))
                            .collect();
                        last_digest = digest;
                        force_snapshot = false;
                        continue;
                    }

                    let mut changed = Vec::new();
                    let current_map: std::collections::HashMap<String, CallabilityEntry> = entries
                        .iter()
                        .cloned()
                        .map(|entry| (entry.id.clone(), entry))
                        .collect();

                    for entry in &entries {
                        match last_entries.get(&entry.id) {
                            Some(previous) => {
                                if previous.callable != entry.callable
                                    || previous.blocked_reason != entry.blocked_reason
                                    || previous.cooldown_remaining_ms != entry.cooldown_remaining_ms
                                {
                                    changed.push(entry.clone());
                                }
                            }
                            None => changed.push(entry.clone()),
                        }
                    }

                    for removed in last_entries.keys() {
                        if !current_map.contains_key(removed) {
                            changed.push(CallabilityEntry {
                                id: removed.clone(),
                                kind: "comms".to_string(),
                                recipient_class: None,
                                routing_category: None,
                                callable: false,
                                blocked_reason: Some("INTENT_UNKNOWN".to_string()),
                                cooldown_remaining_ms: None,
                            });
                        }
                    }

                    if !changed.is_empty() {
                        seq = seq.saturating_add(1);
                        let envelope = AgentEnvelope::CapabilityDelta {
                            seq,
                            digest: digest.clone(),
                            changed,
                        };
                        if let Ok(json) = serde_json::to_string(&envelope) {
                            let _ = response_tx.send(json).await;
                        }
                    }

                    last_entries = current_map;
                    last_digest = digest;
                }
                else => break,
            }
        }
    })
}
