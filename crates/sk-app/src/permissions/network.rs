//! `packages/cli/network-rules.ts` reads these rules the same way.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HostRule {
    Any,
    Ip(IpAddr),
    /// A subnet whose address has no bits past its prefix.
    Net(IpAddr, u8),
    Name(String),
    /// Names at any depth under this one, not the name itself.
    Under(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PortRule(pub u16, pub u16);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AddressRule {
    pub host: HostRule,
    pub port: PortRule,
}

/// A destination as the app gave it: a name is lower case without a trailing dot, and an
/// IPv4-mapped IPv6 address is its IPv4 address.
#[cfg_attr(not(feature = "sockets"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum Dest<'a> {
    Ip(IpAddr),
    Name(&'a str),
}

impl AddressRule {
    pub fn parse(rule: &str) -> Option<AddressRule> {
        let (host, port) = match rule.strip_prefix('[') {
            Some(rest) => {
                let (inside, port) = rest.split_once("]:")?;
                (v6_host(inside)?, port)
            }
            None => {
                let (host, port) = rule.rsplit_once(':')?;
                (v4_or_name(host)?, port)
            }
        };
        Some(AddressRule {
            host,
            port: port_rule(port)?,
        })
    }

    #[cfg_attr(not(feature = "sockets"), allow(dead_code))]
    pub fn allows(&self, dest: Dest<'_>, port: u16) -> bool {
        let PortRule(low, high) = self.port;
        (low..=high).contains(&port)
            && match (&self.host, dest) {
                (HostRule::Any, _) => true,
                (HostRule::Ip(rule), Dest::Ip(ip)) => *rule == ip,
                (HostRule::Net(base, len), Dest::Ip(ip)) => in_net(*base, *len, ip),
                (HostRule::Name(rule), Dest::Name(name)) => rule == name,
                (HostRule::Under(rule), Dest::Name(name)) => name
                    .strip_suffix(rule.as_str())
                    .is_some_and(|head| head.len() > 1 && head.ends_with('.')),
                _ => false,
            }
    }
}

impl HostRule {
    fn contains(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Any, _) => true,
            (Self::Under(parent), Self::Name(child) | Self::Under(child)) => {
                (matches!(other, Self::Under(_)) && child == parent)
                    || child
                        .strip_suffix(parent.as_str())
                        .is_some_and(|p| p.ends_with('.'))
            }
            (Self::Net(base, len), Self::Ip(ip)) => in_net(*base, *len, *ip),
            (Self::Net(base, len), Self::Net(ip, bits)) => bits >= len && in_net(*base, *len, *ip),
            _ => self == other,
        }
    }

    fn ip_range(&self) -> Option<(bool, u128, u128)> {
        let (ip, len) = match *self {
            Self::Ip(ip) => (ip, if ip.is_ipv4() { 32 } else { 128 }),
            Self::Net(ip, len) => (ip, len),
            _ => return None,
        };
        let (base, bits) = match ip {
            IpAddr::V4(v) => (u128::from(u32::from(v)), 32),
            IpAddr::V6(v) => (u128::from(v), 128),
        };
        let mask = 1u128
            .checked_shl(bits - u32::from(len))
            .map_or(u128::MAX, |v| v - 1);
        Some((ip.is_ipv4(), base, base | mask))
    }
}

impl AddressRule {
    pub fn covered_by(&self, ceiling: &[Self]) -> bool {
        let mut boundaries = vec![self.port.0];
        for rule in ceiling {
            for cut in [Some(rule.port.0), rule.port.1.checked_add(1)]
                .into_iter()
                .flatten()
            {
                if cut > self.port.0 && cut <= self.port.1 {
                    boundaries.push(cut);
                }
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        boundaries.into_iter().all(|port| {
            let at_port = ceiling
                .iter()
                .filter(|r| r.port.0 <= port && port <= r.port.1);
            if at_port.clone().any(|r| r.host.contains(&self.host)) {
                return true;
            }
            let Some((v4, mut next, end)) = self.host.ip_range() else {
                return false;
            };
            let mut ranges: Vec<_> = at_port
                .filter_map(|r| r.host.ip_range())
                .filter(|r| r.0 == v4)
                .collect();
            ranges.sort_unstable();
            for (_, lo, hi) in ranges {
                if hi < next {
                    continue;
                }
                if lo > next {
                    return false;
                }
                if hi >= end {
                    return true;
                }
                next = hi + 1;
            }
            false
        })
    }

    #[cfg(feature = "sockets")]
    pub fn explicitly_allows_address(&self, target: &sk_net::Target, address: IpAddr) -> bool {
        let ip = address.to_canonical();
        match &target.host {
            sk_net::Host::Ip(literal) => {
                matches!(self.host, HostRule::Ip(_))
                    && self.allows(Dest::Ip(*literal), target.port)
                    && ip == literal.to_canonical()
            }
            sk_net::Host::Name(name) => {
                matches!(&self.host, HostRule::Name(n) if n == "localhost")
                    && self.allows(Dest::Name(name), target.port)
                    && ip.is_loopback()
            }
        }
    }
}

fn v6_host(inside: &str) -> Option<HostRule> {
    let (addr, prefix) = match inside.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (inside, None),
    };
    let ip: Ipv6Addr = addr.parse().ok()?;
    match (prefix, ip.to_ipv4_mapped()) {
        (Some(p), Some(v4)) => {
            let len = decimal(p).and_then(|l| l.checked_sub(96))?;
            net(IpAddr::V4(v4), &len.to_string(), 32)
        }
        (Some(p), None) => net(IpAddr::V6(ip), p, 128),
        (None, Some(v4)) => Some(HostRule::Ip(IpAddr::V4(v4))),
        (None, None) => Some(HostRule::Ip(IpAddr::V6(ip))),
    }
}

fn v4_or_name(host: &str) -> Option<HostRule> {
    if host == "*" {
        return Some(HostRule::Any);
    }
    if let Some(under) = host.strip_prefix("*.") {
        return name(under).map(HostRule::Under);
    }
    if let Some((addr, prefix)) = host.split_once('/') {
        let ip: Ipv4Addr = addr.parse().ok()?;
        return net(IpAddr::V4(ip), prefix, 32);
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(HostRule::Ip(IpAddr::V4(ip)));
    }
    name(host).map(HostRule::Name)
}

fn net(base: IpAddr, prefix: &str, most: u8) -> Option<HostRule> {
    let len = decimal(prefix)?;
    let len = u8::try_from(len).ok().filter(|l| *l <= most)?;
    (masked(base, len) == base).then_some(HostRule::Net(base, len))
}

fn masked(ip: IpAddr, len: u8) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => {
            let mask = u32::MAX.checked_shl(32 - u32::from(len)).unwrap_or(0);
            IpAddr::V4(Ipv4Addr::from(u32::from(v4) & mask))
        }
        IpAddr::V6(v6) => {
            let mask = u128::MAX.checked_shl(128 - u32::from(len)).unwrap_or(0);
            IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask))
        }
    }
}

