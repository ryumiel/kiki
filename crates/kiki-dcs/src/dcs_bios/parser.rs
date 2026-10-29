use super::protocol::SYNC_BYTES;
use std::time::{Duration, Instant};

const MEMORY_SIZE: usize = 0x10000; // 64KB address space

pub struct DcsBiosParser {
    memory: Vec<u8>,
    observed: Vec<bool>,
    sync_state: SyncState,
    frame_address: u16,
    frame_length: u16,
    frame_bytes_read: u16,
    frame_observation_valid: bool,
    last_update: Instant,
    reset_gap: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SyncState {
    WaitingForSync,
    ReadingAddress,
    ReadingLength,
    ReadingData,
}

#[derive(Debug, Clone)]
pub struct ParsedUpdate {
    pub address: u16,
    pub data: Vec<u8>,
}

impl DcsBiosParser {
    pub fn new() -> Self {
        Self {
            memory: vec![0u8; MEMORY_SIZE],
            observed: vec![false; MEMORY_SIZE],
            sync_state: SyncState::WaitingForSync,
            frame_address: 0,
            frame_length: 0,
            frame_bytes_read: 0,
            frame_observation_valid: true,
            last_update: Instant::now(),
            reset_gap: Duration::from_secs(5),
        }
    }

    pub(crate) fn with_receipt_timeout(timeout: Duration) -> Self {
        Self {
            reset_gap: timeout,
            ..Self::new()
        }
    }

    pub fn memory(&self) -> &[u8] {
        &self.memory
    }

    /// Returns whether every byte in a range was received in completed updates
    /// since the most recent memory reset or receipt invalidation.
    pub fn has_observed_bytes(&self, address: u16, length: usize) -> bool {
        if length == 0 || self.last_update.elapsed() > self.reset_gap {
            return false;
        }

        let start = address as usize;
        let Some(end) = start.checked_add(length) else {
            return false;
        };
        if end > self.observed.len() {
            return false;
        }

        self.observed[start..end].iter().all(|observed| *observed)
    }

    /// Expire receipt provenance without changing the cockpit memory snapshot.
    /// A frame whose data began before expiry cannot establish a receipt when it
    /// completes after the next telemetry connection begins.
    pub fn invalidate_receipts(&mut self) {
        if matches!(
            self.sync_state,
            SyncState::ReadingLength | SyncState::ReadingData
        ) {
            self.frame_observation_valid = false;
        }
        self.observed.fill(false);
    }

    /// Establish receipts only for completed records retained after an identity change.
    pub(crate) fn retain_completed_updates(&mut self, updates: &[ParsedUpdate]) {
        let received = self.observed.clone();
        self.invalidate_receipts();
        for update in updates {
            let start = usize::from(update.address);
            if let Some(end) = start
                .checked_add(update.data.len())
                .filter(|end| *end <= self.observed.len())
            {
                self.observed[start..end].copy_from_slice(&received[start..end]);
            }
        }
    }

    pub fn process_bytes(&mut self, data: &[u8]) -> Vec<ParsedUpdate> {
        if !data.is_empty() && self.last_update.elapsed() > self.reset_gap {
            self.reset_memory();
        }

        let mut updates = Vec::new();
        let mut i = 0;

        while i < data.len() {
            match self.sync_state {
                SyncState::WaitingForSync => {
                    if i + 4 <= data.len() && data[i..i + 4] == SYNC_BYTES {
                        self.sync_state = SyncState::ReadingAddress;
                        self.frame_bytes_read = 0;
                        i += 4;
                    } else {
                        i += 1;
                    }
                }
                SyncState::ReadingAddress => {
                    if i + 2 <= data.len() {
                        self.frame_address = u16::from_le_bytes([data[i], data[i + 1]]);
                        self.frame_observation_valid = true;
                        self.sync_state = SyncState::ReadingLength;
                        i += 2;
                    } else {
                        break;
                    }
                }
                SyncState::ReadingLength => {
                    if i + 2 <= data.len() {
                        self.frame_length = u16::from_le_bytes([data[i], data[i + 1]]);
                        if self.frame_length == 0 {
                            self.sync_state = SyncState::WaitingForSync;
                        } else {
                            self.sync_state = SyncState::ReadingData;
                            self.frame_bytes_read = 0;
                        }
                        i += 2;
                    } else {
                        break;
                    }
                }
                SyncState::ReadingData => {
                    let remaining = (self.frame_length - self.frame_bytes_read) as usize;
                    let available = data.len() - i;
                    let to_read = remaining.min(available);

                    let start_addr =
                        (self.frame_address as usize) + (self.frame_bytes_read as usize);
                    if start_addr + to_read <= MEMORY_SIZE {
                        // A frame that is still being assembled must not combine
                        // new bytes with receipt state from its prior value.
                        self.observed[start_addr..start_addr + to_read].fill(false);
                        self.memory[start_addr..start_addr + to_read]
                            .copy_from_slice(&data[i..i + to_read]);
                    }

                    self.frame_bytes_read += to_read as u16;
                    i += to_read;

                    if self.frame_bytes_read >= self.frame_length {
                        let update_start = self.frame_address as usize;
                        let update_end = update_start + self.frame_length as usize;
                        if update_end <= MEMORY_SIZE {
                            if self.frame_observation_valid {
                                self.observed[update_start..update_end].fill(true);
                            }
                            updates.push(ParsedUpdate {
                                address: self.frame_address,
                                data: self.memory[update_start..update_end].to_vec(),
                            });
                        }

                        self.sync_state = SyncState::ReadingAddress;
                        self.frame_bytes_read = 0;
                    }
                }
            }
        }

        if !updates.is_empty() {
            self.last_update = Instant::now();
        }

        updates
    }

