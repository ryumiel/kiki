//! Bounded interpretation of one qualified cockpit observation. No control writes.
use crate::{
    cockpit_metadata::{CockpitCatalog, CockpitControl, Interpretation},
    gauges::{GaugeSnapshot, ReconstructedOutput},
    mission_context::QueryResult,
};
use serde_json::{json, Value};

pub const MAX_RESULT_BYTES: usize = 8192;

/// The caller validates the request and captures catalog, source and gauges under
/// its observation lock. Raw protocol values are deliberately never interpreted.
pub fn evaluate(
    result: &mut QueryResult,
    query: &Value,
    catalog: &CockpitCatalog,
    gauges: &GaugeSnapshot,
    source_live: bool,
) {
    evaluate_qualified(result, query, catalog, gauges, source_live, false);
}

/// Returns whether a bounded selected reading was retained solely past expiry.
pub fn evaluate_qualified(
    result: &mut QueryResult,
    query: &Value,
    catalog: &CockpitCatalog,
    gauges: &GaugeSnapshot,
    source_live: bool,
    probe_expired: bool,
) -> bool {
    let (aircraft, revision) = catalog.identity();
    if query["aircraft_id"] != aircraft || query["profile_revision"] != revision {
        result.error = Some("profile_changed".into());
        return false;
    }
    result.error = None;
    let selector = &query["select"];
    let search = selector["search"].as_str();
    let systems = selector["systems"].as_array();
    let explicit = selector["controls"].as_array();
    let needle = search.map(str::to_lowercase);
    let matches: Vec<_> = catalog
        .controls()
        .filter(|c| {
            if let Some(needle) = &needle {
                let seat = selector["seat"].as_str();
                let seat_matches = seat
                    .is_none_or(|s| serde_json::to_value(&c.seat).ok().as_ref() == Some(&json!(s)));
                seat_matches
                    && (c.id.to_lowercase().contains(needle)
                        || c.label.to_lowercase().contains(needle))
            } else if let Some(systems) = systems {
                c.systems.iter().any(|s| systems.contains(&json!(s)))
                    && c.interpretation != Interpretation::None
            } else {
                explicit.is_some_and(|keys| {
                    keys.iter().any(|key| {
                        key["id"] == c.id && key["output_index"] == json!(c.output_index)
                    })
                })
            }
        })
        .collect();
    let total = matches.len();
    result.status = if total == 0 { "no_match" } else { "ok" }.into();
    result.limitations = vec!["Cockpit observation for this turn only; selected settings do not establish system operation.".into()];
    result.limitations.push("Physical values are reconstructed cockpit indications and may include display/carry estimates, not independent measurements.".into());
    if search.is_some() {
        result.limitations.push("Select an exact control/output key before requesting readings; do not choose an ambiguous candidate.".into());
    } else if (!source_live && !probe_expired) || !qualified(gauges) {
        result.status = "unavailable".into();
        result.data = None;
        result.limitations.push(
            "Current cockpit indications are unavailable; earlier readings are historical.".into(),
        );
        return false;
    }
    let limit = if search.is_some() {
        8
    } else {
        // The common result contract caps readings, independently of the
        // request's allowance of up to 16 explicit selector keys.
        12
    };
    let mut readings = Vec::new();
    let mut candidates = Vec::new();
    for control in matches.iter().take(limit) {
        if search.is_some() {
            candidates.push(json!(control));
        } else {
            readings.push(reading(control, gauges, &mut result.limitations));
        }
    }
    // Unknown explicit keys must not silently disappear or acquire another key's reading.
    if explicit.is_some_and(|keys| keys.len() != total) {
        result.limitations.push("Some requested control/output keys are not in this profile; narrow to catalogued keys.".into());
        if total > 0 {
            result.status = "partial".into();
        }
    }
    result.omitted_count = total.saturating_sub(readings.len() + candidates.len()) as u64;
    result.data = Some(json!({"kind":"cockpit", "aircraft_id":aircraft,
        "profile_revision":revision,"readings":readings,"candidates":candidates}));
    // Reserve the narrowing message before checking the complete serialized envelope.
    result
        .limitations
        .push("Bounded view; narrow the system or select exact controls for omitted rows.".into());
    loop {
        if serde_json::to_vec(result).is_ok_and(|bytes| bytes.len() <= MAX_RESULT_BYTES) {
            break;
        }
        let data = result.data.as_mut().expect("cockpit data");
        let rows = data[if search.is_some() {
            "candidates"
        } else {
            "readings"
        }]
        .as_array_mut()
        .expect("rows");
        if rows.pop().is_none() {
            result.data = None;
            result.status = "unavailable".into();
            break;
        }
        result.omitted_count += 1;
    }
    if result.omitted_count > 0 {
        result.status = "partial".into();
    } else {
        result.limitations.pop();
    }
    let expired = probe_expired
        && search.is_none()
        && result.data.as_ref().is_some_and(|data| {
            data["readings"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| !row["value"].is_null()))
        });
    if probe_expired && search.is_none() {
        result.status = "unavailable".into();
        result.data = None;
        result.omitted_count = 0;
        result.limitations.truncate(2);
        result.limitations.push(
            "Current cockpit indications are unavailable; earlier readings are historical.".into(),
        );
    }
    expired
}

