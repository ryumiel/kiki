//! Shared routing types used by both the intents and speech modules.
//!
//! This module is the single source of truth for [`RecipientClass`] and
//! [`RoutingCategory`], breaking the circular dependency that would otherwise
//! arise if the speech module imported from intents or vice-versa.
//!
//! # Two-Type Design: RecipientClass vs RoutingCategory
//!
//! This module defines two parallel enums that look similar but serve
//! different subsystems with intentionally different naming conventions:
//!
//! - [`RecipientClass`] — **speech pipeline domain.** Used for grammar
//!   selection, session tracking, and addressing policy. Variants use
//!   canonical internal names (`Flight`, `GroundCrew`, `AWACS`).
//!
//! - [`RoutingCategory`] — **intent definition domain.** Deserialized
//!   from `contracts/intents/**/*.json` files and used for VAICOM wire
//!   protocol mapping. Variants use DCS-facing names (`Wingman`,
//!   `Ground`, `Awacs`) that match what appears in JSON files.
//!
//! ## Why Not One Enum?
//!
//! The mapping between the two is intentionally **not 1:1**:
//!
//! | Asymmetry | RoutingCategory | RecipientClass | Reason |
//! |-----------|----------------|----------------|--------|
//! | Name | `Wingman` | `Flight` | JSON uses DCS name; internal uses classification |
//! | Name | `Ground` | `GroundCrew` | JSON uses DCS name; internal uses classification |
//! | Wire coalescence | `Carrier` | `Carrier` | But `Carrier.vaicom_reccat() == "ATC"` |
//! | ICS grouping | `Ground`, `Jester` | `GroundCrew`, `Jester` | Both → reccat "Crew", both require ICS |
//!
//! The [`From<RoutingCategory> for RecipientClass`] impl is the
//! canonical mapping between the two types.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Generates the `RecipientClass` enum and its `all_classes()` method from a
/// single variant list, keeping both in sync automatically.
///
/// The array size is derived at compile time via `[…].len()` so adding a new
/// variant to the macro invocation is the only change required — no manual
/// count update is needed.
///
/// All other `impl` blocks (Display, FromStr, from_category,
/// From<RoutingCategory>) are defined outside the macro so their exhaustive
/// match arms continue to act as compiler-enforced checklists.
macro_rules! define_recipient_classes {
    (
        $(#[$enum_attr:meta])*
        $vis:vis enum $name:ident {
            $( $(#[doc = $doc:literal])* $variant:ident ),+ $(,)?
        }
    ) => {
        $(#[$enum_attr])*
        $vis enum $name {
            $( $(#[doc = $doc])* $variant ),+
        }

        impl $name {
            /// Returns all recipient classes in canonical order.
            ///
            /// The array size is computed at compile time from the variant list
            /// defined in the `define_recipient_classes!` macro invocation, so
            /// it stays in sync with the enum automatically.
            pub const fn all_classes() -> [$name; [$( $name::$variant ),+].len()] {
                [$( $name::$variant ),+]
            }
        }
    };
}

define_recipient_classes! {
    /// Recipient classification for grammar selection and intent routing.
    ///
    /// These 8 categories map to distinct communication contexts in DCS World.
    /// Used to select the appropriate grammar/intent set during speech recognition.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub enum RecipientClass {
        /// Air Traffic Control (ATC) — ground-based air traffic services
        ATC,
        /// Carrier — ship-based air operations (LSO, Paddles)
        Carrier,
        /// AWACS — airborne warning and control system
        AWACS,
        /// Tanker — aerial refueling aircraft
        Tanker,
        /// Flight — wingman/flight lead communication
        Flight,
        /// GroundCrew — ground crew and support personnel
        GroundCrew,
        /// Jester — AI RIO/WSO backseat crew (F-14 Jester, etc.)
        Jester,
        /// JTAC — Joint Terminal Attack Controller
        JTAC,
    }
}

impl RecipientClass {
    /// Map a VAICOM category string to a RecipientClass for grammar selection.
    ///
    /// Matching is case-insensitive so callers do not need to normalise the
    /// input (e.g. "atc", "ATC", and "Atc" all resolve to [`RecipientClass::ATC`]).
    pub fn from_category(category: &str) -> Option<RecipientClass> {
        match category.to_lowercase().as_str() {
            "atc" => Some(RecipientClass::ATC),
            "carrier" => Some(RecipientClass::Carrier),
            "awacs" => Some(RecipientClass::AWACS),
            "tanker" => Some(RecipientClass::Tanker),
            "wingman" | "flight" => Some(RecipientClass::Flight),
            "ground" | "crew" | "groundcrew" => Some(RecipientClass::GroundCrew),
            "jester" => Some(RecipientClass::Jester),
            "jtac" => Some(RecipientClass::JTAC),
            _ => None,
        }
    }
}

impl fmt::Display for RecipientClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecipientClass::ATC => write!(f, "ATC"),
            RecipientClass::Carrier => write!(f, "Carrier"),
            RecipientClass::AWACS => write!(f, "AWACS"),
            RecipientClass::Tanker => write!(f, "Tanker"),
            RecipientClass::Flight => write!(f, "Flight"),
            RecipientClass::GroundCrew => write!(f, "GroundCrew"),
            RecipientClass::Jester => write!(f, "Jester"),
            RecipientClass::JTAC => write!(f, "JTAC"),
        }
    }
}

impl FromStr for RecipientClass {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ATC" => Ok(RecipientClass::ATC),
            "Carrier" => Ok(RecipientClass::Carrier),
            "AWACS" => Ok(RecipientClass::AWACS),
            "Tanker" => Ok(RecipientClass::Tanker),
            "Flight" => Ok(RecipientClass::Flight),
            "GroundCrew" => Ok(RecipientClass::GroundCrew),
            "Jester" => Ok(RecipientClass::Jester),
            "JTAC" => Ok(RecipientClass::JTAC),
            _ => Err(format!("Unknown recipient class: {}", s)),
        }
    }
}

