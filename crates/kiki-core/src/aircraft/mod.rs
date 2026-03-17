pub mod commands;
pub mod definition;

pub use commands::{AircraftCommands, CommandEntry, MenuConstants};
pub use definition::{
    AircraftDefinition, AircraftProperties, DeviceEntry, IntercomConfig, TxSlotEntry,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_with_valid_variant_f14b() {
        let def = AircraftDefinition::load("F-14B");
        assert!(def.is_some());
        assert_eq!(def.unwrap().id, "F-14");
    }

    #[test]
    fn test_load_with_case_variation() {
        assert!(AircraftDefinition::load("f-14b").is_some());
    }

    #[test]
    fn test_load_with_non_matching_returns_none() {
        assert!(AircraftDefinition::load("F-16C").is_none());
    }

    #[test]
    fn test_load_with_partial_match_returns_none() {
        // "F-14" is the aircraft id, not a variant — exact variant match required
        assert!(AircraftDefinition::load("F-14").is_none());
    }

    #[test]
    fn test_resolve_tx_device_id_tx1() {
        let def = AircraftDefinition::load("F-14B").unwrap();
        assert_eq!(def.resolve_tx_device_id("tx1"), Some(3));
    }

    #[test]
    fn test_resolve_tx_device_id_tx2() {
        let def = AircraftDefinition::load("F-14B").unwrap();
        assert_eq!(def.resolve_tx_device_id("tx2"), Some(4));
    }

    #[test]
    fn test_resolve_tx_device_id_tx3_ics() {
        let def = AircraftDefinition::load("F-14B").unwrap();
        assert_eq!(def.resolve_tx_device_id("tx3"), Some(2));
    }

    #[test]
    fn test_load_f14a_135_gr_variant() {
        assert!(AircraftDefinition::load("F-14A-135-GR").is_some());
    }

    #[test]
    fn test_f14_devices_include_proxy_and_copilot() {
        let def = AircraftDefinition::load("F-14B").unwrap();
        let proxy = def.devices.get("proxy").expect("proxy device missing");
        assert_eq!(proxy.id, 1);
        let copilot = def.devices.get("copilot").expect("copilot device missing");
        assert_eq!(copilot.id, 62);
    }

    #[test]
    fn test_f14_intercom_device_id_is_2() {
        let def = AircraftDefinition::load("F-14B").unwrap();
        let ics = def.intercom.as_ref().expect("intercom missing");
        assert_eq!(ics.device_id, 2);
        assert!(ics.recipients.contains(&"Jester".to_string()));
    }
}
