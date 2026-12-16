use kiki_core::mission_context::NoteObservation;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

use crate::application::integration::flight_note_store::{FlightNoteStore, NoteRecord};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Effect {
    Announce { alert_id: String, text: String },
    Discard { alert_id: String },
}

pub(super) const START_TIMER: &str = "start_mission_timer";
pub(super) const CANCEL_TIMER: &str = "cancel_mission_timer";
const REMEMBER: &str = "remember_flight_observation";
const RECALL: &str = "read_remembered_flight";
const SAVE: &str = "save_flight_note";
const LIST: &str = "list_flight_notes";
const LANDING: &str = "record_landing_note";

pub(super) struct Records {
    store: Option<FlightNoteStore>,
    sortie: Option<String>,
    remembered: Option<NoteRecord>,
    landing: Option<PendingLanding>,
    landing_notice: Option<Effect>,
    reminders: HashMap<String, String>,
}

struct PendingLanding {
    id: String,
    last_event: Option<String>,
    quiet: bool,
    text: String,
}

impl Records {
    pub(super) fn new(store: Option<FlightNoteStore>) -> Self {
        Self {
            store,
            sortie: None,
            remembered: None,
            landing: None,
            landing_notice: None,
            reminders: HashMap::new(),
        }
    }

    pub(super) fn reset(&mut self) {
        self.sortie = None;
        self.remembered = None;
        self.landing = None;
        self.landing_notice = None;
        self.reminders.clear();
    }

    pub(super) fn accepts(capability: &str) -> bool {
        matches!(capability, REMEMBER | RECALL | SAVE | LIST | LANDING)
    }

    pub(super) fn observe(&mut self, mission: &str, sample: &Value, room: bool) -> Option<Effect> {
        let current: NoteObservation =
            serde_json::from_value(sample["note_observation"].clone()).ok()?;
        if self.sortie.as_ref() != Some(&current.sortie_id) {
            self.sortie = Some(current.sortie_id.clone());
            self.remembered = None;
            self.landing = None;
            self.landing_notice = None;
        }
        if self.landing_notice.is_some() {
            return if room {
                self.landing_notice.take()
            } else {
                None
            };
        }
        let pending = self.landing.as_ref()?;
        let landing = current.landing.as_ref()?;
        if pending.last_event.as_ref() == Some(&landing.event_id) {
            return None;
        }
        let note = self.save_landing(mission, &current, pending)?;
        let quiet = pending.quiet;
        self.landing = None;
        if quiet {
            return None;
        }
        let mut text = match note.fuel_lb {
            Some(fuel) => format!("Landing recorded, fuel {fuel:.0} pounds."),
            None => "Landing recorded. Fuel is unavailable.".into(),
        };
        if let Some(offset) = note.fuel_offset_seconds.filter(|offset| *offset != 0.0) {
            text.push_str(&format!(" Fuel sample offset {offset:.1} seconds."));
        }
        let effect = Effect::Announce {
            alert_id: note.id,
            text,
        };
        if room {
            Some(effect)
        } else {
            self.landing_notice = Some(effect);
            None
        }
    }

