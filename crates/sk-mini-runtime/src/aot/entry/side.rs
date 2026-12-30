use super::constants::coded::Reader;
use crate::aot::abi::side_byte;
use crate::aot::{range, word, Image, CODE_OFFSET_UNIT, PROGRAM_TABLES};

const GROUP: usize = 32;
const CODE_COUNT: usize = side_byte::CONTINUATION + 1;
const HAS_FRAME_MAPS: u8 = 4;

pub(super) fn u32_at(data: &[u8], index: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.as_chunks::<4>().0.get(index)?))
}

fn u16_at(data: &[u8], index: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*data.as_chunks::<2>().0.get(index)?))
}

fn function(image: &Image<'_>, resume: usize) -> Option<(usize, usize, usize)> {
    // The byte before the return PC belongs to the calling function.
    let pc = u32::try_from(resume.checked_sub(1)?).ok()?;
    let end = u32_at(image.bytes, 344 / 4)?;
    let shared = u32_at(image.bytes, 352 / 4)?;
    let copies = image.section(10)?;
    if pc >= end
        || !copies.len().is_multiple_of(4)
        || copies.as_chunks::<4>().0.iter().any(|b| {
            pc.checked_sub(u32::from_le_bytes(*b))
                .is_some_and(|delta| delta < shared)
        })
    {
        return None;
    }
    let count = image.functions() as usize;
    let table = image.section(1)?;
    let (steps, groups) = table.split_at_checked((count.checked_add(2)? / 2).checked_mul(4)?)?;
    let start = |i: usize| {
        let group = u32_at(groups, i / GROUP)?;
        if group & 0x8000_0000 != 0 {
            let list = (group & 0x7fff_ffff) as usize;
            if list <= count / GROUP {
                return None;
            }
            u32_at(groups, list.checked_add(i % GROUP)?)
        } else {
            group.checked_add(u16_at(steps, i)?.into())
        }
    };
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if start(mid)? <= pc {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let index = lo.checked_sub(1)?;
    let limit = if lo == count { end } else { start(lo)? };
    let first = start(index)?;
    (first <= pc && pc < limit && limit <= end).then_some((index, first as usize, limit as usize))
}

fn side_offset(image: &Image<'_>, index: usize) -> Option<usize> {
    let table = image.section(0)?;
    let count = image.functions() as usize;
    let listed = u32_at(table, 0)?;
    if u32_at(table, 2)? as usize != count || index >= count {
        return None;
    }
    let whole = listed == u32::MAX;
    let place_count = if whole { count } else { count.div_ceil(2) };
    let listed_count = if whole { 0 } else { listed as usize };
    let group_words = count.div_ceil(GROUP).checked_mul(3)?;
    let number_words = (u32_at(table, 1)? as usize).checked_mul(3)?.div_ceil(4);
    let size = 3usize
        .checked_add(place_count)?
        .checked_add(group_words)?
        .checked_add(listed_count)?
        .checked_add(number_words)?
        .checked_mul(4)?;
    if table.len() != size {
        return None;
    }
    let (places, groups) = table
        .get(12..)?
        .split_at_checked(place_count.checked_mul(4)?)?;
    if whole {
        return Some(u32_at(places, index)? as usize);
    }
    let step = u16_at(places, index)?;
    let offset = if step & 0x8000 != 0 {
        let n = usize::from(step & 0x7fff);
        if n >= listed_count {
            return None;
        }
        u32_at(groups, group_words.checked_add(n)?)?
    } else {
        let base = u32_at(groups, (index / GROUP).checked_mul(3)?.checked_add(2)?)?;
        base.checked_add(step.into())?
    };
    Some(offset as usize)
}

fn varint(reader: &mut Reader<'_>, first: usize, rest: usize) -> Option<usize> {
    let mut result = 0usize;
    for shift in (0..35).step_by(7) {
        let byte = reader.read(if shift == 0 { first } else { rest })?;
        result |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
    }
    None
}

const HAS_HANDLERS: u8 = 1 << 1;
const HAS_CALL_SITES: u8 = 1 << 3;
const SPILLS_ARGUMENTS: u8 = 1 << 5;
const HAS_CONSTRUCTED_CALLEES: u8 = 1 << 7;
pub(super) const SPILLED_ARGUMENT_BYTES: usize = if cfg!(target_arch = "aarch64") {
    8 * 8
} else {
    4 * 8
};
const NEAR_CALL_BYTES: usize = if cfg!(target_arch = "aarch64") { 4 } else { 5 };

#[derive(Default)]
pub(super) struct Frame {
    pub registers: u32,
    pub first_save: usize,
    pub frameless: bool,
    pub above: usize,
    pub bytes: usize,
}

struct Function<'a> {
    index: usize,
    start: usize,
    end: usize,
    flags: u8,
    frame: Frame,
    in_frame: bool,
    maps: Option<&'a [u8]>,
    reader: Reader<'a>,
}