/// Identifies reportable outputs without including their changing values.
pub fn qualified_output_keys<'a>(
    catalog: &'a CockpitCatalog,
    gauges: &GaugeSnapshot,
) -> Vec<(&'a str, usize)> {
    if !qualified(gauges) || gauges.outputs.is_empty() {
        return Vec::new();
    }
    let mut outputs = std::collections::HashMap::new();
    for output in &gauges.outputs {
        outputs
            .entry((output.identifier.as_str(), output.output_index))
            .or_insert(output);
    }
    catalog
        .controls()
        .filter_map(|control| {
            let index = control.output_index?;
            let output = outputs.get(&(control.id.as_str(), index))?;
            reportable(control, output).then_some((control.id.as_str(), index))
        })
        .collect()
}

fn qualified(gauges: &GaugeSnapshot) -> bool {
    gauges.unavailable_reason.is_none()
        && gauges
            .source
            .as_ref()
            .is_some_and(|s| s.exporter_matches && s.aircraft_matches)
}

fn registered_estimate(output: &ReconstructedOutput) -> bool {
    matches!(
        (output.status.as_str(), output.role_status.as_str()),
        ("empirical-display-estimate", "empirical-registered")
            | ("source-model-display-estimate", "source-model-registered")
    )
}

// This is shared by projection and proof: raw protocol values never qualify.
fn reportable(control: &CockpitControl, output: &ReconstructedOutput) -> bool {
    if !(output.status.starts_with("source-derived-")
        && output.status != "source-derived-awaiting-live")
        && !registered_estimate(output)
    {
        return false;
    }
    match control.interpretation {
        Interpretation::Number => {
            output.units == control.unit && output.reading.is_some_and(f64::is_finite)
        }
        Interpretation::Boolean => matches!(
            output.categorical_state.as_deref(),
            Some("lamp_lit" | "lamp_unlit")
        ),
        Interpretation::Enum => output
            .categorical_state
            .as_ref()
            .is_some_and(|s| control.enum_labels.iter().any(|label| &label.label == s)),
        Interpretation::Text => output.categorical_state.is_some(),
        Interpretation::None => false,
    }
}

