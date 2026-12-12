use std::future::{poll_fn, Future};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpSocket, TcpStream};

use crate::{resolve, Allow, Code, Error, Host, Result, Target};

/// How long an attempt runs alone before the next address is tried beside it.
pub(crate) const STAGGER: Duration = Duration::from_millis(250);

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ConnectOptions {
    /// A name, or an IP address (IPv6 with or without brackets, with an optional `%zone`).
    pub host: String,
    pub port: u16,
    /// Turns Nagle's algorithm off. Default `true`.
    pub no_delay: bool,
    /// Idle time before the first keep-alive probe; `None` sends none.
    pub keep_alive: Option<Duration>,
    /// For resolving and connecting together; `None` waits as long as the system does. Default 30 s.
    pub timeout: Option<Duration>,
    pub local_address: Option<IpAddr>,
    /// Filters each resolved address before any connection attempt.
    pub allow_address: Option<fn(IpAddr) -> bool>,
}

impl ConnectOptions {
    pub fn new(host: impl Into<String>, port: u16) -> ConnectOptions {
        ConnectOptions {
            host: host.into(),
            port,
            no_delay: true,
            keep_alive: None,
            timeout: Some(Duration::from_secs(30)),
            local_address: None,
            allow_address: None,
        }
    }
}

pub struct Stream {
    inner: Inner,
}

enum Inner {
    Tcp(TcpStream),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match &self.inner {
            Inner::Tcp(s) => s,
        }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.tcp().local_addr()
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.tcp().peer_addr()
    }

    pub fn set_no_delay(&self, on: bool) -> Result<()> {
        self.tcp()
            .set_nodelay(on)
            .map_err(|e| Error::io(&e, "setting TCP_NODELAY"))
    }

    pub fn set_keep_alive(&self, idle: Option<Duration>) -> Result<()> {
        keep_alive(socket2::SockRef::from(self.tcp()), idle)
    }

    #[cfg(unix)]
    pub(crate) fn raw(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        self.tcp().as_raw_fd()
    }

    #[cfg(windows)]
    pub(crate) fn raw(&self) -> std::os::windows::io::RawSocket {
        use std::os::windows::io::AsRawSocket;
        self.tcp().as_raw_socket()
    }
}