fn in_net(base: IpAddr, len: u8, ip: IpAddr) -> bool {
    base.is_ipv4() == ip.is_ipv4() && masked(ip, len) == base
}

fn port_rule(port: &str) -> Option<PortRule> {
    if port == "*" {
        return Some(PortRule(1, u16::MAX));
    }
    let (low, high) = port.split_once('-').unwrap_or((port, port));
    let low = u16::try_from(decimal(low)?).ok().filter(|p| *p > 0)?;
    let high = u16::try_from(decimal(high)?).ok()?;
    (low <= high).then_some(PortRule(low, high))
}

/// Digits only, without a leading zero.
fn decimal(s: &str) -> Option<u32> {
    let plain = !s.is_empty() && s.len() <= 5 && s.bytes().all(|b| b.is_ascii_digit());
    if !plain || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

/// As sk-net reads a destination's name: lower case, one trailing dot dropped, LDH labels, and a
/// last label that is not a number.
fn name(s: &str) -> Option<String> {
    let s = s.strip_suffix('.').unwrap_or(s).to_ascii_lowercase();
    if s.is_empty() || s.len() > 253 {
        return None;
    }
    let labels_ok = s.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    let last = s.rsplit('.').next().unwrap_or_default();
    let numeric = last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()));
    (labels_ok && !numeric).then_some(s)
}

#[cfg(all(test, feature = "sockets"))]
mod tests {
    use super::*;
    use crate::json::{self, Json};

    /// The same table `packages/cli/test/network-rules.test.ts` runs against the CLI's reader.
    const CASES: &str = include_str!("network_rules.json");

    fn allowed(rules: &[AddressRule], host: &str, port: u16) -> bool {
        let t = sk_net::Target::parse(host, port).unwrap_or_else(|e| panic!("{host:?}: {e}"));
        let d = match &t.host {
            sk_net::Host::Ip(ip) => Dest::Ip(*ip),
            sk_net::Host::Name(n) => Dest::Name(n),
        };
        rules.iter().any(|r| r.allows(d, port))
    }

    fn strings(v: &Json) -> Vec<&str> {
        v.as_arr()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap())
            .collect()
    }

    #[test]
    fn grants_are_subsets_of_the_union_of_app_rules() {
        let rule = |s: &str| AddressRule::parse(s).unwrap();
        let ceiling = [
            "*.example.com:20-29",
            "*.example.com:30-39",
            "10.0.0.0/25:80",
            "10.0.0.128/25:80",
            "[fd00::/8]:42",
        ]
        .map(rule);
        for grant in [
            "x.example.com:25-33",
            "*.x.example.com:20-39",
            "10.0.0.0/24:80",
            "[fd01::1]:42",
        ] {
            assert!(rule(grant).covered_by(&ceiling), "{grant}");
        }
        for grant in [
            "example.com:25",
            "*.example.com:20-40",
            "badexample.com:29",
            "10.0.0.0/23:80",
            "*:42",
        ] {
            assert!(!rule(grant).covered_by(&ceiling), "{grant}");
        }
    }

    #[test]
    fn the_shared_table_reads_and_matches_as_the_cli_does() {
        let table = json::parse(CASES).unwrap();
        for rule in strings(table.get("malformed").unwrap()) {
            assert_eq!(AddressRule::parse(rule), None, "{rule:?} is malformed");
        }
        for host in strings(table.get("badHosts").unwrap()) {
            assert!(
                sk_net::Target::parse(host, 1).is_err(),
                "{host:?} is not a destination"
            );
        }
        for case in table.get("cases").unwrap().as_arr().unwrap() {
            let given = strings(case.get("rules").unwrap());
            let rules: Vec<AddressRule> =
                given.iter().filter_map(|r| AddressRule::parse(r)).collect();
            for (key, want) in [("allow", true), ("deny", false)] {
                for pair in case.get(key).unwrap().as_arr().unwrap() {
                    let pair = pair.as_arr().unwrap();
                    let host = pair[0].as_str().unwrap();
                    let port = pair[1].as_f64().unwrap() as u16;
                    assert_eq!(
                        allowed(&rules, host, port),
                        want,
                        "{given:?} and {host}:{port}"
                    );
                }
            }
        }
    }
}