fn reading(
    control: &CockpitControl,
    gauges: &GaugeSnapshot,
    limitations: &mut Vec<String>,
) -> Value {
    let mut quality = "uninterpreted";
    let mut value = Value::Null;
    if control.output_index.is_none() {
        quality = "unavailable";
    } else if control.interpretation != Interpretation::None {
        quality = "unobserved";
        if let Some(output) = gauges
            .outputs
            .iter()
            .find(|o| o.identifier == control.id && Some(o.output_index) == control.output_index)
        {
            quality = "unavailable";
            if reportable(control, output) {
                value = match control.interpretation {
                    Interpretation::Number => json!(output.reading),
                    Interpretation::Boolean => {
                        json!(output.categorical_state.as_deref() == Some("lamp_lit"))
                    }
                    Interpretation::Enum | Interpretation::Text => json!(output.categorical_state),
                    Interpretation::None => Value::Null,
                };
                quality = "available";
                if registered_estimate(output) {
                    let qualification = "Registered display estimates use reviewed mappings; current display validity and physical accuracy are not established.";
                    if !limitations.iter().any(|item| item == qualification) {
                        limitations.push(qualification.into());
                    }
                }
            }
        }
    }
    json!({"id":control.id,"output_index":control.output_index,"label":control.label,
        "unit":control.unit,"value":value,"quality":quality})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cockpit_metadata::{CockpitSeat, MetadataProvenance},
        mission_context::MissionContextReducer,
    };

    fn control(id: &str, interpretation: Interpretation) -> CockpitControl {
        CockpitControl {
            id: id.into(),
            output_index: Some(0),
            label: format!("{id} indication"),
            seat: CockpitSeat::Pilot,
            systems: vec!["electrical".into()],
            interpretation,
            unit: None,
            enum_labels: vec![],
            provenance: MetadataProvenance::ReviewedReconstruction,
        }
    }
    fn gauges() -> GaugeSnapshot {
        serde_json::from_value(json!({"source":{"profile_fingerprint":"test","expected_aircraft":"F-14B","expected_dcs_version":"test","expected_sources":{},"observed_fingerprints":{},"exporter_matches":true,"aircraft_matches":true},"unavailable_reason":null,"outputs":[{
            "identifier":"LAMP","component_id":"test","output_index":0,"output_spec":{},"role":"lamp","role_status":"verified","raw":12345,"export_fraction":0.5,"draw_argument":0.5,"argument_number":1,"reading":null,"categorical_state":"lamp_lit","units":null,"status":"source-derived-categorical","reason":"test"
        }]})).unwrap()
    }
    fn result() -> QueryResult {
        QueryResult {
            version: 1,
            call_id: "call".into(),
            binding: MissionContextReducer::default().lifecycle.binding(),
            observation_id: "core:1".into(),
            status: "error".into(),
            error: Some("unsupported".into()),
            data: None,
            limitations: vec![],
            omitted_count: 0,
            next_cursor: None,
        }
    }
    fn run(
        rows: Vec<CockpitControl>,
        select: Value,
        gauges: &GaugeSnapshot,
        live: bool,
    ) -> QueryResult {
        let catalog = CockpitCatalog::new("F-14B".into(), "profile".into(), rows).unwrap();
        let mut result = result();
        evaluate(
            &mut result,
            &json!({"kind":"cockpit","aircraft_id":"F-14B","profile_revision":"profile","select":select}),
            &catalog,
            gauges,
            live,
        );
        result
    }
    #[test]
    fn search_is_stable_bounded_and_never_selects_a_reading() {
        let rows = (0..20)
            .rev()
            .map(|i| control(&format!("LAMP_{i:02}"), Interpretation::Boolean))
            .collect();
        let r = run(rows, json!({"search":"lamp","seat":null}), &gauges(), false);
        let data = r.data.unwrap();
        assert_eq!(r.status, "partial");
        assert_eq!(r.omitted_count, 12);
        assert_eq!(data["candidates"].as_array().unwrap().len(), 8);
        assert_eq!(data["candidates"][0]["id"], "LAMP_00");
        assert_eq!(data["readings"], json!([]));
    }
    #[test]
    fn reviewed_lamp_is_boolean_but_raw_numbers_are_never_interpreted() {
        let mut g = gauges();
        let rows = vec![
            control("LAMP", Interpretation::Boolean),
            control("RAW", Interpretation::None),
            control("MISSING", Interpretation::Number),
        ];
        let select = json!({"controls":[{"id":"LAMP","output_index":0},{"id":"RAW","output_index":0},{"id":"MISSING","output_index":0}]});
        let r = run(rows.clone(), select.clone(), &g, true);
        let data = r.data.unwrap();
        let readings = data["readings"].as_array().unwrap();
        assert_eq!(readings[0]["value"], true);
        assert_eq!(readings[0]["quality"], "available");
        assert_eq!(readings[1]["quality"], "unobserved");
        assert!(readings[1]["value"].is_null());
        assert_eq!(readings[2]["quality"], "uninterpreted");
        assert!(readings[2]["value"].is_null());
        g.outputs[0].categorical_state = None;
        let r = run(rows, select, &g, true);
        assert!(r.data.unwrap()["readings"][0]["value"].is_null());
    }
    #[test]
    fn registered_rpm_estimates_are_available_with_limits_but_unqualified_values_are_not() {
        let mut rpm = control("PLT_ENGINE_RPM_L", Interpretation::Number);
        rpm.unit = Some("percent RPM indicated".into());
        let select = json!({"controls":[{"id":"PLT_ENGINE_RPM_L","output_index":0}]});
        let mut g = gauges();
        let output = &mut g.outputs[0];
        output.identifier = rpm.id.clone();
        output.reading = Some(82.0);
        output.units = rpm.unit.clone();
        output.categorical_state = Some("test_context_unknown".into());
        for (status, role) in [
            ("empirical-display-estimate", "empirical-registered"),
            ("source-model-display-estimate", "source-model-registered"),
        ] {
            g.outputs[0].status = status.into();
            g.outputs[0].role_status = role.into();
            let r = run(vec![rpm.clone()], select.clone(), &g, true);
            let owner: Value =
                serde_json::from_str(include_str!("../../../contracts/context.schema.json"))
                    .unwrap();
            let schema = json!({"$schema":owner["$schema"],"$defs":owner["$defs"],"$ref":"#/$defs/queryResult"});
            let validator = jsonschema::JSONSchema::options()
                .with_document(
                    "urn:kiki:cockpit-catalog:v1".into(),
                    serde_json::from_str(include_str!(
                        "../../../contracts/cockpit-catalog.schema.json"
                    ))
                    .unwrap(),
                )
                .compile(&schema)
                .unwrap();
            assert!(validator.is_valid(&serde_json::to_value(&r).unwrap()));
            assert!(r.limitations.iter().any(|s| s.contains("display validity")));
            let reading = &r.data.unwrap()["readings"][0];
            assert_eq!(reading["value"], 82.0);
            assert_eq!(reading["quality"], "available");
        }
        for (status, role) in [
            ("empirical-display-estimate", "unverified"),
            ("source-model-display-estimate", "unverified"),
            ("extrapolated-display-estimate", "empirical-registered"),
            ("source-derived-awaiting-live", "verified"),
            ("unavailable", "empirical-registered"),
        ] {
            g.outputs[0].status = status.into();
            g.outputs[0].role_status = role.into();
            let r = run(vec![rpm.clone()], select.clone(), &g, true);
            let reading = &r.data.unwrap()["readings"][0];
            assert!(reading["value"].is_null(), "{status}/{role}");
            assert_eq!(reading["quality"], "unavailable");
        }
        g.outputs[0].status = "empirical-display-estimate".into();
        g.outputs[0].role_status = "empirical-registered".into();
        g.outputs[0].units = Some("raw".into());
        assert!(run(vec![rpm.clone()], select.clone(), &g, true)
            .data
            .unwrap()["readings"][0]["value"]
            .is_null());
        g.outputs[0].units = rpm.unit.clone();
        g.outputs[0].reading = Some(f64::NAN);
        assert!(run(vec![rpm], select, &g, true).data.unwrap()["readings"][0]["value"].is_null());
    }
    #[test]
    fn proof_uses_same_first_duplicate_output_as_projection() {
        let catalog = CockpitCatalog::new(
            "F-14B".into(),
            "profile".into(),
            vec![control("LAMP", Interpretation::Boolean)],
        )
        .unwrap();
        let mut gauges = gauges();
        let valid = gauges.outputs[0].clone();
        gauges.outputs[0].categorical_state = None;
        gauges.outputs.push(valid);
        assert!(qualified_output_keys(&catalog, &gauges).is_empty());
        assert!(
            reading(catalog.controls().next().unwrap(), &gauges, &mut Vec::new())["value"]
                .is_null()
        );
        gauges.outputs.swap(0, 1);
        assert_eq!(qualified_output_keys(&catalog, &gauges), vec![("LAMP", 0)]);
        assert_eq!(
            reading(catalog.controls().next().unwrap(), &gauges, &mut Vec::new())["value"],
            true
        );
    }

    #[test]
    fn expiry_requires_a_selected_bounded_interpreted_reading() {
        let probe = |rows: Vec<CockpitControl>, select: Value, gauges: &GaugeSnapshot| {
            let catalog =
                CockpitCatalog::new("F-14B".into(), "profile".into(), rows.clone()).unwrap();
            let mut page = result();
            let expired = evaluate_qualified(
                &mut page,
                &json!({"kind":"cockpit","aircraft_id":"F-14B","profile_revision":"profile","select":select}),
                &catalog,
                gauges,
                false,
                true,
            );
            let mut original = run(rows, select, gauges, false);
            original.binding = page.binding.clone();
            assert_eq!(
                serde_json::to_value(page).unwrap(),
                serde_json::to_value(original).unwrap()
            );
            expired
        };
        assert!(probe(
            vec![control("LAMP", Interpretation::Boolean)],
            json!({"systems":["electrical"]}),
            &gauges()
        ));
        assert!(!probe(
            vec![control("OTHER", Interpretation::Boolean)],
            json!({"systems":["electrical"]}),
            &gauges()
        ));
        let mut raw = gauges();
        raw.outputs[0].categorical_state = None;
        assert!(!probe(
            vec![control("LAMP", Interpretation::Boolean)],
            json!({"systems":["electrical"]}),
            &raw
        ));
        let mut rows: Vec<_> = (0..12)
            .map(|i| control(&format!("A_{i:02}"), Interpretation::Boolean))
            .collect();
        rows.push(control("LAMP", Interpretation::Boolean));
        assert!(!probe(rows, json!({"systems":["electrical"]}), &gauges()));
    }

    #[test]
    fn system_and_byte_limits_keep_whole_rows_with_omissions() {
        let rows = (0..20)
            .map(|i| control(&format!("LAMP_{i:02}"), Interpretation::Boolean))
            .collect();
        let r = run(rows, json!({"systems":["electrical"]}), &gauges(), true);
        assert_eq!(r.omitted_count, 8);
        assert_eq!(r.data.unwrap()["readings"].as_array().unwrap().len(), 12);
        let rows = (0..16)
            .map(|i| {
                let mut c = control(&format!("LAMP_{i:02}"), Interpretation::Boolean);
                c.label = "🛩".repeat(1000);
                c
            })
            .collect();
        let r = run(
            rows,
            json!({"search":"LAMP","seat":"pilot"}),
            &gauges(),
            true,
        );
        assert!(serde_json::to_vec(&r).unwrap().len() <= MAX_RESULT_BYTES);
        assert!(r.omitted_count > 8);
        assert_eq!(r.status, "partial");
    }
    #[test]
    fn unavailable_source_and_profile_mismatch_withdraw_values() {
        let c = control("LAMP", Interpretation::Boolean);
        let r = run(
            vec![c.clone()],
            json!({"systems":["electrical"]}),
            &gauges(),
            false,
        );
        assert_eq!(r.status, "unavailable");
        assert!(r.data.is_none());
        let catalog = CockpitCatalog::new("F-14B".into(), "profile".into(), vec![c]).unwrap();
        for (a, p) in [("F-14A", "profile"), ("F-14B", "old")] {
            let mut r = result();
            evaluate(
                &mut r,
                &json!({"aircraft_id":a,"profile_revision":p}),
                &catalog,
                &gauges(),
                true,
            );
            assert_eq!(r.error.as_deref(), Some("profile_changed"));
            assert!(r.data.is_none());
        }
    }
    #[test]
    fn explicit_thirteen_to_sixteen_keys_keep_a_schema_valid_bounded_result() {
        let owner: Value =
            serde_json::from_str(include_str!("../../../contracts/context.schema.json")).unwrap();
        let schema =
            json!({"$schema":owner["$schema"],"$defs":owner["$defs"],"$ref":"#/$defs/queryResult"});
        let validator = jsonschema::JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".into(),
                serde_json::from_str(include_str!(
                    "../../../contracts/cockpit-catalog.schema.json"
                ))
                .unwrap(),
            )
            .compile(&schema)
            .unwrap();
        for count in 13..=16 {
            let rows = (0..count)
                .map(|i| control(&format!("LAMP_{i:02}"), Interpretation::Boolean))
                .collect();
            let keys: Vec<_> = (0..count)
                .map(|i| json!({"id":format!("LAMP_{i:02}"),"output_index":0}))
                .collect();
            let r = run(rows, json!({"controls":keys}), &gauges(), true);
            assert_eq!(r.status, "partial");
            assert_eq!(r.omitted_count, count - 12);
            assert_eq!(
                r.data.as_ref().unwrap()["readings"]
                    .as_array()
                    .unwrap()
                    .len(),
                12
            );
            assert!(validator.is_valid(&serde_json::to_value(&r).unwrap()));
            assert!(serde_json::to_vec(&r).unwrap().len() <= MAX_RESULT_BYTES);
        }
    }

    #[test]
    fn input_only_and_no_match_are_explicit() {
        let mut c = control("INPUT", Interpretation::None);
        c.output_index = None;
        let r = run(
            vec![c.clone()],
            json!({"controls":[{"id":"INPUT","output_index":null}]}),
            &gauges(),
            true,
        );
        assert_eq!(r.data.unwrap()["readings"][0]["quality"], "unavailable");
        let r = run(
            vec![c],
            json!({"search":"absent","seat":null}),
            &gauges(),
            true,
        );
        assert_eq!(r.status, "no_match");
        assert_eq!(r.data.unwrap()["candidates"], json!([]));
    }
}
