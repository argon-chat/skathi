use super::{
    operations::calls, Calls, Header, Image, Instance, Layout, NativeCell, OperationResult,
    RuntimeTable, Value, Vm, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use crate::aot::{cell::Words, string::FlatString, word};
use redjs::webapi::util::{dec_f64, FALSE, NULL, TRUE};

const SYMBOL: u32 = js::SYMBOL;
const PROTOTYPE: u32 = js::SYMBOL_PROTOTYPE;
const REGISTER: u32 = js::SYMBOL_FOR;
const KEY_FOR: u32 = js::SYMBOL_KEY_FOR;
const DYNAMIC: u32 = 0xc000_0000;
const NO_DESCRIPTION: u64 = 1 << 32;
const REGISTERED: u64 = 1 << 33;

// Order follows WellKnownSymbol. The IDs are from the pinned builtin table.
const WELL_KNOWN: [(u32, &str); 15] = [
    (js::SYMBOL_ASYNC_DISPOSE, "asyncDispose"),
    (js::SYMBOL_ASYNC_ITERATOR, "asyncIterator"),
    (js::SYMBOL_DISPOSE, "dispose"),
    (js::SYMBOL_HAS_INSTANCE, "hasInstance"),
    (js::SYMBOL_IS_CONCAT_SPREADABLE, "isConcatSpreadable"),
    (js::SYMBOL_ITERATOR, "iterator"),
    (js::SYMBOL_MATCH, "match"),
    (js::SYMBOL_MATCH_ALL, "matchAll"),
    (js::SYMBOL_REPLACE, "replace"),
    (js::SYMBOL_SEARCH, "search"),
    (js::SYMBOL_SPECIES, "species"),
    (js::SYMBOL_SPLIT, "split"),
    (js::SYMBOL_TO_PRIMITIVE, "toPrimitive"),
    (js::SYMBOL_TO_STRING_TAG, "toStringTag"),
    (js::SYMBOL_UNSCOPABLES, "unscopables"),
];

impl Image<'_> {
    pub(super) fn is_symbol(&self, id: u32) -> bool {
        id >= DYNAMIC
            || id < word(self.bytes, 564)
                && self
                    .section(14)
                    .and_then(|b| b.get(id as usize))
                    .is_some_and(|kind| matches!(kind & 7, 3 | 4 | 6))
    }

    fn symbol_label(&self, id: u32) -> Result<Option<Vec<u16>>, String> {
        let start = (word(self.bytes, 564) as usize).next_multiple_of(4);
        let rows = self
            .section(14)
            .unwrap()
            .get(start..)
            .ok_or("Invalid AOT symbol table.")?
            .as_chunks::<8>()
            .0;
        let Ok(at) = rows.binary_search_by_key(&id, |row| word(row, 0)) else {
            return Ok(None);
        };
        let Some(text) = word(&rows[at], 4).checked_sub(1) else {
            return Ok(None);
        };
        let (bytes, wide) = self
            .text_by_id(text)
            .ok_or("Invalid AOT symbol description.")?;
        Ok(Some(if wide {
            bytes
                .chunks_exact(2)
                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                .collect()
        } else {
            bytes.iter().copied().map(u16::from).collect()
        }))
    }
}

fn fresh(layout: &mut Layout) -> Result<u32, String> {
    let id = layout.next_symbol;
    layout.next_symbol = id.checked_add(1).ok_or("Too many AOT symbol keys.")?;
    Ok(id)
}