fn read<'a>(image: &Image<'a>, pc: usize) -> Option<Function<'a>> {
    let (index, start, end) = function(image, pc)?;
    let offset = side_offset(image, index)?;
    let sides = image.section(9)?;
    let codes_end = (u32_at(sides, CODE_COUNT)? >> 6) as usize;
    if codes_end < (CODE_COUNT + 1) * 4 || offset < codes_end {
        return None;
    }
    let mut reader = Reader {
        codes: sides.get(..codes_end)?,
        input: sides.get(offset..)?,
        bit: 0,
    };
    let flags = reader.read(side_byte::FLAGS)?;
    let changes = varint(
        &mut reader,
        side_byte::FRAME_CHANGES_SIZE,
        side_byte::CONTINUATION,
    )?;
    let mut frame = Frame::default();
    let mut in_frame = false;
    if changes != 0 {
        // This length counts encoded bytes, not the number of frame boundaries.
        let mut delta = 0usize;
        let mut shift = 0;
        let mut boundary = start;
        for i in 0..changes {
            let byte = reader.read(if i == 0 {
                side_byte::FIRST_FRAME_CHANGE
            } else {
                side_byte::LATER_FRAME_CHANGE
            })?;
            if shift > 28 {
                return None;
            }
            delta |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 != 0 {
                shift += 7;
                continue;
            }
            boundary = boundary.checked_add(delta.checked_mul(CODE_OFFSET_UNIT)?)?;
            in_frame ^= pc > boundary;
            delta = 0;
            shift = 0;
        }
        let number = varint(&mut reader, side_byte::FRAME, side_byte::CONTINUATION)?;
        let record = image.section(4)?.as_chunks::<8>().0.get(number)?;
        let saves = usize::from(u16_at(record, 2)?);
        frame = Frame {
            registers: word(record, 0),
            first_save: saves & 63,
            frameless: saves & (1 << 15) != 0,
            above: (saves >> 6 & 31) * 16,
            bytes: usize::from(u16_at(record, 3)?) * 16,
        };
    }
    let maps = if flags & HAS_FRAME_MAPS != 0 {
        let first = varint(
            &mut reader,
            side_byte::FRAME_MAP_START,
            side_byte::FRAME_MAP_START_CONTINUATION,
        )?;
        let count = varint(
            &mut reader,
            side_byte::FRAME_MAP_SIZE,
            side_byte::CONTINUATION,
        )?;
        Some(image.section(5)?.get(first * 4..(first + count) * 4)?)
    } else {
        None
    };
    Some(Function {
        index,
        start,
        end,
        flags,
        frame,
        in_frame,
        maps,
        reader,
    })
}

pub(super) fn frame_maps<'a>(image: &Image<'a>, pc: usize) -> Option<&'a [u8]> {
    read(image, pc)?.maps
}

#[cfg(target_os = "linux")]
pub(super) fn unwind_frame(image: &Image<'_>, pc: usize) -> Option<(Option<usize>, usize)> {
    let f = read(image, pc)?;
    let spilled = if f.flags & SPILLS_ARGUMENTS != 0 {
        SPILLED_ARGUMENT_BYTES
    } else {
        0
    };
    if !f.in_frame {
        return Some((Some(0), spilled));
    }
    Some((
        f.frame.frameless.then_some(f.frame.bytes + 8),
        f.frame.above + spilled,
    ))
}

struct Head {
    sites: usize,
    inline: bool,
    prologue_resume: Option<usize>,
}

