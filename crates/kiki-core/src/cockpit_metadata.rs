//! Immutable read-only cockpit metadata; never an observation or command catalog.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const CATALOG_MAX_ENTRIES: usize = 64;
pub const CATALOG_MAX_BYTES: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CockpitSeat {
    Pilot,
    Rio,
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interpretation {
    Boolean,
    Number,
    Enum,
    Text,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataProvenance {
    BiosDefinition,
    ReviewedReconstruction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumLabel {
    pub value: u16,
    pub label: String,
}

/// Each output has independent identity. A null index is an input-only control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitControl {
    pub id: String,
    pub output_index: Option<usize>,
    pub label: String,
    pub seat: CockpitSeat,
    pub systems: Vec<String>,
    pub interpretation: Interpretation,
    pub unit: Option<String>,
    pub enum_labels: Vec<EnumLabel>,
    pub provenance: MetadataProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogStatus {
    Ok,
    Unavailable,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogError {
    InvalidRequest,
    ProfileChanged,
    Unsupported,
}

/// GET query parameters. First-page discovery may omit profile_revision.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitCatalogRequest {
    pub aircraft_id: String,
    pub profile_revision: Option<String>,
    pub cursor: Option<String>,
}

impl CockpitCatalogRequest {
    pub fn is_valid(&self) -> bool {
        request_is_valid(
            &self.aircraft_id,
            self.profile_revision.as_deref(),
            self.cursor.as_deref(),
        )
    }
}

fn request_is_valid(aircraft: &str, revision: Option<&str>, cursor: Option<&str>) -> bool {
    !aircraft.is_empty()
        && aircraft.len() <= 128
        && revision.is_none_or(|r| !r.is_empty() && r.len() <= 128)
        && cursor.is_none_or(|c| !c.is_empty() && c.len() <= 128)
        && (cursor.is_none() || revision.is_some())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CockpitCatalogPage {
    pub version: u8,
    pub aircraft_id: String,
    pub profile_revision: String,
    pub status: CatalogStatus,
    pub error: Option<CatalogError>,
    pub controls: Vec<CockpitControl>,
    pub next_cursor: Option<String>,
}

impl CockpitCatalogPage {
    pub fn unavailable() -> Self {
        Self {
            version: 1,
            aircraft_id: String::new(),
            profile_revision: String::new(),
            status: CatalogStatus::Unavailable,
            error: Some(CatalogError::Unsupported),
            controls: Vec::new(),
            next_cursor: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CatalogBuildError {
    #[error("invalid catalog identity or duplicate output key")]
    InvalidIdentity,
    #[error("one catalog entry exceeds the serialized page budget")]
    OversizeEntry,
    #[error("catalog serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Frozen pages and server-issued opaque cursors. Replacing this object expires
/// every old cursor, even when a replacement contains identical metadata.
#[derive(Debug)]
pub struct CockpitCatalog {
    pages: Vec<CockpitCatalogPage>,
    cursors: HashMap<String, usize>,
}

impl CockpitCatalog {
    pub fn controls(&self) -> impl Iterator<Item = &CockpitControl> {
        self.pages.iter().flat_map(|page| &page.controls)
    }
    pub fn identity(&self) -> (&str, &str) {
        let first = &self.pages[0];
        (&first.aircraft_id, &first.profile_revision)
    }
    pub fn new(
        aircraft: String,
        revision: String,
        mut controls: Vec<CockpitControl>,
    ) -> Result<Self, CatalogBuildError> {
        if aircraft.is_empty()
            || aircraft.len() > 128
            || revision.is_empty()
            || revision.len() > 128
        {
            return Err(CatalogBuildError::InvalidIdentity);
        }
        controls.sort_by(|a, b| (&a.id, a.output_index).cmp(&(&b.id, b.output_index)));
        if controls
            .windows(2)
            .any(|w| w[0].id == w[1].id && w[0].output_index == w[1].output_index)
            || controls.iter().any(|c| c.id.is_empty() || c.id.len() > 128)
        {
            return Err(CatalogBuildError::InvalidIdentity);
        }
        let empty = CockpitCatalogPage {
            version: 1,
            aircraft_id: aircraft,
            profile_revision: revision,
            status: CatalogStatus::Ok,
            error: None,
            controls: Vec::new(),
            next_cursor: None,
        };
        let mut pages = Vec::new();
        let mut current = empty.clone();
        // Reserve the exact size of a cursor while packing; the final page can
        // use less space but never exceeds the budget when linking pages.
        current.next_cursor = Some(uuid::Uuid::new_v4().to_string());
        for control in controls {
            current.controls.push(control);
            if current.controls.len() > CATALOG_MAX_ENTRIES
                || serde_json::to_vec(&current)?.len() > CATALOG_MAX_BYTES
            {
                let last = current.controls.pop().expect("just inserted");
                if current.controls.is_empty() {
                    return Err(CatalogBuildError::OversizeEntry);
                }
                pages.push(current);
                current = empty.clone();
                current.next_cursor = Some(uuid::Uuid::new_v4().to_string());
                current.controls.push(last);
                if serde_json::to_vec(&current)?.len() > CATALOG_MAX_BYTES {
                    return Err(CatalogBuildError::OversizeEntry);
                }
            }
        }
        current.next_cursor = None;
        pages.push(current);
        let cursors = pages
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.next_cursor.clone().map(|c| (c, i + 1)))
            .collect();
        Ok(Self { pages, cursors })
    }

    /// Omission of revision is allowed only for first-page discovery. A cursor
    /// always requires the exact aircraft and profile revision that issued it.
    pub fn page(
        &self,
        aircraft: &str,
        revision: Option<&str>,
        cursor: Option<&str>,
    ) -> CockpitCatalogPage {
        let first = &self.pages[0];
        let error = if !request_is_valid(aircraft, revision, cursor) {
            Some(CatalogError::InvalidRequest)
        } else if aircraft != first.aircraft_id
            || revision.is_some_and(|r| r != first.profile_revision)
            || cursor.is_some_and(|c| !self.cursors.contains_key(c))
        {
            Some(CatalogError::ProfileChanged)
        } else {
            None
        };
        if let Some(error) = error {
            return CockpitCatalogPage {
                controls: Vec::new(),
                next_cursor: None,
                status: CatalogStatus::Error,
                error: Some(error),
                ..first.clone()
            };
        }
        self.pages[cursor.map(|c| self.cursors[c]).unwrap_or(0)].clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(i: usize, label: String) -> CockpitControl {
        CockpitControl {
            id: format!("CONTROL_{i:04}"),
            output_index: Some(0),
            label,
            seat: CockpitSeat::Shared,
            systems: Vec::new(),
            interpretation: Interpretation::None,
            unit: None,
            enum_labels: Vec::new(),
            provenance: MetadataProvenance::BiosDefinition,
        }
    }
    #[test]
    fn pages_preserve_complete_sorted_rows_and_expire_replaced_cursors() {
        let rows: Vec<_> = (0..150)
            .rev()
            .map(|i| row(i, "cockpit indication".into()))
            .collect();
        let catalog = CockpitCatalog::new("F-14B".into(), "revision".into(), rows.clone()).unwrap();
        let replacement = CockpitCatalog::new("F-14B".into(), "revision".into(), rows).unwrap();
        let mut page = catalog.page("F-14B", None, None);
        let cursor = page.next_cursor.clone().unwrap();
        assert_eq!(
            replacement
                .page("F-14B", Some("revision"), Some(&cursor))
                .error,
            Some(CatalogError::ProfileChanged)
        );
        let mut ids = Vec::new();
        loop {
            assert!(page.controls.len() <= 64);
            assert!(serde_json::to_vec(&page).unwrap().len() <= CATALOG_MAX_BYTES);
            ids.extend(page.controls.iter().map(|c| c.id.clone()));
            let Some(cursor) = page.next_cursor else {
                break;
            };
            page = catalog.page("F-14B", Some("revision"), Some(&cursor));
        }
        assert_eq!(
            ids,
            (0..150)
                .map(|i| format!("CONTROL_{i:04}"))
                .collect::<Vec<_>>()
        );
        for (aircraft, revision, cursor, expected) in [
            (
                "F-14A",
                Some("revision"),
                None,
                CatalogError::ProfileChanged,
            ),
            ("F-14B", Some("old"), None, CatalogError::ProfileChanged),
            (
                "F-14B",
                None,
                Some(cursor.as_str()),
                CatalogError::InvalidRequest,
            ),
            (
                "F-14B",
                Some("revision"),
                Some("invented"),
                CatalogError::ProfileChanged,
            ),
            ("F-14B", Some(""), None, CatalogError::InvalidRequest),
        ] {
            let page = catalog.page(aircraft, revision, cursor);
            assert_eq!(page.error, Some(expected));
            assert!(page.controls.is_empty());
            assert!(page.next_cursor.is_none());
        }
    }
    #[test]
    fn serialized_utf8_budget_is_independent_of_row_limit() {
        let text = "\u{6c34}".repeat(4000);
        let catalog = CockpitCatalog::new(
            "F-14B".into(),
            "r".into(),
            (0..9).map(|i| row(i, text.clone())).collect(),
        )
        .unwrap();
        let first = catalog.page("F-14B", None, None);
        assert!(first.controls.len() < 9);
        assert!(serde_json::to_vec(&first).unwrap().len() <= CATALOG_MAX_BYTES);
        assert!(first.controls.iter().all(|c| c.label == text));
        assert!(matches!(
            CockpitCatalog::new(
                "a".into(),
                "r".into(),
                vec![row(0, "x".repeat(CATALOG_MAX_BYTES))]
            ),
            Err(CatalogBuildError::OversizeEntry)
        ));
        assert!(matches!(
            CockpitCatalog::new(
                "a".into(),
                "r".into(),
                vec![row(0, "x".into()), row(0, "y".into())]
            ),
            Err(CatalogBuildError::InvalidIdentity)
        ));
    }
}
