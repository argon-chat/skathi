pub(crate) use super::array::Array;
use super::{abi::ty, closure::Closure, string::FlatString};
use crate::engine::V;
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, is_cell, FALSE, NULL, TRUE, UNDEF};
use rustc_hash::FxHashMap;
use std::collections::HashSet;
use std::ops::{Deref, DerefMut};
use std::rc::{Rc, Weak};

mod members;
use members::Members;
pub(crate) use members::PROPERTY_BATCH;

// StructureIDs are byte offsets from the instance's aligned structure table.
pub(super) const STRUCTURE_SIZE: u32 = 128;
pub(super) const HOST_FUNCTION: u32 = 5;
pub(super) const FIRST_CONSTRUCTOR: u32 = 41;
pub(super) const FIRST_OBJECT: u32 = FIRST_CONSTRUCTOR + super::table::CONSTRUCTORS.len() as u32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Header {
    structure: u32,
    indexing: u8,
    kind: u8,
    flags: u8,
    state: u8,
}

const _: () = {
    assert!(size_of::<Header>() == 8);
    assert!(std::mem::offset_of!(Header, kind) == 5);
    assert!(std::mem::offset_of!(Header, state) == 7);
};

impl Header {
    pub(super) fn kind(bits: u64) -> u8 {
        bits.to_ne_bytes()[std::mem::offset_of!(Self, kind)]
    }

    pub(super) fn with_kind(bits: u64, kind: u8) -> u64 {
        let mut bytes = bits.to_ne_bytes();
        bytes[std::mem::offset_of!(Self, kind)] = kind;
        u64::from_ne_bytes(bytes)
    }

    fn new(index: u32, indexing: u8, kind: u8, flags: u8) -> Self {
        Self {
            structure: index * STRUCTURE_SIZE,
            indexing,
            kind,
            // Objects keep their prototypes in the VM, not in the first inline field.
            flags: if kind >= ty::OBJECT {
                flags | 0x10
            } else {
                flags
            },
            state: 1,
        }
    }
    pub(super) fn typed(kind: u8) -> Self {
        let index = match kind {
            ty::ARRAY_BUFFER => 33,
            ty::DATA_VIEW => 34,
            _ => 21 + u32::from(kind - ty::INT8_ARRAY),
        };
        Self::new(index, 0, kind, 0x40)
    }

    pub(super) fn proxy() -> Self {
        Self::new(20, 0, ty::PROXY_OBJECT, 0x1c)
    }

    pub(super) fn promise() -> Self {
        Self::new(32, 0, ty::JS_PROMISE, 0x40)
    }

    pub(super) fn regexp() -> Self {
        Self::new(19, 0, ty::REG_EXP_OBJECT, 0x40)
    }

    pub(super) fn enumerator() -> Self {
        Self::new(18, 0, ty::CELL, 0)
    }
    pub(super) fn exception() -> Self {
        Self::new(39, 0, ty::CELL, 0)
    }
    pub(super) fn getter_setter() -> Self {
        Self::new(17, 0, ty::GETTER_SETTER, 0)
    }
    pub(super) fn symbol() -> Self {
        Self::new(16, 0, ty::SYMBOL, 0)
    }
    pub(super) fn string() -> Self {
        Self::new(1, 0, ty::STRING, 8)
    }
    pub(super) fn bigint(negative: bool) -> Self {
        Self::new(40, 0, ty::HEAP_BIG_INT, 8 | (u8::from(negative) << 7))
    }
    pub(super) fn guard_indexed_writes(&mut self, enable: bool) {
        self.indexing = (self.indexing & !0x10) | (u8::from(enable) << 4);
    }

    pub(super) fn guard_inherited_reads(&mut self) {
        // IsPristine lets generated stubs skip prototype lookup for holes.
        self.flags &= !0x40;
    }

