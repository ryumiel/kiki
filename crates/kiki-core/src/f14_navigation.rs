//! Player-group mission plan observations for legacy F-14 navigation slots.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct F14MissionPlan {
    pub source: String,
    pub available: bool,
    pub slots: Vec<F14PlanSlot>,
    pub unknown_slots: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed_beacons: Vec<F14FixedBeacon>,
}

/// Fixed stations from the current terrain's TACAN/VORTAC catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct F14FixedBeacon {
    pub channel: u16,
    pub band: String,
    pub identifier: String,
    pub latitude_deg: f64,
    pub longitude_deg: f64,
    pub antenna_elevation_m: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct F14PlanSlot {
    pub slot: String,
    pub latitude_deg: f64,
    pub longitude_deg: f64,
    #[serde(default)]
    pub planned_altitude_m: Option<f64>,
    pub provenance: F14PlanProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum F14PlanProvenance {
    Route {
        index: u32,
        point_type: String,
        #[serde(default)]
        alt_type: Option<String>,
    },
    RouteCandidate {
        index: u32,
        point_type: String,
        #[serde(default)]
        alt_type: Option<String>,
    },
    Named {
        text_comment: String,
    },
}

impl F14MissionPlan {
    pub fn decode(mut value: serde_json::Value) -> Option<Self> {
        for row in value.get_mut("slots")?.as_array_mut()? {
            let provenance = row.get_mut("provenance")?;
            if let Some(index) = provenance.get_mut("index") {
                let number = index.as_f64()?;
                if !(1.0..=f64::from(u32::MAX)).contains(&number) || number.fract() != 0.0 {
                    return None;
                }
                *index = (number as u64).into();
            }
        }
        if let Some(beacons) = value.get_mut("fixed_beacons") {
            for station in beacons.as_array_mut()? {
                let channel = station.get_mut("channel")?;
                let n = channel.as_f64()?;
                if !(1.0..=126.0).contains(&n) || n.fract() != 0.0 {
                    return None;
                }
                *channel = (n as u64).into();
            }
        }
        let plan: Self = serde_json::from_value(value).ok()?;
        plan.valid().then_some(plan)
    }

    pub fn valid(&self) -> bool {
        if self.source != "f14_mission_plan"
            || self.fixed_beacons.len() > 128
            || !self.fixed_beacons.iter().all(|station| {
                (1..=126).contains(&station.channel)
                    && matches!(station.band.as_str(), "X" | "Y")
                    && (1..=12).contains(&station.identifier.len())
                    && station
                        .identifier
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric())
                    && (-90.0..=90.0).contains(&station.latitude_deg)
                    && (-180.0..=180.0).contains(&station.longitude_deg)
                    && station.antenna_elevation_m.is_none_or(f64::is_finite)
            })
            || (!self.available && !self.fixed_beacons.is_empty())
            || self.slots.len() > 9
            || self.unknown_slots.len() > 9
            || (!self.available && (!self.slots.is_empty() || !self.unknown_slots.is_empty()))
        {
            return false;
        }
        let mut seen = HashSet::new();
        self.unknown_slots.iter().all(|slot| {
            matches!(
                slot.as_str(),
                "WAY PT 1" | "WAY PT 2" | "WAY PT 3" | "FP" | "IP" | "DP" | "HA" | "ST" | "HB"
            ) && seen.insert(slot)
        }) && self.slots.iter().all(|row| {
            if !seen.insert(&row.slot)
                || !row.latitude_deg.is_finite()
                || !(-90.0..=90.0).contains(&row.latitude_deg)
                || !row.longitude_deg.is_finite()
                || !(-180.0..=180.0).contains(&row.longitude_deg)
                || row.planned_altitude_m.is_some_and(|alt| !alt.is_finite())
            {
                return false;
            }
            match &row.provenance {
                F14PlanProvenance::Route {
                    index,
                    point_type,
                    alt_type,
                } => {
                    matches!(row.slot.as_str(), "WAY PT 1" | "WAY PT 2" | "WAY PT 3")
                        && *index > 0
                        && !point_type.is_empty()
                        && point_type.len() <= 128
                        && alt_type
                            .as_ref()
                            .is_none_or(|value| matches!(value.as_str(), "BARO" | "RADIO"))
                }
                F14PlanProvenance::RouteCandidate {
                    index,
                    point_type,
                    alt_type,
                } => {
                    row.slot == "HB"
                        && *index > 0
                        && !point_type.is_empty()
                        && point_type.len() <= 128
                        && alt_type
                            .as_ref()
                            .is_none_or(|value| matches!(value.as_str(), "BARO" | "RADIO"))
                }
                F14PlanProvenance::Named { text_comment } => {
                    matches!(row.slot.as_str(), "FP" | "IP" | "DP" | "HA" | "ST")
                        && text_comment == &row.slot
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plan_rejects_duplicate_and_ambiguous_or_out_of_bounds_entries() {
        let mut plan = json!({"source":"f14_mission_plan", "available":true,
            "unknown_slots":["HB"], "slots":[{"slot":"WAY PT 1", "latitude_deg":41.0,
            "longitude_deg":40.0, "provenance":{"kind":"route","index":2.0,"point_type":"Turning Point"}}]});
        assert!(F14MissionPlan::decode(plan.clone()).is_some());
        plan["unknown_slots"] = json!(["WAY PT 1"]);
        assert!(F14MissionPlan::decode(plan.clone()).is_none());
        plan["unknown_slots"] = json!([]);
        plan["slots"][0]["latitude_deg"] = json!(91.0);
        assert!(F14MissionPlan::decode(plan.clone()).is_none());
        plan["slots"][0]["latitude_deg"] = json!(41.0);
        plan["available"] = json!(false);
        assert!(F14MissionPlan::decode(plan).is_none());
        assert!(F14MissionPlan::decode(
            json!({"source":"f14_mission_plan","available":true,"slots":[],"unknown_slots":[]})
        )
        .is_some());
    }
}