/// Intent routing category as it appears in `contracts/intents/**/*.json`.
///
/// Maps to lowercase JSON values via `#[serde(rename_all = "lowercase")]`.
/// Distinct from [`RecipientClass`] because:
/// - Uses DCS-facing names (`Wingman` not `Flight`, `Ground` not `GroundCrew`)
/// - Carries VAICOM wire protocol knowledge ([`RoutingCategory::vaicom_reccat()`])
/// - Knows ICS requirements ([`RoutingCategory::requires_ics()`])
///
/// Convert to [`RecipientClass`] via the [`From`] impl when crossing
/// from the intent domain into the speech pipeline domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoutingCategory {
    Tanker,
    Awacs,
    Atc,
    Carrier,
    Wingman,
    Ground,
    Jester,
    Jtac,
}

impl RoutingCategory {
    /// Returns the VAICOM reccat string for this routing category.
    /// Note: Carrier maps to "ATC" because VAICOM groups carrier controllers
    /// under the ATC reccat on the wire (verified in ServerStateUpdate.cs:193-202).
    pub fn vaicom_reccat(&self) -> &'static str {
        match self {
            RoutingCategory::Tanker => "Tanker",
            RoutingCategory::Awacs => "AWACS",
            RoutingCategory::Atc => "ATC",
            RoutingCategory::Carrier => "ATC",
            RoutingCategory::Wingman => "Flight",
            RoutingCategory::Ground => "Crew",
            RoutingCategory::Jester => "Crew",
            RoutingCategory::Jtac => "JTAC",
        }
    }

    /// Returns true if this category requires ICS (intercom) input.
    pub fn requires_ics(&self) -> bool {
        matches!(self, RoutingCategory::Ground | RoutingCategory::Jester)
    }

    /// Returns true if this category is compatible with the given recipient
    /// category string.
    ///
    /// Uses a parse-first strategy: if the category string parses to a
    /// [`RoutingCategory`] variant (e.g. `"ATC"` → [`RoutingCategory::Atc`],
    /// `"Carrier"` → [`RoutingCategory::Carrier`]), compares enum values
    /// directly.  Falls back to VAICOM wire-string comparison for strings
    /// that don't map to variant names (e.g. `"Flight"` →
    /// [`RoutingCategory::Wingman`] via [`RoutingCategory::vaicom_reccat`]).
    pub fn is_compatible_with_reccat(&self, category: &str) -> bool {
        if let Ok(parsed) = category.parse::<RoutingCategory>() {
            return *self == parsed;
        }
        // Fallback for VAICOM wire strings that don't match variant names
        // ("Flight" → Wingman, "Crew" → Ground/Jester).
        self.vaicom_reccat().eq_ignore_ascii_case(category)
    }

    /// Refine a VAICOM category string using recipient metadata.
    ///
    /// VAICOM groups carrier controllers under `"ATC"`; this function
    /// reclassifies them as `"Carrier"` when `unit_type` or `fullname`
    /// indicates a carrier entity.
    ///
    /// Detection order:
    /// 1. `unit_type` hull designator (CV/CVN prefix or "LSO") — works
    ///    when the VAICOM Lua exports the DCS `typeName` field.
    /// 2. `fullname` carrier name patterns — fallback for VAICOM builds
    ///    that omit the `type` field (the common case today).
    ///
    /// Only reclassifies when `vaicom_category` is `"ATC"` — other
    /// categories pass through unchanged.
    ///
    /// # Known limitations
    ///
    /// LHA/LHD amphibious assault ships and the Russian Admiral Kuznetsov
    /// (project 1143.5) are not covered by the current heuristic.  Expand
    /// the match when DCS modules for those platforms are encountered.
    pub fn refine_vaicom_category<'a>(
        vaicom_category: &'a str,
        unit_type: Option<&str>,
        fullname: Option<&str>,
    ) -> &'a str {
        if !vaicom_category.eq_ignore_ascii_case("ATC") {
            return vaicom_category;
        }
        // 1. unit_type hull designator (available when Lua exports `type`)
        if let Some(ut) = unit_type {
            if ut.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("CV"))
                || ut.eq_ignore_ascii_case("LSO")
            {
                return "Carrier";
            }
        }
        // 2. fullname carrier name patterns (primary path today)
        if fullname_indicates_carrier(fullname) {
            return "Carrier";
        }
        vaicom_category
    }
}

