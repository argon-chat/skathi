use super::{
    arrays, descriptors, intrinsics::OBJECT_PROTOTYPE, numbers, objects, operations::calls, Calls,
    Header, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{js, op, ty};
use crate::aot::cell::Words;
use redjs::webapi::util::{enc_i32, NULL};

const MAX_ARGUMENTS: usize = 0x10_0000;
const BUILTIN_FLAGS: u8 = descriptors::WRITABLE | descriptors::CONFIGURABLE;
type InstancePtr = *const *const RuntimeTable;

mod mapped {
    use super::*;
    use crate::aot::closure::ClosureInfo;

    // DirectArguments has a JSObject prefix, descriptor pointer, callee, length/capacity and map pointer.
    const CALLEE: usize = 3;
    const LENGTH: usize = 4;
    const MAP: usize = 5;
    const SLOTS: usize = 6;

    fn capacity(words: &Words) -> usize {
        (words[LENGTH] >> 32) as usize
    }

    fn flag(words: &Words, index: usize) -> (usize, u64) {
        (SLOTS + capacity(words) + index / 8, 1 << (index % 8 * 8))
    }

    pub(in crate::aot::entry) fn mapped_slot(
        c: &Calls<'_>,
        words: &Words,
        key: u32,
    ) -> Option<usize> {
        if Header::kind(words[0]) != ty::DIRECT_ARGUMENTS {
            return None;
        }
        let index = objects::index(c, key)?;
        if index >= words[LENGTH] as u32 as usize {
            return None;
        }
        let (word, mask) = flag(words, index);
        (words[word] & mask == 0).then_some(SLOTS + index)
    }

    pub(in crate::aot::entry) fn detach(
        c: &mut Calls<'_>,
        base: u64,
        key: u32,
        value: Option<u64>,
    ) {
        if let Some(NativeCell::Object(words)) = c.vm.native_cell(base)
            && let Some(slot) = mapped_slot(c, words, key)
            && let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(base)
        {
            let (word, mask) = flag(words, slot - SLOTS);
            words[word] |= mask;
            if let Some(value) = value {
                words[slot] = value;
            }
            let current = words[slot];
            c.vm.native_cells
                .members
                .entry(base)
                .or_default()
                .insert(key, current);
            c.vm.native_store(base);
        }
    }

    pub(in crate::aot::entry) fn freeze(c: &mut Calls<'_>, base: u64) {
        let Some(NativeCell::Object(words)) = c.vm.native_cell(base) else {
            return;
        };
        if Header::kind(words[0]) != ty::DIRECT_ARGUMENTS {
            return;
        }
        let keys =
            c.vm.native_cells
                .added_keys
                .get(&base)
                .cloned()
                .unwrap_or_default();
        for key in keys {
            detach(c, base, key, None);
        }
    }

    pub(super) fn allocate(
        c: &mut Calls<'_>,
        callee: u64,
        count: usize,
        values: &[u64],
    ) -> Result<u64, String> {
        let flags = SLOTS + values.len();
        let mut words = Words::new(flags + count.div_ceil(8));
        let header = c.layout.object(None, vec![], &[])?[0];
        words[0] = Header::with_kind(header, ty::DIRECT_ARGUMENTS);
        words[CALLEE] = callee;
        words[LENGTH] = count as u64 | (values.len() as u64) << 32;
        // Non-null map makes the image consult the materialized length and indexed descriptors.
        words[MAP] = words.address() + (flags * 8) as u64;
        words[SLOTS..flags].copy_from_slice(values);
        let object = c.vm.alloc_native(NativeCell::Object(words))?.bits;
        let keys = (0..count)
            .map(|i| c.layout.intern(&c.image, &i.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        c.vm.native_cells.added_keys.insert(object, keys);
        Ok(object)
    }

    pub(super) fn formal_count(c: &Calls<'_>, callee: u64) -> Result<usize, String> {
        let Some(NativeCell::Closure(closure)) = c.vm.native_cell(callee) else {
            return Err("Expected a compiled function for mapped arguments.".into());
        };
        Ok(ClosureInfo::read(&c.image, closure.number())?.length)
    }

    unsafe extern "sysv64" fn create(
        instance: InstancePtr,
        callee: u64,
        count: u32,
        rest: u64,
        parameters: *const u64,
    ) -> OperationResult {
        // SAFETY: the image spills all formal parameters, including absent arguments.
        unsafe { from_frame(instance, Some(callee), count, rest, parameters) }
    }

    fn parameter(
        c: &mut Calls<'_>,
        base: u64,
        index: u32,
        value: Option<u64>,
    ) -> Result<u64, String> {
        let index = index as usize;
        let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(base) else {
            return Err("Expected a mapped arguments object.".into());
        };
        if Header::kind(words[0]) != ty::DIRECT_ARGUMENTS || index >= capacity(words) {
            return Err("Invalid mapped parameter index.".into());
        }
        if let Some(value) = value {
            words[SLOTS + index] = value;
            c.vm.native_store(base);
            Ok(value)
        } else {
            Ok(words[SLOTS + index])
        }
    }

    unsafe extern "sysv64" fn get(instance: InstancePtr, base: u64, index: u32) -> u64 {
        // SAFETY: the stub retains the arguments object through the slot read.
        let c = unsafe { calls(instance) };
        parameter(c, base, index, None).unwrap_or_else(|e| c.fail(e))
    }

    unsafe extern "sysv64" fn set(instance: InstancePtr, base: u64, index: u32, value: u64) {
        // SAFETY: the stub retains the arguments object and boxed value through the store.
        let c = unsafe { calls(instance) };
        if let Err(e) = parameter(c, base, index, Some(value)) {
            c.fail(e);
        }
    }

    pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
        slots[op::CREATE_MAPPED_ARGUMENTS] = create as *const ();
        slots[op::GET_MAPPED_ARGUMENT] = get as *const ();
        slots[op::SET_MAPPED_ARGUMENT] = set as *const ();
    }
}
pub(super) use mapped::{detach, freeze, mapped_slot};

pub(super) fn values(c: &mut Calls<'_>, list: u64) -> Result<Vec<u64>, String> {
    if !numbers::is_object(c, list) {
        return Err("Expected an array-like object for the argument list.".into());
    }
    let len = if matches!(c.vm.native_cell(list), Some(NativeCell::Array(_)))
        || super::typed::view(c, list).is_some()
    {
        arrays::access::length(c, list)?
    } else {
        let length = c.layout.intern(&c.image, "length")?;
        let value = objects::get(c, list, length)?.unwrap_or(UNDEF);
        numbers::coerce(c, value)? as usize
    };
    if len > MAX_ARGUMENTS {
        return Err("Too many arguments for an AOT call.".into());
    }
    (0..len)
        .map(|index| arrays::access::element(c, list, index, false))
        .collect()
}

fn optional(c: &mut Calls<'_>, list: u64) -> Result<Vec<u64>, String> {
    if matches!(list, NULL | UNDEF) {
        Ok(Vec::new())
    } else {
        values(c, list)
    }
}

pub(super) fn apply(
    c: &mut Calls<'_>,
    callee: u64,
    receiver: u64,
    list: u64,
) -> Result<u64, String> {
    if !c.callable(callee) {
        return Err("The AOT call target is not a function.".into());
    }
    let args = optional(c, list)?;
    c.host_call(callee, receiver, &args)
}

fn result(c: &mut Calls<'_>, value: Result<u64, String>) -> OperationResult {
    OperationResult {
        value: value.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn call_list(
    p: InstancePtr,
    callee: u64,
    receiver: u64,
    list: u64,
) -> OperationResult {
    // SAFETY: the calling stub retains the operands across getters and the forwarded call.
    let c = unsafe { calls(p) };
    let value = apply(c, callee, receiver, list);
    result(c, value)
}

unsafe extern "sysv64" fn new_list(p: InstancePtr, list: u64) -> OperationResult {
    // SAFETY: the invoking image keeps the source alive during indexed reads.
    let c = unsafe { calls(p) };
    let value = optional(c, list).and_then(|args| arrays::of(c, &args));
    result(c, value)
}

unsafe extern "sysv64" fn read_list(p: InstancePtr, list: u64) -> OperationResult {
    // SAFETY: the invoking image keeps the source alive during indexed reads.
    let c = unsafe { calls(p) };
    let value = values(c, list).and_then(|args| {
        // The list-call stub consumes a JSCellButterfly directly, with the values after the indexing header.
        let len = args.len() as u64;
        let mut words = Words::new(2 + args.len());
        words[0] = Header::class_token().bits();
        words[1] = len << 32 | len;
        words[2..].copy_from_slice(&args);
        c.vm.alloc_native(NativeCell::Object(words)).map(|v| v.bits)
    });
    result(c, value)
}

unsafe extern "sysv64" fn prepend(
    p: InstancePtr,
    count: u32,
    prefix: *const u64,
    list: u64,
) -> OperationResult {
    // SAFETY: the list stub spills count boxed words before the trailing array.
    let c = unsafe { calls(p) };
    let value = (|| {
        let Some(NativeCell::Array(tail)) = c.vm.native_cell(list) else {
            return Err("Expected an array at the end of the AOT argument list.".into());
        };
        let tail_len = tail.len();
        let len = count as usize + tail_len;
        if len > MAX_ARGUMENTS {
            return Err("Too many arguments for an AOT call.".into());
        }
        let mut args = Vec::with_capacity(len);
        // SAFETY: the active frame owns the prefix through this copy.
        args.extend_from_slice(unsafe { arrays::arguments(count, prefix) }?);
        for index in 0..tail_len {
            args.push(arrays::access::element(c, list, index, false)?);
        }
        arrays::of(c, &args)
    })();
    result(c, value)
}

fn check_forward(c: &mut Calls<'_>, callee: u64, receiver: u64, list: u64) -> Result<(), String> {
    let method = c.bindings.dispatch.get(&callee).copied();
    let target = match method {
        Some(js::FUNCTION_PROTO_APPLY | js::FUNCTION_PROTO_CALL) => receiver,
        _ => callee,
    };
    if !c.callable(target) {
        return Err("The AOT call target is not a function.".into());
    }
    if method == Some(js::FUNCTION_PROTO_APPLY)
        && !matches!(list, NULL | UNDEF)
        && !numbers::is_object(c, list)
    {
        return Err("Expected an array-like object for the argument list.".into());
    }
    Ok(())
}

unsafe extern "sysv64" fn require_forward(
    p: InstancePtr,
    callee: u64,
    receiver: u64,
    list: u64,
) -> u64 {
    // SAFETY: all three operands are rooted by the caller until this guard returns.
    let c = unsafe { calls(p) };
    if let Err(e) = check_forward(c, callee, receiver, list) {
        c.fail(e);
    }
    0
}

fn parameter_count(count: u32, rest: usize) -> Result<usize, String> {
    let count = count as usize;
    if count > MAX_ARGUMENTS || rest > count {
        return Err("Invalid AOT arguments count or rest length.".into());
    }
    Ok(count - rest)
}

fn materialize(
    c: &mut Calls<'_>,
    callee: Option<u64>,
    count: usize,
    values: &[u64],
) -> Result<u64, String> {
    let object = if let Some(callee) = callee {
        mapped::allocate(c, callee, count, values)?
    } else {
        let object = c.new_object(c.bindings.intrinsics[&OBJECT_PROTOTYPE].bits)?;
        for (i, &bits) in values.iter().enumerate() {
            let key = c.layout.intern(&c.image, &i.to_string())?;
            objects::store(c, object, key, bits)?;
        }
        object
    };
    let length = c.layout.intern(&c.image, "length")?;
    let Some(NativeCell::Symbol(symbol)) =
        c.vm.native_cell(c.bindings.intrinsics[&js::SYMBOL_ITERATOR].bits)
    else {
        return Err("Missing AOT iterator symbol.".into());
    };
    let iterator = symbol[9] as u32;
    let iterator_fn = c.bindings.intrinsics[&js::ARRAY_PROTO_VALUES].bits;
    let callee = callee
        .map(|v| c.layout.intern(&c.image, "callee").map(|key| (key, v)))
        .transpose()?;
    for (key, value) in [(length, enc_i32(count as i32)), (iterator, iterator_fn)]
        .into_iter()
        .chain(callee)
    {
        objects::store(c, object, key, value)?;
        c.vm.native_cells
            .descriptors
            .entry(object)
            .or_default()
            .insert(key, BUILTIN_FLAGS);
    }
    Ok(object)
}

unsafe fn from_frame(
    instance: InstancePtr,
    callee: Option<u64>,
    count: u32,
    rest: u64,
    parameters: *const u64,
) -> OperationResult {
    // SAFETY: the stub keeps the frame, rest array and parameter buffer live.
    let (c, top) = unsafe { (calls(instance), (**instance).return_stack.addr()) };
    let value = (|| {
        let Some(NativeCell::Array(array)) = c.vm.native_cell(rest) else {
            return Err("Expected an AOT rest array.".into());
        };
        let n = parameter_count(count, array.len())?;
        let spilled = match callee {
            Some(callee) => mapped::formal_count(c, callee)?,
            None => n,
        };
        if spilled < n {
            return Err("The AOT argument list exceeds its parameter buffer.".into());
        }
        if spilled != 0
            && (parameters.addr() <= std::ptr::addr_of!(count).addr()
                || top
                    .checked_sub(parameters.addr())
                    .is_none_or(|room| room < spilled * 8))
        {
            return Err("AOT parameters exceed the current call frame.".into());
        }
        // SAFETY: the spill range lies inside the invocation and arguments checks alignment.
        let slice = unsafe { arrays::arguments(spilled as u32, parameters) }?;
        let count = count as usize;
        let mut values = Vec::with_capacity(count.max(spilled));
        values.extend_from_slice(&slice[..n]);
        for i in 0..count - n {
            values.push(arrays::access::element(c, rest, i, false)?);
        }
        if count < spilled {
            values.extend_from_slice(&slice[count..]);
        }
        materialize(c, callee, count, &values)
    })();
    result(c, value)
}

unsafe extern "sysv64" fn create(
    instance: InstancePtr,
    count: u32,
    rest: u64,
    parameters: *const u64,
) -> OperationResult {
    // SAFETY: this operation receives a live spill buffer from the invoking image.
    unsafe { from_frame(instance, None, count, rest, parameters) }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::APPLY] = call_list as *const ();
    slots[op::NEW_ARGUMENT_LIST] = new_list as *const ();
    slots[op::READ_ARGUMENT_LIST] = read_list as *const ();
    slots[op::NEW_LIST_OF_ARGUMENTS] = prepend as *const ();
    slots[op::THROW_UNLESS_FORWARDED_CALL_CAN_BE_MADE] = require_forward as *const ();
    slots[op::CREATE_UNMAPPED_ARGUMENTS] = create as *const ();
    mapped::install(slots);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{
            tests::{compile, compile_named},
            Instance,
        },
        Image, Value,
    };

    #[test]
    fn count_includes_the_rest_array() {
        assert_eq!(parameter_count(0, 0).unwrap(), 0);
        assert_eq!(parameter_count(4, 4).unwrap(), 0);
        assert_eq!(parameter_count(4, 2).unwrap(), 2);
        assert!(parameter_count(1, 2).is_err());
        assert!(parameter_count(u32::MAX, 0).is_err());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn invalid_apply_target_does_not_read_length() {
        crate::aot::entry::tests::fixture(
            "() { return {reads:0, get length(){ this.reads++; return 0; }}; }",
            |m, f| {
                // SAFETY: the returned object and the synchronous frame share the same owner.
                let list = unsafe { m.call(f, &[]) }.unwrap();
                // SAFETY: m stays pinned while accessing the arguments object.
                unsafe { m.context() };
                crate::aot::entry::callbacks::with_frame(&mut m.vm, |frame| {
                    let method = frame.bindings.intrinsics[&js::FUNCTION_PROTO_APPLY].bits;
                    assert!(check_forward(frame, method, UNDEF, list.bits).is_err());
                    assert!(apply(frame, UNDEF, NULL, list.bits).is_err());
                    let key = frame.layout.intern(&frame.image, "reads")?;
                    assert_eq!(objects::get(frame, list.bits, key)?, Some(enc_i32(0)));
                    Ok(())
                })
                .unwrap();
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn list_stub_receives_a_traced_butterfly_and_fresh_arguments() {
        crate::aot::entry::tests::fixture("(a: number,b: number) { return a + b; }", |m, f| {
            let list = m.array(&[Value::number(4.)]).unwrap();
            let text = m.string("payload").unwrap();
            // SAFETY: this fixture keeps m pinned for the lifetime of the synchronous frame.
            unsafe { m.context() };
            let cell = crate::aot::entry::callbacks::with_frame(&mut m.vm, |frame| {
                let apply = frame.bindings.intrinsics[&js::FUNCTION_PROTO_APPLY].bits;
                let call = frame.bindings.intrinsics[&js::FUNCTION_PROTO_CALL].bits;
                assert!(check_forward(frame, call, UNDEF, NULL).is_err());
                assert!(check_forward(frame, apply, f.bits, enc_i32(1)).is_err());
                assert!(check_forward(frame, apply, f.bits, list.bits).is_ok());
                // SAFETY: each operand belongs to this frame and both prefixes are live until copied.
                let bits = frame.run_native(|p| unsafe {
                    let p = p.cast();
                    let args = new_list(p, list.bits).value;
                    assert_ne!(args, list.bits);
                    let prefix = [enc_i32(3)];
                    let pair = prepend(p, 1, prefix.as_ptr(), args).value;
                    assert_eq!(call_list(p, f.bits, UNDEF, pair).value, enc_i32(7));
                    let prefix = [text.bits];
                    let all = prepend(p, 1, prefix.as_ptr(), pair).value;
                    read_list(p, all).value
                })?;
                frame.vm.native_cells.root(bits)
            })
            .unwrap();
            let address = text.bits;
            drop(text);
            m.collect(true);
            let Some(NativeCell::Object(words)) = m.vm.native_cell(cell.bits) else {
                panic!("Missing argument butterfly");
            };
            assert_eq!(Header::kind(words[0]), ty::JS_CELL_BUTTERFLY);
            assert_eq!(words[1], 3 | (3 << 32));
            assert_eq!(&words[2..], &[address, enc_i32(3), enc_i32(4)]);
            assert!(matches!(
                m.vm.native_cell(address),
                Some(NativeCell::String(_))
            ));
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn compiled_calls_read_and_forward_array_like_arguments() {
        let bytes = compile_named(
            "entry.cjs",
            r#"
            globalThis.target = function(...args) {return args.join("|")};
            globalThis.spread = (fn, a) => fn("prefix",...a);
            globalThis.direct = (fn, a) => fn(...a);
            globalThis.give = (fn, r, a) => fn.apply(r, a);
            globalThis.ref = (fn, r, a) => Reflect.apply(fn, r, a);
            globalThis.list = () => ({length:"3.9",0:"one",get 2(){return "three"}});
            globalThis.receiver = function(val){return this.x + val};
            globalThis.context = () => ({x: 40});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        for op in [
            op::APPLY,
            op::NEW_ARGUMENT_LIST,
            op::READ_ARGUMENT_LIST,
            op::NEW_LIST_OF_ARGUMENTS,
            op::THROW_UNLESS_FORWARDED_CALL_CAN_BE_MADE,
        ] {
            assert!(image.uses(op), "{}", crate::aot::table::entry_label(op));
        }
        let mut m = Instance::new(&image).unwrap();
        let [target, spread, direct, apply, reflect, list, receiver, context] =
            [1, 2, 3, 4, 5, 6, 7, 8].map(|n| m.closure(n, &[]).unwrap());
        let array = m.array(&[Value::number(2.), Value::number(3.)]).unwrap();
        // SAFETY: all eight boxed entries are closed functions in this fixture.
        unsafe {
            let list = m.call(&list, &[]).unwrap();
            let context = m.call(&context, &[]).unwrap();
            for (method, expected) in [(spread, "prefix|2|3"), (direct, "2|3")] {
                let v = m.call(&method, &[target.clone(), array.clone()]).unwrap();
                m.collect(true);
                assert_eq!(m.text(&v).unwrap(), expected);
            }
            for method in [&apply, &reflect] {
                let v = m
                    .call(method, &[target.clone(), Value::UNDEFINED, list.clone()])
                    .unwrap();
                m.collect(true);
                assert_eq!(m.text(&v).unwrap(), "one||three");
                let v = m
                    .call(method, &[receiver.clone(), context.clone(), array.clone()])
                    .unwrap();
                assert_eq!(v.as_number(), Some(42.));
            }
            let v = m
                .call(&apply, &[target.clone(), Value::NULL, Value::NULL])
                .unwrap();
            assert_eq!(m.text(&v).unwrap(), "");
            assert!(m
                .call(&reflect, &[target, Value::NULL, Value::NULL])
                .is_err());
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn mapped_parameter_aliases_survive_writes_until_detached() {
        let bytes = compile_named(
            "entry.cjs",
            r#"
            globalThis.change = function(x, y) {
                const a = arguments;
                x = 9;
                a[1] = 8;
                return [x, y, a[0], a[1], a.length, a[2], typeof a.callee].join("|");
            };
            globalThis.detach = function(x,y,z) {
                const a = arguments;
                delete a[0];
                a[0] = 17;
                Object.defineProperty(a, "1", {value:22, writable:false});
                const saved = y;
                Object.freeze(a);
                x = 7; y = 8; z = 9;
                return [x, y, z, saved, a[0], a[1], a[2], Object.keys(a).join(",")].join("|");
            };
            globalThis.factory = function(x) {
                const a = arguments;
                return (v) => {
                    if (v !== undefined) a[0] = v;
                    return x;
                };
            };
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        for op in [
            op::CREATE_MAPPED_ARGUMENTS,
            op::GET_MAPPED_ARGUMENT,
            op::SET_MAPPED_ARGUMENT,
        ] {
            assert!(image.uses(op), "{}", crate::aot::table::entry_label(op));
        }
        let mut m = Instance::new(&image).unwrap();
        let change = m.closure(1, &[]).unwrap();
        let detach = m.closure(2, &[]).unwrap();
        let factory = m.closure(3, &[]).unwrap();
        let args = [Value::number(1.), Value::number(2.), Value::number(3.)];
        // SAFETY: the sloppy-mode functions access their own parameters and local arguments objects.
        unsafe {
            for (n, expected) in [
                (0, "9|||8|0||function"),
                (1, "9||9|8|1||function"),
                (3, "9|8|9|8|3|3|function"),
            ] {
                let v = m.call(&change, &args[..n]).unwrap();
                m.collect(true);
                assert_eq!(m.text(&v).unwrap(), expected);
            }
            let v = m.call(&detach, &args).unwrap();
            assert_eq!(m.text(&v).unwrap(), "7|8|9|22|17|22|3|0,1,2");
            let captured = m.call(&factory, &[Value::NULL]).unwrap();
            m.collect(true);
            let text = m.string("survives").unwrap();
            m.call(&captured, &[text]).unwrap();
            m.collect(true);
            let v = m.call(&captured, &[]).unwrap();
            assert_eq!(m.text(&v).unwrap(), "survives");
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn unmapped_arguments_copy_parameters_and_rest_and_keep_them_alive() {
        let bytes = compile(
            r#"
            globalThis.collectArgs = function(a: unknown,b: unknown) { return arguments; };
            globalThis.countArgs = (args: IArguments) => args.length;
            globalThis.readArg = (args: IArguments,n:number) => args[n];
            globalThis.truncate = (args: IArguments) => {args.length=0;return args[0];};
            globalThis.isList = (args: IArguments) => Array.isArray(args);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::CREATE_UNMAPPED_ARGUMENTS));
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this module only returns fresh arguments objects and reads or writes their own data properties.
        unsafe {
            m.evaluate(1).unwrap();
            let collect = m.global("collectArgs").unwrap();
            let count = m.global("countArgs").unwrap();
            let read = m.global("readArg").unwrap();
            let truncate = m.global("truncate").unwrap();
            let is_list = m.global("isList").unwrap();
            let empty = m.call(&collect, &[]).unwrap();
            assert_eq!(m.call(&count, &[empty]).unwrap().as_number(), Some(0.));
            let first = m.string("first").unwrap();
            let last = m.string("last").unwrap();
            let expected = [
                first.bits,
                Value::UNDEFINED.bits,
                Value::NULL.bits,
                last.bits,
            ];
            let args = m
                .call(&collect, &[first, Value::UNDEFINED, Value::NULL, last])
                .unwrap();
            m.collect(true);
            assert_eq!(
                m.call(&count, std::slice::from_ref(&args))
                    .unwrap()
                    .as_number(),
                Some(4.)
            );
            assert_eq!(
                m.call(&is_list, std::slice::from_ref(&args))
                    .unwrap()
                    .as_bool(),
                Some(false)
            );
            for (i, bits) in expected.into_iter().enumerate() {
                assert_eq!(
                    m.call(&read, &[args.clone(), Value::number(i as f64)])
                        .unwrap()
                        .bits,
                    bits
                );
            }
            assert_eq!(
                m.call(&truncate, std::slice::from_ref(&args)).unwrap().bits,
                expected[0]
            );
            assert_eq!(m.call(&count, &[args]).unwrap().as_number(), Some(0.));
        }
    }
}
