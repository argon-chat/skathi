use super::{
    operations::calls, Calls, Header, Instance, NativeCell, OperationResult, RuntimeTable,
    ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{js, op, ty};
use redjs::webapi::util::{dec_f64, FALSE, NULL, TRUE};

pub(super) const FUNCTION_PROTOTYPE: u32 = js::FUNCTION_PROTOTYPE;
pub(super) const PROMISE_PROTOTYPE: u32 = js::PROMISE_PROTOTYPE;
pub(super) const ARRAY_PROTOTYPE: u32 = js::ARRAY_PROTOTYPE;
pub(super) const OBJECT_PROTOTYPE: u32 = js::OBJECT_PROTOTYPE;
pub(super) const WEAK_MAP_PROTOTYPE: u32 = js::WEAK_MAP_PROTOTYPE;
pub(super) const WEAK_SET_PROTOTYPE: u32 = js::WEAK_SET_PROTOTYPE;

impl Instance<'_> {
    pub(super) fn member(&mut self, holder: u32, name: &str, id: u32) -> Result<(), String> {
        let key = self.layout.intern(&self.image, name)?;
        let value = self.bindings.intrinsics[&id].bits;
        let attributes = if name == "prototype"
            || matches!(self.vm.native_cell(value), Some(NativeCell::Symbol(_)))
        {
            0
        } else {
            super::descriptors::WRITABLE | super::descriptors::CONFIGURABLE
        };
        self.intrinsic_property(holder, key, value, attributes);
        Ok(())
    }

    pub(super) fn intrinsic_property(&mut self, holder: u32, key: u32, value: u64, attributes: u8) {
        let base = self.bindings.intrinsics[&holder].bits;
        self.vm
            .native_cells
            .builtin_property(base, key, value, attributes);
    }

    pub(super) fn bind_intrinsics(&mut self) -> Result<(), String> {
        self.bind_numbers()?;
        self.bind_classes()?;
        self.bind_errors()?;
        let base = self.bindings.intrinsics[&OBJECT_PROTOTYPE].bits;
        self.vm.native_cells.prototypes.insert(base, NULL);
        // A zero RealmWords::objectPrototype would match the empty prototype slot of shared structures.
        self.layout.words[self.layout.base + 0x1cf8 / 8] = base;
        let mut empty = crate::aot::cell::Words::new(8);
        empty[0] = Header::enumerator().bits();
        let enumerator = self.vm.alloc_native(NativeCell::Object(empty))?;
        self.layout.words[self.layout.base + 0x3338 / 8] = enumerator.bits;
        self.bindings.host_roots.push(enumerator);
        self.bind_array_iterators()?;
        self.bind_iterator_helpers()?;
        self.bind_string_iterators()?;
        self.bind_collection_iterators()?;
        self.bind_collection_methods()?;
        self.bind_promise_methods()?;
        self.bind_collection_tags()?;
        self.bind_generators()?;
        self.bind_typed()?;
        self.bind_intl()?;

        self.bind_math()?;
        self.bind_uri()?;
        self.bind_eval()?;
        for (&id, value) in &self.bindings.intrinsics {
            self.bindings.dispatch.entry(value.bits).or_insert(id);
        }
        Ok(())
    }

    fn bind_collection_tags(&mut self) -> Result<(), String> {
        let Some(NativeCell::Symbol(words)) = self
            .vm
            .native_cell(self.bindings.intrinsics[&js::SYMBOL_TO_STRING_TAG].bits)
        else {
            return Err("Missing Symbol.toStringTag.".into());
        };
        let key = words[9] as u32;
        for (prototype, tag) in [
            (js::MAP_PROTOTYPE, "Map"),
            (js::SET_PROTOTYPE, "Set"),
            (PROMISE_PROTOTYPE, "Promise"),
            (WEAK_MAP_PROTOTYPE, "WeakMap"),
            (WEAK_SET_PROTOTYPE, "WeakSet"),
        ] {
            let base = self.bindings.intrinsics[&prototype].bits;
            let value = self.string(tag)?;
            let registry = &mut self.vm.native_cells;
            registry
                .members
                .entry(base)
                .or_default()
                .insert(key, value.bits);
            registry.added_keys.entry(base).or_default().push(key);
            registry
                .descriptors
                .entry(base)
                .or_default()
                .insert(key, super::descriptors::CONFIGURABLE);
        }
        Ok(())
    }
}

