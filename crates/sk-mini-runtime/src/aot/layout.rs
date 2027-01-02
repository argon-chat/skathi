use super::cell::{Header, Words, FIRST_OBJECT, HOST_FUNCTION, STRUCTURE_SIZE};
use super::{abi::ty, range, word, Image, PROGRAM_TABLES};
use redjs::webapi::util::{enc_i32, TAG_NUMBER, UNDEF};
use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::rc::Rc;

const CLASS_SLOTS: usize = 512;
const EMPTY_CLASS: usize = CLASS_SLOTS - 1;
pub(super) const GENERIC_HOST_CLASS: u32 = (EMPTY_CLASS - 1) as u32;

const LONG_STRINGS: usize = 12;
const TEXT: usize = 13;
const IDENTIFIERS: usize = 14;
const NAMES_OF_SITES: usize = 16;
const STRING_HEADERS: usize = 17;
const METHOD_TABLE: usize = 25;
const SLOT_HANDLERS: usize = 26;
const END_OF_IDENTIFIERS: usize = 564;
const CHECK_INTEGRITY: u64 = 0x10 << 48;

impl Image<'_> {
    pub(super) fn shape_sets(&self) -> Option<&[u8]> {
        let program = self.section(PROGRAM_TABLES)?;
        let row = 68 + 8 * 8;
        let start = word(self.bytes, super::SECTIONS + PROGRAM_TABLES * 8) as usize
            + word(program, row) as usize;
        let constant = word(self.bytes, 376) as usize;
        // The linker can share shape sets with the image's read-only constants.
        if start == word(self.bytes, 40) as usize + constant && constant >= self.executable().len()
        {
            self.code()
                .get(constant..constant + word(program, row + 4) as usize * 8)
        } else {
            range(program, row, 8)
        }
    }

    fn identifier_count(&self) -> usize {
        word(self.bytes, END_OF_IDENTIFIERS) as usize
    }

    pub(super) fn identifier(&self, id: u32) -> Option<Cow<'_, str>> {
        let i = id as usize;
        if i == 0 || i >= self.identifier_count() || self.section(IDENTIFIERS)?.get(i)? & 7 != 0 {
            return None;
        }
        // The empty public key has an identifier but no string storage.
        if self.section(STRING_HEADERS)?.get(i * 8..i * 8 + 8)? == [0; 8] {
            return Some(Cow::Borrowed(""));
        }
        let (text, wide) = self.record_text(i)?;
        if !wide && text.is_ascii() {
            Some(Cow::Borrowed(std::str::from_utf8(text).ok()?))
        } else if !wide {
            Some(Cow::Owned(text.iter().copied().map(char::from).collect()))
        } else {
            let units = text
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            String::from_utf16(&units).ok().map(Cow::Owned)
        }
    }
}

const PAGE: usize = 16 * 1024;
const PREFIX: usize = 1024 * 1024;
const SITE_DISTANCE: usize = 0x94000 / 8;
const MISSES_DISTANCE: usize = SITE_DISTANCE + 65536 / 8;
const EMPTY_SITE_INDICES: u64 = 0x0002_0002_0002_0002;
const RELEASED_FRAMES: std::ops::Range<usize> = 0x2648 / 8..0x2688 / 8;
const FUNCTIONS_AS_BUILT: std::ops::Range<usize> = 0x2a88 / 8..0x3288 / 8;
// ARM64 places StubWords::boxedCalls (128 entries of 64 bytes) in the prefix.
const EXTERNAL_BOXED_CALLS: usize = if cfg!(target_arch = "aarch64") {
    128 * 64
} else {
    0
};
const ENTRY_SAVES: usize = if cfg!(target_arch = "aarch64") { 18 } else { 6 };
const REGEXP_MATCH_OUTPUT: usize = if cfg!(unix) { 0x98a0 / 8 } else { 0x9890 / 8 };
const NO_SHAPE: u64 = 0x8000_000e;
// Equal cursor and limit force the large-array write barrier through RememberElement.
static EMPTY_STORE_LOG: [u64; 2] = [0; 2];
static EMPTY_NUMBER_STRINGS: [[u64; 3]; 1024] = [[0; 3]; 1024];
static EMPTY_SPACE: [u64; 1024] = [0; 1024];
// BuiltinWords::membersWritten guards inline reads such as Map.size. Mini permits
// replacement, so every built-in ID must take the checked property path.
static WRITTEN_MEMBERS: [u8; 16384] = [1; 16384];
static EMPTY_KEY_LISTS: [[u64; 2]; 1024] = [[0; 2]; 1024];
// The keyed stubs probe both 32-byte NameOfText entries before asking the VM.
static EMPTY_TEXT_NAMES: [[u64; 4]; 1024] = [[0; 4]; 1024];
const MAX_LAYOUT_BYTES: usize = 128 * 1024 * 1024;

// Code decodes the structure with either OR or ADD, so base and ID bits must be disjoint.
const STRUCTURE_COUNT: usize = 8192;
#[repr(C, align(1048576))]
struct Structures([[u64; 16]; STRUCTURE_COUNT]);
const _: () =
    assert!(std::mem::align_of::<Structures>() >= STRUCTURE_COUNT * STRUCTURE_SIZE as usize);

// Native stubs toggle address bit 16 to probe the other half of a 128 KiB table.
#[repr(C, align(131072))]
struct PropertyCaches([[u64; 4096 * 4]; 2]);
const _: () = assert!(align_of::<PropertyCaches>() == 4096 * 32);

const RECENT_NAMES: usize = 128;
const SHORT_NAME_BYTES: usize = 27;

