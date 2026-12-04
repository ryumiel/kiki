use std::net::{IpAddr, SocketAddr};

#[derive(Clone, Copy, Default)]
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

    #[cfg(any(target_os = "macos", target_os = "ios", test))]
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
}
