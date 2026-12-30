use super::cell::{Header, Words};
use super::{abi::ty, range, word, Image, PROGRAM_TABLES};

const CLOSURE_WORDS: usize = 6;
const CLOSURE_MASK: u32 = 0x3f_ffff;
const MAX_FULL_CAPTURES: usize = if cfg!(target_arch = "aarch64") { 4 } else { 2 };
const FACT_NUMBERS: usize = 68 + 34 * 8;
const FACTS: usize = 68 + 35 * 8;
const LARGE_COUNTS: usize = 68 + 36 * 8;

pub(super) fn entry_offset(word: u64) -> usize {
    word as u32 as usize * super::CODE_OFFSET_UNIT
}

// Compiled closures compare these identities for constructibility. Calls use the closure word.
pub(super) static EXECUTABLE_KINDS: [[u64; 8]; 3] = [[0; 8]; 3];

#[derive(Clone, Copy, Debug)]
pub(super) struct ClosureInfo {
    pub(super) word: u64,
    pub(super) length: usize,
    pub(super) fixed_prototype: bool,
    pub(super) slim: bool,
    asynchronous: bool,
    pub(super) count: usize,
    pub(super) references: usize,
    pub(super) executable: usize,
}

impl ClosureInfo {
    pub(super) fn read(image: &Image<'_>, number: u32) -> Result<Self, String> {
        Self::decode(
            image.section(PROGRAM_TABLES).unwrap_or_default(),
            image.section(CLOSURE_WORDS).unwrap_or_default(),
            image.executable().len(),
            number,
        )
        .ok_or_else(|| format!("Invalid AOT metadata for closure {number}."))
    }

    fn decode(program: &[u8], words: &[u8], code_len: usize, number: u32) -> Option<Self> {
        if program.len() < LARGE_COUNTS + 8 || !words.len().is_multiple_of(8) {
            return None;
        }
        let first = word(program, 56);
        let end = word(program, 60);
        let omitted = word(program, 64);
        let function = first.checked_add(number)?;
        if function >= end {
            return None;
        }
        // Closure words omit a prefix of function IDs. Fact numbers start at the first closure.
        let index = function.checked_sub(omitted)? as usize;
        let entry = u64::from_le_bytes(*words.as_chunks::<8>().0.get(index)?);
        if entry & (1 << 62) == 0
            || (entry >> 32) as u32 & CLOSURE_MASK != number
            || !(1..code_len).contains(&entry_offset(entry))
        {
            return None;
        }
        let indices = range(program, FACT_NUMBERS, 2)?.as_chunks::<2>().0;
        let id = u16::from_le_bytes(*indices.get(number as usize)?);
        let rows = range(program, FACTS, 4)?.as_chunks::<4>().0;
        let facts = rows.get(id as usize)?;
        let mut length = usize::from(facts[2]);
        let (mut references, mut count) = (facts[3] & 15, facts[3] >> 4);
        if facts[2] == u8::MAX || facts[3] == u8::MAX {
            let rows = range(program, LARGE_COUNTS, 7)?.as_chunks::<7>().0;
            let index = rows
                .binary_search_by_key(&function, |row| word(row, 0) & 0xff_ffff)
                .ok()?;
            let row = rows[index];
            if facts[2] == u8::MAX {
                length = usize::from(u16::from_le_bytes([row[5], row[6]]));
            }
            if facts[3] == u8::MAX {
                (references, count) = (row[3], row[4]);
            }
        }
        (references <= count).then_some(Self {
            word: entry,
            length,
            fixed_prototype: facts[0] & (1 << 1) != 0,
            slim: facts[0] & (1 << 3) != 0,
            asynchronous: facts[0] & (1 << 4) != 0,
            count: count as usize,
            references: references as usize,
            executable: if facts[1] & 8 != 0 {
                2
            } else {
                usize::from(facts[1] & 0x30 == 0 && facts[0] & 0x30 == 0)
            },
        })
    }
}

