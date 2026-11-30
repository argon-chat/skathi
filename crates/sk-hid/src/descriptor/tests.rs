use super::*;
use crate::info::split;

fn hex(s: &str) -> Vec<u8> {
    s.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

fn reports(top: &Top) -> Vec<(Kind, u8, usize)> {
    let mut r = top.reports.clone();
    r.sort();
    r
}

/// tools/usb-probe, the `plain` profile: one vendor collection.
const PROBE_PLAIN: &str = "06 00 FF 09 01 A1 01 15 00 26 FF 00 75 08 85 01 09 01 95 3F 81 02 09 01 91 02 85 02 09 02 95 04 81 02 85 03 09 03 95 10 B1 02 85 04 09 04 95 04 B1 02 C0";
/// tools/usb-probe, the `kbd` profile: the vendor collection, then a boot keyboard as report 5.
const PROBE_KBD_TAIL: &str = "05 01 09 06 A1 01 85 05 05 07 19 E0 29 E7 15 00 25 01 95 08 75 01 81 02 95 01 75 08 81 01 05 08 19 01 29 05 95 05 75 01 91 02 95 01 75 03 91 01 05 07 19 00 2A FF 00 15 00 26 FF 00 95 06 75 08 81 00 C0";

#[test]
fn the_probe_boards_plain_profile_is_one_numbered_vendor_collection() {
    let p = parse(&hex(PROBE_PLAIN)).unwrap();
    assert!(p.numbered);
    assert_eq!(p.collections.len(), 1);
    let top = &p.collections[0];
    assert_eq!((top.usage_page, top.usage), (0xff00, 0x01));
    assert_eq!(
        reports(top),
        [
            (Kind::Input, 1, 63),
            (Kind::Input, 2, 4),
            (Kind::Output, 1, 63),
            (Kind::Feature, 3, 16),
            (Kind::Feature, 4, 4),
        ]
    );
    let (open, closed) = split(&p.collections);
    assert_eq!((open.len(), closed.len()), (1, 0));
}

#[test]
fn the_probe_boards_kbd_profile_keeps_the_vendor_collection_and_blocks_the_keyboard() {
    let p = parse(&hex(&format!("{PROBE_PLAIN} {PROBE_KBD_TAIL}"))).unwrap();
    assert_eq!(p.collections.len(), 2);
    let kbd = &p.collections[1];
    assert_eq!((kbd.usage_page, kbd.usage), (0x0001, 0x06));
    assert_eq!(reports(kbd), [(Kind::Input, 5, 8), (Kind::Output, 5, 1)]);
    let (open, closed) = split(&p.collections);
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].usage_page, open[0].usage), (0xff00, 0x01));
    assert_eq!(closed.len(), 1);
}

/// TinyUSB's TUD_HID_REPORT_DESC_GAMEPAD: no report ids.
#[test]
fn a_gamepad_without_report_ids_is_open() {
    let p = parse(&hex("05 01 09 05 A1 01 05 01 09 30 09 31 09 32 09 35 09 33 09 34 15 81 25 7F 95 06 75 08 81 02 05 01 09 39 15 01 25 08 35 00 46 3B 01 95 01 75 08 81 02 05 09 19 01 29 20 15 00 25 01 95 20 75 01 81 02 C0")).unwrap();
    assert!(!p.numbered);
    assert_eq!(p.collections.len(), 1);
    assert_eq!(reports(&p.collections[0]), [(Kind::Input, 0, 11)]);
    assert!(!split(&p.collections).0.is_empty());
}

/// The FIDO U2F HID protocol specification's report descriptor.
#[test]
fn a_fido_key_is_blocked() {
    let p = parse(&hex("06 D0 F1 09 01 A1 01 09 20 15 00 26 FF 00 75 08 95 40 81 02 09 21 15 00 26 FF 00 75 08 95 40 91 02 C0")).unwrap();
    assert_eq!(
        reports(&p.collections[0]),
        [(Kind::Input, 0, 64), (Kind::Output, 0, 64)]
    );
    let (open, closed) = split(&p.collections);
    assert!(open.is_empty());
    assert_eq!(closed.len(), 1);
}

/// TinyUSB's keyboard (report 1) and consumer control (report 3), and a vendor collection whose
/// input carries key usages, as some keyboards add for their own software.
#[test]
fn a_keyboard_opens_only_its_consumer_control() {
    let keyboard = "05 01 09 06 A1 01 85 01 05 07 19 E0 29 E7 15 00 25 01 95 08 75 01 81 02 95 01 75 08 81 01 05 08 19 01 29 05 95 05 75 01 91 02 95 01 75 03 91 01 05 07 19 00 2A FF 00 15 00 26 FF 00 95 06 75 08 81 00 C0";
    let consumer = "05 0C 09 01 A1 01 85 03 15 00 26 FF 03 19 00 2A FF 03 95 01 75 10 81 00 C0";
    let mirror = "06 00 FF 09 02 A1 01 85 06 05 07 19 00 29 77 15 00 25 01 95 78 75 01 81 02 C0";
    let p = parse(&hex(&format!("{keyboard} {consumer} {mirror}"))).unwrap();
    assert_eq!(p.collections.len(), 3);
    assert_eq!(reports(&p.collections[1]), [(Kind::Input, 3, 2)]);
    assert_eq!(reports(&p.collections[2]), [(Kind::Input, 6, 15)]);
    let (open, closed) = split(&p.collections);
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].usage_page, open[0].usage), (0x000c, 0x01));
    assert_eq!(closed.len(), 2);
}

