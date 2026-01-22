//! F-14B DCS-BIOS address definitions.
//!
//! These addresses are derived from the DCS-BIOS F-14B module JSON.
//! Each address maps to a specific cockpit control or gauge.

/// F-14B DCS-BIOS address map for key telemetry values.
#[derive(Debug, Clone)]
pub struct F14Addresses;

impl F14Addresses {
    // ========== AIRSPEED ==========
    /// PILOT Airspeed Outer Needle (0.0 - 1.0 normalized)
    pub const PLT_AIRSPEED_NEEDLE: AddressDef = AddressDef {
        address: 0x1302,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Airspeed Inner Needle (Mach)
    pub const PLT_AIRSPEED_INNER: AddressDef = AddressDef {
        address: 0x1304,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    // ========== ALTIMETER ==========
    /// PILOT Altimeter Needle Barometric (0.0 - 1.0 normalized)
    pub const PLT_ALTIMETER_NEEDLE: AddressDef = AddressDef {
        address: 0x133C,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Altimeter 10000 drum
    pub const PLT_ALT_METER_10000: AddressDef = AddressDef {
        address: 0x1346,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Altimeter 1000 drum
    pub const PLT_ALT_METER_1000: AddressDef = AddressDef {
        address: 0x1348,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Altimeter 100 drum
    pub const PLT_ALT_METER_100: AddressDef = AddressDef {
        address: 0x134A,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    // ========== ANGLE OF ATTACK ==========
    /// PILOT AOA Unit Slider (0.0 - 1.0 normalized)
    pub const PLT_AOA_UNITS: AddressDef = AddressDef {
        address: 0x1338,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT AOA Fast indicator light (red)
    pub const PLT_AOA_FAST: AddressDef = AddressDef {
        address: 0x12D4,
        mask: 0x0010,
        shift: 4,
        max_value: 1,
    };

    /// PILOT AOA Optimum indicator light (yellow/amber)
    pub const PLT_AOA_OPT: AddressDef = AddressDef {
        address: 0x12D4,
        mask: 0x0008,
        shift: 3,
        max_value: 1,
    };

    /// PILOT AOA Slow indicator light (green)
    pub const PLT_AOA_SLOW: AddressDef = AddressDef {
        address: 0x12D4,
        mask: 0x0004,
        shift: 2,
        max_value: 1,
    };

    // ========== LANDING GEAR ==========
    /// PILOT Landing Gear Lever position
    pub const PLT_GEAR_LEVER: AddressDef = AddressDef {
        address: 0x1200,
        mask: 0x8000,
        shift: 15,
        max_value: 1,
    };

    /// PILOT Nose Gear Indicator (0.0 = up, 1.0 = down)
    pub const PLT_GEAR_NOSE_IND: AddressDef = AddressDef {
        address: 0x13A2,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Left Gear Indicator
    pub const PLT_GEAR_L_IND: AddressDef = AddressDef {
        address: 0x13A6,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Right Gear Indicator
    pub const PLT_GEAR_R_IND: AddressDef = AddressDef {
        address: 0x13AA,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Nose Gear Indicator as Light (binary)
    pub const PLT_GEAR_NOSE_IND_L: AddressDef = AddressDef {
        address: 0x12E2,
        mask: 0x0400,
        shift: 10,
        max_value: 1,
    };

    /// PILOT Left Gear Indicator as Light (binary)
    pub const PLT_GEAR_L_IND_L: AddressDef = AddressDef {
        address: 0x12E2,
        mask: 0x1000,
        shift: 12,
        max_value: 1,
    };

    /// PILOT Right Gear Indicator as Light (binary)
    pub const PLT_GEAR_R_IND_L: AddressDef = AddressDef {
        address: 0x12E2,
        mask: 0x4000,
        shift: 14,
        max_value: 1,
    };

    // ========== HOOK ==========
    /// PILOT Hook Extension Handle
    pub const PLT_HOOK_LEVER: AddressDef = AddressDef {
        address: 0x120A,
        mask: 0x0200,
        shift: 9,
        max_value: 1,
    };

    /// External Hook position (0.0 = up, 1.0 = down)
    pub const EXT_HOOK: AddressDef = AddressDef {
        address: 0x14B8,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    // ========== FLAPS ==========
    /// PILOT Flaps Lever position (0.0 - 1.0)
    pub const PLT_FLAPS_LEVER: AddressDef = AddressDef {
        address: 0x1212,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    /// PILOT Flaps Indicator (gauge position)
    pub const PLT_FLAPS_IND: AddressDef = AddressDef {
        address: 0x13B6,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };

    // ========== WEIGHT ON WHEELS ==========
    /// Weight ON Wheels - Nose Gear
    pub const EXT_WOW_NOSE: AddressDef = AddressDef {
        address: 0x143C,
        mask: 0x8000,
        shift: 15,
        max_value: 1,
    };

    /// Weight ON Wheels - Left Gear
    pub const EXT_WOW_LEFT: AddressDef = AddressDef {
        address: 0x1478,
        mask: 0x0200,
        shift: 9,
        max_value: 1,
    };

    /// Weight ON Wheels - Right Gear
    pub const EXT_WOW_RIGHT: AddressDef = AddressDef {
        address: 0x1478,
        mask: 0x0100,
        shift: 8,
        max_value: 1,
    };

    // ========== FUEL ==========
    /// PILOT Fuel Total Display (0-25000 lbs)
    pub const PLT_FUEL_TOTAL_DISP: AddressDef = AddressDef {
        address: 0x138A,
        mask: 0x7FFF,
        shift: 0,
        max_value: 25000,
    };

    // ========== RADAR ALTIMETER ==========
    /// PILOT Radar Altimeter Needle
    pub const PLT_RADARALTI_NEEDLE: AddressDef = AddressDef {
        address: 0x12FC,
        mask: 0xFFFF,
        shift: 0,
        max_value: 65535,
    };
}

/// Definition of a DCS-BIOS address with extraction parameters.
#[derive(Debug, Clone, Copy)]
pub struct AddressDef {
    /// Memory address in DCS-BIOS export
    pub address: u16,
    /// Bit mask to apply after reading
    pub mask: u16,
    /// Number of bits to shift right after masking
    pub shift: u8,
    /// Maximum value after extraction
    pub max_value: u16,
}

impl AddressDef {
    /// Extract a value from the memory buffer at this address.
    pub fn extract(&self, memory: &[u8]) -> Option<u16> {
        let offset = self.address as usize;
        if offset + 2 > memory.len() {
            return None;
        }

        // DCS-BIOS uses little-endian
        let raw = u16::from_le_bytes([memory[offset], memory[offset + 1]]);
        let masked = raw & self.mask;
        let shifted = masked >> self.shift;
        Some(shifted)
    }

    /// Extract and normalize to 0.0 - 1.0 range.
    pub fn extract_normalized(&self, memory: &[u8]) -> Option<f32> {
        self.extract(memory)
            .map(|v| v as f32 / self.max_value as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_full_word() {
        let mut memory = vec![0u8; 0x2000];
        // Set value at 0x1302 (PLT_AIRSPEED_NEEDLE)
        memory[0x1302] = 0x00;
        memory[0x1303] = 0x80; // 0x8000 = 32768 = 50%

        let value = F14Addresses::PLT_AIRSPEED_NEEDLE.extract(&memory);
        assert_eq!(value, Some(0x8000));

        let normalized = F14Addresses::PLT_AIRSPEED_NEEDLE.extract_normalized(&memory);
        assert!((normalized.unwrap() - 0.5).abs() < 0.01);
    }

    #[test]
    fn test_extract_bit_field() {
        let mut memory = vec![0u8; 0x2000];
        // Set gear lever bit at 0x1200, bit 15
        memory[0x1200] = 0x00;
        memory[0x1201] = 0x80; // bit 15 set = gear down

        let value = F14Addresses::PLT_GEAR_LEVER.extract(&memory);
        assert_eq!(value, Some(1));
    }
}
