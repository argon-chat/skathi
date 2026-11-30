//! Which ports "permissions.serial" allows: a path or name, `*` standing for the rest of a name
//! but never for a `/`, `"*"` for every serial port, or a USB device by its ids.

use sk_serial::Usb;

use crate::permissions::{SerialRule, SerialUsb};

pub(crate) struct Rules {
    entries: Vec<SerialRule>,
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
            entries: entries
                .iter()
                .map(|e| SerialRule::Port(e.to_string()))
                .collect(),
            embedded: false,
        }
    }

    #[cfg(test)]
    pub fn with(entries: Vec<SerialRule>) -> Rules {
        Rules {
            entries,
            embedded: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether a port's USB device matters to any rule.
    pub fn by_usb(&self) -> bool {
        self.entries.iter().any(|r| matches!(r, SerialRule::Usb(_)))
    }

    /// Whether a rule allows one of `names` (the path given, the node a link leads to, the
    /// port's links) or the USB device behind the port.
    pub fn allows(&self, names: &[&str], usb: Option<&Usb>) -> bool {
        self.entries.iter().any(|rule| match rule {
            SerialRule::Port(rule) => names.iter().any(|name| matches(rule, name)),
            SerialRule::Usb(rule) => usb.is_some_and(|usb| usb_matches(rule, usb)),
        })
    }
}

fn usb_matches(rule: &SerialUsb, usb: &Usb) -> bool {
    rule.vendor_id == usb.vendor_id
        && rule.product_id.is_none_or(|id| id == usb.product_id)
        && rule.serial_number.as_ref().is_none_or(|want| {
            usb.serial_number
                .as_ref()
                .is_some_and(|has| same_serial(has, want))
        })
        && rule.interface.is_none_or(|n| usb.interface == Some(n))
}

/// Windows reports a serial number in capitals, whatever the device says.
fn same_serial(has: &str, want: &str) -> bool {
    if cfg!(windows) {
        has.eq_ignore_ascii_case(want)
    } else {
        has == want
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
        let allows = |name: &str| r.allows(&[name], None);
        assert!(allows("/dev/ttyUSB0"));
        assert!(allows("/dev/ttyUSB12"));
        assert!(allows("/dev/serial/by-id/usb-FTDI_A50285BI-if00-port0"));
        assert!(!allows("/dev/ttyACM0"));
        assert!(!allows("/dev/ttyUSB0/../ttyS0"));
        assert!(!allows("/dev/serial/by-id/usb-FTDI_A/x-port0"));
        let dev = Rules::of(&["/dev/*"]);
        assert!(dev.allows(&["/dev/ttyS1"], None));
        assert!(!dev.allows(&["/dev/serial/by-id/usb-x"], None));
    }

    #[test]
    fn a_link_is_allowed_by_its_own_path_or_by_where_it_leads() {
        let link = "/dev/serial/by-id/usb-1a86_USB_Serial-if00-port0";
        assert!(Rules::of(&["/dev/ttyUSB0"]).allows(&[link, "/dev/ttyUSB0"], None));
        assert!(Rules::of(&[link]).allows(&[link, "/dev/ttyUSB0"], None));
        assert!(!Rules::of(&["/dev/ttyUSB1"]).allows(&[link, "/dev/ttyUSB0"], None));
    }

    #[test]
    fn every_port_or_none() {
        assert!(Rules::of(&["*"]).allows(&["/dev/cu.usbserial-1"], None));
        assert!(Rules::of(&["*"]).allows(&["COM7"], None));
        assert!(!Rules::of(&[]).allows(&["COM7"], None));
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_compare_without_case_or_device_prefix() {
        let r = Rules::of(&["COM3", r"\\.\com1*"]);
        assert!(r.allows(&["com3"], None));
        assert!(r.allows(&[r"\\.\COM3"], None));
        assert!(r.allows(&["COM12"], None));
        assert!(!r.allows(&["COM4"], None));
    }

    fn device(vendor_id: u16, product_id: u16, serial: Option<&str>, interface: u8) -> Usb {
        Usb {
            vendor_id,
            product_id,
            serial_number: serial.map(str::to_string),
            interface: Some(interface),
            ..Default::default()
        }
    }

    #[test]
    fn a_usb_rule_allows_the_device_by_what_it_names_and_nothing_by_a_path() {
        let rules = |usb: SerialUsb| Rules::with(vec![SerialRule::Usb(usb)]);
        let ftdi = device(0x0403, 0x6001, Some("A50285BI"), 0);
        let other_ftdi = device(0x0403, 0x6001, Some("A1B2C3D4"), 0);
        let ch340 = device(0x1a86, 0x7523, None, 0);
        let probe1 = device(0x1209, 0x0001, Some("SKPROBE01"), 2);

        let vendor = rules(SerialUsb::new(0x0403));
        assert!(vendor.allows(&["COM3"], Some(&ftdi)));
        assert!(vendor.allows(&["COM3"], Some(&other_ftdi)));
        assert!(!vendor.allows(&["COM3"], Some(&ch340)));
        assert!(!vendor.allows(&["COM3"], None));

        let one = rules(
            SerialUsb::new(0x0403)
                .product_id(0x6001)
                .serial_number("A50285BI"),
        );
        assert!(one.allows(&[], Some(&ftdi)));
        let lower = rules(SerialUsb::new(0x0403).serial_number("a50285bi"));
        assert_eq!(lower.allows(&[], Some(&ftdi)), cfg!(windows));
        assert!(!one.allows(&[], Some(&other_ftdi)));
        assert!(!one.allows(&[], Some(&ch340)));
        let no_serial = rules(SerialUsb::new(0x1a86).serial_number("X"));
        assert!(!no_serial.allows(&[], Some(&ch340)));

        let product = rules(SerialUsb::new(0x0403).product_id(0x6015));
        assert!(!product.allows(&[], Some(&ftdi)));

        let second = rules(SerialUsb::new(0x1209).interface(2));
        assert!(second.allows(&[], Some(&probe1)));
        assert!(!second.allows(&[], Some(&device(0x1209, 0x0001, Some("SKPROBE01"), 0))));
        let unknown = Usb {
            interface: None,
            ..probe1.clone()
        };
        assert!(!second.allows(&[], Some(&unknown)));
    }
}