    pub(super) fn array() -> Self {
        Self::new(2, 9, ty::ARRAY, 0x48)
    }
    pub(super) fn collection(map: bool) -> Self {
        if map {
            Self::new(12, 0, ty::JS_MAP, 0x40)
        } else {
            Self::new(13, 0, ty::JS_SET, 0x40)
        }
    }
    pub(super) fn compact_table() -> Self {
        Self::new(15, 0, ty::CELL, 0)
    }
    pub(super) fn array_int32() -> Self {
        Self::new(7, 5, ty::ARRAY, 0x48)
    }
    pub(super) fn array_double() -> Self {
        Self::new(8, 7, ty::ARRAY, 0x48)
    }
    pub(super) fn environment(shape: u32) -> Self {
        Self::new(
            10,
            shape as u8,
            ty::COMPILED_ENVIRONMENT,
            (shape >> 8) as u8 & 0x7f,
        )
    }
    pub(super) fn compiled(index: u32) -> Self {
        Self::new(index, 0, ty::COMPILED_OBJECT, 0x40)
    }
    pub(super) fn closure() -> Self {
        Self::new(3, 0, ty::SLIM_CLOSURE, 14)
    }
    pub(super) fn full_closure() -> Self {
        Self::new(4, 0, ty::COMPILED_CLOSURE, 14)
    }
    pub(super) fn object(index: u32) -> Self {
        Self::new(index, 0, ty::FINAL_OBJECT, 0)
    }
    pub(super) fn host(index: u32) -> Self {
        Self::new(index, 0, ty::OBJECT, 0x40)
    }
    pub(super) fn bound_function(index: u32) -> Self {
        Self::new(index, 0, ty::JS_FUNCTION, 14)
    }
    pub(super) fn method() -> Self {
        Self::new(HOST_FUNCTION, 0, ty::JS_FUNCTION, 14)
    }
    pub(super) fn native_executable() -> Self {
        Self::new(0, 0, ty::NATIVE_EXECUTABLE, 0)
    }
    pub(super) fn constructor() -> Self {
        Self::new(6, 0, ty::INTERNAL_FUNCTION, 14)
    }
    pub(super) fn builtin_constructor(name: &str) -> Self {
        match super::table::CONSTRUCTORS
            .iter()
            .position(|&(n, _)| n == name)
        {
            Some(i) => {
                let kind = match name {
                    "Boolean" | "Number" | "String" => ty::JS_FUNCTION,
                    _ => ty::INTERNAL_FUNCTION,
                };
                Self::new(FIRST_CONSTRUCTOR + i as u32, 0, kind, 14)
            }
            None if name == "Promise" => Self::method(),
            None => Self::constructor(),
        }
    }
    pub(super) fn class_token() -> Self {
        Self::new(9, 0x19, ty::JS_CELL_BUTTERFLY, 0)
    }
    pub(super) fn weak_set() -> Self {
        Self::new(14, 0, ty::JS_WEAK_SET, 0x40)
    }
    pub(super) fn weak_map() -> Self {
        Self::new(11, 0, ty::JS_WEAK_MAP, 0x40)
    }

    pub(super) fn bits(self) -> u64 {
        // SAFETY: the C layout consists of eight initialized bytes without padding.
        unsafe { std::mem::transmute(self) }
    }
}

#[derive(Clone)]
pub(super) struct Extension {
    pub(super) words: Words,
    pub(super) slot: u32,
    pub(super) masks: [u64; 3],
}

impl Extension {
    fn encoded(&self) -> u64 {
        let address = self.words.address();
        if self.slot >> 24 == 1 {
            address
        } else {
            (address - super::cage::base() - (8 << 20)) >> 3
        }
    }

    fn edges(&self) -> impl Iterator<Item = u64> + '_ {
        let mut bits = self.words[0];
        let mut index = 0;
        std::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let bit = bits.isolate_lowest_one();
            bits &= !bit;
            index += 1;
            let v = self.words[index];
            let mut cells = [0; 2];
            if self.masks[0] & bit != 0 {
                cells[0] = v;
            } else {
                for (i, value) in cells.iter_mut().enumerate() {
                    let compressed = (v >> (i * 32)) as u32;
                    if self.masks[i + 1] & bit != 0 && compressed >= 1 << 21 {
                        *value = super::cage::base() + (u64::from(compressed) << 3);
                    }
                }
            }
            Some(cells)
        })
        .flatten()
        .filter(|v| *v != 0)
    }
}

pub(crate) struct Words {
    storage: super::cage::Block,
    len: usize,
    narrow: Box<[u32]>,
    pub(super) extension: Option<Box<Extension>>,
}

