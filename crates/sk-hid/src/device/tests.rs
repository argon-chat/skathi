use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::descriptor::parse;
use crate::info::split;
use crate::test_util::{answer, later};

/// The probe board's `kbd` profile: vendor reports 1-4, and a keyboard as report 5.
const DESCRIPTOR: &str = "06 00 FF 09 01 A1 01 15 00 26 FF 00 75 08 85 01 09 01 95 3F 81 02 09 01 91 02 85 02 09 02 95 04 81 02 85 03 09 03 95 10 B1 02 85 04 09 04 95 04 B1 02 C0 05 01 09 06 A1 01 85 05 05 07 19 E0 29 E7 15 00 25 01 95 08 75 01 81 02 95 01 75 08 81 01 05 08 19 01 29 05 95 05 75 01 91 02 95 01 75 03 91 01 05 07 19 00 2A FF 00 15 00 26 FF 00 95 06 75 08 81 00 C0";

/// A byte that makes the fake device sit on an output report until the call gives up.
const HANG: u8 = 0xee;
/// A byte that makes the fake device fail an output report as an unplugged one does.
const UNPLUGGED: u8 = 0xdd;

/// A consumer control (report 3) and a vendor collection (report 6), neither of them blocked.
const TWO_OPEN: &str = "05 0C 09 01 A1 01 85 03 15 00 26 FF 03 19 00 2A FF 03 95 01 75 10 81 00 C0 06 00 FF 09 02 A1 01 85 06 15 00 26 FF 00 75 08 95 08 09 01 81 02 09 01 91 02 C0";

fn info(id: &str) -> DeviceInfo {
    info_of(id, DESCRIPTOR)
}

fn info_of(id: &str, descriptor: &str) -> DeviceInfo {
    let bytes: Vec<u8> = descriptor
        .split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect();
    let parsed = parse(&bytes).unwrap();
    let (collections, blocked) = split(&parsed.collections);
    DeviceInfo {
        id: id.into(),
        vendor_id: 0x1209,
        product_id: 0x0001,
        product: None,
        manufacturer: None,
        serial_number: None,
        interface: Some(2),
        collections,
        numbered: parsed.numbered,
        blocked,
        node: String::new(),
    }
}

enum Msg {
    Report(Vec<u8>),
    /// Answered once every report before it is delivered.
    Sync(Sender<()>),
    Gone,
    Stop,
}

struct FakeReader(Receiver<Msg>);

impl Reader for FakeReader {
    fn next(&mut self) -> Next {
        loop {
            return match self.0.recv() {
                Ok(Msg::Report(r)) => Next::Report(r),
                Ok(Msg::Sync(done)) => {
                    let _ = done.send(());
                    continue;
                }
                Ok(Msg::Gone) | Err(_) => Next::Gone,
                Ok(Msg::Stop) => Next::Stopped,
            };
        }
    }
}

struct FakeStopper(Mutex<Sender<Msg>>);

impl Stopper for FakeStopper {
    fn stop(&self) {
        let _ = self.0.lock().unwrap().send(Msg::Stop);
    }
}

#[derive(Default)]
struct Wire {
    sent: Vec<Vec<u8>>,
    features: HashMap<u8, Vec<u8>>,
}

struct FakeCalls(Arc<Mutex<Wire>>);

