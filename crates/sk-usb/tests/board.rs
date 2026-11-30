//! Against the probe board (tools/usb-probe) when SK_SERIAL_BOARD names its CDC port: its vendor
//! interface with bulk echo, a stream from the board, a stall, timeouts and cancel, and an unplug.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sk_usb::{
    Call, Code, Configuration, DeviceInfo, Direction, Kind, Recipient, RequestType, Setup,
};

const WAIT: Duration = Duration::from_secs(20);
const VENDOR: u8 = 3;
const HID: u8 = 2;

const ECHO: u8 = 0x01;
const SOURCE: u8 = 0x02;
const STALL_IN: u8 = 0x05;
const COUNTERS: u8 = 0x07;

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

fn the_board(d: &DeviceInfo) -> bool {
    (d.vendor_id, d.product_id, d.serial_number.as_deref()) == (0x1209, 0x0001, Some("SKPROBE01"))
}

fn board_listed() -> bool {
    sk_usb::list().unwrap().iter().any(the_board)
}

/// Takes the board off the bus with `line` and waits until it has gone and come back.
fn replug(port: &str, line: &str) -> DeviceInfo {
    command(port, line);
    let until = Instant::now() + WAIT;
    while board_listed() {
        assert!(Instant::now() < until, "the board did not leave the bus");
        std::thread::sleep(Duration::from_millis(100));
    }
    back()
}

/// The board once it is back on the bus for good: the firmware attaches for a moment at boot
/// before it stays off the bus, so it counts as back once it has stayed for a second.
fn back() -> DeviceInfo {
    let until = Instant::now() + WAIT;
    'again: loop {
        assert!(Instant::now() < until, "the board did not stay on the bus");
        let first = wait_for_board();
        let since = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = sk_usb::list().unwrap().into_iter().find(the_board);
            match now {
                Some(d) if d.id == first.id => {
                    if since.elapsed() >= Duration::from_secs(1) {
                        return d;
                    }
                }
                _ => continue 'again,
            }
        }
    }
}

fn wait_for_board() -> DeviceInfo {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(d) = sk_usb::list().unwrap().into_iter().find(the_board)
            && d.interfaces.iter().any(|i| i.number == VENDOR)
        {
            return d;
        }
        assert!(Instant::now() < until, "the board did not come back");
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn later<T: Send + 'static>(
    call: impl FnOnce(sk_usb::Reply<T>),
) -> mpsc::Receiver<sk_usb::Result<T>> {
    let (tx, rx) = mpsc::channel();
    call(Box::new(move |r| {
        let _ = tx.send(r);
    }));
    rx
}

fn answer<T: Send + 'static>(call: impl FnOnce(sk_usb::Reply<T>)) -> sk_usb::Result<T> {
    later(call).recv_timeout(WAIT).unwrap()
}

struct Open {
    device: sk_usb::Device,
    configuration: Configuration,
    gone: mpsc::Receiver<()>,
}

