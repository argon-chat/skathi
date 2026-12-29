use super::{
    arrays::{self, ProtocolIterator},
    descriptors, errors, host, instanceof, numbers, objects, Calls, Header, Instance, NativeCell,
    UNDEF,
};
use crate::aot::{
    abi::{builtin, class, js, ty},
    cell::Words,
};
use redjs::webapi::util::{enc_bool, enc_f64, enc_i32};

mod helpers;
#[cfg(test)]
mod tests;

struct JsIterator;

#[skathi_macros::aot_class(Iterator)]
impl JsIterator {
    #[constructor]
    fn construct(c: &mut Calls<'_>, id: u32, target: u64, _: &[u64]) -> Result<u64, String> {
        if target == c.bindings.intrinsics[&id].bits {
            return Err("Iterator is abstract. Construct a subclass instead.".into());
        }
        c.new_object(c.bindings.intrinsics[&js::ITERATOR_PROTOTYPE].bits)
    }

    #[getter]
    fn constructor(c: &mut Calls<'_>, _: u64, _: &[u64]) -> Result<u64, String> {
        Ok(c.bindings.intrinsics[&builtin::Iterator.id].bits)
    }

    #[getter(toStringTag)]
    fn tag(c: &mut Calls<'_>, _: u64, _: &[u64]) -> Result<u64, String> {
        Ok(c.vm.alloc_native(NativeCell::string("Iterator"))?.bits)
    }

    #[static_method]
    fn from(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let source = args.first().copied().unwrap_or(UNDEF);
        let iter = flattenable(c, source, true)?;
        if instanceof::inherits(
            c,
            iter.object,
            c.bindings.intrinsics[&js::ITERATOR_PROTOTYPE].bits,
        ) {
            return Ok(iter.object);
        }
        create(
            c,
            class::WRAP_FOR_VALID_ITERATOR,
            ty::JS_WRAP_FOR_VALID_ITERATOR,
            js::WRAP_FOR_VALID_ITERATOR_PROTOTYPE,
            &[iter.object, iter.next],
        )
    }

    #[method(dispose)]
    fn dispose(c: &mut Calls<'_>, receiver: u64, _: &[u64]) -> Result<u64, String> {
        ProtocolIterator::call_return(c, receiver)?;
        Ok(UNDEF)
    }

    #[method(
        map, filter, take, drop, flatMap, reduce, forEach, some, every, find, toArray
    )]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        if !numbers::is_object(c, receiver) {
            return Err("Iterator methods require an object receiver.".into());
        }
        let arg = args.first().copied().unwrap_or(UNDEF);
        let count = validate(c, id, arg).inspect_err(|_| {
            ProtocolIterator {
                object: receiver,
                next: UNDEF,
            }
            .close_after_error(c);
        })?;
        let iter = ProtocolIterator::get_direct(c, receiver)?;
        match id {
            js::ITERATOR_PROTO_TAKE | js::ITERATOR_PROTO_DROP => {
                helpers::create(c, id, iter, UNDEF, count)
            }
            js::ITERATOR_PROTO_MAP | js::ITERATOR_PROTO_FILTER | js::ITERATOR_PROTO_FLAT_MAP => {
                helpers::create(c, id, iter, arg, 0.)
            }
            js::ITERATOR_PROTO_TO_ARRAY => {
                let values = iter.collect(c, usize::MAX)?;
                arrays::of(c, &values)
            }
            _ => consume(c, id, iter, arg, args.get(1).copied()),
        }
    }
}

fn validate(c: &mut Calls<'_>, id: u32, arg: u64) -> Result<f64, String> {
    if matches!(id, js::ITERATOR_PROTO_TAKE | js::ITERATOR_PROTO_DROP) {
        let n = numbers::coerce(c, arg)?.trunc();
        if n != f64::INFINITY && !(0. ..=9_007_199_254_740_991.).contains(&n) {
            let message = "Iterator limit must be a non-negative safe integer or Infinity.";
            errors::raise(c, builtin::RangeError.id, message);
            return Err(message.into());
        }
        return Ok(n);
    }
    if id != js::ITERATOR_PROTO_TO_ARRAY && !c.callable(arg) {
        return Err("Expected a callable iterator callback.".into());
    }
    Ok(0.)
}

