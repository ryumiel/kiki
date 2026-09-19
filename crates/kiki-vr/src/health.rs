use std::time::{Duration, Instant};

use crate::vr_bridge::VrHealthStatus;

const FRESHNESS: Duration = Duration::from_secs(5);

/// Monotonic cache for completed VR worker observations.
///
/// The worker alone writes samples. Reads only project elapsed time, so a
/// stopped worker cannot keep a historical observation fresh.
#[derive(Default)]
pub(crate) struct HealthCache {
    sample: Option<(VrHealthStatus, Instant)>,
}

impl HealthCache {
    pub(crate) fn observe(&mut self, mut status: VrHealthStatus, now: Instant) {
        status.snapshot_age_ms = Some(0);
        status.producer_alive = status.producer_available;
        self.sample = Some((status, now));
    }

    pub(crate) fn status_at(&self, now: Instant) -> VrHealthStatus {
        let Some((sample, observed_at)) = &self.sample else {
            return VrHealthStatus::default();
        };
        let elapsed = saturating_ms(now.saturating_duration_since(*observed_at));
        let mut status = sample.clone();
        status.snapshot_age_ms = status
            .snapshot_age_ms
            .map(|age| age.saturating_add(elapsed));
        status.last_payload_age_ms = status
            .last_payload_age_ms
            .map(|age| age.saturating_add(elapsed));
        status.last_publication_age_ms = status
            .last_publication_age_ms
            .map(|age| age.saturating_add(elapsed));
        status.producer_alive =
            status.producer_available && now.saturating_duration_since(*observed_at) < FRESHNESS;
        status
    }
}

fn saturating_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> VrHealthStatus {
        VrHealthStatus {
            producer_available: true,
            producer_alive: true,
            snapshot_age_ms: Some(0),
            last_payload_age_ms: Some(20),
            last_publication_age_ms: Some(10),
            consumer_liveness_known: false,
            consumer_alive: false,
        }
    }

    #[test]
    fn read_ages_observations_without_refreshing_the_worker_sample() {
        let base = Instant::now();
        let mut cache = HealthCache::default();
        cache.observe(sample(), base);

        let first = cache.status_at(base + Duration::from_millis(250));
        let later = cache.status_at(base + Duration::from_millis(750));

        assert_eq!(first.snapshot_age_ms, Some(250));
        assert_eq!(later.snapshot_age_ms, Some(750));
        assert_eq!(later.last_payload_age_ms, Some(770));
        assert_eq!(later.last_publication_age_ms, Some(760));
    }

    #[test]
    fn worker_observation_is_stale_at_exactly_five_seconds() {
        let base = Instant::now();
        let mut cache = HealthCache::default();
        cache.observe(sample(), base);

        assert!(
            cache
                .status_at(base + Duration::from_millis(4_999))
                .producer_alive
        );
        let stale = cache.status_at(base + Duration::from_millis(5_000));
        assert!(!stale.producer_alive);
        assert_eq!(stale.snapshot_age_ms, Some(5_000));
        assert_eq!(stale.last_publication_age_ms, Some(5_010));
    }

    #[test]
    fn fresh_idle_bridge_observation_is_alive_without_payload_or_publication() {
        let base = Instant::now();
        let mut cache = HealthCache::default();
        cache.observe(
            VrHealthStatus {
                producer_available: true,
                producer_alive: true,
                snapshot_age_ms: Some(0),
                last_payload_age_ms: None,
                last_publication_age_ms: None,
                consumer_liveness_known: false,
                consumer_alive: false,
            },
            base,
        );

        let status = cache.status_at(base + Duration::from_millis(250));
        assert!(status.producer_alive);
        assert_eq!(status.last_payload_age_ms, None);
        assert_eq!(status.last_publication_age_ms, None);
    }

    #[test]
    fn no_sample_is_unavailable_with_no_ages() {
        let status = HealthCache::default().status_at(Instant::now());
        assert!(!status.producer_available);
        assert!(!status.producer_alive);
        assert_eq!(status.snapshot_age_ms, None);
        assert_eq!(status.last_payload_age_ms, None);
        assert_eq!(status.last_publication_age_ms, None);
    }
}
