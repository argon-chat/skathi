//! Borrowed tables of the pinned Bun AOT image.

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
mod weak;
pub use cell::Value;
pub use table::RuntimeTable;

const HEADER_SIZE: usize = 592;
const SECTIONS: usize = 112;
const SECTION_COUNT: usize = 28;
const PROGRAM_TABLES: usize = 22;
const MODULES: usize = 68 + 66 * 8;
const MODULE_SIZE: usize = 40;
const ENTRIES_USED: usize = 388;
const ARCHITECTURE: u8 = cfg!(target_arch = "x86_64") as u8;
const CODE_OFFSET_UNIT: usize = if cfg!(target_arch = "aarch64") { 4 } else { 1 };
pub const ENTRY_COUNT: usize = abi::OPERATIONS.len();
pub const MATH_TANH: usize = abi::op::MATH_TANH;

#[cfg(target_os = "linux")]
impl Image<'static> {
    /// Share the verified code pages of a Linux executable or a script library.
    ///
    /// # Safety
    /// This image must occupy dedicated pages in a permanent, immutable file mapping.
    pub unsafe fn enable_execution(&self) -> Result<(), String> {
        // SAFETY: parse bounded the code range and the caller guarantees its mapping.
        unsafe { crate::engine::Image::link(self.code(), self.executable().len()) }
    }
}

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
        if bytes[90] != ARCHITECTURE || bytes[91] != 1 || bytes[93] != 1 || wide(bytes, 56) != 0 {
            return Err(
                "Expected a position-independent AOT image with narrow references for this CPU. Rebuild with the SDK's sk-aot.".into(),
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
        self.initializer(module)?;
        let mut layout = layout::Layout::new(self)?;
        layout.link_handlers(self, self.code.as_ptr().cast_mut())?;
        entry::validate_statics(&mut layout, self)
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
        bytes[90..94].copy_from_slice(&[ARCHITECTURE, 1, 0, 1]);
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
    fn refuses_images_for_the_other_cpu() {
        let mut bytes = sample();
        bytes[90] ^= 1;
        assert!(Image::parse(&bytes).is_err());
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
