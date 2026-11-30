//! Preparsed data of collections on a Windows 11 machine: the probe board, a Logitech Bolt
//! receiver (046D:C548) and a Steam Controller dongle (28DE:1304).

use super::*;

const PROBE: &[u8] = include_bytes!("probe.bin");
const PROBE_CAPS: Expect = expect(0xff00, 0x01, [64, 64, 17], [2, 1, 2], 1);

const fn expect(
    usage_page: u16,
    usage: u16,
    lengths: [usize; 3],
    caps: [usize; 3],
    links: usize,
) -> Expect {
    Expect {
        usage_page,
        usage,
        lengths,
        caps,
        links,
    }
}

fn sorted(m: Option<BTreeMap<(Kind, u8), usize>>) -> Vec<(Kind, u8, usize)> {
    m.unwrap()
        .into_iter()
        .map(|((k, id), len)| (k, id, len))
        .collect()
}

#[test]
fn several_reports_of_a_kind_get_the_lengths_their_fields_give() {
    use Kind::*;
    assert_eq!(
        sorted(lengths(PROBE, &PROBE_CAPS)),
        [
            (Input, 1, 63),
            (Input, 2, 4),
            (Output, 1, 63),
            (Feature, 3, 16),
            (Feature, 4, 4)
        ]
    );
    let touchpad = include_bytes!("receiver-touchpad.bin");
    assert_eq!(
        sorted(lengths(
            touchpad,
            &expect(0x000d, 0x05, [29, 0, 257], [33, 0, 2], 6)
        )),
        [(Input, 40, 28), (Feature, 41, 1), (Feature, 42, 256)]
    );
    let puck = include_bytes!("puck-feature.bin");
    assert_eq!(
        sorted(lengths(
            puck,
            &expect(0xff00, 0x02, [54, 0, 64], [2, 0, 2], 1)
        )),
        [
            (Input, 66, 53),
            (Input, 121, 1),
            (Feature, 1, 63),
            (Feature, 2, 63)
        ]
    );
    let vendor = sorted(lengths(
        include_bytes!("puck-vendor.bin"),
        &expect(0xff00, 0x01, [54, 64, 64], [6, 10, 2], 1),
    ));
    assert_eq!(vendor.len(), 18);
    assert!(vendor.contains(&(Output, 130, 3)) && vendor.contains(&(Input, 68, 5)));
}

#[test]
fn single_reports_and_unnumbered_ones() {
    use Kind::*;
    let short = include_bytes!("receiver-short.bin");
    assert_eq!(
        sorted(lengths(
            short,
            &expect(0xff00, 0x01, [7, 7, 0], [1, 1, 0], 1)
        )),
        [(Input, 16, 6), (Output, 16, 6)]
    );
    let long = include_bytes!("receiver-long.bin");
    assert_eq!(
        sorted(lengths(
            long,
            &expect(0xff00, 0x02, [20, 20, 0], [1, 1, 0], 1)
        )),
        [(Input, 17, 19), (Output, 17, 19)]
    );
    let keyboard = include_bytes!("receiver-keyboard.bin");
    assert_eq!(
        sorted(lengths(
            keyboard,
            &expect(0x0001, 0x06, [9, 2, 0], [2, 1, 0], 1)
        )),
        [(Input, 0, 8), (Output, 0, 1)]
    );
    let mouse = include_bytes!("receiver-mouse.bin");
    assert_eq!(
        sorted(lengths(
            mouse,
            &expect(0x0001, 0x02, [9, 0, 0], [5, 0, 0], 2)
        )),
        [(Input, 2, 8)]
    );
}

#[test]
fn data_that_is_not_laid_out_as_expected_gives_nothing() {
    let mut other = PROBE_CAPS;
    other.lengths[2] = 18;
    assert!(lengths(PROBE, &other).is_none());
    other = PROBE_CAPS;
    other.links = 2;
    assert!(lengths(PROBE, &other).is_none());
    other = PROBE_CAPS;
    other.usage = 2;
    assert!(lengths(PROBE, &other).is_none());

    assert!(lengths(&PROBE[..PROBE.len() - 1], &PROBE_CAPS).is_none());
    assert!(lengths(&PROBE[..HEADER], &PROBE_CAPS).is_none());

    let mut magic = PROBE.to_vec();
    magic[0] = b'X';
    assert!(lengths(&magic, &PROBE_CAPS).is_none());

    // The first cap's field moved past the end of its report.
    let mut far = PROBE.to_vec();
    far[HEADER + 8] = 200;
    assert!(lengths(&far, &PROBE_CAPS).is_none());

    // The caps the system reports are not the caps the data holds.
    other = PROBE_CAPS;
    other.caps = [2, 1, 3];
    assert!(lengths(PROBE, &other).is_none());
    // A header that claims a larger cap array than the caps reported: its size is not believed
    // from the header alone.
    let mut lie = PROBE[..HEADER].to_vec();
    lie[40..42].copy_from_slice(&0xfff0u16.to_le_bytes());
    assert!(size(&lie, &PROBE_CAPS).is_none());
    assert_eq!(size(&PROBE[..HEADER], &PROBE_CAPS), Some(PROBE.len()));

    // The input caps said to run past the caps there are.
    let mut past = PROBE.to_vec();
    past[16 + 4] = 9;
    assert!(lengths(&past, &PROBE_CAPS).is_none());
}