pub(crate) struct Closure {
    words: Words,
    start: u32,
    references: u32,
}

impl Closure {
    pub(super) fn poison(&mut self) {
        self.words[0] = Header::object(0).bits();
        self.words[1..].fill(0);
    }

    pub(super) unsafe fn promote(
        vm: &mut crate::Vm,
        image: &Image<'_>,
        address: u64,
        depth: usize,
    ) -> Result<u64, String> {
        use super::cell::NativeCell;
        use redjs::webapi::util::is_cell;
        if matches!(vm.native_cell(address), Some(NativeCell::Closure(_))) {
            return Ok(address);
        }
        if depth >= 64 || !is_cell(address) || !address.is_multiple_of(8) {
            return Err("Invalid or cyclic AOT frame closure.".into());
        }
        let base = address as *mut u64;
        // SAFETY: the trusted allocation stub passes a live frame closure. Its type
        // selects the entry word, followed by the captures and optional forwarding cell.
        let header = unsafe { *base };
        let start = match Header::kind(header) {
            ty::SLIM_CLOSURE => 2,
            ty::COMPILED_CLOSURE => 5,
            kind => return Err(format!("Unsupported AOT frame closure type {kind}.")),
        };
        // SAFETY: the prefix above includes the entry word.
        let entry = unsafe { *base.add(start - 1) };
        let number = (entry >> 32) as u32 & CLOSURE_MASK;
        let info = ClosureInfo::read(image, number)?;
        if entry != info.word || info.slim != (start == 2) {
            return Err("AOT frame closure metadata mismatch.".into());
        }
        let cache =
            (header.to_ne_bytes()[7] == u8::MAX).then(|| base.wrapping_add(start + info.count));
        if let Some(ptr) = cache {
            // SAFETY: a frame cell reserves one forwarding word after the last capture.
            let previous = unsafe { *ptr };
            if previous != 0 {
                return if matches!(vm.native_cell(previous), Some(NativeCell::Closure(_))) {
                    Ok(previous)
                } else {
                    Err("Invalid AOT closure forwarding pointer.".into())
                };
            }
        }
        // SAFETY: capture counts come from the matching image's closure facts.
        let mut values =
            unsafe { std::slice::from_raw_parts(base.add(start), info.count) }.to_vec();
        for value in &mut values[..info.references] {
            if is_cell(*value) && vm.native_cell(*value).is_none() {
                // SAFETY: the only non-heap references permitted here are other live frame closures.
                *value = unsafe { Self::promote(vm, image, *value, depth + 1) }?;
            }
        }
        let mut closure = Self::new(info, &values)?;
        if !info.slim {
            // SAFETY: the full JSFunction prefix has a scope word at index 2.
            closure.words[2] = unsafe { *base.add(2) };
        }
        let copy = vm.alloc_native(NativeCell::Closure(closure))?.bits;
        if let Some(ptr) = cache {
            // SAFETY: the mutator owns this frame until the allocation stub returns.
            unsafe {
                *ptr = copy;
            }
        }
        Ok(copy)
    }

    pub(super) fn uninitialized_full(len: usize) -> Result<Self, String> {
        let references = len
            .checked_sub(5)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("Truncated AOT function allocation.")?;
        let mut words = Words::new(len);
        words[0] = Header::full_closure().bits();
        Ok(Self {
            words,
            start: 5,
            references,
        })
    }

    pub(super) fn publish(&mut self) -> u64 {
        self.words.publish()
    }

