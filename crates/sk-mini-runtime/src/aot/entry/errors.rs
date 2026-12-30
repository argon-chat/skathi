use super::{
    descriptors, numbers, objects, operations::calls, strings, Calls, Header, Instance, NativeCell,
    OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{
    builtin, js, op, representation, runtime_error, throw_kind, throw_source, ty,
};
mod unwind;
use redjs::webapi::util::enc_bool;

const PROPERTIES: u8 = descriptors::WRITABLE | descriptors::CONFIGURABLE;

impl Instance<'_> {
    pub(super) fn bind_errors(&mut self) -> Result<(), String> {
        let name_key = self.layout.intern(&self.image, "name")?;
        let message_key = self.layout.intern(&self.image, "message")?;
        let empty = self.string("")?;
        for registration in self.bindings.constructors.values() {
            let class = registration.spec;
            if class.id != js::ERROR && class.parent != Some(js::ERROR) {
                continue;
            }
            let name = self.vm.alloc_native(NativeCell::string(class.name))?;
            let holder = self.bindings.intrinsics[&class.prototype.unwrap()].bits;
            let cells = &mut self.vm.native_cells;
            for (key, value) in [(name_key, name.bits), (message_key, empty.bits)] {
                cells.members.entry(holder).or_default().insert(key, value);
                cells.added_keys.entry(holder).or_default().push(key);
                cells
                    .descriptors
                    .entry(holder)
                    .or_default()
                    .insert(key, PROPERTIES);
            }
        }
        Ok(())
    }
}

fn field(c: &mut Calls<'_>, object: u64, key: u32, value: u64) -> Result<(), String> {
    objects::store(c, object, key, value)?;
    c.vm.native_cells
        .descriptors
        .entry(object)
        .or_default()
        .insert(key, PROPERTIES);
    Ok(())
}

struct Error;
#[skathi_macros::aot_class(Error)]
impl Error {
    #[constructor]
    #[call]
    fn construct(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let proto = c.bindings.constructors[&id].spec.prototype.unwrap();
        let mut words = c.layout.object(None, vec![], &[])?;
        words[0] = Header::with_kind(words[0], ty::ERROR_INSTANCE);
        let object = c.vm.alloc_native(NativeCell::Object(words))?.bits;
        c.vm.native_cells
            .prototypes
            .insert(object, c.bindings.intrinsics[&proto].bits);
        if let Some(&v) = args.first()
            && v != UNDEF
        {
            let key = c.layout.intern(&c.image, "message")?;
            let message = strings::text(c, v)?;
            field(c, object, key, message)?;
        }
        if let Some(&options) = args.get(1)
            && numbers::is_object(c, options)
        {
            let key = c.layout.intern(&c.image, "cause")?;
            if let Some(cause) = objects::get(c, options, key)? {
                field(c, object, key, cause)?;
            }
        }
        Ok(object)
    }

    #[static_method]
    fn is_error(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        Ok(enc_bool(
            match args.first().and_then(|&v| c.vm.native_cell(v)) {
                Some(NativeCell::Object(o) | NativeCell::Host(o, _)) => {
                    Header::kind(o[0]) == ty::ERROR_INSTANCE
                }
                _ => false,
            },
        ))
    }

    #[method]
    fn to_string(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        if !numbers::is_object(c, receiver) {
            return Err("Error.toString requires an object receiver.".into());
        }
        let mut read = |key: &str, default: &str| -> Result<Vec<u16>, String> {
            let key = c.layout.intern(&c.image, key)?;
            let value = objects::get(c, receiver, key)?.unwrap_or(UNDEF);
            if value == UNDEF {
                return Ok(default.encode_utf16().collect());
            }
            let text = strings::text(c, value)?;
            c.primitive_units(text)
        };
        let mut name = read("name", builtin::Error.name)?;
        let message = read("message", "")?;
        if !name.is_empty() && !message.is_empty() {
            name.extend(": ".encode_utf16());
        }
        name.extend(message);
        strings::emit(c, name)
    }
}