/// Check whether a VAICOM `fullname` (DCS `displayName`) heuristically
/// indicates a carrier.
///
/// This check is case-insensitive and returns `true` when the fullname
/// contains a carrier-style hull designator fragment such as `cvn-` or `cv-`,
/// or when it contains one of several known US Navy carrier name fragments.
/// It is intentionally broader than an exact allowlist of specific hull
/// numbers.
fn fullname_indicates_carrier(fullname: Option<&str>) -> bool {
    let name = match fullname {
        Some(n) if !n.is_empty() => n,
        _ => return false,
    };
    let lowered = name.to_ascii_lowercase();

    // Hull designator patterns: "cvn-71", "cv-59", etc.
    if lowered.contains("cvn-") || lowered.contains("cv-") {
        return true;
    }

    // Keep these fragments aligned with the VAICOM fullname heuristic in
    // `carrier_callsign_from_fullname` (kiki-dcs) so routing/category enrichment
    // and callsign normalization agree on which recipients are carriers.
    const CARRIER_NAMES: &[&str] = &[
        "forrestal",
        "carl vinson",
        "vinson",
        "theodore roosevelt",
        "roosevelt",
        "abraham lincoln",
        "lincoln",
        "george washington",
        "washington",
        "john c. stennis",
        "john c stennis",
        "stennis",
        "harry s. truman",
        "harry s truman",
        "truman",
    ];
    CARRIER_NAMES.iter().any(|pat| lowered.contains(pat))
}

