//! Passive local iOS audio observation; never grants media authority.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ObservationStatus {
    Starting,
    Current,
    Paused,
    Unavailable,
    Unsupported,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionObservation {
    NotRequested,
    ActiveRequested,
    Interrupted,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum EngineObservation {
    Uninitialized,
    Initialized,
    Retired,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, export_to = "../../../desktop/src/contracts/")]
pub struct AudioStatusSnapshot {
    pub sequence: u32,
    #[ts(inline)]
    pub status: ObservationStatus,
    pub observed_at_ms: Option<f64>,
    #[ts(inline)]
    pub session: Option<SessionObservation>,
    pub input_routes: Option<Vec<String>>,
    pub output_routes: Option<Vec<String>>,
    pub output_volume: Option<f32>,
    pub category: Option<String>,
    pub mode: Option<String>,
    #[ts(inline)]
    pub engine: Option<EngineObservation>,
    pub engine_running: Option<bool>,
    pub input_voice_processing: Option<bool>,
    pub output_voice_processing: Option<bool>,
    pub input_muted: Option<bool>,
    pub agc_enabled: Option<bool>,
}
impl AudioStatusSnapshot {
    fn empty(status: ObservationStatus) -> Self {
        Self {
            sequence: 0,
            status,
            observed_at_ms: None,
            session: None,
            input_routes: None,
            output_routes: None,
            output_volume: None,
            category: None,
            mode: None,
            engine: None,
            engine_running: None,
            input_voice_processing: None,
            output_voice_processing: None,
            input_muted: None,
            agc_enabled: None,
        }
    }
}

#[cfg(any(target_os = "ios", test))]
struct ObservationCache {
    source_sequence: u32,
    snapshot: AudioStatusSnapshot,
}
#[cfg(any(target_os = "ios", test))]
impl ObservationCache {
    fn new() -> Self {
        Self {
            source_sequence: 0,
            snapshot: AudioStatusSnapshot::empty(ObservationStatus::Starting),
        }
    }
    fn accept(&mut self, bytes: &[u8]) -> bool {
        let parsed = (bytes.len() <= 16_384)
            .then(|| serde_json::from_slice::<AudioStatusSnapshot>(bytes).ok())
            .flatten();
        let mut value = match parsed {
            Some(value) if valid(&value) => {
                if value.sequence <= self.source_sequence {
                    return false;
                }
                self.source_sequence = value.sequence;
                value
            }
            _ => AudioStatusSnapshot::empty(ObservationStatus::Unavailable),
        };
        if value.status != ObservationStatus::Current {
            value = AudioStatusSnapshot::empty(value.status);
        }
        let sequence = self.snapshot.sequence.saturating_add(1);
        if sequence == u32::MAX {
            value = AudioStatusSnapshot::empty(ObservationStatus::Unavailable);
        }
        value.sequence = sequence;
        self.snapshot = value;
        true
    }
}

#[cfg(any(target_os = "ios", test))]
fn valid(value: &AudioStatusSnapshot) -> bool {
    let strings = |items: &Option<Vec<String>>| {
        items.as_ref().is_none_or(|items| {
            items.len() <= 8 && items.iter().all(|s| !s.is_empty() && s.len() <= 128)
        })
    };
    value.sequence > 0
        && (value.status != ObservationStatus::Current
            || (value.observed_at_ms.is_some()
                && value.session.is_some()
                && value.engine.is_some()
                && value.input_routes.is_some()
                && value.output_routes.is_some()
                && value.category.is_some()
                && value.mode.is_some()))
        && value
            .observed_at_ms
            .is_none_or(|n| n.is_finite() && n >= 0.0)
        && value
            .output_volume
            .is_none_or(|n| n.is_finite() && (0.0..=1.0).contains(&n))
        && strings(&value.input_routes)
        && strings(&value.output_routes)
        && value
            .category
            .as_ref()
            .is_none_or(|s| !s.is_empty() && s.len() <= 128)
        && value
            .mode
            .as_ref()
            .is_none_or(|s| !s.is_empty() && s.len() <= 128)
        && (value.status != ObservationStatus::Current
            || value.engine == Some(EngineObservation::Initialized)
            || [
                value.engine_running,
                value.input_voice_processing,
                value.output_voice_processing,
                value.input_muted,
                value.agc_enabled,
            ]
            .iter()
            .all(Option::is_none))
}

#[cfg(target_os = "ios")]
static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();
#[cfg(target_os = "ios")]
extern "C" {
    fn kiki_audio_status_start();
    fn kiki_audio_status_stop();
}
#[cfg(target_os = "ios")]
pub fn install(app: &tauri::AppHandle) {
    use tauri::Manager;
    app.manage(parking_lot::Mutex::new(ObservationCache::new()));
    if APP.set(app.clone()).is_ok() {
        // SAFETY: APP retains the application for callbacks before observation
        // starts; Swift serializes observer lifecycle and retains no Rust pointer.
        unsafe {
            kiki_audio_status_start();
        }
    }
}
#[cfg(target_os = "ios")]
pub fn stop() {
    // SAFETY: Swift serializes and fences observer shutdown; this argument-free
    // call borrows no Rust state, and APP remains alive for in-flight callbacks.
    unsafe {
        kiki_audio_status_stop();
    }
}

