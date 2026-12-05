//! Pure data types extracted from the world model for cross-crate use.
//!
//! These types carry no adapter dependencies and are safe to use from
//! downstream crates like `kiki-speech` and `kiki-api`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::context::FlightPhase;
use crate::routing::RecipientClass;

// ── Source status constants ──────────────────────────────────────────

pub const SOURCE_DCS_BIOS: &str = "dcs_bios";
pub const SOURCE_DCS_LUA: &str = "dcs_lua";
pub const SOURCE_VAICOM_STATE: &str = "vaicom_state";
pub const SOURCE_VAICOM_EVENTS: &str = "vaicom_events";

/// A source is considered stale if no data has arrived within this window.
/// Used as the default staleness threshold by [`SourceStatus::realtime_stale`]
/// when no per-source override is set.  Correct for high-frequency streaming
/// sources like DCS-BIOS.
pub const SOURCE_STALE_AFTER_SECS: u64 = 2;

/// Extended staleness threshold for demand-driven sources (VAICOM).
///
/// VAICOM is polled every 2 s and replies with 11 chunks.  A 5 s window
/// gives comfortable margin over one poll cycle plus network RTT, preventing
/// the status pill from oscillating between polls.  See GitHub issue #63.
pub const VAICOM_STALE_AFTER_SECS: u64 = 5;

/// DCS time sampled by a producer when it observed the data.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameTime {
    #[serde(deserialize_with = "nonnegative_seconds")]
    pub elapsed_s: f64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_seconds"
    )]
    pub mission_start_s: Option<f64>,
}

fn nonnegative_seconds<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    let s = <f64 as serde::Deserialize>::deserialize(d)?;
    if s.is_finite() && s >= 0.0 {
        Ok(s)
    } else {
        Err(serde::de::Error::custom(
            "expected finite nonnegative seconds",
        ))
    }
}

fn optional_seconds<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    nonnegative_seconds(d).map(Some)
}

pub type SourceStatusMap = HashMap<String, SourceStatus>;

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub connected: bool,
    pub stale: bool,
    pub epoch: u64,
    pub last_seen_at: Option<Instant>,
    /// Per-source staleness override.  When `Some`, [`realtime_stale`] uses
    /// this duration instead of the global [`SOURCE_STALE_AFTER_SECS`].
    /// Demand-driven sources (VAICOM) set this to [`VAICOM_STALE_AFTER_SECS`].
    pub stale_threshold: Option<Duration>,
}

impl SourceStatus {
    /// Compute staleness at read time from `last_seen_at`.
    ///
    /// Returns `true` if no data has ever arrived or the last update is
    /// older than the per-source threshold ([`stale_threshold`]), falling
    /// back to [`SOURCE_STALE_AFTER_SECS`] when no override is set.
    /// This is the single source of truth for real-time staleness —
    /// prefer it over the stored `stale` field, which is only updated
    /// on data arrival.
    pub fn realtime_stale(&self) -> bool {
        let threshold = self
            .stale_threshold
            .unwrap_or_else(|| Duration::from_secs(SOURCE_STALE_AFTER_SECS));
        self.last_seen_at
            .map(|at| at.elapsed() > threshold)
            .unwrap_or(true)
    }
}

impl Default for SourceStatus {
    fn default() -> Self {
        Self {
            connected: false,
            stale: true,
            epoch: 0,
            last_seen_at: None,
            stale_threshold: None,
        }
    }
}

// ── Trait for validation context providers ───────────────────────────

/// Abstraction for types that can provide a [`ToolValidationContext`].
///
/// Implemented by `WorldModel` in the `kiki-api` crate so that speech
/// dispatch can validate intents without depending on the concrete model.
pub trait ValidationContextProvider: Send + Sync {
    fn provide_validation_context(&self) -> ToolValidationContext;
}

/// Which radio (if any) is currently transmitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActiveTx {
    #[default]
    None,
    Radio(usize),
}

/// Core-level resolved radio context for a given radio index.
/// UI-agnostic — no dependency on PttTxSlot or PttChannelContext.
#[derive(Debug, Clone)]
pub struct RadioContext {
    pub radio_index: usize,
    pub radio_name: Option<String>,
    pub frequency_mhz: Option<f64>,
    pub player_callsign: Option<String>,
    pub recipient: Option<String>,
    pub recipient_category: Option<String>,
    pub recipients_on_frequency: Vec<(String, String)>,
    pub is_intercom: bool,
}

impl RadioContext {
    /// Whether a radio listener exists (recipient resolved on this frequency).
    pub fn has_listener(&self) -> bool {
        self.is_intercom || !self.recipients_on_frequency.is_empty()
    }

    /// Resolve RecipientClass from the category string.
    pub fn recipient_class(&self) -> Option<RecipientClass> {
        self.recipient_category
            .as_deref()
            .and_then(RecipientClass::from_category)
    }
}

#[derive(Debug, Clone)]
pub struct ToolValidationContext {
    pub active_tx: ActiveTx,
    pub radio_freqs_khz: Vec<u32>,
    pub recipients_on_active_freq: Vec<(String, String)>,
    pub all_recipients: Vec<(String, String, Option<u32>)>,
    pub weight_on_wheels: Option<bool>,
    pub active_radio_is_intercom: bool,
    pub current_phase: FlightPhase,
    pub phase_confidence: f32,
    pub phase_gate_has_finite_lua_ias: bool,
}

impl ToolValidationContext {
    pub fn any_radio_tuned_to_khz(&self, freq_khz: u32) -> bool {
        self.radio_freqs_khz.contains(&freq_khz)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_stale_uses_per_source_threshold() {
        let status = SourceStatus {
            connected: true,
            stale: false,
            epoch: 1,
            last_seen_at: Some(Instant::now() - Duration::from_secs(3)),
            stale_threshold: Some(Duration::from_secs(VAICOM_STALE_AFTER_SECS)),
        };
        // 3 s elapsed < 5 s threshold => not stale
        assert!(!status.realtime_stale());
    }

    #[test]
    fn realtime_stale_falls_back_to_default() {
        let status = SourceStatus {
            connected: true,
            stale: false,
            epoch: 1,
            last_seen_at: Some(Instant::now() - Duration::from_secs(3)),
            stale_threshold: None,
        };
        // 3 s elapsed > 2 s default threshold => stale
        assert!(status.realtime_stale());
    }

    #[test]
    fn realtime_stale_per_source_threshold_exceeded() {
        let status = SourceStatus {
            connected: true,
            stale: false,
            epoch: 1,
            last_seen_at: Some(Instant::now() - Duration::from_secs(6)),
            stale_threshold: Some(Duration::from_secs(VAICOM_STALE_AFTER_SECS)),
        };
        // 6 s elapsed > 5 s threshold => stale
        assert!(status.realtime_stale());
    }

    #[test]
    fn realtime_stale_no_data_yet() {
        let status = SourceStatus::default();
        assert!(status.realtime_stale());
    }
}
