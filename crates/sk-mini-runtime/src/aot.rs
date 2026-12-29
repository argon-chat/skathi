//! Borrowed tables of the pinned Windows x64 Bun AOT image.

mod abi;
pub use abi::{BUILD_TABLE_ID, ENGINE_VERSION, FRONTEND_REVISION};
mod array;
mod cage;
pub(crate) mod cell;
mod closure;
pub mod entry;
mod layout;
mod string;
pub(crate) use string::find_units;
mod table;
mod weak {
    use super::cell::Header;
    use std::mem::offset_of;

    const DELETED: u64 = u64::MAX;

    #[derive(Clone, Copy, PartialEq, Eq)]
    // Discriminants are the native bucket stride in machine words.
    #[repr(usize)]
    pub(super) enum WeakKind {
        Set = 1,
        Map = 2,
    }

    #[repr(C, align(16))]
    struct WeakCell {
        header: Header,
        butterfly: u64,
        buffer: *mut u64,
        capacity: u32,
        count: u32,
        deleted: u32,
    }

    const _: () = {
        assert!(offset_of!(WeakCell, buffer) == 16);
        assert!(offset_of!(WeakCell, capacity) == 24);
        assert!(offset_of!(WeakCell, count) == 28);
        assert!(offset_of!(WeakCell, deleted) == 32);
    };

    pub(crate) struct WeakCollection {
        cell: super::cage::Local<WeakCell>,
        buckets: Vec<u64>,
        pub(super) kind: WeakKind,
        seeds: [u64; 2],
    }

    impl WeakCollection {
        pub(super) fn new(kind: WeakKind, seeds: [u64; 2]) -> Self {
            let mut buckets = vec![0; 4 * kind as usize];
            let cell = super::cage::Local::new(WeakCell {
                header: match kind {
                    WeakKind::Set => Header::weak_set(),
                    WeakKind::Map => Header::weak_map(),
                },
                butterfly: 0,
                buffer: buckets.as_mut_ptr(),
                capacity: 4,
                count: 0,
                deleted: 0,
            });
            Self {
                cell,
                kind,
                buckets,
                seeds,
            }
        }

        pub(super) fn address(&self) -> u64 {
            std::ptr::from_ref(&*self.cell) as u64
        }

        pub(super) fn publish(&mut self) -> u64 {
            self.cell.buffer = self.buckets.as_mut_ptr();
            std::ptr::from_mut(&mut *self.cell) as u64
        }

        pub(super) fn bytes(&self) -> usize {
            size_of::<WeakCell>() + self.buckets.capacity() * size_of::<u64>()
        }

        // Generated get/has/set stubs probe the same table with a folded product.
        fn slot(&self, key: u64) -> usize {
            let product = u128::from(key ^ self.seeds[0]) * u128::from(key ^ self.seeds[1]);
            let mask = self.cell.capacity as usize - 1;
            let stride = self.kind as usize;
            let mut i = (product ^ (product >> 64)) as usize & mask;
            while self.buckets[i * stride] != 0 && self.buckets[i * stride] != key {
                i = (i + 1) & mask;
            }
            i * stride
        }

        pub(super) fn get(&self, key: u64) -> Option<u64> {
            let i = self.slot(key);
            (!matches!(self.buckets[i], 0 | DELETED))
                .then(|| self.buckets[i + self.kind as usize - 1])
        }

        pub(super) fn delete(&mut self, key: u64) -> bool {
            let i = self.slot(key);
            if matches!(self.buckets[i], 0 | DELETED) {
                return false;
            }
            self.buckets[i] = DELETED;
            if self.kind == WeakKind::Map {
                self.buckets[i + 1] = 0;
            }
            self.cell.count -= 1;
            self.cell.deleted += 1;
            true
        }