impl crate::aot::cell::Registry {
    pub(super) fn builtin_property(&mut self, base: u64, key: u32, value: u64, attributes: u8) {
        if self
            .members
            .entry(base)
            .or_default()
            .insert(key, value)
            .is_none()
        {
            self.added_keys.entry(base).or_default().push(key);
        }
        self.descriptors
            .entry(base)
            .or_default()
            .insert(key, attributes);
    }
}

impl Calls<'_> {
    pub(super) fn new_object(&mut self, proto: u64) -> Result<u64, String> {
        if proto != NULL && !super::numbers::is_object(self, proto) {
            return Err("Object.create requires an object or null prototype.".into());
        }
        let words = self.layout.object(None, vec![], &[])?;
        let bits = self.vm.alloc_native(NativeCell::Object(words))?.bits;
        self.vm.native_cells.prototypes.insert(bits, proto);
        Ok(bits)
    }

    pub(super) fn equal(&self, a: u64, b: u64, same_value: bool) -> bool {
        if let (Some(a), Some(b)) = (dec_f64(a), dec_f64(b)) {
            return if same_value {
                a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
            } else {
                a == b
            };
        }
        if let (Some(NativeCell::String(a)), Some(NativeCell::String(b))) =
            (self.vm.native_cell(a), self.vm.native_cell(b))
        {
            return a.len() == b.len() && (0..a.len() as usize).all(|i| a.unit(i) == b.unit(i));
        }
        if let (Some(NativeCell::BigInt(x)), Some(NativeCell::BigInt(y))) =
            (self.vm.native_cell(a), self.vm.native_cell(b))
        {
            return x[0] == y[0] && x[2..] == y[2..];
        }
        a == b
    }

    pub(super) fn intrinsic(
        &mut self,
        id: u32,
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        let first = args.first().copied().unwrap_or(UNDEF);
        if let Some(&handler) = self.bindings.handlers.get(&id) {
            return handler(self, id, receiver, args);
        }
        match id {
            js::MAP_ITERATOR_PROTO_NEXT | js::SET_ITERATOR_PROTO_NEXT => {
                super::collections::iterator_call(self, id, receiver)
            }
            super::arrays::ARRAY_ITERATOR_NEXT => super::arrays::next(self, receiver),
            super::arrays::ITERATOR_IDENTITY => Ok(receiver),
            super::strings::STRING_NEXT | super::strings::MATCH_NEXT => {
                super::strings::next(self, id, receiver)
            }
            js::IS_FINITE | js::IS_NA_N | js::PARSE_FLOAT | js::PARSE_INT => {
                super::numbers::intrinsic(self, id, args)
            }
            js::DECODE_URI
            | js::DECODE_URI_COMPONENT
            | js::ENCODE_URI
            | js::ENCODE_URI_COMPONENT => super::uri::intrinsic(self, id, first),
            js::EVAL => super::control::indirect_eval(self, first),
            _ => Err(format!("Unknown AOT builtin {id}.")),
        }
    }

    pub(super) fn object_tag(&mut self, receiver: u64) -> Result<u64, String> {
        let tag = match receiver {
            UNDEF => "Undefined",
            NULL => "Null",
            _ => {
                let receiver = super::boxed::object(self, receiver)?;
                let symbol = self.bindings.intrinsics[&js::SYMBOL_TO_STRING_TAG].bits;
                let key = super::descriptors::property_key(self, symbol)?;
                if let Some(value) = super::objects::get(self, receiver, key)?
                    && let Some(NativeCell::String(text)) = self.vm.native_cell(value)
                {
                    let mut label = "[object ".encode_utf16().collect::<Vec<_>>();
                    label.extend((0..text.len() as usize).map(|i| text.unit(i).unwrap()));
                    label.push(u16::from(b']'));
                    return super::strings::emit(self, label);
                }
                let mut value = receiver;
                while let Some(p) = super::proxy::of(self, value) {
                    value = p.target;
                }
                match self.vm.native_cell(value) {
                    Some(NativeCell::Array(_)) => "Array",
                    Some(NativeCell::Boxed(o)) => super::boxed::tag(self, o[2]),
                    Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::REG_EXP_OBJECT => {
                        "RegExp"
                    }
                    Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::JS_DATE => "Date",
                    Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::ERROR_INSTANCE => {
                        "Error"
                    }
                    _ if self.callable(value) => "Function",
                    _ => "Object",
                }
            }
        };
        Ok(self
            .vm
            .alloc_native(NativeCell::string(&format!("[object {tag}]")))?
            .bits)
    }

    pub(super) fn callable(&self, bits: u64) -> bool {
        self.vm.native_cell(bits).is_some_and(NativeCell::callable)
    }

    pub(super) fn truthy(&self, value: u64) -> bool {
        match value {
            FALSE | UNDEF | NULL => false,
            _ if let Some(n) = dec_f64(value) => n != 0. && !n.is_nan(),
            _ if let Some(NativeCell::String(s)) = self.vm.native_cell(value) => s.len() != 0,
            _ if let Some(NativeCell::BigInt(s)) = self.vm.native_cell(value) => s.len() > 2,
            _ => true,
        }
    }

    fn type_index(&self, value: u64) -> usize {
        match value {
            UNDEF => 0,
            _ if matches!(self.vm.native_cell(value), Some(NativeCell::BigInt(_))) => 1,
            TRUE | FALSE => 2,
            _ if dec_f64(value).is_some() => 3,
            _ if matches!(self.vm.native_cell(value), Some(NativeCell::String(_))) => 4,
            _ if matches!(self.vm.native_cell(value), Some(NativeCell::Symbol(_))) => 5,
            _ if self.callable(value) => 7,
            _ => 6,
        }
    }
}

