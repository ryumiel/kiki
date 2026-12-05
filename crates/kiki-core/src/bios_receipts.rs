//! Completed DCS-BIOS address ranges observed on a local receiver.
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct BiosReceipts(Arc<Vec<AddressRange>>);

impl serde::Serialize for BiosReceipts {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.ranges().serialize(serializer)
    }
}

#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct AddressRange {
    pub first_address: u16,
    pub last_address: u16,
}

impl BiosReceipts {
    pub fn record(&mut self, first: u16, last: u16) {
        debug_assert!(first <= last);
        let start = self
            .0
            .partition_point(|range| u32::from(range.last_address) + 1 < u32::from(first));
        let Some(next) = self.0.get(start) else {
            Arc::make_mut(&mut self.0).push(AddressRange {
                first_address: first,
                last_address: last,
            });
            return;
        };
        if next.first_address <= first && next.last_address >= last {
            return;
        }
        let overlaps = self.0[start..]
            .partition_point(|range| u32::from(range.first_address) <= u32::from(last) + 1);
        let mut merged = AddressRange {
            first_address: first,
            last_address: last,
        };
        if overlaps > 0 {
            merged.first_address = merged.first_address.min(next.first_address);
            merged.last_address = merged
                .last_address
                .max(self.0[start + overlaps - 1].last_address);
        }
        Arc::make_mut(&mut self.0).splice(start..start + overlaps, [merged]);
    }

    pub fn ranges(&self) -> &[AddressRange] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_merge_at_edges_and_preserve_published_snapshots() {
        let mut seen = BiosReceipts::default();
        seen.record(10, 12);
        seen.record(20, 23);
        let earlier = seen.clone();
        seen.record(13, 20);
        seen.record(2, 3);
        seen.record(5, 5);
        seen.record(3, 10);
        seen.record(24, u16::MAX);
        seen.record(0, 1);
        seen.record(0, u16::MAX);
        assert_eq!(earlier.ranges().len(), 2);
        assert_eq!(
            seen.ranges(),
            &[AddressRange {
                first_address: 0,
                last_address: u16::MAX
            }]
        );
    }
}
