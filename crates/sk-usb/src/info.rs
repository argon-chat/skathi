//! What a listed device is, its descriptors as an open device gives them, and what the module
//! never opens or opens only when a rule names it.

use nusb::descriptors::{ConfigurationDescriptor, TransferType};

/// An interface of the active configuration, as the system lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterfaceInfo {
    pub number: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub name: Option<String>,
    /// Windows and Linux: the system's driver for the interface; `None` when none is bound.
    pub driver: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Opaque; stays the same while the device is plugged in.
    pub id: String,
    pub vendor_id: u16,
    pub product_id: u16,
    /// bcdDevice.
    pub device_version: u16,
    /// bcdUSB.
    pub usb_version: u16,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial_number: Option<String>,
    pub interfaces: Vec<InterfaceInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    In,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bulk,
    Interrupt,
    Isochronous,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// 1 to 15.
    pub number: u8,
    pub direction: Direction,
    pub kind: Kind,
    pub packet_size: usize,
    pub interval: u8,
}

impl Endpoint {
    pub fn address(&self) -> u8 {
        address(self.direction, self.number)
    }
}

pub(crate) fn address(direction: Direction, number: u8) -> u8 {
    match direction {
        Direction::In => 0x80 | number,
        Direction::Out => number,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alternate {
    pub setting: u8,
    pub class: u8,
    pub subclass: u8,
    pub protocol: u8,
    pub endpoints: Vec<Endpoint>,
    /// A HID interface: the length of its report descriptor, from its HID descriptor.
    pub report_len: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub number: u8,
    pub alternates: Vec<Alternate>,
}

impl Interface {
    pub fn alternate(&self, setting: u8) -> Option<&Alternate> {
        self.alternates.iter().find(|a| a.setting == setting)
    }

    /// The protected class of any of its alternates, as [`protected`] names it.
    /// Every protected class among the alternate settings, as any of them can be selected.
    pub fn protected(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for name in self
            .alternates
            .iter()
            .filter_map(|a| protected(a.class, a.subclass))
        {
            if !out.contains(&name) {
                out.push(name);
            }
        }
        out
    }

    pub fn is_hub(&self) -> bool {
        self.alternates.iter().any(|a| a.class == HUB)
    }

    pub(crate) fn is_hid(&self) -> bool {
        self.alternates.iter().any(Alternate::is_hid)
    }
}

impl Alternate {
    pub(crate) fn is_hid(&self) -> bool {
        self.class == HID
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub value: u8,
    pub interfaces: Vec<Interface>,
}

impl Configuration {
    pub fn interface(&self, number: u8) -> Option<&Interface> {
        self.interfaces.iter().find(|i| i.number == number)
    }

    pub(crate) fn from_descriptor(c: &ConfigurationDescriptor) -> Configuration {
        let interfaces = c
            .interfaces()
            .map(|group| Interface {
                number: group.interface_number(),
                alternates: group
                    .alt_settings()
                    .map(|a| Alternate {
                        setting: a.alternate_setting(),
                        class: a.class(),
                        subclass: a.subclass(),
                        protocol: a.protocol(),
                        endpoints: a
                            .endpoints()
                            .filter_map(|e| {
                                let kind = match e.transfer_type() {
                                    TransferType::Bulk => Kind::Bulk,
                                    TransferType::Interrupt => Kind::Interrupt,
                                    TransferType::Isochronous => Kind::Isochronous,
                                    TransferType::Control => return None,
                                };
                                Some(Endpoint {
                                    number: e.address() & 0x0f,
                                    direction: if e.address() & 0x80 != 0 {
                                        Direction::In
                                    } else {
                                        Direction::Out
                                    },
                                    kind,
                                    packet_size: e.max_packet_size(),
                                    interval: e.interval(),
                                })
                            })
                            .collect(),
                        report_len: (a.class() == HID)
                            .then(|| report_len(a.descriptors().map(|d| d.as_bytes())))
                            .flatten(),
                    })
                    .collect(),
            })
            .collect();
        Configuration {
            value: c.configuration_value(),
            interfaces,
        }
    }
}

const HID: u8 = 0x03;
const HUB: u8 = 0x09;

/// wDescriptorLength of the report descriptor in a HID descriptor (type 21).
fn report_len<'a>(mut descriptors: impl Iterator<Item = &'a [u8]>) -> Option<u16> {
    let hid = descriptors.find(|d| d.get(1) == Some(&0x21))?;
    let n = usize::from(*hid.get(5)?);
    (0..n).find_map(|i| {
        let d = hid.get(6 + 3 * i..9 + 3 * i)?;
        (d[0] == 0x22).then(|| u16::from_le_bytes([d[1], d[2]]))
    })
}

/// The interface classes a rule must name in "protectedInterfaces" before an app claims one:
/// WebUSB's protected classes, plus printers, CDC and DFU.
pub fn protected(class: u8, subclass: u8) -> Option<&'static str> {
    Some(match (class, subclass) {
        (0x01, _) => "audio",
        (0x02 | 0x0a, _) => "cdc",
        (HID, _) => "hid",
        (0x07, _) => "printer",
        (0x08, _) => "mass-storage",
        (0x0b, _) => "smart-card",
        (0x0e | 0x10, _) => "video",
        (0xe0, _) => "wireless",
        (0xfe, 0x01) => "dfu",
        _ => return None,
    })
}

/// The names [`protected`] gives.
pub const PROTECTED: [&str; 9] = [
    "audio",
    "cdc",
    "dfu",
    "hid",
    "mass-storage",
    "printer",
    "smart-card",
    "video",
    "wireless",
];

/// Security keys, from WebUSB's blocklist: never listed or opened.
pub(crate) fn security_key(vendor: u16, product: u16) -> bool {
    const KEYS: [(u16, u16); 21] = [
        (0x096e, 0x0850),
        (0x096e, 0x0852),
        (0x096e, 0x0853),
        (0x096e, 0x0854),
        (0x096e, 0x0856),
        (0x096e, 0x0858),
        (0x096e, 0x085a),
        (0x096e, 0x085b),
        (0x096e, 0x0880),
        (0x10c4, 0x8acf),
        (0x18d1, 0x5026),
        (0x1a44, 0x00bb),
        (0x1d50, 0x60fc),
        (0x1e0d, 0xf1ae),
        (0x1e0d, 0xf1d0),
        (0x1ea8, 0xf025),
        (0x20a0, 0x4287),
        (0x24dc, 0x0101),
        (0x2581, 0xf1d0),
        (0x2ccf, 0x0880),
        (0x0483, 0xa2ca),
    ];
    const YUBICO: u16 = 0x1050;
    vendor == YUBICO || KEYS.contains(&(vendor, product))
}

/// A device the module never lists: a hub, or a security key.
pub(crate) fn hidden(class: u8, vendor: u16, product: u16, interfaces: &[InterfaceInfo]) -> bool {
    class == HUB || interfaces.iter().any(|i| i.class == HUB) || security_key(vendor, product)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hid_descriptor_gives_the_report_descriptors_length() {
        let hid: &[u8] = &[0x09, 0x21, 0x11, 0x01, 0x00, 0x01, 0x22, 0x5f, 0x00];
        let interface: &[u8] = &[0x09, 0x04, 0x02, 0x00, 0x02, 0x03, 0x00, 0x00, 0x05];
        assert_eq!(report_len([interface, hid].into_iter()), Some(0x5f));
        assert_eq!(report_len([interface].into_iter()), None);
        assert_eq!(report_len([&hid[..7]].into_iter()), None);
    }
}
