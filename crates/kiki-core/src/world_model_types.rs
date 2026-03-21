//! Pure data types extracted from the world model for cross-crate use.
//!
//! These types carry no adapter dependencies and are safe to use from
//! downstream crates like `kiki-speech` and `kiki-api`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::routing::RecipientClass;

// ── Source status constants ──────────────────────────────────────────

pub const SOURCE_DCS_BIOS: &str = "dcs_bios";
pub const SOURCE_DCS_LUA: &str = "dcs_lua";
pub const SOURCE_VAICOM_STATE: &str = "vaicom_state";
pub const SOURCE_VAICOM_EVENTS: &str = "vaicom_events";

/// A source is considered stale if no data has arrived within this window.
/// Used as the canonical staleness threshold by [`SourceStatus::realtime_stale`]
/// and its callers.
pub const SOURCE_STALE_AFTER_SECS: u64 = 2;

pub type SourceStatusMap = HashMap<String, SourceStatus>;

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub connected: bool,
    pub stale: bool,
    pub epoch: u64,
    pub last_seen_at: Option<Instant>,
}

impl SourceStatus {
    /// Compute staleness at read time from `last_seen_at`.
    ///
    /// Returns `true` if no data has ever arrived or the last update is
    /// older than [`SOURCE_STALE_AFTER_SECS`].  This is the single source
    /// of truth for real-time staleness — prefer it over the stored
    /// `stale` field, which is only updated on data arrival.
    pub fn realtime_stale(&self) -> bool {
        self.last_seen_at
            .map(|at| at.elapsed() > Duration::from_secs(SOURCE_STALE_AFTER_SECS))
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
}

impl ToolValidationContext {
    pub fn any_radio_tuned_to_khz(&self, freq_khz: u32) -> bool {
        self.radio_freqs_khz.contains(&freq_khz)
    }
}