impl Clone for Words {
    fn clone(&self) -> Self {
        let mut copy = Self::with_capacity(self.len, self.storage.capacity() / 8);
        copy.copy_from_slice(self);
        copy.narrow = self.narrow.clone();
        if let Some(e) = &self.extension {
            copy.attach(e.clone());
        }
        copy
    }
}

impl Words {
    pub(super) fn global_object(header: u64) -> Self {
        const FIRST_WATCHPOINT: usize = 0xb50 / 8;
        const VIEW_TYPES: usize = (ty::DATA_VIEW - ty::INT8_ARRAY + 1) as usize;
        const WATCHPOINT_COUNT: usize = 40 + 2 * VIEW_TYPES;
        const INVALIDATED: u64 = (2 << 1) | 1;
        let mut words = Self::new(0x4000 / 8);
        words[0] = header;
        // Sloppy ToThis loads JSGlobalObject::globalThis directly from the ABI prefix.
        words[0x70 / 8] = words.address();
        // A zero InlineWatchpointSet is a null pointer. Force the checked slow paths.
        words[FIRST_WATCHPOINT..FIRST_WATCHPOINT + WATCHPOINT_COUNT].fill(INVALIDATED);
        // The global's ABI prefix contains no inline JS property slots for the collector.
        words.len = 2;
        words
    }

    pub(super) fn new(len: usize) -> Self {
        Self::with_capacity(len, len)
    }
    pub(super) fn with_capacity(len: usize, capacity: usize) -> Self {
        Self {
            storage: super::cage::Block::zeroed(len.max(capacity).checked_mul(8).unwrap()),
            narrow: Box::default(),
            extension: None,
            len,
        }
    }
    pub(super) fn attach(&mut self, extension: Box<Extension>) {
        let slot = extension.slot;
        let offset = (slot & 0xff_ffff) as usize;
        let value = extension.encoded();
        let mask = if slot >> 24 == 1 {
            u64::MAX
        } else {
            u64::from(u32::MAX)
        };
        let shift = (offset % 8) * 8;
        self[offset / 8] = (self[offset / 8] & !(mask << shift)) | (value << shift);
        self.extension = Some(extension);
    }

    pub(super) fn narrow_fields(&mut self, offsets: Vec<u32>) {
        self.narrow = offsets.into_boxed_slice();
    }

    pub(crate) fn narrow_edges(&self) -> impl Iterator<Item = u64> + '_ {
        self.narrow
            .iter()
            .filter_map(|&offset| {
                let word = self.get(offset as usize / 8)?;
                let raw = (word >> ((offset & 4) * 8)) as u32;
                (raw >= 1 << 21).then(|| super::cage::base() + (u64::from(raw) << 3))
            })
            .chain(self.extension.iter().flat_map(|e| e.edges()))
    }

    pub(super) fn append(&mut self, value: u64) -> Result<(), String> {
        let index = self.len;
        if index == self.storage.capacity() / 8 {
            return Err("The AOT object's inline storage is full.".into());
        }
        self.len += 1;
        self[index] = value;
        Ok(())
    }
    pub(super) fn address(&self) -> u64 {
        self.storage.ptr() as u64
    }
    pub(super) fn publish(&mut self) -> u64 {
        self.storage.ptr() as u64
    }
    pub(super) fn bytes(&self) -> usize {
        self.storage.capacity()
            + size_of_val(&*self.narrow)
            + self.extension.as_ref().map_or(0, |e| e.words.bytes())
    }
}

impl Deref for Words {
    type Target = [u64];
    fn deref(&self) -> &[u64] {
        // SAFETY: the block is 16-byte aligned and holds len initialized words.
        unsafe { std::slice::from_raw_parts(self.storage.ptr().cast(), self.len) }
    }
}
impl DerefMut for Words {
    fn deref_mut(&mut self) -> &mut [u64] {
        // SAFETY: exclusive access covers all initialized words.
        unsafe { std::slice::from_raw_parts_mut(self.storage.ptr().cast(), self.len) }
    }
}

