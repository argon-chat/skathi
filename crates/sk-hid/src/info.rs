//! What a listed device is: its USB ids and the top-level collections the module lets an app reach,
//! and the collections it never opens.

use crate::descriptor::{Kind, Top};

/// A report and its length in bytes, without the id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub id: u8,
    pub len: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Collection {
    pub usage_page: u16,
    pub usage: u16,
    pub input: Vec<Report>,
    pub output: Vec<Report>,
    pub feature: Vec<Report>,
    /// Windows: the device path the system gives this collection.
    pub(crate) path: Option<String>,
}

impl Collection {
    pub fn reports(&self, kind: Kind) -> &[Report] {
        match kind {
            Kind::Input => &self.input,
            Kind::Output => &self.output,
            Kind::Feature => &self.feature,
        }
    }

    pub(crate) fn from_top(top: &Top) -> Collection {
        let pick = |kind: Kind| {
            let mut out: Vec<Report> = top
                .reports
                .iter()
                .filter(|r| r.0 == kind)
                .map(|r| Report { id: r.1, len: r.2 })
                .collect();
            out.sort_by_key(|r| r.id);
            out
        };
        Collection {
            usage_page: top.usage_page,
            usage: top.usage,
            input: pick(Kind::Input),
            output: pick(Kind::Output),
            feature: pick(Kind::Feature),
            path: None,
        }
    }
}

/// A USB HID interface and its top-level collections.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Opaque; stays the same while the device is plugged in.
    pub id: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    pub serial_number: Option<String>,
    /// The USB interface number.
    pub interface: Option<u8>,
    /// The collections an app may reach, in the descriptor's order.
    pub collections: Vec<Collection>,
    /// Reports carry an id byte.
    pub numbered: bool,
    /// Collections no rule opens: keyboards, mice, FIDO keys, touch screens.
    pub(crate) blocked: Vec<Collection>,
    /// Linux: the hidraw node. macOS: the registry entry id.
    pub(crate) node: String,
}

impl DeviceInfo {
    /// Whether a collection the module never opens shares the interface.
    pub fn has_blocked(&self) -> bool {
        !self.blocked.is_empty()
    }
}

/// Collections no rule opens: they carry what a user types, points at or signs with. Mirrors the
/// WebHID blocklist and Chromium's protected system controls (80-8F, A0-B7), plus touch screens
/// and touch pads, which show taps on a PIN pad, and anything whose input reports carry keyboard
/// keys under another name. `usages` are those of the
/// top-level collection and of every collection inside it, as the kernel takes a pointer nested
/// in a vendor collection for a pointer all the same.
pub fn blocked(usages: &[(u16, u16)], input_pages: &[u16]) -> bool {
    const FIDO: u16 = 0xf1d0;
    const DESKTOP: u16 = 0x0001;
    const DIGITIZER: u16 = 0x000d;
    const KEYBOARD: u16 = 0x0007;
    usages.iter().any(|&(page, usage)| {
        page == FIDO
            || (page == DESKTOP
                && matches!(usage, 0x01 | 0x02 | 0x06 | 0x07 | 0x80..=0x8f | 0xa0..=0xb7))
            || (page == DIGITIZER && matches!(usage, 0x04 | 0x05))
    }) || input_pages.contains(&KEYBOARD)
}

/// Whether a report descriptor has a collection [`blocked`] closes, or cannot be read.
pub fn descriptor_blocked(bytes: &[u8]) -> bool {
    crate::descriptor::parse(bytes).map_or(true, |p| {
        p.collections
            .iter()
            .any(|t| blocked(&t.usages, &t.input_pages))
    })
}

/// The collections split into those an app may reach and those it may not.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn split(tops: &[Top]) -> (Vec<Collection>, Vec<Collection>) {
    let (mut open, mut closed) = (Vec::new(), Vec::new());
    for top in tops {
        let c = Collection::from_top(top);
        if blocked(&top.usages, &top.input_pages) {
            closed.push(c);
        } else {
            open.push(c);
        }
    }
    (open, closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboards_mice_fido_and_touch_are_blocked_and_the_rest_is_not() {
        for (page, usage) in [
            (0xf1d0, 0x01),
            (0xf1d0, 0x00),
            (0x0001, 0x01),
            (0x0001, 0x02),
            (0x0001, 0x06),
            (0x0001, 0x07),
            (0x0001, 0x80),
            (0x0001, 0x8f),
            (0x0001, 0xa0),
            (0x0001, 0xb7),
            (0x000d, 0x04),
            (0x000d, 0x05),
        ] {
            assert!(blocked(&[(page, usage)], &[]), "{page:04x}:{usage:04x}");
        }
        for (page, usage) in [
            (0x0001, 0x04),
            (0x0001, 0x05),
            (0x0001, 0x08),
            (0x0001, 0x90),
            (0x0001, 0xb8),
            (0x000c, 0x01),
            (0x000d, 0x01),
            (0x000d, 0x02),
            (0x008c, 0x02),
            (0x008d, 0x01),
            (0xff00, 0x01),
        ] {
            assert!(!blocked(&[(page, usage)], &[]), "{page:04x}:{usage:04x}");
        }
    }

    #[test]
    fn a_collection_whose_input_carries_keys_is_a_keyboard_whatever_it_calls_itself() {
        assert!(blocked(&[(0xff00, 0x01)], &[0xff00, 0x0007]));
        assert!(blocked(&[(0x000c, 0x01)], &[0x0007]));
        assert!(!blocked(&[(0xff00, 0x01)], &[0xff00, 0x0009]));
    }

    #[test]
    fn a_descriptor_with_a_keyboard_beside_a_vendor_collection_is_blocked_and_garbage_too() {
        let hex = |s: &str| -> Vec<u8> {
            s.split_whitespace()
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect()
        };
        let vendor = "06 00 FF 09 01 A1 01 15 00 26 FF 00 75 08 85 01 09 01 95 3F 81 02 C0";
        let keyboard = "05 01 09 06 A1 01 85 05 05 07 19 E0 29 E7 15 00 25 01 95 08 75 01 81 02 C0";
        assert!(!descriptor_blocked(&hex(vendor)));
        assert!(descriptor_blocked(&hex(&format!("{vendor} {keyboard}"))));
        assert!(descriptor_blocked(&hex("06 00 FF 09 01 A1")));
    }

    #[test]
    fn a_pointer_inside_a_vendor_collection_is_a_pointer() {
        assert!(blocked(
            &[(0xff00, 0x01), (0x0001, 0x01)],
            &[0x0009, 0x0001]
        ));
        assert!(!blocked(&[(0xff00, 0x01), (0xff00, 0x02)], &[0xff00]));
    }
}