impl Calls for FakeCalls {
    fn output(&mut self, _: u8, report: &[u8], call: &Call) -> io::Result<()> {
        if report.get(1) == Some(&HANG) {
            loop {
                if (call.cancelled)() {
                    return Err(io::Error::other("cancelled"));
                }
                if call.left().is_some_and(|l| l.is_zero()) {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        if report.get(1) == Some(&UNPLUGGED) {
            return Err(io::ErrorKind::NotConnected.into());
        }
        self.0.lock().unwrap().sent.push(report.to_vec());
        Ok(())
    }

    fn set_feature(&mut self, id: u8, report: &[u8], _: &Call) -> io::Result<()> {
        self.0.lock().unwrap().features.insert(id, report.to_vec());
        Ok(())
    }

    fn get_feature(&mut self, id: u8, len: usize, _: &Call) -> io::Result<Vec<u8>> {
        let mut r = self
            .0
            .lock()
            .unwrap()
            .features
            .get(&id)
            .cloned()
            .unwrap_or_default();
        r.truncate(len);
        Ok(r)
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        e.kind() == io::ErrorKind::NotConnected
    }
}

struct Fake {
    device: Device,
    info: DeviceInfo,
    tx: Sender<Msg>,
    wire: Arc<Mutex<Wire>>,
    told: Arc<AtomicUsize>,
    gone: Receiver<()>,
}

impl Fake {
    fn sync(&self) {
        let (done, wait) = mpsc::channel();
        self.tx.send(Msg::Sync(done)).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    fn report(&self, raw: Vec<u8>) {
        self.tx.send(Msg::Report(raw)).unwrap();
    }
}

type Tried = (
    Result<Opened>,
    Sender<Msg>,
    Arc<Mutex<Wire>>,
    Arc<AtomicUsize>,
    Receiver<()>,
);

fn try_open(id: &str, keep: Vec<usize>) -> Tried {
    try_open_info(info(id), keep)
}

fn try_open_info(d: DeviceInfo, keep: Vec<usize>) -> Tried {
    let (tx, rx) = mpsc::channel();
    let wire = Arc::new(Mutex::new(Wire::default()));
    let told = Arc::new(AtomicUsize::new(0));
    let (gone_tx, gone) = mpsc::channel();
    let (theirs_tx, theirs_wire, theirs_told) = (tx.clone(), wire.clone(), told.clone());
    let opened = answer(|done| {
        start(
            move || Ok((d, keep)),
            move |_, _| {
                Ok(Backend {
                    reader: Box::new(FakeReader(rx)),
                    calls: Box::new(FakeCalls(theirs_wire)),
                    stopper: Box::new(FakeStopper(Mutex::new(theirs_tx))),
                    descriptor: None,
                })
            },
            Box::new(move || {
                theirs_told.fetch_add(1, Ordering::SeqCst);
            }),
            Box::new(move || {
                let _ = gone_tx.send(());
            }),
            done,
        )
        .unwrap()
    });
    (opened, tx, wire, told, gone)
}

fn open_fake(id: &str) -> Fake {
    let (opened, tx, wire, told, gone) = try_open(id, vec![0]);
    let Opened { device, info } = opened.unwrap();
    Fake {
        device,
        info,
        tx,
        wire,
        told,
        gone,
    }
}

#[test]
fn only_the_allowed_collection_is_opened_and_its_reports_are_kept_apart_from_the_id() {
    let f = open_fake("reports");
    assert_eq!(f.info.collections.len(), 1);
    f.report(vec![1, 9, 9]);
    f.sync();
    f.device.listen(true);
    let mut long = vec![1];
    long.extend([7; 70]);
    f.report(long);
    f.report(vec![5, 0, 0, 4, 0, 0, 0, 0, 0]);
    f.report(vec![2, 1, 0, 0, 0]);
    f.sync();
    let got = f.device.take();
    assert_eq!(
        got.len(),
        2,
        "no listener, then the keyboard's report, are dropped"
    );
    assert_eq!((got[0].id, got[0].data.len()), (1, 63));
    assert_eq!(
        got[1],
        InputReport {
            id: 2,
            data: vec![1, 0, 0, 0],
            dropped: 0
        }
    );
    assert_eq!(f.told.load(Ordering::SeqCst), 1);
}

#[test]
fn a_collection_the_rules_leave_out_stays_shut_though_nothing_blocks_it() {
    let (opened, tx, wire, ..) = try_open_info(info_of("narrowed", TWO_OPEN), vec![1]);
    let Opened { device, info } = opened.unwrap();
    assert_eq!(
        info.collections
            .iter()
            .map(|c| (c.usage_page, c.usage))
            .collect::<Vec<_>>(),
        [(0xff00, 0x02)]
    );
    device.listen(true);
    tx.send(Msg::Report(vec![3, 0x10, 0])).unwrap();
    tx.send(Msg::Report(vec![6, 1, 2, 3, 4, 5, 6, 7, 8]))
        .unwrap();
    let (synced, wait) = mpsc::channel();
    tx.send(Msg::Sync(synced)).unwrap();
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    let got = device.take();
    assert_eq!(got.iter().map(|r| r.id).collect::<Vec<_>>(), [6]);
    answer(|done| device.send_report(6, vec![1], None, done)).unwrap();
    assert_eq!(wire.lock().unwrap().sent.len(), 1);
}

#[test]
fn a_full_queue_drops_the_oldest_and_the_next_report_says_how_many() {
    let f = open_fake("overflow");
    f.device.listen(true);
    for n in 0..QUEUE as u32 + 44 {
        let mut r = vec![2];
        r.extend(n.to_le_bytes());
        f.report(r);
    }
    f.sync();
    let got = f.device.take();
    assert_eq!(got.len(), QUEUE);
    assert_eq!(got[0].dropped, 44);
    assert_eq!(got[0].data, 44u32.to_le_bytes());
    assert!(got[1..].iter().all(|r| r.dropped == 0));
    f.report(vec![2, 0, 0, 0, 0]);
    f.sync();
    assert_eq!(f.device.take()[0].dropped, 0);
    assert_eq!(f.told.load(Ordering::SeqCst), 2);
}

#[test]
fn output_and_feature_reports_are_padded_checked_and_kept_apart_from_the_id() {
    let f = open_fake("calls");
    let d = &f.device;
    answer(|done| d.send_report(1, vec![1, 2, 3], None, done)).unwrap();
    let sent = f.wire.lock().unwrap().sent.pop().unwrap();
    assert_eq!(sent.len(), 64);
    assert_eq!(sent[..4], [1, 1, 2, 3]);
    let code = |r: Result<()>| r.unwrap_err().code;
    assert_eq!(
        code(answer(|done| d.send_report(5, vec![0], None, done))),
        Code::Forbidden
    );
    assert_eq!(
        code(answer(|done| d.send_report(0, vec![0], None, done))),
        Code::Invalid
    );
    assert_eq!(
        code(answer(|done| d.send_report(9, vec![0], None, done))),
        Code::Invalid
    );
    assert_eq!(
        code(answer(|done| d.send_report(1, vec![0; 64], None, done))),
        Code::Invalid
    );
    assert_eq!(
        code(answer(|done| d.send_feature_report(1, vec![0], None, done))),
        Code::Invalid
    );

    answer(|done| d.send_feature_report(3, (1..=16).collect(), None, done)).unwrap();
    let all = answer(|done| d.receive_feature_report(3, None, None, done)).unwrap();
    assert_eq!(all, (1..=16).collect::<Vec<u8>>());
    let some = answer(|done| d.receive_feature_report(3, Some(4), None, done)).unwrap();
    assert_eq!(some, [1, 2, 3, 4]);
}

#[test]
fn a_call_past_its_timeout_fails_and_the_next_one_goes() {
    let f = open_fake("timeout");
    let d = &f.device;
    let r = answer(|done| d.send_report(1, vec![HANG], Some(Duration::from_millis(50)), done));
    assert_eq!(r.unwrap_err().code, Code::TimedOut);
    answer(|done| d.send_report(1, vec![1], None, done)).unwrap();
}

#[test]
fn an_unplugged_device_is_gone_and_its_calls_say_so() {
    let f = open_fake("unplug");
    let hanging = later(|done| f.device.send_report(1, vec![HANG], None, done));
    f.tx.send(Msg::Gone).unwrap();
    f.gone.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(f.device.is_gone());
    let code = hanging
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap_err()
        .code;
    assert_eq!(code, Code::Gone);
    let r = answer(|done| f.device.send_report(1, vec![1], None, done));
    assert_eq!(r.unwrap_err().code, Code::Gone);
    answer(|done| f.device.close(done)).unwrap();
}

#[test]
fn a_call_that_finds_the_device_unplugged_makes_it_gone_once() {
    let f = open_fake("unplugged call");
    let r = answer(|done| f.device.send_report(1, vec![UNPLUGGED], None, done));
    assert_eq!(r.unwrap_err().code, Code::Gone);
    f.gone.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(f.device.is_gone());
    let r = answer(|done| f.device.send_feature_report(3, vec![1], None, done));
    assert_eq!(r.unwrap_err().code, Code::Gone);
    answer(|done| f.device.close(done)).unwrap();
    assert!(f.gone.try_recv().is_err());
    let (again, ..) = try_open("unplugged call", vec![0]);
    again.unwrap();
}

#[test]
fn a_closed_device_fails_its_calls_and_frees_the_device_for_the_next_open() {
    let f = open_fake("close");
    let (busy, ..) = try_open("close", vec![0]);
    assert_eq!(busy.err().map(|e| e.code), Some(Code::Busy));
    let hanging = later(|done| f.device.send_report(1, vec![HANG], None, done));
    std::thread::sleep(Duration::from_millis(20));
    answer(|done| f.device.close(done)).unwrap();
    let code = hanging
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap_err()
        .code;
    assert_eq!(code, Code::Closed);
    let r = answer(|done| f.device.send_report(1, vec![1], None, done));
    assert_eq!(r.unwrap_err().code, Code::Closed);
    assert!(f.gone.try_recv().is_err());
    let (again, ..) = try_open("close", vec![0]);
    again.unwrap();
}

#[test]
fn a_device_with_nothing_to_open_is_forbidden() {
    let (r, ..) = try_open("nothing", Vec::new());
    assert_eq!(r.err().map(|e| e.code), Some(Code::Forbidden));
}