fn allocate(
    vm: &mut Vm,
    layout: &mut Layout,
    proto: u64,
    id: u32,
    label: Option<&[u16]>,
    registered: bool,
) -> Result<Value, String> {
    let units = label.unwrap_or_default();
    let rendered = FlatString::from_utf16(
        Header::string(),
        "Symbol("
            .encode_utf16()
            .chain(units.iter().copied())
            .chain(std::iter::once(41)),
    );
    // Symbol's three pointers precede a stable in-cell SymbolImpl and the image key.
    let mut words = Words::new(10);
    words[0] = Header::symbol().bits();
    words[1] = words.address() + 32;
    if let Some(label) = label {
        let description = FlatString::from_utf16(Header::string(), label.iter().copied());
        let (data, latin1) = description.characters();
        words[2] = vm.alloc_native(NativeCell::String(description))?.bits;
        words[5] = data;
        words[6] = 0x28 | (u64::from(latin1) << 2);
    } else {
        // The inline description reader takes its slow path only for a null cache.
        words[5] = b"".as_ptr() as u64;
        words[6] = 0x2c;
    }
    words[3] = vm.alloc_native(NativeCell::String(rendered))?.bits;
    words[4] = 1 | (units.len() as u64) << 32;
    let flags =
        (u64::from(label.is_none()) * NO_DESCRIPTION) | (u64::from(registered) * REGISTERED);
    let hash = if id >= DYNAMIC {
        id.wrapping_add(1)
    } else {
        id
    };
    words[8] = u64::from(hash << 8) | flags;
    words[9] = id.into();
    let uid = words[1];
    let value = vm.alloc_native(NativeCell::Symbol(words))?;
    vm.native_cells.prototypes.insert(value.bits, proto);
    vm.native_cells.symbols.insert(id, value.bits);
    if id < DYNAMIC {
        let entry = layout
            .symbol_entries
            .get_mut(id as usize)
            .ok_or("Invalid AOT symbol key.")?;
        *entry = [u64::from(id), uid];
    }
    Ok(value)
}

struct Symbol;
#[skathi_macros::aot_class(Symbol)]
impl Symbol {
    #[call]
    #[dispatch]
    fn invoke(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let receiver = super::boxed::primitive(c, receiver);
        c.symbol_call(id, receiver, args.first().copied().unwrap_or(UNDEF))
    }

    #[getter]
    fn description(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        match c.vm.native_cell(super::boxed::primitive(c, receiver)) {
            Some(NativeCell::Symbol(o)) if o[8] & NO_DESCRIPTION != 0 => Ok(UNDEF),
            Some(NativeCell::Symbol(o)) => Ok(o[2]),
            _ => Err("Expected a symbol receiver.".into()),
        }
    }
}

impl Instance<'_> {
    pub(super) fn bind_symbols(&mut self) -> Result<(), String> {
        let proto = self.bindings.intrinsics[&PROTOTYPE].clone();
        let tag = self.string("Symbol")?;
        self.bindings
            .intrinsics
            .insert(js::SYMBOL_PROTO_SYMBOL_TO_STRING_TAG, tag);
        let kinds = self
            .image
            .section(14)
            .and_then(|b| b.get(..word(self.image.bytes, 564) as usize))
            .ok_or("Invalid AOT identifier table.")?;
        let mut well_known = [None; WELL_KNOWN.len()];
        for (i, &kind) in kinds.iter().enumerate() {
            match kind & 7 {
                3 => {
                    *well_known
                        .get_mut((kind >> 3) as usize)
                        .ok_or("Unknown well-known AOT symbol.")? = Some(i as u32)
                }
                6 => {
                    let label = self
                        .image
                        .symbol_label(i as u32)?
                        .ok_or("A registered symbol requires a key.")?;
                    let value = allocate(
                        &mut self.vm,
                        &mut self.layout,
                        proto.bits,
                        i as u32,
                        Some(&label),
                        true,
                    )?;
                    self.layout.registered_symbols.insert(label, value);
                }
                _ => {}
            }
        }
        for ((id, name), number) in WELL_KNOWN.into_iter().zip(well_known) {
            let key = match number {
                Some(index) => index,
                None => fresh(&mut self.layout)?,
            };
            let label = format!("Symbol.{name}").encode_utf16().collect::<Vec<_>>();
            let value = allocate(
                &mut self.vm,
                &mut self.layout,
                proto.bits,
                key,
                Some(&label),
                false,
            )?;
            self.bindings.intrinsics.insert(id, value);
            self.member(SYMBOL, name, id)?;
            if id == js::SYMBOL_TO_STRING_TAG {
                self.iterator_symbol(
                    PROTOTYPE,
                    id,
                    js::SYMBOL_PROTO_SYMBOL_TO_STRING_TAG,
                    super::descriptors::CONFIGURABLE,
                )?;
            }
        }
        Ok(())
    }
}