impl fmt::Display for RoutingCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RoutingCategory::Tanker => write!(f, "tanker"),
            RoutingCategory::Awacs => write!(f, "awacs"),
            RoutingCategory::Atc => write!(f, "atc"),
            RoutingCategory::Carrier => write!(f, "carrier"),
            RoutingCategory::Wingman => write!(f, "wingman"),
            RoutingCategory::Ground => write!(f, "ground"),
            RoutingCategory::Jester => write!(f, "jester"),
            RoutingCategory::Jtac => write!(f, "jtac"),
        }
    }
}

impl FromStr for RoutingCategory {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // Use eq_ignore_ascii_case to avoid a to_lowercase() allocation.
        // All variant names are ASCII, so this is behaviourally identical.
        if s.eq_ignore_ascii_case("tanker") {
            Ok(RoutingCategory::Tanker)
        } else if s.eq_ignore_ascii_case("awacs") {
            Ok(RoutingCategory::Awacs)
        } else if s.eq_ignore_ascii_case("atc") {
            Ok(RoutingCategory::Atc)
        } else if s.eq_ignore_ascii_case("carrier") {
            Ok(RoutingCategory::Carrier)
        } else if s.eq_ignore_ascii_case("wingman") {
            Ok(RoutingCategory::Wingman)
        } else if s.eq_ignore_ascii_case("ground") {
            Ok(RoutingCategory::Ground)
        } else if s.eq_ignore_ascii_case("jester") {
            Ok(RoutingCategory::Jester)
        } else if s.eq_ignore_ascii_case("jtac") {
            Ok(RoutingCategory::Jtac)
        } else {
            Err(format!("Unknown routing category: {}", s))
        }
    }
}