    pub(super) fn from_request(
        image: &Image<'_>,
        request: u64,
        args: &[u64; 4],
        scope: u64,
    ) -> Result<Self, String> {
        let number = request as u32 & CLOSURE_MASK;
        let info = ClosureInfo::read(image, number)?;
        let expected = (info.count as u64) << 56 | u64::from(number);
        let valid = if info.slim {
            info.count <= 8 && request == expected | (1 << 31) | u64::from(info.asynchronous) << 24
        } else {
            let allocation = (request >> 32) & 0xff_ffff;
            let program = image.section(PROGRAM_TABLES).unwrap();
            info.count <= MAX_FULL_CAPTURES
                && request == expected | (info.executable as u64) << 24 | allocation << 32
                && range(program, 68 + 5 * 8, 6)
                    .is_some_and(|rows| (allocation as usize) < rows.len() / 6)
        };
        if !valid {
            return Err(format!(
                "Unsupported AOT allocation request for closure {number}."
            ));
        }
        // Generated code initializes captures five through eight after the stub returns.
        let mut captures = [0; 8];
        captures[..args.len()].copy_from_slice(args);
        let mut result = Self::new(info, &captures[..info.count])?;
        if !info.slim {
            result.words[2] = scope;
        }
        Ok(result)
    }

    pub(super) fn new(info: ClosureInfo, captures: &[u64]) -> Result<Self, String> {
        if captures.len() != info.count || info.references > info.count {
            return Err(format!(
                "Expected {} AOT captures, got {}.",
                info.count,
                captures.len()
            ));
        }
        // The full JSFunction prefix reserves butterfly, scope and executable slots.
        let (header, start) = if info.slim {
            (Header::closure(), 2)
        } else {
            (Header::full_closure(), 5)
        };
        let mut words = Words::new(start + info.count);
        words[0] = header.bits();
        if !info.slim {
            words[3] = EXECUTABLE_KINDS[info.executable].as_ptr() as u64;
        }
        words[start - 1] = info.word;
        words[start..].copy_from_slice(captures);
        Ok(Self {
            words,
            start: start as u32,
            references: info.references as u32,
        })
    }

    pub(super) fn address(&self) -> u64 {
        self.words.address()
    }

    pub(super) fn captures(&self) -> &[u64] {
        &self.words[self.start as usize..]
    }

    pub(super) fn word(&self) -> u64 {
        self.words[self.start as usize - 1]
    }

    pub(super) fn number(&self) -> u32 {
        (self.word() >> 32) as u32 & CLOSURE_MASK
    }

    pub(super) fn bytes(&self) -> usize {
        self.words.bytes()
    }

