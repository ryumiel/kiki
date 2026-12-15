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
    pub(super) fn altitude(&mut self, altitude: Option<f32>, at: u64, validity: &Value) {
        let proof = format!(
            "lua:{}:{}",
            validity["dcs_lua"].as_str().unwrap_or("absent"),
            validity["flight_fields"].as_str().unwrap_or("absent")
        );
        self.observe(
            ("flight.altitude".into(), None),
            Some((json!(altitude), at, proof)),
        );
    }
    fn observe(&mut self, key: Key, sample: Option<(Value, u64, String)>) {
        let Some((value, at, proof)) = sample else {
            self.current.remove(&key);
            self.deleted.insert(key);
            return;
        };
        if let Some(old) = self.current.get(&key) {
            if old.value == value && old.proof == proof {
                return;
            }
            if old.value.is_null() || value.is_null() || old.proof != proof {
                self.breaks.insert(key.clone());
            }
        }
        self.current.insert(key, Sample { value, at, proof });
    }
    pub(super) fn flush(&mut self, r: &PublicationRef, now: Instant) -> io::Result<Option<Value>> {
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
            self.last_delta = Some(now);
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
    let update = |altitude_ft| {
        world
            .try_write()
            .unwrap()
            .update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                altitude_ft,
                ..Default::default()
            })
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
    send(next(&mut relay));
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
                p.flush(&reference(), start + Duration::from_millis(ms))
                    .unwrap()
            };
            let a = ("destination.name".into(), Some("A".into()));
            let b = ("destination.eta".into(), Some("B".into()));
            let sample = |v: Value, t| Some((v, t, "nav".into()));
            p.observe(a.clone(), sample(json!("Port"), 0));
            p.observe(b.clone(), sample(json!(4), 0));
            assert_eq!(flush(&mut p, 0).unwrap()["type"], "world_snapshot");
            p.altitude(Some(1.), 0, &Value::Null);
            assert_eq!(flush(&mut p, 0).unwrap()["type"], "world_delta");
            p.observe(a.clone(), None);
            p.observe(b.clone(), sample(Value::Null, 20));
            for t in [20, 60, 90] {
                p.altitude(Some(t as f32), t, &Value::Null);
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
            p.altitude(Some(90.), 200, &Value::Null);
            assert!(flush(&mut p, 200).is_none());
            p.altitude(Some(350.), 350, &Value::Null);
            assert_eq!(flush(&mut p, 350).is_some(), hz == 10.);
            if hz == 5. {
                assert!(flush(&mut p, 400).is_some())
            }
            for t in 401..=800 {
                p.altitude(Some(t as f32), t, &Value::Null);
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