fn head(f: &mut Function<'_>, pc: usize) -> Option<Head> {
    if f.flags & HAS_CALL_SITES == 0 {
        return None;
    }
    let reader = &mut f.reader;
    if f.flags & HAS_CONSTRUCTED_CALLEES != 0 {
        for _ in 0..varint(reader, side_byte::CONTINUATION, side_byte::CONTINUATION)? {
            reader.read(side_byte::CONSTRUCTED_CALLEE)?;
        }
    }
    let bits = varint(
        reader,
        side_byte::CALL_SITE_HEAD,
        side_byte::CALL_SITE_HEAD_CONTINUATION,
    )?;
    let mut prologue_resume = None;
    if bits & 2 != 0 {
        for _ in 0..varint(
            reader,
            side_byte::PROLOGUE_CHECK_COUNT,
            side_byte::CONTINUATION,
        )? {
            let call = varint(
                reader,
                side_byte::PROLOGUE_CALL,
                side_byte::PROLOGUE_CALL_CONTINUATION,
            )? * CODE_OFFSET_UNIT;
            let resume = varint(reader, side_byte::PROLOGUE_RESUME, side_byte::CONTINUATION)?
                * CODE_OFFSET_UNIT;
            if f.start + call + NEAR_CALL_BYTES == pc && f.start + resume < f.end {
                prologue_resume = Some(f.start + resume);
            }
        }
    }
    Some(Head {
        sites: bits >> 2,
        inline: bits & 1 != 0,
        prologue_resume,
    })
}

pub(super) fn prologue(image: &Image<'_>, return_offset: usize) -> Option<(usize, usize, usize)> {
    let mut f = read(image, return_offset)?;
    let resume = head(&mut f, return_offset)?.prologue_resume?;
    let below = if f.frame.frameless {
        f.frame.bytes + 8
    } else {
        0
    };
    let above = if f.flags & SPILLS_ARGUMENTS != 0 {
        SPILLED_ARGUMENT_BYTES
    } else {
        0
    };
    Some((resume, below, above))
}

fn part<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let mut size = 0usize;
    for shift in (0..32).step_by(7) {
        let (byte, rest) = data.split_first()?;
        *data = rest;
        size |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            let (block, rest) = data.split_at_checked(size)?;
            *data = rest;
            return Some(block);
        }
    }
    None
}

fn target(codes: &[u8], handlers: &[u8], site: usize) -> Option<usize> {
    let mut r = Reader {
        codes,
        input: handlers,
        bit: 0,
    };
    let mut end = 0;
    let mut offset = 0usize;
    for _ in 0..varint(&mut r, side_byte::HANDLER_ROWS, side_byte::CONTINUATION)? {
        let start = end + varint(&mut r, side_byte::HANDLER_START, side_byte::CONTINUATION)?;
        end = start + varint(&mut r, side_byte::HANDLER_SITES, side_byte::CONTINUATION)? + 1;
        let change = varint(
            &mut r,
            side_byte::HANDLER_TARGET,
            side_byte::HANDLER_TARGET_CONTINUATION,
        )? >> 2;
        offset = offset.checked_add_signed((change >> 1) as isize ^ -((change & 1) as isize))?;
        if site < start {
            return None;
        }
        if site < end {
            return Some(offset);
        }
    }
    None
}

const CHECKPOINT_SITES: usize = 64;
const CHECKPOINT_BYTES: usize = 12;

