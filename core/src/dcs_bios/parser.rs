use super::protocol::SYNC_BYTES;

const MEMORY_SIZE: usize = 0x10000; // 64KB address space

pub struct DcsBiosParser {
    memory: Vec<u8>,
    sync_state: SyncState,
    frame_address: u16,
    frame_length: u16,
    frame_bytes_read: u16,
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
            sync_state: SyncState::WaitingForSync,
            frame_address: 0,
            frame_length: 0,
            frame_bytes_read: 0,
        }
    }

    pub fn memory(&self) -> &[u8] {
        &self.memory
    }

    pub fn process_bytes(&mut self, data: &[u8]) -> Vec<ParsedUpdate> {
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
                        self.memory[start_addr..start_addr + to_read]
                            .copy_from_slice(&data[i..i + to_read]);
                    }

                    self.frame_bytes_read += to_read as u16;
                    i += to_read;

                    if self.frame_bytes_read >= self.frame_length {
                        let update_start = self.frame_address as usize;
                        let update_end = update_start + self.frame_length as usize;
                        if update_end <= MEMORY_SIZE {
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

        updates
    }

    pub fn parse_packet(&mut self, packet: &[u8]) -> Vec<ParsedUpdate> {
        self.process_bytes(packet)
    }
}

impl Default for DcsBiosParser {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