#[derive(Clone, Copy, Default)]
struct CachedIdentifier {
    id: u32,
    len: u8,
    text: [u8; SHORT_NAME_BYTES],
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Kind {
    Plain,
    Host(u32),
    Compiled(u64),
}

#[derive(Eq, Hash, PartialEq)]
struct Shape {
    kind: Kind,
    keys: Vec<u32>,
}

#[derive(Clone, Copy, Default)]
enum Guard {
    #[default]
    None,
    HasGuard(u16),
    GuardFor(u16),
}

const _: () = assert!(STRUCTURE_COUNT <= u16::MAX as usize + 1);

#[derive(Clone, Default)]
struct StructureInfo {
    shape: Option<Rc<Shape>>,
    row: u32,
    guard: Guard,
    with_extras: Option<u16>,
}

struct PrototypeStructure {
    source: u32,
    parent: u64,
    id: u32,
}

pub(super) struct Layout {
    pub(super) words: Vec<u64>,
    pub(super) builders: HashMap<(usize, usize), Vec<u16>>,
    pub(super) last_miss: Option<u32>,
    pub(super) throw_origin: Option<usize>,
    pub(super) base: usize,
    pub(super) statics: std::ops::Range<usize>,
    global_start: usize,
    regexp_records: Vec<u8>,
    pub(super) regexp_output: Vec<u64>,
    pub(super) regexp_copies: Vec<Box<[u64]>>,
    closure_cells: Vec<u32>,
    identifier_offsets: Vec<u32>,
    identifier_arena: [u64; 2],
    symbols: [u64; 2],
    pub(super) symbol_entries: Vec<[u64; 2]>,
    pub(super) registered_symbols: HashMap<Vec<u16>, super::Value>,
    pub(super) next_symbol: u32,
    cache_start: usize,
    first_index: usize,
    sites: Vec<u16>,
    shapes: HashMap<Rc<Shape>, u32>,
    structure_info: Vec<StructureInfo>,
    allocation_sites: Vec<u64>,
    pub(super) class_prototypes: Vec<u64>,
    pub(super) pinned_prototypes: HashMap<u32, super::Value>,
    heir_templates: Box<[[u64; 16]; 16]>,
    private_places: Box<[u64; 64 * 4]>,
    property_caches: Box<PropertyCaches>,
    cache_epoch: u64,
    prototype_structures: Vec<PrototypeStructure>,
    class_info: Box<[[u64; 3]; CLASS_SLOTS]>,
    classes: Box<[u64; CLASS_SLOTS]>,
    recent_names: Box<[CachedIdentifier; RECENT_NAMES]>,
    identifiers: Option<Box<[(u32, u32)]>>,
    computed_ids: HashMap<Rc<str>, u32>,
    computed_names: Vec<Rc<str>>,
    wide_ids: HashMap<Rc<[u16]>, u32>,
    wide_names: HashMap<u32, Rc<[u16]>>,
    structures: Box<Structures>,
    rows: Box<[u32]>,
    last_row: usize,
    plane: Vec<u64>,
    width: usize,
    exhausted: [u64; 24],
    pair_misses: Vec<u8>,
    site_misses: Vec<u16>,
    key_runs: Vec<[u64; 4]>,
    literal_prototypes: Vec<[u64; 2]>,
    state: Box<[u64; 4096 / 8]>,
    pub(super) vm: Vec<u64>,
    pub(super) entry_saves: Box<[u64; ENTRY_SAVES + 2]>,
}

impl Layout {
    pub(super) fn new(image: &Image<'_>) -> Result<Self, String> {
        let program = image.section(PROGRAM_TABLES).unwrap();
        let size = |offset| word(program, offset) as usize;
        let strings_end = 384 * 1024 + size(12) * 4;
        let global_start = strings_end.next_multiple_of(8);
        let globals_end = global_start + size(16) * 24;
        let reserved = size(8).max(1).next_multiple_of(65536);
        let cards = (reserved >> 8).next_multiple_of(65536);
        let base = (cards + reserved + PREFIX) / 8;
        let cache_start = globals_end.next_multiple_of(PAGE) + size(24).next_multiple_of(PAGE);
        let count = size(20);
        let first_index = (cache_start + count * 16).next_multiple_of(PAGE);
        let end = (first_index + count * 2).next_multiple_of(PAGE);
        let names = image.section(NAMES_OF_SITES).unwrap();
        let width = image.identifier_count();
        if base * 8 + end + size(48) * 4 > MAX_LAYOUT_BYTES
            || names.len() != count * 2
            || width > image.section(IDENTIFIERS).unwrap().len()
            || width > image.section(STRING_HEADERS).unwrap().len() / 8
            || width > 1 << 20
        {
            return Err("Invalid or oversized AOT property tables.".into());
        }
        let mut words = vec![0u64; base + end / 8];
        let statics = cards / 8..cards / 8 + size(8).div_ceil(8);
        let methods = image
            .section(METHOD_TABLE)
            .and_then(|b| b.get(..size(24)))
            .filter(|b| b.len().is_multiple_of(4))
            .ok_or("Invalid AOT method table.")?;
        let start = base + globals_end.next_multiple_of(PAGE) / 8;
        for (i, data) in methods.chunks_exact(4).enumerate() {
            let offset = word(data, 0);
            if offset as usize >= image.executable().len() {
                return Err("AOT method entry lies outside the executable range.".into());
            }
            words[start + i / 2] |= u64::from(offset) << (i % 2 * 32);
        }
        // The image reuses the integer bounds as double literals and the sign mask.
        const MIN_ADDEND: i64 = -(1 << 52);
        const MAX_ADDEND: i64 = (1 << 52) - 1;
        words[base - 0xe0 / 8] = MIN_ADDEND as u64;
        words[base - 0xd8 / 8] = MAX_ADDEND as u64;
        words[base - 0xd0 / 8] = (-MIN_ADDEND) as u64;
        words[base - 0xc8 / 8] = (MAX_ADDEND - MIN_ADDEND) as u64;
        words[base - 0xc0 / 8] = i64::MIN as u64;
        words[base - 0x78 / 8] = TAG_NUMBER.wrapping_neg();
        words[base + 0x150 / 8] = EMPTY_TEXT_NAMES.as_ptr() as u64;
        words[base - 0x70 / 8] = enc_i32(1);
        // The six unboxed sentinels must compare differently from every payload.
        for (i, marker) in [0x4000u64, 0x4001, 0x4002, 0x7ffa, 0x7ffb, 0x7ffc]
            .iter()
            .enumerate()
        {
            words[base - 0x68 / 8 + i] = marker << 48;
        }
        words[base - 0x38 / 8] = 1f64.to_bits();
        words[base - 0x30 / 8] = f64::NAN.to_bits();
        words[base - 0x28 / 8] = !UNDEF;
        // All stores of cell pointers must reach BarrierSlow, including stores during marking.
        words[base + 0x38 / 8] = 100 | (1 << 40);
        words[base + 0x2250 / 8] = EMPTY_NUMBER_STRINGS.as_ptr() as u64;
        words[base + 0x2258 / 8] = EMPTY_NUMBER_STRINGS.as_ptr() as u64;
        words[base + 0x2260 / 8] = EMPTY_SPACE.as_ptr() as u64;
        words[base + 0x2270 / 8] = EMPTY_SPACE.as_ptr() as u64;
        words[base + 0x2298 / 8] = EMPTY_SPACE.as_ptr() as u64;
        // A zero function makes the boxed-call stub retry forever. Builtins are mutable
        // in Mini, so use FunctionOfBuiltinAsBuilt::never and the checked call path.
        for pair in words[base..][FUNCTIONS_AS_BUILT].chunks_exact_mut(2) {
            pair[1] = 1;
        }
        words[base + 0x3290 / 8] = WRITTEN_MEMBERS.as_ptr() as u64;
        words[base + 0x60 / 8] = TAG_NUMBER;
        words[base + 0x68 / 8] = TAG_NUMBER | 2;
        words[base + 0x80 / 8] = (101u64 << 56) - 1;
        words[base + 0x178 / 8] = (u32::MAX as u64) << 32;
        words[base + 0x1ce0 / 8] = EMPTY_STORE_LOG.as_ptr() as u64;
        words[base + 0x1d40 / 8] = u64::from(HOST_FUNCTION * STRUCTURE_SIZE) << 32;
        words[base + first_index / 8..].fill(EMPTY_SITE_INDICES);
        // A zero key would match an ordinary JSObject's null butterfly as a compiled shape.
        words[base - SITE_DISTANCE + 2] = NO_SHAPE;
        let sites = names
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        // An over-aligned stack temporary can skip Windows' guard page.
        // SAFETY: Structures is a plain array of integers, valid when zeroed.
        let mut structures = unsafe { Box::<Structures>::new_zeroed().assume_init() };
        // SAFETY: PropertyCaches contains only integer arrays with zero as the empty entry.
        let property_caches = unsafe { Box::<PropertyCaches>::new_zeroed().assume_init() };
        // Inheritance stubs follow ClassInfo::parent even on non-builtin objects.
        let class_info = Box::new([[0u64; 3]; CLASS_SLOTS]);
        for structure in &mut structures.0[..FIRST_OBJECT as usize] {
            structure[0x58 / 8] = class_info[EMPTY_CLASS].as_ptr() as u64;
        }
        for (i, &(_, slot)) in super::table::CONSTRUCTORS.iter().enumerate() {
            structures.0[super::cell::FIRST_CONSTRUCTOR as usize + i][0x58 / 8] =
                super::table::class_info(slot);
        }
        for i in [2, 7, 8] {
            // Shared structures cannot prove that a hole has no inherited element.
            structures.0[i][2] = CHECK_INTEGRITY;
        }
        let allocations = range(program, 68 + 5 * 8, 6)
            .ok_or("Invalid AOT allocation table.")?
            .len()
            / 6;
        if allocations > MAX_LAYOUT_BYTES / 4 {
            return Err("The AOT allocation table is too large.".into());
        }
        let table = |index: usize, stride| {
            range(program, 68 + index * 8, stride).ok_or("Invalid AOT object tables.")
        };
        let classes = size(36);
        if classes > MAX_LAYOUT_BYTES / 8 {
            return Err("The AOT class table is too large.".into());
        }
        let fields = table(10, 4)?;
        let entries = fields
            .get(size(40) * 4..)
            .ok_or("Invalid AOT field table row count.")?;
        if table(11, 2)?.len() != entries.len() / 2 {
            return Err("Inconsistent AOT field record count.".into());
        }
        let sets = image.shape_sets().ok_or("Truncated AOT shape sets.")?;
        words[base + 1] = sets.as_ptr() as u64;
        words[base + 0x18b8 / 8] = entries.as_ptr() as u64;
        words[base + 0x18c0 / 8] = table(11, 2)?.as_ptr() as u64;
        words[base + 0x18c8 / 8] = table(13, 8)?.as_ptr() as u64;
        let first = size(56)
            .checked_sub(size(64))
            .ok_or("Invalid AOT closure range.")?;
        let closures = image
            .section(6)
            .unwrap()
            .get(first * 8..)
            .ok_or("Truncated AOT closure words.")?;
        words[base + 0x2438 / 8] = closures.as_ptr() as u64;
        for (index, executable) in super::closure::EXECUTABLE_KINDS.iter().enumerate() {
            words[base + 0x2440 / 8 + index] = executable.as_ptr() as u64;
        }
        words[base + 0x2458 / 8..base + 0x2480 / 8].fill(Header::full_closure().bits());
        words[base + 0x40 / 8..base + 0x50 / 8].fill(Header::closure().bits());
        let mut exhausted = [0; 24];
        exhausted[5] = 1;
        let mut regexp_records = image.section(18).unwrap_or_default().to_vec();
        // Preserve the character guard, but use the runtime path instead of Yarr code.
        for record in regexp_records.chunks_exact_mut(32) {
            record[30] = (record[30] & !3) | 2;
        }
        // ImageCounts::maxRegExpOutputSize counts 32-bit offsets. Stubs also
        // match up to fifteen captures and the whole match without a size check.
        let pairs = (word(image.bytes, 340) as usize).div_ceil(2).max(16);
        if pairs > MAX_LAYOUT_BYTES / 8 {
            return Err("The AOT regular expression output table is too large.".into());
        }
        Ok(Self {
            regexp_records,
            regexp_output: vec![u64::MAX; pairs],
            regexp_copies: Vec::new(),
            words,
            builders: HashMap::new(),
            last_miss: None,
            throw_origin: None,
            base,
            statics,
            global_start,
            closure_cells: vec![0; size(48).max(1)],
            identifier_offsets: vec![0; image.section(STRING_HEADERS).unwrap().len() / 8],
            // A busy lazy-header arena sends unresolved names to the runtime.
            identifier_arena: [0, 1 << 32],
            symbols: [0; 2],
            registered_symbols: HashMap::new(),
            next_symbol: 0xc000_0000,
            symbol_entries: vec![[0, 0]; width.next_power_of_two() + 1],
            first_index,
            cache_start,
            sites,
            structures,
            exhausted,
            shapes: HashMap::new(),
            structure_info: vec![StructureInfo::default(); FIRST_OBJECT as usize],
            allocation_sites: vec![0; 4 + allocations.div_ceil(2)],
            class_prototypes: vec![0; classes.max(1)],
            pinned_prototypes: HashMap::new(),
            heir_templates: Box::new([[0; 16]; 16]),
            private_places: Box::new([0; 64 * 4]),
            property_caches,
            cache_epoch: 0,
            prototype_structures: Vec::new(),
            recent_names: Box::new([CachedIdentifier::default(); RECENT_NAMES]),
            identifiers: None,
            computed_ids: HashMap::new(),
            computed_names: Vec::new(),
            wide_ids: HashMap::new(),
            wide_names: HashMap::new(),
            classes: Box::new([0; CLASS_SLOTS]),
            class_info,
            rows: vec![0; STRUCTURE_COUNT * 2].into_boxed_slice(),
            last_row: 0,
            plane: vec![0; width],
            width,
            pair_misses: vec![0; 0x8000],
            site_misses: vec![0; 4096],
            key_runs: vec![[0; 4]; 2048 + 512],
            // SetPrototypeOf probes the same hash in both halves before calling the host.
            literal_prototypes: vec![[0, 0]; 2 * 1024],
            state: Box::new([0; 4096 / 8]),
            entry_saves: Box::new([0; ENTRY_SAVES + 2]),
            vm: vec![0; 0x10000 / 8],
        })
    }

