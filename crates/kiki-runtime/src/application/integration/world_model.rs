//! One coalescer per publication. Only the serialized relay owner advances it.
use super::{MissionRef, PublicationRef};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    time::{Duration, Instant},
};

const DCS_HZ: f64 = 10.0;
const MAX_VERSION: u64 = (1 << 53) - 1;
type Key = (String, Option<String>);
#[derive(Clone)]
struct Sample {
    value: Value,
    at: u64,
    proof: String,
}

pub(super) struct Publisher {
    revision: String,
    interval: Duration,
    last_delta: Option<Instant>,
    pending_delta: Option<u64>,
    version: u64,
    snapshot: bool,
    current: BTreeMap<Key, Sample>,
    sent: BTreeMap<Key, Sample>,
    breaks: BTreeSet<Key>,
    deleted: BTreeSet<Key>,
}

impl Publisher {
    pub(super) fn register(frame: &mut Value, mission: &MissionRef) -> io::Result<Self> {
        frame["world_model"] = json!({
          "mission":mission.mission,"generation":mission.generation.to_string(),"player":mission.player_revision.to_string(),
          "max_delta_hz":DCS_HZ,"fields":[{"name":"flight","children":[
            {"name":"altitude","kind":"number","unit":"ft","description":"Current altitude","targeted":false}
          ]}]
        });
        Self::new(
            frame["activity_definition"]["definition_revision"]
                .as_str()
                .ok_or(io::ErrorKind::InvalidData)?
                .into(),
            frame["world_model"]["max_delta_hz"].as_f64(),
        )
    }
    fn new(revision: String, hz: Option<f64>) -> io::Result<Self> {
        let hz = hz
            .filter(|n| n.is_finite() && *n > 0.)
            .ok_or(io::ErrorKind::InvalidData)?;
        let interval =
            Duration::try_from_secs_f64(1. / hz).map_err(|_| io::ErrorKind::InvalidData)?;
        if interval.is_zero() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            revision,
            interval,
            last_delta: None,
            pending_delta: None,
            version: 0,
            snapshot: true,
            current: BTreeMap::new(),
            sent: BTreeMap::new(),
            breaks: BTreeSet::new(),
            deleted: BTreeSet::new(),
        })
    }
    pub(super) fn resync(&mut self, r: &PublicationRef, m: &Value) {
        if m["provider_id"] == r.provider
            && m["publication_id"] == r.publication
            && m["definition_revision"] == self.revision
        {
            self.snapshot = true;
        }
    }
    pub(super) fn capture(&mut self, lua: Option<kiki_api::world_model::LuaSamples>) {
        let (value, at, proof) = match lua {
            Some(samples) => {
                let field = samples.altitude_ft;
                (
                    field.value,
                    field.observed_at_ms,
                    format!("lua:{}:{}", samples.source_generation, field.continuity),
                )
            }
            None => (None, 0, "lua:unavailable".into()),
        };
        self.altitude(value, at, proof);
    }

    fn altitude(&mut self, value: Option<f32>, at: u64, proof: String) {
        self.observe(
            ("flight.altitude".into(), None),
            Some((json!(value), at, proof)),
        );
    }
    fn observe(&mut self, key: Key, sample: Option<(Value, u64, String)>) {
        let Some((value, at, proof)) = sample else {
            self.current.remove(&key);
            self.deleted.insert(key);
            return;
        };
        if let Some(old) = self.current.get_mut(&key) {
            if old.value == value && old.proof == proof {
                old.at = at; // Keep fresh capture time locally for recovery snapshots.
                return;
            }
            if old.value.is_null() || value.is_null() || old.proof != proof {
                self.breaks.insert(key.clone());
            }
        }
        self.current.insert(key, Sample { value, at, proof });
    }
    // The socket may retain one encoded frame across many relay ticks.
    // Only its successful submission starts the next real-time interval.
    pub(super) fn submitted(&mut self, frame: &Value, now: Instant) {
        if frame["type"] == "world_delta"
            && frame["definition_revision"] == self.revision
            && self.pending_delta.is_some_and(|v| frame["version"] == v)
        {
            self.pending_delta = None;
            self.last_delta = Some(now);
        }
    }
    pub(super) fn flush(&mut self, r: &PublicationRef, now: Instant) -> io::Result<Option<Value>> {
        if self.pending_delta.is_some() {
            return Ok(None);
        }
        if !self.snapshot
            && self
                .last_delta
                .is_some_and(|last| now.duration_since(last) < self.interval)
        {
            return Ok(None);
        }
        let mut rows = Vec::new();
        for (key, s) in &self.current {
            let broken = self.breaks.contains(key) || self.deleted.contains(key);
            if !self.snapshot
                && !broken
                && self
                    .sent
                    .get(key)
                    .is_some_and(|prev| prev.value == s.value && prev.proof == s.proof)
            {
                continue;
            }
            rows.push(json!([key.0, key.1, s.value, s.at, s.proof, broken]));
        }
        if !self.snapshot && rows.is_empty() && self.deleted.is_empty() {
            return Ok(None);
        }
        if self.version >= MAX_VERSION {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut frame = json!({"provider_id":r.provider,"publication_id":r.publication,"definition_revision":self.revision,"version":self.version+1,"rows":rows});
        if self.snapshot {
            frame["type"] = json!("world_snapshot");
            frame["complete"] = json!(true);
            self.snapshot = false;
        } else {
            frame["type"] = json!("world_delta");
            frame["base"] = json!(self.version);
            frame["deleted"] = json!(self.deleted);
            self.pending_delta = Some(self.version + 1);
        }
        self.version += 1;
        self.sent.clone_from(&self.current);
        self.deleted.clear();
        self.breaks.clear();
        Ok(Some(frame))
    }
}