type Ptr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn create(p: Ptr, proto: u64, _small: u32) -> u64 {
    // SAFETY: the stub holds an active instance and rooted prototype.
    let c = unsafe { calls(p) };
    c.new_object(if proto == 0 { NULL } else { proto })
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn strict_eq(p: Ptr, a: u64, b: u64) -> OperationResult {
    // SAFETY: both operands are rooted by the active frame.
    let c = unsafe { calls(p) };
    OperationResult {
        value: u64::from(c.equal(a, b, false)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn to_boolean(p: Ptr, value: u64) -> usize {
    // SAFETY: the active frame owns the boxed operand.
    let c = unsafe { calls(p) };
    usize::from(c.truthy(value))
}

#[skathi_macros::aot_fn]
unsafe fn type_of(p: Ptr, value: u64) -> u64 {
    // SAFETY: the instance owns all eight canonical type strings.
    let c = unsafe { calls(p) };
    c.layout.words[c.layout.base + 0x88 / 8 + c.type_index(value)]
}

#[skathi_macros::aot_fn]
unsafe fn is_callable(p: Ptr, value: u64) -> usize {
    // SAFETY: the active frame owns the boxed operand.
    usize::from(unsafe { calls(p) }.callable(value))
}

#[skathi_macros::aot_fn]
unsafe fn require_callable(p: Ptr, value: u64) -> u64 {
    // SAFETY: the active frame owns the boxed operand.
    let c = unsafe { calls(p) };
    if !c.callable(value) {
        let error = if value == UNDEF {
            if let Some(name) = c
                .layout
                .last_miss
                .and_then(|key| c.layout.name(&c.image, key))
            {
                format!("Cannot call undefined in AOT. The last unresolved property was {name:?}.")
            } else {
                "Cannot call undefined in AOT.".into()
            }
        } else {
            "The AOT callee is not a function.".into()
        };
        c.fail(error);
    }
    0
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::THROW_UNLESS_CALLABLE] = require_callable as *const ();
    slots[op::TO_BOOLEAN] = to_boolean as *const ();
    slots[op::TYPE_OF] = type_of as *const ();
    slots[op::IS_CALLABLE] = is_callable as *const ();
    slots[op::COMPARE_STRICT_EQ] = strict_eq as *const ();
    slots[op::OBJECT_CREATE] = create as *const ();
}
