use super::{
    operations::calls, Calls, Closure, ClosureInfo, Header, Image, Layout, NativeCell,
    RuntimeTable, Value, Vm, ENTRY_COUNT,
};
use crate::aot::abi::op;
use crate::aot::{string::FlatString, word, PROGRAM_TABLES};
use rustc_hash::FxHashMap;
use std::borrow::Cow;

pub(super) mod coded;

const KEY_IDENTIFIERS: usize = 55;
const PLACED_COUNT: usize = 580;
const STRINGS: usize = 15;
const WORDS: usize = 11;
const IDENTIFIERS_END: usize = 564;
const WORD_COUNT: usize = 572;
const CODED_COUNT: usize = 576;

impl Image<'_> {
    fn listed(&self, index: usize) -> Option<(usize, usize)> {
        let words = self.section(12)?.get(index * 4..)?;
        let packed = word(words.get(..4)?, 0);
        if packed & 255 != 0 {
            return Some(((packed >> 8) as usize, (packed & 255) as usize));
        }
        let row = words.get(..12)?;
        Some((word(row, 4) as usize, word(row, 8) as usize))
    }

    pub(in crate::aot) fn record_text(&self, index: usize) -> Option<(&[u8], bool)> {
        let row = self.section(17)?.chunks_exact(8).nth(index)?;
        let flags = word(row, 4);
        if flags & (1 << 28) == 0 {
            return None;
        }
        let loc = word(row, 0);
        let len = (loc & 255) as usize;
        let offset = (loc >> 8) as usize;
        let (offset, len) = if len == 0 {
            self.listed(offset)?
        } else {
            (offset, len)
        };
        self.characters(offset, len, flags)
    }

    fn characters(&self, offset: usize, len: usize, flags: u32) -> Option<(&[u8], bool)> {
        let wide = flags & (1 << 24) != 0;
        Some((
            self.section(13)?
                .get(offset..offset + (len << usize::from(wide)))?,
            wide,
        ))
    }

    fn constant_text(&self, index: u32) -> Option<(Cow<'_, [u8]>, bool)> {
        if index >= word(self.section(PROGRAM_TABLES)?, 12) {
            return None;
        }
        let row = self.section(STRINGS)?.chunks_exact(4).nth(index as usize)?;
        let bits = word(row, 0);
        if index < word(self.bytes, PLACED_COUNT) {
            let (bytes, wide) = self.characters((bits >> 7) as usize, (bits & 127) as usize, 0)?;
            return Some((Cow::Borrowed(bytes), wide));
        }
        self.text_word(bits)
    }

    fn text_word(&self, bits: u32) -> Option<(Cow<'_, [u8]>, bool)> {
        if bits == 0 {
            return None;
        }
        let number = (bits & 0xff_ffff) as usize;
        let (bytes, wide) = if bits & (1 << 27) == 0 {
            let record = self.section(17)?.chunks_exact(8).nth(number)?;
            if word(record, 4) == 0 {
                return Some((Cow::Borrowed(&[]), false));
            }
            self.record_text(number)?
        } else if bits & (1 << 31) == 0 {
            let (start, len) = self.listed(number)?;
            self.characters(start, len, bits)?
        } else if bits & (1 << 29) != 0 {
            if number >= word(self.bytes, PLACED_COUNT) as usize {
                return None;
            }
            return self.constant_text(number as u32);
        } else {
            return self.coded_text(number);
        };
        Some((Cow::Borrowed(bytes), wide))
    }

    fn coded_text(&self, index: usize) -> Option<(Cow<'_, [u8]>, bool)> {
        let start = word(self.bytes, WORD_COUNT) as usize * 4;
        let bytes = self.section(WORDS)?.get(start..)?;
        let text = coded::decode(bytes, word(self.bytes, CODED_COUNT) as usize, index)?;
        Some((Cow::Owned(text), false))
    }

    pub(super) fn text_by_id(&self, id: u32) -> Option<(Cow<'_, [u8]>, bool)> {
        let first = word(self.bytes, IDENTIFIERS_END);
        if id < first {
            let (bytes, wide) = self.record_text(id as usize)?;
            return Some((Cow::Borrowed(bytes), wide));
        }
        let index = id - first;
        let count = word(self.bytes, WORD_COUNT);
        if index >= count {
            return self.coded_text((index - count) as usize);
        }
        let row = self.section(WORDS)?.chunks_exact(4).nth(index as usize)?;
        self.text_word(word(row, 0))
    }
}

