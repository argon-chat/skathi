//! Linux: the hidraw nodes of USB HID interfaces, as sysfs lists them with their report
//! descriptors; a node is read with poll, and the calls that block in the kernel run on a thread
//! of their own that a timeout gives up on.

use std::ffi::{CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::descriptor::parse;
use crate::device::{Backend, Call, Calls, Next, Reader, Stopper};
use crate::info::split;
use crate::list::{Stop, Woke};
use crate::{Code, DeviceInfo, Error, Result};

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn errno_is(e: &io::Error, codes: &[libc::c_int]) -> bool {
    e.raw_os_error().is_some_and(|c| codes.contains(&c))
}

fn is_gone(e: &io::Error) -> bool {
    errno_is(e, &[libc::EIO, libc::ENXIO, libc::ENODEV, libc::ESHUTDOWN])
}

pub(crate) struct Waker(OwnedFd);

impl Waker {
    pub(crate) fn new() -> io::Result<Waker> {
        // SAFETY: eventfd takes no pointers.
        let fd = cvt(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })?;
        // SAFETY: `fd` was just made and nothing else owns it.
        Ok(Waker(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    pub(crate) fn wake(&self) {
        let one: u64 = 1;
        // SAFETY: writes the 8 bytes an eventfd takes.
        unsafe { libc::write(self.0.as_raw_fd(), (&one as *const u64).cast(), 8) };
    }

    fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

fn text(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn hex(path: &Path) -> Option<u16> {
    u16::from_str_radix(&text(path)?, 16).ok()
}

/// The HID device's sysfs name, `0003:1209:0001.0005`: bus, vendor, product and a counter.
fn usb_hid_name(name: &str) -> bool {
    name.starts_with("0003:")
}

/// The device behind one hidraw class entry, if it is on USB.
fn device_in(class: &Path, dev: &str) -> Option<DeviceInfo> {
    let hid = std::fs::canonicalize(class.join("device")).ok()?;
    let id = hid.file_name()?.to_str()?.to_string();
    if !usb_hid_name(&id) {
        return None;
    }
    let iface = hid.parent()?;
    let usb = iface.parent()?;
    let vendor_id = hex(&usb.join("idVendor"))?;
    let product_id = hex(&usb.join("idProduct"))?;
    let descriptor = std::fs::read(hid.join("report_descriptor")).ok()?;
    let parsed = parse(&descriptor).ok()?;
    let (collections, blocked) = split(&parsed.collections);
    let devname = std::fs::read_to_string(class.join("uevent"))
        .ok()
        .and_then(|u| {
            u.lines()
                .find_map(|l| l.strip_prefix("DEVNAME="))
                .map(str::to_string)
        })
        .or_else(|| class.file_name()?.to_str().map(str::to_string))?;
    Some(DeviceInfo {
        id,
        vendor_id,
        product_id,
        product: text(&usb.join("product")),
        manufacturer: text(&usb.join("manufacturer")),
        serial_number: text(&usb.join("serial")),
        interface: text(&iface.join("bInterfaceNumber"))
            .and_then(|n| u8::from_str_radix(&n, 16).ok()),
        collections,
        numbered: parsed.numbered,
        blocked,
        node: format!("{dev}/{devname}"),
    })
}

fn devices_in(sys: &Path, dev: &str) -> Vec<DeviceInfo> {
    let Ok(entries) = std::fs::read_dir(sys.join("class/hidraw")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| device_in(&e.path(), dev))
        .collect()
}

pub(crate) fn devices() -> io::Result<Vec<DeviceInfo>> {
    if !Path::new("/sys/class").is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "sysfs is not mounted at /sys",
        ));
    }
    Ok(devices_in(Path::new("/sys"), "/dev"))
}

const HIDIOCGRAWINFO: u32 = 0x8008_4803;
const HIDIOCGRDESCSIZE: u32 = 0x8004_4801;
const HIDIOCGRDESC: u32 = 0x9004_4802;
const HID_MAX_DESCRIPTOR_SIZE: usize = 4096;
/// The longest report the kernel hands over.
const HID_MAX_BUFFER_SIZE: usize = 16384;
const BUS_USB: u32 = 3;

/// A feature ioctl for a buffer of `len` bytes; the request has 14 bits for it.
fn feature_request(base: u32, len: usize) -> io::Result<u32> {
    if len > 0x3fff {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    Ok(base | ((len as u32) << 16))
}

fn hidiocsfeature(len: usize) -> io::Result<u32> {
    feature_request(0xc000_4806, len)
}

fn hidiocgfeature(len: usize) -> io::Result<u32> {
    feature_request(0xc000_4807, len)
}

#[repr(C)]
#[derive(Default)]
struct RawInfo {
    bustype: u32,
    vendor: i16,
    product: i16,
}

#[repr(C)]
struct RawDescriptor {
    size: u32,
    value: [u8; HID_MAX_DESCRIPTOR_SIZE],
}

fn ioctl<T>(fd: RawFd, request: u32, arg: *mut T) -> io::Result<libc::c_int> {
    // SAFETY: every request used here reads or writes the argument it is given with its size.
    cvt(unsafe { libc::ioctl(fd, request as libc::Ioctl, arg) })
}

fn descriptor_of(fd: RawFd) -> io::Result<Vec<u8>> {
    let mut size: libc::c_int = 0;
    ioctl(fd, HIDIOCGRDESCSIZE, &mut size)?;
    let mut d = Box::new(RawDescriptor {
        size: (size.max(0) as usize).min(HID_MAX_DESCRIPTOR_SIZE) as u32,
        value: [0; HID_MAX_DESCRIPTOR_SIZE],
    });
    ioctl(fd, HIDIOCGRDESC, &mut *d)?;
    Ok(d.value[..d.size as usize].to_vec())
}

fn udev_hint(info: &DeviceInfo) -> String {
    format!(
        "this user may not open {node}; a udev rule for the device's interface gives access: SUBSYSTEM==\"hidraw\", IMPORT{{builtin}}=\"usb_id\", ENV{{ID_VENDOR_ID}}==\"{v:04x}\", ENV{{ID_MODEL_ID}}==\"{p:04x}\", ENV{{ID_USB_INTERFACE_NUM}}==\"{i:02x}\", TAG+=\"uaccess\"",
        node = info.node,
        v = info.vendor_id,
        p = info.product_id,
        i = info.interface.unwrap_or(0),
    )
}

/// The node's HID device, by its device number.
fn hid_of(fd: RawFd) -> Option<String> {
    // SAFETY: `fd` is open; the File is forgotten so it is not closed.
    let file = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    let rdev = file.metadata().ok()?.rdev() as libc::dev_t;
    let link = PathBuf::from(format!(
        "/sys/dev/char/{}:{}/device",
        libc::major(rdev),
        libc::minor(rdev)
    ));
    let hid = std::fs::canonicalize(link).ok()?;
    hid.file_name().and_then(OsStr::to_str).map(str::to_string)
}

pub(crate) fn open(info: &DeviceInfo, _keep: &[usize]) -> Result<Backend> {
    let path = CString::new(info.node.as_str())
        .map_err(|_| Error::new(Code::NotFound, "the device is no longer there"))?;
    // SAFETY: a valid C string.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY,
        )
    };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::EACCES | libc::EPERM) => {
                Error::new(Code::Denied, udev_hint(info)).with_os(&e)
            }
            Some(libc::ENOENT | libc::ENODEV | libc::ENXIO) => {
                Error::new(Code::NotFound, "the device is no longer there").with_os(&e)
            }
            _ => Error::system(&e, "opening the device"),
        });
    }
    // SAFETY: just opened, owned by nothing else.
    let fd = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
    let changed = || {
        Error::new(
            Code::Forbidden,
            "the device changed between the check and the open",
        )
    };
    let raw = fd.as_raw_fd();
    let mut ri = RawInfo::default();
    ioctl(raw, HIDIOCGRAWINFO, &mut ri).map_err(|e| Error::system(&e, "reading the device"))?;
    let descriptor = descriptor_of(raw).map_err(|e| Error::system(&e, "reading the device"))?;
    let seen = Seen {
        bus: ri.bustype,
        ids: (ri.vendor as u16, ri.product as u16),
        hid: hid_of(raw),
        descriptor: &descriptor,
    };
    if !seen.is(info) {
        return Err(changed());
    }
    drain(raw);
    let stop = Arc::new(Waker::new().map_err(|e| Error::system(&e, "opening the device"))?);
    Ok(Backend {
        reader: Box::new(LinuxReader {
            fd: fd.clone(),
            stop: stop.clone(),
            buf: vec![0; HID_MAX_BUFFER_SIZE],
        }),
        calls: Box::new(LinuxCalls {
            fd,
            numbered: info.numbered,
        }),
        stopper: Box::new(LinuxStop(stop)),
        descriptor: Some(descriptor),
    })
}

