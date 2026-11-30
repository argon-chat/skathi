//! Against the probe board (tools/usb-probe) when SK_SERIAL_BOARD names its CDC port: its HID
//! interface in both profiles, echo, feature reports, a stream of input reports, and an unplug.

use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sk_hid::{Code, Device, DeviceInfo, InputReport, Report};

const WAIT: Duration = Duration::from_secs(20);

fn command(port: &str, line: &str) {
    let path = if cfg!(windows) {
        format!(r"\\.\{port}")
    } else {
        port.to_string()
    };
    let until = Instant::now() + WAIT;
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(format!("{line}\n").as_bytes()).unwrap();
                f.flush().unwrap();
                std::thread::sleep(Duration::from_millis(200));
                return;
            }
            Err(e) if Instant::now() > until => panic!("{path}: {e}"),
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn probe() -> Option<DeviceInfo> {
    sk_hid::list()
        .unwrap()
        .into_iter()
        .find(|d| (d.vendor_id, d.product_id, d.interface) == (0x1209, 0x0001, Some(2)))
}

/// The probe board's HID interface once it shows `kbd` (a keyboard beside it) or not.
fn wait_for(kbd: bool) -> DeviceInfo {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(d) = probe().filter(|d| d.has_blocked() == kbd) {
            return d;
        }
        assert!(Instant::now() < until, "the board did not come back");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn answer<T: Send + 'static>(call: impl FnOnce(sk_hid::Reply<T>)) -> sk_hid::Result<T> {
    let (tx, rx) = mpsc::channel();
    call(Box::new(move |r| {
        let _ = tx.send(r);
    }));
    rx.recv_timeout(Duration::from_secs(10)).unwrap()
}

struct Open {
    device: Device,
    input: mpsc::Receiver<()>,
    gone: mpsc::Receiver<()>,
}

impl Open {
    fn reports(&self, n: usize) -> Vec<InputReport> {
        let mut got = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while got.len() < n && Instant::now() < until {
            let _ = self.input.recv_timeout(Duration::from_millis(100));
            got.extend(self.device.take());
        }
        got
    }
}

fn by_id(id: &str) -> impl Fn(&DeviceInfo) -> bool + Send + 'static {
    let id = id.to_string();
    move |d| d.id == id
}

/// The board's interface wherever it is, listed or not.
fn the_board(d: &DeviceInfo) -> bool {
    (d.vendor_id, d.product_id, d.interface) == (0x1209, 0x0001, Some(2))
}

fn open(pick: impl Fn(&DeviceInfo) -> bool + Send + 'static) -> sk_hid::Result<Open> {
    let (input_tx, input) = mpsc::channel();
    let (gone_tx, gone) = mpsc::channel();
    let input_tx = std::sync::Mutex::new(input_tx);
    let opened = answer(|done| {
        sk_hid::open(
            Box::new(move |all: &[DeviceInfo]| {
                let d = all
                    .iter()
                    .find(|d| pick(d))
                    .cloned()
                    .ok_or_else(|| sk_hid::Error::new(Code::NotFound, "no board"))?;
                let keep = (0..d.collections.len()).collect();
                Ok((d, keep))
            }),
            Box::new(move || {
                let _ = input_tx.lock().unwrap().send(());
            }),
            Box::new(move || {
                let _ = gone_tx.send(());
            }),
            done,
        )
        .unwrap()
    })?;
    opened.device.listen(true);
    Ok(Open {
        device: opened.device,
        input,
        gone,
    })
}

fn echo_and_features(o: &Open) {
    let mut data: Vec<u8> = (0..63u8).map(|i| i.wrapping_mul(3)).collect();
    data[62] = 0x5a;
    answer(|done| {
        o.device
            .send_report(1, data.clone(), Some(Duration::from_secs(2)), done)
    })
    .unwrap();
    let got = o.reports(1);
    assert_eq!(
        got.first().and_then(|r| r.data.get(62)),
        Some(&0x5a),
        "the last byte of the report must reach the device where the descriptor puts it"
    );
    assert_eq!(got.first().map(|r| (r.id, &r.data)), Some((1, &data)));

    let memory: Vec<u8> = (0xa0..0xb0).collect();
    answer(|done| o.device.send_feature_report(3, memory.clone(), None, done)).unwrap();
    let back = answer(|done| o.device.receive_feature_report(3, None, None, done)).unwrap();
    assert_eq!(back, memory);
    let short = answer(|done| o.device.receive_feature_report(3, Some(4), None, done)).unwrap();
    assert_eq!(short, memory[..4]);

    let code = |r: sk_hid::Result<()>| r.unwrap_err().code;
    assert_eq!(
        code(answer(|done| o.device.send_report(0, vec![1], None, done))),
        Code::Invalid
    );
    assert_eq!(
        code(answer(|done| o.device.send_report(
            1,
            vec![0; 64],
            None,
            done
        ))),
        Code::Invalid
    );
    assert_eq!(
        code(answer(|done| o.device.send_feature_report(
            9,
            vec![0],
            None,
            done
        ))),
        Code::Invalid
    );
}