    pub fn parse_packet(&mut self, packet: &[u8]) -> Vec<ParsedUpdate> {
        if packet.len() >= 4 && packet[..4] == SYNC_BYTES {
            self.sync_state = SyncState::WaitingForSync;
            self.frame_address = 0;
            self.frame_length = 0;
            self.frame_bytes_read = 0;
        }
        self.process_bytes(packet)
    }

    pub fn reset_memory(&mut self) {
        if matches!(
            self.sync_state,
            SyncState::ReadingLength | SyncState::ReadingData
        ) {
            self.frame_observation_valid = false;
        }
        self.memory.fill(0);
        self.observed.fill(false);
    }

    pub fn set_reset_gap(&mut self, gap: Duration) {
        self.reset_gap = gap;
    }
}

impl Default for DcsBiosParser {
    fn default() -> Self {
        Self::new()
    }
}

impl kiki_core::comms::BiosMemorySource for DcsBiosParser {
    fn memory(&self) -> &[u8] {
        &self.memory
    }

    fn parse_packet(&mut self, data: &[u8]) {
        // Use fully-qualified call to disambiguate from the trait method
        let _ = DcsBiosParser::parse_packet(self, data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn malformed_traffic_does_not_refresh_receipt_freshness() {
        let mut parser = DcsBiosParser::new();
        parser.parse_packet(&[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 2, 0, 1, 0]);
        let previous = Instant::now() - Duration::from_secs(4);
        parser.last_update = previous;
        parser.parse_packet(&[0x55, 0x55, 0x55, 0x55, 0, 0, 0, 0, 1, 2]);
        assert_eq!(parser.last_update, previous);
        parser.last_update = Instant::now() - Duration::from_secs(6);
        assert!(!parser.has_observed_bytes(0x1200, 2));
        assert_eq!(parser.memory()[0x1200], 1);
    }

    #[test]
    fn test_parse_simple_frame() {
        let mut parser = DcsBiosParser::new();

        // Sync + address 0x1200 + length 4 + data [0x01, 0x02, 0x03, 0x04]
        let packet = [
            0x55, 0x55, 0x55, 0x55, // sync
            0x00, 0x12, // address 0x1200 (little-endian)
            0x04, 0x00, // length 4
            0x01, 0x02, 0x03, 0x04, // data
        ];

        let updates = parser.parse_packet(&packet);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].address, 0x1200);
        assert_eq!(updates[0].data, vec![0x01, 0x02, 0x03, 0x04]);

        assert_eq!(parser.memory[0x1200], 0x01);
        assert_eq!(parser.memory[0x1201], 0x02);
    }

    #[test]
    fn test_parse_multiple_frames() {
        let mut parser = DcsBiosParser::new();

        // Two frames in one packet
        let packet = [
            0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0xAA,
            0xBB, // frame 1: addr 0x1200, len 2
            0x02, 0x12, 0x02, 0x00, 0xCC, 0xDD, // frame 2: addr 0x1202, len 2
        ];

        let updates = parser.parse_packet(&packet);
        assert_eq!(updates.len(), 2);
        assert_eq!(parser.memory[0x1200], 0xAA);
        assert_eq!(parser.memory[0x1202], 0xCC);
    }