fn consume(
    c: &mut Calls<'_>,
    id: u32,
    iter: ProtocolIterator,
    callback: u64,
    initial: Option<u64>,
) -> Result<u64, String> {
    let mut index = 0.;
    let mut accumulator = match (id, initial) {
        (js::ITERATOR_PROTO_REDUCE, None) => {
            index = 1.;
            iter.step(c)?
                .ok_or("Cannot reduce an empty iterator without an initial value.")?
        }
        _ => initial.unwrap_or(UNDEF),
    };
    while let Some(value) = iter.step(c)? {
        let args = [accumulator, value, enc_f64(index)];
        let args = if id == js::ITERATOR_PROTO_REDUCE {
            &args[..]
        } else {
            &args[1..]
        };
        let result = c
            .host_call(callback, UNDEF, args)
            .inspect_err(|_| iter.close_after_error(c))?;
        match id {
            js::ITERATOR_PROTO_REDUCE => accumulator = result,
            js::ITERATOR_PROTO_FOR_EACH => {}
            _ if c.truthy(result) != (id == js::ITERATOR_PROTO_EVERY) => {
                iter.close(c)?;
                return Ok(if id == js::ITERATOR_PROTO_FIND {
                    value
                } else {
                    enc_bool(c.truthy(result))
                });
            }
            _ => {}
        }
        index += 1.;
    }
    Ok(match id {
        js::ITERATOR_PROTO_REDUCE => accumulator,
        js::ITERATOR_PROTO_EVERY | js::ITERATOR_PROTO_SOME => {
            enc_bool(id == js::ITERATOR_PROTO_EVERY)
        }
        _ => UNDEF,
    })
}

fn flattenable(c: &mut Calls<'_>, source: u64, strings: bool) -> Result<ProtocolIterator, String> {
    if !numbers::is_object(c, source)
        && !(strings && matches!(c.vm.native_cell(source), Some(NativeCell::String(_))))
    {
        return Err("Expected an iterator or iterable object.".into());
    }
    let object = ProtocolIterator::from_iterable(c, source)?.unwrap_or(source);
    ProtocolIterator::get_direct(c, object)
}

fn create(
    c: &mut Calls<'_>,
    class: u32,
    kind: u8,
    proto: u32,
    slots: &[u64],
) -> Result<u64, String> {
    let header = c.layout.object(Some(class), vec![], &[])?[0];
    let mut words = Words::new(slots.len() + 2);
    words[0] = Header::with_kind(header, kind);
    words[2..].copy_from_slice(slots);
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&proto].bits);
    Ok(bits)
}

fn wrapper(c: &mut Calls<'_>, id: u32, receiver: u64, _: &[u64]) -> Result<u64, String> {
    let (object, next) = match c.vm.native_cell(receiver) {
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::JS_WRAP_FOR_VALID_ITERATOR => {
            (o[2], o[3])
        }
        _ => return Err("Expected a wrapped iterator.".into()),
    };
    if id == js::WRAP_FOR_VALID_ITERATOR_PROTO_NEXT {
        return c.host_call(next, object, &[]);
    }
    match ProtocolIterator::call_return(c, object)? {
        Some(result) => Ok(result),
        None => arrays::iterator_result(c, None),
    }
}

fn set_inherited(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
    if !numbers::is_object(c, receiver)
        || receiver == c.bindings.intrinsics[&js::ITERATOR_PROTOTYPE].bits
    {
        return Err("Cannot overwrite the Iterator prototype accessor.".into());
    }
    let key = if id == (js::ITERATOR_PROTO_CONSTRUCTOR | host::SETTER) {
        c.layout.intern(&c.image, "constructor")?
    } else {
        descriptors::property_key(c, c.bindings.intrinsics[&js::SYMBOL_TO_STRING_TAG].bits)?
    };
    let value = args.first().copied().unwrap_or(UNDEF);
    let ok = if descriptors::own(c, receiver, key)?.is_some() {
        objects::set(c, receiver, key, value, receiver)?
    } else {
        descriptors::define_on_receiver(c, receiver, key, value)?
    };
    if !ok {
        return Err("Cannot set the iterator property on this receiver.".into());
    }
    Ok(UNDEF)
}