pub(crate) enum NativeCell {
    StringBuilder(Box<super::entry::StringBuilder>),
    Collection(Words),
    CompactTable(Words, usize),
    WeakCollection(super::weak::WeakCollection),
    String(FlatString),
    BigInt(Words),
    Boxed(Words),
    ClassToken(Words),
    Symbol(Words),
    Array(Array),
    Object(Words),
    Host(Words, V),
    Method(Words, V),
    Bound(Words),
    Closure(Closure),
}

impl NativeCell {
    pub(super) fn is_object(&self) -> bool {
        !matches!(self, Self::String(_) | Self::Symbol(_) | Self::BigInt(_))
    }

    pub(crate) fn callable(&self) -> bool {
        match self {
            Self::Method(..) | Self::Closure(_) | Self::Bound(_) => true,
            Self::Object(o) if Header::kind(o[0]) == ty::PROXY_OBJECT => o[0] & (2 << 48) != 0,
            _ => false,
        }
    }

    pub(crate) fn array_with_length(len: usize) -> Result<Self, String> {
        Array::holes(super::array::Kind::Boxed, len, len | 1).map(Self::Array)
    }

    pub(crate) fn is_empty_string(&self) -> bool {
        matches!(self, Self::String(s) if s.len() == 0)
    }

    pub(crate) fn string(text: &str) -> Self {
        Self::String(FlatString::new(Header::string(), text))
    }
    pub(crate) fn string16(units: &[u16]) -> Self {
        Self::String(FlatString::from_utf16(
            Header::string(),
            units.iter().copied(),
        ))
    }
    pub(crate) fn publish(&mut self) -> u64 {
        match self {
            Self::StringBuilder(b) => b.publish(),
            Self::WeakCollection(m) => m.publish(),
            Self::Object(o) | Self::Symbol(o) | Self::Collection(o) | Self::CompactTable(o, _) => {
                o.publish()
            }
            Self::Closure(c) => c.publish(),
            _ => self.address(),
        }
    }
    pub(crate) fn address(&self) -> u64 {
        match self {
            Self::StringBuilder(b) => b.address(),
            Self::WeakCollection(m) => m.address(),
            Self::String(s) => s.address(),
            Self::Collection(o) | Self::CompactTable(o, _) => o.address(),
            Self::Array(a) => a.address(),
            Self::Boxed(o)
            | Self::BigInt(o)
            | Self::Symbol(o)
            | Self::ClassToken(o)
            | Self::Object(o)
            | Self::Host(o, _)
            | Self::Method(o, _)
            | Self::Bound(o) => o.address(),
            Self::Closure(c) => c.address(),
        }
    }

    pub(crate) fn references(&self) -> &[u64] {
        match self {
            Self::StringBuilder(_)
            | Self::String(_)
            | Self::BigInt(_)
            | Self::ClassToken(_)
            | Self::WeakCollection(_) => &[],
            Self::Symbol(o) => &o[2..4],
            Self::Array(a) => a.values(),
            Self::Collection(o) => &o[2..3],
            Self::CompactTable(o, start) => &o[*start..],
            Self::Object(o) if o[0] == Header::exception().bits() => &o[1..2],
            Self::Object(o)
                if matches!(
                    Header::kind(o[0]),
                    ty::GETTER_SETTER | ty::COMPILED_ENVIRONMENT
                ) =>
            {
                &o[1..]
            }
            Self::Object(o) | Self::Boxed(o) | Self::Host(o, _) => &o[2..],
            Self::Method(..) => &[],
            Self::Bound(o) => &o[4..],
            Self::Closure(c) => c.references(),
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        match self {
            Self::StringBuilder(b) => size_of_val(&**b) + b.bytes(),
            Self::WeakCollection(m) => m.bytes(),
            Self::String(s) => s.bytes(),
            Self::Collection(o) | Self::CompactTable(o, _) => o.bytes(),
            Self::Array(a) => a.bytes(),
            Self::Boxed(o)
            | Self::BigInt(o)
            | Self::Symbol(o)
            | Self::ClassToken(o)
            | Self::Object(o)
            | Self::Host(o, _)
            | Self::Method(o, _)
            | Self::Bound(o) => o.bytes(),
            Self::Closure(c) => c.bytes(),
        }
    }
}

/// A boxed JS value. Copies held by the embedder keep a cell alive across collections.
#[derive(Clone, Debug)]
pub struct Value {
    pub(crate) bits: u64,
    root: Option<Rc<()>>,
}

impl Value {
    pub const UNDEFINED: Self = Self::immediate(UNDEF);
    pub const NULL: Self = Self::immediate(NULL);

