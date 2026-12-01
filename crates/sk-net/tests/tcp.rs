//! Every peer is a plain `std::net` server on a thread of its own, on loopback.

use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use sk_net::{
    Code, ConnectOptions, Ended, Host, Opened, Reply, Result, Socket, Target, CHUNK, READ_AHEAD,
};

const WAIT: Duration = Duration::from_secs(15);

fn later<T: Send + 'static>(f: impl FnOnce(Reply<T>)) -> mpsc::Receiver<Result<T>> {
    let (tx, rx) = mpsc::channel();
    f(Box::new(move |r| {
        let _ = tx.send(r);
    }));
    rx
}

fn call<T: Send + 'static>(f: impl FnOnce(Reply<T>)) -> Result<T> {
    later(f).recv_timeout(WAIT).expect("sk-net answers")
}

fn ended() -> (Ended, mpsc::Receiver<Result<()>>) {
    let (tx, rx) = mpsc::channel();
    (
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
        rx,
    )
}

fn connect_with(options: ConnectOptions) -> (Result<Opened>, mpsc::Receiver<Result<()>>) {
    let (end, rx) = ended();
    let opened = call(|reply| {
        sk_net::open(options, Box::new(|_| true), end, reply).unwrap();
    });
    (opened, rx)
}

/// A server that takes one connection and hands it to `peer`.
fn serve(peer: impl FnOnce(TcpStream) + Send + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        peer(stream);
    });
    port
}

fn open(port: u16) -> (Socket, mpsc::Receiver<Result<()>>) {
    let (opened, end) = connect_with(ConnectOptions::new("127.0.0.1", port));
    (opened.expect("connects").socket, end)
}

fn read_all(socket: &Socket) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let chunk = call(|r| socket.read(r)).expect("reads");
        assert!(chunk.len() <= CHUNK);
        if chunk.is_empty() {
            return out;
        }
        out.extend(chunk);
    }
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + i / 251) as u8).collect()
}

#[test]
fn small_writes_and_large_ones_arrive_whole_and_in_order() {
    let (tx, rx) = mpsc::channel();
    let port = serve(move |mut peer| {
        let mut got = Vec::new();
        peer.read_to_end(&mut got).unwrap();
        tx.send(got.clone()).unwrap();
        for piece in got.chunks(1000) {
            peer.write_all(piece).unwrap();
        }
    });
    let (socket, end) = open(port);
    let mut sent = Vec::new();
    for i in 0..200u8 {
        let piece = vec![i; usize::from(i) + 1];
        sent.extend(&piece);
        call(|r| socket.write(piece, r)).unwrap();
    }
    let big = pattern(700_000);
    sent.extend(&big);
    call(|r| socket.write(big, r)).unwrap();
    call(|r| socket.shutdown(r)).unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), sent);
    assert_eq!(read_all(&socket), sent);
    assert_eq!(end.recv_timeout(WAIT).unwrap(), Ok(()));
}

#[test]
fn after_our_fin_the_peer_still_answers() {
    let port = serve(|mut peer| {
        let mut got = Vec::new();
        peer.read_to_end(&mut got).unwrap();
        peer.write_all(b"got ").unwrap();
        peer.write_all(&got).unwrap();
    });
    let (socket, end) = open(port);
    call(|r| socket.write(b"request".to_vec(), r)).unwrap();
    call(|r| socket.shutdown(r)).unwrap();
    let late = call(|r| socket.write(b"x".to_vec(), r)).unwrap_err();
    assert_eq!(late.code, Code::Pipe);
    assert_eq!(read_all(&socket), b"got request");
    assert_eq!(end.recv_timeout(WAIT).unwrap(), Ok(()));
}

#[test]
fn a_reset_fails_the_read_and_ends_the_socket_with_it() {
    let port = serve(|peer| {
        socket2::SockRef::from(&peer)
            .set_linger(Some(Duration::ZERO))
            .unwrap();
        thread::sleep(Duration::from_millis(100));
        drop(peer);
    });
    let (socket, end) = open(port);
    let e = call(|r| socket.read(r)).unwrap_err();
    assert_eq!(e.code, Code::Reset);
    assert_eq!(
        end.recv_timeout(WAIT).unwrap().unwrap_err().code,
        Code::Reset
    );
    assert_eq!(
        call(|r| socket.write(b"x".to_vec(), r)).unwrap_err().code,
        Code::Reset
    );
}