struct NativeError;
#[skathi_macros::aot_class(
    EvalError,
    RangeError,
    ReferenceError,
    SyntaxError,
    TypeError,
    URIError
)]
impl NativeError {
    #[constructor]
    #[call]
    fn construct(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        Error::construct(c, id, receiver, args)
    }
}

struct AggregateError;
#[skathi_macros::aot_class(AggregateError)]
impl AggregateError {
    #[constructor]
    #[call]
    fn construct(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let object = Error::construct(c, id, receiver, args.get(1..).unwrap_or_default())?;
        let errors = super::arrays::iterable(c, args.first().copied().unwrap_or(UNDEF))?;
        let list = super::arrays::of(c, &errors)?;
        let key = c.layout.intern(&c.image, "errors")?;
        field(c, object, key, list)?;
        Ok(object)
    }
}

#[skathi_macros::aot_fn]
unsafe fn new_error(
    instance: *const *const RuntimeTable,
    kind: u32,
    message: u64,
    options: u64,
) -> OperationResult {
    // SAFETY: NewError passes the current instance and two rooted JS values.
    let c = unsafe { calls(instance) };
    let result = builtin::ERROR_KINDS
        .get(kind as usize)
        .ok_or_else(|| format!("Unknown AOT error kind {kind}."))
        .and_then(|&id| Error::construct(c, id, UNDEF, &[message, options]));
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn not_iterable(instance: *const *const RuntimeTable, value: u64, _spread: u32) -> u64 {
    // SAFETY: the stub retains the receiver for the duration of the error report.
    let c = unsafe { calls(instance) };
    let kind = match c.vm.native_cell(value) {
        Some(NativeCell::Array(_)) => "array",
        Some(NativeCell::Host(..)) => "host object",
        Some(NativeCell::Collection(words)) if Header::kind(words[0]) == ty::JS_MAP => "Map",
        Some(NativeCell::Collection(_)) => "Set",
        Some(NativeCell::String(_)) => "string",
        Some(_) => "object",
        None if value == super::UNDEF => "undefined",
        None if value == redjs::webapi::util::NULL => "null",
        _ => "primitive",
    };
    type_error(
        c,
        &format!("The AOT image cannot iterate over this {kind}."),
    )
}

struct SuppressedError;
#[skathi_macros::aot_class(SuppressedError)]
impl SuppressedError {
    #[constructor]
    #[call]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let message = args.get(2).copied().unwrap_or(UNDEF);
        let object = Error::construct(c, builtin::SuppressedError.id, UNDEF, &[message])?;
        for (index, name) in ["error", "suppressed"].into_iter().enumerate() {
            let key = c.layout.intern(&c.image, name)?;
            field(c, object, key, args.get(index).copied().unwrap_or(UNDEF))?;
        }
        Ok(object)
    }
}

type Ptr = *const *const RuntimeTable;
const THROWN_VALUE: usize = 0x2330 / 8;
const VM_EXCEPTION: usize = 1;

pub(super) fn make(c: &mut Calls<'_>, id: u32, message: &str) -> Result<u64, String> {
    let text = c.vm.alloc_native(NativeCell::string(message))?;
    Error::construct(c, id, UNDEF, &[text.bits])
}

pub(super) fn throw(c: &mut Calls<'_>, value: u64) -> u64 {
    // The pinned ABI uses 1 for an unwrapped exception in ExceptionWords.
    c.layout.words[c.layout.base + THROWN_VALUE] = value;
    c.layout.vm[VM_EXCEPTION] = 1;
    1
}

pub(super) fn exception_value(c: &Calls<'_>, token: u64) -> Option<u64> {
    match c.vm.native_cell(token) {
        Some(NativeCell::Object(o)) if o[0] == Header::exception().bits() => Some(o[1]),
        _ => None,
    }
}

fn exception_cell(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let mut words = crate::aot::cell::Words::new(2);
    words[0] = Header::exception().bits();
    words[1] = value;
    Ok(c.vm.alloc_native(NativeCell::Object(words))?.bits)
}