#[cfg(test)]
pub(super) fn replay(
    initial: &Value,
    send: &mut impl FnMut(Value),
    read: &mut impl FnMut() -> Value,
) {
    use std::sync::Arc;
    use tokio::sync::{broadcast, mpsc, RwLock};
    let (commands, mut requests) = mpsc::channel(4);
    let (overlay, mut feedback) = broadcast::channel(16);
    let mut model = kiki_api::world_model::WorldModel::default();
    model.context.active("mission", Some("seat"));
    model.producer_context_enabled = true;
    let mut runtime = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
    runtime.context_fence = Some(model.context.dispatch_fence.clone());
    let instance = model.context.lifecycle.core_instance_id.clone();
    let world = Arc::new(RwLock::new(model));
    let runtime = Arc::new(RwLock::new(runtime));
    let update = |altitude_ft_fallback| {
        let lua =
            kiki_dcs::dcs_lua::lua_payload_to_snapshot(&kiki_dcs::dcs_lua::TelemetryPayload {
                aircraft_type: Some("F-14B".into()),
                altitude_ft_fallback,
                ..Default::default()
            });
        world.try_write().unwrap().update_from_associated_lua(&lua);
    };
    update(Some(1200.));
    let mut relay = super::VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
    relay.negotiate_with_store(initial, || None);
    let conversation = initial["conversation_id"].as_str().unwrap();
    send(relay.refresh(conversation, || Some(1)).unwrap().unwrap());
    relay.receive(conversation, &read()).unwrap();
    let next = |relay: &mut super::VerifiedCoreRelay| {
        for _ in 0..6 {
            if let Some(frame) = relay.refresh(conversation, || None).unwrap() {
                if frame["type"] != "core_relay_observation_validity" {
                    return frame;
                }
            }
        }
        panic!("missing world frame")
    };
    send(next(&mut relay));
    update(None);
    let delta = next(&mut relay);
    send(delta.clone());
    relay.world_submitted(&delta);
    relay.receive(conversation, &read()).unwrap();
    update(Some(0.));
    send(next(&mut relay));
    assert!(requests.try_recv().is_err() && feedback.try_recv().is_err());
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reference() -> PublicationRef {
        PublicationRef {
            provider: "p".into(),
            publication: "a".into(),
        }
    }
    #[test]
    fn world_model_waits_for_socket_submission() {
        for hz in [10., 5.] {
            let mut p = Publisher::new("r".into(), Some(hz)).unwrap();
            let start = Instant::now();
            p.altitude(Some(1.), 0, "lua".into());
            assert_eq!(
                p.flush(&reference(), start).unwrap().unwrap()["type"],
                "world_snapshot"
            );
            p.altitude(Some(2.), 1, "lua".into());
            let queued = p.flush(&reference(), start).unwrap().unwrap();
            assert_eq!(queued["type"], "world_delta");
            p.altitude(None, 30, "lua".into());
            p.altitude(Some(2.), 90, "lua".into());
            let sent = start + Duration::from_millis(250);
            assert!(
                p.flush(&reference(), sent).unwrap().is_none(),
                "another Delta queued while blocked"
            );
            p.submitted(&queued, sent);
            let due = sent + p.interval;
            assert!(p
                .flush(&reference(), due - Duration::from_millis(1))
                .unwrap()
                .is_none());
            let trailing = p.flush(&reference(), due).unwrap().unwrap();
            assert_eq!(trailing["rows"][0][5], true);
            assert_eq!(trailing["rows"][0][3], 90);
            p.submitted(&trailing, due);
            assert!(p.flush(&reference(), due + p.interval).unwrap().is_none());
        }
    }

    #[test]
    fn world_model_rate_and_coalescing() {
        for hz in [
            None,
            Some(-1.),
            Some(0.),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            assert!(Publisher::new("r".into(), hz).is_err())
        }
        for (hz, due) in [(10., 100), (5., 200)] {
            let mut p = Publisher::new("r".into(), Some(hz)).unwrap();
            let start = Instant::now();
            let flush = |p: &mut Publisher, ms| {
                let now = start + Duration::from_millis(ms);
                let frame = p.flush(&reference(), now).unwrap();
                if let Some(f) = &frame {
                    p.submitted(f, now);
                }
                frame
            };
            let a = ("destination.name".into(), Some("A".into()));
            let b = ("destination.eta".into(), Some("B".into()));
            let sample = |v: Value, t| Some((v, t, "nav".into()));
            p.observe(a.clone(), sample(json!("Port"), 0));
            p.observe(b.clone(), sample(json!(4), 0));
            assert_eq!(flush(&mut p, 0).unwrap()["type"], "world_snapshot");
            p.altitude(Some(1.), 0, "lua".into());
            assert_eq!(flush(&mut p, 0).unwrap()["type"], "world_delta");
            p.observe(a.clone(), None);
            p.observe(b.clone(), sample(Value::Null, 20));
            for t in [20, 60, 90] {
                p.altitude(Some(t as f32), t, "lua".into());
                assert!(flush(&mut p, t).is_none());
            }
            p.observe(a, sample(json!("Port"), 90));
            p.observe(b, sample(json!(4), 90));
            assert!(flush(&mut p, due - 1).is_none());
            let f = flush(&mut p, due).unwrap();
            assert_eq!(f["deleted"], json!([["destination.name", "A"]]));
            assert_eq!(f["rows"].as_array().unwrap().len(), 3);
            assert_eq!(f["rows"][0][5], true);
            assert_eq!(f["rows"][1][5], true);
            assert_eq!(f["rows"][2][2], 90.);
            p.altitude(Some(90.), 200, "lua".into());
            assert!(flush(&mut p, 200).is_none());
            p.altitude(Some(350.), 350, "lua".into());
            assert_eq!(flush(&mut p, 350).is_some(), hz == 10.);
            if hz == 5. {
                assert!(flush(&mut p, 400).is_some())
            }
            for t in 401..=800 {
                p.altitude(Some(t as f32), t, "lua".into());
                assert_eq!(
                    flush(&mut p, t).is_some(),
                    if hz == 10. {
                        t % 100 == 50
                    } else {
                        t % 200 == 0
                    }
                );
            }
            assert_eq!(flush(&mut p, 1000).is_some(), hz == 10.);
            assert!(flush(&mut p, 1200).is_none());
        }
    }
}
