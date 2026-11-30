//! Which HID interfaces "permissions.hid" allows, and which of their collections: a rule names a
//! device by its USB ids, and with a usage page, and a usage, opens only the collections that
//! have them.

use sk_hid::{Collection, DeviceInfo};

use crate::permissions::HidRule;

pub(crate) struct Rules {
    entries: Vec<HidRule>,
    pub embedded: bool,
}

/// What `hid.list()` and `hid.open()` take to pick devices; it never widens the rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub serial_number: Option<String>,
    pub interface: Option<u8>,
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
}

impl Rules {
    pub fn current() -> Rules {
        Rules {
            entries: crate::permissions::current().hid.clone(),
            embedded: crate::embed::active(),
        }
    }

    #[cfg(test)]
    pub fn with(entries: Vec<HidRule>) -> Rules {
        Rules {
            entries,
            embedded: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The indexes of `d`'s collections some rule opens.
    pub fn allowed(&self, d: &DeviceInfo) -> Vec<usize> {
        let rules: Vec<&HidRule> = self
            .entries
            .iter()
            .filter(|r| device_matches(r, d))
            .collect();
        (0..d.collections.len())
            .filter(|&i| {
                rules
                    .iter()
                    .any(|r| usage_matches(r.usage_page, r.usage, &d.collections[i]))
            })
            .collect()
    }

    /// `d` as the page sees it: only the collections the rules open, or `None` when there are
    /// none.
    pub fn shown(&self, d: &DeviceInfo) -> Option<DeviceInfo> {
        let keep = self.allowed(d);
        if keep.is_empty() {
            return None;
        }
        let mut shown = d.clone();
        let mut i = 0;
        shown.collections.retain(|_| {
            i += 1;
            keep.contains(&(i - 1))
        });
        Some(shown)
    }
}

fn device_matches(rule: &HidRule, d: &DeviceInfo) -> bool {
    rule.vendor_id == d.vendor_id
        && rule.product_id.is_none_or(|id| id == d.product_id)
        && rule.serial_number.as_ref().is_none_or(|want| {
            d.serial_number
                .as_ref()
                .is_some_and(|has| same_serial(has, want))
        })
        && rule.interface.is_none_or(|n| d.interface == Some(n))
}

/// A usage without its page matches nothing.
fn usage_matches(page: Option<u16>, usage: Option<u16>, c: &Collection) -> bool {
    match (page, usage) {
        (None, Some(_)) => false,
        _ => page.is_none_or(|p| p == c.usage_page) && usage.is_none_or(|u| u == c.usage),
    }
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
    /// Whether `d`, as [`Rules::shown`] gives it, is one the filter picks.
    pub fn picks(&self, d: &DeviceInfo) -> bool {
        self.vendor_id.is_none_or(|v| v == d.vendor_id)
            && self.product_id.is_none_or(|p| p == d.product_id)
            && self.serial_number.as_ref().is_none_or(|want| {
                d.serial_number
                    .as_ref()
                    .is_some_and(|has| same_serial(has, want))
            })
            && self.interface.is_none_or(|n| d.interface == Some(n))
            && d.collections
                .iter()
                .any(|c| usage_matches(self.usage_page, self.usage, c))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sk_hid::Report;

    fn collection(usage_page: u16, usage: u16, id: u8) -> Collection {
        let mut c = Collection::default();
        c.usage_page = usage_page;
        c.usage = usage;
        c.input = vec![Report { id, len: 8 }];
        c
    }

    fn device(
        vendor_id: u16,
        serial: Option<&str>,
        interface: u8,
        collections: Vec<Collection>,
    ) -> DeviceInfo {
        let mut d = DeviceInfo::default();
        d.id = format!("{vendor_id:04x}-{interface}");
        d.vendor_id = vendor_id;
        d.product_id = 0x0001;
        d.serial_number = serial.map(str::to_string);
        d.interface = Some(interface);
        d.collections = collections;
        d.numbered = true;
        d
    }

    #[test]
    fn a_rule_names_a_device_by_its_ids() {
        let probe = device(0x1209, Some("SKPROBE01"), 2, vec![collection(0xff00, 1, 1)]);
        let other = device(0x16c0, None, 0, vec![collection(0xff00, 1, 1)]);
        let rules = Rules::with(vec![HidRule::new(0x1209)
            .serial_number("SKPROBE01")
            .interface(2)]);
        assert_eq!(rules.allowed(&probe), [0]);
        assert!(rules.allowed(&other).is_empty());
        let wrong_interface = Rules::with(vec![HidRule::new(0x1209).interface(0)]);
        assert!(wrong_interface.allowed(&probe).is_empty());
        let lower = Rules::with(vec![HidRule::new(0x1209).serial_number("skprobe01")]);
        assert_eq!(lower.allowed(&probe).is_empty(), !cfg!(windows));
        let no_serial = Rules::with(vec![HidRule::new(0x16c0).serial_number("X")]);
        assert!(no_serial.allowed(&other).is_empty());
    }

    #[test]
    fn a_usage_page_opens_only_the_collections_that_have_it() {
        let d = device(
            0x046d,
            None,
            2,
            vec![
                collection(0x000c, 1, 3),
                collection(0xff00, 1, 16),
                collection(0xff00, 2, 17),
            ],
        );
        let vendor = Rules::with(vec![HidRule::new(0x046d).usage_page(0xff00)]);
        assert_eq!(vendor.allowed(&d), [1, 2]);
        let one = Rules::with(vec![HidRule::new(0x046d).usage(0xff00, 2)]);
        let shown = one.shown(&d).unwrap();
        assert_eq!(shown.collections, [collection(0xff00, 2, 17)]);
        let both = Rules::with(vec![
            HidRule::new(0x046d).usage_page(0x000c),
            HidRule::new(0x046d).usage(0xff00, 2),
        ]);
        assert_eq!(both.allowed(&d), [0, 2]);
        let whole = Rules::with(vec![HidRule::new(0x046d)]);
        assert_eq!(whole.allowed(&d), [0, 1, 2]);
        let none = Rules::with(vec![HidRule::new(0x046d).usage_page(0x008c)]);
        assert!(none.shown(&d).is_none());
    }

    #[test]
    fn a_filter_picks_among_what_the_rules_show() {
        let rules = Rules::with(vec![HidRule::new(0x046d).usage_page(0xff00)]);
        let d = device(
            0x046d,
            Some("A1"),
            2,
            vec![collection(0x000c, 1, 3), collection(0xff00, 1, 16)],
        );
        let shown = rules.shown(&d).unwrap();
        let by_page = |page| Filter {
            usage_page: Some(page),
            ..Filter::default()
        };
        assert!(by_page(0xff00).picks(&shown));
        assert!(!by_page(0x000c).picks(&shown));
        assert!(Filter::default().picks(&shown));
        let serial = Filter {
            serial_number: Some("A2".into()),
            ..Filter::default()
        };
        assert!(!serial.picks(&shown));
    }
}