/// Swift borrows this bounded JSON buffer only for the synchronous callback.
///
/// # Safety
/// A non-null pointer with a length at most 16 KiB must reference that many
/// readable bytes for this call. Swift owns the buffer; Rust never retains it.
#[cfg(target_os = "ios")]
#[no_mangle]
pub unsafe extern "C" fn kiki_ios_audio_status(bytes: *const u8, length: u32) {
    use tauri::{Emitter, Manager};
    let Some(app) = APP.get() else {
        return;
    };
    let data = if bytes.is_null() || length > 16_384 {
        &[][..]
    } else {
        // SAFETY: the caller guarantees readable bytes for this synchronous
        // callback; the checked, bounded slice is consumed without retention.
        unsafe { std::slice::from_raw_parts(bytes, length as usize) }
    };
    let cache = app.state::<parking_lot::Mutex<ObservationCache>>();
    let snapshot = {
        let mut cache = cache.lock();
        if !cache.accept(data) {
            return;
        }
        cache.snapshot.clone()
    };
    let _ = app.emit("audio-status-changed", snapshot);
}

#[tauri::command]
pub fn get_audio_status(app: tauri::AppHandle) -> AudioStatusSnapshot {
    #[cfg(target_os = "ios")]
    {
        use tauri::Manager;
        app.state::<parking_lot::Mutex<ObservationCache>>()
            .lock()
            .snapshot
            .clone()
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = app;
        AudioStatusSnapshot::empty(ObservationStatus::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn observation(sequence: u32) -> AudioStatusSnapshot {
        let mut value = AudioStatusSnapshot::empty(ObservationStatus::Current);
        value.sequence = sequence;
        value.observed_at_ms = Some(1000.0);
        value.session = Some(SessionObservation::NotRequested);
        value.engine = Some(EngineObservation::Uninitialized);
        value.input_routes = Some(vec![]);
        value.output_routes = Some(vec!["Speaker".into()]);
        value.category = Some("SoloAmbient".into());
        value.mode = Some("Default".into());
        value
    }
    #[test]
    fn accepts_current_metadata_and_rejects_stale_owner_work() {
        let mut cache = ObservationCache::new();
        assert!(cache.accept(&serde_json::to_vec(&observation(2)).unwrap()));
        assert_eq!(cache.snapshot.engine_running, None);
        assert_eq!(cache.snapshot.input_muted, None);
        assert!(!cache.accept(&serde_json::to_vec(&observation(1)).unwrap()));
        assert_eq!(cache.source_sequence, 2);
        let mut stale = observation(1);
        stale.status = ObservationStatus::Unavailable;
        assert!(!cache.accept(&serde_json::to_vec(&stale).unwrap()));
        assert_eq!(cache.snapshot.status, ObservationStatus::Current);
        cache.snapshot.sequence = u32::MAX - 1;
        assert!(cache.accept(&serde_json::to_vec(&observation(3)).unwrap()));
        assert_eq!(cache.snapshot.status, ObservationStatus::Unavailable);
    }
    #[test]
    fn invalid_metadata_is_unavailable_without_inventing_native_state() {
        let mut cache = ObservationCache::new();
        let mut invalid = observation(1);
        invalid.engine_running = Some(false); // No initialized engine: unknown, not false.
        assert!(cache.accept(&serde_json::to_vec(&invalid).unwrap()));
        assert_eq!(cache.snapshot.status, ObservationStatus::Unavailable);
        invalid.engine_running = None;
        invalid.output_volume = Some(1.5);
        assert!(cache.accept(&serde_json::to_vec(&invalid).unwrap()));
        assert_eq!(cache.snapshot.output_volume, None);
        assert!(cache.accept(&vec![b' '; 16_385]));
        assert_eq!(cache.snapshot.status, ObservationStatus::Unavailable);
    }
    #[test]
    fn invalid_or_paused_observations_clear_prior_truth() {
        let mut cache = ObservationCache::new();
        assert!(cache.accept(&serde_json::to_vec(&observation(1)).unwrap()));
        assert!(cache.accept(b"not json"));
        assert_eq!(cache.snapshot.status, ObservationStatus::Unavailable);
        assert_eq!(cache.snapshot.engine, None);
        let mut paused = observation(2);
        paused.status = ObservationStatus::Paused;
        paused.engine_running = Some(true);
        assert!(cache.accept(&serde_json::to_vec(&paused).unwrap()));
        assert_eq!(cache.snapshot.status, ObservationStatus::Paused);
        assert_eq!(cache.snapshot.engine_running, None);
        assert_eq!(cache.snapshot.observed_at_ms, None);
    }
}