    pub(super) fn invoke(
        &mut self,
        mission: &str,
        sample: &Value,
        name: &str,
        args: &Value,
    ) -> Value {
        let Some(args) = args.as_object() else {
            return json!({"result":"invalid"});
        };
        let valid_keys: &[&str] = match name {
            REMEMBER | RECALL => &[],
            SAVE => &["kind", "text", "quiet"],
            LIST => &["sortie", "offset"],
            LANDING => &["text", "quiet"],
            _ => return json!({"result":"invalid"}),
        };
        if args.keys().any(|key| !valid_keys.contains(&key.as_str())) {
            return json!({"result":"invalid"});
        }
        let text = match args.get("text") {
            None => "",
            Some(value) => match value.as_str() {
                Some(text) if text.chars().count() <= 1024 => text,
                _ => return json!({"result":"invalid"}),
            },
        };
        let quiet = match args.get("quiet").map(Value::as_bool) {
            None => false,
            Some(Some(quiet)) => quiet,
            Some(None) => return json!({"result":"invalid"}),
        };
        let current: Option<NoteObservation> =
            serde_json::from_value(sample["note_observation"].clone()).ok();
        if name == RECALL {
            let Some(note) = &self.remembered else {
                return json!({"result":"not_found"});
            };
            let mut result = json!({"result":"ok","note":note});
            if let Some(current) = current.filter(|current| current.sortie_id == note.sortie_id) {
                result["current"] = json!({"mission_seconds":current.elapsed_seconds,
                    "altitude_ft":current.altitude_ft,"altitude_reference":"barometric",
                    "fuel_lb":current.fuel_lb});
            }
            return result;
        }
        let Some(current) = current.filter(|current| !current.sortie_id.is_empty()) else {
            return json!({"result":"unavailable"});
        };
        let record = |kind: &str| NoteRecord {
            id: uuid::Uuid::new_v4().simple().to_string(),
            sortie_id: current.sortie_id.clone(),
            mission_id: mission.to_owned(),
            kind: kind.to_owned(),
            text: text.to_owned(),
            mission_seconds: current.elapsed_seconds,
            altitude_ft: current.altitude_ft,
            fuel_lb: current.fuel_lb,
            altitude_reference: "barometric".into(),
            ..NoteRecord::default()
        };
        let unavailable = json!({"result":"unavailable"});
        match name {
            REMEMBER => {
                if current.elapsed_seconds.is_none()
                    || (current.altitude_ft.is_none() && current.fuel_lb.is_none())
                {
                    return unavailable;
                }
                let note = record("observation");
                let result = json!({"result":"ok","note":note});
                self.remembered = Some(note);
                result
            }
            SAVE => {
                let Some(kind @ ("note" | "bookmark")) = args.get("kind").and_then(Value::as_str)
                else {
                    return json!({"result":"invalid"});
                };
                if current.elapsed_seconds.is_none() {
                    return json!({"result":"invalid"});
                }
                let note = record(kind);
                if self
                    .store
                    .as_ref()
                    .is_some_and(|store| store.save(note.clone()).is_ok())
                {
                    json!({"result":"ok","note":note,"quiet":quiet})
                } else {
                    unavailable
                }
            }
            LIST => {
                let Some(sortie @ ("current" | "previous")) =
                    args.get("sortie").and_then(Value::as_str)
                else {
                    return json!({"result":"invalid"});
                };
                match self
                    .store
                    .as_ref()
                    .and_then(|store| store.query(&current.sortie_id, sortie == "previous").ok())
                {
                    Some(notes) => note_page(sortie, notes, args.get("offset")),
                    None => unavailable,
                }
            }
            LANDING => {
                if !self
                    .store
                    .as_ref()
                    .is_some_and(FlightNoteStore::writer_active)
                {
                    return unavailable;
                }
                let Some(airborne) = current.airborne else {
                    return unavailable;
                };
                let pending = PendingLanding {
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    last_event: current
                        .landing
                        .as_ref()
                        .map(|landing| landing.event_id.clone()),
                    quiet,
                    text: text.to_owned(),
                };
                if !airborne && current.landing.is_some() {
                    return match self.save_landing(mission, &current, &pending) {
                        Some(note) => json!({"result":"ok","note":note,"quiet":quiet}),
                        None => unavailable,
                    };
                }
                if self.landing_notice.is_some() {
                    return unavailable;
                }
                self.landing = Some(pending);
                json!({"result":"pending","quiet":quiet})
            }
            _ => json!({"result":"invalid"}),
        }
    }

