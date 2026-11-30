//! Linux: the ports sysfs lists under /sys/class/tty, USB data from the device above each, links
//! from /dev/serial, and a watch on uevents or, where they do not arrive, on /dev.

use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::cvt;
use crate::list::{Stop, Woke};
use crate::{PortInfo, Usb};

pub(crate) fn ports() -> io::Result<Vec<PortInfo>> {
    let sys = Path::new("/sys");
    if !sys.join("class/tty").is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "sysfs is not mounted at /sys",
        ));
    }
    Ok(ports_in(sys, Path::new("/dev")))
}

/// USB data of the device behind the tty with this device number.
pub(super) fn usb_of(_real: &str, device: u64) -> Option<Usb> {
    usb_of_in(Path::new("/sys"), device)
}

fn usb_of_in(sys: &Path, device: u64) -> Option<Usb> {
    let dev = device as libc::dev_t;
    let node = sys.join(format!(
        "dev/char/{}:{}",
        libc::major(dev),
        libc::minor(dev)
    ));
    usb_above(&node.join("device"))
}

fn text(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn hex(path: &Path) -> Option<u16> {
    u16::from_str_radix(&text(path)?, 16).ok()
}

/// The USB device above `device` in sysfs, and the interface the port sits on.
fn usb_above(device: &Path) -> Option<Usb> {
    let real = std::fs::canonicalize(device).ok()?;
    let mut interface = None;
    for dir in real.ancestors() {
        if interface.is_none() {
            interface =
                text(&dir.join("bInterfaceNumber")).and_then(|n| u8::from_str_radix(&n, 16).ok());
        }
        if let Some(vendor_id) = hex(&dir.join("idVendor")) {
            return Some(Usb {
                vendor_id,
                product_id: hex(&dir.join("idProduct"))?,
                serial_number: text(&dir.join("serial")),
                manufacturer: text(&dir.join("manufacturer")),
                product: text(&dir.join("product")),
                interface,
            });
        }
        if dir.file_name() == Some(OsStr::new("devices")) {
            break;
        }
    }
    None
}

/// The node's name under /dev, which udev may have put in a folder.
fn devname(class: &Path) -> Option<String> {
    let uevent = std::fs::read_to_string(class.join("uevent")).ok()?;
    uevent
        .lines()
        .find_map(|l| l.strip_prefix("DEVNAME="))
        .map(str::to_string)
}

/// The links in /dev/serial/by-id and by-path, by the real path of the node they lead to.
fn aliases_in(dev: &Path) -> HashMap<PathBuf, Vec<String>> {
    let mut out: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for folder in ["serial/by-id", "serial/by-path"] {
        let Ok(entries) = std::fs::read_dir(dev.join(folder)) else {
            continue;
        };
        for entry in entries.flatten() {
            let (Ok(node), Some(link)) = (
                std::fs::canonicalize(entry.path()),
                entry.file_name().to_str().map(str::to_string),
            ) else {
                continue;
            };
            out.entry(node)
                .or_default()
                .push(format!("/dev/{folder}/{link}"));
        }
    }
    for list in out.values_mut() {
        list.sort();
    }
    out
}

/// The links in /dev/serial that lead to the node at `real`.
pub(super) fn aliases_of(real: &str) -> Vec<String> {
    aliases_of_in(Path::new("/dev"), Path::new(real))
}

fn aliases_of_in(dev: &Path, real: &Path) -> Vec<String> {
    aliases_in(dev).remove(real).unwrap_or_default()
}

/// The ports under `sys` whose nodes are in `dev`: a tty with a device behind it, as
/// [`super::os::is_port`] has it, less the placeholders 8250 makes for UARTs that are not there.
fn ports_in(sys: &Path, dev: &Path) -> Vec<PortInfo> {
    let Ok(entries) = std::fs::read_dir(sys.join("class/tty")) else {
        return Vec::new();
    };
    let mut aliases = aliases_in(dev);
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let class = entry.path();
        let device = class.join("device");
        if !device.exists() || text(&class.join("type")).as_deref() == Some("0") {
            continue;
        }
        let Some(node) = devname(&class).or_else(|| entry.file_name().to_str().map(str::to_string))
        else {
            continue;
        };
        let Ok(real) = std::fs::canonicalize(dev.join(&node)) else {
            continue;
        };
        let usb = usb_above(&device);
        let base = Path::new(&node)
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or(&node)
            .to_string();
        out.push(PortInfo {
            path: format!("/dev/{node}"),
            name: usb.as_ref().and_then(|u| u.product.clone()).unwrap_or(base),
            aliases: aliases.remove(&real).unwrap_or_default(),
            usb,
        });
    }
    out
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

const DIR_EVENTS: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_ATTRIB
    | libc::IN_ONLYDIR;

/// A node made or removed in /dev counts even where uevents arrive: a sandbox may hide them
/// without any marker of its own.
const NODE_EVENTS: u32 =
    libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO;

pub(crate) struct Source {
    stop: Arc<Stop>,
    netlink: Option<OwnedFd>,
    inotify: Option<OwnedFd>,
    /// Without udev's events, a node's attributes changing in /dev counts too.
    all_of_dev: bool,
    dev_watch: Option<i32>,
    link_watches: Vec<i32>,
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
        if netlink.is_none() && inotify.is_none() {
            return Err(io::Error::last_os_error());
        }
        let mut source = Source {
            stop,
            all_of_dev: netlink.is_none() || !udev,
            netlink,
            inotify,
            dev_watch: None,
            link_watches: Vec::new(),
        };
        source.dev_watch = source.add_watch("/dev");
        source.watch_links();
        Ok(source)
    }

    fn add_watch(&self, path: &str) -> Option<i32> {
        let fd = self.inotify.as_ref()?.as_raw_fd();
        let path = CString::new(path).ok()?;
        // SAFETY: a valid C string.
        cvt(unsafe { libc::inotify_add_watch(fd, path.as_ptr(), DIR_EVENTS) }).ok()
    }

    /// udev makes the links once a port is ready: a watch on them hears of USB ports where
    /// uevents stay silent.
    fn watch_links(&mut self) {
        if self.link_watches.len() == 2 {
            return;
        }
        let watches: Vec<i32> = ["/dev/serial/by-id", "/dev/serial/by-path"]
            .iter()
            .filter_map(|p| self.add_watch(p))
            .collect();
        self.link_watches = watches;
    }

    fn uevent_for_tty(&self, fd: RawFd) -> bool {
        let mut tty = false;
        let mut buf = [0u8; 8192];
        loop {
            // SAFETY: reads into a local buffer.
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOBUFS) {
                // Events were dropped: any of them may have been a port.
                tty = true;
                continue;
            }
            if n <= 0 {
                return tty;
            }
            let msg = &buf[..n as usize];
            tty |= msg.windows(14).any(|w| w == b"SUBSYSTEM=tty\0");
        }
    }

    fn inotify_events(&mut self, fd: RawFd) -> bool {
        let mut changed = false;
        let mut serial_dir = false;
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: reads into a local buffer.
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            let mut at = 0;
            let head = size_of::<libc::inotify_event>();
            while at + head <= n as usize {
                // SAFETY: the kernel wrote a whole event here; it may not be aligned.
                let event: libc::inotify_event =
                    unsafe { std::ptr::read_unaligned(buf[at..].as_ptr().cast()) };
                let name_end = (at + head + event.len as usize).min(n as usize);
                let name = &buf[at + head..name_end];
                let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
                if Some(event.wd) == self.dev_watch {
                    if name == b"serial" {
                        serial_dir = true;
                        changed = true;
                    } else if self.all_of_dev || event.mask & NODE_EVENTS != 0 {
                        changed = true;
                    }
                } else if event.mask & libc::IN_IGNORED != 0 {
                    self.link_watches.retain(|w| *w != event.wd);
                    changed = true;
                } else {
                    changed = true;
                }
                at = name_end;
            }
        }
        if serial_dir || self.link_watches.len() < 2 {
            self.watch_links();
        }
        changed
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
                changed |= self.uevent_for_tty(p.fd);
            } else {
                changed |= self.inotify_events(p.fd);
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
    use super::*;
    use std::os::unix::fs::symlink;

    struct Tree(PathBuf);

    impl Tree {
        fn new(name: &str) -> Tree {
            let root =
                std::env::temp_dir().join(format!("sk-serial-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for dir in [
                "sys/class/tty",
                "sys/dev/char",
                "dev/serial/by-id",
                "dev/serial/by-path",
            ] {
                std::fs::create_dir_all(root.join(dir)).unwrap();
            }
            Tree(root)
        }

        fn sys(&self) -> PathBuf {
            self.0.join("sys")
        }

        fn dev(&self) -> PathBuf {
            self.0.join("dev")
        }

        fn dir(&self, at: &Path, files: &[(&str, &str)]) -> PathBuf {
            std::fs::create_dir_all(at).unwrap();
            for (name, value) in files {
                std::fs::write(at.join(name), format!("{value}\n")).unwrap();
            }
            at.to_path_buf()
        }

        /// A tty of the device at `parent`, as the kernel lays one out, and its node in /dev.
        fn tty(
            &self,
            parent: &Path,
            name: &str,
            (major, minor): (u32, u32),
            files: &[(&str, &str)],
        ) {
            let dir = self.dir(&parent.join("tty").join(name), files);
            symlink(parent, dir.join("device")).unwrap();
            symlink(&dir, self.sys().join("class/tty").join(name)).unwrap();
            symlink(&dir, self.sys().join(format!("dev/char/{major}:{minor}"))).unwrap();
            std::fs::write(self.dev().join(name), "").unwrap();
        }

        /// A tty with no device behind it, such as a console or a pseudo-terminal.
        fn bare(&self, class: &str, name: &str) {
            self.dir(&self.sys().join("class").join(class).join(name), &[]);
            std::fs::write(self.dev().join(name), "").unwrap();
        }

        fn link(&self, folder: &str, name: &str, node: &str) {
            symlink(format!("../../{node}"), self.dev().join(folder).join(name)).unwrap();
        }

        fn usb(&self, at: &str, vendor: &str, product: &str, serial: Option<&str>) -> PathBuf {
            let mut files = vec![
                ("idVendor", vendor),
                ("idProduct", product),
                ("manufacturer", "Maker"),
                ("product", "Gadget"),
            ];
            files.extend(serial.map(|s| ("serial", s)));
            self.dir(
                &self
                    .sys()
                    .join("devices/pci0000:00/0000:00:14.0/usb1")
                    .join(at),
                &files,
            )
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sysfs_lists_ports_with_their_usb_data_and_links_and_nothing_else() {
        let t = Tree::new("ports");

        let ftdi = t.usb("1-1", "0403", "6001", Some("A50285BI"));
        let iface = t.dir(&ftdi.join("1-1:1.0"), &[("bInterfaceNumber", "00")]);
        let port = t.dir(&iface.join("ttyUSB0"), &[]);
        t.tty(
            &port,
            "ttyUSB0",
            (188, 0),
            &[("uevent", "MAJOR=188\nMINOR=0\nDEVNAME=ttyUSB0")],
        );
        t.link(
            "serial/by-id",
            "usb-FTDI_FT232R_USB_UART_A50285BI-if00-port0",
            "ttyUSB0",
        );
        t.link(
            "serial/by-path",
            "pci-0000:00:14.0-usb-0:1:1.0-port0",
            "ttyUSB0",
        );

        let probe = t.usb("1-2", "1209", "0001", Some("SKPROBE01"));
        for (n, number) in [(0, 0u8), (1, 2)] {
            let iface = t.dir(
                &probe.join(format!("1-2:1.{number}")),
                &[("bInterfaceNumber", &format!("{number:02x}"))],
            );
            t.tty(&iface, &format!("ttyACM{n}"), (166, n), &[]);
        }

        let uarts = t.dir(&t.sys().join("devices/platform/serial8250"), &[]);
        t.tty(&uarts, "ttyS0", (4, 64), &[("type", "4")]);
        t.tty(&uarts, "ttyS1", (4, 65), &[("type", "0")]);

        for name in ["console", "tty", "tty0", "ptmx", "ptyp0"] {
            t.bare("tty", name);
        }
        let wdt = t.dir(&t.sys().join("devices/platform/wdt"), &[]);
        t.dir(&t.sys().join("class/watchdog/watchdog0"), &[]);
        symlink(&wdt, t.sys().join("class/watchdog/watchdog0/device")).unwrap();
        std::fs::write(t.dev().join("watchdog0"), "").unwrap();

        let mut found = ports_in(&t.sys(), &t.dev());
        found.sort_by(|a, b| a.path.cmp(&b.path));
        let paths: Vec<&str> = found.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            paths,
            ["/dev/ttyACM0", "/dev/ttyACM1", "/dev/ttyS0", "/dev/ttyUSB0"]
        );

        let usb0 = &found[3];
        assert_eq!(
            usb0.usb,
            Some(Usb {
                vendor_id: 0x0403,
                product_id: 0x6001,
                serial_number: Some("A50285BI".into()),
                manufacturer: Some("Maker".into()),
                product: Some("Gadget".into()),
                interface: Some(0),
            })
        );
        assert_eq!(
            usb0.aliases,
            [
                "/dev/serial/by-id/usb-FTDI_FT232R_USB_UART_A50285BI-if00-port0",
                "/dev/serial/by-path/pci-0000:00:14.0-usb-0:1:1.0-port0",
            ]
        );

        for (port, interface) in [(&found[0], 0), (&found[1], 2)] {
            let usb = port.usb.as_ref().unwrap();
            assert_eq!((usb.vendor_id, usb.product_id), (0x1209, 0x0001));
            assert_eq!(usb.serial_number.as_deref(), Some("SKPROBE01"));
            assert_eq!(usb.interface, Some(interface));
            assert!(port.aliases.is_empty());
        }

        assert_eq!((&found[2].usb, found[2].name.as_str()), (&None, "ttyS0"));

        let serial_of = |major, minor| {
            usb_of_in(&t.sys(), libc::makedev(major, minor) as u64).and_then(|u| u.serial_number)
        };
        assert_eq!(serial_of(188, 0), Some("A50285BI".into()));
        assert_eq!(serial_of(4, 64), None);
    }

    #[test]
    fn the_links_to_a_node_are_names_a_rule_may_match() {
        let t = Tree::new("aliases");
        let ftdi = t.usb("1-1", "0403", "6001", Some("A50285BI"));
        t.tty(&ftdi, "ttyUSB0", (188, 0), &[]);
        t.tty(&ftdi, "ttyUSB1", (188, 1), &[]);
        let by_id = "usb-FTDI_FT232R_USB_UART_A50285BI-if00-port0";
        t.link("serial/by-id", by_id, "ttyUSB0");
        t.link(
            "serial/by-path",
            "pci-0000:00:14.0-usb-0:1:1.0-port0",
            "ttyUSB0",
        );

        let real = t.dev().join("ttyUSB0").canonicalize().unwrap();
        let aliases = aliases_of_in(&t.dev(), &real);
        assert_eq!(
            aliases,
            [
                format!("/dev/serial/by-id/{by_id}"),
                "/dev/serial/by-path/pci-0000:00:14.0-usb-0:1:1.0-port0".to_string(),
            ]
        );
        let target = crate::Target {
            aliases,
            ..crate::Target::plain("/dev/ttyUSB0", 0)
        };
        assert!(target
            .names()
            .contains(&format!("/dev/serial/by-id/{by_id}").as_str()));

        let other = t.dev().join("ttyUSB1").canonicalize().unwrap();
        assert!(aliases_of_in(&t.dev(), &other).is_empty());
    }

    #[test]
    fn a_port_without_its_node_is_not_listed() {
        let t = Tree::new("nonode");
        let dev = t.usb("1-3", "1a86", "7523", None);
        let iface = t.dir(&dev.join("1-3:1.0"), &[("bInterfaceNumber", "00")]);
        t.tty(&iface, "ttyUSB3", (188, 3), &[]);
        let listed = ports_in(&t.sys(), &t.dev());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].usb.as_ref().unwrap().serial_number, None);
        std::fs::remove_file(t.dev().join("ttyUSB3")).unwrap();
        assert_eq!(ports_in(&t.sys(), &t.dev()), []);
    }
}
