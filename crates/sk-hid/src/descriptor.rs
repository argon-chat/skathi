//! A report descriptor read as far as the module needs it: the top-level collections, the reports
//! each one carries with their lengths, and the usages that tell what the collection is. Windows
//! gives no descriptor, only what its own parser made of it.
#![cfg_attr(windows, allow(dead_code))]

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Input,
    Output,
    Feature,
}

/// A top-level collection as the descriptor declares it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Top {
    pub usage_page: u16,
    pub usage: u16,
    /// Each report the collection has a field in, and the report's length in bytes, without the id.
    pub reports: Vec<(Kind, u8, usize)>,
    /// The usage pages named by the collection's input fields.
    pub input_pages: Vec<u16>,
    /// The usage of every collection in it, its own first.
    pub usages: Vec<(u16, u16)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    pub collections: Vec<Top>,
    /// Reports carry an id byte.
    pub numbered: bool,
}

#[derive(Clone, Copy, Default)]
struct Globals {
    usage_page: u16,
    report_size: u32,
    report_count: u32,
    report_id: u8,
}

/// A usage as written: a 4-byte one names its page, a shorter one takes the usage page in force
/// at the main item that uses it.
#[derive(Clone, Copy)]
struct Raw {
    value: u32,
    size: usize,
}

impl Raw {
    fn page(self, page: u16) -> u16 {
        if self.size == 4 {
            (self.value >> 16) as u16
        } else {
            page
        }
    }

    fn usage(self, page: u16) -> (u16, u16) {
        (self.page(page), self.value as u16)
    }
}

#[derive(Clone, Copy)]
enum Named {
    One(Raw),
    Range(Raw, Raw),
}

/// The usages named since the last main item, in the order they came.
#[derive(Default)]
struct Locals {
    named: Vec<Named>,
    min: Option<Raw>,
    max: Option<Raw>,
}

impl Locals {
    fn bound(&mut self, min: bool, raw: Raw) -> Result<(), &'static str> {
        let end = if min { &mut self.min } else { &mut self.max };
        if end.replace(raw).is_some() {
            return Err("a usage range has two minimums or two maximums");
        }
        if let (Some(lo), Some(hi)) = (self.min, self.max) {
            self.named.push(Named::Range(lo, hi));
            (self.min, self.max) = (None, None);
        }
        Ok(())
    }

    /// The usages named, with their pages: a single usage, and each end of a range, which must
    /// stay on one page.
    fn resolved(&self, page: u16) -> Result<Vec<(u16, u16)>, &'static str> {
        if self.min.is_some() || self.max.is_some() {
            return Err("a usage range has a minimum or a maximum but not both");
        }
        let mut out = Vec::with_capacity(self.named.len() * 2);
        for n in &self.named {
            match *n {
                Named::One(u) => out.push(u.usage(page)),
                Named::Range(lo, hi) => {
                    let (lo, hi) = (lo.usage(page), hi.usage(page));
                    if lo.0 != hi.0 {
                        return Err("a usage range spans two usage pages");
                    }
                    if lo.1 > hi.1 {
                        return Err("a usage range ends before it begins");
                    }
                    out.extend([lo, hi]);
                }
            }
        }
        Ok(out)
    }
}

/// Deeper than any real descriptor nests.
const MAX_DEPTH: usize = 64;
/// The longest report the Linux kernel takes, in bits.
const MAX_REPORT_BITS: u64 = 16 * 1024 * 8;

