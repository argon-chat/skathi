//! Report lengths from the HID parser's preparsed data, which Windows keeps in a layout it does not
//! document: a header, a cap per field with the field's place in its report, and the link
//! collections. Nothing is taken from it unless the header agrees with what `HidP_GetCaps` said.

use std::collections::BTreeMap;

use crate::descriptor::Kind;

const MAGIC: &[u8; 8] = b"HidP KDR";
pub(crate) const HEADER: usize = 44;
const CAP: usize = 104;
const LINK: usize = 16;
/// Larger than the preparsed data of any real collection.
const MOST: usize = 1 << 20;

/// What `HidP_GetCaps` says of the collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Expect {
    pub usage_page: u16,
    pub usage: u16,
    /// Input, output and feature report byte lengths, id byte included.
    pub lengths: [usize; 3],
    pub links: usize,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// The whole preparsed data's size as its header gives it, if the header is the one expected.
pub(crate) fn size(head: &[u8], expect: &Expect) -> Option<usize> {
    if head.get(..8)? != MAGIC
        || u16_at(head, 8)? != expect.usage
        || u16_at(head, 10)? != expect.usage_page
    {
        return None;
    }
    for (i, &len) in expect.lengths.iter().enumerate() {
        if usize::from(u16_at(head, 16 + i * 8 + 6)?) != len {
            return None;
        }
    }
    let caps_bytes = usize::from(u16_at(head, 40)?);
    let links = usize::from(u16_at(head, 42)?);
    if caps_bytes % CAP != 0 || links != expect.links || links == 0 {
        return None;
    }
    let total = HEADER + caps_bytes + links * LINK;
    (total <= MOST).then_some(total)
}

/// Each report's length in bytes, without the id: where its last field ends. `None` when the data
/// is not laid out as expected.
pub(crate) fn lengths(blob: &[u8], expect: &Expect) -> Option<BTreeMap<(Kind, u8), usize>> {
    if size(blob, expect)? != blob.len() {
        return None;
    }
    let all_caps = usize::from(u16_at(blob, 40)?) / CAP;
    let mut out = BTreeMap::new();
    for (i, kind) in [Kind::Input, Kind::Output, Kind::Feature]
        .into_iter()
        .enumerate()
    {
        let info = 16 + i * 8;
        let first = usize::from(u16_at(blob, info)?);
        let last = usize::from(u16_at(blob, info + 4)?);
        let byte_length = expect.lengths[i];
        if first > last || last > all_caps {
            return None;
        }
        for n in first..last {
            let cap = blob.get(HEADER + n * CAP..HEADER + (n + 1) * CAP)?;
            let id = cap[2];
            let bit = u64::from(cap[3]);
            let size = u64::from(u16_at(cap, 4)?);
            let count = u64::from(u16_at(cap, 6)?);
            let byte = u64::from(u16_at(cap, 8)?);
            if byte == 0 || bit > 7 {
                return None;
            }
            let end = ((byte - 1) * 8 + bit + size * count).div_ceil(8);
            let end = usize::try_from(end).ok()?;
            if end + 1 > byte_length {
                return None;
            }
            let len = out.entry((kind, id)).or_insert(0);
            *len = (*len).max(end);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
