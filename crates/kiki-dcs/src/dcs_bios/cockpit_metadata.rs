//! Reviewed metadata projection. Raw catalog categories never establish systems.
use super::{reconstruction, ControlDef};
use kiki_core::cockpit_metadata::{
    CockpitCatalog, CockpitControl, CockpitSeat, Interpretation, MetadataProvenance,
};
use serde::Deserialize;
use std::{collections::HashMap, sync::Arc};

const REVIEWED: &str = include_str!("../../../../contracts/aircraft/f-14/cockpit-metadata.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedMap {
    version: u8,
    aircraft_id: String,
    controls: Vec<ReviewedControl>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedControl {
    id: String,
    output_index: usize,
    seat: CockpitSeat,
    systems: Vec<String>,
}

pub(super) fn build(
    aircraft: &str,
    controls: &HashMap<String, ControlDef>,
) -> Option<Arc<CockpitCatalog>> {
    if controls.is_empty() {
        return None;
    }
    let reviewed: ReviewedMap = serde_json::from_str(REVIEWED).expect("embedded reviewed metadata");
    if reviewed.version != 1 || aircraft != reviewed.aircraft_id {
        return None;
    }
    let mut definitions: Vec<_> = controls.values().collect();
    definitions.sort_by(|a, b| a.identifier.cmp(&b.identifier));
    let mut rows = Vec::new();
    let mut identity = format!(
        "{REVIEWED}\n{}",
        reconstruction::metadata_profile_fingerprint()
    );
    for control in definitions {
        // Debug includes every reduced loaded output field; this is a cache drift
        // identity, not a security hash or proof that a live source is qualified.
        identity.push_str(&format!("{control:?}"));
        for index in 0..control.outputs.len().max(1) {
            let output_index = (!control.outputs.is_empty()).then_some(index);
            let reviewed = output_index.and_then(|i| {
                reviewed
                    .controls
                    .iter()
                    .find(|r| r.id == control.identifier && r.output_index == i)
            });
            let mut row = CockpitControl {
                id: control.identifier.clone(),
                output_index,
                label: if control.description.is_empty() {
                    control.identifier.clone()
                } else {
                    control.description.clone()
                },
                seat: reviewed
                    .map(|r| r.seat.clone())
                    .unwrap_or(CockpitSeat::Shared),
                systems: reviewed.map(|r| r.systems.clone()).unwrap_or_default(),
                interpretation: Interpretation::None,
                unit: None,
                enum_labels: Vec::new(),
                provenance: MetadataProvenance::BiosDefinition,
            };
            if reviewed.is_some() {
                if let Some((interpretation, unit, labels)) = reconstruction::metadata_semantics(
                    &control.identifier,
                    index,
                    &control.outputs[index],
                ) {
                    row.interpretation = interpretation;
                    row.unit = unit;
                    row.enum_labels = labels;
                    row.provenance = MetadataProvenance::ReviewedReconstruction;
                }
            }
            rows.push(row);
        }
    }
    // Derived semantics (including enum labels) also participate in revision.
    identity.push_str(&serde_json::to_string(&rows).expect("metadata serialization"));
    let hash = identity
        .replace("\r\n", "\n")
        .bytes()
        .fold(14695981039346656037u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(1099511628211)
        });
    match CockpitCatalog::new(aircraft.into(), format!("cockpit-v1-{hash:016x}"), rows) {
        Ok(catalog) => Some(Arc::new(catalog)),
        Err(error) => {
            log::warn!("Cockpit metadata unavailable: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dcs_bios::{load_aircraft_controls, OutputDef};
    use kiki_core::cockpit_metadata::{CatalogError, CockpitCatalogPage};
    fn controls() -> HashMap<String, ControlDef> {
        let root = std::env::current_dir()
            .expect("test package directory")
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        load_aircraft_controls("F-14B", &root).unwrap()
    }
    fn all_rows(catalog: &CockpitCatalog) -> Vec<CockpitControl> {
        let mut page = catalog.page("F-14B", None, None);
        let mut rows = Vec::new();
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../contracts/cockpit-catalog.schema.json"
        ))
        .unwrap();
        let validator = jsonschema::JSONSchema::options().compile(&schema).unwrap();
        loop {
            assert!(validator.is_valid(&serde_json::to_value(&page).unwrap()));
            rows.extend(page.controls);
            let Some(cursor) = page.next_cursor else {
                break;
            };
            page = catalog.page("F-14B", Some(&page.profile_revision), Some(&cursor));
        }
        rows
    }
    #[test]
    fn cockpit_metadata_covers_reviewed_groups_and_exact_source_semantics() {
        let source = controls();
        let catalog = build("F-14B", &source).unwrap();
        let rows = all_rows(&catalog);
        let expected_count: usize = source.values().map(|c| c.outputs.len().max(1)).sum();
        assert_eq!(rows.len(), expected_count);
        let reviewed: ReviewedMap = serde_json::from_str(REVIEWED).unwrap();
        let keys: std::collections::HashSet<_> = reviewed
            .controls
            .iter()
            .map(|c| (&c.id, c.output_index))
            .collect();
        assert_eq!(keys.len(), reviewed.controls.len());
        for r in &reviewed.controls {
            let row = rows
                .iter()
                .find(|c| c.id == r.id && c.output_index == Some(r.output_index))
                .unwrap();
            assert_eq!(row.systems, r.systems);
            assert_eq!(row.seat, r.seat);
            assert_ne!(row.interpretation, Interpretation::None, "{}", r.id);
            assert_eq!(row.provenance, MetadataProvenance::ReviewedReconstruction);
        }
        let get = |id| rows.iter().find(|c| c.id == id).unwrap();
        assert_eq!(get("PLT_HYD_PRESS_COMB").unit.as_deref(), Some("psi"));
        assert_eq!(get("PLT_FUEL_AFT_L").unit.as_deref(), Some("lb"));
        assert_eq!(get("PLT_L_GEN_SW").enum_labels[2].label, "selected_NORM");
        assert_eq!(get("RIO_RADAR_VSL").enum_labels[1].label, "selected_OFF");
        assert_eq!(get("PLT_WARN_LGEN").interpretation, Interpretation::Boolean);
        assert!(rows
            .iter()
            .any(|c| c.systems.is_empty() && c.interpretation == Interpretation::None));
        assert!(build("F-14A-135-GR", &source).is_none());
        assert_eq!(
            catalog.page("wrong", None, None).error,
            Some(CatalogError::ProfileChanged)
        );
    }
    #[test]
    fn cockpit_metadata_preserves_extra_input_only_and_drifted_outputs() {
        let mut source = controls();
        let c = source.get_mut("PLT_L_GEN_SW").unwrap();
        c.outputs.push(c.outputs[0].clone());
        source.insert(
            "INPUT_ONLY".into(),
            ControlDef {
                identifier: "INPUT_ONLY".into(),
                category: "Electrical".into(),
                description: "Input only".into(),
                outputs: Vec::new(),
            },
        );
        let catalog = build("F-14B", &source).unwrap();
        let rows = all_rows(&catalog);
        let extra = rows
            .iter()
            .find(|r| r.id == "PLT_L_GEN_SW" && r.output_index == Some(1))
            .unwrap();
        assert_eq!(extra.interpretation, Interpretation::None);
        assert!(extra.systems.is_empty());
        let input = rows.iter().find(|r| r.id == "INPUT_ONLY").unwrap();
        assert_eq!(input.output_index, None);
        assert!(input.systems.is_empty());
        assert_eq!(input.interpretation, Interpretation::None);
        let original_revision = catalog.page("F-14B", None, None).profile_revision;
        if let OutputDef::Integer { mask, .. } =
            &mut source.get_mut("PLT_L_GEN_SW").unwrap().outputs[0]
        {
            *mask = 1;
        }
        let changed = build("F-14B", &source).unwrap();
        assert_ne!(
            changed.page("F-14B", None, None).profile_revision,
            original_revision
        );
        let changed_rows = all_rows(&changed);
        let row = changed_rows
            .iter()
            .find(|r| r.id == "PLT_L_GEN_SW" && r.output_index == Some(0))
            .unwrap();
        assert_eq!(row.interpretation, Interpretation::None);
        assert_eq!(row.unit, None);
        assert!(row.enum_labels.is_empty());
        let _: CockpitCatalogPage = serde_json::from_value(
            serde_json::to_value(changed.page("F-14B", None, None)).unwrap(),
        )
        .unwrap();
    }
}