impl Calls<'_> {
    pub(super) fn symbol(&mut self, id: u32) -> Result<Value, String> {
        if id >= DYNAMIC || !self.image.is_symbol(id) {
            return Err(format!("Unsupported AOT identifier {id}."));
        }
        let kind = self.image.section(14).unwrap()[id as usize];
        if kind & 7 == 3 {
            let (builtin, _) = WELL_KNOWN[(kind >> 3) as usize];
            return Ok(self.bindings.intrinsics[&builtin].clone());
        }
        let label = self.image.symbol_label(id)?;
        if kind & 7 == 6 {
            return self
                .layout
                .registered_symbols
                .get(label.as_deref().unwrap_or_default())
                .cloned()
                .ok_or_else(|| "Missing registered AOT symbol.".into());
        }
        allocate(
            self.vm,
            self.layout,
            self.bindings.intrinsics[&PROTOTYPE].bits,
            id,
            label.as_deref(),
            false,
        )
    }

    pub(super) fn primitive_units(&self, value: u64) -> Result<Vec<u16>, String> {
        if let Some(NativeCell::String(text)) = self.vm.native_cell(value) {
            return Ok((0..text.len() as usize)
                .map(|i| text.unit(i).unwrap())
                .collect());
        }
        let label = match value {
            TRUE => "true".to_owned(),
            FALSE => "false".to_owned(),
            NULL => "null".to_owned(),
            UNDEF => "undefined".to_owned(),
            _ if let Some(n) = super::bigint::get(self, value) => n.to_string(),
            _ if let Some(n) = dec_f64(value) => {
                if n == 0. {
                    "0".into()
                } else if n.is_infinite() {
                    if n > 0. {
                        "Infinity".into()
                    } else {
                        "-Infinity".into()
                    }
                } else if n.abs() >= 1e21 {
                    format!("{n:e}").replace('e', "e+")
                } else if n.abs() < 1e-6 {
                    format!("{n:e}")
                } else {
                    n.to_string()
                }
            }
            _ => return Err("Expected an AOT primitive convertible to a string.".into()),
        };
        Ok(label.encode_utf16().collect())
    }

    pub(super) fn symbol_call(&mut self, id: u32, receiver: u64, arg: u64) -> Result<u64, String> {
        match id {
            SYMBOL | REGISTER => {
                let registered = id == REGISTER;
                let label = if registered || arg != UNDEF {
                    let arg = super::numbers::primitive(self, arg, "string")?;
                    Some(self.primitive_units(arg)?)
                } else {
                    None
                };
                if registered
                    && let Some(name) = label.as_ref()
                    && let Some(value) = self.layout.registered_symbols.get(name)
                {
                    return Ok(value.bits);
                }
                let key = fresh(self.layout)?;
                let value = allocate(
                    self.vm,
                    self.layout,
                    self.bindings.intrinsics[&PROTOTYPE].bits,
                    key,
                    label.as_deref(),
                    registered,
                )?;
                let bits = value.bits;
                if registered && let Some(name) = label {
                    self.layout.registered_symbols.insert(name, value);
                }
                Ok(bits)
            }
            KEY_FOR => match self.vm.native_cell(arg) {
                Some(NativeCell::Symbol(o)) => {
                    Ok(if o[8] & REGISTERED != 0 { o[2] } else { UNDEF })
                }
                _ => Err("Symbol.keyFor requires a symbol.".into()),
            },
            js::SYMBOL_PROTO_TO_STRING
            | js::SYMBOL_PROTO_VALUE_OF
            | js::SYMBOL_PROTO_SYMBOL_TO_PRIMITIVE => match self.vm.native_cell(receiver) {
                Some(NativeCell::Symbol(o)) => Ok(if id == js::SYMBOL_PROTO_TO_STRING {
                    o[3]
                } else {
                    receiver
                }),
                _ => Err("Expected a symbol receiver.".into()),
            },
            _ => Err("Unsupported Symbol operation.".into()),
        }
    }
}

unsafe extern "sysv64" fn read<const TEXT: bool>(
    p: *const *const RuntimeTable,
    value: u64,
) -> OperationResult {
    // SAFETY: the stub holds the current frame and its receiver.
    let c = unsafe { calls(p) };
    let value = match c.vm.native_cell(value) {
        Some(NativeCell::Symbol(o)) if TEXT => o[3],
        Some(NativeCell::Symbol(o)) if o[8] & NO_DESCRIPTION != 0 => UNDEF,
        Some(NativeCell::Symbol(o)) => o[2],
        _ => c.fail("Expected an AOT symbol.".into()),
    };
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::SYMBOL_DESCRIPTION] = read::<false> as *const ();
    slots[op::SYMBOL_TO_STRING] = read::<true> as *const ();
}