impl From<RoutingCategory> for RecipientClass {
    fn from(rc: RoutingCategory) -> Self {
        match rc {
            RoutingCategory::Tanker => RecipientClass::Tanker,
            RoutingCategory::Awacs => RecipientClass::AWACS,
            RoutingCategory::Atc => RecipientClass::ATC,
            RoutingCategory::Carrier => RecipientClass::Carrier,
            RoutingCategory::Wingman => RecipientClass::Flight,
            RoutingCategory::Ground => RecipientClass::GroundCrew,
            RoutingCategory::Jester => RecipientClass::Jester,
            RoutingCategory::Jtac => RecipientClass::JTAC,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_classes_is_exhaustive() {
        for class in RecipientClass::all_classes() {
            match class {
                RecipientClass::ATC
                | RecipientClass::Carrier
                | RecipientClass::AWACS
                | RecipientClass::Tanker
                | RecipientClass::Flight
                | RecipientClass::GroundCrew
                | RecipientClass::Jester
                | RecipientClass::JTAC => {}
            }
        }
    }

    #[test]
    fn recipient_class_display_fromstr_roundtrip() {
        for class in RecipientClass::all_classes() {
            let display = class.to_string();
            let parsed: RecipientClass = display
                .parse()
                .unwrap_or_else(|e| panic!("FromStr failed for {:?}: {}", class, e));
            assert_eq!(class, parsed, "roundtrip failed for {:?}", class);
        }
    }

    #[test]
    fn routing_category_to_recipient_class_mapping() {
        use RoutingCategory as RC;
        // Document the non-obvious mappings explicitly
        assert_eq!(RecipientClass::from(RC::Wingman), RecipientClass::Flight);
        assert_eq!(RecipientClass::from(RC::Ground), RecipientClass::GroundCrew);
        // Document wire coalescence
        assert_eq!(RC::Carrier.vaicom_reccat(), "ATC"); // Carrier groups under ATC on wire
        assert_eq!(RC::Atc.vaicom_reccat(), "ATC");
        assert_eq!(RC::Ground.vaicom_reccat(), "Crew");
        assert_eq!(RC::Jester.vaicom_reccat(), "Crew");
    }

    #[test]
    fn is_compatible_with_reccat_carrier_does_not_match_atc() {
        // THE BUG FIX: Carrier must not match "ATC" wire string
        assert!(!RoutingCategory::Carrier.is_compatible_with_reccat("ATC"));
    }

    #[test]
    fn is_compatible_with_reccat_carrier_matches_enriched_carrier() {
        assert!(RoutingCategory::Carrier.is_compatible_with_reccat("Carrier"));
    }

    #[test]
    fn is_compatible_with_reccat_atc_matches_atc() {
        assert!(RoutingCategory::Atc.is_compatible_with_reccat("ATC"));
    }

    #[test]
    fn is_compatible_with_reccat_atc_does_not_match_carrier() {
        assert!(!RoutingCategory::Atc.is_compatible_with_reccat("Carrier"));
    }

    #[test]
    fn is_compatible_with_reccat_wingman_matches_flight_wire_string() {
        // "Flight" doesn't parse as a RoutingCategory — falls back to wire comparison
        assert!(RoutingCategory::Wingman.is_compatible_with_reccat("Flight"));
    }

    #[test]
    fn is_compatible_with_reccat_ground_matches_crew_wire_string() {
        // "Crew" doesn't parse as a RoutingCategory — falls back to wire comparison
        assert!(RoutingCategory::Ground.is_compatible_with_reccat("Crew"));
    }

    #[test]
    fn is_compatible_with_reccat_parseable_categories() {
        assert!(RoutingCategory::Tanker.is_compatible_with_reccat("Tanker"));
        assert!(RoutingCategory::Awacs.is_compatible_with_reccat("AWACS"));
        assert!(RoutingCategory::Jtac.is_compatible_with_reccat("JTAC"));
    }

    #[test]
    fn refine_vaicom_category_carrier_hull_designators() {
        // unit_type path: Current DCS carrier modules
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CV-59"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CV-67"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CVN-70"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CVN-71"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CVN-72"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CVN-73"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CVN-74"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("CVN-75"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("LSO"), None),
            "Carrier"
        );
    }

    #[test]
    fn refine_vaicom_category_case_insensitive_unit_type() {
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("cvn-72"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("lso"), None),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("Cv-67"), None),
            "Carrier"
        );
    }

    #[test]
    fn refine_vaicom_category_fullname_carrier_detection() {
        // Primary path today: VAICOM sends fullname but not unit_type
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("John C. Stennis")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Stennis")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("CVN-74 John C. Stennis")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Theodore Roosevelt")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Abraham Lincoln")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("George Washington")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Harry S. Truman")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Forrestal")),
            "Carrier"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Carl Vinson")),
            "Carrier"
        );
    }

    #[test]
    fn refine_vaicom_category_shore_atc_unchanged() {
        // No unit_type, no fullname → stays ATC
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, None),
            "ATC"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some(""), None),
            "ATC"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", Some("Tower"), None),
            "ATC"
        );
        // Shore ATC fullnames must not be reclassified
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Batumi Tower")),
            "ATC"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("Kutaisi-Kopitnari")),
            "ATC"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("ATC", None, Some("")),
            "ATC"
        );
    }

    #[test]
    fn refine_vaicom_category_non_atc_passthrough() {
        // Non-ATC categories pass through unchanged regardless of unit_type/fullname
        assert_eq!(
            RoutingCategory::refine_vaicom_category("Tanker", Some("CV-67"), None),
            "Tanker"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("AWACS", Some("LSO"), None),
            "AWACS"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("Flight", None, None),
            "Flight"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("Crew", Some("CV-67"), None),
            "Crew"
        );
        assert_eq!(
            RoutingCategory::refine_vaicom_category("Tanker", None, Some("John C. Stennis")),
            "Tanker"
        );
    }

    #[test]
    fn all_classes_no_duplicates() {
        // The macro guarantees all_classes() size == variant count at compile
        // time. This test only checks that no variant appears more than once.
        let all = RecipientClass::all_classes();
        let unique: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(all.len(), unique.len(), "all_classes() has duplicates");
    }
}