fn take_pair(c: &mut Calls<'_>) -> Result<OperationResult, String> {
    let mut value = std::mem::take(&mut c.layout.words[c.layout.base + THROWN_VALUE]);
    let pending = std::mem::take(&mut c.layout.vm[VM_EXCEPTION]);
    if value == 0 && pending > 1 {
        value = pending;
    }
    if value == 0 {
        return Err("No pending JavaScript exception.".into());
    }
    Ok(match exception_value(c, value) {
        Some(raw) => OperationResult {
            value: raw,
            exception: value,
        },
        None => OperationResult {
            value,
            exception: 0,
        },
    })
}

pub(super) fn take_exception(c: &mut Calls<'_>) -> Result<u64, String> {
    Ok(take_pair(c)?.value)
}

pub(super) fn raise(c: &mut Calls<'_>, id: u32, message: &str) -> u64 {
    match make(c, id, message) {
        Ok(value) => throw(c, value),
        Err(error) => c.fail(error),
    }
}

pub(super) fn type_error(c: &mut Calls<'_>, message: &str) -> u64 {
    raise(c, builtin::TypeError.id, message)
}

pub(super) fn host_exception(c: &mut Calls<'_>, message: &str) -> u64 {
    let value = c.layout.words[c.layout.base + THROWN_VALUE];
    if value != 0 {
        throw(c, value);
    } else if c.layout.vm[VM_EXCEPTION] == 0 {
        type_error(c, message);
    }
    0
}

fn runtime(c: &mut Calls<'_>, kind: u32, name: Option<&str>) -> Result<u64, String> {
    let id = match kind {
        runtime_error::UNINITIALIZED_BINDING
        | runtime_error::UNRESOLVABLE_REFERENCE
        | runtime_error::UNINITIALIZED_THIS
        | runtime_error::THIS_ALREADY_BOUND
        | runtime_error::DELETE_SUPER_PROPERTY => builtin::ReferenceError.id,
        runtime_error::OMITTED_FROM_EXECUTABLE | runtime_error::FUNCTION_NOT_COMPILED => {
            builtin::Error.id
        }
        _ => builtin::TypeError.id,
    };
    let message = match kind {
        runtime_error::UNINITIALIZED_BINDING => "Binding accessed before initialization",
        runtime_error::CONSTANT_ASSIGNMENT | runtime_error::IMPORT_ASSIGNMENT => {
            "Cannot assign to a read-only binding"
        }
        runtime_error::UNINITIALIZED_THIS => "Must call super before accessing this",
        runtime_error::THIS_ALREADY_BOUND => "Cannot call super twice",
        runtime_error::DELETE_SUPER_PROPERTY => "Cannot delete a super property",
        runtime_error::UNRESOLVABLE_REFERENCE => "Can't find variable",
        runtime_error::NOT_DESTRUCTURABLE => "Cannot destructure null or undefined",
        runtime_error::DERIVED_CONSTRUCTOR_RESULT => {
            "A derived constructor must return an object or undefined"
        }
        runtime_error::STATIC_PROTO_KEY => "A static class field cannot be named prototype",
        runtime_error::ITERATOR_RESULT_NOT_OBJECT | runtime_error::ITERATOR_NOT_OBJECT => {
            "Iterator result must be an object"
        }
        runtime_error::ITERATOR_WITHOUT_THROW_METHOD => {
            "The iterator does not provide a throw method"
        }
        runtime_error::INVALID_PRIVATE_READ | runtime_error::INVALID_PRIVATE_WRITE => {
            "Cannot access a private field on this object"
        }
        runtime_error::INVALID_PRIVATE_BRAND => "Invalid private class receiver",
        runtime_error::PRIVATE_FIELD_EXISTS => "Cannot initialize a private field twice",
        runtime_error::PRIVATE_METHOD_WRITE | runtime_error::PRIVATE_ACCESSOR_WITHOUT_SETTER => {
            "Private member has no setter"
        }
        runtime_error::PRIVATE_ACCESSOR_WITHOUT_GETTER => "Private member has no getter",
        runtime_error::STATIC_PRIVATE_IN_NOT_OBJECT => {
            "The right side of a private in expression must be an object"
        }
        runtime_error::SPREAD_RESULT_NOT_OBJECT => "Spread iterator result must be an object",
        runtime_error::OMITTED_FROM_EXECUTABLE | runtime_error::FUNCTION_NOT_COMPILED => {
            "The requested function was not compiled into this application"
        }
        runtime_error::ASYNC_FROM_SYNC_ITERATOR_MISSING => "The value must provide an iterator",
        runtime_error::ASYNC_FROM_SYNC_ITERATOR_NOT_OBJECT => {
            "An iterator method must return an object"
        }
        runtime_error::RESOURCE_NOT_OBJECT => {
            "Disposable value must be an object, null, or undefined"
        }
        runtime_error::DISPOSE_METHOD_ABSENT => "Disposable value has no dispose method",
        runtime_error::DISPOSE_METHOD_NOT_CALLABLE => "Dispose method must be callable",
        _ => return Err(format!("Unknown AOT runtime error kind {kind}.")),
    };
    if let Some(name) = name {
        make(c, id, &format!("{message}: {name}"))
    } else {
        make(c, id, message)
    }
}

