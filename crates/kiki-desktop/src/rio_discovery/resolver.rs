use std::{
    net::{IpAddr, SocketAddr, SocketAddrV6},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum AddressHint {
    #[default]
    Absent,
    Address(IpAddr),
    Invalid,
}

impl AddressHint {
    pub(super) fn record(&mut self, key: &[u8], value: Option<&[u8]>) {
        if !key.eq_ignore_ascii_case(b"addr") {
            return;
        }
        *self = match (*self, value.and_then(|v| std::str::from_utf8(v).ok())) {
            (Self::Absent, Some(value)) => value
                .parse::<IpAddr>()
                .ok()
                .filter(|&ip| is_unicast(ip))
                .map_or(Self::Invalid, Self::Address),
            _ => Self::Invalid,
        };
    }

    pub(super) fn from_txt(mut bytes: &[u8]) -> Self {
        let mut hint = Self::Absent;
        while let Some((&length, rest)) = bytes.split_first() {
            let Some((property, remainder)) = rest.split_at_checked(usize::from(length)) else {
                return Self::Invalid;
            };
            bytes = remainder;
            match property.iter().position(|&byte| byte == b'=') {
                Some(separator) => {
                    hint.record(&property[..separator], Some(&property[separator + 1..]))
                }
                None => hint.record(property, None),
            }
        }
        hint
    }

    pub(super) fn select(
        self,
        candidates: impl IntoIterator<Item = SocketAddr>,
    ) -> Option<SocketAddr> {
        let mut selected = None;
        for address in candidates {
            if address.port() == 0
                || !is_unicast(address.ip())
                || matches!(address, SocketAddr::V6(ip) if ip.ip().is_unicast_link_local() && ip.scope_id() == 0)
            {
                continue;
            }

            match self {
                Self::Address(ip) if ip != address.ip() => continue,
                Self::Invalid => return None,
                _ => (),
            }

            if selected.is_some_and(|previous| previous != address) {
                return None;
            }
            selected = Some(address);
        }
        selected
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Target {
    pub(super) name: String,
    pub(super) port: u16,
}

impl Target {
    pub(super) fn new(name: &str, port: u16) -> Option<Self> {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        (port != 0 && name.ends_with(".local")).then_some(Self { name, port })
    }
}

pub(super) struct Records<T>(Vec<(T, Instant)>);

impl<T> Default for Records<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T: Eq> Records<T> {
    pub(super) fn update(&mut self, value: T, ttl: u32, now: Instant) {
        self.0
            .retain(|(old, expiry)| old != &value && now < *expiry);
        if ttl != 0 {
            self.0.push((value, now + Duration::from_secs(ttl.into())));
        }
    }

    fn live(&self, now: Instant) -> impl Iterator<Item = &T> {
        self.0
            .iter()
            .filter_map(move |(value, expiry)| (now < *expiry).then_some(value))
    }

    pub(super) fn unique(&self, now: Instant) -> Option<&T> {
        let mut values = self.live(now);
        let value = values.next()?;
        values.next().is_none().then_some(value)
    }
}

#[derive(Default)]
pub(super) struct AddressRecords {
    records: Records<IpAddr>,
    no_records: bool,
}

impl AddressRecords {
    pub(super) fn update(&mut self, ip: IpAddr, ttl: u32, now: Instant) {
        self.no_records = false;
        self.records.update(ip, ttl, now);
    }

    pub(super) fn reset(&mut self, no_records: bool) {
        *self = Self {
            no_records,
            ..Self::default()
        };
    }

    fn observed(&self, now: Instant) -> bool {
        self.no_records || self.records.live(now).next().is_some()
    }
}

#[derive(Default)]
pub(super) struct ServiceRecords {
    pub(super) targets: Records<Option<Target>>,
    pub(super) properties: Records<Vec<u8>>,
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct Route {
    pub(super) target: Target,
    properties: Vec<u8>,
}

impl ServiceRecords {
    pub(super) fn route(&self, now: Instant) -> Option<Route> {
        Some(Route {
            target: self.targets.unique(now)?.as_ref()?.clone(),
            properties: self.properties.unique(now)?.clone(),
        })
    }

    pub(super) fn endpoint(
        &self,
        route: &Route,
        addresses: [&AddressRecords; 2],
        interface: u32,
        now: Instant,
    ) -> Option<SocketAddr> {
        if self.targets.unique(now)?.as_ref()? != &route.target
            || self.properties.unique(now)? != &route.properties
        {
            return None;
        }
        let hint = AddressHint::from_txt(&route.properties);
        if hint == AddressHint::Absent && addresses.iter().any(|family| !family.observed(now)) {
            return None;
        }
        let port = route.target.port;
        hint.select(
            addresses
                .into_iter()
                .flat_map(|family| family.records.live(now))
                .map(|&ip| match ip {
                    IpAddr::V6(ip) if ip.is_unicast_link_local() => {
                        SocketAddr::V6(SocketAddrV6::new(ip, port, 0, interface))
                    }
                    ip => SocketAddr::new(ip, port),
                }),
        )
    }
}

fn is_unicast(ip: IpAddr) -> bool {
    !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_loopback()
        && match ip {
            IpAddr::V4(ip) => !ip.is_broadcast() && ip.octets()[0] != 0,
            IpAddr::V6(ip) => ip.to_ipv4_mapped().is_none(),
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn txt(entries: &[&str]) -> Vec<u8> {
        entries
            .iter()
            .flat_map(|entry| std::iter::once(entry.len() as u8).chain(entry.bytes()))
            .collect()
    }

    #[test]
    fn numeric_hint_selects_one_resolved_address_at_the_srv_port() {
        let ipv4 = "192.168.1.7:47751".parse().unwrap();
        let ipv6 = "[fe80::7%11]:47751".parse().unwrap();
        let ipv6_unscoped = "[fe80::7]:47751".parse().unwrap();
        assert_eq!(
            AddressHint::from_txt(&txt(&["version=1", "addr=192.168.1.7"]))
                .select([ipv6, ipv4, ipv4]),
            Some(ipv4)
        );
        assert_eq!(
            AddressHint::from_txt(&txt(&["ADDR=fe80:0:0::7"])).select([ipv4, ipv6_unscoped, ipv6]),
            Some(ipv6)
        );
        assert_eq!(
            AddressHint::from_txt(&txt(&["addr=fe80::7"])).select([ipv6_unscoped]),
            None
        );
    }

    #[test]
    fn invalid_conflicting_or_unmatched_records_have_no_candidate() {
        let ipv4 = "192.168.1.7:47751".parse().unwrap();
        for properties in [
            vec!["addr"],
            vec!["addr="],
            vec!["addr=rio.local."],
            vec!["addr=192.168.1.7:47751"],
            vec!["addr=fe80::7%11"],
            vec!["addr=224.0.0.1"],
            vec!["addr=0.0.0.0"],
            vec!["addr=192.168.1.8"],
            vec!["addr=192.168.1.7", "ADDR=192.168.1.8"],
            vec!["addr=192.168.1.7", "addr=192.168.1.7"],
        ] {
            assert_eq!(
                AddressHint::from_txt(&txt(&properties)).select([ipv4]),
                None,
                "{properties:?}"
            );
        }
        assert_eq!(AddressHint::from_txt(b"\x08addr=x").select([ipv4]), None);
    }

    #[test]
    fn legacy_without_hint_requires_a_single_distinct_endpoint() {
        let ipv4 = "192.168.1.7:7202".parse().unwrap();
        let ipv6 = "[fd00::7]:7202".parse().unwrap();
        let absent = AddressHint::from_txt(&txt(&["version=1"]));
        assert_eq!(absent.select([ipv4, ipv4]), Some(ipv4));
        assert_eq!(absent.select([ipv4, ipv6]), None);
        assert_eq!(absent.select([]), None);
    }

    #[test]
    fn record_sets_require_all_live_addresses_and_drop_stale_routes() {
        let now = Instant::now();
        let one_second_later = now + Duration::from_secs(1);
        let old: IpAddr = "192.168.1.7".parse().unwrap();
        let selected: IpAddr = "192.168.1.8".parse().unwrap();
        let other_family: IpAddr = "fe80::8".parse().unwrap();
        let mut ipv4 = AddressRecords::default();
        let mut ipv6 = AddressRecords::default();
        ipv4.update(old, 1, now);
        ipv4.update(selected, 15, now);
        let mut records = ServiceRecords::default();
        let initial = Target::new("rio.local.", 7202);
        let legacy = txt(&["version=1"]);
        records.targets.update(initial.clone(), 15, now);
        records.properties.update(legacy.clone(), 15, now);
        let old_route = records.route(now).unwrap();
        assert_eq!(records.endpoint(&old_route, [&ipv4, &ipv6], 11, now), None);
        assert_eq!(
            records.endpoint(&old_route, [&ipv4, &ipv6], 11, one_second_later),
            None
        );
        ipv6.update(other_family, 15, now);
        assert_eq!(
            records.endpoint(&old_route, [&ipv4, &ipv6], 11, one_second_later),
            None
        );
        ipv6.reset(true);
        assert_eq!(records.endpoint(&old_route, [&ipv4, &ipv6], 11, now), None);
        assert_eq!(
            records.endpoint(&old_route, [&ipv4, &ipv6], 11, one_second_later),
            Some("192.168.1.8:7202".parse().unwrap()),
        );

        let replacement_hint = txt(&["addr=192.168.1.8"]);
        records.properties.update(replacement_hint, 15, now);
        assert!(records.route(now).is_none());
        records.properties.update(legacy, 0, now);
        assert_eq!(records.endpoint(&old_route, [&ipv4, &ipv6], 11, now), None);
        let new_route = records.route(now).unwrap();
        assert_eq!(
            records.endpoint(&new_route, [&ipv4, &ipv6], 11, now),
            Some("192.168.1.8:7202".parse().unwrap()),
        );

        records
            .targets
            .update(Target::new("other.local.", 47751), 15, now);
        assert!(records.route(now).is_none());
        records.targets.update(initial, 0, now);
        assert_eq!(records.endpoint(&new_route, [&ipv4, &ipv6], 11, now), None);
        let route = records.route(now).unwrap();
        let mut refreshed = AddressRecords::default();
        let pending = AddressRecords::default();
        assert_eq!(
            records.endpoint(&route, [&refreshed, &pending], 11, now),
            None
        );
        refreshed.update(selected, 15, now);
        assert_eq!(
            records.endpoint(&route, [&refreshed, &pending], 11, now),
            Some("192.168.1.8:47751".parse().unwrap()),
        );
    }
}