fn call_site(f: &mut Function<'_>, pc: usize) -> Option<(Option<usize>, bool)> {
    use crate::aot::abi::call_site;
    let head = head(f, pc)?;
    if head.prologue_resume.is_some() {
        return None;
    }
    let r = &mut f.reader;
    let mut site = varint(r, side_byte::SITES_WITHOUT_CODE, side_byte::CONTINUATION)?;
    if head.inline {
        varint(r, side_byte::INLINE_FRAME_COUNT, side_byte::CONTINUATION)?;
    }
    let mut data = r.input.get(r.bit.div_ceil(8)..)?;
    let handlers = if f.flags & HAS_HANDLERS != 0 {
        Some(part(&mut data)?)
    } else {
        None
    };
    if head.inline {
        part(&mut data)?;
        part(&mut data)?;
    }
    let count = head.sites.saturating_sub(1) / CHECKPOINT_SITES;
    let (checkpoints, blocks) = data.split_at_checked(count * CHECKPOINT_BYTES)?;
    let mut address = f.start;
    let mut previous = None;
    for block in 0..=count {
        let start = if block == 0 {
            0
        } else {
            word(checkpoints, (block - 1) * CHECKPOINT_BYTES + 4) as usize
        };
        let mut r = Reader {
            codes: r.codes,
            input: blocks.get(start..)?,
            bit: 0,
        };
        let mut details = [None; CHECKPOINT_SITES];
        let mut next = 0;
        let mut inline = false;
        for _ in 0..varint(
            &mut r,
            side_byte::SITES_WITH_DETAILS,
            side_byte::CONTINUATION,
        )? {
            next += varint(&mut r, side_byte::SITES_SKIPPED, side_byte::CONTINUATION)?;
            let detail = if inline {
                varint(
                    &mut r,
                    side_byte::SITE_DETAILS_AFTER_INLINED,
                    side_byte::SITE_DETAILS_AFTER_INLINED_CONTINUATION,
                )?
            } else {
                varint(
                    &mut r,
                    side_byte::SITE_DETAILS,
                    side_byte::SITE_DETAILS_CONTINUATION,
                )?
            };
            inline = detail > 15;
            let kind = (detail & 15) as u8;
            if matches!(
                kind,
                call_site::INSIDE_BUILTIN
                    | call_site::INSIDE_BUILTIN_CALLEE
                    | call_site::CONSTRUCT_INSIDE_BUILTIN
                    | call_site::CONSTRUCT_INSIDE_BUILTIN_CALLEE
            ) {
                varint(
                    &mut r,
                    side_byte::CALLED_BUILTIN,
                    side_byte::CALLED_BUILTIN_CONTINUATION,
                )?;
            }
            *details.get_mut(next)? = Some(kind);
            next += 1;
        }
        let mut after_details = false;
        let remaining = head.sites - block * CHECKPOINT_SITES;
        for entry in details.into_iter().take(remaining) {
            let distance = if after_details {
                varint(
                    &mut r,
                    side_byte::DISTANCE_AFTER_DETAILS,
                    side_byte::DISTANCE_AFTER_DETAILS_CONTINUATION,
                )?
            } else {
                varint(
                    &mut r,
                    side_byte::DISTANCE,
                    side_byte::DISTANCE_CONTINUATION,
                )?
            };
            address += distance * CODE_OFFSET_UNIT;
            after_details = entry.is_some();
            if address > pc {
                break;
            }
            site += 1;
            let kind = entry.unwrap_or(call_site::PLAIN);
            if address == pc {
                previous = Some((site, kind == call_site::AWAITED_CALL));
                if kind != call_site::FIRST_READ {
                    break;
                }
            } else {
                previous = (kind == call_site::PLAIN).then_some((site, false));
            }
        }
        if address >= pc {
            break;
        }
    }
    let (site, awaited) = previous?;
    let handler = handlers
        .and_then(|rows| target(r.codes, rows, site))
        .map(|offset| f.start + offset)
        .filter(|&address| address < f.end);
    Some((handler, awaited))
}

fn rejects(image: &Image<'_>, index: usize, has_site: bool) -> Option<bool> {
    const NUMBERS: usize = 68 + 29 * 8;
    const RECORDS: usize = 68 + 30 * 8;
    const UNSHARED: usize = 68 + 31 * 8;
    let table = image.section(0)?;
    let count = image.functions() as usize;
    let listed = word(table, 0);
    let whole = listed == u32::MAX;
    let places = if whole { count } else { count.div_ceil(2) };
    let groups = table.get((3 + places) * 4..)?;
    let group = (index / GROUP) * 3;
    let entry = index % GROUP;
    let mask = !u32_at(groups, group)? & (u32::MAX >> (31 - entry));
    if mask == 0 {
        return None;
    }
    let list_index = u32_at(groups, group + 1)? + mask.count_ones() - 1;
    let first = (count.div_ceil(GROUP) * 3 + if whole { 0 } else { listed as usize }) * 4;
    let offset = first + list_index as usize * 3;
    let bytes = groups.get(offset..offset + 3)?;
    let base = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
    let number = base + entry as u32 - (31 - mask.leading_zeros());
    let program = image.section(PROGRAM_TABLES)?;
    let id = *range(program, NUMBERS, 1)?.get(number as usize)?;
    let trace = if id == u8::MAX {
        let rows = range(program, UNSHARED, 8)?.as_chunks::<8>().0;
        let at = rows
            .binary_search_by_key(&number, |row| word(row, 0))
            .ok()?;
        word(&rows[at], 4)
    } else {
        u32_at(range(program, RECORDS, 4)?, id as usize)?
    } >> 16;
    Some(trace & (1 << 6) != 0 && (has_site || trace & (1 << 14) == 0))
}