#[test]
fn close_ends_a_write_the_peer_never_reads() {
    let (hold_tx, hold_rx) = mpsc::channel::<()>();
    let port = serve(move |peer| {
        let _ = hold_rx.recv_timeout(WAIT);
        drop(peer);
    });
    let (socket, end) = open(port);
    // The system takes megabytes before it holds a write up; write until one is.
    let mut taken = 0;
    let write = loop {
        let w = later(|r| socket.write(vec![0; 1 << 20], r));
        match w.recv_timeout(Duration::from_millis(300)) {
            Ok(r) => r.unwrap(),
            Err(_) => break w,
        }
        taken += 1;
        assert!(taken < 4096, "the peer's side never filled");
    };
    let reading = later(|r| socket.read(r));
    call(|r| socket.close(r)).unwrap();
    assert_eq!(
        write.recv_timeout(WAIT).unwrap().unwrap_err().code,
        Code::Canceled
    );
    assert_eq!(
        reading.recv_timeout(WAIT).unwrap().unwrap_err().code,
        Code::Canceled
    );
    assert_eq!(end.recv_timeout(WAIT).unwrap(), Ok(()));
    assert_eq!(call(|r| socket.close(r)), Ok(()));
    drop(hold_tx);
}

#[test]
fn reading_can_stop_while_writing_goes_on() {
    let (tx, rx) = mpsc::channel();
    let port = serve(move |mut peer| {
        let flood = thread::spawn({
            let mut peer = peer.try_clone().unwrap();
            move || while peer.write_all(&[1; 4096]).is_ok() {}
        });
        let mut got = [0; 5];
        peer.read_exact(&mut got).unwrap();
        tx.send(got).unwrap();
        peer.shutdown(Shutdown::Both).unwrap();
        flood.join().unwrap();
    });
    let (socket, _end) = open(port);
    assert!(!call(|r| socket.read(r)).unwrap().is_empty());
    socket.stop_reading();
    assert_eq!(call(|r| socket.read(r)).unwrap(), b"");
    call(|r| socket.write(b"hello".to_vec(), r)).unwrap();
    assert_eq!(&rx.recv_timeout(WAIT).unwrap(), b"hello");
}

#[test]
fn a_closed_port_refuses() {
    // Bound and not listening keeps the port ours on Linux and Windows, which refuse a connect to
    // it; macOS lets that connect hang, so there the port is freed and another program could take it.
    let held = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
    held.bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into())
        .unwrap();
    let port = held.local_addr().unwrap().as_socket().unwrap().port();
    if cfg!(target_os = "macos") {
        drop(held);
    }
    let (opened, _) = connect_with(ConnectOptions::new("127.0.0.1", port));
    assert_eq!(opened.err().unwrap().code, Code::Refused);
}