pub(super) struct Constants {
    pub(super) allocations: Box<[Option<(u32, super::objects::Allocation)>; 64]>,
    pub(super) fields: super::objects::FieldCache,
    pub(super) checks: super::checks::State,
    pub(super) short_text: Box<[u64; 17]>,
    pub(super) narrow_subject: Box<[u8; 96]>,
    pub(super) pairs: FxHashMap<u32, u64>,
    pub(super) bigints: Vec<u64>,
    strings: FxHashMap<u32, Value>,
    keys: FxHashMap<u32, Value>,
    functions: FxHashMap<u32, Value>,
    templates: FxHashMap<(u32, u32), Value>,
    _roots: Vec<Value>,
    pub(super) characters: Box<[u64; 256]>,
    _key_cache: Vec<u32>,
}

impl Constants {
    #[cfg(feature = "gc-profile")]
    pub(super) fn static_leaf_bytes(&self, vm: &Vm) -> usize {
        let mut seen = std::collections::HashSet::new();
        self._roots
            .iter()
            .chain(self.strings.values())
            .chain(self.keys.values())
            .filter(|value| seen.insert(value.bits))
            .map(|value| vm.static_leaf_bytes(value.bits))
            .sum()
    }

    pub(super) fn new(vm: &mut Vm, layout: &mut Layout, image: &Image<'_>) -> Result<Self, String> {
        let mut roots = vec![];
        let mut string = |text: &str| -> Result<u64, String> {
            let value = vm.alloc_native(NativeCell::string(text))?;
            let bits = value.bits;
            roots.push(value);
            Ok(bits)
        };
        let mut characters = Box::new([0; 256]);
        for (i, p) in characters.iter_mut().enumerate() {
            *p = string(&char::from(i as u8).to_string())?;
        }
        let key_cache = vec![0u32; image.records(KEY_IDENTIFIERS, 4)?.len() / 4];
        let base = layout.base;
        for (i, name) in [
            "undefined",
            "bigint",
            "boolean",
            "number",
            "string",
            "symbol",
            "object",
            "function",
        ]
        .into_iter()
        .enumerate()
        {
            layout.words[base + 0x88 / 8 + i] = string(name)?;
        }
        for (index, text) in [(2, "null"), (6, "false"), (7, "true"), (10, "undefined")] {
            layout.words[base + 0x22b8 / 8 + index] = string(text)?;
        }
        layout.words[base - 1] = string("")?;
        // Direct calls with no surplus arguments read RealmWords::emptyArgumentList.
        let empty_arguments = vm.alloc_native(NativeCell::Array(super::Array::new(&[])?))?;
        layout.words[base + 0x1d28 / 8] = empty_arguments.bits;
        roots.push(empty_arguments);
        layout.words[base + 0x58 / 8] = characters.as_ptr() as u64;
        layout.words[base + 0x2380 / 8] = key_cache.as_ptr() as u64;
        layout.words[base + 0x18d0 / 8] = image.records(57, 8)?.as_ptr() as u64;
        layout.words[base + 0x18d8 / 8] = image.records(34, 2)?.as_ptr() as u64;
        let starts = image.section(1).unwrap();
        let functions = image.functions() as usize;
        let group_at = (functions + 2) / 2 * 4;
        let groups = starts
            .get(group_at..)
            .filter(|s| s.len() >= functions.div_ceil(32) * 4)
            .ok_or("Truncated AOT function start groups.")?;
        layout.words[base + 0x18f0 / 8] = starts.as_ptr() as u64;
        layout.words[base + 0x18f8 / 8] = groups.as_ptr() as u64;
        layout.words[base + 0x1900 / 8] = image.records(35, 4)?.as_ptr() as u64;
        layout.words[base + 0x1908 / 8] = word(image.bytes, IDENTIFIERS_END).into();
        let returned = image.records(22, 8)?;
        static EMPTY_CAPTURE: u64 = 0;
        if returned.is_empty() {
            layout.words[base + 0x1920 / 8] = std::ptr::from_ref(&EMPTY_CAPTURE) as u64;
        } else {
            layout.words[base + 0x1920 / 8] = returned.as_ptr() as u64;
            layout.words[base + 0x1928 / 8] = (returned.len() / 8)
                .checked_sub(16)
                .ok_or("Invalid AOT returned capture table.")?
                as u64;
        }
        let bigints = super::bigint::constants(vm, image, &mut roots)?;
        layout.words[base + 0x2398 / 8] = bigints.as_ptr() as u64;
        Ok(Self {
            allocations: Box::new(std::array::from_fn(|_| None)),
            fields: Default::default(),
            checks: super::checks::State::default(),
            short_text: Box::new([0; 17]),
            narrow_subject: Box::new([0; 96]),
            pairs: FxHashMap::default(),
            bigints,
            strings: FxHashMap::default(),
            keys: FxHashMap::default(),
            functions: FxHashMap::default(),
            templates: FxHashMap::default(),
            _roots: roots,
            characters,
            _key_cache: key_cache,
        })
    }
}