pub(crate) fn parse(bytes: &[u8]) -> Result<Parsed, &'static str> {
    let mut globals = Globals::default();
    let mut stack: Vec<Globals> = Vec::new();
    let mut locals = Locals::default();
    let mut depth = 0usize;
    let mut tops: Vec<Top> = Vec::new();
    let mut bits: BTreeMap<(Kind, u8), u64> = BTreeMap::new();
    let mut numbered = false;
    let mut at = 0;
    while at < bytes.len() {
        let prefix = bytes[at];
        at += 1;
        if prefix == 0xfe {
            let size = *bytes.get(at).ok_or("a long item is cut short")? as usize;
            at += 2 + size;
            if at > bytes.len() {
                return Err("a long item is cut short");
            }
            continue;
        }
        let size = [0, 1, 2, 4][(prefix & 3) as usize];
        let data = bytes.get(at..at + size).ok_or("an item is cut short")?;
        at += size;
        let value = data
            .iter()
            .rev()
            .fold(0u32, |v, &b| (v << 8) | u32::from(b));
        match ((prefix >> 2) & 3, prefix >> 4) {
            (0, tag @ (0x8 | 0x9 | 0xb)) => {
                let kind = match tag {
                    0x8 => Kind::Input,
                    0x9 => Kind::Output,
                    _ => Kind::Feature,
                };
                let usages = locals.resolved(globals.usage_page)?;
                let n = u64::from(globals.report_size) * u64::from(globals.report_count);
                let total = bits.entry((kind, globals.report_id)).or_default();
                *total += n;
                if *total > MAX_REPORT_BITS {
                    return Err("a report is longer than 16 KiB");
                }
                if depth > 0
                    && let Some(top) = tops.last_mut()
                {
                    if !top
                        .reports
                        .iter()
                        .any(|r| r.0 == kind && r.1 == globals.report_id)
                    {
                        top.reports.push((kind, globals.report_id, 0));
                    }
                    if kind == Kind::Input {
                        for (page, _) in usages {
                            if !top.input_pages.contains(&page) {
                                top.input_pages.push(page);
                            }
                        }
                    }
                }
                locals = Locals::default();
            }
            (0, 0xa) => {
                let usages = locals.resolved(globals.usage_page)?;
                let own = usages.first().copied().unwrap_or((globals.usage_page, 0));
                if depth == 0 {
                    tops.push(Top {
                        usage_page: own.0,
                        usage: own.1,
                        usages: if usages.is_empty() { vec![own] } else { usages },
                        ..Top::default()
                    });
                } else if let Some(top) = tops.last_mut() {
                    top.usages.extend(usages);
                }
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err("collections nest too deep");
                }
                locals = Locals::default();
            }
            (0, 0xc) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or("a collection ends that never began")?;
                locals = Locals::default();
            }
            (0, _) => locals = Locals::default(),
            (1, 0x0) => globals.usage_page = value as u16,
            (1, 0x7) => globals.report_size = value,
            (1, 0x8) => {
                if value == 0 || value > 0xff {
                    return Err("a report id is 0 or more than 255");
                }
                globals.report_id = value as u8;
                numbered = true;
            }
            (1, 0x9) => globals.report_count = value,
            (1, 0xa) => {
                if stack.len() >= MAX_DEPTH {
                    return Err("too many globals pushed");
                }
                stack.push(globals);
            }
            (1, 0xb) => globals = stack.pop().ok_or("a pop without a push")?,
            (2, 0x0) => locals.named.push(Named::One(Raw { value, size })),
            (2, 0x1) => locals.bound(true, Raw { value, size })?,
            (2, 0x2) => locals.bound(false, Raw { value, size })?,
            _ => {}
        }
    }
    if depth != 0 {
        return Err("a collection never ends");
    }
    if numbered && bits.iter().any(|(&(_, id), &n)| id == 0 && n > 0) {
        return Err("a field comes before the first report id");
    }
    for top in &mut tops {
        for report in &mut top.reports {
            let n = bits.get(&(report.0, report.1)).copied().unwrap_or(0);
            report.2 = usize::try_from(n.div_ceil(8)).unwrap_or(usize::MAX);
        }
        top.reports.retain(|r| !(numbered && r.1 == 0));
    }
    Ok(Parsed {
        collections: tops,
        numbered,
    })
}

#[cfg(test)]
mod tests;