/// What the open node says it is.
struct Seen<'a> {
    bus: u32,
    ids: (u16, u16),
    hid: Option<String>,
    descriptor: &'a [u8],
}

impl Seen<'_> {
    /// Whether it is the device that was listed, with the same collections.
    fn is(&self, info: &DeviceInfo) -> bool {
        let Ok(parsed) = parse(self.descriptor) else {
            return false;
        };
        let (open, blocked) = split(&parsed.collections);
        self.bus == BUS_USB
            && self.ids == (info.vendor_id, info.product_id)
            && self.hid.as_deref() == Some(info.id.as_str())
            && open == strip(&info.collections)
            && blocked == strip(&info.blocked)
            && parsed.numbered == info.numbered
    }
}

fn strip(c: &[crate::Collection]) -> Vec<crate::Collection> {
    c.iter()
        .map(|c| crate::Collection {
            path: None,
            ..c.clone()
        })
        .collect()
}

/// Input reports the kernel queued before the open.
fn drain(fd: RawFd) {
    let mut buf = vec![0u8; HID_MAX_BUFFER_SIZE];
    for _ in 0..1024 {
        // SAFETY: reads into a local buffer.
        if unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } <= 0 {
            break;
        }
    }
}

struct LinuxStop(Arc<Waker>);

