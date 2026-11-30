//! Which ports "permissions.serial" allows: a path or name, `*` standing for the rest of a name
//! but never for a `/`, or `"*"` for every serial port.

pub(crate) struct Rules {
    entries: Vec<String>,
    pub embedded: bool,
}

impl Rules {
    pub fn current() -> Rules {
        Rules {
            entries: crate::permissions::current().serial.clone(),
            embedded: crate::embed::active(),
        }
    }

    #[cfg(test)]
    pub fn of(entries: &[&str]) -> Rules {
        Rules {
            entries: entries.iter().map(|e| e.to_string()).collect(),
            embedded: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether a rule allows one of `names`: the path given, and the node a link leads to.
    pub fn allows(&self, names: &[&str]) -> bool {
        names
            .iter()
            .any(|name| self.entries.iter().any(|rule| matches(rule, name)))
    }
}

fn matches(rule: &str, name: &str) -> bool {
    if rule == "*" {
        return true;
    }
    if cfg!(windows) {
        let plain = |s: &str| s.strip_prefix(r"\\.\").unwrap_or(s).to_ascii_uppercase();
        glob(plain(rule).as_bytes(), plain(name).as_bytes())
    } else {
        glob(rule.as_bytes(), name.as_bytes())
    }
}

fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => {
            let mut i = 0;
            loop {
                if glob(rest, &name[i..]) {
                    return true;
                }
                if i == name.len() || name[i] == b'/' {
                    return false;
                }
                i += 1;
            }
        }
        Some((c, rest)) => name.first() == Some(c) && glob(rest, &name[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_stands_for_the_rest_of_a_name_and_never_crosses_a_slash() {
        let r = Rules::of(&["/dev/ttyUSB*", "/dev/serial/by-id/usb-FTDI_*-port0"]);
        assert!(r.allows(&["/dev/ttyUSB0"]));
        assert!(r.allows(&["/dev/ttyUSB12"]));
        assert!(r.allows(&["/dev/serial/by-id/usb-FTDI_A50285BI-if00-port0"]));
        assert!(!r.allows(&["/dev/ttyACM0"]));
        assert!(!r.allows(&["/dev/ttyUSB0/../ttyS0"]));
        assert!(!r.allows(&["/dev/serial/by-id/usb-FTDI_A/x-port0"]));
        let dev = Rules::of(&["/dev/*"]);
        assert!(dev.allows(&["/dev/ttyS1"]));
        assert!(!dev.allows(&["/dev/serial/by-id/usb-x"]));
    }

    #[test]
    fn a_link_is_allowed_by_its_own_path_or_by_where_it_leads() {
        let link = "/dev/serial/by-id/usb-1a86_USB_Serial-if00-port0";
        assert!(Rules::of(&["/dev/ttyUSB0"]).allows(&[link, "/dev/ttyUSB0"]));
        assert!(Rules::of(&[link]).allows(&[link, "/dev/ttyUSB0"]));
        assert!(!Rules::of(&["/dev/ttyUSB1"]).allows(&[link, "/dev/ttyUSB0"]));
    }

    #[test]
    fn every_port_or_none() {
        assert!(Rules::of(&["*"]).allows(&["/dev/cu.usbserial-1"]));
        assert!(Rules::of(&["*"]).allows(&["COM7"]));
        assert!(!Rules::of(&[]).allows(&["COM7"]));
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_compare_without_case_or_device_prefix() {
        let r = Rules::of(&["COM3", r"\\.\com1*"]);
        assert!(r.allows(&["com3"]));
        assert!(r.allows(&[r"\\.\COM3"]));
        assert!(r.allows(&["COM12"]));
        assert!(!r.allows(&["COM4"]));
    }
}