#[test]
fn the_peer_is_held_back_while_nothing_reads_and_goes_on_once_something_does() {
    let (tx, rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let port = serve(move |mut peer| {
        peer.set_nonblocking(true).unwrap();
        let block = [7u8; 64 << 10];
        let mut sent = 0usize;
        let mut stalled_since = None;
        loop {
            match peer.write(&block) {
                Ok(n) => {
                    sent += n;
                    stalled_since = None;
                    assert!(sent < 1 << 30, "the peer was never held back");
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let since = *stalled_since.get_or_insert_with(std::time::Instant::now);
                    if since.elapsed() > Duration::from_millis(500) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("{e}"),
            }
        }
        tx.send(sent).unwrap();
        go_rx.recv_timeout(WAIT).unwrap();
        let deadline = std::time::Instant::now() + WAIT;
        let resumed = loop {
            match peer.write(&block) {
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(std::time::Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("{e}"),
            }
        };
        tx.send(resumed).unwrap();
    });
    let (socket, _end) = open(port);
    let held = rx.recv_timeout(WAIT).unwrap();
    assert!(held >= READ_AHEAD, "{held}");
    let mut read = 0;
    while read < held {
        read += call(|r| socket.read(r)).unwrap().len();
    }
    go_tx.send(()).unwrap();
    assert!(rx.recv_timeout(WAIT).unwrap() > 0);
}

#[test]
fn a_panicking_permission_check_answers_the_connection_canceled() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let options = ConnectOptions::new("127.0.0.1", listener.local_addr().unwrap().port());
    let (end, _) = ended();
    let opened = call(|reply| {
        sk_net::open(options, Box::new(|_| panic!("a broken check")), end, reply).unwrap();
    });
    assert_eq!(opened.err().unwrap().code, Code::Canceled);
}

#[test]
fn a_mapped_local_address_binds_as_ipv4() {
    let port = serve(|peer| {
        let mut sink = Vec::new();
        let _ = (&peer).read_to_end(&mut sink);
    });
    let mut options = ConnectOptions::new("127.0.0.1", port);
    options.local_address = Some("::ffff:127.0.0.1".parse().unwrap());
    let (opened, _end) = connect_with(options);
    let opened = opened.expect("connects from the mapped address");
    assert_eq!(
        opened.local.ip(),
        "127.0.0.1".parse::<std::net::IpAddr>().unwrap()
    );
    call(|r| opened.socket.close(r)).unwrap();
}

#[test]
fn a_panicking_reply_ends_the_socket_and_what_waits_is_answered() {
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (hold_tx, hold_rx) = mpsc::channel::<()>();
    let port = serve(move |mut peer| {
        go_rx.recv_timeout(WAIT).unwrap();
        peer.write_all(b"x").unwrap();
        let _ = hold_rx.recv_timeout(WAIT);
    });
    let (socket, end) = open(port);
    // Nothing has come yet, so the reply waits and runs on the socket's task, not here.
    socket.read(Box::new(|_| panic!("a broken reply")));
    go_tx.send(()).unwrap();
    assert_eq!(
        end.recv_timeout(WAIT).unwrap().unwrap_err().code,
        Code::Other
    );
    assert_eq!(
        call(|r| socket.write(b"y".to_vec(), r)).unwrap_err().code,
        Code::Other
    );
    assert!(socket.set_no_delay(true).is_err());
    assert_eq!(call(|r| socket.close(r)), Ok(()));
    drop(hold_tx);
}

#[test]
fn a_cancelled_connection_answers_canceled_and_ends_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let options = ConnectOptions::new("127.0.0.1", listener.local_addr().unwrap().port());
    let (end, ended) = ended();
    let answer = later(|reply| {
        sk_net::open(options, Box::new(|_| true), end, reply)
            .unwrap()
            .cancel();
    });
    assert_eq!(
        answer.recv_timeout(WAIT).unwrap().err().unwrap().code,
        Code::Canceled
    );
    assert!(ended.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn the_permission_check_sees_the_name_before_it_is_resolved_and_can_refuse() {
    let seen = Arc::new(Mutex::new(None));
    let saw = seen.clone();
    let (end, _) = ended();
    let opened = call(|reply| {
        let allow = Box::new(move |t: &Target| {
            *saw.lock().unwrap() = Some(t.clone());
            false
        });
        sk_net::open(
            ConnectOptions::new("Sensor.Plant.Invalid.", 502),
            allow,
            end,
            reply,
        )
        .unwrap();
    });
    assert_eq!(opened.err().unwrap().code, Code::Forbidden);
    let target = seen.lock().unwrap().clone().unwrap();
    assert_eq!(
        (target.host, target.port),
        (Host::Name("sensor.plant.invalid".into()), 502)
    );
}

#[test]
fn options_reach_the_socket_and_addresses_are_reported() {
    let port = serve(|peer| {
        let mut sink = Vec::new();
        let _ = (&peer).read_to_end(&mut sink);
    });
    let mut options = ConnectOptions::new("127.0.0.1", port);
    options.keep_alive = Some(Duration::from_secs(30));
    let (opened, _end) = connect_with(options);
    let opened = opened.unwrap();
    assert_eq!(opened.remote.port(), port);
    assert!(opened.local.ip().is_loopback());
    opened.socket.set_no_delay(false).unwrap();
    opened.socket.set_keep_alive(None).unwrap();
    call(|r| opened.socket.close(r)).unwrap();
    assert_eq!(
        opened.socket.set_no_delay(true).unwrap_err().code,
        Code::Canceled
    );
}

#[test]
fn the_async_api_connects_inside_spawn() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let port = serve(|mut peer| {
        let mut got = [0; 4];
        peer.read_exact(&mut got).unwrap();
        peer.write_all(&got).unwrap();
    });
    let (tx, rx) = mpsc::channel();
    sk_net::spawn(async move {
        let run = async {
            let mut s =
                sk_net::connect(ConnectOptions::new("127.0.0.1", port), Box::new(|_| true)).await?;
            s.write_all(b"ping")
                .await
                .map_err(|e| sk_net::Error::io(&e, "writing"))?;
            let mut back = [0; 4];
            sk_net::sleep(Duration::from_millis(10)).await;
            s.read_exact(&mut back)
                .await
                .map_err(|e| sk_net::Error::io(&e, "reading"))?;
            Ok::<_, sk_net::Error>(back)
        };
        let _ = tx.send(run.await);
    });
    assert_eq!(&rx.recv_timeout(WAIT).unwrap().unwrap(), b"ping");
}
