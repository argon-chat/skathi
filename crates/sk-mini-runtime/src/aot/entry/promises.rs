use super::{
    operations::calls, Calls, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::js;
use crate::aot::abi::op;
use crate::engine::V;

struct Promise;

#[skathi_macros::aot_class(Promise)]
impl Promise {
    #[constructor]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let promise = c.vm.native_promise("Promise", crate::engine::U, args)?;
        c.bindings.wrap(c.vm, promise)
    }

    #[static_method(all, allSettled, any, race)]
    fn combine(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let name = crate::aot::abi::builtin::Promise.method_name(id)?;
        let promise = aggregate(
            c,
            &format!("Promise.{name}"),
            args.first().copied().unwrap_or(UNDEF),
        )?;
        c.bindings.wrap(c.vm, promise)
    }

    #[static_method(reject, resolve, try, withResolvers)]
    fn create(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let name = crate::aot::abi::builtin::Promise.method_name(id)?;
        let promise =
            c.vm.native_promise(&format!("Promise.{name}"), crate::engine::U, args)?;
        c.bindings.wrap(c.vm, promise)
    }

    #[method(catch, finally, then)]
    fn chain(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let name = crate::aot::abi::builtin::Promise.method_name(id)?;
        let target = handle(c, receiver)?;
        let promise =
            c.vm.native_promise(&format!("Promise.prototype.{name}"), target, args)?;
        c.bindings.wrap(c.vm, promise)
    }
}

type InstancePtr = *const *const RuntimeTable;

pub(super) fn input(c: &mut Calls<'_>, bits: u64) -> Result<V, String> {
    if matches!(c.vm.native_cell(bits),Some(NativeCell::Host(_,v)) if c.vm.is_promise_handle(*v)) {
        return handle(c, bits);
    }
    c.vm.host_value(bits)
}

fn values(c: &mut Calls<'_>, items: &[u64]) -> Result<V, String> {
    let items = items
        .iter()
        .map(|&item| input(c, item))
        .collect::<Result<_, _>>()?;
    Ok(c.vm.array(items))
}

pub(super) fn aggregate(c: &mut Calls<'_>, name: &str, source: u64) -> Result<V, String> {
    let items = match super::arrays::iterable(c, source) {
        Ok(items) => items,
        Err(e) => {
            let p = c.vm.promise_new();
            let error = c.vm.promise_error("TypeError", &e);
            c.vm.promise_settle(p, true, error);
            return Ok(p);
        }
    };
    let list = values(c, &items)?;
    Ok(c.vm.aggregate(name, list))
}

pub(super) fn from_async(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let source = args.first().copied().unwrap_or(UNDEF);
    let mapper = args.get(1).copied().unwrap_or(UNDEF);
    let this = args.get(2).copied().unwrap_or(UNDEF);
    let p = c.vm.promise_new();
    let result = (|| -> Result<(), String> {
        if mapper != UNDEF && !c.callable(mapper) {
            return Err("Array.fromAsync requires a callable mapper.".into());
        }
        let array = super::arrays::from(c, &[source])?;
        let items = super::arrays::iterable(c, array)?;
        let list = values(c, &items)?;
        let mapper = c.vm.host_value(mapper)?;
        let this = c.vm.host_value(this)?;
        c.vm.start_async_array(p, list, mapper, this);
        Ok(())
    })();
    if let Err(e) = result {
        let error = c.vm.promise_error("TypeError", &e);
        c.vm.promise_settle(p, true, error);
    }
    c.bindings.wrap(c.vm, p)
}

pub(crate) fn array_result(vm: &mut crate::Vm, list: V) -> Result<V, String> {
    super::callbacks::with_frame(vm, |c| {
        let values = c.vm.items(list).ok_or("Missing promise results.")?.clone();
        let bits = values
            .into_iter()
            .map(|v| c.bindings.wrap(c.vm, v))
            .collect::<Result<Vec<_>, _>>()?;
        let array = super::arrays::of(c, &bits)?;
        c.vm.host_value(array)
    })
}

