use crate::vaicom::chunks::{Chunk2Payload, RadioInfo};
use crate::vaicom::state::VaicomState;

fn normalize_freq_to_mhz(freq_raw: f64) -> f64 {
    if freq_raw > 100_000.0 {
        freq_raw / 1_000_000.0
    } else {
        freq_raw
    }
}

#[derive(Debug, Clone, Default)]
pub struct VaicomRadioState {
    radios: Vec<RadioInfo>,
}

impl VaicomRadioState {
    pub fn from_chunk2(chunk: &Chunk2Payload) -> Self {
        Self {
            radios: chunk.radios.clone().unwrap_or_default(),
        }
    }

    pub fn from_state(state: &VaicomState) -> Option<Self> {
        state.chunk2.as_ref().map(Self::from_chunk2)
    }

    pub fn get_all_frequencies(&self) -> Vec<f64> {
        self.radios
            .iter()
            .map(|r| normalize_freq_to_mhz(r.freq))
            .collect()
    }
}