    pub(super) fn references(&self) -> &[u64] {
        &self.captures()[..self.references as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::super::SECTIONS;
    use super::*;

    const ENTRY: u64 = 0x7900_0000_0000_0000 | (128 / crate::aot::CODE_OFFSET_UNIT as u64);

    fn program() -> Vec<u8> {
        let mut program = vec![0; 416];
        for (at, value) in [
            (56, 261u32),
            (60, 262),
            (64, 261),
            (FACT_NUMBERS, 384),
            (FACT_NUMBERS + 4, 1),
            (FACTS, 386),
            (FACTS + 4, 2),
            (LARGE_COUNTS, 394),
            (LARGE_COUNTS + 4, 1),
        ] {
            program[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        program[384] = 1;
        program[390..394].copy_from_slice(&[8, 0, 1, 0x21]);
        program[394..401].copy_from_slice(&[5, 1, 0, 2, 15, 1, 0]);
        program
    }

    #[test]
    fn allocation_requests_match_the_image_and_reserve_late_captures() {
        let mut bytes = vec![0u8; 608];
        bytes.extend(program());
        bytes[64..72].copy_from_slice(&256u64.to_le_bytes());
        bytes[592..600].copy_from_slice(&ENTRY.to_le_bytes());
        for (section, offset, length) in [(CLOSURE_WORDS, 592u32, 8u32), (PROGRAM_TABLES, 608, 416)]
        {
            let at = SECTIONS + section * 8;
            bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&length.to_le_bytes());
        }
        let args = [1, 2, 3, 4];
        for count in 0..=9 {
            bytes[608 + 393] = ((count << 4) | count) as u8;
            let image = Image {
                bytes: &bytes,
                code: &[0; 256],
                modules: &[],
            };
            let request = (count as u64) << 56 | 1 << 31;
            let result = Closure::from_request(&image, request, &args, 0);
            if count > 8 {
                assert!(result.is_err());
            } else {
                assert_eq!(
                    result.unwrap().captures(),
                    &[1, 2, 3, 4, 0, 0, 0, 0][..count]
                );
            }
            for flag in [1, 1 << 31, 1 << 32, 1 << 56] {
                assert!(Closure::from_request(&image, request ^ flag, &args, 0).is_err());
            }
        }
        let allocations = 608 + 68 + 5 * 8;
        bytes[allocations + 4] = 1;
        bytes[608 + 390] = 0;
        bytes[608 + 391] = 0x20;
        for count in 2..=5 {
            bytes[608 + 393] = (count * 0x11) as u8;
            let image = Image {
                bytes: &bytes,
                code: &[0; 256],
                modules: &[],
            };
            let result = Closure::from_request(&image, (count as u64) << 56, &args, 0);
            if count <= MAX_FULL_CAPTURES {
                assert_eq!(result.unwrap().captures(), &args[..count]);
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn slim_closure_has_inline_captures_and_a_traced_prefix() {
        let info = ClosureInfo::decode(&program(), &ENTRY.to_le_bytes(), 256, 0).unwrap();
        assert!(Closure::new(info, &[1]).is_err());
        let closure = Closure::new(info, &[12, 34]).unwrap();
        assert_eq!(closure.address() % 16, 0);
        assert_eq!(&*closure.words, &[Header::closure().bits(), ENTRY, 12, 34]);
        assert_eq!(closure.captures(), &[12, 34]);
        assert_eq!(closure.references(), &[12]);
    }

    #[test]
    fn out_of_line_function_length_keeps_inline_capture_counts() {
        let mut program = program();
        program[392] = u8::MAX;
        program[399..401].copy_from_slice(&450u16.to_le_bytes());
        let info = ClosureInfo::decode(&program, &ENTRY.to_le_bytes(), 256, 0).unwrap();
        assert_eq!((info.length, info.count, info.references), (450, 2, 1));
    }

    #[test]
    fn full_closure_uses_function_id_for_out_of_line_counts() {
        let mut program = program();
        program[390..394].copy_from_slice(&[0, 0, 1, 255]);
        let info = ClosureInfo::decode(&program, &ENTRY.to_le_bytes(), 256, 0).unwrap();
        let closure = Closure::new(info, &[42; 15]).unwrap();
        assert_eq!(
            &closure.words[..5],
            &[
                Header::full_closure().bits(),
                0,
                0,
                EXECUTABLE_KINDS[1].as_ptr() as u64,
                ENTRY
            ]
        );
        assert_eq!(closure.captures(), &[42; 15]);
        assert_eq!(closure.references(), &[42; 2]);
        program[394] = 0;
        assert!(ClosureInfo::decode(&program, &ENTRY.to_le_bytes(), 256, 0).is_none());
    }

    #[test]
    fn rejects_invalid_closure_words_and_capture_metadata() {
        let program = program();
        let words = ENTRY.to_le_bytes();
        assert!(ClosureInfo::decode(&program, &words, 128, 0).is_none());
        assert!(ClosureInfo::decode(&program, &words, 256, u32::MAX).is_none());
        assert!(ClosureInfo::decode(&program, &words[..7], 256, 0).is_none());
        assert!(ClosureInfo::decode(&program, &(ENTRY | 1 << 32).to_le_bytes(), 256, 0).is_none());
        for (pos, value) in [(FACT_NUMBERS, 255), (FACTS, 255), (384, 2), (393, 0x12)] {
            let mut bad = program.clone();
            bad[pos] = value;
            assert!(ClosureInfo::decode(&bad, &words, 256, 0).is_none());
        }
    }
}