    const fn immediate(bits: u64) -> Self {
        Self { bits, root: None }
    }
    pub fn number(n: f64) -> Self {
        Self::immediate(enc_f64(if n.is_nan() { f64::NAN } else { n }))
    }
    pub fn boolean(b: bool) -> Self {
        Self::immediate(enc_bool(b))
    }
    pub fn as_number(&self) -> Option<f64> {
        dec_f64(self.bits)
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self.bits {
            TRUE => Some(true),
            FALSE => Some(false),
            _ => None,
        }
    }
    pub fn is_undefined(&self) -> bool {
        self.bits == UNDEF
    }
    pub fn is_null(&self) -> bool {
        self.bits == NULL
    }
}

pub(super) struct PrivateField {
    pub(super) token: u64,
    pub(super) index: u32,
    pub(super) value: u64,
}

struct Registration {
    target: V,
    held: V,
    token: Option<V>,
}

pub(crate) struct Finalizer {
    callback: V,
    registered: Vec<Registration>,
    ready: Vec<(V, Option<V>)>,
    queued: bool,
}

impl Finalizer {
    pub(super) fn new(callback: V) -> Self {
        Self {
            callback,
            registered: Vec::new(),
            ready: Vec::new(),
            queued: false,
        }
    }

    pub(super) fn register(&mut self, target: V, held: V, token: Option<V>) -> usize {
        let before = self.registered.capacity();
        self.registered.push(Registration {
            target,
            held,
            token,
        });
        (self.registered.capacity() - before) * size_of::<Registration>()
    }

    pub(super) fn unregister(&mut self, token: V) -> bool {
        let before = self.registered.len() + self.ready.len();
        self.registered.retain(|entry| entry.token != Some(token));
        self.ready.retain(|(_, key)| *key != Some(token));
        self.registered.len() + self.ready.len() != before
    }

    fn trace(&self, todo: &mut Vec<V>) {
        todo.push(self.callback);
        todo.extend(self.registered.iter().map(|r| r.held));
        todo.extend(self.ready.iter().map(|r| r.0));
    }

    fn sweep(&mut self, live: &impl Fn(V) -> bool) -> bool {
        // Token handles can be reused after this sweep, including for entries awaiting delivery.
        for (_, token) in &mut self.ready {
            *token = token.filter(|&v| live(v));
        }
        self.registered.retain_mut(|r| {
            r.token = r.token.filter(|&v| live(v));
            if live(r.target) {
                return true;
            }
            self.ready.push((r.held, r.token));
            false
        });
        if self.ready.is_empty() || self.queued {
            return false;
        }
        self.queued = true;
        true
    }

    pub(crate) fn take_ready(&mut self) -> Option<(V, V, bool)> {
        let item = self.ready.pop();
        self.queued = !self.ready.is_empty();
        item.map(|(held, _)| (self.callback, held, self.queued))
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Integrity {
    #[default]
    Extensible,
    NonExtensible,
    Sealed,
    Frozen,
}

#[derive(Default)]
pub(crate) struct PropertyCursor {
    key: usize,
    member: u32,
}

#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) owner: *mut (),
    pub(crate) active: *mut (),
    pub(crate) empty_string: Option<Value>,
    pub(crate) host_strings: FxHashMap<V, u64>,
    handles: super::cage::Handles,
    poisoned: FxHashMap<u64, u32>,
    pub(crate) wrappers: FxHashMap<V, u64>,
    pub(crate) symbols: FxHashMap<u32, u64>,
    pub(super) raw_json: HashSet<u64>,
    pub(super) joining: Vec<u64>,
    pub(super) weak_refs: HashSet<u64>,
    pub(crate) finalizers: FxHashMap<u64, Finalizer>,
    pub(super) suspended: FxHashMap<u64, super::entry::suspend::Frame>,
    pub(super) formatters: FxHashMap<u64, super::entry::Formatter>,
    roots: FxHashMap<u64, Weak<()>>,
    static_roots: Vec<V>,
    pub(super) private: FxHashMap<u64, Vec<PrivateField>>,
    pub(super) prototypes: FxHashMap<u64, u64>,
    pub(super) members: FxHashMap<u64, Members>,
    pub(super) added_keys: FxHashMap<u64, Vec<u32>>,
    pub(super) descriptors: FxHashMap<u64, FxHashMap<u32, u8>>,
    pub(super) accessors: FxHashMap<u64, FxHashMap<u32, [u64; 2]>>,
    pub(super) integrity: FxHashMap<u64, Integrity>,
}

impl Registry {
    pub(crate) fn trim(&mut self) {
        fn trim_map<K: Eq + std::hash::Hash, T>(map: &mut FxHashMap<K, T>) {
            let reserve = map.len() + 1024;
            if map.capacity() > 2 * reserve {
                map.shrink_to(reserve);
            }
        }
        trim_map(&mut self.roots);
        trim_map(&mut self.wrappers);
        trim_map(&mut self.host_strings);
    }