    fn save_landing(
        &self,
        mission: &str,
        current: &NoteObservation,
        pending: &PendingLanding,
    ) -> Option<NoteRecord> {
        let landing = current.landing.as_ref()?;
        let elapsed = landing
            .elapsed_seconds
            .filter(|elapsed| elapsed.is_finite())?;
        if landing.event_id.is_empty() || landing.fuel_lb.is_some_and(|fuel| !fuel.is_finite()) {
            return None;
        }
        let note = NoteRecord {
            id: pending.id.clone(),
            sortie_id: current.sortie_id.clone(),
            mission_id: mission.to_owned(),
            kind: "landing".into(),
            text: pending.text.clone(),
            landing_event_id: landing.event_id.clone(),
            landing_time_basis: landing.time_basis.clone(),
            mission_seconds: Some(elapsed),
            fuel_lb: landing.fuel_lb,
            fuel_offset_seconds: landing
                .fuel_sample_elapsed_seconds
                .map(|sample| sample - elapsed),
            ..NoteRecord::default()
        };
        self.store.as_ref()?.save(note.clone()).ok()?;
        Some(note)
    }

    pub(super) fn timer_result(
        &mut self,
        name: &str,
        args: &Value,
        output: &Value,
    ) -> Option<Effect> {
        let id = output["timer_id"].as_str()?;
        match name {
            START_TIMER => {
                let reminder = args["reminder"].as_str().unwrap_or_default().trim();
                self.reminders.insert(id.to_owned(), reminder.to_owned());
                None
            }
            CANCEL_TIMER if args["timer_id"] == id => {
                self.reminders.remove(id);
                Some(Effect::Discard {
                    alert_id: timer_notice_id(id),
                })
            }
            _ => None,
        }
    }

    pub(super) fn timer_elapsed(&mut self, id: &str) -> Option<Effect> {
        let reminder = self.reminders.remove(id)?;
        let text = if reminder.is_empty() {
            "Your mission timer is complete.".into()
        } else {
            format!("Your mission timer is complete. {reminder}")
        };
        Some(Effect::Announce {
            alert_id: timer_notice_id(id),
            text,
        })
    }
}

fn note_page(sortie: &str, notes: Vec<NoteRecord>, offset: Option<&Value>) -> Value {
    // Leave room for identifiers and the provider's JSON-string encoded result.
    const MAX_PAGE_BYTES: usize = 14 * 1024;
    let start = match offset {
        Some(value) => match value
            .as_u64()
            .and_then(|offset| usize::try_from(offset).ok())
        {
            Some(offset) if offset <= notes.len() => offset,
            _ => return json!({"result":"invalid"}),
        },
        None => 0,
    };
    let mut page = Vec::new();
    let mut bytes = 0;
    for (index, note) in notes.into_iter().enumerate().skip(start) {
        let note = json!(note);
        let encoded = note.to_string();
        let go_escaping: usize = encoded
            .chars()
            .map(|c| match c {
                '<' | '>' | '&' => 5,
                '\u{2028}' | '\u{2029}' => 3,
                _ => 0,
            })
            .sum();
        bytes += encoded.len() + go_escaping + 1;
        if bytes > MAX_PAGE_BYTES {
            return if page.is_empty() {
                json!({"result":"unavailable"})
            } else {
                json!({"result":"ok","sortie":sortie,"notes":page,"next_offset":index})
            };
        }
        page.push(note);
    }
    json!({"result":"ok","sortie":sortie,"notes":page})
}

pub(super) fn timer_notice_id(id: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(id.as_bytes()));
    digest[..32].to_owned()
}