impl Calls<'_> {
    pub(super) fn string_constant(&mut self, index: u32) -> Result<u64, String> {
        if let Some(value) = self.constants.strings.get(&index) {
            return Ok(value.bits);
        }
        let (bytes, wide) = self
            .image
            .constant_text(index)
            .ok_or_else(|| format!("Unsupported AOT string constant {index}."))?;
        // Generated empty-string comparisons use the instance's canonical cell.
        if bytes.is_empty() {
            return Ok(self.layout.words[self.layout.base - 1]);
        }
        let string = if wide {
            FlatString::from_utf16(
                Header::string(),
                bytes
                    .chunks_exact(2)
                    .map(|p| u16::from_le_bytes([p[0], p[1]])),
            )
        } else {
            FlatString::from_utf16(Header::string(), bytes.iter().copied().map(u16::from))
        };
        let pair = (string.len() == 2 && string.characters().1).then(|| {
            u32::from(string.unit(0).unwrap()) | (u32::from(string.unit(1).unwrap()) << 16)
        });
        let value = self.vm.alloc_native(NativeCell::String(string))?;
        let bits = value.bits;
        if let Some(pair) = pair {
            self.constants.pairs.insert(pair, bits);
        }
        self.constants.strings.insert(index, value);
        Ok(bits)
    }

    fn key_constant(&mut self, index: u32) -> Result<u64, String> {
        let key = self
            .image
            .records(KEY_IDENTIFIERS, 4)?
            .chunks_exact(4)
            .nth(index as usize)
            .ok_or("Unknown AOT key index.")?;
        let id = word(key, 0);
        self.property_name(id)
    }

    pub(super) fn property_name(&mut self, id: u32) -> Result<u64, String> {
        if (0x8000_0000..0xc000_0000).contains(&id) {
            let units = self
                .layout
                .name_units(&self.image, id)
                .ok_or("Unknown dynamic property name.")?;
            return super::strings::emit(self, units);
        }
        if let Some(value) = self.constants.keys.get(&id) {
            return Ok(value.bits);
        }
        let value = if let Some(text) = self.image.identifier(id) {
            self.vm.alloc_native(NativeCell::string(&text))?
        } else {
            self.symbol(id)?
        };
        let bits = value.bits;
        self.constants.keys.insert(id, value);
        Ok(bits)
    }

    pub(super) fn singleton(&mut self, number: u32) -> Result<u64, String> {
        if let Some(value) = self.constants.functions.get(&number) {
            return Ok(value.bits);
        }
        let info = ClosureInfo::read(&self.image, number)?;
        let closure = Closure::new(info, &[])?;
        let value = self.vm.alloc_native(NativeCell::Closure(closure))?;
        let bits = value.bits;
        self.constants.functions.insert(number, value);
        Ok(bits)
    }

    fn boxed_method(&self, id: u32) -> Result<u64, String> {
        self.bindings
            .intrinsics
            .get(&id)
            .map(|v| v.bits)
            .ok_or_else(|| format!("Unsupported boxed AOT method {id}."))
    }

    fn template_object(&mut self, request: u32, module: u32, cell: u32) -> Result<u64, String> {
        if let Some(object) = self.constants.templates.get(&(module, cell)) {
            return Ok(object.bits);
        }
        let data = self
            .image
            .records(58, 4)?
            .get(request as usize..)
            .filter(|data| data.len() >= 4)
            .ok_or("Missing AOT template request.")?;
        let count = word(data, 0) as usize;
        let parts = data
            .get(4..4 + 8 * count)
            .ok_or("Truncated AOT template string list.")?;
        let mut raw = Vec::with_capacity(count);
        let mut cooked = Vec::with_capacity(count);
        for part in parts.chunks_exact(8) {
            cooked.push(match word(part, 0) {
                0 => super::UNDEF,
                n => self.string_constant(n - 1)?,
            });
            raw.push(self.string_constant(word(part, 4))?);
        }
        let raw = self
            .vm
            .alloc_native(NativeCell::Array(super::Array::new(&raw)?))?;
        let cooked = self
            .vm
            .alloc_native(NativeCell::Array(super::Array::template(
                &cooked, raw.bits,
            )?))?;
        super::descriptors::freeze(self, &[raw.bits])?;
        let key = self.layout.intern(&self.image, "raw")?;
        super::objects::store(self, cooked.bits, key, raw.bits)?;
        self.vm
            .native_cells
            .descriptors
            .entry(cooked.bits)
            .or_default()
            .insert(key, 0);
        super::descriptors::freeze(self, &[cooked.bits])?;
        let bits = cooked.bits;
        self.constants.templates.insert((module, cell), cooked);
        Ok(bits)
    }

    fn builtin_cell(&self, index: u32) -> Result<u64, String> {
        self.bindings
            .cells
            .get(index as usize)
            .copied()
            .filter(|v| *v != 0)
            .ok_or_else(|| {
                let key = self
                    .image
                    .records(59, 4)
                    .ok()
                    .and_then(|keys| keys.chunks_exact(4).nth(index as usize))
                    .map(|k| word(k, 0));
                format!("Unsupported AOT builtin cell {index} (key {key:?}).")
            })
    }
}