    pub(super) fn lookup(&mut self, image: &Image<'_>, name: &str) -> Option<u32> {
        let bytes = name.as_bytes();
        let len = bytes.len();
        if !(1..=SHORT_NAME_BYTES).contains(&len) {
            return self.lookup_uncached(image, name);
        }
        let index =
            (len * 29 + usize::from(bytes[0]) * 13 + usize::from(bytes[len - 1])) % RECENT_NAMES;
        let entry = &self.recent_names[index];
        if usize::from(entry.len) == len && entry.text[..len] == *bytes {
            return Some(entry.id);
        }
        // IDs are stable for the lifetime of the layout. Misses can become interned later.
        let id = self.lookup_uncached(image, name)?;
        let entry = &mut self.recent_names[index];
        entry.text[..len].copy_from_slice(bytes);
        entry.len = len as u8;
        entry.id = id;
        Some(id)
    }

    fn lookup_uncached(&mut self, image: &Image<'_>, name: &str) -> Option<u32> {
        if let Some(&id) = self.computed_ids.get(name) {
            return Some(id);
        }
        let hash = |text: &str| self.computed_ids.hasher().hash_one(text) as u32;
        let identifiers = self.identifiers.get_or_insert_with(|| {
            let mut rows = Vec::with_capacity(self.width);
            for id in 1..self.width as u32 {
                if let Some(text) = image.identifier(id) {
                    rows.push((hash(&text), id));
                }
            }
            // Sorting equal hashes by ID preserves the first public spelling in the image.
            rows.sort_unstable();
            rows.into_boxed_slice()
        });
        let key = hash(name);
        let first = identifiers.partition_point(|&(h, _)| h < key);
        for &(h, id) in &identifiers[first..] {
            if h != key {
                break;
            }
            if image.identifier(id).as_deref() == Some(name) {
                return Some(id);
            }
        }
        None
    }

    pub(super) fn key(&mut self, image: &Image<'_>, name: &str) -> Result<u32, String> {
        self.lookup(image, name)
            .ok_or_else(|| format!("No public AOT identifier for property {name:?}."))
    }

    pub(super) fn intern(&mut self, image: &Image<'_>, name: &str) -> Result<u32, String> {
        if let Some(key) = self.lookup(image, name) {
            return Ok(key);
        }
        let text: Rc<str> = name.into();
        let key = self.push_name(text.clone())?;
        self.computed_ids.insert(text, key);
        Ok(key)
    }

    fn push_name(&mut self, text: Rc<str>) -> Result<u32, String> {
        // Dynamic names never enter the image's packed 16-bit property tables.
        let index = u32::try_from(self.computed_names.len())
            .ok()
            .filter(|&n| n < 0x4000_0000)
            .ok_or("Too many computed AOT property names.")?;
        self.computed_names.push(text);
        Ok(index | 0x8000_0000)
    }

    pub(super) fn intern_units(&mut self, image: &Image<'_>, units: &[u16]) -> Result<u32, String> {
        if let Ok(name) = String::from_utf16(units) {
            return self.intern(image, &name);
        }
        if let Some(&key) = self.wide_ids.get(units) {
            return Ok(key);
        }
        // Unpaired surrogates must never alias a literal replacement character.
        let key = self.push_name(String::from_utf16_lossy(units).into())?;
        let name: Rc<[u16]> = units.into();
        self.wide_ids.insert(name.clone(), key);
        self.wide_names.insert(key, name);
        Ok(key)
    }

