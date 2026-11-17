use super::wire::{AdminError, Limits};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::{Arc, Mutex, Weak},
};
use tokio::sync::Notify;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub target_id: String,
    pub instance_id: String,
    pub connection_id: String,
    pub subscription_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Projection {
    pub identity: Identity,
    pub domain: String,
    pub runtime_instance_id: Option<String>,
    pub revision: u32,
    pub state: serde_json::Map<String, Value>,
}
#[derive(Clone)]
struct Domain {
    runtime: Option<String>,
    revision: u32,
    state: serde_json::Map<String, Value>,
    available: bool,
}
struct State {
    domains: BTreeMap<String, Domain>,
    subscribers: Vec<Weak<Queue>>,
    retired: bool,
    retired_runtimes: HashSet<String>,
}
/// Snapshot capture and publication use this same serialized owner, never callback arrival order.
#[derive(Clone)]
pub struct ProjectionOwner(Arc<Mutex<State>>);
impl Default for ProjectionOwner {
    fn default() -> Self {
        Self::new()
    }
}
impl ProjectionOwner {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(State {
            domains: BTreeMap::new(),
            subscribers: Vec::new(),
            retired: false,
            retired_runtimes: HashSet::new(),
        })))
    }
    pub fn publish(
        &self,
        domain: &str,
        runtime: Option<String>,
        state: serde_json::Map<String, Value>,
    ) -> Result<u32, AdminError> {
        let mut owner = self.0.lock().map_err(|_| AdminError::Unavailable)?;
        if owner.retired
            || runtime
                .as_ref()
                .is_some_and(|r| owner.retired_runtimes.contains(r))
        {
            return Err(AdminError::Unavailable);
        }
        if owner
            .domains
            .get(domain)
            .is_some_and(|d| d.revision == u32::MAX)
        {
            owner.retired = true;
            for subscriber in owner.subscribers.iter().filter_map(Weak::upgrade) {
                subscriber.retire();
            }
            return Err(AdminError::Unavailable);
        }
        if !owner.domains.contains_key(domain) && owner.domains.len() >= 32 {
            return Err(AdminError::Overflow);
        }
        let revision = match owner.domains.get(domain) {
            Some(old) => old.revision + 1,
            None => 0,
        };
        let next = Domain {
            runtime,
            revision,
            state,
            available: true,
        };
        let probe = projection(
            domain,
            &next,
            &Identity {
                target_id: "target".into(),
                instance_id: "instance".into(),
                connection_id: "connection".into(),
                subscription_id: "subscription".into(),
            },
        );
        super::wire::validate(&json!({"type":"state_changed","projection":probe}), false)?;
        if serde_json::to_vec(&probe)
            .map_err(|_| AdminError::InvalidFrame)?
            .len()
            + 512
            > Limits::default().max_frame_bytes_including_lf
        {
            return Err(AdminError::Overflow);
        }
        if let Some(previous) = owner
            .domains
            .get(domain)
            .and_then(|d| d.runtime.clone())
            .filter(|r| Some(r) != next.runtime.as_ref())
        {
            // Bound epoch bookkeeping: exhaustion retires this owner instead of allowing forgotten callbacks.
            if !owner.retired_runtimes.contains(&previous) && owner.retired_runtimes.len() >= 256 {
                owner.retired = true;
                for subscriber in owner.subscribers.iter().filter_map(Weak::upgrade) {
                    subscriber.retire();
                }
                return Err(AdminError::Unavailable);
            }
            if owner.retired_runtimes.insert(previous.clone()) {
                // Retire the whole runtime epoch atomically, including domains not
                // subscribed by the publisher that first observed replacement.
                let retired: Vec<String> = owner
                    .domains
                    .iter_mut()
                    .filter_map(|(name, domain)| {
                        if domain.runtime.as_ref() == Some(&previous) {
                            domain.available = false;
                            Some(name.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                owner.subscribers.retain(|weak| {
                    if let Some(queue)=weak.upgrade() {
                        for name in &retired {queue.push(json!({"type":"invalidated","identity":queue.identity,"domain":name}));}
                        true
                    }else {false}
                });
            }
        }
        owner.domains.insert(domain.into(), next.clone());
        owner.subscribers.retain(|weak| {
            if let Some(queue) = weak.upgrade() {
                queue.push(json!({"type":"state_changed","projection":projection(domain, &next, &queue.identity)}));
                true
            } else { false }
        });
        Ok(revision)
    }
    /// Notifications with no comparable owner revision invalidate rather than replace state.
    pub fn invalidate(&self, domain: &str) -> Result<(), AdminError> {
        let mut owner = self.0.lock().map_err(|_| AdminError::Unavailable)?;
        owner.subscribers.retain(|weak| {
            if let Some(queue) = weak.upgrade() {
                queue.push(json!({"type":"invalidated","identity":queue.identity,"domain":domain}));
                true
            } else {
                false
            }
        });
        Ok(())
    }
    #[cfg(any(test, target_os = "macos", windows))]
    pub(crate) fn subscribe(&self, identity: Identity) -> Result<Arc<Queue>, AdminError> {
        let queue = Arc::new(Queue {
            identity,
            data: Mutex::new(QueueData {
                frames: VecDeque::new(),
                bytes: 0,
                closed: false,
            }),
            notify: Notify::new(),
        });
        let mut owner = self.0.lock().map_err(|_| AdminError::Unavailable)?;
        if owner.retired {
            return Err(AdminError::Unavailable);
        }
        owner.subscribers.push(Arc::downgrade(&queue));
        Ok(queue)
    }
    pub fn snapshot(
        &self,
        domains: &[String],
        identity: &Identity,
    ) -> Result<Vec<Projection>, AdminError> {
        let owner = self.0.lock().map_err(|_| AdminError::Unavailable)?;
        if owner.retired {
            return Err(AdminError::Unavailable);
        }
        domains
            .iter()
            .map(|name| {
                owner
                    .domains
                    .get(name)
                    .filter(|d| d.available)
                    .map(|d| projection(name, d, identity))
                    .ok_or(AdminError::Unavailable)
            })
            .collect()
    }
}
fn projection(name: &str, d: &Domain, identity: &Identity) -> Projection {
    Projection {
        identity: identity.clone(),
        domain: name.into(),
        runtime_instance_id: d.runtime.clone(),
        revision: d.revision,
        state: d.state.clone(),
    }
}
struct QueueData {
    frames: VecDeque<(Value, usize)>,
    bytes: usize,
    closed: bool,
}
pub(crate) struct Queue {
    identity: Identity,
    data: Mutex<QueueData>,
    notify: Notify,
}
impl Queue {
    fn retire(&self) {
        if let Ok(mut data) = self.data.lock() {
            data.closed = true;
            data.frames.clear();
            data.bytes = 0;
        }
        self.notify.notify_one();
    }
    fn push(&self, frame: Value) {
        let size = serde_json::to_vec(&frame).map_or(usize::MAX, |b| b.len() + 1);
        let limits = Limits::default();
        let Ok(mut data) = self.data.lock() else {
            self.notify.notify_one();
            return;
        };
        if data.closed {
            return;
        }
        if data.frames.len() >= limits.max_queued_frames
            || size > limits.max_queued_bytes.saturating_sub(data.bytes)
        {
            data.closed = true;
            data.frames.clear();
            data.bytes = 0;
        } else {
            data.bytes += size;
            data.frames.push_back((frame, size));
        }
        drop(data);
        self.notify.notify_one();
    }
    #[cfg(any(test, target_os = "macos", windows))]
    pub(crate) async fn next(&self) -> Result<Value, AdminError> {
        loop {
            let ready = self.notify.notified();
            {
                let mut data = self.data.lock().map_err(|_| AdminError::Unavailable)?;
                if data.closed {
                    return Err(AdminError::Overflow);
                }
                if let Some((frame, bytes)) = data.frames.pop_front() {
                    data.bytes -= bytes;
                    return Ok(frame);
                }
            }
            ready.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> Identity {
        Identity {
            target_id: "target".into(),
            instance_id: "instance".into(),
            connection_id: "connection".into(),
            subscription_id: "subscription".into(),
        }
    }
    #[tokio::test]
    async fn exhaustion_retires_owner_and_subscriptions_instead_of_wrapping() {
        let owner = ProjectionOwner::new();
        owner
            .publish("devices", None, serde_json::Map::new())
            .unwrap();
        let queue = owner.subscribe(identity()).unwrap();
        owner
            .0
            .lock()
            .unwrap()
            .domains
            .get_mut("devices")
            .unwrap()
            .revision = u32::MAX;
        assert!(matches!(
            owner.publish("devices", None, serde_json::Map::new()),
            Err(AdminError::Unavailable)
        ));
        assert!(queue.next().await.is_err());
        assert!(owner.snapshot(&["devices".into()], &identity()).is_err());
        assert!(owner.subscribe(identity()).is_err());
    }
}
