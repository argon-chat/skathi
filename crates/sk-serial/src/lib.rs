//! Serial ports for Skathi's `skathi:serial`: which paths are ports, opening one for this process
//! alone, its settings, reads with timeouts, writes, the modem lines and unplug detection.
//! Nothing here knows about JS; every call answers through a callback from the port's thread.

mod error;
mod list;
mod port;
mod rs485;
mod settings;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use unix as sys;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as sys;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("sk-serial supports Linux, macOS and Windows");

pub use error::{Code, Error, Result};
pub use list::{list, natural, watch, PortInfo, Usb, Watch};
pub use port::{open, Allow, Config, Opened, Port, Reply};
pub use settings::{
    Buffers, Field, Flow, Lines, Parity, ReadOptions, Rs485, Settings, SettingsPatch, Signals,
};

/// A port found by [`open`] and handed to its `allow` before anything opens it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The path or name as the app gave it.
    pub given: String,
    /// Unix: the device node the path leads to. Windows: the port's name as the system spells it.
    pub real: String,
    /// What USB says of the port's device, found by its name before it opens; looked up only
    /// when [`Config::usb`] asks for it.
    pub usb: Option<Usb>,
    /// Linux: the links under /dev/serial/by-id and by-path that lead to the port.
    pub aliases: Vec<String>,
    #[cfg(unix)]
    pub(crate) device: u64,
}

impl Target {
    #[cfg(test)]
    pub(crate) fn plain(path: &str, #[cfg_attr(not(unix), allow(unused))] device: u64) -> Target {
        Target {
            given: path.into(),
            real: path.into(),
            usb: None,
            aliases: Vec::new(),
            #[cfg(unix)]
            device,
        }
    }

    /// `given` before it is known to be a port: what `allow` decides on when it is not one.
    pub(crate) fn unresolved(given: &str) -> Target {
        Target {
            given: given.into(),
            real: given.into(),
            usb: None,
            aliases: Vec::new(),
            #[cfg(unix)]
            device: 0,
        }
    }

    /// The device, as one port of this process holds it.
    pub(crate) fn key(&self) -> String {
        #[cfg(unix)]
        return self.device.to_string();
        #[cfg(windows)]
        return self.real.to_ascii_uppercase();
    }

    /// What a rule may match: the path given, the node it leads to, and the links to that node.
    pub fn names(&self) -> Vec<&str> {
        let mut names = vec![self.given.as_str()];
        for n in std::iter::once(&self.real).chain(&self.aliases) {
            if !names.contains(&n.as_str()) {
                names.push(n);
            }
        }
        names
    }
}

/// An absolute path under /dev with no empty, `.` or `..` part.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn unix_name_ok(path: &str) -> bool {
    path.strip_prefix("/dev/").is_some_and(|rest| {
        !path.contains('\0')
            && rest
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
    })
}

/// The port name in `given`, which may start with `\\.\`; `None` for a path or anything a
/// device name cannot be.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_name(given: &str) -> Option<&str> {
    let name = match given.get(..4) {
        Some(r"\\.\") => &given[4..],
        _ => given,
    };
    let bad = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    (!name.is_empty() && name.len() <= 64 && !name.contains(bad)).then_some(name)
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::{Reply, Result};

    /// The answer of a call, to be had later.
    pub(crate) fn later<T: Send + 'static>(
        call: impl FnOnce(Reply<T>),
    ) -> mpsc::Receiver<Result<T>> {
        let (tx, rx) = mpsc::channel();
        call(Box::new(move |r| {
            let _ = tx.send(r);
        }));
        rx
    }

    pub(crate) fn answer<T: Send + 'static>(call: impl FnOnce(Reply<T>)) -> Result<T> {
        later(call)
            .recv_timeout(Duration::from_secs(10))
            .expect("the port answers")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unix_port_is_a_plain_path_under_dev() {
        for ok in [
            "/dev/ttyUSB0",
            "/dev/serial/by-id/usb-FTDI_A50285BI-if00-port0",
            "/dev/cu.usbserial-1",
        ] {
            assert!(unix_name_ok(ok), "{ok}");
        }
        for bad in [
            "/dev/",
            "/dev/../etc/passwd",
            "/dev/serial/../../etc/shadow",
            "/dev/./ttyS0",
            "/dev//ttyS0",
            "/dev/ttyS0/",
            "dev/ttyS0",
            "/tmp/ttyS0",
            "/devices/ttyS0",
            "/dev/tty\0S0",
        ] {
            assert!(!unix_name_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_windows_port_is_a_bare_name() {
        assert_eq!(windows_name("COM3"), Some("COM3"));
        assert_eq!(windows_name(r"\\.\COM10"), Some("COM10"));
        for bad in [
            "",
            r"\\.\",
            r"C:\COM3",
            r"\\server\share\COM3",
            r"\\.\C:",
            r"\\?\COM3",
            "COM3:",
            "../COM3",
            "COM3/x",
        ] {
            assert_eq!(windows_name(bad), None, "{bad:?}");
        }
    }
}