unsafe extern "sysv64" fn all(
    p: InstancePtr,
    count: u32,
    ptr: *const u64,
    _direct: u32,
) -> OperationResult {
    // SAFETY: the PromiseAll stub spills count consecutive boxed arguments in the current frame.
    let c = unsafe { calls(p) };
    let result = unsafe { super::arrays::arguments(count, ptr) }.and_then(|items| {
        let list = values(c, items)?;
        let promise = c.vm.aggregate("Promise.all", list);
        c.bindings.wrap(c.vm, promise)
    });
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

pub(super) fn pending(c: &mut Calls<'_>) -> Result<u64, String> {
    let v = c.vm.promise_new();
    c.bindings.wrap(c.vm, v)
}

pub(super) fn handle(c: &mut Calls<'_>, value: u64) -> Result<V, String> {
    let Some(NativeCell::Host(words, v)) = c.vm.native_cell(value) else {
        return Err("Expected an AOT promise.".into());
    };
    let v = *v;
    if !c.vm.is_promise_handle(v) {
        return Err("Expected a native promise handle.".into());
    }
    // A fast fulfillment can write the two JSPromise fields directly.
    let status = (words[2] >> 48) & 3;
    if status == 1 || status == 2 {
        let bits = words[3];
        let result = c.vm.host_value(bits)?;
        c.vm.promise_settle(v, status == 2, result);
    }
    Ok(v)
}

unsafe extern "sysv64" fn new(instance: InstancePtr) -> u64 {
    // SAFETY: the calling frame owns this pending promise.
    let c = unsafe { calls(instance) };
    pending(c).unwrap_or_else(|e| c.fail(e))
}

unsafe extern "sysv64" fn create(instance: InstancePtr, constructor: u64) -> OperationResult {
    // SAFETY: this constructor belongs to the active realm.
    let c = unsafe { calls(instance) };
    let value = if constructor == c.bindings.intrinsics[&js::PROMISE].bits {
        pending(c).unwrap_or_else(|e| c.fail(e))
    } else {
        c.fail("Derived AOT promises are unsupported.".into())
    };
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn settle<const REJECT: bool>(
    instance: InstancePtr,
    promise: u64,
    bits: u64,
) -> u64 {
    // SAFETY: the image holds the target and resolution through this operation.
    let c = unsafe { calls(instance) };
    let result = handle(c, promise).and_then(|v| {
        let result = c.vm.host_value(bits)?;
        c.vm.promise_settle(v, REJECT, result);
        Ok(())
    });
    if let Err(e) = result {
        c.fail(e);
    }
    0
}

unsafe extern "sysv64" fn returned(
    instance: InstancePtr,
    promise: u64,
    value: u64,
    _frame: *const u64,
) -> OperationResult {
    // SAFETY: the stub retains the async return value and its optional result promise.
    let c = unsafe { calls(instance) };
    let result = (|| -> Result<u64, String> {
        if promise == 0
            && matches!(
                c.vm.native_cell(value),
                None | Some(NativeCell::String(_) | NativeCell::Symbol(_))
            )
        {
            return Ok(value);
        }
        let output = if promise == 0 { pending(c)? } else { promise };
        let target = handle(c, output)?;
        let resolution = if matches!(c.vm.native_cell(value),Some(NativeCell::Host(_,v)) if c.vm.is_promise_handle(*v))
        {
            handle(c, value)?
        } else {
            c.vm.host_value(value)?
        };
        c.vm.promise_settle(target, false, resolution);
        Ok(output)
    })();
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn then(
    instance: InstancePtr,
    promise: u64,
    success: u64,
    failure: u64,
    derived: u64,
) -> OperationResult {
    // SAFETY: all arguments belong to the current image. The queue retains the reaction.
    let c = unsafe { calls(instance) };
    let value = handle(c, promise)
        .and_then(|v| {
            let derived = if derived == 0 { pending(c)? } else { derived };
            let next = handle(c, derived)?;
            let yes = c.vm.host_value(success)?;
            let no = c.vm.host_value(failure)?;
            c.vm.promise_then_into(v, yes, no, next);
            Ok(derived)
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn catch(
    instance: InstancePtr,
    promise: u64,
    failure: u64,
) -> OperationResult {
    // SAFETY: a catch is a reaction without a fulfillment callback.
    unsafe { then(instance, promise, UNDEF, failure, 0) }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_SETTLED_RESULT] = settled_result as *const ();
    slots[op::NEW_REACTION_CHAIN] = chain as *const ();
    slots[op::START_REACTION_CHAIN] = start::<false> as *const ();
    slots[op::START_REACTION_CHAIN_OF_VALUE] = start::<true> as *const ();
    slots[op::SETTLE_AWAITED_PROMISE] = settle_awaited as *const ();
    slots[op::REJECT_WITH_EXCEPTION] = reject_thrown as *const ();
    slots[op::NEW_PROMISE] = new as *const ();
    slots[op::CREATE_PROMISE] = create as *const ();
    slots[op::RESOLVE_PROMISE] = settle::<false> as *const ();
    slots[op::RESOLVE_PROMISE_OR_RETURN_RESULT] = returned as *const ();
    slots[op::REJECT_PROMISE] = settle::<true> as *const ();
    super::suspend::install(slots);
    slots[op::PROMISE_THEN] = then as *const ();
    slots[op::PROMISE_CATCH] = catch as *const ();
    slots[op::PROMISE_ALL] = all as *const ();
}

unsafe extern "sysv64" fn settle_awaited(p: InstancePtr, promise: u64) -> u64 {
    // SAFETY: the stub holds the promise and reads its settlement slot on success.
    let c = unsafe { calls(p) };
    c.layout.words[c.layout.base + super::suspend::LAST_RESOLVED] = 0;
    let Some(value) = handle(c, promise)
        .ok()
        .and_then(|v| c.vm.ready_for_await(v))
    else {
        return 0;
    };
    let Ok(value) = c.bindings.wrap(c.vm, value) else {
        return 0;
    };
    if super::numbers::is_object(c, value) {
        return 0;
    }
    let Some(NativeCell::Host(o, _)) = c.vm.native_cell_mut(promise) else {
        return 0;
    };
    const FULFILLED_HANDLED_RESOLVED: u64 = (1 | 4 | 8) << 48;
    o[2] = FULFILLED_HANDLED_RESOLVED;
    o[3] = value;
    c.vm.native_store(promise);
    1
}

unsafe extern "sysv64" fn reject_thrown(p: InstancePtr, _frame: u64) -> OperationResult {
    // SAFETY: the rejection stub is running on its own exception path.
    let c = unsafe { calls(p) };
    let result = (|| -> Result<u64, String> {
        let reason = super::errors::take_exception(c)?;
        let reason = c.vm.host_value(reason)?;
        let target = c.vm.promise_new();
        c.vm.promise_settle(target, true, reason);
        c.bindings.wrap(c.vm, target)
    })();
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

unsafe extern "sysv64" fn settled_result(p: InstancePtr, value: u64, status: u32) -> u64 {
    // SAFETY: the allSettled stub retains the settlement value until this returns.
    let c = unsafe { calls(p) };
    let result = (|| -> Result<u64, String> {
        let (status, property) = match status {
            1 => ("fulfilled", "value"),
            2 => ("rejected", "reason"),
            _ => return Err("Expected a settled promise.".into()),
        };
        let status = c.vm.alloc_native(NativeCell::string(status))?.bits;
        let object = c.new_object(c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits)?;
        for (name, bits) in [("status", status), (property, value)] {
            let key = c.layout.intern(&c.image, name)?;
            super::objects::store(c, object, key, bits)?;
        }
        Ok(object)
    })();
    result.unwrap_or_else(|e| c.fail(e))
}

const FUNCTION_BITS: u32 = 22;
const HANDLER_BITS: u32 = 3;
const CHAIN_PREFIX: usize = 5;

unsafe extern "sysv64" fn chain(p: InstancePtr, description: u32) -> u64 {
    // SAFETY: the image fills the two handler words and captured values after allocation.
    let c = unsafe { calls(p) };
    let count = (description >> (FUNCTION_BITS + HANDLER_BITS)) as usize;
    if count > 4 {
        return c.fail("Invalid AOT promise chain size.".into());
    }
    let mut o = crate::aot::cell::Words::new(CHAIN_PREFIX + count);
    o[0] = super::Header::enumerator().bits();
    o[2] = u64::from(description);
    c.vm.alloc_native(NativeCell::Object(o))
        .map(|v| v.bits)
        .unwrap_or_else(|e| c.fail(e))
}

fn start_chain(c: &mut Calls<'_>, value: u64, chain: u64, from_value: bool) -> Result<(), String> {
    let Some(NativeCell::Object(o)) =
        c.vm.native_cell(chain)
            .filter(|v| matches!(v,NativeCell::Object(o) if o.len()>=CHAIN_PREFIX))
    else {
        return Err("Invalid AOT reaction chain.".into());
    };
    let (promise, description, handlers) = (o[1], o[2] as u32, [o[3], o[4]]);
    let words = o[CHAIN_PREFIX..].to_vec();
    let last = (description >> FUNCTION_BITS) & ((1 << HANDLER_BITS) - 1);
    let first = description & ((1 << FUNCTION_BITS) - 1);
    let mut before = if from_value {
        let receiver = c.vm.promise_new();
        let value = input(c, value)?;
        c.vm.promise_settle(receiver, false, value);
        receiver
    } else {
        handle(c, value)?
    };
    for i in 0..=last {
        let info = super::ClosureInfo::read(&c.image, first + i)?;
        let flags = (handlers[(i / 4) as usize] >> (16 * (i % 4))) as u16;
        if info.count > 4 {
            return Err("Too many AOT reaction captures.".into());
        }
        let mut captures = vec![];
        for j in 0..info.count {
            let index = ((flags >> (4 * j)) & 7) as usize;
            captures.push(
                *words
                    .get(index.wrapping_sub(1))
                    .ok_or("Invalid AOT promise capture.")?,
            );
        }
        let closure = super::Closure::new(info, &captures)?;
        let function = c.vm.alloc_native(NativeCell::Closure(closure))?;
        let handler = c.vm.host_value(function.bits)?;
        let (yes, no) = if flags & 0x8000 != 0 {
            (crate::engine::U, handler)
        } else {
            (handler, crate::engine::U)
        };
        let next = if i == last {
            handle(c, promise)?
        } else {
            c.vm.promise_new()
        };
        c.vm.promise_then_into(before, yes, no, next);
        before = next;
    }
    Ok(())
}

unsafe extern "sysv64" fn start<const VALUE: bool>(p: InstancePtr, value: u64, chain: u64) {
    // SAFETY: the completed chain and all captures are rooted in this stub.
    let c = unsafe { calls(p) };
    if let Err(e) = start_chain(c, value, chain, VALUE) {
        c.fail(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{callbacks, tests::fixture},
        Value,
    };
    use redjs::webapi::util::enc_i32;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn reaction_chain_handles_values_and_promises() {
        fixture("(n:number){globalThis.answer=n+2;return n*2;}", |m, f| {
            // SAFETY: the owner remains pinned until both checkpoints drain.
            let ctx = unsafe { m.context() };
            for from_value in [false, true] {
                let input = if from_value { 40 } else { 20 };
                callbacks::with_frame(&mut m.vm, |c| {
                    let Some(NativeCell::Closure(handler)) = c.vm.native_cell(f.bits) else {
                        panic!()
                    };
                    let number = ((handler.word() >> 32) as u32) & ((1 << FUNCTION_BITS) - 1);
                    let value = if from_value {
                        enc_i32(input)
                    } else {
                        let p = pending(c)?;
                        let handle = handle(c, p)?;
                        let v = c.vm.host_value(enc_i32(input))?;
                        c.vm.promise_settle(handle, false, v);
                        p
                    };
                    let output = pending(c)?;
                    // SAFETY: this fixture's only handler has no captures and consumes a boxed number.
                    let bits = c.run_native(|p| unsafe { chain(p.cast(), number) })?;
                    let Some(NativeCell::Object(chain)) = c.vm.native_cell_mut(bits) else {
                        panic!()
                    };
                    chain[1] = output;
                    c.run_native(|p| {
                        // SAFETY: the active image owns both the chain and the receiver.
                        unsafe {
                            if from_value {
                                start::<true>(p.cast(), value, bits)
                            } else {
                                start::<false>(p.cast(), value, bits)
                            }
                        }
                        0
                    })?;
                    Ok(())
                })
                .unwrap();
                m.collect(true);
                // SAFETY: no image frame is active on this thread.
                unsafe {
                    redjs::web::checkpoint(ctx);
                }
                m.after_wave();
                assert_eq!(
                    m.global("answer").and_then(|v: Value| v.as_number()),
                    Some(f64::from(input + 2))
                );
            }
        });
    }
}
