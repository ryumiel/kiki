use std::collections::BTreeMap;

/// Simulates DCS-BIOS MemoryMap address allocation.
pub struct MemoryMap {
    base_address: u16,
    pub last_address: u16,
    /// address -> allocated bit count (0..16)
    entries: BTreeMap<u16, u8>,
}

impl MemoryMap {
    pub fn new(base_address: u16) -> Self {
        let mut entries = BTreeMap::new();
        entries.insert(base_address, 0);
        Self {
            base_address,
            last_address: base_address,
            entries,
        }
    }

    pub fn bits_required(max_value: u32) -> u8 {
        if max_value == 0 {
            return 1;
        }
        let v = max_value as u64 + 1;
        let log2 = (v as f64).log2();
        log2.ceil() as u8
    }

    fn get_or_create(&mut self, address: u16) -> u8 {
        if let std::collections::btree_map::Entry::Vacant(e) = self.entries.entry(address) {
            e.insert(0);
            if address > self.last_address {
                self.last_address = address;
            }
        }
        *self.entries.get(&address).unwrap()
    }

    fn set_bits(&mut self, address: u16, bits: u8) {
        self.entries.insert(address, bits);
    }

    /// Allocate space for an integer with the given max_value.
    /// Returns (address, mask, shift_by, max_value).
    pub fn allocate_int(&mut self, max_value: u32) -> (u16, u16, u8, u32) {
        let bits = Self::bits_required(max_value);
        let mut address = self.base_address;
        loop {
            let allocated = self.get_or_create(address);
            if (16 - allocated) >= bits {
                let shift = allocated;
                let mask = ((1u32 << bits) - 1) << shift;
                self.set_bits(address, allocated + bits);
                return (address, mask as u16, shift, max_value);
            }
            address = address.wrapping_add(2);
        }
    }

    /// Allocate space for a string of max_length characters.
    /// Returns the starting address.
    pub fn allocate_string(&mut self, max_length: u16) -> u16 {
        // First character: must start at bit 0, scanning from lastAddress
        let first_addr = self.alloc_string_char(true);

        // Remaining characters
        for _ in 1..max_length {
            self.alloc_string_char(false);
        }

        first_addr
    }

    fn alloc_string_char(&mut self, first: bool) -> u16 {
        let mut address = self.last_address;
        loop {
            let allocated = self.get_or_create(address);
            let can_alloc = (16 - allocated) >= 8;
            let can_string = if first {
                allocated == 0
            } else {
                allocated == 0 || allocated == 8
            };
            if can_alloc && can_string {
                self.set_bits(address, allocated + 8);
                return address;
            }
            address = address.wrapping_add(2);
            // Create the entry so lastAddress advances
            self.get_or_create(address);
        }
    }
}