#[cfg(test)]
mod tests {
    use crate::aot::abi::js;
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };
    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn module_symbols_have_identity_and_description() {
        let bytes = compile(
            r#"
            const a = Symbol("имя");
            const b = Symbol("имя");
            globalThis.first = a;
            globalThis.second = b;
            globalThis.alias = a;
            globalThis.description = a.description;
            globalThis.emptyDescription = Symbol("").description;
            globalThis.noDescription = Symbol().description;
            globalThis.rendered = Symbol.iterator.toString();
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this entry materializes constant symbols and reads their descriptions.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        assert_ne!(
            m.global("first").unwrap().bits,
            m.global("second").unwrap().bits
        );
        assert_eq!(
            m.global("alias").unwrap().bits,
            m.global("first").unwrap().bits
        );
        let description = m.global("description").unwrap();
        assert_eq!(m.text(&description).unwrap(), "имя");
        let empty = m.global("emptyDescription").unwrap();
        assert_eq!(m.text(&empty).unwrap(), "");
        assert!(m.global("noDescription").unwrap().is_undefined());
        let rendered = m.global("rendered").unwrap();
        assert_eq!(m.text(&rendered).unwrap(), "Symbol(Symbol.iterator)");
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn registered_and_builtin_symbols_share_identity_with_image_keys() {
        let bytes = compile(
            r#"
            globalThis.registered = Symbol.for("ключ");
            globalThis.iterator = Symbol.iterator;
            globalThis.local = (name: string) => Symbol(name);
            globalThis.lookup = (name: string) => Symbol.for(name);
            globalThis.keyOf = (value: symbol) => Symbol.keyFor(value);
            globalThis.readIterator = (obj: Record<symbol, number>) => obj[Symbol.iterator];
            globalThis.write = (obj: Record<symbol, number>, key: symbol, n: number) => {obj[key] = n;};
            globalThis.read = (obj: Record<symbol, number>, key: symbol) => obj[key];
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this synchronous module creates symbols and exposes boxed closures.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        let registered = m.global("registered").unwrap();
        let iterator = m.global("iterator").unwrap();
        assert_eq!(
            m.bindings.intrinsics[&js::SYMBOL_ITERATOR].bits,
            iterator.bits
        );
        let local = m.global("local").unwrap();
        let lookup = m.global("lookup").unwrap();
        let key_of = m.global("keyOf").unwrap();
        let read = m.global("read").unwrap();
        let read_iterator = m.global("readIterator").unwrap();
        let write = m.global("write").unwrap();
        let object = m.object(&[]).unwrap();
        let key = m.string("ключ").unwrap();
        // SAFETY: the module's boxed entry points use only string and symbol builtins
        // and computed properties of an ordinary rooted object.
        unsafe {
            let first = m.call(&local, std::slice::from_ref(&key)).unwrap();
            let second = m.call(&local, std::slice::from_ref(&key)).unwrap();
            assert_ne!(first.bits, second.bits);
            assert_ne!(first.bits, registered.bits);
            let other = m.string("uncached").unwrap();
            let bits = m.call(&lookup, std::slice::from_ref(&other)).unwrap().bits;
            m.collect(true);
            assert_eq!(m.call(&lookup, &[other]).unwrap().bits, bits);
            assert_eq!(m.call(&lookup, &[key]).unwrap().bits, registered.bits);
            let result = m.call(&key_of, std::slice::from_ref(&registered)).unwrap();
            assert_eq!(m.text(&result).unwrap(), "ключ");
            assert!(m
                .call(&key_of, std::slice::from_ref(&first))
                .unwrap()
                .is_undefined());
            let keys = [first, second, registered, iterator];
            for (i, key) in keys.iter().enumerate() {
                m.call(
                    &write,
                    &[
                        object.clone(),
                        key.clone(),
                        crate::aot::Value::number(i as f64),
                    ],
                )
                .unwrap();
            }
            m.collect(true);
            for (i, key) in keys.into_iter().enumerate() {
                assert_eq!(
                    m.call(&read, &[object.clone(), key]).unwrap().as_number(),
                    Some(i as f64)
                );
            }
            assert_eq!(
                m.call(&read_iterator, &[object]).unwrap().as_number(),
                Some(3.)
            );
        }
    }
}
