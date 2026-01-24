use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceProviderCategory {
    Tanker,
    Awacs,
    Atc,
    Fac,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceProvider {
    pub callsign: String,
    pub frequency_hz: u64,
    pub modulation: String,
    pub unit_id: u32,
}

impl ServiceProvider {
    pub fn frequency_mhz(&self) -> f64 {
        self.frequency_hz as f64 / 1_000_000.0
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ServiceProvidersResponse {
    pub tankers: Vec<ServiceProvider>,
    pub awacs: Vec<ServiceProvider>,
    pub atc: Vec<ServiceProvider>,
    pub fac: Vec<ServiceProvider>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CarrierInfo {
    pub callsign: String,
    pub unit_id: u32,
    pub position: Option<Position>,
    pub heading: f64,
    pub type_name: String,
}

impl CarrierInfo {
    pub fn brc(&self) -> u16 {
        self.heading.round() as u16 % 360
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RadioFrequency {
    pub frequency: u64,
    pub modulation: u8,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RadioStateResponse {
    #[serde(default)]
    pub frequencies: Option<Vec<RadioFrequency>>,
    #[serde(default)]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_provider_frequency_conversion() {
        let provider = ServiceProvider {
            callsign: "Texaco".to_string(),
            frequency_hz: 265_000_000,
            modulation: "AM".to_string(),
            unit_id: 1,
        };
        assert!((provider.frequency_mhz() - 265.0).abs() < 0.001);
    }

    #[test]
    fn carrier_brc_calculation() {
        let carrier = CarrierInfo {
            callsign: "Lincoln".to_string(),
            unit_id: 1,
            position: None,
            heading: 340.5,
            type_name: "CVN-72".to_string(),
        };
        assert_eq!(carrier.brc(), 341);
    }
}
