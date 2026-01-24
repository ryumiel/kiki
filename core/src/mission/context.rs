use std::time::Instant;

use super::providers::{CarrierInfo, ServiceProvider, ServiceProvidersResponse};

#[derive(Debug, Default)]
pub struct MissionContext {
    pub tankers: Vec<ServiceProvider>,
    pub awacs: Vec<ServiceProvider>,
    pub atc: Vec<ServiceProvider>,
    pub fac: Vec<ServiceProvider>,
    pub carriers: Vec<CarrierInfo>,
    pub last_updated: Option<Instant>,
}

impl MissionContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update_providers(&mut self, response: ServiceProvidersResponse) {
        self.tankers = response.tankers;
        self.awacs = response.awacs;
        self.atc = response.atc;
        self.fac = response.fac;
        self.last_updated = Some(Instant::now());
    }

    pub fn update_carriers(&mut self, carriers: Vec<CarrierInfo>) {
        self.carriers = carriers;
        self.last_updated = Some(Instant::now());
    }

    pub fn find_recipient(&self, callsign: &str) -> Option<&ServiceProvider> {
        let normalized = callsign.to_lowercase();
        self.all_providers()
            .find(|p| p.callsign.to_lowercase().contains(&normalized))
    }

    pub fn is_recipient_available(&self, callsign: &str) -> bool {
        self.find_recipient(callsign).is_some()
    }

    pub fn get_recipient_frequency(&self, callsign: &str) -> Option<u64> {
        self.find_recipient(callsign).map(|p| p.frequency_hz)
    }

    pub fn all_providers(&self) -> impl Iterator<Item = &ServiceProvider> {
        self.tankers
            .iter()
            .chain(self.awacs.iter())
            .chain(self.atc.iter())
            .chain(self.fac.iter())
    }

    pub fn list_tanker_callsigns(&self) -> Vec<&str> {
        self.tankers.iter().map(|t| t.callsign.as_str()).collect()
    }

    pub fn list_awacs_callsigns(&self) -> Vec<&str> {
        self.awacs.iter().map(|a| a.callsign.as_str()).collect()
    }

    pub fn list_carrier_callsigns(&self) -> Vec<&str> {
        self.carriers.iter().map(|c| c.callsign.as_str()).collect()
    }

    pub fn find_carrier(&self, callsign: &str) -> Option<&CarrierInfo> {
        let normalized = callsign.to_lowercase();
        self.carriers
            .iter()
            .find(|c| c.callsign.to_lowercase().contains(&normalized))
    }

    pub fn needs_refresh(&self, max_age_secs: u64) -> bool {
        match self.last_updated {
            None => true,
            Some(instant) => instant.elapsed().as_secs() > max_age_secs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_context() -> MissionContext {
        MissionContext {
            tankers: vec![
                ServiceProvider {
                    callsign: "Texaco".to_string(),
                    frequency_hz: 265_000_000,
                    modulation: "AM".to_string(),
                    unit_id: 1,
                },
                ServiceProvider {
                    callsign: "Shell".to_string(),
                    frequency_hz: 270_000_000,
                    modulation: "AM".to_string(),
                    unit_id: 2,
                },
            ],
            awacs: vec![ServiceProvider {
                callsign: "Darkstar".to_string(),
                frequency_hz: 251_000_000,
                modulation: "AM".to_string(),
                unit_id: 3,
            }],
            atc: vec![],
            fac: vec![],
            carriers: vec![CarrierInfo {
                callsign: "Lincoln".to_string(),
                unit_id: 10,
                position: None,
                heading: 340.0,
                type_name: "CVN-72".to_string(),
            }],
            last_updated: Some(Instant::now()),
        }
    }

    #[test]
    fn find_tanker_by_callsign() {
        let ctx = sample_context();
        let texaco = ctx.find_recipient("Texaco").unwrap();
        assert_eq!(texaco.frequency_hz, 265_000_000);
    }

    #[test]
    fn find_recipient_case_insensitive() {
        let ctx = sample_context();
        assert!(ctx.find_recipient("TEXACO").is_some());
        assert!(ctx.find_recipient("texaco").is_some());
    }

    #[test]
    fn recipient_availability() {
        let ctx = sample_context();
        assert!(ctx.is_recipient_available("Darkstar"));
        assert!(!ctx.is_recipient_available("Overlord"));
    }

    #[test]
    fn list_tankers() {
        let ctx = sample_context();
        let callsigns = ctx.list_tanker_callsigns();
        assert_eq!(callsigns.len(), 2);
        assert!(callsigns.contains(&"Texaco"));
        assert!(callsigns.contains(&"Shell"));
    }

    #[test]
    fn find_carrier() {
        let ctx = sample_context();
        let lincoln = ctx.find_carrier("Lincoln").unwrap();
        assert_eq!(lincoln.brc(), 340);
    }
}