    #[test]
    fn test_parser_reset_after_gap() {
        let mut parser = DcsBiosParser::new();

        let first_packet = [0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0xAA, 0xBB];
        parser.parse_packet(&first_packet);
        assert_eq!(parser.memory()[0x1200], 0xAA);
        assert_eq!(parser.memory()[0x1201], 0xBB);
        assert!(parser.has_observed_bytes(0x1200, 2));

        parser.set_reset_gap(Duration::from_secs(5));
        parser.last_update = Instant::now() - Duration::from_secs(6);

        parser.process_bytes(&[]);
        assert_eq!(parser.memory()[0x1200], 0xAA);
        assert_eq!(parser.memory()[0x1201], 0xBB);

        let second_packet = [0x00, 0x13, 0x02, 0x00, 0xCC, 0xDD];
        parser.parse_packet(&second_packet);

        assert_eq!(parser.memory()[0x1200], 0x00);
        assert_eq!(parser.memory()[0x1201], 0x00);
        assert_eq!(parser.memory()[0x1300], 0xCC);
        assert_eq!(parser.memory()[0x1301], 0xDD);
        assert!(!parser.has_observed_bytes(0x1200, 2));
        assert!(parser.has_observed_bytes(0x1300, 2));
    }

    #[test]
    fn test_parser_no_reset_during_active_stream() {
        let mut parser = DcsBiosParser::new();
        parser.set_reset_gap(Duration::from_secs(5));

        let packet_one = [0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0x10, 0x20];
        let packet_two = [0x02, 0x12, 0x02, 0x00, 0x30, 0x40];

        parser.parse_packet(&packet_one);
        parser.parse_packet(&packet_two);

        assert_eq!(parser.memory()[0x1200], 0x10);
        assert_eq!(parser.memory()[0x1201], 0x20);
        assert_eq!(parser.memory()[0x1202], 0x30);
        assert_eq!(parser.memory()[0x1203], 0x40);
    }

    #[test]
    fn test_parser_reset_preserves_new_cycle_data() {
        let mut parser = DcsBiosParser::new();

        let first_packet = [0x55, 0x55, 0x55, 0x55, 0x00, 0x14, 0x02, 0x00, 0x11, 0x22];
        parser.parse_packet(&first_packet);

        parser.set_reset_gap(Duration::from_secs(5));
        parser.last_update = Instant::now() - Duration::from_secs(6);

        let second_packet = [0x01, 0x14, 0x02, 0x00, 0x33, 0x44];
        parser.parse_packet(&second_packet);

        assert_eq!(parser.memory()[0x1400], 0x00);
        assert_eq!(parser.memory()[0x1401], 0x33);
        assert_eq!(parser.memory()[0x1402], 0x44);
    }

    #[test]
    fn observed_bytes_require_a_complete_update_and_reset_clears_the_receipt() {
        let mut parser = DcsBiosParser::new();
        let header = [0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00];

        parser.parse_packet(&[header.as_slice(), &[0xAA]].concat());
        assert!(!parser.has_observed_bytes(0x1200, 2));

        parser.parse_packet(&[0xBB]);
        assert!(parser.has_observed_bytes(0x1200, 2));

        parser.reset_memory();
        assert_eq!(parser.memory()[0x1200], 0);
        assert_eq!(parser.memory()[0x1201], 0);
        assert!(!parser.has_observed_bytes(0x1200, 2));
    }

    #[test]
    fn partial_write_invalidates_previously_observed_range() {
        let mut parser = DcsBiosParser::new();
        let full_packet = [0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0xAA, 0xBB];
        parser.parse_packet(&full_packet);
        assert!(parser.has_observed_bytes(0x1200, 2));

        let partial_packet = [0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x02, 0x00, 0xCC];
        parser.parse_packet(&partial_packet);
        assert!(!parser.has_observed_bytes(0x1200, 2));
    }

    #[test]
    fn observed_bytes_reject_empty_overflow_and_out_of_range_queries() {
        let parser = DcsBiosParser::new();

        assert!(!parser.has_observed_bytes(0, 0));
        assert!(!parser.has_observed_bytes(u16::MAX, 2));
        assert!(!parser.has_observed_bytes(0, MEMORY_SIZE + 1));
    }

    fn begin_partial_four_byte_frame(parser: &mut DcsBiosParser) {
        parser.parse_packet(&[0x55, 0x55, 0x55, 0x55, 0xE2, 0x12, 0x04, 0x00, 0xAA, 0xBB]);
    }

    fn complete_four_byte_frame(parser: &mut DcsBiosParser) {
        parser.parse_packet(&[
            0x55, 0x55, 0x55, 0x55, 0xE2, 0x12, 0x04, 0x00, 0x11, 0x22, 0x33, 0x44,
        ]);
    }

    #[test]
    fn explicit_reset_does_not_certify_a_frame_started_before_reset() {
        let mut parser = DcsBiosParser::new();
        begin_partial_four_byte_frame(&mut parser);

        parser.reset_memory();
        parser.parse_packet(&[0xCC, 0xDD]);
        assert!(!parser.has_observed_bytes(0x12E2, 4));

        complete_four_byte_frame(&mut parser);
        assert!(parser.has_observed_bytes(0x12E2, 4));
    }