pub(super) struct ReturnSite {
    pub frame: Frame,
    pub handler: Option<usize>,
    pub awaited: bool,
    pub rejects: bool,
}

pub(super) fn return_site(image: &Image<'_>, pc: usize) -> Option<ReturnSite> {
    let mut f = read(image, pc)?;
    let site = call_site(&mut f, pc);
    let (handler, awaited) = site.unwrap_or_default();
    let is_call = |at| {
        let code = image.executable();
        if cfg!(target_arch = "aarch64") {
            u32_at(code, at / 4).is_some_and(|op| op >> 26 == 0b100101)
        } else {
            code.get(at) == Some(&0xe8)
        }
    };
    let in_frame = if pc >= f.start + NEAR_CALL_BYTES && !is_call(pc - NEAR_CALL_BYTES) {
        fault_site(image, pc).map_or(f.in_frame, |(_, _, has_frame)| has_frame)
    } else {
        f.in_frame
    };
    let mut frame = if in_frame { f.frame } else { Frame::default() };
    if f.flags & SPILLS_ARGUMENTS != 0 {
        frame.above += SPILLED_ARGUMENT_BYTES;
    }
    Some(ReturnSite {
        frame,
        handler,
        awaited,
        rejects: rejects(image, f.index, site.is_some()).unwrap_or_default(),
    })
}

pub(super) fn fault_site(image: &Image<'_>, return_pc: usize) -> Option<(u32, u32, bool)> {
    const FAULT_SITES: usize = 8;
    const STEP: usize = 0;
    const NUMBER: usize = 2;
    const LATER_WORD: usize = 4;
    const LOW_BYTE: usize = 5;
    const HIGH_BYTE: usize = 6;
    const WIDE_WORD: usize = 7;

    let pc = return_pc.checked_sub(NEAR_CALL_BYTES)?;
    let table = image.section(FAULT_SITES)?;
    let count = u32_at(table, 0)? as usize;
    let first_words = u32_at(table, 1)? as usize;
    let default = u32_at(table, 2)?;
    let size = u32_at(table, 3)? as usize;
    let (points, rest) = table
        .get(16..)?
        .split_at_checked(count.div_ceil(CHECKPOINT_SITES) * 8)?;
    let (words, rest) = rest.split_at_checked(first_words * 4)?;
    let (codes, steps) = rest.split_at_checked(size)?;
    let points = points.as_chunks::<8>().0;
    let block = points
        .partition_point(|row| (word(row, 0) as usize) < pc)
        .checked_sub(1)?;
    let mut offset = word(&points[block], 0) as usize;
    let input = steps.get(word(&points[block], 4) as usize..)?;
    let mut r = Reader {
        codes,
        input,
        bit: 0,
    };
    let mut prior = [0; 61];
    let mut used = 0;
    for _ in 0..(count - block * CHECKPOINT_SITES).min(CHECKPOINT_SITES) {
        let step = varint(&mut r, STEP, STEP + 1)?;
        offset += step >> 2;
        if offset > pc {
            return None;
        }
        if step & 2 != 0 {
            continue;
        }
        let index = varint(&mut r, NUMBER, NUMBER + 1)?;
        let first = u32_at(words, index >> 1)?;
        let mut second = default;
        if index & 1 != 0 {
            let code = r.read(LATER_WORD)?;
            second = match code {
                0 => default,
                1..=61 => *prior.get(..used)?.get(code as usize - 1)?,
                62 => varint(&mut r, WIDE_WORD, WIDE_WORD)? as u32,
                63 => {
                    let value = varint(&mut r, WIDE_WORD, WIDE_WORD)?;
                    varint(&mut r, WIDE_WORD, WIDE_WORD)?;
                    value as u32
                }
                _ => {
                    u32::from(code - 64) << 16
                        | u32::from(r.read(LOW_BYTE)?)
                        | u32::from(r.read(HIGH_BYTE)?) << 8
                }
            };
            if (code == 62 || code >= 64) && used < prior.len() {
                prior[used] = second;
                used += 1;
            }
        }
        if offset == pc {
            return Some((first, second, step & 1 == 0));
        }
    }
    None
}