        pub(super) fn set(&mut self, key: u64, value: u64) -> Result<(), String> {
            let mut i = self.slot(key);
            if self.buckets[i] == 0 {
                if (self.cell.count + self.cell.deleted + 1) * 2 >= self.cell.capacity {
                    let capacity = ((self.cell.count + 2) * 2).next_power_of_two();
                    let stride = self.kind as usize;
                    let size = capacity as usize * stride;
                    let mut fresh = Vec::new();
                    fresh
                        .try_reserve_exact(size)
                        .map_err(|_| "Cannot grow the weak collection.")?;
                    fresh.resize(size, 0);
                    let old = std::mem::replace(&mut self.buckets, fresh);
                    self.cell.capacity = capacity;
                    for bucket in old.chunks_exact(stride) {
                        if !matches!(bucket[0], 0 | DELETED) {
                            let at = self.slot(bucket[0]);
                            self.buckets[at..at + stride].copy_from_slice(bucket);
                        }
                    }
                    self.cell.deleted = 0;
                    i = self.slot(key);
                }
                self.cell.count += 1;
            }
            self.buckets[i] = key;
            if self.kind == WeakKind::Map {
                self.buckets[i + 1] = value;
            }
            self.cell.buffer = self.buckets.as_mut_ptr();
            Ok(())
        }

        pub(crate) fn ephemerons(&self) -> impl Iterator<Item = [u64; 2]> + '_ {
            let words = match self.kind {
                WeakKind::Map => self.buckets.as_slice(),
                WeakKind::Set => &[],
            };
            words
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .filter(|[k, _]| !matches!(*k, 0 | DELETED))
        }

        pub(crate) fn sweep(&mut self, live: impl Fn(u64) -> bool) {
            for bucket in self.buckets.chunks_exact_mut(self.kind as usize) {
                if !matches!(bucket[0], 0 | DELETED) && !live(bucket[0]) {
                    bucket[0] = DELETED;
                    bucket[1..].fill(0);
                    self.cell.deleted += 1;
                    self.cell.count -= 1;
                }
            }
            self.cell.buffer = self.buckets.as_mut_ptr();
        }
    }
}
pub use cell::Value;
pub use table::RuntimeTable;

const HEADER_SIZE: usize = 592;
const SECTIONS: usize = 112;
const SECTION_COUNT: usize = 28;
const PROGRAM_TABLES: usize = 22;
const MODULES: usize = 68 + 66 * 8;
const MODULE_SIZE: usize = 40;
const ENTRIES_USED: usize = 388;
pub const ENTRY_COUNT: usize = abi::OPERATIONS.len();
pub const MATH_TANH: usize = abi::op::MATH_TANH;

#[derive(Clone, Copy)]
pub struct Image<'a> {
    bytes: &'a [u8],
    code: &'a [u8],
    modules: &'a [u8],
}

