//! Short-lived observations shared by Integration and its protected Rio attachment.
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
#[cfg(windows)]
mod supervisor;
#[cfg(windows)]
pub use supervisor::start;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SCENE: Mutex<Scene> = Mutex::new(Scene {
    generation: 0,
    epoch: 0,
    seq: 0,
    tick: 0,
    objects: Vec::new(),
    history: Vec::new(),
});
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}
#[derive(Clone, Debug)]
struct Object {
    id: u32,
    class: u32,
    xyz: [f32; 3],
    distance: f32,
}
#[derive(Default)]
struct Scene {
    generation: u64,
    epoch: u32,
    seq: u64,
    tick: u64,
    objects: Vec<Object>,
    history: Vec<(u64, Object)>,
}
#[derive(Clone, Debug)]
pub struct Focus {
    generation: u64,
    epoch: u32,
    at: u64,
    object: Object,
}
const TTL: u64 = 450;
const LABELS: [&str; 80] = [
    "person",
    "bicycle",
    "car",
    "motorcycle",
    "airplane",
    "bus",
    "train",
    "truck",
    "boat",
    "traffic light",
    "fire hydrant",
    "stop sign",
    "parking meter",
    "bench",
    "bird",
    "cat",
    "dog",
    "horse",
    "sheep",
    "cow",
    "elephant",
    "bear",
    "zebra",
    "giraffe",
    "backpack",
    "umbrella",
    "handbag",
    "tie",
    "suitcase",
    "frisbee",
    "skis",
    "snowboard",
    "sports ball",
    "kite",
    "baseball bat",
    "baseball glove",
    "skateboard",
    "surfboard",
    "tennis racket",
    "bottle",
    "wine glass",
    "cup",
    "fork",
    "knife",
    "spoon",
    "bowl",
    "banana",
    "apple",
    "sandwich",
    "orange",
    "broccoli",
    "carrot",
    "hot dog",
    "pizza",
    "donut",
    "cake",
    "chair",
    "couch",
    "potted plant",
    "bed",
    "dining table",
    "toilet",
    "tv",
    "laptop",
    "mouse",
    "remote",
    "keyboard",
    "cell phone",
    "microwave",
    "oven",
    "toaster",
    "sink",
    "refrigerator",
    "book",
    "clock",
    "vase",
    "scissors",
    "teddy bear",
    "hair drier",
    "toothbrush",
];
fn fresh(now: u64, then: u64) -> bool {
    now.checked_sub(then).is_some_and(|age| age <= TTL)
}
#[cfg(windows)]
fn now() -> u64 {
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}
#[cfg(not(windows))]
fn now() -> u64 {
    0
}
fn live_scene() -> Option<std::sync::MutexGuard<'static, Scene>> {
    let s = SCENE.lock().ok()?;
    #[cfg(windows)]
    if !supervisor::current(s.epoch) {
        return None;
    }
    Some(s)
}
pub fn pin() -> Option<Focus> {
    live_scene()?.pin(now())
}
pub fn answer(focus: Option<&Focus>) -> Value {
    focus
        .and_then(|f| live_scene()?.answer(f, now()))
        .unwrap_or_else(|| json!({"state":"unavailable"}))
}
impl Scene {
    fn pin(&self, time: u64) -> Option<Focus> {
        if !fresh(time, self.tick) {
            return None;
        }
        let mut items = self
            .objects
            .iter()
            .filter(|o| o.distance <= 0.35)
            .collect::<Vec<_>>();
        items.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        let target = items.first()?;
        if items
            .get(1)
            .is_some_and(|o| o.distance - target.distance < 0.03)
        {
            return None;
        }
        Some(Focus {
            generation: self.generation,
            epoch: self.epoch,
            at: self.tick,
            object: (*target).clone(),
        })
    }
    fn answer(&self, f: &Focus, time: u64) -> Option<Value> {
        if self.generation != f.generation
            || f.epoch != self.epoch
            || time.checked_sub(f.at)? > 30000
        {
            return None;
        }
        let current = self
            .objects
            .iter()
            .find(|o| o.id == f.object.id && o.class == f.object.class)
            .filter(|_| fresh(time, self.tick));
        let (at, obj) = if let Some(o) = current {
            (self.tick, o)
        } else if let Some((t, o)) = self
            .history
            .iter()
            .rev()
            .find(|(t, o)| *t >= f.at && o.id == f.object.id && o.class == f.object.class)
        {
            (*t, o)
        } else {
            (f.at, &f.object)
        };
        let age = time.checked_sub(at)?;
        Some(json!({
            "state":if current.is_some(){"current"}else{"last_seen"},
            "object_id":obj.id,"label":LABELS.get(obj.class as usize)?,"coco_index":obj.class,
            "position_m":obj.xyz,"age_ms":age
        }))
    }
}
#[cfg(any(windows, test))]
mod wire {
    use super::*;
    pub const SIZE: usize = 491640;
    pub const RESPONSE: usize = 288;
    pub fn word(b: &[u8]) -> u32 {
        u32::from_le_bytes(b[..4].try_into().unwrap())
    }
    pub fn wide(b: &[u8]) -> u64 {
        u64::from_le_bytes(b[..8].try_into().unwrap())
    }
    pub fn valid(b: &[u8], time: u64) -> bool {
        b.len() == SIZE
            && &b[..4] == b"KSF1"
            && word(&b[4..]) != 0
            && wide(&b[8..]) != 0
            && (wide(&b[16..]) as i64) > 0
            && wide(&b[24..]) != 0
            && fresh(time, wide(&b[24..]))
    }
    impl Scene {
        pub fn reset(&mut self) {
            *self = Scene {
                generation: self.generation.wrapping_add(1),
                ..Default::default()
            }
        }
        pub fn apply(&mut self, b: &[u8], r: &[u8], time: u64) -> bool {
            if !valid(b, time)
                || r.len() != RESPONSE
                || &r[..4] != b"KSA1"
                || r[4..16] != b[4..16]
                || r[16..24] != b[24..32]
                || word(&r[28..]) != 0
            {
                return false;
            }
            let count = word(&r[24..]) as usize;
            let epoch = word(&r[4..]);
            let seq = wide(&r[8..]);
            if count > 8
                || r[32 + count * 32..].iter().any(|&x| x != 0)
                || epoch < self.epoch
                || (epoch == self.epoch && seq <= self.seq)
            {
                return false;
            }
            let mut objects = Vec::new();
            for item in r[32..].as_chunks::<32>().0.iter().take(count) {
                let id = word(item);
                let class = word(&item[4..]);
                let v: [f32; 6] = std::array::from_fn(|i| f32::from_bits(word(&item[8 + i * 4..])));
                if id == 0
                    || class >= 80
                    || objects.iter().any(|o: &Object| o.id == id)
                    || !v.iter().all(|x| x.is_finite())
                    || !(0.6..=1.).contains(&v[3])
                    || v[4] < 0.
                    || v[5] < 5.
                {
                    return false;
                }
                objects.push(Object {
                    id,
                    class,
                    xyz: [v[0], v[1], v[2]],
                    distance: v[4],
                });
            }
            self.epoch = epoch;
            self.seq = seq;
            self.tick = wide(&r[16..]);
            self.history.retain(|(t, prev)| {
                self.tick.saturating_sub(*t) <= 30000 && !objects.iter().any(|o| o.id == prev.id)
            });
            self.history
                .extend(objects.iter().cloned().map(|o| (self.tick, o)));
            if self.history.len() > 64 {
                self.history.drain(..self.history.len() - 64);
            }
            self.objects = objects;
            true
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pin_survives_turn_but_not_reset() {
        let mut s = Scene {
            tick: 200,
            objects: vec![Object {
                id: 1,
                class: 41,
                xyz: [0., 0., -1.],
                distance: 0.1,
            }],
            ..Default::default()
        };
        let f = s.pin(210).unwrap();
        s.objects[0].id = 2;
        assert_eq!(s.answer(&f, 220).unwrap()["state"], "last_seen");
        let mut moved = f.object.clone();
        moved.xyz[0] = 0.125;
        s.history.push((215, moved));
        let last = s.answer(&f, 220).unwrap();
        assert_eq!(last["age_ms"], 5);
        assert_eq!(last["position_m"][0], 0.125);
        s.objects.push(f.object.clone());
        assert!(s.pin(220).is_none());
        assert_eq!(s.answer(&f, 220).unwrap()["object_id"], 1);
        assert!(s.pin(700).is_none());
        s.reset();
        assert!(s.answer(&f, 800).is_none());
    }
    #[test]
    fn fixtures_and_response_fences() {
        use super::wire::*;
        let spec: Value =
            serde_json::from_str(include_str!("../../../contracts/spatial-v1.json")).unwrap();
        let mut b = vec![0; SIZE];
        b[..4].copy_from_slice(b"KSF1");
        for t in spec["fixtures"].as_array().unwrap() {
            for (i, key) in [
                (4, "epoch"),
                (8, "sequence"),
                (16, "display_time"),
                (24, "capture_ms"),
            ] {
                b[i..i + 8].copy_from_slice(&t[key].as_u64().unwrap().to_le_bytes());
            }
            assert_eq!(valid(&b, t["now_ms"].as_u64().unwrap()), t["accept"]);
        }
        b[4] = 1;
        let mut r = [0; RESPONSE];
        r[..4].copy_from_slice(b"KSA1");
        r[4..16].copy_from_slice(&b[4..16]);
        r[16..24].copy_from_slice(&b[24..32]);
        let mut s = Scene::default();
        assert!(s.apply(&b, &r, 1020));
        assert!(!s.apply(&b, &r, 1021));
        s.reset();
        r[4] = 2;
        assert!(!s.apply(&b, &r, 1021));
        r[4] = 1;
        r[24] = 9;
        assert!(!s.apply(&b, &r, 1021));
    }
}