fn open(id: &str) -> sk_usb::Result<Open> {
    let id = id.to_string();
    let (gone_tx, gone) = mpsc::channel();
    let opened = answer(|done| {
        sk_usb::open(
            Box::new(move |all: &[DeviceInfo]| {
                all.iter()
                    .find(|d| d.id == id)
                    .cloned()
                    .ok_or_else(|| sk_usb::Error::new(Code::NotFound, "no board"))
            }),
            Box::new(move || {
                let _ = gone_tx.send(());
            }),
            done,
        )
        .unwrap()
    })?;
    let active = opened.active.unwrap();
    let configuration = opened
        .configurations
        .iter()
        .find(|c| c.value == active)
        .unwrap()
        .clone();
    Ok(Open {
        device: opened.device,
        configuration,
        gone,
    })
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn call(timeout_ms: Option<u64>) -> Call {
    Call {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        timeout: timeout_ms.map(Duration::from_millis),
    }
}

fn vendor(request: u8, value: u16) -> Setup {
    Setup {
        request_type: RequestType::Vendor,
        recipient: Recipient::Interface,
        request,
        value,
        index: u16::from(VENDOR),
    }
}

impl Open {
    fn request(&self, request: u8, value: u16) {
        answer(|done| {
            self.device
                .control_out(vendor(request, value), Vec::new(), call(Some(2000)), done)
        })
        .unwrap();
    }

    fn read(&self, ep: u8, len: usize, timeout_ms: Option<u64>) -> sk_usb::Result<Vec<u8>> {
        answer(|done| self.device.transfer_in(ep, len, call(timeout_ms), done))
    }

    fn write(&self, ep: u8, data: Vec<u8>) -> sk_usb::Result<()> {
        answer(|done| self.device.transfer_out(ep, data, call(Some(2000)), done))
    }

    /// Waits until the board, back on the bus, answers a harmless request.
    fn ready(&self) {
        let until = Instant::now() + WAIT;
        loop {
            let r = answer(|done| {
                self.device
                    .control_in(vendor(COUNTERS, 0), 8, call(Some(500)), done)
            });
            if r.is_ok() {
                return;
            }
            assert!(Instant::now() < until, "the board does not answer: {r:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// What the board took in and sent since the last mode change.
    fn counters(&self) -> (u32, u32) {
        let c = answer(|done| {
            self.device
                .control_in(vendor(COUNTERS, 0), 8, call(Some(2000)), done)
        })
        .unwrap();
        (
            u32::from_le_bytes(c[..4].try_into().unwrap()),
            u32::from_le_bytes(c[4..8].try_into().unwrap()),
        )
    }
}

#[test]
fn the_probe_boards_vendor_interface() {
    let Ok(port) = std::env::var("SK_SERIAL_BOARD") else {
        return;
    };
    // A restart, so no endpoint is left halted or full from an earlier run.
    let d = replug(&port, "offbus 1000");
    let vendor_info = d.interfaces.iter().find(|i| i.number == VENDOR).unwrap();
    assert_eq!(vendor_info.class, 0xff);
    if cfg!(windows) {
        assert_eq!(
            vendor_info
                .driver
                .as_deref()
                .map(str::to_lowercase)
                .as_deref(),
            Some("winusb")
        );
    }

    let o = open(&d.id).unwrap();
    assert_eq!(open(&d.id).err().map(|e| e.code), Some(Code::Busy));
    let vendor_interface = o.configuration.interface(VENDOR).unwrap();
    let endpoints = &vendor_interface.alternate(0).unwrap().endpoints;
    assert_eq!(endpoints.len(), 2);
    assert!(endpoints
        .iter()
        .all(|e| e.kind == Kind::Bulk && e.packet_size == 64));
    let ep = endpoints[0].number;
    assert!(endpoints.iter().all(|e| e.number == ep));

    let early = answer(|done| {
        o.device
            .control_out(vendor(ECHO, 0), Vec::new(), call(None), done)
    });
    assert_eq!(early.unwrap_err().code, Code::Invalid);
    assert_eq!(o.read(ep, 8, None).unwrap_err().code, Code::Invalid);

    answer(|done| o.device.claim_interface(VENDOR, false, done)).unwrap();
    o.ready();
    let hid = answer(|done| o.device.claim_interface(HID, false, done)).unwrap_err();
    assert!(
        matches!(hid.code, Code::NotSupported | Code::Busy),
        "{hid:?}"
    );
    let other = Setup {
        index: u16::from(HID),
        ..vendor(ECHO, 0)
    };
    let r = answer(|done| o.device.control_out(other, Vec::new(), call(None), done));
    assert_eq!(r.unwrap_err().code, Code::Invalid);
    let configure = Setup {
        request_type: RequestType::Standard,
        recipient: Recipient::Device,
        request: 0x09,
        value: 1,
        index: 0,
    };
    let r = answer(|done| {
        o.device
            .control_out(configure, Vec::new(), call(None), done)
    });
    assert_eq!(r.unwrap_err().code, Code::Forbidden);
    let r = answer(|done| o.device.control_in(configure, 2, call(None), done));
    assert_eq!(r.unwrap_err().code, Code::Forbidden);

    o.request(ECHO, 0);
    let data: Vec<u8> = (0..100u8).collect();
    o.write(ep, data.clone()).unwrap();
    assert_eq!(o.read(ep, 10, Some(2000)).unwrap(), data[..10]);
    assert_eq!(o.read(ep, 100, Some(2000)).unwrap(), data[10..64]);
    assert_eq!(o.read(ep, 100, Some(2000)).unwrap(), data[64..]);
    assert_eq!(o.counters(), (100, 100));

    let started = Instant::now();
    assert_eq!(o.read(ep, 64, Some(200)).unwrap_err().code, Code::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(2));

    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let waiting = later(|done| {
        o.device
            .transfer_in(ep, 64, Call { id, timeout: None }, done)
    });
    std::thread::sleep(Duration::from_millis(100));
    o.device.abort(id);
    let aborted = waiting.recv_timeout(WAIT).unwrap();
    assert_eq!(aborted.unwrap_err().code, Code::Cancelled);

    // Two full packets and no short one: the read waits for more until its timeout, and what
    // came before it goes to the next read.
    o.request(SOURCE, 128);
    let r = o.read(ep, 4096, Some(300));
    assert_eq!(r.unwrap_err().code, Code::TimedOut);
    let kept = o.read(ep, 4096, Some(300));
    // usbip drops what an unlinked URB had taken in, and then nothing more comes.
    match kept {
        Err(e) if std::env::var_os("SK_USB_OVER_USBIP").is_some() => {
            assert_eq!(e.code, Code::TimedOut, "{e:?}");
        }
        kept => assert_eq!(kept.unwrap(), (0..128u8).collect::<Vec<u8>>()),
    }

    o.request(ECHO, 0);
    o.write(ep, Vec::new()).unwrap();
    o.request(STALL_IN, 0);
    assert_eq!(o.read(ep, 64, Some(2000)).unwrap_err().code, Code::Stalled);
    answer(|done| o.device.clear_halt(Direction::In, ep, done)).unwrap();
    o.request(ECHO, 0);
    o.write(ep, vec![9; 8]).unwrap();
    assert_eq!(o.read(ep, 64, Some(2000)).unwrap(), vec![9; 8]);

    let reset = answer(|done| o.device.reset(done));
    if cfg!(windows) {
        assert_eq!(reset.unwrap_err().code, Code::NotSupported);
    } else {
        reset.unwrap();
    }

    let o = if cfg!(windows) {
        o
    } else {
        o.gone.recv_timeout(WAIT).unwrap();
        open(&back().id).unwrap()
    };
    if !cfg!(windows) {
        answer(|done| o.device.claim_interface(VENDOR, false, done)).unwrap();
        o.ready();
    }

    let waiting = later(|done| o.device.transfer_in(ep, 64, call(None), done));
    command(&port, "offbus 1500");
    o.gone.recv_timeout(WAIT).unwrap();
    assert!(o.device.is_gone());
    let e = waiting.recv_timeout(WAIT).unwrap().unwrap_err();
    assert_eq!(e.code, Code::Gone, "{e:?}");
    assert_eq!(o.read(ep, 8, None).unwrap_err().code, Code::Gone);
    answer(|done| o.device.close(done)).unwrap();

    let o = open(&back().id).unwrap();
    answer(|done| o.device.claim_interface(VENDOR, false, done)).unwrap();
    o.ready();
    o.request(ECHO, 0);
    o.write(ep, vec![5; 70]).unwrap();
    assert_eq!(o.read(ep, 70, Some(2000)).unwrap(), vec![5; 70]);
    answer(|done| o.device.close(done)).unwrap();
    let closed = o.read(ep, 8, None);
    assert_eq!(closed.unwrap_err().code, Code::Closed);
}