pub(super) fn compare_literal(
    image: &Image<'_>,
    id: u32,
    units: impl Iterator<Item = u16>,
) -> Option<u64> {
    let (bytes, wide) = image.text_by_id(id)?;
    Some(u64::from(if wide {
        units.eq(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_le_bytes(pair)))
    } else {
        units.eq(bytes.iter().copied().map(u16::from))
    }))
}

type InstancePtr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn literal(instance: InstancePtr, base: u64, id: u32) -> u64 {
    // SAFETY: this operation receives a rooted cell from the active instance.
    let c = unsafe { calls(instance) };
    let Some(NativeCell::String(s)) = c.vm.native_cell(base) else {
        return c.fail("Expected an AOT string in a literal comparison.".into());
    };
    compare_literal(
        &c.image,
        id,
        (0..s.len() as usize).filter_map(|i| s.unit(i)),
    )
    .unwrap_or_else(|| c.fail(format!("Invalid AOT string literal {id}.")))
}

// Leaf calls omit Instance.
#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn impl_leaf() {
    #[cfg(target_arch = "aarch64")]
    std::arch::naked_asm!("mov x2, x26","b {compare}",compare=sym impl_literal);
    #[cfg(target_arch = "x86_64")]
    std::arch::naked_asm!("mov rdx, r13","jmp {compare}",compare=sym impl_literal);
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn chars_leaf() {
    #[cfg(target_arch = "aarch64")]
    std::arch::naked_asm!("mov x3, x26","b {compare}",compare=sym chars_literal);
    #[cfg(target_arch = "x86_64")]
    std::arch::naked_asm!("mov rcx, r13","jmp {compare}",compare=sym chars_literal);
}

#[skathi_macros::aot_fn]
unsafe fn impl_literal(header: *const u8, id: u32, instance: InstancePtr) -> u64 {
    // SAFETY: the stub resolves ropes before this leaf. StringImpl's length, character
    // pointer and flags occupy offsets 4, 8 and 16 for both native and image strings.
    let (len, data, flags) = unsafe {
        (
            header.add(4).cast::<u32>().read(),
            header.add(8).cast::<*const u8>().read(),
            header.add(16).cast::<u32>().read(),
        )
    };
    // SAFETY: the current stub keeps all len code units alive and the flag selects their width.
    unsafe {
        if flags & 4 != 0 {
            chars_literal(data, len, id, instance)
        } else {
            let chars = std::slice::from_raw_parts(data.cast::<u16>(), len as usize);
            let c = calls(instance);
            compare_literal(&c.image, id, chars.iter().copied())
                .unwrap_or_else(|| c.fail(format!("Invalid AOT string literal {id}.")))
        }
    }
}