    pub(crate) fn insert_unrooted(&mut self, bits: u64, handle: V) {
        if self.handles.insert(bits, handle) {
            self.roots.remove(&bits);
            self.poisoned.remove(&bits);
        }
    }
    pub(crate) fn insert(&mut self, bits: u64, handle: V) -> Value {
        let root = Rc::new(());
        self.insert_unrooted(bits, handle);
        self.roots.insert(bits, Rc::downgrade(&root));
        Value {
            bits,
            root: Some(root),
        }
    }
    #[inline]
    pub(crate) fn handle(&self, bits: u64) -> Option<V> {
        self.handles.get(bits)
    }
    #[inline]
    pub(crate) fn live_index(&self, bits: u64) -> Option<usize> {
        self.handles.live_index(bits)
    }

    pub(super) fn poison(&mut self, bits: u64, function: u32) {
        self.handles.poison(bits);
        self.poisoned.insert(bits, function);
    }

    pub(super) fn check_lifetime(&self, bits: u64) -> Result<(), String> {
        if let Some(function) = self.poisoned.get(&bits) {
            return Err(format!(
                "AOT lifetime check failed. An object allocated by function {function} was used after its lifetime ended."
            ));
        }
        Ok(())
    }
    pub(super) fn refresh_statics(
        &mut self,
        words: impl Iterator<Item = u64>,
    ) -> Result<(), String> {
        // The VM owns this snapshot until the next host boundary. Only exported Values need tokens.
        self.static_roots.clear();
        for bits in words {
            if let Some(handle) = self.handle(bits) {
                self.check_lifetime(bits)?;
                self.static_roots.push(handle);
            }
        }
        Ok(())
    }