fn stream(port: &str, o: &Open, id: u8, n: usize) {
    command(port, &format!("hid send {id} {n}"));
    let got = o.reports(n);
    assert_eq!(got.len(), n, "{got:?}");
    let counters: Vec<u32> = got
        .iter()
        .map(|r| {
            assert_eq!(r.id, id);
            assert_eq!(r.dropped, 0);
            u32::from_le_bytes(r.data[..4].try_into().unwrap())
        })
        .collect();
    assert!(
        counters.windows(2).all(|w| w[1] == w[0] + 1),
        "{counters:?}"
    );
}

/// Puts the board back in `plain`, however the test ends.
struct Plain<'a>(&'a str);

impl Drop for Plain<'_> {
    fn drop(&mut self) {
        // On macOS the `kbd` profile is not listed at all.
        if probe().is_none_or(|d| d.has_blocked()) {
            command(self.0, "hid plain");
            wait_for(false);
        }
    }
}

#[test]
fn the_probe_boards_hid_interface_in_both_profiles() {
    let Ok(port) = std::env::var("SK_SERIAL_BOARD") else {
        return;
    };
    let _plain = Plain(&port);
    if probe().is_none_or(|d| d.has_blocked()) {
        command(&port, "hid plain");
    }
    let d = wait_for(false);
    assert!(d.numbered);
    assert_eq!(d.serial_number.as_deref(), Some("SKPROBE01"));
    assert_eq!(d.collections.len(), 1);
    let c = &d.collections[0];
    assert_eq!((c.usage_page, c.usage), (0xff00, 0x01));
    assert_eq!(
        c.input,
        [Report { id: 1, len: 63 }, Report { id: 2, len: 4 }]
    );
    assert_eq!(c.output, [Report { id: 1, len: 63 }]);
    assert_eq!(
        c.feature,
        [Report { id: 3, len: 16 }, Report { id: 4, len: 4 }]
    );

    let o = open(by_id(&d.id)).unwrap();
    assert_eq!(open(by_id(&d.id)).err().map(|e| e.code), Some(Code::Busy));
    echo_and_features(&o);
    stream(&port, &o, 2, 5);
    stream(&port, &o, 1, 3);
    answer(|done| o.device.close(done)).unwrap();
    let closed = answer(|done| o.device.send_report(1, vec![1], None, done));
    assert_eq!(closed.unwrap_err().code, Code::Closed);

    command(&port, "hid kbd");
    let o = if cfg!(target_os = "macos") {
        // macOS opens the interface whole, keyboard and all: it is not listed, and not opened.
        let until = Instant::now() + WAIT;
        while probe().is_some() {
            assert!(Instant::now() < until, "the board kept its plain profile");
            std::thread::sleep(Duration::from_millis(200));
        }
        let refused = loop {
            match open(the_board) {
                Err(e) if e.code == Code::NotFound && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                r => break r,
            }
        };
        assert_eq!(refused.err().map(|e| e.code), Some(Code::Forbidden));
        command(&port, "hid plain");
        open(by_id(&wait_for(false).id)).unwrap()
    } else {
        let d = wait_for(true);
        assert_eq!(d.collections.len(), 1);
        assert_eq!(
            (d.collections[0].usage_page, d.collections[0].usage),
            (0xff00, 0x01)
        );
        let o = open(by_id(&d.id)).unwrap();
        echo_and_features(&o);
        let kbd = answer(|done| o.device.send_report(5, vec![0], None, done));
        assert_eq!(kbd.unwrap_err().code, Code::Forbidden);
        stream(&port, &o, 2, 5);
        o
    };

    command(&port, "unplug 1500");
    o.gone.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(o.device.is_gone());
    let gone = answer(|done| o.device.send_report(1, vec![1], None, done));
    assert_eq!(gone.unwrap_err().code, Code::Gone);
    let d = wait_for(!cfg!(target_os = "macos"));
    let o = open(by_id(&d.id)).unwrap();
    echo_and_features(&o);
    drop(o);
}
