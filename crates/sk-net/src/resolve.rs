use std::net::{IpAddr, SocketAddr, SocketAddrV6};

use crate::{Code, Error, Host, Result, Target};

/// The addresses to try, in the resolver's order.
pub(crate) async fn addresses(target: &Target) -> Result<Vec<SocketAddr>> {
    addresses_with(target, lookup).await
}

type Lookup = fn(&str, u16) -> Result<Vec<SocketAddr>>;

async fn addresses_with(target: &Target, lookup: Lookup) -> Result<Vec<SocketAddr>> {
    match &target.host {
        Host::Ip(IpAddr::V6(ip)) => {
            let scope = match &target.zone {
                Some(zone) => scope_id(zone)?,
                None => 0,
            };
            Ok(vec![SocketAddr::V6(SocketAddrV6::new(
                *ip,
                target.port,
                0,
                scope,
            ))])
        }
        Host::Ip(ip) => Ok(vec![SocketAddr::new(*ip, target.port)]),
        Host::Name(name) => {
            let asked = if target.absolute {
                format!("{name}.")
            } else {
                name.clone()
            };
            let port = target.port;
            let found = tokio::task::spawn_blocking(move || lookup(&asked, port))
                .await
                .map_err(|_| Error::new(Code::Other, "the resolver's thread failed"))??;
            let mut out: Vec<SocketAddr> = Vec::with_capacity(found.len());
            for a in found {
                if !out.contains(&a) {
                    out.push(a);
                }
            }
            if out.is_empty() {
                return Err(Error::new(
                    Code::NotFound,
                    format!("{name:?} has no addresses"),
                ));
            }
            Ok(out)
        }
    }
}

fn scope_id(zone: &str) -> Result<u32> {
    if let Ok(n) = zone.parse::<u32>() {
        return Ok(n);
    }
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(zone)
            .map_err(|_| Error::new(Code::Invalid, "a zone with a NUL"))?;
        // SAFETY: a NUL-terminated string that lives across the call.
        let index = unsafe { libc::if_nametoindex(c.as_ptr()) };
        if index != 0 {
            return Ok(index);
        }
    }
    Err(Error::new(
        Code::Invalid,
        format!("there is no network interface {zone:?}; give the zone as the interface's index"),
    ))
}

/// The system's resolver, through getaddrinfo itself: std keeps only the message of its error,
/// which loses `EAI_AGAIN` from `EAI_NONAME`.
#[cfg(unix)]
fn lookup(name: &str, port: u16) -> Result<Vec<SocketAddr>> {
    use std::ffi::{CStr, CString};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4};

    let c = CString::new(name).map_err(|_| Error::new(Code::Invalid, "a host name with a NUL"))?;
    // SAFETY: an all-zero addrinfo is the empty hints C expects.
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = libc::AF_UNSPEC;
    hints.ai_socktype = libc::SOCK_STREAM;
    let mut list: *mut libc::addrinfo = std::ptr::null_mut();
    // SAFETY: valid strings and hints; the list is freed below.
    let rc = unsafe { libc::getaddrinfo(c.as_ptr(), std::ptr::null(), &hints, &mut list) };
    if rc != 0 {
        if rc == libc::EAI_SYSTEM {
            return Err(Error::io(
                &std::io::Error::last_os_error(),
                &format!("resolving {name:?}"),
            ));
        }
        // SAFETY: gai_strerror returns a static string.
        let why = unsafe { CStr::from_ptr(libc::gai_strerror(rc)) }.to_string_lossy();
        let code = if rc == libc::EAI_AGAIN {
            Code::TryAgain
        } else {
            Code::NotFound
        };
        return Err(Error::new(code, format!("resolving {name:?}: {why}")));
    }
    let mut out = Vec::new();
    let mut cursor = list;
    while !cursor.is_null() {
        // SAFETY: a node of the list getaddrinfo returned.
        let ai = unsafe { &*cursor };
        cursor = ai.ai_next;
        if ai.ai_addr.is_null() {
            continue;
        }
        match ai.ai_family {
            libc::AF_INET => {
                // SAFETY: an AF_INET address is a sockaddr_in.
                let sin = unsafe { &*ai.ai_addr.cast::<libc::sockaddr_in>() };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                out.push(SocketAddr::V4(SocketAddrV4::new(ip, port)));
            }
            libc::AF_INET6 => {
                // SAFETY: an AF_INET6 address is a sockaddr_in6.
                let sin6 = unsafe { &*ai.ai_addr.cast::<libc::sockaddr_in6>() };
                let ip = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                out.push(SocketAddr::V6(SocketAddrV6::new(
                    ip,
                    port,
                    0,
                    sin6.sin6_scope_id,
                )));
            }
            _ => {}
        }
    }
    // SAFETY: the list getaddrinfo allocated, freed once.
    unsafe { libc::freeaddrinfo(list) };
    Ok(out)
}

/// std's resolver keeps the WSA error, which tells "no such name" from "try again".
#[cfg(windows)]
fn lookup(name: &str, port: u16) -> Result<Vec<SocketAddr>> {
    use std::net::ToSocketAddrs;
    (name, port)
        .to_socket_addrs()
        .map(Iterator::collect)
        .map_err(|e| Error::io(&e, &format!("resolving {name:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(lookup: Lookup) -> Result<Vec<SocketAddr>> {
        resolve_host("plc.plant.invalid", lookup)
    }

    fn resolve_host(host: &str, lookup: Lookup) -> Result<Vec<SocketAddr>> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let target = Target::parse(host, 502).unwrap();
        rt.block_on(addresses_with(&target, lookup))
    }

    #[test]
    fn a_name_without_addresses_is_not_found_and_repeats_are_tried_once() {
        assert_eq!(
            resolve(|_, _| Ok(Vec::new())).unwrap_err().code,
            Code::NotFound
        );
        let answer = resolve(|_, port| {
            let a = SocketAddr::from(([10, 0, 0, 1], port));
            let b = SocketAddr::from(([10, 0, 0, 2], port));
            Ok(vec![a, b, a])
        });
        assert_eq!(
            answer.unwrap(),
            [
                SocketAddr::from(([10, 0, 0, 1], 502)),
                SocketAddr::from(([10, 0, 0, 2], 502))
            ]
        );
        let failed = resolve(|_, _| Err(Error::new(Code::TryAgain, "later")));
        assert_eq!(failed.unwrap_err().code, Code::TryAgain);
    }

    #[test]
    fn an_absolute_name_reaches_the_resolver_with_its_dot_and_a_relative_one_without() {
        let asked = |host| {
            resolve_host(host, |name, _| Err(Error::new(Code::Other, name)))
                .unwrap_err()
                .detail
        };
        assert_eq!(asked("Broker.Example.COM."), "broker.example.com.");
        assert_eq!(asked("broker"), "broker");
    }
}