impl Instance<'_> {
    pub(super) fn bind_iterator_helpers(&mut self) -> Result<(), String> {
        let parent = self.bindings.intrinsics[&js::ITERATOR_PROTOTYPE].bits;
        let global = self.layout.intern(&self.image, builtin::Iterator.name)?;
        self.vm
            .native_cells
            .descriptors
            .entry(self.globals.object.bits)
            .or_default()
            .insert(global, descriptors::WRITABLE | descriptors::CONFIGURABLE);
        self.iterator_function_info(builtin::Iterator.id, "Iterator", 0)?;
        for method in builtin::Iterator.methods {
            if !self.bindings.intrinsics.contains_key(&method.id) {
                continue;
            }
            let (name, length) = match method.name {
                "constructor" => ("get constructor", 0),
                "toStringTag" => ("get [Symbol.toStringTag]", 0),
                "dispose" => ("[Symbol.dispose]", 0),
                "iterator" => ("[Symbol.iterator]", 0),
                "toArray" => ("toArray", 0),
                name => (name, 1),
            };
            self.iterator_function_info(method.id, name, length)?;
        }
        let Some(NativeCell::Symbol(symbol)) = self
            .vm
            .native_cell(self.bindings.intrinsics[&js::SYMBOL_TO_STRING_TAG].bits)
        else {
            return Err("Missing Symbol.toStringTag.".into());
        };
        let tag_key = symbol[9] as u32;
        for (id, key, name) in [
            (
                js::ITERATOR_PROTO_CONSTRUCTOR,
                self.layout.intern(&self.image, "constructor")?,
                "set constructor",
            ),
            (
                js::ITERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                tag_key,
                "set [Symbol.toStringTag]",
            ),
        ] {
            let id = id | host::SETTER;
            let setter = self.native_function(false, crate::engine::U)?;
            self.vm
                .native_cells
                .accessors
                .get_mut(&parent)
                .and_then(|a| a.get_mut(&key))
                .ok_or("Missing Iterator prototype accessor.")?[1] = setter.bits;
            self.bindings.handlers.insert(id, set_inherited);
            self.bindings.intrinsics.insert(id, setter);
            self.iterator_function_info(id, name, 1)?;
        }
        for (proto, next, ret, tag, label, handler) in [
            (
                js::ITERATOR_HELPER_PROTOTYPE,
                js::ITERATOR_HELPER_PROTO_NEXT,
                js::ITERATOR_HELPER_PROTO_RETURN,
                js::ITERATOR_HELPER_PROTO_SYMBOL_TO_STRING_TAG,
                "Iterator Helper",
                helpers::resume as super::builtin::Handler,
            ),
            (
                js::WRAP_FOR_VALID_ITERATOR_PROTOTYPE,
                js::WRAP_FOR_VALID_ITERATOR_PROTO_NEXT,
                js::WRAP_FOR_VALID_ITERATOR_PROTO_RETURN,
                js::WRAP_FOR_VALID_ITERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                "Iterator",
                wrapper as super::builtin::Handler,
            ),
        ] {
            let object = self.object(&[])?;
            self.vm.native_cells.prototypes.insert(object.bits, parent);
            self.bindings.intrinsics.insert(proto, object);
            for (name, id) in [("next", next), ("return", ret)] {
                let function = self.native_function(false, crate::engine::U)?;
                self.bindings.intrinsics.insert(id, function);
                self.bindings.handlers.insert(id, handler);
                self.member(proto, name, id)?;
                self.iterator_function_info(id, name, 0)?;
            }
            let value = self.string(label)?;
            self.bindings.intrinsics.insert(tag, value);
            self.iterator_symbol(
                proto,
                js::SYMBOL_TO_STRING_TAG,
                tag,
                descriptors::CONFIGURABLE,
            )?;
        }
        Ok(())
    }

    fn iterator_function_info(&mut self, id: u32, name: &str, arity: i32) -> Result<(), String> {
        let name_key = self.layout.intern(&self.image, "name")?;
        let length_key = self.layout.intern(&self.image, "length")?;
        let label = self.string(name)?;
        self.intrinsic_property(id, name_key, label.bits, descriptors::CONFIGURABLE);
        self.intrinsic_property(id, length_key, enc_i32(arity), descriptors::CONFIGURABLE);
        Ok(())
    }
}