fn word(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn wide(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(data[offset..offset + 8].try_into().unwrap())
}

fn range(bytes: &[u8], at: usize, stride: usize) -> Option<&[u8]> {
    let start = word(bytes, at) as usize;
    let size = (word(bytes, at + 4) as usize).checked_mul(stride)?;
    bytes.get(start..start.checked_add(size)?)
}

impl<'a> Image<'a> {
    /// Validate the table ranges before inspection. Executing code still requires a trusted image.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() < HEADER_SIZE || !bytes.starts_with(b"BUNAOT01") || word(bytes, 72) != 6 {
            return Err("Expected a Bun AOT v6 image. Rebuild with the SDK's sk-aot.".into());
        }
        if bytes[90] != 1 || bytes[91] != 1 || bytes[93] != 1 || wide(bytes, 56) != 0 {
            return Err(
                "Expected an x64 position-independent AOT image with narrow references.".into(),
            );
        }
        let start = wide(bytes, 40);
        let size = wide(bytes, 48);
        let executable = wide(bytes, 64);
        let aligned = |n: u64| n > 0 && n.is_multiple_of(16384);
        if wide(bytes, 32) != bytes.len() as u64
            || !aligned(start)
            || !aligned(bytes.len() as u64)
            || size > u32::MAX as u64
            || !aligned(executable)
            || executable > size
            || start
                .checked_add(size)
                .is_none_or(|end| end > bytes.len() as u64)
            || word(bytes, 344) as u64 > executable
            || word(bytes, 352) > word(bytes, 344)
        {
            return Err("Invalid AOT code or executable range.".into());
        }
        let tables = &bytes[..start as usize];
        let mut end = HEADER_SIZE;
        for i in 0..SECTION_COUNT {
            let at = SECTIONS + i * 8;
            let offset = word(tables, at) as usize;
            let section =
                range(tables, at, 1).ok_or_else(|| format!("Invalid AOT section {i}."))?;
            if offset < end || !offset.is_multiple_of(16) {
                return Err(format!("Overlapping or misaligned AOT section {i}."));
            }
            end = offset + section.len();
        }
        let program = range(tables, SECTIONS + PROGRAM_TABLES * 8, 1).unwrap();
        if program.len() < MODULES + 8 || word(program, 0) != 0x44505943 {
            return Err("Invalid AOT program tables.".into());
        }
        let modules = range(program, MODULES, MODULE_SIZE).ok_or("Invalid AOT module table.")?;
        if word(tables, ENTRIES_USED + (ENTRY_COUNT / 32) * 4) >> (ENTRY_COUNT % 32) != 0 {
            return Err("Unknown AOT runtime table entries. Rebuild with the SDK's sk-aot.".into());
        }
        Ok(Self {
            bytes,
            modules,
            code: &bytes[start as usize..(start + size) as usize],
        })
    }

    pub fn code(&self) -> &'a [u8] {
        self.code
    }

    pub fn executable(&self) -> &'a [u8] {
        &self.code[..wide(self.bytes, 64) as usize]
    }

    pub fn identity(&self) -> &[u8; 16] {
        self.bytes[16..32].try_into().unwrap()
    }

    pub fn section(&self, n: usize) -> Option<&'a [u8]> {
        if n >= SECTION_COUNT {
            return None;
        }
        range(self.bytes, SECTIONS + n * 8, 1)
    }

    pub fn functions(&self) -> u32 {
        word(self.bytes, 336)
    }

    /// The manifest numbers modules from one. The body is a runtime function ID, not a code offset.
    pub fn entry_body(&self, module: u32) -> Result<Option<u32>, String> {
        let row = module
            .checked_sub(1)
            .and_then(|i| self.modules.chunks_exact(MODULE_SIZE).nth(i as usize))
            .filter(|row| row[12] & 0x40 != 0)
            .ok_or("The manifest does not name an AOT entry module.")?;
        let body = word(row, 15) & 0xffffff;
        Ok((body < 0xfffffe).then_some(body))
    }

    pub fn uses(&self, slot: usize) -> bool {
        slot < ENTRY_COUNT && self.bytes[ENTRIES_USED + slot / 8] & (1 << (slot % 8)) != 0
    }

    pub fn required_entries(&self) -> impl Iterator<Item = usize> + '_ {
        (0..ENTRY_COUNT).filter(|&i| self.uses(i))
    }

    fn check_entry(&self, module: u32) -> Result<(), String> {
        self.entry_body(module)?;
        for slot in [
            abi::op::ARRAY_INDEX_OF_VALUE_INT32_OR_CONTIGUOUS,
            abi::op::ARRAY_INCLUDES_VALUE_INT32_OR_CONTIGUOUS,
        ] {
            if self.uses(slot) {
                return Err(format!(
                    "This image references reserved AOT entry {}. Rebuild the image.",
                    table::entry_label(slot)
                ));
            }
        }
        Ok(())
    }

    pub fn check_application(&self, module: u32, _closed: bool) -> Result<(), String> {
        self.check_entry(module)?;
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            self.initializer(module)?;
            let mut layout = layout::Layout::new(self)?;
            layout.link_handlers(self, self.code.as_ptr().cast_mut())?;
            entry::validate_statics(&mut layout, self)?;
            Ok(())
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
        Err("The mini runtime requires Windows x64.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut bytes = vec![0; 32768];
        bytes[..8].copy_from_slice(b"BUNAOT01");
        for (at, value) in [
            (32, 32768u32),
            (40, 16384),
            (48, 16384),
            (64, 16384),
            (72, 6),
        ] {
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes[90..94].copy_from_slice(&[1, 1, 0, 1]);
        for i in 0..SECTION_COUNT {
            let at = SECTIONS + 8 * i;
            let offset = if i <= PROGRAM_TABLES { 592u32 } else { 1616 };
            bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        }
        bytes[292..296].copy_from_slice(&1024u32.to_le_bytes());
        bytes[592..596].copy_from_slice(&0x44505943u32.to_le_bytes());
        let table = 592 + MODULES;
        bytes[table..table + 4].copy_from_slice(&896u32.to_le_bytes());
        bytes[table + 4] = 2;
        let entry = 592 + 896;
        bytes[entry + 12] = 0x40;
        bytes[entry + 15] = 27;
        bytes[ENTRIES_USED + MATH_TANH / 8] = 1 << (MATH_TANH % 8);
        bytes
    }

    #[test]
    fn validates_module_numbers_and_runtime_bitmap() {
        let bytes = sample();
        let image = Image::parse(&bytes).unwrap();
        assert_eq!(image.entry_body(1).unwrap(), Some(27));
        for module in [0, 2, 3, u32::MAX] {
            assert!(image.entry_body(module).is_err());
        }
        assert_eq!(image.required_entries().collect::<Vec<_>>(), [MATH_TANH]);
        assert!(!image.uses(usize::MAX));
        assert!(image.section(usize::MAX).is_none());
    }

    #[test]
    fn raw_operations_have_matching_targets() {
        for &(raw, operation) in abi::RAW_ENTRIES {
            assert_eq!(
                abi::OPERATIONS[raw].strip_prefix("Raw"),
                Some(abi::OPERATIONS[operation])
            );
        }
    }

    #[test]
    fn reserved_entries_are_rejected_before_module_initialization() {
        let mut bytes = sample();
        let reserved = abi::op::ARRAY_INDEX_OF_VALUE_INT32_OR_CONTIGUOUS;
        bytes[ENTRIES_USED + reserved / 8] |= 1 << (reserved % 8);
        let image = Image::parse(&bytes).unwrap();
        let reason = image.check_entry(1).unwrap_err();
        assert!(reason.contains("reserved"));

        bytes[ENTRIES_USED + reserved / 8] &= !(1 << (reserved % 8));
        Image::parse(&bytes).unwrap().check_entry(1).unwrap();
    }

    #[test]
    fn missing_closure_metadata_fails_preflight() {
        let bytes = sample();
        let image = Image::parse(&bytes).unwrap();
        assert!(image
            .check_application(1, false)
            .unwrap_err()
            .contains("metadata for closure"));
    }

    #[test]
    fn image_padding_is_not_part_of_the_code_or_constants() {
        let mut bytes = sample();
        bytes.resize(49152, 0);
        bytes[32..40].copy_from_slice(&49152u64.to_le_bytes());
        bytes[48..56].copy_from_slice(&16408u64.to_le_bytes());
        let image = Image::parse(&bytes).unwrap();
        assert_eq!(image.code().len(), 16408);
        assert_eq!(image.executable().len(), 16384);
    }

    #[test]
    fn rejects_inconsistent_image_before_loading_code() {
        let bytes = sample();
        for len in [0, 72, HEADER_SIZE - 1, HEADER_SIZE, 16384, bytes.len() - 1] {
            assert!(Image::parse(&bytes[..len]).is_err());
        }
        for pos in [
            0,
            32,
            40,
            48,
            64,
            72,
            90,
            91,
            93,
            112,
            292,
            592,
            592 + MODULES,
            592 + MODULES + 4,
            471,
        ] {
            let mut bad = bytes.clone();
            bad[pos..pos + 4].fill(0xff);
            assert!(Image::parse(&bad).is_err(), "offset {pos}");
        }
    }
}