    #[test]
    fn gap_reset_does_not_certify_a_frame_started_before_reset() {
        let mut parser = DcsBiosParser::new();
        begin_partial_four_byte_frame(&mut parser);

        parser.set_reset_gap(Duration::from_secs(5));
        parser.last_update = Instant::now() - Duration::from_secs(6);
        parser.parse_packet(&[0xCC, 0xDD]);
        assert!(!parser.has_observed_bytes(0x12E2, 4));

        complete_four_byte_frame(&mut parser);
        assert!(parser.has_observed_bytes(0x12E2, 4));
    }

    #[test]
    fn expired_receipts_do_not_certify_a_frame_started_before_expiry() {
        let mut parser = DcsBiosParser::new();
        begin_partial_four_byte_frame(&mut parser);

        parser.invalidate_receipts();
        parser.parse_packet(&[0xCC, 0xDD]);

        assert_eq!(&parser.memory()[0x12E2..0x12E6], &[0xAA, 0xBB, 0xCC, 0xDD]);
        assert!(!parser.has_observed_bytes(0x12E2, 4));

        complete_four_byte_frame(&mut parser);
        assert!(parser.has_observed_bytes(0x12E2, 4));
    }

    fn assert_expired_prefix_does_not_certify_frame(prefix: &[u8], suffix: &[u8]) {
        let mut parser = DcsBiosParser::new();
        parser.parse_packet(prefix);

        parser.invalidate_receipts();
        parser.parse_packet(suffix);

        assert_eq!(
            &parser.memory()[0x1200..0x1206],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00]
        );
        assert!(!parser.has_observed_bytes(0x1200, 6));

        parser.parse_packet(&[
            0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00,
        ]);
        assert!(parser.has_observed_bytes(0x1200, 6));
    }

    #[test]
    fn expired_receipts_do_not_certify_header_or_address_prefixes() {
        assert_expired_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
        );
        assert_expired_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12],
            &[0x06, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
        );
    }

    fn assert_reset_prefix_does_not_certify_frame<F>(
        prefix: &[u8],
        suffix: &[u8],
        expected_old_frame_data: &[u8],
        reset: F,
    ) where
        F: FnOnce(&mut DcsBiosParser),
    {
        let mut parser = DcsBiosParser::new();
        parser.parse_packet(prefix);

        reset(&mut parser);
        let updates = parser.parse_packet(suffix);

        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].address, 0x1200);
        assert_eq!(updates[0].data, expected_old_frame_data);
        assert_eq!(&parser.memory()[0x1200..0x1206], expected_old_frame_data);
        assert!(!parser.has_observed_bytes(0x1200, 6));

        let recovery_updates = complete_six_byte_frame(&mut parser);
        assert_eq!(recovery_updates.len(), 1);
        assert_eq!(
            recovery_updates[0].data,
            [0x01, 0x00, 0x01, 0x00, 0x01, 0x00]
        );
        assert_eq!(
            &parser.memory()[0x1200..0x1206],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00]
        );
        assert!(parser.has_observed_bytes(0x1200, 6));
    }

    fn complete_six_byte_frame(parser: &mut DcsBiosParser) -> Vec<ParsedUpdate> {
        parser.parse_packet(&[
            0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00,
        ])
    }

    #[test]
    fn explicit_reset_does_not_certify_address_header_or_data_prefixes() {
        assert_reset_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12],
            &[0x06, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            DcsBiosParser::reset_memory,
        );
        assert_reset_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            DcsBiosParser::reset_memory,
        );
        assert_reset_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00, 0x01, 0x00],
            &[0x01, 0x00, 0x01, 0x00],
            &[0x00, 0x00, 0x01, 0x00, 0x01, 0x00],
            DcsBiosParser::reset_memory,
        );
    }

    #[test]
    fn gap_reset_does_not_certify_address_header_or_data_prefixes() {
        let reset_after_gap = |parser: &mut DcsBiosParser| {
            parser.set_reset_gap(Duration::from_secs(5));
            parser.last_update = Instant::now() - Duration::from_secs(6);
        };

        assert_reset_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12],
            &[0x06, 0x00, 0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            reset_after_gap,
        );
        assert_reset_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            &[0x01, 0x00, 0x01, 0x00, 0x01, 0x00],
            reset_after_gap,
        );
        assert_reset_prefix_does_not_certify_frame(
            &[0x55, 0x55, 0x55, 0x55, 0x00, 0x12, 0x06, 0x00, 0x01, 0x00],
            &[0x01, 0x00, 0x01, 0x00],
            &[0x00, 0x00, 0x01, 0x00, 0x01, 0x00],
            reset_after_gap,
        );
    }
}
