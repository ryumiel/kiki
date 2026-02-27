//! Shared routing types used by both the intents and speech modules.
//!
//! This module is the single source of truth for [`RecipientClass`] and
//! [`RoutingCategory`], breaking the circular dependency that would otherwise
//! arise if the speech module imported from intents or vice-versa.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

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

impl RecipientClass {
    /// Returns all 8 recipient classes in canonical order.
    ///
    /// Used to replace magic arrays like `RECIPIENT_CLASSES` so that adding
    /// a new variant only requires updating this one method and the exhaustive
    /// match in `all_classes_is_exhaustive`.
    pub const fn all_classes() -> [RecipientClass; 8] {
        [
            RecipientClass::ATC,
            RecipientClass::Carrier,
            RecipientClass::AWACS,
            RecipientClass::Tanker,
            RecipientClass::Flight,
            RecipientClass::GroundCrew,
            RecipientClass::Jester,
            RecipientClass::JTAC,
        ]
    }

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

/// Single source of truth for intent routing categories.
/// Maps to lowercase JSON values in intent definition files.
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
            RoutingCategory::Tanker  => "Tanker",
            RoutingCategory::Awacs   => "AWACS",
            RoutingCategory::Atc     => "ATC",
            RoutingCategory::Carrier => "ATC",
            RoutingCategory::Wingman => "Flight",
            RoutingCategory::Ground  => "Crew",
            RoutingCategory::Jester  => "Crew",
            RoutingCategory::Jtac    => "JTAC",
        }
    }

    /// Returns true if this category requires ICS (intercom) input.
    pub fn requires_ics(&self) -> bool {
        matches!(self, RoutingCategory::Ground | RoutingCategory::Jester)
    }

    /// Returns true if this category matches the given VAICOM reccat string.
    pub fn is_compatible_with_reccat(&self, vaicom_reccat: &str) -> bool {
        self.vaicom_reccat().eq_ignore_ascii_case(vaicom_reccat)
    }
}

impl fmt::Display for RoutingCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RoutingCategory::Tanker  => write!(f, "tanker"),
            RoutingCategory::Awacs   => write!(f, "awacs"),
            RoutingCategory::Atc     => write!(f, "atc"),
            RoutingCategory::Carrier => write!(f, "carrier"),
            RoutingCategory::Wingman => write!(f, "wingman"),
            RoutingCategory::Ground  => write!(f, "ground"),
            RoutingCategory::Jester  => write!(f, "jester"),
            RoutingCategory::Jtac    => write!(f, "jtac"),
        }
    }
}

impl FromStr for RoutingCategory {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "tanker"  => Ok(RoutingCategory::Tanker),
            "awacs"   => Ok(RoutingCategory::Awacs),
            "atc"     => Ok(RoutingCategory::Atc),
            "carrier" => Ok(RoutingCategory::Carrier),
            "wingman" => Ok(RoutingCategory::Wingman),
            "ground"  => Ok(RoutingCategory::Ground),
            "jester"  => Ok(RoutingCategory::Jester),
            "jtac"    => Ok(RoutingCategory::Jtac),
            _         => Err(format!("Unknown routing category: {}", s)),
        }
    }
}

impl From<RoutingCategory> for RecipientClass {
    fn from(rc: RoutingCategory) -> Self {
        match rc {
            RoutingCategory::Tanker  => RecipientClass::Tanker,
            RoutingCategory::Awacs   => RecipientClass::AWACS,
            RoutingCategory::Atc     => RecipientClass::ATC,
            RoutingCategory::Carrier => RecipientClass::Carrier,
            RoutingCategory::Wingman => RecipientClass::Flight,
            RoutingCategory::Ground  => RecipientClass::GroundCrew,
            RoutingCategory::Jester  => RecipientClass::Jester,
            RoutingCategory::Jtac    => RecipientClass::JTAC,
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
}