#[skathi_macros::aot_fn]
unsafe fn chars_literal(data: *const u8, len: u32, id: u32, instance: InstancePtr) -> u64 {
    // SAFETY: the leaf's first two arguments designate a live Latin-1 range.
    let (c, bytes) = unsafe {
        (
            calls(instance),
            std::slice::from_raw_parts(data, len as usize),
        )
    };
    compare_literal(&c.image, id, bytes.iter().copied().map(u16::from))
        .unwrap_or_else(|| c.fail(format!("Invalid AOT string literal {id}.")))
}

#[skathi_macros::aot_fn]
unsafe fn template(p: InstancePtr, request: u32, module: u32, cell: u32) -> super::OperationResult {
    // SAFETY: the immutable template request belongs to this image.
    let c = unsafe { calls(p) };
    let value = c
        .template_object(request, module, cell)
        .unwrap_or_else(|e| c.fail(e));
    super::OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    macro_rules! op {
        ($slot:expr,$name:ident) => {
            #[skathi_macros::aot_fn]
            unsafe fn $name(instance: *const *const RuntimeTable, number: u32) -> u64 {
                // SAFETY: the stub holds the active instance and the constant's image.
                let c = unsafe { calls(instance) };
                c.$name(number).unwrap_or_else(|e| c.fail(e))
            }
            slots[$slot] = $name as *const ();
        };
    }
    op!(op::STRING_CONSTANT, string_constant);
    op!(op::KEY_CONSTANT, key_constant);
    op!(op::BUILTIN_CELL, builtin_cell);
    op!(op::METHOD_CALLED_BOXED, boxed_method);
    op!(op::FUNCTION_OF_BUILTIN_AS_BUILT, function_as_built);
    slots[op::NEW_TEMPLATE_OBJECT] = template as *const ();
    op!(op::SINGLETON_CLOSURE, singleton);
    slots[op::STRING_IMPL_EQUALS_IMAGE_STRING] = impl_leaf as *const ();
    slots[op::CHARACTERS_EQUAL_IMAGE_STRING] = chars_leaf as *const ();
    slots[op::STRING_EQUALS_LITERAL] = literal as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::tests::{compile, fixture};
    use super::*;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER or an image in SK_IMAGE"]
    fn image_text_tables_decode_all_constants_and_coded_names() {
        let bytes = if let Some(path) = std::env::var_os("SK_IMAGE") {
            std::fs::read(path).unwrap()
        } else {
            compile(
                "export function example(){return 'image text';} Object.assign(globalThis,{example});",
            )
        };
        let image = Image::parse(&bytes).unwrap();
        let count = word(image.section(PROGRAM_TABLES).unwrap(), 12);
        for i in 0..count {
            assert!(image.constant_text(i).is_some(), "missing constant {i}");
        }
        let start = word(&bytes, IDENTIFIERS_END) + word(&bytes, WORD_COUNT);
        let coded = word(&bytes, CODED_COUNT);
        let mut last = vec![];
        for i in 0..coded {
            let (text, wide) = image
                .text_by_id(start + i)
                .unwrap_or_else(|| panic!("missing coded text {i}"));
            assert!(!wide && text.is_ascii() && !text.is_empty());
            assert!(
                text.as_ref() >= last.as_slice(),
                "coded text out of order at {i}"
            );
            last = text.into_owned();
        }
        assert!(image.text_by_id(start + coded).is_none());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn literal_comparison_checks_the_actual_image_characters() {
        let expected = "this-string-must-not-fit-in-a-register-and-should-have-a-header";
        fixture(
            &format!("(text:string){{return text==='{}';}}", expected),
            |m, f| {
                for input in [expected, &expected.replace("header", "footer"), "short"] {
                    let text = m.string(input).unwrap();
                    // SAFETY: the stub compares a resolved rooted string against an image literal.
                    let result = unsafe { m.call(f, &[text]) }.unwrap();
                    assert_eq!(result.as_bool(), Some(input == expected));
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn string_constants_cover_empty_latin1_and_wide_text() {
        fixture(
            "(i:number){return i===0 ? '' : i===1 ? 'café noir' : '長い🦀';}",
            |m, f| {
                for (i, expected) in ["", "café noir", "長い🦀"].into_iter().enumerate() {
                    // SAFETY: this entry selects one constant using a boxed int32.
                    let result = unsafe { m.call(f, &[Value::number(i as f64)]) }.unwrap();
                    assert_eq!(m.text(&result).unwrap(), expected);
                }
            },
        );
    }
}