impl Stopper for LinuxStop {
    fn stop(&self) {
        self.0.wake();
    }
}

struct LinuxReader {
    fd: Arc<OwnedFd>,
    stop: Arc<Waker>,
    buf: Vec<u8>,
}

impl Reader for LinuxReader {
    fn next(&mut self) -> Next {
        let buf = &mut self.buf;
        loop {
            let mut fds = [
                libc::pollfd {
                    fd: self.fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.stop.fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            // SAFETY: `fds` holds two pollfd.
            let n = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            if n < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Next::Gone;
            }
            if fds[1].revents & libc::POLLIN != 0 {
                return Next::Stopped;
            }
            if fds[0].revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0
                && fds[0].revents & libc::POLLIN == 0
            {
                return Next::Gone;
            }
            // SAFETY: reads into a local buffer.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                return Next::Report(buf[..n as usize].to_vec());
            }
            let e = io::Error::last_os_error();
            if n < 0
                && matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                )
            {
                continue;
            }
            return Next::Gone;
        }
    }
}

struct LinuxCalls {
    fd: Arc<OwnedFd>,
    numbered: bool,
}

/// How often a call that waits looks whether it was given up on.
const SLICE: Duration = Duration::from_millis(50);

impl LinuxCalls {
    /// Runs `f` on a thread of its own: hidraw's writes and feature calls block in the kernel
    /// whatever the descriptor's flags say. One given up on keeps the descriptor until it ends.
    fn helper<T: Send + 'static>(
        &self,
        call: &Call,
        f: impl FnOnce(RawFd) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let fd = self.fd.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("skathi-hid-call".into())
            .spawn(move || {
                let _ = tx.send(f(fd.as_raw_fd()));
            })?;
        loop {
            let left = call.left();
            let wait = left.map_or(SLICE, |l| l.min(SLICE));
            match rx.recv_timeout(wait) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("the call's thread ended"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if (call.cancelled)() || call.left().is_some_and(|l| l.is_zero()) {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
    }

    /// `report` led by its id, 0 where the device has none, as hidraw takes it.
    fn wire(&self, report: &[u8]) -> Vec<u8> {
        if self.numbered {
            report.to_vec()
        } else {
            std::iter::once(0).chain(report.iter().copied()).collect()
        }
    }
}

impl Calls for LinuxCalls {
    fn output(&mut self, _id: u8, report: &[u8], call: &Call) -> io::Result<()> {
        let buf = self.wire(report);
        self.helper(call, move |fd| {
            // SAFETY: writes from a buffer of the length given.
            let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
            if n < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })
    }

    fn set_feature(&mut self, _id: u8, report: &[u8], call: &Call) -> io::Result<()> {
        let mut buf = self.wire(report);
        let request = hidiocsfeature(buf.len())?;
        self.helper(call, move |fd| {
            ioctl(fd, request, buf.as_mut_ptr()).map(drop)
        })
    }

    fn get_feature(&mut self, id: u8, len: usize, call: &Call) -> io::Result<Vec<u8>> {
        let lead = usize::from(!self.numbered);
        let mut buf = vec![0u8; len + lead];
        buf[0] = id;
        let request = hidiocgfeature(buf.len())?;
        let mut got = self.helper(call, move |fd| {
            let n = ioctl(fd, request, buf.as_mut_ptr())?;
            buf.truncate(n as usize);
            Ok(buf)
        })?;
        got.drain(..lead.min(got.len()));
        Ok(got)
    }

    fn is_gone(&self, e: &io::Error) -> bool {
        is_gone(e)
    }
}

/// udevd tells the world it runs through this socket.
const UDEV_CONTROL: &str = "/run/udev/control";
const GROUP_KERNEL: u32 = 1;
const GROUP_UDEV: u32 = 2;

/// Inside these the kernel's uevents do not arrive.
fn sandboxed() -> bool {
    ["/.flatpak-info", "/run/.containerenv", "/.dockerenv"]
        .iter()
        .any(|p| Path::new(p).exists())
}

fn uevents(group: u32) -> io::Result<OwnedFd> {
    // SAFETY: socket() takes no pointers.
    let fd = cvt(unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            libc::NETLINK_KOBJECT_UEVENT,
        )
    })?;
    // SAFETY: just made, owned by nothing else.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: sockaddr_nl is plain data.
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_groups = group;
    // SAFETY: `addr` is a sockaddr_nl of the size given.
    cvt(unsafe {
        libc::bind(
            fd.as_raw_fd(),
            (&addr as *const libc::sockaddr_nl).cast(),
            size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    })?;
    Ok(fd)
}

pub(crate) struct Source {
    stop: Arc<Stop>,
    netlink: Option<OwnedFd>,
    inotify: Option<OwnedFd>,
    /// Without udev's events, a node's attributes changing counts too: udev sets its mode late.
    attributes: bool,
}

impl Source {
    pub(crate) fn new(stop: Arc<Stop>) -> io::Result<Source> {
        let udev = Path::new(UDEV_CONTROL).exists();
        let netlink = if sandboxed() {
            None
        } else {
            uevents(if udev { GROUP_UDEV } else { GROUP_KERNEL }).ok()
        };
        // SAFETY: inotify_init1 takes no pointers.
        let inotify = cvt(unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) })
            .ok()
            // SAFETY: just made, owned by nothing else.
            .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
        if let Some(fd) = &inotify {
            let dev = CString::new("/dev").unwrap_or_default();
            let events = libc::IN_CREATE
                | libc::IN_DELETE
                | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO
                | libc::IN_ATTRIB
                | libc::IN_ONLYDIR;
            // SAFETY: a valid C string.
            unsafe { libc::inotify_add_watch(fd.as_raw_fd(), dev.as_ptr(), events) };
        }
        if netlink.is_none() && inotify.is_none() {
            return Err(io::Error::last_os_error());
        }
        Ok(Source {
            stop,
            attributes: netlink.is_none() || !udev,
            netlink,
            inotify,
        })
    }

    fn uevent_for_hidraw(fd: RawFd) -> bool {
        let mut hit = false;
        let mut buf = [0u8; 8192];
        loop {
            // SAFETY: reads into a local buffer.
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS) {
                hit = true;
                continue;
            }
            if n <= 0 {
                return hit;
            }
            hit |= buf[..n as usize]
                .windows(17)
                .any(|w| w == b"SUBSYSTEM=hidraw\0");
        }
    }

    fn node_events(&self, fd: RawFd) -> bool {
        let mut changed = false;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: reads into a local buffer.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return changed;
            }
            let mut at = 0;
            let head = size_of::<libc::inotify_event>();
            while at + head <= n as usize {
                // SAFETY: the kernel wrote a whole event here; it may not be aligned.
                let event: libc::inotify_event =
                    unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
                let end = (at + head + event.len as usize).min(n as usize);
                let name = &buf[at + head..end];
                let attrib_only = event.mask & libc::IN_ATTRIB != 0
                    && event.mask & (libc::IN_CREATE | libc::IN_DELETE) == 0;
                if name.starts_with(b"hidraw") && (self.attributes || !attrib_only) {
                    changed = true;
                }
                at = end;
            }
        }
    }
}

