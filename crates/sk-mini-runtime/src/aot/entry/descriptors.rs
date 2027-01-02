use super::{
    enumeration, numbers, objects, operations::calls, Calls, Header, NativeCell, OperationResult,
    RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::{
    abi::{js, method_kind, op, ty},
    cell::Integrity,
};
use redjs::webapi::util::{enc_bool, NULL};

pub(super) const WRITABLE: u8 = 1;
pub(super) const ENUMERABLE: u8 = 2;
pub(super) const CONFIGURABLE: u8 = 4;
const DEFAULT: u8 = WRITABLE | ENUMERABLE | CONFIGURABLE;
// RegExpObject::m_regExpAndFlags carries lastIndex writability for inline stores.
const LAST_INDEX_READ_ONLY: u64 = 1;
const FLAGS: [(&str, u8); 3] = [
    ("writable", WRITABLE),
    ("enumerable", ENUMERABLE),
    ("configurable", CONFIGURABLE),
];

fn field_attributes(c: &Calls<'_>, cell: Option<&NativeCell>, key: u32) -> Option<u8> {
    let NativeCell::Object(o) = cell? else {
        return None;
    };
    if Header::kind(o[0]) != ty::COMPILED_OBJECT {
        return None;
    }
    let field = objects::field_row(c, o, key).ok()??;
    // The image stores ReadOnly, DontEnum and DontDelete in FieldData::flags bits 11..13.
    Some(!(field[5] >> 3) & DEFAULT)
}

fn level(c: &Calls<'_>, base: u64) -> Integrity {
    c.vm.native_cells
        .integrity
        .get(&base)
        .copied()
        .unwrap_or_default()
}

pub(super) fn extensible(c: &Calls<'_>, base: u64) -> bool {
    numbers::is_object(c, base) && level(c, base) == Integrity::Extensible
}

pub(super) fn frozen(c: &Calls<'_>, base: u64) -> bool {
    level(c, base) == Integrity::Frozen
}

fn attributes(c: &Calls<'_>, base: u64, key: u32) -> u8 {
    attributes_from(c, base, key, c.vm.native_cell(base))
}

fn attributes_from(c: &Calls<'_>, base: u64, key: u32, cell: Option<&NativeCell>) -> u8 {
    if let Some(NativeCell::Boxed(o)) = cell
        && let Some((_, attrs)) = super::boxed::own(c, o, key)
    {
        return attrs;
    }
    let registry = &c.vm.native_cells;
    let attrs = if let Some(NativeCell::Array(a)) = cell
        && let Some(i) = objects::index(c, key)
    {
        a.attributes(i).map_or(DEFAULT, |attrs| {
            (u8::from(attrs.writable) * WRITABLE)
                | (u8::from(attrs.enumerable) * ENUMERABLE)
                | (u8::from(attrs.configurable) * CONFIGURABLE)
        })
    } else if let Some(NativeCell::Array(a)) = cell
        && c.layout.name_ref(&c.image, key).as_deref() == Some("length")
    {
        u8::from(a.length_writable()) * WRITABLE
    } else {
        registry
            .descriptors
            .get(&base)
            .and_then(|d| d.get(&key))
            .copied()
            .or_else(|| field_attributes(c, cell, key))
            .unwrap_or(DEFAULT)
    };
    match level(c, base) {
        Integrity::Frozen => attrs & ENUMERABLE,
        Integrity::Sealed => attrs & !CONFIGURABLE,
        _ => attrs,
    }
}

pub(super) fn configurable(c: &Calls<'_>, base: u64, key: u32) -> bool {
    attributes(c, base, key) & CONFIGURABLE != 0
}

pub(super) fn is_enumerable(c: &Calls<'_>, base: u64, key: u32) -> bool {
    attributes(c, base, key) & ENUMERABLE != 0
}

pub(super) fn accessor(c: &Calls<'_>, base: u64, key: u32) -> Option<[u64; 2]> {
    registered_accessor(c, base, key)
        .or_else(|| accessor_pair(c, objects::own(c, base, key).ok()??))
}

pub(super) fn accessor_for(c: &Calls<'_>, base: u64, key: u32, value: u64) -> Option<[u64; 2]> {
    registered_accessor(c, base, key).or_else(|| accessor_pair(c, value))
}

fn registered_accessor(c: &Calls<'_>, base: u64, key: u32) -> Option<[u64; 2]> {
    c.vm.native_cells.accessors.get(&base)?.get(&key).copied()
}

pub(super) fn writable_data(
    c: &Calls<'_>,
    base: u64,
    key: u32,
    cell: Option<&NativeCell>,
    value: u64,
) -> bool {
    accessor_for(c, base, key, value).is_none()
        && attributes_from(c, base, key, cell) & WRITABLE != 0
}

fn accessor_pair(c: &Calls<'_>, value: u64) -> Option<[u64; 2]> {
    match c.vm.native_cell(value) {
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::GETTER_SETTER => {
            Some([o[1], o[2]].map(|v| if v == 0 { UNDEF } else { v }))
        }
        _ => None,
    }
}

pub(super) enum Write {
    Store,
    Ignore,
    Proxy,
    Blocked,
    Setter(u64),
}

pub(super) enum WriteTarget {
    Trap(super::proxy::Proxy),
    Property { owner: u64, value: u64 },
    Element { owner: u64, in_bounds: bool },
    Namespace,
    Missing,
}

pub(super) fn write_target(c: &Calls<'_>, mut base: u64, key: u32) -> Result<WriteTarget, String> {
    for _ in 0..256 {
        let cell = c.vm.native_cell(base);
        if let Some(proxy) = cell.and_then(super::proxy::from_cell) {
            return Ok(WriteTarget::Trap(proxy));
        }
        if c.is_namespace(base) {
            return Ok(WriteTarget::Namespace);
        }
        if let Some(in_bounds) = typed_bounds(c, cell, key) {
            return Ok(WriteTarget::Element {
                owner: base,
                in_bounds,
            });
        }
        if let Some(value) = objects::own_from(c, base, key, cell)? {
            return Ok(WriteTarget::Property { owner: base, value });
        }
        base = objects::target_parent(c, base, cell);
        if base == NULL {
            return Ok(WriteTarget::Missing);
        }
    }
    Err("AOT prototype chain is cyclic or too long.".into())
}

pub(super) fn write_mode(c: &Calls<'_>, base: u64, key: u32) -> Result<Write, String> {
    write_target(c, base, key)?.mode(c, key, base)
}

impl WriteTarget {
    pub(super) fn mode(self, c: &Calls<'_>, key: u32, receiver: u64) -> Result<Write, String> {
        match self {
            Self::Trap(_) => {
                return Err("Proxy property lookup requires a checked descriptor operation.".into())
            }
            Self::Namespace => return Ok(Write::Blocked),
            Self::Element { owner, in_bounds } => {
                // A direct write coerces the value even when the index is invalid.
                if owner == receiver {
                    return Ok(Write::Store);
                }
                if !in_bounds {
                    return Ok(Write::Ignore);
                }
            }
            Self::Property { owner, value } => {
                if let Some([_, setter]) = accessor_for(c, owner, key, value) {
                    return Ok(if setter == UNDEF {
                        Write::Blocked
                    } else {
                        Write::Setter(setter)
                    });
                }
                if attributes(c, owner, key) & WRITABLE == 0 {
                    return Ok(Write::Blocked);
                }
                if owner == receiver {
                    return Ok(Write::Store);
                }
            }
            Self::Missing => {}
        }
        receiver_store(c, receiver, key)
    }
}

fn receiver_store(c: &Calls<'_>, receiver: u64, key: u32) -> Result<Write, String> {
    let cell = c.vm.native_cell(receiver);
    if cell.and_then(super::proxy::from_cell).is_some() {
        return Ok(Write::Proxy);
    }
    let allowed = if !cell.is_some_and(NativeCell::is_object) || c.is_namespace(receiver) {
        false
    } else if let Some(in_bounds) = typed_bounds(c, cell, key) {
        in_bounds
    } else if let Some(value) = objects::own_from(c, receiver, key, cell)? {
        writable_data(c, receiver, key, cell, value)
    } else {
        level(c, receiver) == Integrity::Extensible
    };
    Ok(if allowed {
        Write::Store
    } else {
        Write::Blocked
    })
}

pub(super) fn define_on_receiver(
    c: &mut Calls<'_>,
    receiver: u64,
    key: u32,
    value: u64,
) -> Result<bool, String> {
    let mask = match own(c, receiver, key)? {
        Some(desc) if desc.pair.is_some() || desc.attrs & WRITABLE == 0 => return Ok(false),
        Some(_) => 0,
        None => DEFAULT,
    };
    Description {
        value: Some(value),
        mask,
        attrs: mask,
        ..Default::default()
    }
    .apply(c, receiver, key, true)
    .map(|ok| ok == enc_bool(true))
}

pub(super) fn property_key(c: &mut Calls<'_>, value: u64) -> Result<u32, String> {
    let value = numbers::primitive(c, value, "string")?;
    primitive_key(c, value)
}

pub(super) fn primitive_key(c: &mut Calls<'_>, value: u64) -> Result<u32, String> {
    match c.vm.native_cell(value) {
        Some(NativeCell::Symbol(o)) => return Ok(o[9] as u32),
        Some(NativeCell::String(s)) if let Some(name) = s.ascii() => {
            return c.layout.intern(&c.image, name);
        }
        _ => {}
    }
    let units = c.primitive_units(value)?;
    c.layout.intern_units(&c.image, &units)
}

#[derive(Default)]
pub(super) struct Description {
    value: Option<u64>,
    getter: Option<u64>,
    setter: Option<u64>,
    mask: u8,
    attrs: u8,
}

impl Description {
    fn complete(value: u64, attrs: u8, pair: Option<[u64; 2]>) -> Self {
        let mask = if pair.is_some() {
            ENUMERABLE | CONFIGURABLE
        } else {
            DEFAULT
        };
        Self {
            value: pair.is_none().then_some(value),
            getter: pair.map(|p| p[0]),
            setter: pair.map(|p| p[1]),
            mask,
            attrs: attrs & mask,
        }
    }

    fn flag(&mut self, bit: u8, value: bool) {
        self.mask |= bit;
        if value {
            self.attrs |= bit;
        }
    }

    pub(super) fn define(self, c: &mut Calls<'_>, base: u64, key: u32) -> Result<u64, String> {
        self.apply(c, base, key, false)
    }

    fn is_accessor(&self) -> bool {
        self.getter.is_some() || self.setter.is_some()
    }

    fn is_data(&self) -> bool {
        self.value.is_some() || self.mask & WRITABLE != 0
    }

    fn validate(&self, c: &Calls<'_>) -> Result<(), String> {
        if self.is_data() && self.is_accessor() {
            return Err("A property descriptor cannot contain both a value or writable flag and an accessor.".into());
        }
        if [self.getter, self.setter]
            .into_iter()
            .flatten()
            .any(|v| v != UNDEF && !c.callable(v))
        {
            return Err("A property getter or setter must be a function or undefined.".into());
        }
        Ok(())
    }

    pub(super) fn to_object(&self, c: &mut Calls<'_>) -> Result<u64, String> {
        let mut keys = vec![];
        let mut values = vec![];
        for (name, value) in [
            ("value", self.value),
            ("get", self.getter),
            ("set", self.setter),
        ] {
            if let Some(value) = value {
                keys.push(c.layout.intern(&c.image, name)?);
                values.push(value);
            }
        }
        for (name, bit) in FLAGS {
            if self.mask & bit != 0 {
                keys.push(c.layout.intern(&c.image, name)?);
                values.push(enc_bool(self.attrs & bit != 0));
            }
        }
        let object = c.layout.object(None, keys, &values)?;
        Ok(c.vm.alloc_native(NativeCell::Object(object))?.bits)
    }

    pub(super) fn valid_proxy_definition(
        &self,
        c: &Calls<'_>,
        old: Option<Own>,
        extensible: bool,
    ) -> bool {
        let locking = self.mask & CONFIGURABLE != 0 && self.attrs & CONFIGURABLE == 0;
        let Some(old) = old else {
            return extensible && !locking;
        };
        if old.attrs & CONFIGURABLE != 0 {
            return !locking;
        }
        if (self.attrs ^ old.attrs) & self.mask & (ENUMERABLE | CONFIGURABLE) != 0 {
            return false;
        }
        if let Some([get, set]) = old.pair {
            return !self.is_data()
                && self.getter.is_none_or(|v| v == get)
                && self.setter.is_none_or(|v| v == set);
        }
        !self.is_accessor()
            && (self.attrs ^ old.attrs) & self.mask & WRITABLE == 0
            && (old.attrs & WRITABLE != 0 || self.value.is_none_or(|v| c.equal(old.value, v, true)))
    }

    fn apply(
        self,
        c: &mut Calls<'_>,
        mut base: u64,
        key: u32,
        reflect: bool,
    ) -> Result<u64, String> {
        self.validate(c)?;
        let success = if reflect { enc_bool(true) } else { base };
        while let Some(proxy) = super::proxy::of(c, base) {
            if let Some(ok) = proxy.define(c, key, &self)? {
                return if ok {
                    Ok(success)
                } else if reflect {
                    Ok(enc_bool(false))
                } else {
                    Err("Proxy defineProperty trap rejected the definition.".into())
                };
            }
            base = proxy.target;
        }
        if let Some(handle) = super::typed::view(c, base)
            && let Some(index) = typed_index(c, key)
        {
            if self.is_accessor()
                || self.mask & !self.attrs != 0
                || index >= c.vm.typed_len(handle).unwrap_or_default()
            {
                return if reflect {
                    Ok(enc_bool(false))
                } else {
                    Err("Cannot define this typed array element.".into())
                };
            }
            if let Some(value) = self.value {
                super::typed::write(c, handle, index, value)?;
            }
            return Ok(success);
        }
        let old = objects::resolved_own(c, base, key)?;
        let previous = old.and_then(|value| accessor_for(c, base, key, value));
        let pair = if self.is_accessor() || previous.is_some() && !self.is_data() {
            let [get, set] = previous.unwrap_or([UNDEF; 2]);
            Some([self.getter.unwrap_or(get), self.setter.unwrap_or(set)])
        } else {
            None
        };
        let before = if old.is_some() {
            attributes(c, base, key)
        } else {
            0
        };
        let mut after = (before & !self.mask) | self.attrs;
        if pair.is_some() {
            after &= !WRITABLE;
        }
        let value = if pair.is_some() {
            UNDEF
        } else {
            self.value
                .or_else(|| old.filter(|_| previous.is_none()))
                .unwrap_or(UNDEF)
        };
        if let Some(prev) = old {
            if (c.is_namespace(base) && (before != after || !c.equal(prev, value, true)))
                || before & CONFIGURABLE == 0
                    && (previous != pair
                        || (before ^ after) & (ENUMERABLE | CONFIGURABLE) != 0
                        || pair.is_none()
                            && before & WRITABLE == 0
                            && (after & WRITABLE != 0 || !c.equal(prev, value, true)))
            {
                if reflect {
                    return Ok(enc_bool(false));
                }
                let name = c
                    .layout
                    .name(&c.image, key)
                    .unwrap_or_else(|| format!("Symbol({key})"));
                let owner = match c.vm.native_cell(base) {
                    _ if base == c.globals.object.bits => "globalThis",
                    Some(NativeCell::Closure(_)) => "a function",
                    Some(NativeCell::Method(..)) => "a native method",
                    Some(NativeCell::Host(..)) => "a host object",
                    _ => "an object",
                };
                let label = c
                    .layout
                    .lookup(&c.image, "name")
                    .and_then(|k| objects::own(c, base, k).ok().flatten())
                    .and_then(|v| match c.vm.native_cell(v) {
                        Some(NativeCell::String(s)) => Some(format!(" {:?}", s.to_string_lossy())),
                        _ => None,
                    })
                    .unwrap_or_default();
                return Err(format!(
                    "Cannot redefine non-configurable AOT property {name:?} on {owner}{label}."
                ));
            }
            if before == after && previous == pair && (pair.is_some() || c.equal(prev, value, true))
            {
                return Ok(success);
            }
        } else if !extensible(c, base) {
            if reflect {
                return Ok(enc_bool(false));
            }
            return Err("Cannot add a property to a non-extensible object.".into());
        }
        if let Some(NativeCell::Array(array)) = c.vm.native_cell(base) {
            if let Some(index) = objects::index(c, key) {
                if index >= array.len() && !array.length_writable() {
                    if reflect {
                        return Ok(enc_bool(false));
                    }
                    return Err("Cannot extend an array with read-only length.".into());
                }
                let attrs = crate::aot::array::IndexAttributes {
                    accessor: pair.map(|_| key),
                    writable: after & WRITABLE != 0,
                    configurable: after & CONFIGURABLE != 0,
                    enumerable: after & ENUMERABLE != 0,
                };
                // A hole sends generated indexed reads through the descriptor-aware lookup.
                let slot = if pair.is_some() { 0 } else { value };
                super::arrays::mutate(c, base, |a| a.define(index, slot, attrs))?;
                if let Some(pair) = pair {
                    c.vm.native_cells
                        .accessors
                        .entry(base)
                        .or_default()
                        .insert(key, pair);
                } else if let Some(map) = c.vm.native_cells.accessors.get_mut(&base) {
                    map.remove(&key);
                }
                c.vm.native_store(base);
                return Ok(success);
            }
            if c.layout.name(&c.image, key).as_deref() == Some("length") {
                let ok = if self.value.is_some() {
                    super::keyed::set_length(c, base, value)?
                } else {
                    true
                };
                if after & WRITABLE == 0
                    && let Some(NativeCell::Array(a)) = c.vm.native_cell_mut(base)
                {
                    a.lock_length();
                }
                if !ok {
                    if reflect {
                        return Ok(enc_bool(false));
                    }
                    return Err("Cannot remove a non-configurable array index.".into());
                }
                return Ok(success);
            }
        }
        if after & WRITABLE == 0
            && let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(base)
            && Header::kind(o[0]) == ty::REG_EXP_OBJECT
            && c.layout.name(&c.image, key).as_deref() == Some("lastIndex")
        {
            o[2] |= LAST_INDEX_READ_ONLY;
        }
        match c.vm.native_cell_mut(base) {
            Some(NativeCell::Object(o)) => {
                // A new side-table property cannot alias any cached slot on a plain object.
                if (after != DEFAULT || pair.is_some())
                    && (Header::kind(o[0]) != ty::FINAL_OBJECT
                        || c.layout.slot(o[0] as u32, key).is_some())
                {
                    c.layout.guard_stores(o)?;
                }
            }
            Some(
                NativeCell::Closure(_)
                | NativeCell::Collection(_)
                | NativeCell::WeakCollection(_)
                | NativeCell::Boxed(_)
                | NativeCell::Bound(_)
                | NativeCell::Host(..)
                | NativeCell::Method(..)
                | NativeCell::Array(_),
            ) => {}
            _ => return Err("Unsupported AOT property descriptor target.".into()),
        }
        if pair.is_some() || after & WRITABLE == 0 {
            super::arguments::detach(c, base, key, self.value);
        }
        objects::store_with_descriptor(c, base, key, value, pair.is_some() || after != DEFAULT)?;
        if let Some(pair) = pair {
            c.vm.native_cells
                .accessors
                .entry(base)
                .or_default()
                .insert(key, pair);
            c.vm.native_store(base);
        } else if let Some(accessors) = c.vm.native_cells.accessors.get_mut(&base) {
            accessors.remove(&key);
        }
        if after != DEFAULT
            || field_attributes(c, c.vm.native_cell(base), key)
                .is_some_and(|flags| flags != DEFAULT)
        {
            c.vm.native_cells
                .descriptors
                .entry(base)
                .or_default()
                .insert(key, after);
        } else if let Some(d) = c.vm.native_cells.descriptors.get_mut(&base) {
            d.remove(&key);
        }
        Ok(success)
    }
}

pub(super) fn define_method(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    function: u64,
    kind: u32,
) -> Result<(), String> {
    let descriptor = match kind {
        method_kind::METHOD => Description {
            value: Some(function),
            mask: DEFAULT,
            attrs: WRITABLE | CONFIGURABLE,
            ..Default::default()
        },
        method_kind::GETTER | method_kind::SETTER => Description {
            getter: (kind == method_kind::GETTER).then_some(function),
            setter: (kind == method_kind::SETTER).then_some(function),
            mask: ENUMERABLE | CONFIGURABLE,
            attrs: CONFIGURABLE,
            ..Default::default()
        },
        _ => return Err("Invalid AOT method kind.".into()),
    };
    descriptor.define(c, base, key).map(|_| ())
}

pub(super) fn define_field(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    value: u64,
) -> Result<(), String> {
    Description {
        value: Some(value),
        mask: DEFAULT,
        attrs: DEFAULT,
        ..Default::default()
    }
    .define(c, base, key)
    .map(|_| ())
}

pub(super) fn define_native(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    value: u64,
    attrs: u8,
    pair: Option<[u64; 2]>,
) -> Result<(), String> {
    Description::complete(value, attrs, pair)
        .define(c, base, key)
        .map(|_| ())
}

fn typed_bounds(c: &Calls<'_>, cell: Option<&NativeCell>, key: u32) -> Option<bool> {
    let handle = super::typed::view_of(cell?)?;
    let index = typed_index(c, key)?;
    Some(c.vm.typed_len(handle).is_some_and(|len| index < len))
}

pub(super) fn typed_index(c: &Calls<'_>, key: u32) -> Option<usize> {
    typed_index_name(&c.layout.name_ref(&c.image, key)?)
}

// Canonical numeric keys that cannot address any element still bypass ordinary properties.
pub(crate) fn typed_index_name(name: &str) -> Option<usize> {
    if let Ok(i) = name.parse::<u32>()
        && (name == "0" || !name.starts_with(['+', '0']))
    {
        return Some(i as usize);
    }
    if name == "-0" {
        return Some(usize::MAX);
    }
    let n: f64 = name.parse().ok()?;
    if name != super::symbols::number_label(n) {
        return None;
    }
    Some(if n >= 0. && n.fract() == 0. {
        n as usize
    } else {
        usize::MAX
    })
}

pub(super) fn reflect_define(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let [base, property, desc] = std::array::from_fn(|i| args.get(i).copied().unwrap_or(UNDEF));
    if !numbers::is_object(c, base) {
        return Err("Reflect.defineProperty requires an object target.".into());
    }
    let key = property_key(c, property)?;
    read_descriptor(c, desc)?.apply(c, base, key, true)
}

pub(super) fn define_property(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let [base, property, desc] = std::array::from_fn(|i| args.get(i).copied().unwrap_or(UNDEF));
    if !numbers::is_object(c, base) {
        return Err("Object.defineProperty requires an object target.".into());
    }
    let key = property_key(c, property)?;
    define_from_descriptor(c, base, key, desc)
}

pub(super) fn define_from_descriptor(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    desc: u64,
) -> Result<u64, String> {
    read_descriptor(c, desc)?.define(c, base, key)
}

pub(super) fn read_descriptor(c: &mut Calls<'_>, desc: u64) -> Result<Description, String> {
    use objects::lookup::{lookup, Lookup};
    if !numbers::is_object(c, desc) {
        return Err("Expected a property descriptor object.".into());
    }
    let mut data = Description::default();
    for (name, bit) in [
        ("enumerable", ENUMERABLE),
        ("configurable", CONFIGURABLE),
        ("value", 0),
        ("writable", WRITABLE),
        ("get", 0),
        ("set", 0),
    ] {
        let id = c.layout.intern(&c.image, name)?;
        // HasProperty and Get must still run separately for proxies and host objects.
        let value = match lookup(c, desc, id, false) {
            Lookup::Absent => continue,
            Lookup::Data(value) => value,
            Lookup::Accessor(_) => objects::get(c, desc, id)?.unwrap_or(UNDEF),
            Lookup::Slow => {
                if !objects::has(c, desc, id)? {
                    continue;
                }
                objects::get(c, desc, id)?.unwrap_or(UNDEF)
            }
        };
        if matches!(name, "get" | "set") && value != UNDEF && !c.callable(value) {
            return Err("A property getter or setter must be a function or undefined.".into());
        }
        match name {
            "get" => data.getter = Some(value),
            "set" => data.setter = Some(value),
            "value" => data.value = Some(value),
            _ => data.flag(bit, c.truthy(value)),
        }
    }
    data.validate(c)?;
    Ok(data)
}

pub(super) fn get_own_property_descriptor(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let &[base, property, ..] = args else {
        return Err(
            "Object.getOwnPropertyDescriptor requires a target and a property name.".into(),
        );
    };
    let base = super::boxed::object(c, base)?;
    let key = property_key(c, property)?;
    match own(c, base, key)? {
        Some(desc) => descriptor(c, desc.value, desc.attrs, desc.pair),
        None => Ok(UNDEF),
    }
}

pub(super) struct Own {
    pub(super) value: u64,
    pub(super) attrs: u8,
    pub(super) pair: Option<[u64; 2]>,
}

impl Own {
    pub(super) fn from_trap(c: &mut Calls<'_>, value: u64) -> Result<Self, String> {
        let desc = read_descriptor(c, value)?;
        Ok(Self {
            value: desc.value.unwrap_or(UNDEF),
            attrs: desc.attrs,
            pair: desc
                .is_accessor()
                .then_some([desc.getter.unwrap_or(UNDEF), desc.setter.unwrap_or(UNDEF)]),
        })
    }
}

pub(super) fn own(c: &mut Calls<'_>, base: u64, key: u32) -> Result<Option<Own>, String> {
    let cell = c.vm.native_cell(base);
    if let Some(proxy) = cell.and_then(super::proxy::from_cell) {
        return proxy.descriptor(c, key);
    }
    if matches!(cell, Some(NativeCell::Object(_) | NativeCell::Array(_)))
        && let Ok(value) = objects::own_from(c, base, key, cell)
    {
        return Ok(value.map(|value| Own {
            value,
            attrs: attributes_from(c, base, key, cell),
            pair: accessor_for(c, base, key, value),
        }));
    }
    if let Some(value) = objects::resolved_own(c, base, key)? {
        return Ok(Some(Own {
            value,
            attrs: attributes(c, base, key),
            pair: accessor_for(c, base, key, value),
        }));
    }
    if let Some(NativeCell::Host(_, handle)) = c.vm.native_cell(base)
        && let Some(name) = c.layout.name(&c.image, key)
        && let Some((value, attrs, pair)) = c.vm.host_descriptor(*handle, &name)
    {
        let value = c.bindings.wrap(c.vm, value)?;
        let pair = match pair {
            Some([get, set]) => Some([c.bindings.wrap(c.vm, get)?, c.bindings.wrap(c.vm, set)?]),
            None => None,
        };
        return Ok(Some(Own { value, attrs, pair }));
    }
    Ok(None)
}

pub(super) fn property_is_enumerable(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
) -> Result<bool, String> {
    let base = super::boxed::object(c, base)?;
    Ok(own(c, base, key)?.is_some_and(|d| d.attrs & ENUMERABLE != 0))
}

pub(super) fn describe(c: &mut Calls<'_>, base: u64, key: u32, value: u64) -> Result<u64, String> {
    let attrs = attributes(c, base, key);
    let pair = accessor(c, base, key);
    descriptor(c, value, attrs, pair)
}

pub(super) fn descriptor(
    c: &mut Calls<'_>,
    value: u64,
    attrs: u8,
    pair: Option<[u64; 2]>,
) -> Result<u64, String> {
    Description::complete(value, attrs, pair).to_object(c)
}

fn restrict(c: &mut Calls<'_>, base: u64, requested: Integrity) -> Result<(), String> {
    if !numbers::is_object(c, base) || level(c, base) >= requested {
        return Ok(());
    }
    if requested == Integrity::Frozen && c.is_namespace(base) {
        return Err("Cannot freeze a module namespace with exports.".into());
    }
    if requested == Integrity::Frozen
        && super::typed::view(c, base)
            .and_then(|v| c.vm.typed_len(v))
            .is_some_and(|len| len != 0)
    {
        restrict(c, base, Integrity::NonExtensible)?;
        return Err("Cannot freeze a typed array with elements.".into());
    }
    match c.vm.native_cell_mut(base) {
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::COMPILED_OBJECT => {
            let record = objects::layout(&c.image, objects::shape(o))?;
            c.layout.guard_stores(o)?;
            // The compiled order word carries cumulative non-extensible, sealed and frozen bits.
            const NON_EXTENSIBLE: u64 = 1 << 29;
            const SEALED: u64 = 1 << 30;
            const FROZEN: u64 = 1 << 31;
            o[1] |= NON_EXTENSIBLE;
            if requested >= Integrity::Sealed {
                o[1] |= SEALED;
            }
            if requested == Integrity::Frozen {
                o[1] |= FROZEN;
            }
            if record[2] & 1 != 0 {
                o[1] &= !(1 << 55);
            }
        }
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::FINAL_OBJECT => {
            c.layout.guard_stores(o)?
        }
        Some(NativeCell::Object(o))
            if Header::kind(o[0]) == ty::REG_EXP_OBJECT && requested == Integrity::Frozen =>
        {
            o[2] |= LAST_INDEX_READ_ONLY;
        }
        Some(NativeCell::Array(a)) => a.restrict(requested),
        _ => {}
    }
    if requested == Integrity::Frozen {
        super::arguments::freeze(c, base);
    }
    c.vm.native_cells.integrity.insert(base, requested);
    Ok(())
}

pub(super) fn freeze(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let base = args.first().copied().unwrap_or(UNDEF);
    restrict(c, base, Integrity::Frozen)?;
    Ok(base)
}

fn meets(c: &mut Calls<'_>, base: u64, required: Integrity) -> Result<bool, String> {
    if !numbers::is_object(c, base) || level(c, base) >= required {
        return Ok(true);
    }
    if extensible(c, base) {
        return Ok(false);
    }
    if super::typed::view(c, base)
        .and_then(|v| c.vm.typed_len(v))
        .is_some_and(|len| len != 0)
        && required == Integrity::Frozen
    {
        return Ok(false);
    }
    for property in enumeration::properties(c, base, true, true)? {
        let key = if let Some(key) = property.key {
            key
        } else {
            c.layout.intern(&c.image, &property.name)?
        };
        let attrs = attributes(c, base, key);
        if attrs & CONFIGURABLE != 0
            || required == Integrity::Frozen
                && attrs & WRITABLE != 0
                && accessor(c, base, key).is_none()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn integrity(c: &mut Calls<'_>, id: u32, base: u64) -> Result<u64, String> {
    if matches!(
        id,
        js::REFLECT_IS_EXTENSIBLE | js::REFLECT_PREVENT_EXTENSIONS
    ) && !numbers::is_object(c, base)
    {
        return Err("Reflect requires an object target.".into());
    }
    match id {
        js::OBJECT_IS_EXTENSIBLE | js::REFLECT_IS_EXTENSIBLE => {
            super::proxy::extensible(c, base).map(enc_bool)
        }
        js::OBJECT_IS_SEALED => meets(c, base, Integrity::Sealed).map(enc_bool),
        js::OBJECT_IS_FROZEN => meets(c, base, Integrity::Frozen).map(enc_bool),
        js::OBJECT_FREEZE => freeze(c, &[base]),
        js::OBJECT_SEAL => {
            restrict(c, base, Integrity::Sealed)?;
            Ok(base)
        }
        js::OBJECT_PREVENT_EXTENSIONS | js::REFLECT_PREVENT_EXTENSIONS => {
            restrict(c, base, Integrity::NonExtensible)?;
            Ok(if id == js::REFLECT_PREVENT_EXTENSIONS {
                enc_bool(true)
            } else {
                base
            })
        }
        _ => Err("Unknown object integrity operation.".into()),
    }
}

type InstancePtr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn define_bits(
    instance: InstancePtr,
    base: u64,
    property: u64,
    value: u64,
    setter: u64,
    bits: u32,
) -> u64 {
    // SAFETY: the stub supplies PropertyDescriptorBits and rooted values.
    let c = unsafe { calls(instance) };
    let mut data = Description {
        value: (bits & 1 != 0).then_some(value),
        getter: (bits & 128 != 0).then_some(value),
        setter: (bits & 256 != 0).then_some(setter),
        ..Default::default()
    };
    for (index, (_, bit)) in FLAGS.into_iter().enumerate() {
        let pair = bits >> (1 + 2 * index);
        if pair & 1 != 0 {
            data.flag(bit, pair & 2 != 0);
        }
    }
    if let Err(e) = property_key(c, property).and_then(|key| data.define(c, base, key)) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn object_define(
    instance: InstancePtr,
    base: u64,
    property: u64,
    descriptor: u64,
) -> OperationResult {
    // SAFETY: the executing image keeps the receiver and descriptor alive.
    let c = unsafe { calls(instance) };
    let value = define_property(c, &[base, property, descriptor]).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

fn set_name(c: &mut Calls<'_>, function: u64, name: u64, kind: u32) -> Result<(), String> {
    let prefix = match kind {
        method_kind::METHOD => "",
        method_kind::GETTER => "get ",
        method_kind::SETTER => "set ",
        _ => return Err("Invalid computed method kind.".into()),
    };
    let mut units: Vec<_> = prefix.encode_utf16().collect();
    if let Some(NativeCell::Symbol(words)) = c.vm.native_cell(name) {
        if words[2] != 0 {
            units.push(u16::from(b'['));
            units.extend(c.primitive_units(words[2])?);
            units.push(u16::from(b']'));
        }
    } else {
        units.extend(c.primitive_units(name)?);
    }
    let value = super::strings::emit(c, units)?;
    let key = c.layout.intern(&c.image, "name")?;
    Description {
        value: Some(value),
        mask: DEFAULT,
        attrs: CONFIGURABLE,
        ..Default::default()
    }
    .define(c, function, key)
    .map(|_| ())
}

#[skathi_macros::aot_fn]
unsafe fn set_function_name(p: InstancePtr, function: u64, name: u64, kind: u32) -> u64 {
    // SAFETY: the compiler has already converted the name to a string or symbol.
    let c = unsafe { calls(p) };
    if let Err(e) = set_name(c, function, name, kind) {
        c.fail(e);
    }
    0
}

fn add_accessor(
    c: &mut Calls<'_>,
    base: u64,
    property: u64,
    function: u64,
    getter: bool,
    enumerable: bool,
) -> Result<(), String> {
    let key = property_key(c, property)?;
    Description {
        getter: getter.then_some(function),
        setter: (!getter).then_some(function),
        mask: ENUMERABLE | CONFIGURABLE,
        attrs: CONFIGURABLE | (u8::from(enumerable) * ENUMERABLE),
        ..Default::default()
    }
    .define(c, base, key)
    .map(|_| ())
}

#[skathi_macros::aot_fn]
unsafe fn define_accessors(
    p: InstancePtr,
    base: u64,
    count: u32,
    getters: u32,
    enumerable: u32,
    pairs: *const [u64; 2],
) -> u64 {
    // SAFETY: the image spills one DefinedAccessor (key and function) per mask bit.
    let c = unsafe { calls(p) };
    if count > u32::BITS || (count != 0 && (pairs.is_null() || !pairs.is_aligned())) {
        c.fail("Invalid AOT accessor list.".into());
        return 0;
    }
    for i in 0..count {
        // SAFETY: the checked count bounds this pair in the active spill range.
        let [property, function] = unsafe { *pairs.add(i as usize) };
        if let Err(e) = add_accessor(
            c,
            base,
            property,
            function,
            getters & (1 << i) != 0,
            enumerable & (1 << i) != 0,
        ) {
            c.fail(e);
            break;
        }
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn define_accessor(
    instance: InstancePtr,
    base: u64,
    property: u64,
    function: u64,
    flags: u32,
) -> u64 {
    // SAFETY: this operation receives a property name and a rooted image function.
    let c = unsafe { calls(instance) };
    if let Err(e) = add_accessor(c, base, property, function, flags & 1 != 0, flags & 2 != 0) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn get_descriptor(instance: InstancePtr, base: u64, property: u64) -> OperationResult {
    // SAFETY: all arguments belong to the current VM.
    let c = unsafe { calls(instance) };
    let value = get_own_property_descriptor(c, &[base, property]).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn enumerable(instance: InstancePtr, base: u64, property: u64) -> OperationResult {
    // SAFETY: the stub supplies a rooted receiver and property name.
    let c = unsafe { calls(instance) };
    let value = property_key(c, property)
        .and_then(|key| property_is_enumerable(c, base, key).map(u64::from))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn getter_setter(instance: *const *const RuntimeTable, getter: u64, setter: u64) -> u64 {
    // SAFETY: the stub holds both accessors live while their shared cell is allocated.
    let c = unsafe { calls(instance) };
    let mut words = crate::aot::cell::Words::new(3);
    words[0] = Header::getter_setter().bits();
    words[1] = getter;
    words[2] = setter;
    c.vm.alloc_native(NativeCell::Object(words))
        .map(|v| v.bits)
        .unwrap_or_else(|e| c.fail(e))
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_GETTER_SETTER] = getter_setter as *const ();
    slots[op::DEFINE_OWN_PROPERTY] = define_bits as *const ();
    slots[op::DEFINE_ACCESSOR] = define_accessor as *const ();
    slots[op::DEFINE_ACCESSORS] = define_accessors as *const ();
    slots[op::SET_FUNCTION_NAME] = set_function_name as *const ();
    slots[op::PROPERTY_IS_ENUMERABLE] = enumerable as *const ();
    slots[op::GET_OWN_PROPERTY_DESCRIPTOR] = get_descriptor as *const ();
    slots[op::OBJECT_DEFINE_PROPERTY] = object_define as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::{
        tests::{compile_named, fixture},
        Image, Instance, Value,
    };
    use super::*;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn accessor_masks_pair_properties_and_compute_function_names() {
        fixture("() { return function access() { return 12; }; }", |m, f| {
            // SAFETY: this fixture returns a closure owned by the active image.
            let function = unsafe { m.call(f, &[]) }.unwrap();
            let object = m.object(&[]).unwrap();
            let key = m.string("amount").unwrap();
            let pairs = [[key.bits, function.bits]; 2];
            // SAFETY: m stays pinned through this synchronous sequence of callbacks.
            unsafe { m.context() };
            super::super::callbacks::with_frame(&mut m.vm, |c| {
                let id = property_key(c, key.bits)?;
                // SAFETY: pairs holds two rooted key/function pairs for the duration of both operations.
                unsafe {
                    c.run_native(|p| {
                        set_function_name(p.cast(), function.bits, key.bits, method_kind::GETTER)
                    })?;
                    c.run_native(|p| {
                        define_accessors(p.cast(), object.bits, 2, 1, 3, pairs.as_ptr())
                    })?;
                }
                assert_eq!(accessor(c, object.bits, id), Some([function.bits; 2]));
                assert!(is_enumerable(c, object.bits, id));
                let name = c.layout.intern(&c.image, "name")?;
                let value = objects::get(c, function.bits, name)?.unwrap();
                assert_eq!(
                    String::from_utf16(&c.primitive_units(value)?).unwrap(),
                    "get amount"
                );
                assert!(!is_enumerable(c, function.bits, name));
                Ok(())
            })
            .unwrap()
        });
    }

    fn assert_text(source: &str, want: &str) {
        fixture(source, |m, f| {
            // SAFETY: the fixture is a closed zero-argument function returning text.
            let value = unsafe { m.call(f, &[]) }.unwrap_or_else(|e| panic!("{source}: {e}"));
            assert_eq!(m.text(&value).unwrap(), want, "{source}");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn redefined_data_property_calls_getter_on_direct_read() {
        assert_text(
            r#"() {
                let entries=[["/",{}]], index=0;
                const history={location:"",state:{},push(path){entries.push([path,{}]);index++}};
                Object.defineProperty(history,"location",{enumerable:true,get:()=>entries[index][0]});
                Object.defineProperty(history,"state",{enumerable:true,get:()=>entries[index][1]});
                const first=history.location;
                history.push("/window");
                return [first,history.location,history.state===entries[index][1]].join();
            }"#,
            "/,/window,true",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn properties_follow_receiver_and_index_restrictions() {
        assert_text(
            r#"() {
                let hit=0;
                Object.defineProperty(Array.prototype,"x",{set(v){hit=v;}});
                Object.defineProperty(Function.prototype,"y",{value:1,writable:false});
                const a=[3], receiver={}, closed=Object.preventExtensions({});
                const results=[Reflect.set(a,"x",7), hit, Object.hasOwn(a,"x"),
                    Reflect.set(()=>1,"y",2), Reflect.set(closed,"z",9,receiver),
                    Reflect.get(receiver,"z"), Reflect.set(a,0,8,receiver),
                    Reflect.get(receiver,0), a[0]];
                Object.defineProperty(a,0,{writable:false});
                const other=[];
                Object.setPrototypeOf(other,{set 0(v){hit=v;}});
                other[0]=11;
                return [...results,Reflect.set(a,0,4,receiver),Reflect.set(a,0,4),a[0],
                    hit,Reflect.set(other,"0",13),hit,Object.hasOwn(other,0),
                    Reflect.set(Object.freeze({"0":1}),0,2,other),other.length].join();
            }"#,
            "true,7,false,false,true,9,true,8,3,false,false,3,11,true,13,false,false,0",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn reflect_set_uses_the_proxy_receivers_own_property_traps() {
        assert_text(
            r#"() {
                const target = {};
                const denied = new Proxy(target, { defineProperty() { return false; } });
                let log = "";
                const receiver = new Proxy(target, {
                    getOwnPropertyDescriptor(t, key) {
                        log += "g" + String(key);
                        if (key === "1") return {configurable:true, writable:true};
                        if (key === "2") return {configurable:true, writable:false};
                        if (key === "3") return {configurable:true, set(v) { log += "s"; }};
                    },
                    defineProperty(t, key, d) {
                        log += "d" + d.value + Object.keys(d).length;
                        return true;
                    }
                });
                const a: number[] = [];
                return [Reflect.set(a, "0", 4, denied), Reflect.set(a, "0", 5, receiver),
                    Reflect.set(a, "1", 6, receiver), Reflect.set(a, "2", 7, receiver),
                    Reflect.set(a, "3", 8, receiver), log, Object.keys(target).length, a.length].join();
            }"#,
            "false,true,true,false,false,g0d54g1d61g2g3,0,0",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_definitions_validate_the_target_after_the_trap() {
        assert_text(
            r#"() {
                let errors = 0;
                const closed = new Proxy(Object.preventExtensions({}), {defineProperty() { return true; }});
                const frozen = new Proxy(Object.freeze({x:1}), {defineProperty() { return true; }});
                const target = {};
                const forwarded = new Proxy(new Proxy(target, {
                    defineProperty(t,k,d) { return Reflect.defineProperty(t,k,d); }
                }), {});
                try { Reflect.set({}, "missing", 1, closed); } catch (e) { if (e instanceof TypeError) errors++; }
                try { Reflect.defineProperty(frozen, "x", {value:2}); } catch (e) { if (e instanceof TypeError) errors++; }
                return [errors, Reflect.defineProperty(frozen, "x", {value:1}),
                    Reflect.set({}, "x", 5, forwarded), Reflect.get(target, "x"),
                    Object.defineProperty(forwarded, "y", {value:6}) === forwarded, Reflect.get(target, "y")].join();
            }"#,
            "2,true,true,5,true,6",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn typed_definitions_write_through_and_reject_invalid_attributes() {
        assert_text(
            r#"() {
                const a=new Uint8Array(2), b=new Uint8Array(a.buffer);
                Object.defineProperty(a,"0",{value:7});
                const v=b[0];
                b[0]=9;
                return [v,Reflect.get(a,"0"),Object.getOwnPropertyDescriptor(a,"0")?.value,
                    Reflect.defineProperty(a,1,{value:259}),b[1],
                    Reflect.defineProperty(a,2,{value:0}),
                    Reflect.defineProperty(a,"-0",{value:0}),
                    Reflect.defineProperty(a,0,{configurable:false}),
                    Reflect.defineProperty(a,0,{writable:false}),
                    Reflect.defineProperty(a,0,{enumerable:false}),
                    Reflect.defineProperty(a,0,{get(){return 0;}})].join();
            }"#,
            "7,9,9,true,3,false,false,false,false,false,false",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn enumerable_properties_read_live_indices_and_validate_before_defining() {
        assert_text(
            r#"() {
                const a=[1,2,3], out={set 0(v){a[1]=7; delete a[2];}};
                Object.assign(out,a);
                const t={};
                let errors=0;
                const invalid=1 as unknown as () => unknown;
                try { Object.defineProperties(t,{first:{value:1},second:{get:invalid}}); } catch { errors++; }
                try { Object.defineProperties(1,{}); } catch { errors++; }
                const b=[1,2,3];
                Object.defineProperty(b,"0",{enumerable:false});
                let names="";
                for (const k in b) { names+=k; Object.defineProperty(b,"2",{enumerable:false}); }
                return [Reflect.get(out,1),Object.hasOwn(out,2),errors,Object.hasOwn(t,"first"),names].join();
            }"#,
            "7,false,2,false,1",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn primitive_keys_and_boxed_receivers_observe_hooks() {
        assert_text(
            r#"() {
                const obj={}, token=Symbol("token");
                let hint="";
                const k={ [Symbol.toPrimitive](h:string){hint=h;return token;} } as unknown as PropertyKey;
                Reflect.set(obj,k,4);
                for(const n of [1.5,NaN,Infinity,1e22]) Reflect.set(obj,n,3);
                const p={0:19}, a=[];
                Object.setPrototypeOf(a,p);
                return [hint,Object.hasOwn(obj,k),Reflect.get(obj,token),Object.keys(obj).join(":"),
                    Reflect.get(a,0),a[0],0 in a,Object.hasOwn(a,0),
                    Object.keys("ab").join(""),Object.values("ab").join(""),
                    Object.getOwnPropertyNames("ab").join(""),Object.prototype.propertyIsEnumerable.call("ab",0)].join();
            }"#,
            "string,true,4,1.5:NaN:Infinity:1e+22,19,19,true,false,01,ab,01length,true",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn primitives_are_not_prototypes_or_in_targets() {
        assert_text(
            r#"() {
                class C { #x=1; static has(o:object) {return #x in o;} }
                let errors=0;
                for(const v of [1n,Symbol(),true,1,"text"]) {
                    const o=v as unknown as object;
                    try { Object.create(o); } catch { errors++; }
                    try { const k="nothing" in o; if (k) errors--; } catch { errors++; }
                    try { C.has(o); } catch { errors++; }
                }
                return String(errors);
            }"#,
            "15",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn object_tags_and_weak_collection_members() {
        assert_text(
            r#"() {
                const weak=new WeakMap(), set=new WeakSet(), map=new Map();
                Reflect.set(weak,"a",1);
                const show=Object.prototype.toString;
                const name=show.call(map);
                Object.defineProperty(map,Symbol.toStringTag,{value:0});
                Object.defineProperty(Number.prototype,Symbol.toStringTag,{get(){return "Custom";}});
                Object.defineProperty(Boolean.prototype,Symbol.toStringTag,{value:"Bit"});
                return [Object.keys(weak).join(),Object.keys(set).length,name,show.call(weak),
                    show.call(set),show.call(map),show.call(1),show.call(false)].join();
            }"#,
            "a,0,[object Map],[object WeakMap],[object WeakSet],[object Object],[object Custom],[object Bit]",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxies_forward_descriptors_and_validate_inner_traps() {
        assert_text(
            r#"() {
                const target=Object.freeze({x:1});
                let checks=0, errors=0;
                const inner=new Proxy(target,{getOwnPropertyDescriptor(t,k) {
                    checks++; return Reflect.getOwnPropertyDescriptor(t,k);
                }});
                const outer=new Proxy(inner,{get(){return 2;},has(){return false;},set(){return true;}});
                const own=Object.hasOwn(outer,"x");
                try { Reflect.get(outer,"x"); } catch { errors++; }
                try { Reflect.has(outer,"x"); } catch { errors++; }
                try { Reflect.set(outer,"x",2); } catch { errors++; }
                const box=new Proxy(Object("a"),{});
                const rev=Proxy.revocable({},{}); rev.revoke();
                try { Object.getPrototypeOf(rev.proxy); } catch { errors++; }
                try { Reflect.getPrototypeOf(rev.proxy); } catch { errors++; }
                return [own,checks,errors,Object.hasOwn(box,0)].join();
            }"#,
            "true,4,5,true",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_integrity_tracks_properties_after_prevent_extensions() {
        assert_text(
            r#"() {
            const o={x:1};
            const prevented=Reflect.preventExtensions(o);
            return [prevented,Reflect.isExtensible(o),Object.isExtensible(o),Object.isSealed(o),
                Reflect.set(o,"x",7),o.x,Reflect.set(o,"y",8), Reflect.defineProperty(o,"y",{value:2}),
                Reflect.deleteProperty(o,"x"),Object.isSealed(o),Object.isFrozen(o)].join();
        }"#,
            "true,false,false,false,true,7,false,false,true,true,true",
        );
        assert_text(
            r#"() {
            const o={x:1};
            Object.seal(o);
            o.x=4;
            const desc=Object.getOwnPropertyDescriptor(o,"x");
            return [Object.isSealed(o),Object.isFrozen(o),o.x,desc?.configurable,desc?.writable,
                Reflect.deleteProperty(o,"x"),Reflect.defineProperty(o,"x",{configurable:true}),
                Reflect.defineProperty(o,"x",{writable:false}),Object.isFrozen(o),
                Reflect.set(o,"x",5),Reflect.defineProperty(o,"x",{value:4}),o.x].join();
        }"#,
            "true,false,4,false,true,false,false,true,true,false,true,4",
        );
        assert_text(
            r#"() {
            const o={};
            const key=Symbol("held");
            Reflect.defineProperty(o,key,{value:0,writable:true});
            Object.preventExtensions(o);
            return [Object.isSealed(o),Object.isFrozen(o),Reflect.set(o,key,3),Reflect.get(o,key),
                Reflect.defineProperty(o,key,{writable:false}),Object.isFrozen(o)].join();
        }"#,
            "true,false,true,3,true,true",
        );
        assert_text(
            r#"() {
            const o={}; let called=0;
            const descriptor:PropertyDescriptor=Object.create(null);
            descriptor.set=(v:number)=>{called=v;};
            Reflect.defineProperty(o,"x",descriptor);
            Object.freeze(o);
            return [Reflect.set(o,"x",8),called,Object.isSealed(42),Object.isFrozen(null),Object.isExtensible("abc")].join();
        }"#,
            "true,8,true,true,false",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_integrity_respects_array_holes_length_and_elements() {
        assert_text(
            r#"() {
            const a=[1,2];
            Object.seal(a);
            return [Reflect.set(a,0,9), Reflect.set(a,2,7),Reflect.deleteProperty(a,1),
                Reflect.set(a,"length",0),a.length,a[0],Object.isSealed(a),Object.isFrozen(a),
                Reflect.set(Object.freeze(a),0,1),Object.getOwnPropertyDescriptor(a,"length")?.writable].join();
        }"#,
            "true,false,false,false,2,9,true,false,false,false",
        );
        assert_text(
            r#"() {
            const a=[1,2,3];
            Object.preventExtensions(a);
            return [Reflect.deleteProperty(a,1),Reflect.set(a,1,7),Reflect.set(a,"length",4),a.length,
                Reflect.set(a,3,7),Reflect.set(a,2,4),a[2],Object.isSealed(a)].join();
        }"#,
            "true,false,true,4,false,true,4,false",
        );
        assert_text(
            r#"() {
            const a=[1,2];
            const ok=Reflect.defineProperty(a,0,{value:4,enumerable:false,writable:false,configurable:false});
            Reflect.defineProperty(a,"length",{writable:false});
            return [ok,a[0],Object.keys(a).join(),Reflect.set(a,0,9),Reflect.deleteProperty(a,0),Reflect.set(a,2,3),Reflect.set(a,"length",1)].join("/");
        }"#,
            "true/4/1/false/false/false/false",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn window_getter_reads_live_stack_after_collection() {
        let source = "(o:{fullscreenElement?:unknown},stack:unknown[]|null) {
            if(stack!==null) Object.defineProperty(o,'fullscreenElement',{
                get:()=>stack[stack.length-1]??null,configurable:true,enumerable:true
            });
            return o.fullscreenElement;
        }";
        fixture(source, |m, f| {
            let object = m.object(&[]).unwrap();
            let top = m.string("top").unwrap();
            let stack = m.array(&[Value::NULL, top]).unwrap();
            let ptr = stack.bits;
            // SAFETY: this entry installs a getter closure capturing a boxed array.
            let read = unsafe { m.call(f, &[object.clone(), stack]) }.unwrap();
            assert_eq!(m.text(&read).unwrap(), "top");
            drop(read);
            m.collect(true);
            let Some(NativeCell::Array(a)) = m.vm.native_cell_mut(ptr) else {
                panic!()
            };
            a.set_len(1).unwrap();
            // SAFETY: the getter now observes the shortened array retained through the descriptor.
            let read = unsafe { m.call(f, &[object, Value::NULL]) }.unwrap();
            assert!(read.is_null());
            m.collect(true);
            assert!(m.vm.native_cell(ptr).is_none());
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn reflection_and_presence_skip_getters_while_values_runs_them() {
        let source = "(o:object,key:string,value:unknown) {
            let called=false;
            const read=()=>{called=true;return value;};
            Object.defineProperty(o,key,{get:read,enumerable:true,configurable:true});
            const desc=Object.getOwnPropertyDescriptor(o,key);
            if (desc?.get!==read || desc?.set!==undefined || !(key in o)) return null;
            if (Object.keys(o).length!==1 || called) return null;
            return Object.values(o)[0];
        }";
        fixture(source, |m, f| {
            let obj = m.object(&[]).unwrap();
            let name = m.string("computed").unwrap();
            let value = m.string("getter ran").unwrap();
            // SAFETY: this entry reads a rooted closure with two boxed captures.
            let result = unsafe { m.call(f, &[obj, name, value]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "getter ran");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn accessor_redefinition_obeys_configurable_and_releases_captures() {
        let source = "(o:object,name:string,v:unknown,install:boolean) {
            if (install) Object.defineProperty(o,name,{get:()=>v,configurable:true});
            else Object.defineProperty(o,name,{value:v,configurable:false});
            return o[name];
        }";
        fixture(source, |m, f| {
            let obj = m.object(&[]).unwrap();
            let key = m.string("computed").unwrap();
            let value = m.string("getter").unwrap();
            let child = value.bits;
            let mut args = [obj, key, value, Value::boolean(true)];
            // SAFETY: the installed getter takes no arguments and returns a boxed capture.
            assert_eq!(unsafe { m.call(f, &args) }.unwrap().bits, child);
            args[2] = Value::NULL;
            args[3] = Value::boolean(false);
            // SAFETY: this branch replaces the configurable getter with a fixed value.
            assert!(unsafe { m.call(f, &args) }.unwrap().is_null());
            m.collect(true);
            assert!(m.vm.native_cell(child).is_none());
            args[3] = Value::boolean(true);
            // SAFETY: the rejected descriptor leaves the entry through the error guard.
            let error = unsafe { m.call(f, &args) }.unwrap_err();
            assert!(error.contains("non-configurable"), "{error}");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn getter_and_setter_use_the_original_receiver() {
        let source = "(o:Record<string,unknown>,key:string,v:unknown) {
            Object.defineProperty(o,key,{
                get:function(){return this.value;}, set:function(x:unknown){this.value=x;},
                configurable:true
            });
            o[key]=v; return o[key];
        }";
        fixture(source, |m, f| {
            let object = m.object(&[("value", Value::NULL)]).unwrap();
            let key = m.string("throughAccessor").unwrap();
            let value = m.string("assigned").unwrap();
            // SAFETY: the property calls the image's getter and setter on a rooted receiver.
            let result = unsafe { m.call(f, &[object, key, value]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "assigned");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn readonly_dynamic_global_retains_value_and_rejects_redefinition() {
        let source = "(name:string,value:unknown) {
            Object.defineProperty(globalThis,name,{value,writable:false,enumerable:true,configurable:false});
            return Object.getOwnPropertyDescriptor(globalThis,name);
        }";
        fixture(source, |m, f| {
            let key = m.string("dynamicKey").unwrap();
            let input = m.string("first").unwrap();
            let ptr = input.bits;
            // SAFETY: this entry uses a named data descriptor and strings belonging to this VM.
            let desc = unsafe { m.call(f, &[key.clone(), input]) }.unwrap();
            m.collect(true);
            let Some(NativeCell::Object(o)) = m.vm.native_cell(desc.bits) else {
                panic!()
            };
            assert_eq!(o[2], ptr);
            assert_eq!(o[3..], [enc_bool(false), enc_bool(true), enc_bool(false)]);
            let same = m.string("first").unwrap();
            // SAFETY: SameValue compares distinct string cells with equal contents.
            unsafe { m.call(f, &[key.clone(), same]) }.unwrap();
            // SAFETY: the VM rejects this incompatible data descriptor via the entry guard.
            let error = unsafe { m.call(f, &[key, Value::NULL]) }.unwrap_err();
            assert!(error.contains("non-configurable"), "{error}");
            let id = m.layout.key(&m.image, "dynamicKey").unwrap();
            assert_eq!(m.globals.get(id), Some(ptr));
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn compiled_stores_honor_readonly_properties_in_both_modes() {
        let bytes = compile_named(
            "entry.cjs",
            r#"
            const o = {};
            Object.defineProperty(o, "x", {value: 1, writable: false});
            o.x = 2;
            function strictWrite() {
                "use strict";
                try { o.x = 3; } catch (e) { return e instanceof TypeError; }
                return false;
            }
            const getter = {y: 4};
            Object.defineProperty(getter, "y", {get() { return 5; }});
            getter.y = 6;
            globalThis.result = o.x === 1 && strictWrite() && o.x === 1 && getter.y === 5;
            "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut instance = Instance::new(&image).unwrap();
        // SAFETY: this synchronous module runs with a live image and instance.
        unsafe { instance.evaluate(1) }.unwrap();
        assert_eq!(instance.global("result").unwrap().as_bool(), Some(true));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn freeze_invalidates_inline_store_cache_and_keeps_reads() {
        let source = "(o:{x:unknown}, v:unknown, op:number) {
            if (op===1) return Object.isFrozen(Object.freeze(o));
            if (op===2) return o.x;
            o.x=v; return o.x;
        }";
        fixture(source, |m, f| {
            let object = m.object(&[("x", Value::NULL)]).unwrap();
            let ptr = object.bits;
            let mut run = |op: f64, value: f64| {
                // SAFETY: all stores use the same structure-checked property site and the
                // only builtins are Object.freeze and Object.isFrozen.
                unsafe {
                    m.call(
                        f,
                        &[object.clone(), Value::number(value), Value::number(op)],
                    )
                }
            };
            for _ in 0..8 {
                assert_eq!(run(0., 1.).unwrap().as_number(), Some(1.));
            }
            assert_eq!(run(1., 0.).unwrap().as_bool(), Some(true));
            let error = run(0., 2.).unwrap_err();
            assert!(error.contains("read-only"), "{error}");
            assert_eq!(run(2., 0.).unwrap().as_number(), Some(1.));
            drop(object);
            m.collect(true);
            assert!(!m.vm.native_cells.integrity.contains_key(&ptr));
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn freeze_marks_compiled_record_and_blocks_direct_stores() {
        let source = "(x:unknown,y:unknown){ const o={x}; Object.freeze(o); o.x=y; return o.x; }";
        fixture(source, |m, f| {
            // SAFETY: the direct store tests the integrity word before accessing the boxed field.
            let error = unsafe { m.call(f, &[Value::NULL, Value::UNDEFINED]) }.unwrap_err();
            assert!(error.contains("read-only"), "{error}");
        });
    }
}