    pub(super) fn name_units(&self, image: &Image<'_>, key: u32) -> Option<Vec<u16>> {
        if let Some(name) = self.wide_names.get(&key) {
            return Some(name.to_vec());
        }
        Some(self.name(image, key)?.encode_utf16().collect())
    }

    pub(super) fn name(&self, image: &Image<'_>, key: u32) -> Option<String> {
        self.name_ref(image, key).map(Cow::into_owned)
    }

    pub(super) fn name_ref<'a>(&'a self, image: &'a Image<'_>, key: u32) -> Option<Cow<'a, str>> {
        if key < 0x8000_0000 {
            return image.identifier(key);
        }
        self.computed_names
            .get((key & 0x7fff_ffff) as usize)
            .map(|name| Cow::Borrowed(name.as_ref()))
    }

    pub(super) fn object(
        &mut self,
        class: Option<u32>,
        keys: Vec<u32>,
        values: &[u64],
    ) -> Result<Words, String> {
        if keys.len() > 62 || keys.len() != values.len() {
            return Err("An AOT object can hold up to 62 inline properties.".into());
        }
        let index = self.structure(class.map_or(Kind::Plain, Kind::Host), keys)?;
        let mut object =
            Words::with_capacity(2 + values.len(), if class.is_some() { 0 } else { 64 });
        object[0] = if class.is_some() {
            Header::host(index)
        } else {
            Header::object(index)
        }
        .bits();
        object[2..].copy_from_slice(values);
        Ok(object)
    }

    pub(super) fn bound_function_header(&mut self) -> Result<Header, String> {
        let index = self.structure(Kind::Host(super::abi::class::BOUND_FUNCTION), vec![])?;
        Ok(Header::bound_function(index))
    }

    pub(super) fn compiled_header(
        &mut self,
        layout: &[u8],
        keys: Vec<u32>,
        extension: u32,
    ) -> Result<Header, String> {
        let index = self.structure(Kind::Compiled(layout.as_ptr() as u64), keys)?;
        self.structures.0[index as usize + 1][2] = u64::from(extension) << 32;
        Ok(Header::compiled(index))
    }

    fn push_structure(&mut self, info: StructureInfo, compiled: bool) -> Result<usize, String> {
        let index = self.structure_info.len();
        // CompiledStructure occupies 168 bytes. StructureIDs still use a 128-byte stride.
        if index + 1 + usize::from(compiled) > self.structures.0.len() {
            return Err("The AOT structure table is full.".into());
        }
        // Rust needs the original slot indices, but native stores must miss on guarded copies.
        if !matches!(info.guard, Guard::GuardFor(_)) {
            self.rows[index * 2] = info.row;
        }
        self.structure_info.push(info);
        if compiled {
            self.structure_info.push(StructureInfo::default());
        }
        Ok(index)
    }

    fn structure(&mut self, kind: Kind, keys: Vec<u32>) -> Result<u32, String> {
        let shape = Shape { kind, keys };
        let keys = &shape.keys;
        let index = if let Some(&index) = self.shapes.get(&shape) {
            index
        } else {
            if keys.len() > u16::MAX as usize - 2 {
                return Err("The AOT structure table is full.".into());
            }
            for (i, &key) in keys.iter().enumerate() {
                if key == 0 && matches!(kind, Kind::Compiled(_)) {
                    continue;
                }
                if key == 0
                    || key >= u16::MAX as u32
                    || key as usize >= self.width
                    || keys[..i].contains(&key)
                {
                    return Err(
                        "Expected unique named AOT properties with 16-bit identifiers.".into(),
                    );
                }
            }
            // A packed slot compares the identifier on lookup. Rows can overlap if
            // their bases differ and no two populated entries occupy the same word.
            let mut start = self.last_row + 1;
            while keys.iter().any(|&key| {
                key != 0
                    && self
                        .plane
                        .get(start + key as usize)
                        .is_some_and(|v| *v != 0)
            }) {
                start += 1;
            }
            if (start + self.width) * 8 > MAX_LAYOUT_BYTES {
                return Err("The AOT property table is full.".into());
            }
            let shape = Rc::new(shape);
            let index = self.push_structure(
                StructureInfo {
                    shape: Some(shape.clone()),
                    row: start as u32,
                    ..StructureInfo::default()
                },
                matches!(kind, Kind::Compiled(_)),
            )?;
            self.last_row = start;
            self.plane.resize(start + self.width, 0);
            for (i, &key) in shape.keys.iter().enumerate() {
                if key != 0 {
                    self.plane[start + key as usize] = ((key as u64) << 48) | (i + 2) as u64;
                }
            }
            self.structures.0[index][0x58 / 8] = self.class_info[EMPTY_CLASS].as_ptr() as u64;
            if let Kind::Host(id) = kind {
                let info = super::table::host_info(id)
                    .unwrap_or_else(|| self.class_info[id as usize].as_ptr() as u64);
                self.classes[id as usize] = info;
                self.structures.0[index][0x58 / 8] = info;
            }
            if let Kind::Compiled(layout) = kind {
                self.structures.0[index][0x78 / 8] = layout;
                // Ask the freeze stub to invalidate the store cache through the VM.
                self.structures.0[index][2] |= 8 << 48;
            }
            // A callback can grow the plane while native code still holds the instance.
            for offset in [0xd0, 0xe0, 0xf0] {
                self.words[self.base + offset / 8] = self.plane.as_ptr() as u64;
            }
            self.shapes.insert(shape, index as u32);
            index as u32
        };
        Ok(index)
    }

    pub(super) fn has_class(&self, structure: u32, class: u32) -> bool {
        let Some(row) = self.structures.0.get((structure / STRUCTURE_SIZE) as usize) else {
            return false;
        };
        let info = row[0x58 / 8];
        if info == 0 || info == self.class_info[EMPTY_CLASS].as_ptr() as u64 {
            return false;
        }
        if self.classes.get(class as usize) == Some(&info) {
            return true;
        }
        let Some(mut index) = self.classes.iter().position(|&id| id == info) else {
            return false;
        };
        while let Some(&parent) = super::abi::CLASS_PARENTS.get(index) {
            if parent == u16::MAX {
                break;
            }
            if u32::from(parent) == class {
                return true;
            }
            index = parent as usize;
        }
        false
    }

    #[inline]
    fn info(&self, structure: u32) -> Option<&StructureInfo> {
        if !structure.is_multiple_of(STRUCTURE_SIZE) {
            return None;
        }
        self.structure_info
            .get((structure / STRUCTURE_SIZE) as usize)
    }

    #[inline]
    pub(super) fn slot(&self, structure: u32, key: u32) -> Option<usize> {
        if key == 0 || key as usize >= self.width {
            return None;
        }
        let row = self.info(structure)?.row as usize;
        if row == 0 {
            return None;
        }
        let slot = self.plane[row + key as usize];
        (slot >> 48 == u64::from(key)).then_some(slot as u16 as usize)
    }

    pub(super) fn inline_keys(&self, structure: u32) -> Option<&[u32]> {
        Some(&self.info(structure)?.shape.as_ref()?.keys)
    }

    pub(super) fn guard_additions(&mut self, o: &mut Words) -> Result<(), String> {
        let before = o[0] as u32;
        let old = (before / STRUCTURE_SIZE) as usize;
        let info = self.info(before).ok_or("Invalid AOT structure ID.")?;
        if matches!(info.guard, Guard::GuardFor(_)) {
            return Ok(());
        }
        // Existing inline slots keep their offsets, but an addition must miss the old structure.
        let index = if let Some(index) = info.with_extras {
            usize::from(index)
        } else {
            let index = self.push_structure(info.clone(), false)?;
            self.structures.0[index] = self.structures.0[old];
            self.structure_info[old].with_extras = Some(index as u16);
            self.structure_info[index].with_extras = Some(index as u16);
            index
        };
        o[0] = (o[0] & !u64::from(u32::MAX)) | u64::from(index as u32 * STRUCTURE_SIZE);
        Ok(())
    }

    pub(super) fn guard_stores(&mut self, o: &mut Words) -> Result<(), String> {
        let before = o[0] as u32;
        let old = (before / STRUCTURE_SIZE) as usize;
        let info = self.info(before).ok_or("Invalid AOT structure ID.")?;
        let index = match info.guard {
            Guard::GuardFor(_) => return Ok(()),
            Guard::HasGuard(index) => usize::from(index),
            Guard::None => {
                let compiled = Header::kind(o[0]) == ty::COMPILED_OBJECT;
                let mut info = info.clone();
                info.guard = Guard::GuardFor(old as u16);
                let index = self.push_structure(info, compiled)?;
                self.structure_info[old].guard = Guard::HasGuard(index as u16);
                self.structures
                    .0
                    .copy_within(old..old + 1 + usize::from(compiled), index);
                // A FinalObject integrity check otherwise assumes it is extensible.
                self.structures.0[index][2] |= CHECK_INTEGRITY;
                index
            }
        };
        o[0] = (o[0] & !u64::from(u32::MAX)) | u64::from(index as u32 * STRUCTURE_SIZE);
        Ok(())
    }

    pub(super) fn guarded(&self, id: u32) -> bool {
        self.info(id)
            .is_some_and(|info| matches!(info.guard, Guard::GuardFor(_)))
    }

    pub(super) fn set_compiled_parent(
        &mut self,
        vm: &mut crate::Vm,
        object: u64,
        parent: u64,
    ) -> Result<(), String> {
        if let Some(super::cell::NativeCell::Array(a)) = vm.native_cell_mut(object) {
            a.guard_inherited_elements();
            return Ok(());
        }
        let Some(super::cell::NativeCell::Object(o)) = vm.native_cell(object) else {
            return Ok(());
        };
        if Header::kind(o[0]) != ty::COMPILED_OBJECT {
            return Ok(());
        }
        let header = o[0];
        let info = self
            .info(header as u32)
            .ok_or("Invalid AOT structure ID.")?;
        let before = match info.guard {
            Guard::GuardFor(index) => u32::from(index) * STRUCTURE_SIZE,
            _ => header as u32,
        };
        let source = self
            .prototype_structures
            .iter()
            .find(|row| row.id == before)
            .map_or(before, |row| row.source);
        // Generated GetPrototypeOf reads Structure::prototype directly. Only
        // the registry owns the edge. Reuse an ID only for the same field layout
        // so cached inline offsets remain valid after collection.
        let id = if let Some(row) = self
            .prototype_structures
            .iter()
            .find(|row| row.source == source && row.parent == parent)
        {
            row.id
        } else if let Some(row) = self.prototype_structures.iter_mut().find(|row| {
            row.source == source
                && !vm
                    .native_cells
                    .prototypes
                    .values()
                    .any(|&v| v == row.parent)
        }) {
            row.parent = parent;
            let index = (row.id / STRUCTURE_SIZE) as usize;
            self.structures.0[index][7] = parent;
            if let Guard::HasGuard(guarded) = self.structure_info[index].guard {
                self.structures.0[usize::from(guarded)][7] = parent;
            }
            row.id
        } else {
            let old = (source / STRUCTURE_SIZE) as usize;
            let index = self.push_structure(
                StructureInfo {
                    row: self.structure_info[old].row,
                    ..StructureInfo::default()
                },
                true,
            )?;
            self.structures.0.copy_within(old..old + 2, index);
            self.structures.0[index][7] = parent;
            let id = index as u32 * STRUCTURE_SIZE;
            self.prototype_structures
                .push(PrototypeStructure { source, parent, id });
            id
        };
        let Some(super::cell::NativeCell::Object(o)) = vm.native_cell_mut(object) else {
            return Err("AOT receiver disappeared during prototype change.".into());
        };
        o[0] = (header & !u64::from(u32::MAX)) | u64::from(id);
        if before != header as u32
            && let Err(error) = self.guard_stores(o)
        {
            o[0] = header;
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn store(&mut self, object: &mut Words, key: u32, value: u64) -> Result<(), String> {
        let structure = object[0] as u32;
        if let Some(slot) = self.slot(structure, key) {
            object[slot] = value;
            return Ok(());
        }
        if key == 0 {
            return Err("Missing AOT property name.".into());
        }
        let shape = self
            .info(structure)
            .filter(|info| !matches!(info.guard, Guard::GuardFor(_)))
            .and_then(|info| info.shape.as_deref())
            .ok_or("Unsupported AOT property receiver.")?;
        let mut keys = Vec::with_capacity(shape.keys.len() + 1);
        keys.extend_from_slice(&shape.keys);
        keys.push(key);
        let index = self.structure(shape.kind, keys)?;
        object.append(value)?;
        object[0] = (object[0] & !u64::from(u32::MAX)) | u64::from(index * STRUCTURE_SIZE);
        Ok(())
    }

    pub(super) fn link_handlers(&mut self, image: &Image<'_>, code: *mut u8) -> Result<(), String> {
        let handlers = image.section(SLOT_HANDLERS).unwrap();
        if handlers.len() != 22 * 28 * 4 {
            return Err("Unexpected AOT slot handler table size.".into());
        }
        for (i, p) in handlers.chunks_exact(4).enumerate() {
            let offset = word(p, 0);
            if offset == u32::MAX {
                continue;
            }
            if offset as usize >= image.executable().len() {
                return Err("An AOT slot handler lies outside the executable range.".into());
            }
            self.words[self.base + 0x278 / 8 + i] = code.wrapping_add(offset as usize) as u64;
        }
        Ok(())
    }

    pub(super) fn cache_inline(&mut self, structure: u32, key: u32, cache: usize) {
        let start = self.words.as_ptr() as usize + self.base * 8 + self.cache_start;
        let distance = cache.wrapping_sub(start);
        if !distance.is_multiple_of(16)
            || distance / 16 >= self.sites.len()
            || key as usize >= self.width
        {
            return;
        }
        let row = self.rows[structure as usize >> 6] as usize;
        let slot = self.plane[row + key as usize];
        // Slot::Value sign-extends the inline word index from 16 bits.
        if key == 0 || slot >> 48 != u64::from(key) || slot as u32 > i16::MAX as u32 {
            return;
        }
        let index = self.base + (self.cache_start + distance) / 8;
        // Slot::Value with isOwn, an inline word index and no separate holder.
        self.words[index] = structure as u64 | (1 << 32) | (4 << 40) | (slot << 48);
        self.words[index + 1] = 0;
        // The native counter underflows before requesting a refill.
        self.site_misses[(cache >> 4) & 4095] = 31;
    }

    pub(super) fn cache_read(
        &mut self,
        structure: u32,
        key: u32,
        distance: u32,
        usage: u8,
        field: Option<u32>,
    ) {
        let offset = (distance as usize).wrapping_sub(self.first_index);
        let i = offset / 2;
        if !offset.is_multiple_of(2)
            || self.sites.get(i).copied().map(u32::from) != Some(key)
            || key == 0
            || key >= u16::MAX.into()
            || key as usize >= self.width
            || self.rows[structure as usize >> 6] == 0
        {
            return;
        }
        // Both in-cell forms take byte offsets. The storage handler for a field-name
        // read would instead dereference the object's butterfly, which Mini leaves null.
        const OWN_FIELD_IN_CELL: u32 = 3;
        const OWN_VALUE_IN_CELL: u32 = 6;
        let (form, operand) = if let Some(bytes) = field {
            (OWN_FIELD_IN_CELL, bytes)
        } else if let Some(slot) = self.slot(structure, key) {
            (OWN_VALUE_IN_CELL, slot as u32 * 8)
        } else {
            return;
        };
        let default_form = match usage {
            0 => 0,
            3 => OWN_FIELD_IN_CELL,
            _ => return,
        };
        let answer = structure | (form ^ default_form);
        // SiteAnswers has separate shape and structure words. Indices count 8-byte words.
        let index = 4 + 2 * i;
        if index > u16::MAX as usize {
            return;
        }
        self.words[self.base - SITE_DISTANCE + index] = NO_SHAPE;
        self.words[self.base - SITE_DISTANCE + index + 1] =
            u64::from(answer) | (u64::from(operand) << 32);
        let word = &mut self.words[self.base + self.first_index / 8 + i / 4];
        let shift = i % 4 * 16;
        *word = (*word & !(0xffff << shift)) | ((index as u64) << shift);
        // A byte counts groups of 32 misses. Leaving it underflowed delays a refill by 8192.
        let misses = &mut self.words[self.base - MISSES_DISTANCE + (distance as u16 as usize / 8)];
        *misses &= !(0xffff << ((distance & 6) * 8));
    }

    pub(super) fn regexp_output(&mut self, count: usize) -> &mut [u64] {
        if self.regexp_output.len() < count {
            self.regexp_output.resize(count, u64::MAX);
        }
        self.vm[REGEXP_MATCH_OUTPUT] = self.regexp_output.as_mut_ptr() as u64;
        self.vm[REGEXP_MATCH_OUTPUT + 1] = (self.regexp_output.len() * 2) as u64;
        &mut self.regexp_output[..count]
    }

    pub(super) fn prepare_inline_allocation(&mut self, proxy: bool) {
        const FIRST_INLINE: usize = 0x1958 / 8;
        const BOUND_FUNCTION: usize = 2;
        const PROXY: usize = 16;
        let (index, header) = if proxy {
            (PROXY, Header::proxy())
        } else {
            (BOUND_FUNCTION, Header::method())
        };
        let at = self.base + FIRST_INLINE + index * 2;
        self.words[at] = self.exhausted.as_ptr() as u64;
        self.words[at + 1] = header.bits();
    }

    pub(super) fn take_cleanup(&mut self, caller: usize) -> Option<u64> {
        let address = std::mem::take(&mut self.state[0xd70 / 8]);
        let kept = std::mem::take(&mut self.state[0xd78 / 8]);
        (address != 0 && address == caller as u64).then_some(kept)
    }

    pub(super) fn property_cache_bytes(&self) -> usize {
        self.first_index - self.cache_start
            + size_of::<PropertyCaches>()
            + size_of_val(&*self.recent_names)
    }

    pub(super) fn sync_cell_caches(&mut self, collections: u64) {
        if self.cache_epoch != collections {
            self.clear_cell_caches();
            self.cache_epoch = collections;
        }
    }

    fn clear_cell_caches(&mut self) {
        const KEYED_PLACES_DISTANCE: usize = 80 * 1024 / 8;
        const DEPENDENT_KEY_COUNT: usize = 0x270 / 8;
        const REPLACED_MEMBERS: std::ops::Range<usize> = 0x17e8 / 8..0x1868 / 8;
        const OBJECT_CREATE: std::ops::Range<usize> = 0x2688 / 8..0x2a88 / 8;
        const RELEASED_ARRAYS: std::ops::Range<usize> = 0x32c8 / 8..0x32d8 / 8;
        const LAST_MAP_LOOKUP: std::ops::Range<usize> = 0x3318 / 8..0x3338 / 8;
        const FREE_BUILDER: usize = 0x33c0 / 8;

        // Stubs cache untraced keys, holders and interior addresses of property slots.
        for cache in &mut self.property_caches.0 {
            cache.fill(0);
        }
        self.literal_prototypes.fill([0; 2]);
        self.heir_templates.fill([0; 16]);
        let start = self.base - KEYED_PLACES_DISTANCE;
        self.words[start..start + 1024 * 2].fill(0);
        let w = &mut self.words[self.base..];
        w[DEPENDENT_KEY_COUNT] = 0;
        w[REPLACED_MEMBERS].fill(0);
        w[RELEASED_FRAMES].fill(0);
        w[OBJECT_CREATE].fill(0);
        w[RELEASED_ARRAYS].fill(0);
        w[LAST_MAP_LOOKUP].fill(0);
        w[FREE_BUILDER] = 0;
        // The SiteAnswers beyond this range contain only structure IDs and offsets.
        w[self.cache_start / 8..self.first_index / 8].fill(0);
    }

    pub(super) fn visit_roots(&mut self, mut visit: impl FnMut(u64)) {
        self.clear_cell_caches();
        // The fixed ABI records include pending reads, cleanup values and active coroutines.
        // The ARM64 worker poll page following the instance may be inaccessible.
        let instance = &self.words[self.base..];
        for &bits in instance[0x1938 / 8..0x3400 / 8]
            .iter()
            .chain(self.state.iter())
            .chain(&self.vm)
            .chain(self.entry_saves.iter())
            .chain(&self.class_prototypes)
        {
            if bits != 0 {
                visit(bits);
            }
        }
    }

    pub(super) fn prepare(
        &mut self,
        image: &Image<'_>,
        code: *mut u8,
        table: *const *const (),
        builtins: &[u64],
    ) -> *mut u64 {
        // Frame match records cannot escape the outermost native invocation.
        self.regexp_copies.clear();
        self.regexp_output(0);
        self.vm[1] = 0;
        self.words[self.base + 0x2330 / 8] = 0;
        self.vm[4] = 0;
        // The exception stub spills nonvolatile registers before it calls the host.
        self.vm[5] = self.entry_saves.as_mut_ptr().wrapping_add(ENTRY_SAVES) as u64;
        let base = self.base;
        let w = &mut self.words;
        w[base] = table as u64;
        // Inline cleanup and pending-read stubs write directly into the instance's State.
        self.state.fill(0);
        w[base + (0x5ac0 - EXTERNAL_BOXED_CALLS) / 8] = self.state.as_mut_ptr() as u64;
        w[base + 0x50 / 8] = self.closure_cells.as_ptr() as u64;
        w[base + 0x1880 / 8] = self.identifier_offsets.as_ptr() as u64;
        w[base + (0x5920 - EXTERNAL_BOXED_CALLS) / 8] = self.identifier_arena.as_mut_ptr() as u64;
        self.symbols[0] = self.symbol_entries.as_ptr() as u64;
        self.symbols[1] = (self.symbol_entries.len() - 2) as u64;
        w[base + 0x18b0 / 8] = self.symbols.as_ptr() as u64;
        w[base + 0x148 / 8] = self.pair_misses.as_mut_ptr() as u64;
        // The slow path indexes a 16-bit counter by bits 4..15 of the cache address.
        w[base + 0x170 / 8] = self.site_misses.as_mut_ptr() as u64;
        w[base + 0xf8 / 8] = EMPTY_SPACE.as_ptr() as u64;
        w[base + 0x23c0 / 8] = EMPTY_SPACE.as_ptr() as u64;
        w[base + 0x23f8 / 8] = EMPTY_SPACE.as_ptr() as u64;
        w[base + 0x2400 / 8] = self.key_runs.as_mut_ptr() as u64;
        w[base + 0x23e0 / 8] = self.literal_prototypes.as_mut_ptr() as u64;
        w[base + 0x2350 / 8] = w.as_mut_ptr().wrapping_add(base + self.global_start / 8) as u64;
        w[base + 0x1930 / 8] = w.as_mut_ptr().wrapping_add(self.statics.start) as u64;
        // Leave narrow caches empty so constant loads use the owning VM's full pointers.
        w[base + 0x1890 / 8] = w.as_ptr().wrapping_add(base + 0x60000 / 8) as u64;
        for (offset, section) in [
            (0x1878, STRING_HEADERS),
            (0x18a0, LONG_STRINGS),
            (0x18a8, TEXT),
        ] {
            w[base + offset / 8] = image.section(section).unwrap().as_ptr() as u64;
        }
        w[base - 0x18 / 8] = builtins.as_ptr() as u64;
        w[base - 0x10 / 8] = self.structures.0.as_ptr() as u64;
        w[base + 0x10 / 8] = self.vm.as_mut_ptr() as u64;
        w[base + 0x78 / 8] = super::cage::base();
        for offset in [0xc8, 0xd8, 0xe8] {
            w[base + offset / 8] = self.rows.as_ptr() as u64;
            w[base + offset / 8 + 1] = self.plane.as_ptr() as u64;
        }
        // The native read stubs populate these caches even on a successful inline load.
        for (i, cache) in self.property_caches.0.iter_mut().enumerate() {
            w[base + 0x250 / 8 + i] = cache.as_mut_ptr() as u64;
        }
        w[base + 0x1d38 / 8] = self.classes.as_ptr() as u64;
        w[base + 0x1868 / 8] = code as u64;
        w[base + 0x18e0 / 8] = self.regexp_records.as_ptr() as u64;
        w[base + 0x1870 / 8] = image.section(PROGRAM_TABLES).unwrap().as_ptr() as u64;
        w[base + 0x1888 / 8] = image
            .section(11)
            .unwrap()
            .as_ptr()
            .wrapping_sub(image.identifier_count() * 4) as u64;
        w[base + 0x1898 / 8] = self
            .sites
            .as_ptr()
            .cast::<u8>()
            .wrapping_sub(self.first_index) as u64;
        // Zero distances select the shared empty record preceding the distance table.
        // An exhausted allocator directs every image allocation through the VM.
        self.allocation_sites[2] = self.exhausted.as_ptr() as u64;
        w[base + 0x23b8 / 8] = self.allocation_sites.as_ptr().wrapping_add(4) as u64;
        w[base + 0x23d0 / 8] = EMPTY_KEY_LISTS.as_ptr() as u64;
        w[base + 0x24b8 / 8] = self.class_prototypes.as_mut_ptr() as u64;
        w[base + 0x24d8 / 8] = self.heir_templates.as_mut_ptr() as u64;
        w[base + 0x24e0 / 8] = EMPTY_SPACE.as_ptr() as u64;
        w[base + 0x24d0 / 8] = self.private_places.as_mut_ptr() as u64;
        w[base - 0xa8 / 8] = self.exhausted.as_ptr() as u64;
        w[base - 0x20 / 8] = self.exhausted.as_ptr() as u64;
        for offset in [
            0x1938, 0x1940, 0x1948, 0x1950, 0x1cb8, 0x1cc8, 0x1cd0, 0x1cd8, 0x24c0, 0x24c8,
        ] {
            w[base + offset / 8] = EMPTY_SPACE.as_ptr() as u64;
        }
        for offset in (0x2490..0x24b8)
            .chain(0x2610..0x2620)
            .chain(0x5958 - EXTERNAL_BOXED_CALLS..0x59a0 - EXTERNAL_BOXED_CALLS)
            .step_by(8)
        {
            w[base + offset / 8] = self.exhausted.as_ptr() as u64;
        }
        // A released generator frame is only reusable within a single native wave.
        w[base..][RELEASED_FRAMES].fill(0);
        w.as_mut_ptr().wrapping_add(base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{HEADER_SIZE, SECTIONS};

    fn image_bytes() -> Vec<u8> {
        let mut bytes = vec![0u8; HEADER_SIZE];
        let mut text = Vec::new();
        let mut headers = vec![0; 16];
        for (name, wide) in [
            (&b"constructor"[..], false),
            (&b"constructor"[..], false),
            (&b"\xc3\xa9"[..], false),
            (&b"\xe9\0"[..], true),
            (&b"hidden"[..], false),
            (&b"\0\xd8"[..], true),
        ] {
            let len = name.len() >> usize::from(wide);
            let location = (text.len() << 8 | len) as u32;
            let flags = (1 << 28) | (u32::from(wide) << 24);
            headers.extend(location.to_le_bytes());
            headers.extend(flags.to_le_bytes());
            text.extend_from_slice(name);
        }
        bytes[END_OF_IDENTIFIERS..END_OF_IDENTIFIERS + 4].copy_from_slice(&8u32.to_le_bytes());
        for (section, data) in [
            (TEXT, text),
            (IDENTIFIERS, vec![0, 0, 0, 0, 0, 0, 1, 0]),
            (STRING_HEADERS, headers),
            (PROGRAM_TABLES, vec![0; 1024]),
        ] {
            let at = SECTIONS + section * 8;
            let offset = bytes.len() as u32;
            bytes[at..at + 4].copy_from_slice(&offset.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend(data);
        }
        bytes
    }

    #[test]
    fn read_sites_keep_in_cell_offsets_across_gc_and_miss_after_guarding() {
        let mut bytes = image_bytes();
        let program = word(&bytes, SECTIONS + PROGRAM_TABLES * 8) as usize;
        bytes[program + 20..program + 24].copy_from_slice(&2u32.to_le_bytes());
        let at = SECTIONS + NAMES_OF_SITES * 8;
        let start = bytes.len() as u32;
        bytes[at..at + 4].copy_from_slice(&start.to_le_bytes());
        bytes[at + 4..at + 8].copy_from_slice(&4u32.to_le_bytes());
        bytes.extend([2, 0, 4, 0]);
        let image = Image {
            bytes: &bytes,
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        let mut object = layout
            .object(None, vec![2, 4], &[UNDEF, enc_i32(42)])
            .unwrap();
        let id = object[0] as u32;
        let first = layout.first_index as u32;
        let indices = layout.base + layout.first_index / 8;
        let answers = layout.base - SITE_DISTANCE;
        let misses = layout.base - MISSES_DISTANCE + first as u16 as usize / 8;
        layout.words[misses] = u64::MAX;
        layout.cache_read(id, 4, first, 0, None);
        layout.cache_read(id, 2, first + 1, 0, None);
        layout.cache_read(id, 2, first, 1, None);
        assert_eq!(layout.words[indices], EMPTY_SITE_INDICES);
        layout.cache_read(id, 2, first, 0, None);
        layout.cache_read(id, 4, first + 2, 3, None);
        layout.visit_roots(|_| {});
        assert_eq!(layout.words[indices] as u32, 4 | (6 << 16));
        assert_eq!(layout.words[misses], u64::MAX << 32);
        assert_eq!(layout.words[answers + 5], u64::from(id | 6) | (16 << 32));
        assert_eq!(
            layout.words[answers + 7],
            u64::from(id | (6 ^ 3)) | (24 << 32)
        );
        layout.guard_stores(&mut object).unwrap();
        let guarded = object[0] as u32;
        assert_ne!(guarded, id);
        layout.cache_read(guarded, 4, first + 2, 3, Some(24));
        assert_eq!(layout.words[answers + 7] as u32 & !15, id);
        layout.cache_read(id, 4, first + 2, 3, Some(24));
        assert_eq!(layout.words[answers + 7], u64::from(id) | (24 << 32));

        let cache = layout.base + layout.cache_start / 8;
        let address = layout.words.as_ptr().wrapping_add(cache) as usize;
        let row = layout.rows[id as usize >> 6] as usize;
        layout.plane[row + 2] = (2 << 48) | 0x8000;
        layout.cache_inline(id, 2, address);
        assert_eq!(layout.words[cache], 0);
        layout.plane[row + 2] = (2 << 48) | 0x7fff;
        layout.cache_inline(id, 2, address);
        assert_eq!(layout.words[cache] >> 48, 0x7fff);
    }

    #[test]
    fn boxed_builtin_guards_fall_back_without_retrying_after_collection() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        layout.prepare(&image, std::ptr::null_mut(), std::ptr::null(), &[]);
        for _ in 0..2 {
            for form in 0..super::super::abi::BOXED_METHODS.len() {
                let slot = layout.base + 0x2a88 / 8 + 2 * form;
                assert_eq!(&layout.words[slot..slot + 2], &[0, 1]);
            }
            layout.visit_roots(|_| {});
        }
    }

    #[test]
    fn property_cache_alternate_probes_stay_in_their_table() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        layout.prepare(&image, std::ptr::null_mut(), std::ptr::null(), &[]);
        for (i, cache) in layout.property_caches.0.iter().enumerate() {
            let base = layout.words[layout.base + 0x250 / 8 + i] as usize;
            assert_eq!(base, cache.as_ptr().addr());
            for slot in 0..4096 {
                let alternate = (base + slot * 32) ^ 0x10000;
                assert_eq!(
                    alternate,
                    base + (slot ^ 2048) * 32,
                    "cache {i}, slot {slot}"
                );
            }
        }
    }

    #[test]
    fn image_roots_survive_cache_invalidation_without_holding_released_cells() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        let base = layout.base;
        layout.vm[1] = 16;
        layout.entry_saves[0] = 32;
        layout.state[0xd70 / 8] = 42;
        layout.state[0xd78 / 8] = 48;
        layout.words[base + 0x2330 / 8] = 64;
        layout.words[base + 0x24f0 / 8 + 4] = 80;
        layout.words[base + 0x2640 / 8] = 96;
        layout.words[base + RELEASED_FRAMES.start] = 112;
        layout.words[base + 0x32c8 / 8] = 128;
        layout.property_caches.0[1][2] = 144;
        let capacity = layout.property_cache_bytes();
        assert_eq!(capacity, 2 * 4096 * 32 + 4096);
        let mut roots = vec![];
        layout.visit_roots(|v| roots.push(v));
        for v in [16, 32, 48, 64, 80, 96] {
            assert!(roots.contains(&v));
        }
        for v in [112, 128, 144] {
            assert!(!roots.contains(&v));
        }
        assert_eq!(layout.take_cleanup(42), Some(48));
        assert_eq!(layout.words[base + RELEASED_FRAMES.start], 0);
        assert_eq!(layout.words[base + 0x32c8 / 8], 0);
        assert_eq!(layout.property_caches.0[1][2], 0);
        layout.property_caches.0[0][3] = 160;
        layout.sync_cell_caches(0);
        assert_eq!(layout.property_caches.0[0][3], 160);
        layout.sync_cell_caches(1);
        assert_eq!(layout.property_caches.0[0][3], 0);
        assert_eq!(layout.property_cache_bytes(), capacity);
    }

    #[test]
    fn guarded_structures_keep_their_own_slots_out_of_the_inline_cache() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        let mut object = layout.object(None, vec![2, 4], &[7, 9]).unwrap();
        let original = object[0] as u32;
        assert_eq!(layout.slot(original, 4), Some(3));
        layout.guard_stores(&mut object).unwrap();
        let guarded = object[0] as u32;
        assert_ne!(guarded, original);
        assert_eq!(layout.rows[guarded as usize >> 6], 0);
        assert_eq!(layout.slot(guarded, 4), Some(3));
        assert_eq!(layout.slot(guarded, 3), None);
        assert_eq!(layout.slot(original, 2), Some(2));
        assert_eq!(layout.inline_keys(guarded), Some(&[2, 4][..]));
        assert!(layout.store(&mut object, 3, 11).is_err());
        let mut other = layout.object(None, vec![2], &[7]).unwrap();
        layout.store(&mut other, 4, 9).unwrap();
        assert_eq!(other[0] as u32, original);
        assert!(!layout.guarded(original));
        layout.guard_stores(&mut other).unwrap();
        layout.guard_stores(&mut other).unwrap();
        assert_eq!(other[0] as u32, guarded);
        assert!(layout.guarded(guarded));
        assert_eq!(layout.slot(Header::array().bits() as u32, 4), None);
        assert_eq!(layout.inline_keys(original + 1), None);
        assert_eq!(layout.slot(u32::MAX, 4), None);
    }

    #[test]
    fn guarded_compiled_structures_follow_reused_prototype_rows() {
        use crate::aot::cell::NativeCell;

        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        let mut vm = crate::Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
        let mut words = Words::new(4);
        words[0] = layout
            .compiled_header(&[0; 48], vec![0, 4], 13)
            .unwrap()
            .bits();
        layout.guard_stores(&mut words).unwrap();
        let object = vm.alloc_native(NativeCell::Object(words)).unwrap();
        let mut previous = None;
        for _ in 0..2 {
            let parent = vm
                .alloc_native(NativeCell::Object(
                    layout.object(None, vec![], &[]).unwrap(),
                ))
                .unwrap();
            layout
                .set_compiled_parent(&mut vm, object.bits, parent.bits)
                .unwrap();
            let Some(NativeCell::Object(o)) = vm.native_cell(object.bits) else {
                panic!()
            };
            let id = o[0] as u32;
            assert_eq!(*previous.get_or_insert(id), id);
            assert!(layout.guarded(id));
            assert_eq!(layout.slot(id, 4), Some(3));
            let index = (id / STRUCTURE_SIZE) as usize;
            assert_eq!(layout.rows[index * 2], 0);
            assert_eq!(layout.structures.0[index][7], parent.bits);
            assert_eq!(layout.structures.0[index + 1][2], 13 << 32);
        }
    }

    #[test]
    fn image_identifiers_preserve_encodings_and_dynamic_names() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        assert!(matches!(
            image.identifier(2),
            Some(Cow::Borrowed("constructor"))
        ));
        assert_eq!(layout.lookup(&image, ""), Some(1));
        assert_eq!(layout.intern(&image, "constructor"), Ok(2));
        assert_eq!(layout.lookup(&image, "\u{c3}\u{a9}"), Some(4));
        assert_eq!(layout.lookup(&image, "é"), Some(5));
        assert_eq!(layout.lookup(&image, "hidden"), None);
        assert_eq!(layout.lookup(&image, "\u{fffd}"), None);
        assert!(layout.computed_ids.is_empty());
        let key = layout.intern(&image, "hidden").unwrap();
        assert_eq!(key, 0x8000_0000);
        assert_eq!(layout.lookup(&image, "hidden"), Some(key));
        assert_eq!(layout.name(&image, key).as_deref(), Some("hidden"));
        let wide = layout.intern_units(&image, &[0xd800]).unwrap();
        assert_eq!(layout.name_units(&image, wide), Some(vec![0xd800]));
        assert_ne!(layout.intern(&image, "\u{fffd}").unwrap(), wide);
        assert_eq!(layout.lookup(&image, "constructor"), Some(2));
    }

    #[test]
    fn cached_identifiers_compare_the_full_name_and_never_remember_misses() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        let collision = "c\0nstructor";
        assert_eq!(layout.lookup(&image, "constructor"), Some(2));
        assert_eq!(layout.lookup(&image, collision), None);
        let id = layout.intern(&image, collision).unwrap();
        assert_eq!(id, 0x8000_0000);
        assert_eq!(layout.lookup(&image, collision), Some(id));
        layout.sync_cell_caches(1);
        assert_eq!(layout.lookup(&image, collision), Some(id));
        assert_eq!(layout.lookup(&image, "constructor"), Some(2));
        for len in [SHORT_NAME_BYTES, SHORT_NAME_BYTES + 1] {
            let name = "x".repeat(len);
            let key = layout.intern(&image, &name).unwrap();
            assert_eq!(layout.lookup(&image, &name), Some(key));
        }
    }

    #[test]
    fn image_identifier_hash_collisions_compare_the_whole_name() {
        let image = Image {
            bytes: &image_bytes(),
            code: &[],
            modules: &[],
        };
        let mut layout = Layout::new(&image).unwrap();
        assert_eq!(layout.lookup_uncached(&image, "é"), Some(5));
        let hash = layout.computed_ids.hasher().hash_one("é") as u32;
        layout.identifiers = Some(Box::new([(hash, 1), (hash, 2), (hash, 5)]));
        assert_eq!(layout.lookup_uncached(&image, "é"), Some(5));
        layout.identifiers = Some(Box::new([(hash, 1), (hash, 2)]));
        assert_eq!(layout.lookup_uncached(&image, "é"), None);
    }
}