/// A barcode scanner in HID POS mode, laid out after the HID Point of Sale usage tables (page
/// 8C): a scanned-data input report with a 2-byte main item, and a trigger output report.
#[test]
fn a_pos_barcode_scanner_is_open() {
    let p = parse(&hex("06 8C 00 09 02 A1 01 85 02 15 00 26 FF 00 75 08 95 01 09 FB 81 02 95 38 09 FE 82 02 01 95 01 09 FF 81 02 85 04 95 01 09 5D 91 02 C0")).unwrap();
    assert!(p.numbered);
    let top = &p.collections[0];
    assert_eq!((top.usage_page, top.usage), (0x008c, 0x02));
    assert_eq!(reports(top), [(Kind::Input, 2, 58), (Kind::Output, 4, 1)]);
    assert_eq!(split(&p.collections).0.len(), 1);
}

/// A scale, laid out after the HID Point of Sale usage tables (page 8D): a nested data
/// collection with a 16-bit weight, and a feature report.
#[test]
fn a_scale_with_nested_collections_is_open() {
    let p = parse(&hex("05 8D 09 01 A1 01 85 03 A1 02 09 81 75 08 95 01 15 00 25 0C 81 02 09 50 81 02 09 3F 15 80 25 7F 81 02 09 40 75 10 16 00 00 27 FF FF 00 00 81 02 C0 85 02 09 80 75 08 95 01 B1 02 C0")).unwrap();
    assert_eq!(p.collections.len(), 1);
    let top = &p.collections[0];
    assert_eq!((top.usage_page, top.usage), (0x008d, 0x01));
    assert_eq!(reports(top), [(Kind::Input, 3, 5), (Kind::Feature, 2, 1)]);
}

#[test]
fn a_usage_takes_the_usage_page_in_force_at_its_main_item() {
    let late_collection = "06 00 FF 09 06 05 01 A1 01 75 08 95 01 81 02 C0";
    let p = parse(&hex(late_collection)).unwrap();
    assert_eq!(
        (p.collections[0].usage_page, p.collections[0].usage),
        (0x0001, 0x06)
    );
    assert!(split(&p.collections).0.is_empty());

    let late_input = "06 00 FF 09 01 A1 01 19 00 29 65 05 07 75 08 95 06 15 00 25 65 81 00 C0";
    let p = parse(&hex(late_input)).unwrap();
    assert_eq!(p.collections[0].input_pages, [0x0007]);
    assert!(split(&p.collections).0.is_empty());

    let own_page = "06 00 FF 0B 01 00 00 FF 05 01 A1 01 75 08 95 01 81 02 C0";
    let p = parse(&hex(own_page)).unwrap();
    assert_eq!(
        (p.collections[0].usage_page, p.collections[0].usage),
        (0xff00, 0x01)
    );
    assert_eq!(split(&p.collections).0.len(), 1);
}

#[test]
fn every_range_before_a_main_item_counts() {
    // Keyboard 0007:0000-0065 in 4-byte usages, then FF00:0001-0008.
    let two_ranges = "06 00 FF 09 01 A1 01 1B 00 00 07 00 2B 65 00 07 00 19 01 29 08 75 08 95 06 15 00 25 65 81 00 C0";
    let p = parse(&hex(two_ranges)).unwrap();
    assert!(p.collections[0].input_pages.contains(&0x0007));
    assert!(split(&p.collections).0.is_empty());
}

#[test]
fn a_pointer_nested_in_a_vendor_collection_is_blocked() {
    let p = parse(&hex("06 00 FF 09 01 A1 01 05 01 09 01 A1 00 05 09 19 01 29 03 15 00 25 01 95 03 75 01 81 02 95 01 75 05 81 01 05 01 09 30 09 31 15 81 25 7F 75 08 95 02 81 06 C0 C0")).unwrap();
    let top = &p.collections[0];
    assert_eq!((top.usage_page, top.usage), (0xff00, 0x01));
    assert_eq!(top.usages, [(0xff00, 0x01), (0x0001, 0x01)]);
    let (open, closed) = split(&p.collections);
    assert!(open.is_empty());
    assert_eq!(closed.len(), 1);
}

#[test]
fn broken_descriptors_are_refused() {
    for bad in [
        "06 00",
        "A1 01 C0 C0",
        "B4",
        "85 00",
        "FE 05 00 01",
        // A usage range from page FF00 to page 0007.
        "06 00 FF 09 01 A1 01 19 01 2B 03 00 07 00 75 08 95 01 81 02 C0",
        // The plain profile without its last End Collection.
        &PROBE_PLAIN[..PROBE_PLAIN.len() - 3],
        // A usage minimum with no maximum.
        "06 00 FF 09 01 A1 01 19 01 75 08 95 01 81 02 C0",
        // Two minimums before one maximum.
        "06 00 FF 09 01 A1 01 19 01 19 02 29 03 75 08 95 01 81 02 C0",
        // A range from 5 down to 3.
        "06 00 FF 09 01 A1 01 19 05 29 03 75 08 95 01 81 02 C0",
        // A field before the first report id.
        "06 00 FF 09 01 A1 01 75 08 95 01 81 02 85 01 95 01 81 02 C0",
        // A report of 65535 fields of 65535 bits.
        "06 00 FF 09 01 A1 01 77 FF FF 00 00 97 FF FF 00 00 81 02 C0",
    ] {
        assert!(parse(&hex(bad)).is_err(), "{bad}");
    }
}
