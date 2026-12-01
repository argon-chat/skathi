use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::{Code, Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Host {
    /// An IPv4-mapped IPv6 address is held as the IPv4 address.
    Ip(IpAddr),
    /// Lower case, without a trailing dot.
    Name(String),
}

/// Where a connection goes, as given and before any name is resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub host: Host,
    pub port: u16,
    /// The zone of a link-local IPv6 address (`eth0`, `12`); permissions do not look at it.
    pub zone: Option<String>,
    /// The name ended with a dot: the resolver gets it with the dot, so no search domain is tried.
    pub(crate) absolute: bool,
}

impl Target {
    /// A host that a strict parser reads as an IP address is one; anything else must be a name of
    /// letters, digits, hyphens and dots, so `127.1` or `0x7f.1` is refused rather than left to the resolver.
    pub fn parse(host: &str, port: u16) -> Result<Target> {
        let invalid = |why: &str| Error::new(Code::Invalid, format!("{host:?} {why}"));
        // Linux and macOS connect `0.0.0.0` and `::` to this machine, past any rule for loopback.
        let unspecified = || {
            invalid("is the unspecified address, not a destination; connect to 127.0.0.1 or ::1")
        };
        if port == 0 {
            return Err(Error::new(
                Code::Invalid,
                "port 0 is not a port to connect to",
            ));
        }
        let bracketed = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
        let (ip, zone) = match bracketed.unwrap_or(host).split_once('%') {
            Some((ip, zone)) => (ip, Some(zone)),
            None => (bracketed.unwrap_or(host), None),
        };
        if let Ok(v6) = ip.parse::<Ipv6Addr>() {
            let zone = match zone {
                Some(z)
                    if !z.is_empty()
                        && z.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) =>
                {
                    Some(z.to_string())
                }
                Some(_) => {
                    return Err(invalid("has a zone that is not an interface name or index"))
                }
                None => None,
            };
            if v6.is_unspecified() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_unspecified()) {
                return Err(unspecified());
            }
            return Ok(match v6.to_ipv4_mapped() {
                Some(v4) => Target {
                    host: Host::Ip(IpAddr::V4(v4)),
                    port,
                    zone: None,
                    absolute: false,
                },
                None => Target {
                    host: Host::Ip(IpAddr::V6(v6)),
                    port,
                    zone,
                    absolute: false,
                },
            });
        }
        if bracketed.is_some() || zone.is_some() {
            return Err(invalid("is not an IPv6 address"));
        }
        if let Ok(v4) = host.parse::<Ipv4Addr>() {
            if v4.is_unspecified() {
                return Err(unspecified());
            }
            return Ok(Target {
                host: Host::Ip(IpAddr::V4(v4)),
                port,
                zone: None,
                absolute: false,
            });
        }
        match name(host) {
            Some(name) => Ok(Target {
                host: Host::Name(name),
                port,
                zone: None,
                absolute: host.ends_with('.'),
            }),
            None => Err(invalid(
                "is neither an IP address nor a host name of letters, digits, hyphens and dots (write other names in punycode)",
            )),
        }
    }
}

/// `s` as a host name: lower case, one trailing dot dropped, labels of letters, digits and hyphens,
/// and a last label that is not a number, which a resolver would read as part of an address.
pub(crate) fn name(s: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn host(s: &str) -> Option<Host> {
        Target::parse(s, 80).ok().map(|t| t.host)
    }

    #[test]
    fn an_address_is_parsed_strictly_and_a_name_is_normalised() {
        assert_eq!(
            host("192.168.1.50"),
            Some(Host::Ip("192.168.1.50".parse().unwrap()))
        );
        assert_eq!(
            host("[fe80::1]"),
            Some(Host::Ip("fe80::1".parse().unwrap()))
        );
        assert_eq!(
            host("::ffff:192.168.1.50"),
            Some(Host::Ip("192.168.1.50".parse().unwrap()))
        );
        assert_eq!(
            host("Broker.Example.COM."),
            Some(Host::Name("broker.example.com".into()))
        );
        for bad in [
            "127.1",
            "0x7f.1",
            "2130706433",
            "0x7f",
            "1.2.3.04",
            "a..b",
            "-",
            "0.0.0.0",
            "[::]",
            "::ffff:0.0.0.0",
            "exa mple.com",
            "bücher.de",
            "[broker]",
            "broker%eth0",
            "",
            ".",
        ] {
            assert_eq!(host(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_zone_stays_with_the_address_and_port_zero_is_refused() {
        let t = Target::parse("fe80::1%eth0", 502).unwrap();
        assert_eq!(
            (t.host, t.zone.as_deref()),
            (Host::Ip("fe80::1".parse().unwrap()), Some("eth0"))
        );
        assert!(Target::parse("fe80::1%", 502).is_err());
        assert!(Target::parse("10.0.0.1", 0).is_err());
    }
}