impl crate::list::Source for Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke {
        let mut fds = vec![libc::pollfd {
            fd: self.stop.waker.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        for fd in [&self.netlink, &self.inotify].into_iter().flatten() {
            fds.push(libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let ms = timeout.map_or(-1, |t| {
            t.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
        });
        // SAFETY: `fds` holds as many pollfd as given.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if self.stop.is_set() {
            return Woke::Stop;
        }
        if n <= 0 {
            return Woke::Quiet;
        }
        let mut changed = false;
        for p in &fds[1..] {
            if p.revents & (libc::POLLIN | libc::POLLERR) == 0 {
                continue;
            }
            if self.netlink.as_ref().is_some_and(|f| f.as_raw_fd() == p.fd) {
                changed |= Self::uevent_for_hidraw(p.fd);
            } else {
                changed |= self.node_events(p.fd);
            }
        }
        if changed {
            Woke::Changed
        } else {
            Woke::Quiet
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    const PROBE_KBD: &[u8] = &[
        0x06, 0x00, 0xff, 0x09, 0x01, 0xa1, 0x01, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08, 0x85,
        0x01, 0x09, 0x01, 0x95, 0x3f, 0x81, 0x02, 0x09, 0x01, 0x91, 0x02, 0x85, 0x02, 0x09, 0x02,
        0x95, 0x04, 0x81, 0x02, 0x85, 0x03, 0x09, 0x03, 0x95, 0x10, 0xb1, 0x02, 0x85, 0x04, 0x09,
        0x04, 0x95, 0x04, 0xb1, 0x02, 0xc0, 0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x05, 0x05,
        0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x95, 0x08, 0x75, 0x01, 0x81, 0x02,
        0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x95, 0x05, 0x75,
        0x01, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91, 0x01, 0x05, 0x07, 0x19, 0x00, 0x2a, 0xff,
        0x00, 0x15, 0x00, 0x26, 0xff, 0x00, 0x95, 0x06, 0x75, 0x08, 0x81, 0x00, 0xc0,
    ];
    /// The FIDO U2F HID specification's descriptor.
    const FIDO: &[u8] = &[
        0x06, 0xd0, 0xf1, 0x09, 0x01, 0xa1, 0x01, 0x09, 0x20, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75,
        0x08, 0x95, 0x40, 0x81, 0x02, 0x09, 0x21, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08, 0x95,
        0x40, 0x91, 0x02, 0xc0,
    ];

    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Tree {
            let root = std::env::temp_dir().join(format!("sk-hid-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("class/hidraw")).unwrap();
            Tree(root)
        }

        fn dir(&self, at: &Path, files: &[(&str, &str)]) -> PathBuf {
            std::fs::create_dir_all(at).unwrap();
            for (name, value) in files {
                std::fs::write(at.join(name), format!("{value}\n")).unwrap();
            }
            at.to_path_buf()
        }

        /// A hidraw node of a HID device under `parent`, laid out as the kernel does.
        fn hidraw(&self, parent: &Path, hid: &str, n: u32, descriptor: &[u8]) {
            let hid = self.dir(&parent.join(hid), &[]);
            std::fs::write(hid.join("report_descriptor"), descriptor).unwrap();
            let node = self.dir(
                &hid.join("hidraw").join(format!("hidraw{n}")),
                &[(
                    "uevent",
                    &format!("MAJOR=243\nMINOR={n}\nDEVNAME=hidraw{n}"),
                )],
            );
            symlink(&hid, node.join("device")).unwrap();
            symlink(&node, self.0.join(format!("class/hidraw/hidraw{n}"))).unwrap();
        }

        fn usb(&self, at: &str, vendor: &str, product: &str) -> PathBuf {
            self.dir(
                &self.0.join("devices/pci0000:00/0000:00:14.0/usb1").join(at),
                &[
                    ("idVendor", vendor),
                    ("idProduct", product),
                    ("serial", "SKPROBE01"),
                    ("product", "probe"),
                ],
            )
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sysfs_lists_usb_hid_interfaces_with_their_collections() {
        let t = Tree::new("list");
        let probe = t.usb("1-2", "1209", "0001");
        let iface = t.dir(&probe.join("1-2:1.2"), &[("bInterfaceNumber", "02")]);
        t.hidraw(&iface, "0003:1209:0001.0005", 0, PROBE_KBD);
        let key = t.usb("1-3", "1050", "0407");
        let iface = t.dir(&key.join("1-3:1.0"), &[("bInterfaceNumber", "00")]);
        t.hidraw(&iface, "0003:1050:0407.0006", 1, FIDO);
        let i2c = t.dir(&t.0.join("devices/platform/i2c-1/i2c-ELAN0001:00"), &[]);
        t.hidraw(&i2c, "0018:04F3:3195.0007", 2, PROBE_KBD);

        let mut found = devices_in(&t.0, "/dev");
        found.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(found.len(), 2);
        let p = &found[1];
        assert_eq!(p.id, "0003:1209:0001.0005");
        assert_eq!(p.node, "/dev/hidraw0");
        assert_eq!(
            (p.vendor_id, p.product_id, p.interface),
            (0x1209, 0x0001, Some(2))
        );
        assert_eq!(p.serial_number.as_deref(), Some("SKPROBE01"));
        assert_eq!(p.collections.len(), 1);
        assert!(p.has_blocked());
        assert!(found[0].collections.is_empty());
    }

    #[test]
    fn an_open_node_that_is_not_the_listed_device_is_refused() {
        let t = Tree::new("changed");
        let probe = t.usb("1-2", "1209", "0001");
        let iface = t.dir(&probe.join("1-2:1.2"), &[("bInterfaceNumber", "02")]);
        t.hidraw(&iface, "0003:1209:0001.0005", 0, PROBE_KBD);
        let listed = devices_in(&t.0, "/dev").remove(0);
        let seen = |bus, ids, hid: &str, descriptor| Seen {
            bus,
            ids,
            hid: Some(hid.to_string()),
            descriptor,
        };
        let id = "0003:1209:0001.0005";
        assert!(seen(BUS_USB, (0x1209, 1), id, PROBE_KBD).is(&listed));
        assert!(!seen(5, (0x1209, 1), id, PROBE_KBD).is(&listed));
        assert!(!seen(BUS_USB, (0x1209, 2), id, PROBE_KBD).is(&listed));
        assert!(!seen(BUS_USB, (0x1209, 1), "0003:1209:0001.0009", PROBE_KBD).is(&listed));
        let plain = &PROBE_KBD[..51];
        assert!(!seen(BUS_USB, (0x1209, 1), id, plain).is(&listed));
        assert!(!seen(BUS_USB, (0x1209, 1), id, &PROBE_KBD[..50]).is(&listed));
    }

    #[test]
    fn a_feature_buffer_too_long_for_the_request_is_refused() {
        assert_eq!(hidiocgfeature(17).unwrap(), 0xc011_4807);
        let e = hidiocsfeature(0x4000).unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EINVAL));
    }
}
