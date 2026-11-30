//! Which USB devices "permissions.usb" allows, and which of their interfaces an app may claim: a
//! rule names a device by its USB ids, may list the interface numbers, and names the protected
//! classes it opens.

use sk_usb::{DeviceInfo, Interface};

use crate::permissions::{UsbClass, UsbRule};

pub(crate) struct Rules {
    entries: Vec<UsbRule>,
    pub embedded: bool,
}

/// What `usb.list()` and `usb.open()` take to pick devices; it never widens the rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub serial_number: Option<String>,
    /// The device's class or the class of one of its interfaces.
    pub class_code: Option<u8>,
}

impl Rules {
    pub fn current() -> Rules {
        Rules {
            entries: crate::permissions::current().usb.clone(),
            embedded: crate::embed::active(),
        }
    }

    #[cfg(test)]
    pub fn with(entries: Vec<UsbRule>) -> Rules {
        Rules {
            entries,
            embedded: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn matching<'a>(&'a self, d: &'a DeviceInfo) -> impl Iterator<Item = &'a UsbRule> {
        self.entries.iter().filter(|r| device_matches(r, d))
    }

    pub fn allows(&self, d: &DeviceInfo) -> bool {
        self.matching(d).next().is_some()
    }

    /// Whether the app may claim `interface` of `d`, or what the rules lack.
    pub fn claimable(&self, d: &DeviceInfo, interface: &Interface) -> Result<(), String> {
        let n = interface.number;
        let classes: Vec<UsbClass> = interface
            .protected()
            .into_iter()
            .filter_map(UsbClass::from_name)
            .collect();
        let rules: Vec<&UsbRule> = self.matching(d).collect();
        let listed: Vec<&&UsbRule> = rules
            .iter()
            .filter(|r| r.interfaces.as_ref().is_none_or(|l| l.contains(&n)))
            .collect();
        if listed.is_empty() {
            return Err(if self.embedded {
                format!("interface {n} is not among the interfaces the program this app is embedded in allows with Builder::allow_usb")
            } else {
                format!("interface {n} is not in the \"interfaces\" of a rule of \"permissions.usb\" for this device; add it there")
            });
        }
        let covers = |r: &&&UsbRule| classes.iter().all(|c| r.protected_interfaces.contains(c));
        if listed.iter().any(covers) {
            return Ok(());
        }
        let missing = listed
            .iter()
            .find_map(|r| {
                classes
                    .iter()
                    .find(|c| !r.protected_interfaces.contains(*c))
            })
            .or(classes.first());
        let name = missing.map_or("", |c| c.name());
        Err(if self.embedded {
            format!("interface {n} is of the protected class {name}; the program this app is embedded in allows it with UsbRule::protected_interface")
        } else {
            format!("interface {n} is of the protected class {name}; a rule of \"permissions.usb\" for this device opens it with \"protectedInterfaces\": [\"{name}\"]")
        })
    }
}

fn device_matches(rule: &UsbRule, d: &DeviceInfo) -> bool {
    rule.vendor_id == d.vendor_id
        && rule.product_id.is_none_or(|id| id == d.product_id)
        && rule.serial_number.as_ref().is_none_or(|want| {
            d.serial_number
                .as_ref()
                .is_some_and(|has| same_serial(has, want))
        })
}

/// Windows reports a serial number in capitals, whatever the device says.
fn same_serial(has: &str, want: &str) -> bool {
    if cfg!(windows) {
        has.eq_ignore_ascii_case(want)
    } else {
        has == want
    }
}

impl Filter {
    pub fn picks(&self, d: &DeviceInfo) -> bool {
        self.vendor_id.is_none_or(|v| v == d.vendor_id)
            && self.product_id.is_none_or(|p| p == d.product_id)
            && self.serial_number.as_ref().is_none_or(|want| {
                d.serial_number
                    .as_ref()
                    .is_some_and(|has| same_serial(has, want))
            })
            && self
                .class_code
                .is_none_or(|c| d.class == c || d.interfaces.iter().any(|i| i.class == c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sk_usb::Alternate;

    fn device(vendor_id: u16, serial: Option<&str>) -> DeviceInfo {
        DeviceInfo {
            id: format!("{vendor_id:04x}"),
            vendor_id,
            product_id: 0x0001,
            serial_number: serial.map(str::to_string),
            ..DeviceInfo::default()
        }
    }

    fn interface(number: u8, classes: &[(u8, u8)]) -> Interface {
        Interface {
            number,
            alternates: classes
                .iter()
                .enumerate()
                .map(|(i, &(class, subclass))| Alternate {
                    setting: i as u8,
                    class,
                    subclass,
                    protocol: 0,
                    endpoints: Vec::new(),
                    report_len: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_protected_class_opens_only_when_a_rule_for_that_interface_names_it() {
        let probe = device(0x1209, Some("SKPROBE01"));
        let vendor = interface(3, &[(0xff, 0)]);
        let cdc = interface(0, &[(0x02, 0x02)]);
        let dfu = interface(4, &[(0xff, 0), (0xfe, 0x01)]);
        let plain = Rules::with(vec![UsbRule::new(0x1209)]);
        assert!(plain.claimable(&probe, &vendor).is_ok());
        assert!(plain.claimable(&probe, &cdc).is_err());
        assert!(
            plain.claimable(&probe, &dfu).is_err(),
            "an alternate is DFU"
        );
        let named = Rules::with(vec![UsbRule::new(0x1209).protected_interface(UsbClass::Cdc)]);
        assert!(named.claimable(&probe, &cdc).is_ok());
        assert!(named.claimable(&probe, &dfu).is_err());
        let split = Rules::with(vec![
            UsbRule::new(0x1209).interfaces([3]),
            UsbRule::new(0x1209)
                .interfaces([4])
                .protected_interface(UsbClass::Cdc),
        ]);
        assert!(split.claimable(&probe, &vendor).is_ok());
        assert!(
            split.claimable(&probe, &cdc).is_err(),
            "no rule lists interface 0"
        );
        let other = device(0x16c0, None);
        assert!(plain.claimable(&other, &vendor).is_err());
    }

    #[test]
    fn every_protected_class_among_the_alternates_must_be_named() {
        let probe = device(0x1209, None);
        let speaker = interface(1, &[(0x01, 0x02), (0xfe, 0x01)]);
        let audio = Rules::with(vec![
            UsbRule::new(0x1209).protected_interface(UsbClass::Audio)
        ]);
        assert!(audio.claimable(&probe, &speaker).is_err());
        let both = Rules::with(vec![UsbRule::new(0x1209)
            .protected_interface(UsbClass::Audio)
            .protected_interface(UsbClass::Dfu)]);
        assert!(both.claimable(&probe, &speaker).is_ok());
        let apart = Rules::with(vec![
            UsbRule::new(0x1209).protected_interface(UsbClass::Audio),
            UsbRule::new(0x1209).protected_interface(UsbClass::Dfu),
        ]);
        assert!(
            apart.claimable(&probe, &speaker).is_err(),
            "one rule must name every class of the interface"
        );
    }

    #[test]
    fn a_rule_names_a_device_by_its_ids_and_a_filter_never_widens_it() {
        let probe = device(0x1209, Some("SKPROBE01"));
        let rules = Rules::with(vec![UsbRule::new(0x1209).serial_number("SKPROBE01")]);
        assert!(rules.allows(&probe));
        assert!(!rules.allows(&device(0x1209, Some("SKPROBE02"))));
        assert!(!rules.allows(&device(0x1209, None)));
        let lower = Rules::with(vec![UsbRule::new(0x1209).serial_number("skprobe01")]);
        assert_eq!(lower.allows(&probe), cfg!(windows));
        let filter = Filter {
            class_code: Some(0xff),
            ..Filter::default()
        };
        assert!(!filter.picks(&probe));
        let mut with_vendor = probe.clone();
        with_vendor.interfaces.push(sk_usb::InterfaceInfo {
            number: 3,
            class: 0xff,
            ..sk_usb::InterfaceInfo::default()
        });
        assert!(filter.picks(&with_vendor));
    }
}