pub(crate) fn keep_alive(socket: socket2::SockRef<'_>, idle: Option<Duration>) -> Result<()> {
    let r = match idle {
        Some(time) => socket.set_tcp_keepalive(&socket2::TcpKeepalive::new().with_time(time)),
        None => socket.set_keepalive(false),
    };
    r.map_err(|e| Error::io(&e, "setting keep-alive"))
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().inner {
            Inner::Tcp(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().inner {
            Inner::Tcp(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().inner {
            Inner::Tcp(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().inner {
            Inner::Tcp(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// Connects as `options` say once `allow` lets the destination through; await it on the `sk-net`
/// thread ([`crate::spawn`]). A name's addresses are raced, IPv6 and IPv4 in turn.
pub async fn connect(options: ConnectOptions, allow: Allow) -> Result<Stream> {
    let target = Target::parse(&options.host, options.port)?;
    if !allow(&target) {
        return Err(Error::new(
            Code::Forbidden,
            format!(
                "connecting to {}:{} is not allowed",
                options.host, options.port
            ),
        ));
    }
    drop(allow);
    let local = options.local_address.map(|ip| ip.to_canonical());
    let tcp = establish(&options, &target, |addr| attempt(addr, local)).await?;
    let stream = Stream {
        inner: Inner::Tcp(tcp),
    };
    stream.set_no_delay(options.no_delay)?;
    if options.keep_alive.is_some() {
        stream.set_keep_alive(options.keep_alive)?;
    }
    Ok(stream)
}

/// The resolved addresses `allow` keeps. For a name, every way of ending with none is the same
/// error, so a caller cannot tell a name that does not resolve from one it may not reach.
fn allowed(
    resolved: Result<Vec<SocketAddr>>,
    target: &Target,
    allow: Option<fn(IpAddr) -> bool>,
) -> Result<Vec<SocketAddr>> {
    let Some(allow) = allow else {
        return resolved;
    };
    let kept: Vec<SocketAddr> = match (&target.host, resolved) {
        (_, Ok(addrs)) => addrs.into_iter().filter(|a| allow(a.ip())).collect(),
        (Host::Name(_), Err(_)) => Vec::new(),
        (Host::Ip(_), Err(e)) => return Err(e),
    };
    if !kept.is_empty() {
        return Ok(kept);
    }
    Err(match &target.host {
        Host::Name(name) => Error::new(
            Code::NotFound,
            format!("{name:?} does not resolve to an address this connection may use; check the name and the addresses the grant allows"),
        ),
        Host::Ip(ip) => Error::new(
            Code::Forbidden,
            format!("{ip} is outside the network grant; grant the address itself to reach it"),
        ),
    })
}

/// Resolves and races `attempt` over the addresses, all within `options.timeout`.
async fn establish<T, F, Fut>(options: &ConnectOptions, target: &Target, attempt: F) -> Result<T>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let work = async {
        let mut addrs = allowed(
            resolve::addresses(target).await,
            target,
            options.allow_address,
        )?;
        if let Some(local) = options.local_address.map(|ip| ip.to_canonical()) {
            addrs.retain(|a| a.is_ipv4() == local.is_ipv4());
            if addrs.is_empty() {
                return Err(Error::new(
                    Code::AddrNotAvailable,
                    format!(
                        "{} has no address of the family of localAddress {local}",
                        options.host
                    ),
                ));
            }
        }
        race_with(addrs, attempt).await
    };
    match options.timeout {
        Some(limit) => tokio::time::timeout(limit, work).await.map_err(|_| {
            Error::new(
                Code::TimedOut,
                format!(
                    "connecting to {}:{} took longer than {limit:?}",
                    options.host, options.port
                ),
            )
        })?,
        None => work.await,
    }
}

async fn attempt(addr: SocketAddr, local: Option<IpAddr>) -> Result<TcpStream> {
    let doing = format!("connecting to {addr}");
    let socket = if addr.is_ipv4() {
        TcpSocket::new_v4()
    } else {
        TcpSocket::new_v6()
    }
    .map_err(|e| Error::io(&e, &doing))?;
    if let Some(local) = local {
        socket
            .bind(SocketAddr::new(local, 0))
            .map_err(|e| Error::io(&e, &format!("binding to {local}")))?;
    }
    socket
        .connect(addr)
        .await
        .map_err(|e| Error::io(&e, &doing))
}

/// IPv6 and IPv4 in turn, starting with the family the resolver put first.
pub(crate) fn interleave(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first_v6 = addrs.first().is_some_and(SocketAddr::is_ipv6);
    let (mut lead, mut other): (Vec<_>, Vec<_>) =
        addrs.into_iter().partition(|a| a.is_ipv6() == first_v6);
    let mut out = Vec::with_capacity(lead.len() + other.len());
    lead.reverse();
    other.reverse();
    while !lead.is_empty() || !other.is_empty() {
        out.extend(lead.pop());
        out.extend(other.pop());
    }
    out
}

/// Starts an attempt per address, the next one [`STAGGER`] after the last or as soon as one
/// fails, as RFC 8305 says; the first to connect wins and the rest are dropped. All failing
/// answers the first error.
pub(crate) async fn race_with<T, F, Fut>(addrs: Vec<SocketAddr>, mut attempt: F) -> Result<T>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let order = interleave(addrs);
    let mut next = 0;
    let mut running: Vec<Pin<Box<Fut>>> = Vec::new();
    let mut first_error: Option<Error> = None;
    let mut failed = false;
    let timer = tokio::time::sleep(STAGGER);
    tokio::pin!(timer);
    poll_fn(|cx| loop {
        let start = next < order.len()
            && (failed || running.is_empty() || timer.as_mut().poll(cx).is_ready());
        failed = false;
        if start {
            running.push(Box::pin(attempt(order[next])));
            next += 1;
            timer.as_mut().reset(tokio::time::Instant::now() + STAGGER);
        }
        let mut i = 0;
        while i < running.len() {
            match running[i].as_mut().poll(cx) {
                Poll::Ready(Ok(v)) => return Poll::Ready(Ok(v)),
                Poll::Ready(Err(e)) => {
                    first_error.get_or_insert(e);
                    drop(running.remove(i));
                    failed = true;
                }
                Poll::Pending => i += 1,
            }
        }
        if running.is_empty() && next >= order.len() {
            return Poll::Ready(Err(first_error.take().unwrap_or_else(|| {
                Error::new(Code::NotFound, "there is no address to connect to")
            })));
        }
        if !start && !(failed && next < order.len()) {
            return Poll::Pending;
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn families_take_turns_from_the_one_the_resolver_put_first() {
        let a: Vec<SocketAddr> = ["[::1]:1", "[::2]:1", "10.0.0.1:1", "10.0.0.2:1", "[::3]:1"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        let got: Vec<String> = interleave(a).iter().map(ToString::to_string).collect();
        assert_eq!(
            got,
            ["[::1]:1", "10.0.0.1:1", "[::2]:1", "10.0.0.2:1", "[::3]:1"]
        );
    }

    #[test]
    fn an_address_that_never_answers_gives_way_to_the_next_after_the_stagger() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let live = server.local_addr().unwrap();
        let silent: SocketAddr = "[::1]:9".parse().unwrap();
        let started = Instant::now();
        let got = rt().block_on(race_with(vec![silent, live], |addr| async move {
            if addr == silent {
                std::future::pending::<()>().await;
            }
            TcpStream::connect(addr)
                .await
                .map_err(|e| Error::io(&e, "connecting"))
        }));
        let stream = got.expect("the second address connects");
        assert_eq!(stream.peer_addr().unwrap(), live);
        assert!(started.elapsed() >= STAGGER);
    }

    #[test]
    fn a_refused_address_starts_the_next_at_once() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let refused = closed.local_addr().unwrap();
        drop(closed);
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let live = server.local_addr().unwrap();
        let started = Instant::now();
        let got = rt().block_on(race_with(vec![refused, live], |addr| async move {
            if addr == refused {
                return Err(Error::new(Code::Refused, "refused"));
            }
            TcpStream::connect(addr)
                .await
                .map_err(|e| Error::io(&e, "connecting"))
        }));
        assert_eq!(got.unwrap().peer_addr().unwrap(), live);
        assert!(started.elapsed() < STAGGER);
    }

    #[test]
    fn an_attempt_failing_beside_a_waiting_one_starts_the_next_at_once() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let live = server.local_addr().unwrap();
        let silent: SocketAddr = "10.0.0.1:9".parse().unwrap();
        let failing: SocketAddr = "10.0.0.2:9".parse().unwrap();
        let started = Instant::now();
        let got = rt().block_on(race_with(vec![silent, failing, live], |addr| async move {
            if addr == silent {
                std::future::pending::<()>().await;
            }
            if addr == failing {
                return Err(Error::new(Code::HostUnreachable, "unreachable"));
            }
            TcpStream::connect(addr)
                .await
                .map_err(|e| Error::io(&e, "connecting"))
        }));
        assert_eq!(got.unwrap().peer_addr().unwrap(), live);
        let took = started.elapsed();
        assert!(took >= STAGGER && took < 2 * STAGGER, "{took:?}");
    }

    #[test]
    fn the_timeout_covers_an_attempt_that_never_ends() {
        let mut options = ConnectOptions::new("127.0.0.1", 9);
        options.timeout = Some(Duration::from_millis(50));
        let target = Target::parse(&options.host, options.port).unwrap();
        let got = rt().block_on(establish(&options, &target, |_| {
            std::future::pending::<Result<()>>()
        }));
        assert_eq!(got.unwrap_err().code, Code::TimedOut);
    }

    #[test]
    fn the_address_filter_runs_after_resolving_a_name_and_before_dialing() {
        let mut options = ConnectOptions::new("localhost", 443);
        options.allow_address = Some(|ip| !ip.to_canonical().is_loopback());
        let target = Target::parse(&options.host, options.port).unwrap();
        let got = rt().block_on(establish(&options, &target, |addr| async move {
            panic!("attempted to dial {addr} after the address filter denied it");
            #[allow(unreachable_code)]
            Ok(())
        }));
        assert_eq!(got.unwrap_err().code, Code::NotFound);
    }

    #[test]
    fn a_name_outside_the_grant_fails_as_a_name_that_does_not_resolve() {
        let target = Target::parse("intranet.example", 443).unwrap();
        let public: fn(IpAddr) -> bool = |ip| !ip.to_canonical().is_loopback();
        let private = allowed(
            Ok(vec!["127.0.0.1:443".parse().unwrap()]),
            &target,
            Some(public),
        );
        let missing = allowed(
            Err(Error::new(
                Code::NotFound,
                "resolving \"intranet.example\": not known",
            )),
            &target,
            Some(public),
        );
        assert_eq!(private.unwrap_err(), missing.unwrap_err());
    }

    #[test]
    fn a_local_address_leaves_out_the_other_family() {
        let mut options = ConnectOptions::new("::1", 9);
        options.local_address = Some("127.0.0.1".parse().unwrap());
        let target = Target::parse(&options.host, options.port).unwrap();
        let got = rt().block_on(establish(&options, &target, |_| async { Ok(()) }));
        assert_eq!(got.unwrap_err().code, Code::AddrNotAvailable);
    }

    #[test]
    fn every_address_failing_answers_the_first_error() {
        let a: Vec<SocketAddr> = vec!["127.0.0.1:1".parse().unwrap(), "[::1]:1".parse().unwrap()];
        let got = rt().block_on(race_with(a, |addr| async move {
            Err::<(), _>(Error::new(
                if addr.is_ipv4() {
                    Code::Refused
                } else {
                    Code::NetUnreachable
                },
                "no",
            ))
        }));
        assert_eq!(got.unwrap_err().code, Code::Refused);
    }
}
