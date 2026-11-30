//! Against the board flashed from `tools/serial-probe`. Runs when `SK_SERIAL_BOARD` names its
//! port (`COM9`, `/dev/ttyACM0`); without it the test passes without doing anything.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sk_serial::{Code, Config, Lines, Opened, Parity, Port, ReadOptions, Reply, Result, Settings};

const WAIT: Duration = Duration::from_secs(10);

fn call<T: Send + 'static>(f: impl FnOnce(Reply<T>)) -> Result<T> {
    let (tx, rx) = mpsc::channel();
    f(Box::new(move |r| {
        let _ = tx.send(r);
    }));
    rx.recv_timeout(WAIT).expect("the port did not answer")
}

fn open(path: &str, config: Config) -> Result<(Opened, Arc<AtomicBool>)> {
    let gone = Arc::new(AtomicBool::new(false));
    let flag = gone.clone();
    let opened = call(|done| {
        sk_serial::open(
            path.to_owned(),
            Box::new(|_| Ok(())),
            config,
            Box::new(move || flag.store(true, Ordering::SeqCst)),
            done,
        )
        .unwrap()
    })?;
    Ok((opened, gone))
}

fn write(port: &Port, bytes: &[u8]) {
    call(|done| port.write(bytes.to_vec(), Some(WAIT), done)).unwrap();
}

fn read(port: &Port, max: usize, options: ReadOptions) -> Result<Vec<u8>> {
    call(|done| {
        port.read(max, options, done);
    })
}

fn line(port: &Port) -> String {
    let mut out = Vec::new();
    while out.last() != Some(&b'\n') {
        let got = read(
            port,
            1,
            ReadOptions {
                timeout: Some(Duration::from_secs(3)),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!got.is_empty(), "the board went silent mid-line: {out:?}");
        out.extend(got);
    }
    String::from_utf8(out).unwrap().trim().to_owned()
}

fn info(port: &Port) -> String {
    // The board learns of a line change a moment after the host call returns.
    std::thread::sleep(Duration::from_millis(50));
    write(port, b"info\n");
    line(port)
}

fn exact(timeout: Duration) -> ReadOptions {
    ReadOptions {
        timeout: Some(timeout),
        idle: None,
        exact: true,
    }
}

#[test]
fn board() {
    let Ok(path) = std::env::var("SK_SERIAL_BOARD") else {
        return;
    };

    let settings = Settings {
        baud_rate: 57_600,
        data_bits: 7,
        parity: Parity::Even,
        stop_bits: 2,
        ..Settings::new(57_600)
    };
    let (opened, gone) = open(
        &path,
        Config {
            settings,
            data_terminal_ready: false,
            request_to_send: true,
            usb: false,
            rs485: None,
        },
    )
    .unwrap();
    let port = opened.port;
    assert_eq!(opened.settings, settings);

    let seen = info(&port);
    assert!(
        seen.contains(r#""baudRate":57600,"dataBits":7,"parity":"even","stopBits":"2""#),
        "{seen}"
    );
    assert!(seen.contains(r#""dtr":false,"rts":true"#), "{seen}");

    assert_eq!(
        open(
            &path,
            Config {
                settings,
                data_terminal_ready: false,
                request_to_send: true,
                usb: false,
                rs485: None,
            }
        )
        .err()
        .map(|e| e.code),
        Some(Code::Busy)
    );

    call(|done| {
        port.set_lines(
            Lines {
                data_terminal_ready: Some(true),
                request_to_send: Some(false),
                brk: None,
            },
            done,
        )
    })
    .unwrap();
    let seen = info(&port);
    assert!(seen.contains(r#""dtr":true,"rts":false"#), "{seen}");

    let applied = call(|done| port.configure(Settings::new(250_000), done)).unwrap();
    assert_eq!(applied, Settings::new(250_000));
    let seen = info(&port);
    assert!(
        seen.contains(r#""baudRate":250000,"dataBits":8,"parity":"none","stopBits":"1""#),
        "{seen}"
    );

    // A read that is already waiting does not hold the write back.
    let (tx, rx) = mpsc::channel();
    port.read(
        3,
        exact(WAIT),
        Box::new(move |r| {
            let _ = tx.send(r);
        }),
    );
    std::thread::sleep(Duration::from_millis(100));
    write(&port, b"echo 4\n");
    assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap(), b"ok\n");
    write(&port, b"\x00\xff\x7f\x80");
    assert_eq!(read(&port, 4, exact(WAIT)).unwrap(), b"\x00\xff\x7f\x80");

    let started = Instant::now();
    let none = read(
        &port,
        16,
        ReadOptions {
            timeout: Some(Duration::from_millis(300)),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(none.is_empty());
    assert!(started.elapsed() >= Duration::from_millis(280));

    // Three chunks 150 ms apart: an idle gap of 60 ms ends the read after the first, one of
    // 400 ms takes the rest in one read.
    write(&port, b"send 30 10 150\n");
    let idle = |ms| ReadOptions {
        timeout: Some(WAIT),
        idle: Some(Duration::from_millis(ms)),
        exact: false,
    };
    let first = read(&port, 64, idle(60)).unwrap();
    assert_eq!(first, (0..10).collect::<Vec<u8>>());
    let rest = read(&port, 64, idle(400)).unwrap();
    assert_eq!(rest, (10..30).collect::<Vec<u8>>());

    write(&port, b"stall 4000\n");
    assert_eq!(line(&port), "ok");
    let started = Instant::now();
    let stalled = call(|done| {
        port.write(
            vec![b' '; 256 * 1024],
            Some(Duration::from_millis(500)),
            done,
        )
    });
    assert_eq!(stalled.err().map(|e| e.code), Some(Code::TimedOut));
    assert!(started.elapsed() < Duration::from_secs(3));
    std::thread::sleep(Duration::from_secs(5));
    while !read(
        &port,
        4096,
        ReadOptions {
            timeout: Some(Duration::from_millis(300)),
            ..Default::default()
        },
    )
    .unwrap()
    .is_empty()
    {}

    // The first newline ends whatever the board kept of the stalled write.
    write(&port, b"\nunplug 2500\n");
    assert_eq!(line(&port), "ok");
    let started = Instant::now();
    let lost = read(&port, 1, ReadOptions::default());
    assert_eq!(lost.err().map(|e| e.code), Some(Code::Gone));
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the unplug took {:?} to notice",
        started.elapsed()
    );
    assert!(port.is_gone());
    let told = Instant::now();
    while !gone.load(Ordering::SeqCst) {
        assert!(told.elapsed() < Duration::from_secs(1), "no unplug notice");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(port);

    let deadline = Instant::now() + Duration::from_secs(15);
    let (again, _) = loop {
        match open(
            &path,
            Config {
                settings: Settings::new(115_200),
                data_terminal_ready: true,
                request_to_send: true,
                usb: false,
                rs485: None,
            },
        ) {
            Ok(opened) => break opened,
            Err(e) if Instant::now() < deadline => {
                assert!(
                    matches!(e.code, Code::NotFound | Code::Busy | Code::System),
                    "{e:?}"
                );
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => panic!("the board did not come back: {e:?}"),
        }
    };
    assert!(info(&again.port).contains(r#""baudRate":115200"#));
    call(|done| again.port.close(done)).unwrap();
}