fn literal(c: &Calls<'_>, id: u32) -> Option<String> {
    if id == u32::MAX {
        return None;
    }
    let (text, wide) = c.image.text_by_id(id)?;
    Some(if wide {
        String::from_utf16_lossy(
            &text
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>(),
        )
    } else {
        text.iter().copied().map(char::from).collect()
    })
}

#[skathi_macros::aot_fn]
unsafe fn runtime_error(p: Ptr, kind: u32) -> u64 {
    // SAFETY: the stub supplies the current image instance.
    let c = unsafe { calls(p) };
    runtime(c, kind, None).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn named_error(p: Ptr, kind: u32, name: u32) -> u64 {
    // SAFETY: the stub supplies the current image instance.
    let c = unsafe { calls(p) };
    let name = literal(c, name);
    runtime(c, kind, name.as_deref()).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn suppressed(p: Ptr, error: u64, previous: u64) -> u64 {
    // SAFETY: both thrown values are live in the cleanup frame.
    let c = unsafe { calls(p) };
    SuppressedError::construct(c, &[error, previous]).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn throw_runtime(p: Ptr, kind: u32) -> u64 {
    // SAFETY: the stub supplies the current image instance.
    let c = unsafe { calls(p) };
    match runtime(c, kind, None) {
        Ok(error) => throw(c, error),
        Err(e) => c.fail(e),
    }
}

#[skathi_macros::aot_fn]
unsafe fn throw_value(p: Ptr, value: u64) -> u64 {
    // SAFETY: the calling frame keeps the thrown value live.
    throw(unsafe { calls(p) }, value)
}

#[skathi_macros::aot_fn]
unsafe fn throw_to_handler(p: Ptr, value: u64) -> u64 {
    // SAFETY: the throwing frame owns the instance and value.
    let c = unsafe { calls(p) };
    match exception_cell(c, value) {
        Ok(token) => {
            c.layout.words[c.layout.base + THROWN_VALUE] = 0;
            c.layout.vm[VM_EXCEPTION] = token;
            token
        }
        Err(e) => c.fail(e),
    }
}

#[skathi_macros::aot_fn]
unsafe fn throw_after_cleanup(p: Ptr, value: u64, kept: u64) -> u64 {
    // SAFETY: the calling cleanup frame keeps the thrown value live.
    let c = unsafe { calls(p) };
    let start = c.vm.code.0 as u64;
    let offset = kept.wrapping_sub(start);
    if offset < c.image.executable().len() as u64 {
        c.layout.throw_origin = Some(offset as usize);
    } else if exception_value(c, kept) == Some(value) {
        return throw(c, kept);
    }
    throw(c, value)
}

#[skathi_macros::aot_fn]
unsafe fn catch(p: Ptr) -> u64 {
    // SAFETY: only the current frame can consume its pending throw.
    let c = unsafe { calls(p) };
    take_exception(c).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn catch_pair(p: Ptr) -> OperationResult {
    // SAFETY: the exception belongs to the calling catch or cleanup block.
    let c = unsafe { calls(p) };
    take_pair(c).unwrap_or_else(|e| OperationResult {
        value: c.fail(e),
        exception: 0,
    })
}

#[skathi_macros::aot_fn]
unsafe fn catch_exception(p: Ptr) -> u64 {
    // SAFETY: the cleanup block retains the token until it rethrows or returns.
    let c = unsafe { calls(p) };
    take_pair(c)
        .and_then(|pair| {
            if pair.exception != 0 {
                Ok(pair.exception)
            } else {
                exception_cell(c, pair.value)
            }
        })
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn bad_parent(p: Ptr) -> OperationResult {
    // SAFETY: the constructor frame supplies its active instance.
    let c = unsafe { calls(p) };
    OperationResult {
        value: UNDEF,
        exception: type_error(c, "The constructor did not return an object"),
    }
}

#[skathi_macros::aot_fn]
unsafe fn overflow(p: Ptr) -> u64 {
    // SAFETY: the stack check passes its active instance.
    let c = unsafe { calls(p) };
    raise(
        c,
        builtin::RangeError.id,
        "Maximum call stack size exceeded",
    )
}

#[skathi_macros::aot_fn]
unsafe fn check_list(p: Ptr, source: u64) -> u64 {
    const MAX_LIST: usize = 0x1000_0000;
    // SAFETY: the spreading frame roots source throughout the length check.
    let c = unsafe { calls(p) };
    let count = match c.vm.native_cell(source) {
        Some(NativeCell::Array(a)) => a.len(),
        Some(NativeCell::String(s)) if s.len() as usize > MAX_LIST => {
            char::decode_utf16((0..s.len() as usize).filter_map(|i| s.unit(i))).count()
        }
        Some(NativeCell::Host(o, _)) if super::typed::view(c, source).is_some() => o[3] as usize,
        _ => 0,
    };
    if count > MAX_LIST {
        raise(
            c,
            builtin::RangeError.id,
            "Too many elements to spread into a list",
        )
    } else {
        0
    }
}

#[skathi_macros::aot_fn]
unsafe fn throw_at_site(p: Ptr, registers: *const u64, site: *const u8, source: u32) -> u64 {
    // SAFETY: the throw stub spills general registers in ABI order.
    let c = unsafe { calls(p) };
    let offset = (site as usize).wrapping_sub(c.vm.code.0 as usize);
    let code = c.image.executable();
    let behind_call = |index: usize| {
        let code = code.get(offset..)?;
        if cfg!(target_arch = "aarch64") {
            super::side::u32_at(code, index)
        } else {
            let bytes = code.get(index * 5..index * 5 + 5)?;
            (bytes[0] == 0xa9).then(|| crate::aot::word(bytes, 1))
        }
    };
    let (word, wide) = match source {
        throw_source::WORDS_AFTER_CALL => (behind_call(0), behind_call(1)),
        throw_source::WORD_IN_REGISTER => {
            const THROW_REGISTER: usize = if cfg!(target_arch = "aarch64") {
                16
            } else {
                11
            };
            // SAFETY: AOTStubRegisters pins throwWordGPR in the saved bank.
            let bits = unsafe { *registers.add(THROW_REGISTER) };
            (Some(bits as u32), Some((bits >> 32) as u32))
        }
        throw_source::FAULT_SITE => match super::side::fault_site(&c.image, offset) {
            Some((word, wide, _)) => (Some(word), Some(wide)),
            None => (None, None),
        },
        _ => (None, None),
    };
    let Some(word) = word else {
        return c.fail("Invalid AOT throw site.".into());
    };
    let register = word & 31;
    let kind = (word >> 5) & 7;
    let representation = (word >> 8) & 15;
    let from_receiver = word & (1 << 14) != 0;
    let narrow = word >> 15;
    let name = if word & (1 << 12) != 0 {
        wide
    } else if kind == throw_kind::UNINITIALIZED_BINDING && from_receiver {
        Some((register << 17) | narrow)
    } else {
        (narrow != (1 << 17) - 1).then_some(narrow)
    }
    .and_then(|id| literal(c, id));
    let reason = match kind {
        throw_kind::NULLISH_READ => "Cannot read a property of null or undefined",
        throw_kind::NULLISH_WRITE => "Cannot assign a property of null or undefined",
        throw_kind::NULLISH_ITERATE | throw_kind::NULLISH_SPREAD => {
            "Cannot iterate null or undefined"
        }
        throw_kind::UNINITIALIZED_BINDING => {
            return match runtime(c, runtime_error::UNINITIALIZED_BINDING, name.as_deref()) {
                Ok(error) => throw(c, error),
                Err(e) => c.fail(e),
            }
        }
        throw_kind::NOT_A_FUNCTION => "Value is not callable",
        throw_kind::ERROR_WITH_MESSAGE if from_receiver => {
            return c.fail("Value failed a compiled type check.".into())
        }
        throw_kind::ERROR_WITH_MESSAGE if representation == representation::RAW_WORD => {
            return match runtime(c, register, name.as_deref()) {
                Ok(error) => throw(c, error),
                Err(e) => c.fail(e),
            }
        }
        throw_kind::ERROR_WITH_MESSAGE => {
            let Some(&id) = builtin::ERROR_KINDS.get(register as usize) else {
                return c.fail("Invalid error kind at AOT throw site.".into());
            };
            return raise(c, id, name.as_deref().unwrap_or_default());
        }
        throw_kind::NULLISH_UPDATE => "Cannot update a property of null or undefined",
        _ => return c.fail("Invalid AOT throw kind.".into()),
    };
    type_error(c, reason)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_ERROR] = new_error as *const ();
    slots[op::NEW_RUNTIME_ERROR] = runtime_error as *const ();
    slots[op::NEW_RUNTIME_ERROR_WITH_NAME] = named_error as *const ();
    slots[op::NEW_SUPPRESSED_ERROR] = suppressed as *const ();
    slots[op::THROW_RUNTIME_ERROR] = throw_runtime as *const ();
    slots[op::THROW] = throw_value as *const ();
    slots[op::THROW_TO_HANDLER_IN_FUNCTION] = throw_to_handler as *const ();
    slots[op::THROW_AFTER_CLEANUP] = throw_after_cleanup as *const ();
    slots[op::CATCH] = catch as *const ();
    slots[op::CATCH_EXCEPTION] = catch_exception as *const ();
    slots[op::CATCH_VALUE_AND_EXCEPTION] = catch_pair as *const ();
    slots[op::THROW_BECAUSE_PARENT_MADE_NO_OBJECT] = bad_parent as *const ();
    slots[op::THROW_IF_TOO_LONG_FOR_LIST] = check_list as *const ();
    slots[op::THROW_STACK_OVERFLOW_ERROR] = overflow as *const ();
    slots[op::THROW_AT_SITE] = throw_at_site as *const ();
    slots[op::THROW_NOT_ITERABLE] = not_iterable as *const ();
    unwind::install(slots);
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn translate(p: Ptr, slot: usize) -> u64 {
    if !crate::aot::abi::CAN_THROW[slot] {
        return 0;
    }
    // SAFETY: the guard invokes this only after the offending Rust callback has returned.
    let c = unsafe { calls(p) };
    let Some(error) = c.error.take() else {
        return 0;
    };
    c.failed = 0;
    let pending = c.layout.words[c.layout.base + THROWN_VALUE];
    if pending != 0 {
        return throw(c, pending);
    }
    let id = match slot {
        op::THROW_STACK_OVERFLOW_ERROR => builtin::RangeError.id,
        _ => builtin::TypeError.id,
    };
    match make(c, id, &error) {
        Ok(value) => throw(c, value),
        Err(e) => {
            c.fail(e);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::tests::{compile, fixture},
        Image, Value,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn nested_callback_throw_keeps_object_identity() {
        let bytes = compile(
            r#"
            export function probe(key: "map", marker: object) {
                try { [1,2][key](() => { throw marker; }); }
                catch (e) { return e === marker; }
                return false;
            }
            Object.assign(globalThis, {probe});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this fixture only publishes the closed function on globalThis.
        unsafe { m.evaluate(1) }.unwrap();
        let probe = m.global("probe").unwrap();
        let method = m.string("map").unwrap();
        let marker = m.object(&[]).unwrap();
        // SAFETY: both inputs are rooted while the callback is re-entered.
        let result = unsafe { m.call(&probe, &[method, marker]) }.unwrap();
        assert_eq!(result.as_bool(), Some(true));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_callbacks_enter_the_surrounding_catch() {
        fixture(
            r#"(text: string, method: "parse", obj: object) {
            let count = 0;
            try { JSON[method](text); } catch (e) { if (e instanceof SyntaxError) count += 1; }
            try { decodeURIComponent(text); } catch (e) { if (e instanceof URIError) count += 2; }
            try { Object.keys(obj); } catch (e) { if (e instanceof TypeError) count += 4; }
            return count;
        }"#,
            |m, f| {
                let text = m.string("%!").unwrap();
                let method = m.string("parse").unwrap();
                // SAFETY: the entry receives rooted strings and a null argument for Object.keys.
                let value = unsafe { m.call(f, &[text, method, Value::NULL]) }.unwrap();
                assert_eq!(value.as_number(), Some(7.));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn operation_results_and_catch_slots_keep_the_original_value() {
        fixture("(test: number) { return test; }", |m, _| {
            let array = m.array(&[Value::number(1.)]).unwrap();
            let label = m.string("failure").unwrap();
            // SAFETY: this fixture remains pinned until all synchronous operations finish.
            unsafe { m.context() };
            crate::aot::entry::callbacks::with_frame(&mut m.vm, |frame| {
                let key = frame.layout.key(&frame.image, "probe")?;
                // SAFETY: all direct entry calls use the live instance and its own rooted values.
                let error = frame.run_native(|p| unsafe {
                    let p = p.cast();
                    assert_eq!(check_list(p, array.bits), 0);
                    assert_ne!(throw_value(p, label.bits), 0);
                    assert_eq!(catch(p), label.bits);
                    let token = throw_to_handler(p, array.bits);
                    assert_eq!(catch_exception(p), token);
                    assert_ne!(throw_after_cleanup(p, array.bits, token), 0);
                    let pair = catch_pair(p);
                    assert_eq!((pair.value, pair.exception), (array.bits, token));
                    assert_ne!(throw_after_cleanup(p, array.bits, 0), 0);
                    assert_eq!(catch_pair(p).value, array.bits);
                    assert_ne!(bad_parent(p).exception, 0);
                    assert_ne!(catch(p), 0);
                    assert_ne!(overflow(p), 0);
                    assert_ne!(catch(p), 0);
                    assert_ne!(throw_runtime(p, runtime_error::CONSTANT_ASSIGNMENT), 0);
                    assert_ne!(catch(p), 0);
                    let named = named_error(p, runtime_error::UNRESOLVABLE_REFERENCE, key);
                    assert_ne!(named, 0);
                    let first = runtime_error(p, runtime_error::INVALID_PRIVATE_READ);
                    suppressed(p, first, named)
                })?;
                let key = frame.layout.intern(&frame.image, "suppressed")?;
                let previous = objects::get(frame, error, key)?.unwrap();
                assert_eq!(
                    objects::parent(frame, previous),
                    frame.bindings.intrinsics[&builtin::ReferenceError.prototype.unwrap()].bits
                );
                let key = frame.layout.intern(&frame.image, "message")?;
                let text = objects::get(frame, previous, key)?.unwrap();
                assert!(String::from_utf16_lossy(&frame.primitive_units(text)?).contains("probe"));
                assert!(take_exception(frame).is_err());
                Ok(())
            })
            .unwrap();
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn catch_native_throw_and_resume() {
        fixture(
            r#"(which: number, x: {q: number} & (() => number)) {
            try {
                if (which === 0) return x.q;
                if (which === 1) return x();
                if (which === 2) throw new RangeError("bad");
                return 99;
            } catch (e) {
                if (e instanceof RangeError) return e.message === "bad" ? 11 : 12;
                return e instanceof TypeError ? 10 : 9;
            }
        }"#,
            |m, f| {
                assert!(m.image.uses(op::LOOKUP_EXCEPTION_HANDLER));
                for (which, expected) in [(0., 10.), (1., 10.), (2., 11.), (3., 99.)] {
                    // SAFETY: this fixture only accesses the rooted argument or throws.
                    let value = unsafe { m.call(f, &[Value::number(which), Value::NULL]) }.unwrap();
                    assert_eq!(value.as_number(), Some(expected), "{which}");
                    m.collect(true);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn unwind_keeps_the_value_through_finally_and_callbacks() {
        let bytes = compile(
            r#"
            export function probe(f, x, label) {
                let count = 0;
                try {
                    try { f(x); }
                    finally { count++; }
                } catch (error) {
                    return error === x && count === 1 && label === "held";
                }
                return false;
            }
            export function fail(x) { throw x; }
            Object.assign(globalThis, {probe, fail});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this fixture only publishes the two closed functions to the global object.
        unsafe { m.evaluate(1) }.unwrap();
        let probe = m.global("probe").unwrap();
        let fail = m.global("fail").unwrap();
        let held = m.string("held").unwrap();
        let owner = m.object(&[]).unwrap();
        for value in [Value::number(42.), Value::NULL, Value::UNDEFINED, owner] {
            // SAFETY: these two closed functions receive only rooted arguments.
            let result = unsafe { m.call(&probe, &[fail.clone(), value, held.clone()]) }.unwrap();
            assert_eq!(result.as_bool(), Some(true));
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn uncaught_custom_errors_use_only_data_properties() {
        fixture(
            r#"(getter: boolean) {
                globalThis.messageReads = 0;
                if (getter) throw { get message() {
                    globalThis.messageReads++;
                    throw new Error("reentered");
                } };
                function Failure(text: string) { this.message = text; }
                throw new Failure("assertion failed");
            }"#,
            |m, f| {
                for (getter, expected) in
                    [(false, "assertion failed"), (true, "JavaScript exception")]
                {
                    // SAFETY: this synchronous entry receives only a boxed boolean.
                    let error = unsafe { m.call(f, &[Value::boolean(getter)]) }.unwrap_err();
                    assert!(error.contains(expected), "{error}");
                    assert_eq!(m.global("messageReads").unwrap().as_number(), Some(0.));
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn subsequent_calls_survive_an_uncaught_throw() {
        fixture(
            "(x: number) { if (x < 0) throw new Error('test failure'); return x; }",
            |m, f| {
                assert!(m.image.uses(op::THROW) || m.image.uses(op::THROW_AT_SITE));
                // SAFETY: the same trusted numeric entry is invoked before and after the throw.
                unsafe {
                    let error = m.call(f, &[Value::number(-1.)]).unwrap_err();
                    assert!(error.contains("test failure"), "{error}");
                    assert_eq!(
                        m.call(f, &[Value::number(4.)]).unwrap().as_number(),
                        Some(4.)
                    );
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn suppressed_errors_preserve_both_causes() {
        fixture(
            r#"(first, second) {
            const e = new SuppressedError(first, second, "cleanup");
            return e instanceof Error && e instanceof SuppressedError &&
                e.name === "SuppressedError" && e.message === "cleanup" &&
                e.error === first && e.suppressed === second &&
                !Object.keys(e).length;
        }"#,
            |m, f| {
                // SAFETY: both numeric inputs are boxed and the constructor is registered.
                let value = unsafe { m.call(f, &[Value::number(3.), Value::number(4.)]) }.unwrap();
                assert_eq!(value.as_bool(), Some(true));
            },
        );
    }
}
