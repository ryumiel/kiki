//! Fixed reference normalization and horizontal great-circle geometry.
//!
//! Wire authority is `contracts/context.schema.json` and the reference publication
//! definition in `contracts/dcs-producer.schema.json`. No native API is called here.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::context_v2::OwnshipPosition;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    OwnshipRoute,
    OwnCoalitionBullseye,
    TerrainAirfield,
}

impl ReferenceSource {
    pub fn id(self) -> &'static str {
        match self {
            Self::OwnshipRoute => "ownship_route",
            Self::OwnCoalitionBullseye => "own_coalition_bullseye",
            Self::TerrainAirfield => "terrain_airfield",
        }
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::OwnshipRoute => "route:",
            Self::OwnCoalitionBullseye => "bullseye:",
            Self::TerrainAirfield => "airfield:",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    Waypoint,
    FixPoint,
    InitialPoint,
    HomeBase,
    Bullseye,
    Airfield,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceMeaning {
    FixedReference,
    PlannedLocation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceInput {
    pub id: String,
    pub label: String,
    pub kind: ReferenceKind,
    pub position: OwnshipPosition,
    pub meaning: ReferenceMeaning,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferencePublication {
    pub source: ReferenceSource,
    pub available: bool,
    pub references: Vec<ReferenceInput>,
    pub omitted_count: u64,
    pub limitations: Vec<String>,
}

impl ReferencePublication {
    pub fn decode(mut value: serde_json::Value) -> Option<Self> {
        static VALIDATOR: std::sync::LazyLock<jsonschema::JSONSchema> =
            std::sync::LazyLock::new(|| {
                let owner: serde_json::Value = serde_json::from_str(include_str!(
                    "../../../contracts/dcs-producer.schema.json"
                ))
                .expect("reference publication schema");
                let schema = serde_json::json!({
                    "$schema": owner["$schema"], "definitions": owner["definitions"],
                    "$ref": "#/definitions/reference_publication"
                });
                jsonschema::JSONSchema::options()
                    .with_document(
                        "urn:kiki:context".into(),
                        serde_json::from_str(include_str!(
                            "../../../contracts/context.schema.json"
                        ))
                        .expect("context schema"),
                    )
                    .with_format("kiki-dcs-identifier", |text| {
                        !text.is_empty() && text.len() <= 128
                    })
                    .with_format("kiki-context-identifier", |text| {
                        !text.is_empty() && text.len() <= 128
                    })
                    .should_validate_formats(true)
                    .compile(&schema)
                    .expect("reference publication validator")
            });
        if !VALIDATOR.is_valid(&value) {
            return None;
        }
        // JSON Schema accepts integral decimal spellings too. Bounds and
        // integrality have been checked before this safe-integer conversion.
        let count = value["omitted_count"].as_f64()? as u64;
        value["omitted_count"] = count.into();
        let publication: Self = serde_json::from_value(value).ok()?;
        publication.valid().then_some(publication)
    }

    /// Semantic checks supplement the strict source-owned JSON schema.
    pub fn valid(&self) -> bool {
        let text = |value: &str| !value.is_empty() && value.len() <= 128;
        let mut ids = HashSet::new();
        self.references.len() <= 128
            && (self.source != ReferenceSource::OwnCoalitionBullseye || self.references.len() <= 1)
            && self.omitted_count <= 9_007_199_254_740_991
            && (self.available || (self.references.is_empty() && self.omitted_count == 0))
            && self.limitations.len() <= 8
            && self.limitations.iter().all(|value| text(value))
            && self.references.iter().all(|row| {
                text(&row.id)
                    && row.id.starts_with(self.source.prefix())
                    && text(&row.label)
                    && ids.insert(&row.id)
                    && row.position.validated().is_some()
                    && match self.source {
                        ReferenceSource::OwnshipRoute => {
                            matches!(
                                row.kind,
                                ReferenceKind::Waypoint
                                    | ReferenceKind::FixPoint
                                    | ReferenceKind::InitialPoint
                                    | ReferenceKind::HomeBase
                            ) && row.meaning == ReferenceMeaning::PlannedLocation
                        }
                        ReferenceSource::OwnCoalitionBullseye => {
                            row.kind == ReferenceKind::Bullseye
                                && row.meaning == ReferenceMeaning::FixedReference
                        }
                        ReferenceSource::TerrainAirfield => {
                            row.kind == ReferenceKind::Airfield
                                && row.meaning == ReferenceMeaning::FixedReference
                        }
                    }
            })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Reference {
    #[serde(flatten)]
    pub point: ReferenceInput,
    pub provenance: ReferenceSource,
    pub reference_revision: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelativeGeometry {
    pub reference_id: String,
    pub reference_revision: u64,
    pub ownship_observation_id: String,
    pub distance_nm: f64,
    pub initial_bearing_true_deg: Option<f64>,
}

/// Uses the accepted mean spherical Earth radius (6,371,008.8 m). Altitude and
/// magnetic heading are intentionally irrelevant to horizontal true geometry.
pub fn relative_geometry(
    ownship: OwnshipPosition,
    reference: &Reference,
    observation: &str,
) -> Option<RelativeGeometry> {
    let from = ownship.validated()?;
    let to = reference.point.position.validated()?;
    let a = from.latitude_deg.to_radians();
    let b = to.latitude_deg.to_radians();
    let delta_lat = b - a;
    // Normalization also makes +180/-180 equivalent at coincident endpoints.
    let delta_lon = (to.longitude_deg - from.longitude_deg + 180.0).rem_euclid(360.0) - 180.0;
    let delta_lon = delta_lon.to_radians();
    let haversine =
        (delta_lat * 0.5).sin().powi(2) + a.cos() * b.cos() * (delta_lon * 0.5).sin().powi(2);
    let angle = 2.0 * haversine.clamp(0.0, 1.0).sqrt().asin();
    let east = delta_lon.sin() * b.cos();
    let north = a.cos() * b.sin() - a.sin() * b.cos() * delta_lon.cos();
    // The initial direction is also undefined for exactly antipodal points.
    let bearing = if angle <= 1e-12 || east.hypot(north) <= 1e-12 {
        None
    } else {
        let degrees = east.atan2(north).to_degrees().rem_euclid(360.0);
        Some(if degrees >= 360.0 { 0.0 } else { degrees })
    };
    Some(RelativeGeometry {
        reference_id: reference.point.id.clone(),
        reference_revision: reference.reference_revision,
        ownship_observation_id: observation.into(),
        distance_nm: angle * 6_371_008.8 / 1_852.0,
        initial_bearing_true_deg: bearing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(latitude_deg: f64, longitude_deg: f64) -> OwnshipPosition {
        OwnshipPosition {
            latitude_deg,
            longitude_deg,
            altitude_m: None,
        }
    }

    fn point(latitude: f64, longitude: f64) -> Reference {
        Reference {
            point: ReferenceInput {
                id: "route:1".into(),
                label: "WAY PT 1".into(),
                kind: ReferenceKind::Waypoint,
                position: position(latitude, longitude),
                meaning: ReferenceMeaning::PlannedLocation,
            },
            provenance: ReferenceSource::OwnshipRoute,
            reference_revision: 7,
        }
    }

    #[test]
    fn true_cardinal_geometry_uses_nautical_miles_and_input_identities() {
        for (lat, lon, bearing) in [
            (1.0, 0.0, 0.0),
            (0.0, 1.0, 90.0),
            (-1.0, 0.0, 180.0),
            (0.0, -1.0, 270.0),
        ] {
            let geometry =
                relative_geometry(position(0.0, 0.0), &point(lat, lon), "sample:42").unwrap();
            assert!((geometry.distance_nm - 60.04054008).abs() < 1e-7);
            assert!((geometry.initial_bearing_true_deg.unwrap() - bearing).abs() < 1e-9);
            assert_eq!(geometry.reference_id, "route:1");
            assert_eq!(geometry.reference_revision, 7);
            assert_eq!(geometry.ownship_observation_id, "sample:42");
        }
    }

    #[test]
    fn coincident_dateline_polar_and_antipodal_points_remain_finite() {
        for (from, to) in [
            (position(0.0, 180.0), point(0.0, -180.0)),
            (position(90.0, 0.0), point(90.0, 120.0)),
        ] {
            let result = relative_geometry(from, &to, "o").unwrap();
            assert!(result.distance_nm < 1e-8);
            assert!(result.initial_bearing_true_deg.is_none());
        }
        let across = relative_geometry(position(0.0, 179.9), &point(0.0, -179.9), "o").unwrap();
        assert!((across.distance_nm - 12.008108016).abs() < 1e-7);
        assert_eq!(across.initial_bearing_true_deg, Some(90.0));
        let opposite = relative_geometry(position(0.0, 0.0), &point(0.0, 180.0), "o").unwrap();
        assert!(opposite.distance_nm.is_finite());
        assert!(opposite.initial_bearing_true_deg.is_none());
        assert!(relative_geometry(position(f64::NAN, 0.0), &point(0.0, 0.0), "o").is_none());
    }
}
