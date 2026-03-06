//! Pure data types extracted from the world model for cross-crate use.
//!
//! These types carry no adapter dependencies and are safe to use from
//! downstream crates like `kiki-speech`.

use crate::routing::RecipientClass;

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