    pub(crate) fn roots(&mut self, todo: &mut Vec<V>) {
        todo.extend_from_slice(&self.static_roots);
        self.roots.retain(|bits, token| {
            if token.strong_count() == 0 {
                return false;
            }
            todo.push(self.handles.get(*bits).unwrap());
            true
        });
    }
    pub(crate) fn trace(&self, edges: &[u64], todo: &mut Vec<V>) {
        todo.extend(
            edges
                .iter()
                .filter(|v| is_cell(**v))
                .filter_map(|&v| self.handle(v)),
        );
    }
    pub(crate) fn detach(&mut self, bits: u64) {
        self.handles.remove(bits);
        self.roots.remove(&bits);
        self.prototypes.remove(&bits);
    }
    pub(crate) fn retire(&mut self, bits: u64) {
        self.poisoned.remove(&bits);
        self.raw_json.remove(&bits);
        self.private.remove(&bits);
        self.members.remove(&bits);
        self.added_keys.remove(&bits);
        self.descriptors.remove(&bits);
        self.accessors.remove(&bits);
        self.integrity.remove(&bits);
        self.weak_refs.remove(&bits);
        self.finalizers.remove(&bits);
        self.suspended.remove(&bits);
        self.formatters.remove(&bits);
    }
    pub(crate) fn sweep_finalizers(&mut self, live: impl Fn(V) -> bool, mut queue: impl FnMut(V)) {
        for (&bits, registry) in &mut self.finalizers {
            let owner = self.handles.get(bits).unwrap();
            if live(owner) && registry.sweep(&live) {
                queue(owner);
            }
        }
    }
    pub(crate) fn trace_properties(&self, owner: u64, todo: &mut Vec<V>) {
        if let Some(registry) = self.finalizers.get(&owner) {
            registry.trace(todo);
        }
        if let Some(&prototype) = self.prototypes.get(&owner) {
            self.trace(&[prototype], todo);
        }
        if let Some(accessors) = self.accessors.get(&owner) {
            for pair in accessors.values() {
                self.trace(pair, todo);
            }
        }
        if let Some(fields) = self.private.get(&owner) {
            for field in fields {
                self.trace(&[field.token, field.value], todo);
            }
        }
    }
    pub(crate) fn trace_dynamic(
        &self,
        owner: u64,
        todo: &mut Vec<V>,
        mut pos: PropertyCursor,
        limit: usize,
    ) -> Option<PropertyCursor> {
        if let Some(keys) = self.added_keys.get(&owner) {
            let end = keys.len().min(pos.key.saturating_add(limit));
            todo.extend(
                keys[pos.key.min(end)..end]
                    .iter()
                    .filter_map(|k| self.symbols.get(k))
                    .filter_map(|&v| self.handle(v)),
            );
            pos.key = end;
            if end < keys.len() {
                return Some(pos);
            }
        }
        if let Some(members) = self.members.get(&owner) {
            debug_assert!(limit >= PROPERTY_BATCH);
            let mut range = members.resume(pos.member);
            todo.extend(
                range
                    .by_ref()
                    .take(limit)
                    .filter_map(|(_, &v)| self.handle(v)),
            );
            if let Some((&key, _)) = range.next() {
                pos.member = key;
                return Some(pos);
            }
        }
        None
    }
    pub(super) fn check(&self, value: &Value) -> Result<u64, String> {
        self.check_lifetime(value.bits)?;
        if let Some(token) = &value.root
            && !self
                .roots
                .get(&value.bits)
                .is_some_and(|w| w.as_ptr() == Rc::as_ptr(token))
        {
            return Err("The AOT value belongs to another instance.".into());
        }
        Ok(value.bits)
    }
    pub(super) fn root(&mut self, bits: u64) -> Result<Value, String> {
        if matches!(bits, TRUE | FALSE | NULL | UNDEF) || dec_f64(bits).is_some() {
            return Ok(Value::immediate(bits));
        }
        self.check_lifetime(bits)?;
        if self.handle(bits).is_none() {
            return Err("AOT returned an unknown cell or sentinel.".into());
        }
        let weak = self.roots.entry(bits).or_default();
        let root = weak.upgrade().unwrap_or_else(|| {
            let token = Rc::new(());
            *weak = Rc::downgrade(&token);
            token
        });
        Ok(Value {
            bits,
            root: Some(root),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::BASE;

    #[test]
    fn pending_cleanup_does_not_retain_or_reuse_dead_tokens() {
        let mut registry = Registry::default();
        let block = Words::new(2);
        let owner = registry.insert(block.address(), BASE);
        let mut cleanup = Finalizer::new(2);
        cleanup.register(10, 3, Some(11));
        cleanup.register(12, 4, Some(13));
        registry.finalizers.insert(owner.bits, cleanup);
        let mut roots = vec![];
        registry.trace_properties(owner.bits, &mut roots);
        assert_eq!(roots, [2, 3, 4]);
        let mut jobs = vec![];
        registry.sweep_finalizers(|v| matches!(v, BASE | 1..=4 | 11 | 12), |v| jobs.push(v));
        registry.sweep_finalizers(|v| v == BASE || v <= 4, |v| jobs.push(v));
        assert_eq!(jobs, [BASE]);
        let cleanup = registry.finalizers.get_mut(&owner.bits).unwrap();
        assert!(!cleanup.unregister(11));
        assert!(!cleanup.unregister(13));
        assert_eq!(cleanup.take_ready(), Some((2, 4, true)));
        assert_eq!(cleanup.take_ready(), Some((2, 3, false)));
        assert_eq!(cleanup.take_ready(), None);
        cleanup.register(14, 5, None);
        registry.sweep_finalizers(|_| false, |_| panic!("Dead registry scheduled a cleanup"));
    }

    #[test]
    fn headers_use_the_pinned_type_and_indexing_bytes() {
        assert_eq!(
            Header::array().bits().to_le_bytes(),
            [0, 1, 0, 0, 9, 48, 0x48 | 0x10, 1]
        );
        assert_eq!(
            Header::string().bits().to_le_bytes(),
            [128, 0, 0, 0, 0, 2, 8, 1]
        );
        assert_eq!(Header::object(FIRST_OBJECT).kind, 35);
        assert_eq!(Header::closure().kind, 98);
        assert_eq!(Header::full_closure().kind, 38);
    }
    #[test]
    fn image_temporaries_share_the_empty_string_and_gain_roots_on_export() {
        use crate::engine::{Image, Vm};
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let empty = vm.alloc_image_cell(NativeCell::string("")).unwrap();
        assert_eq!(empty, vm.alloc_native(NativeCell::string("")).unwrap().bits);
        let bits = vm.alloc_image_cell(NativeCell::string("exported")).unwrap();
        let value = vm.native_cells.root(bits).unwrap();
        vm.collect(true);
        assert!(vm.native_cell(bits).is_some());
        drop(value);
        vm.collect(true);
        assert!(vm.native_cell(bits).is_none());
        assert!(vm.native_cell(empty).is_some());
    }

    #[test]
    fn static_roots_follow_replacement_without_pinning_exported_values() {
        use crate::engine::{Image, Vm};
        let mut vm = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let first = vm.alloc_image_cell(NativeCell::string("first")).unwrap();
        vm.native_cells
            .refresh_statics([first, UNDEF, first].into_iter())
            .unwrap();
        assert!(!vm.native_cells.roots.contains_key(&first));
        vm.collect(true);
        assert!(vm.native_cell(first).is_some());
        let next = vm.alloc_image_cell(NativeCell::string("next")).unwrap();
        vm.native_cells.refresh_statics([next].into_iter()).unwrap();
        vm.collect(false);
        assert!(vm.native_cell(next).is_some());
        vm.collect(true);
        assert!(vm.native_cell(first).is_none());
        let exported = vm.native_cells.root(next).unwrap();
        vm.native_cells
            .refresh_statics([enc_f64(1.0)].into_iter())
            .unwrap();
        vm.collect(true);
        assert!(vm.native_cell(next).is_some());
        drop(exported);
        vm.collect(true);
        assert!(vm.native_cell(next).is_none());
    }

    #[test]
    fn image_temporaries_only_gain_roots_when_exported() {
        let mut registry = Registry::default();
        let block = Words::new(2);
        registry.insert_unrooted(block.address(), BASE);
        assert!(registry.roots.is_empty());
        assert_eq!(registry.live_index(block.address()), Some(0));
        let value = registry.root(block.address()).unwrap();
        let mut todo = vec![];
        registry.roots(&mut todo);
        assert_eq!(todo, [BASE]);
        drop(value);
        todo.clear();
        registry.roots(&mut todo);
        assert!(todo.is_empty());
    }

    #[test]
    fn reusing_an_address_does_not_revive_a_stale_root() {
        let mut registry = Registry::default();
        let block = Words::new(2);
        let value = registry.insert(block.address(), BASE);
        registry.poison(block.address(), 42);
        assert_eq!(registry.live_index(block.address()), None);
        assert!(registry.check(&value).unwrap_err().contains("function 42"));
        let other = registry.insert(block.address(), BASE + 1);
        assert_eq!(registry.live_index(block.address()), Some(1));
        assert!(registry.check(&value).is_err());
        assert_eq!(registry.check(&other), Ok(block.address()));
        assert!(registry.root(0).is_err());
        assert!(registry.root(32).is_err());
    }

    #[test]
    fn trimming_oversized_tables_preserves_handles_and_live_roots() {
        let mut registry = Registry::default();
        let block = Words::new(2);
        let value = registry.insert(block.address(), BASE);
        registry.roots.reserve(8192);
        registry.wrappers.reserve(128);
        let wrappers = registry.wrappers.capacity();
        registry.trim();
        assert!(registry.roots.capacity() < 8192);
        assert_eq!(registry.wrappers.capacity(), wrappers);
        assert_eq!(registry.check(&value), Ok(block.address()));
        let mut todo = vec![];
        registry.roots(&mut todo);
        assert_eq!(todo, [BASE]);
    }
}