pub(super) fn capabilities() -> Vec<Value> {
    let text = json!({"type":"string"});
    let quiet = json!({"type":"boolean"});
    [
        (REMEMBER, "Remember the current altitude and fuel as a temporary comparison point on explicit request.", json!({}), vec![]),
        (RECALL, "Read the flight observation remembered in this conversation.", json!({}), vec![]),
        (SAVE, "Keep a durable record for this sortie only on explicit request. Kind is note or bookmark. Set quiet only on request.", json!({"kind":{"type":"string"},"text":text,"quiet":quiet}), vec!["kind"]),
        (LIST, "List retained notes for the current or previous sortie. If the result has next_offset, pass it as offset to continue.", json!({"sortie":{"type":"string"},"offset":{"type":"integer"}}), vec!["sortie"]),
        (LANDING, "Keep the landing time and fuel for this sortie or wait for touchdown. Set quiet only on request.", json!({"text":text,"quiet":quiet}), vec![]),
    ].into_iter().map(|(name, description, properties, required)| {
        let mut tool = json!({"capability":{
            "id":name,"readOnly":false,"tool":{"type":"function","name":name,"description":description,
            "parameters":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}
        }});
        if name == LIST {
            tool["read_continuation"] = json!(true);
        }
        tool
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_trace_preserves_temporary_landing_and_sortie_behavior() {
        let temp = tempfile::tempdir().unwrap();
        let store = FlightNoteStore::new(temp.path().to_path_buf());
        let target = store.provision().unwrap();
        let payload = json!({
            "source":"4a8030405060708090a0b0c0d0e0f002","target":target,"epoch":1,
            "sorties":[],
        })
        .to_string();
        let file = temp.path().join("transfer.json");
        std::fs::write(
            &file,
            json!({
                "version":1,"sha256":format!("{:x}", Sha256::digest(payload.as_bytes())),
                "payload":payload,
            })
            .to_string(),
        )
        .unwrap();
        let receipt = store.import(&file).unwrap();
        store.activate(&receipt).unwrap();
        let mut records = Records::new(Some(store.clone()));
        let mut sample = json!({"note_observation":{
            "sortie_id":"synthetic-first","elapsed_seconds":120.5,"altitude_ft":137.5,
            "fuel_lb":123.5,"airborne":true,"landing":null,
        }});
        let mission = "synthetic";
        assert!(records.observe(mission, &sample, true).is_none());
        assert_eq!(
            records.invoke(mission, &sample, REMEMBER, &json!({}))["result"],
            "ok"
        );
        assert!(store.query("synthetic-first", false).unwrap().is_empty());
        assert_eq!(
            records.invoke(
                mission,
                &sample,
                SAVE,
                &json!({"kind":"bookmark","quiet":true})
            )["quiet"],
            true
        );
        assert_eq!(
            records.invoke(
                mission,
                &sample,
                LANDING,
                &json!({"text":"synthetic observation"})
            )["result"],
            "pending"
        );
        sample["note_observation"]["airborne"] = json!(false);
        sample["note_observation"]["landing"] = json!({
            "event_id":"event-1","elapsed_seconds":130.0,"time_basis":"first_post_wow_sample",
            "fuel_lb":99.0,"fuel_sample_elapsed_seconds":129.0,
        });
        assert!(records.observe(mission, &sample, false).is_none());
        assert_eq!(store.query("synthetic-first", false).unwrap().len(), 2);
        assert!(records.observe(mission, &sample, false).is_none());
        let Some(Effect::Announce { text, .. }) = records.observe(mission, &sample, true) else {
            panic!("missing pending landing receipt");
        };
        assert_eq!(
            text,
            "Landing recorded, fuel 99 pounds. Fuel sample offset -1.0 seconds."
        );
        assert!(records.observe(mission, &sample, true).is_none());
        let saved = store.query("synthetic-first", false).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[1].landing_event_id, "event-1");
        sample["note_observation"]["sortie_id"] = json!("synthetic-second");
        assert!(records.observe(mission, &sample, true).is_none());
        assert_eq!(
            records.invoke(mission, &sample, RECALL, &json!({}))["result"],
            "not_found"
        );
        let previous = records.invoke(mission, &sample, LIST, &json!({"sortie":"previous"}));
        assert_eq!(previous["notes"].as_array().unwrap().len(), 2);
    }
}
