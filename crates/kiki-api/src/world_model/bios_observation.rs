use super::observations::ObservationTime;
use super::{WorldModel, SOURCE_DCS_BIOS};
use kiki_core::bios_receipts::{AddressRange, BiosReceipts};
use kiki_core::mission_context::Binding;

impl WorldModel {
    pub fn bios_receiver_ready(&mut self, receiver: &str, at: ObservationTime) {
        let mission = self.context.lifecycle.mission_id.clone();
        if !self
            .observations
            .matches_session(SOURCE_DCS_BIOS, receiver, mission.as_deref())
        {
            self.withdraw_f14_bios();
            let status = self.sources.entry(SOURCE_DCS_BIOS.into()).or_default();
            status.connected = true;
            status.stale = true;
            status.last_seen_at = None;
            self.observations
                .ready(SOURCE_DCS_BIOS, receiver, mission.as_deref(), at);
        }
    }

    pub fn bios_receiver_stopped(&mut self, receiver: &str, at: ObservationTime) {
        if self.observations.registration(SOURCE_DCS_BIOS) != Some(receiver) {
            return;
        }
        self.withdraw_f14_bios();
        self.observations.close(SOURCE_DCS_BIOS, at);
        let status = self.sources.entry(SOURCE_DCS_BIOS.into()).or_default();
        status.connected = false;
        status.stale = true;
        status.last_seen_at = None;
    }

    /// Only completed records advance the source clock or add an address range.
    pub fn observe_bios_records(
        &mut self,
        receiver: &str,
        binding: &Binding,
        receipts: BiosReceipts,
        completed: usize,
        at: ObservationTime,
    ) {
        if self.observations.registration(SOURCE_DCS_BIOS) != Some(receiver)
            || self.context.lifecycle.mission_id != binding.mission_id
        {
            return;
        }
        self.bios_receiver_ready(receiver, at);
        self.observations.set_bios_receipts(receiver, receipts);
        if completed > 0 {
            self.observations
                .receive(SOURCE_DCS_BIOS, receiver, "memory_record", None, at);
            let status = self.sources.entry(SOURCE_DCS_BIOS.into()).or_default();
            if !status.connected || status.stale || status.realtime_stale() {
                *self
                    .source_continuity
                    .entry(SOURCE_DCS_BIOS.into())
                    .or_default() += 1;
            }
            status.connected = true;
            status.stale = false;
            status.epoch = status.epoch.saturating_add(1);
            status.last_seen_at = Some(at.instant);
        }
    }

    pub fn bios_observed_ranges(&self) -> &[AddressRange] {
        self.observations
            .bios_ranges(self.context.lifecycle.mission_id.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_dcs::ingest::IngestCoordinator;
    use std::time::{Duration, Instant, UNIX_EPOCH};

    #[test]
    fn udp_replay_separates_record_receipts_ranges_and_local_socket_lifecycle() {
        let mut world = WorldModel::default();
        let mut ingest = IngestCoordinator::new(Default::default());
        let binding = world.context.lifecycle.binding();
        let instant = Instant::now();
        let at = |seconds| ObservationTime {
            wall: UNIX_EPOCH + Duration::from_secs(seconds),
            instant: instant + Duration::from_secs(seconds),
        };
        let send =
            |world: &mut WorldModel, ingest: &mut IngestCoordinator, receiver, packet: &[u8], t| {
                let completed = ingest.process_dcs_bios_packet(packet);
                world.observe_bios_records(
                    receiver,
                    &binding,
                    ingest.bios_receipts(),
                    completed,
                    at(t),
                );
            };

        world.bios_receiver_ready("udp-1", at(0));
        let a = [0x55, 0x55, 0x55, 0x55, 63, 0, 2, 0, 0, 0];
        let b = [0x55, 0x55, 0x55, 0x55, 0xff, 0xff, 1, 0, 9];
        send(&mut world, &mut ingest, "udp-1", &a, 1);
        send(&mut world, &mut ingest, "udp-1", &b, 2);
        send(&mut world, &mut ingest, "udp-1", &a[..4], 3);
        let ranges = world.bios_observed_ranges();
        assert_eq!(
            ranges,
            vec![
                AddressRange {
                    first_address: 63,
                    last_address: 64
                },
                AddressRange {
                    first_address: 65535,
                    last_address: 65535
                }
            ]
        );
        let first = &world.observations.current()[SOURCE_DCS_BIOS];
        assert_eq!(first["last"]["memory_record"]["received_at_ms"], 2000);
        assert!(first["last"]["memory_record"].get("game_time").is_none());
        assert!(first["interrupted_at_ms"].is_null());

        // A quiet stream makes current gauge projections stale. It does not
        // undo the session's recorded observations or close the local socket.
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at =
            Some(instant - Duration::from_secs(10));
        ingest.expire_projection();
        send(&mut world, &mut ingest, "udp-1", &b, 3);
        assert_eq!(world.bios_observed_ranges().len(), 2);

        world.context.lifecycle.player_revision += 1;
        send(&mut world, &mut ingest, "udp-1", &b, 3);
        assert_eq!(world.bios_observed_ranges().len(), 2);
        assert!(world.observations.current()[SOURCE_DCS_BIOS]["interrupted_at_ms"].is_null());

        world.bios_receiver_stopped("udp-1", at(4));
        assert!(world.bios_observed_ranges().is_empty());
        ingest.restart_receiver();
        world.bios_receiver_ready("udp-2", at(14));
        assert_eq!(
            world.observations.current()[SOURCE_DCS_BIOS]["last"],
            serde_json::json!({})
        );
        send(&mut world, &mut ingest, "udp-2", &b, 15);
        assert_eq!(
            world.bios_observed_ranges(),
            vec![AddressRange {
                first_address: 65535,
                last_address: 65535
            }]
        );
        let ledger = serde_json::to_value(&world.observations).unwrap();
        let historical_ranges = ledger[SOURCE_DCS_BIOS]["history"][0]["bios_observed_ranges"]
            .as_array()
            .unwrap();
        assert_eq!(historical_ranges.len(), 2);
        assert_eq!(
            historical_ranges[0],
            serde_json::json!({"first_address": 63, "last_address": 64})
        );
        assert_eq!(
            ledger[SOURCE_DCS_BIOS]["current"]["bios_observed_ranges"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            ledger[SOURCE_DCS_BIOS]["history"][0]["interruption_duration_ms"],
            10000
        );
        assert!(WorldModel::default()
            .observations
            .current()
            .get(SOURCE_DCS_BIOS)
            .is_none());
    }
}
