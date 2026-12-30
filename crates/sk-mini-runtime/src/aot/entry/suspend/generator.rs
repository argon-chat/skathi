use super::super::{arrays, numbers, objects, Instance};
use super::{calls, Calls, Header, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF};
use crate::aot::abi::{class, js, op, resume_mode, ty};
use crate::aot::cell::Words;
use redjs::webapi::util::{enc_i32, NULL};

impl Instance<'_> {
    pub(in crate::aot::entry) fn bind_generators(&mut self) -> Result<(), String> {
        let header = self.layout.object(Some(class::GENERATOR), vec![], &[])?[0];
        self.layout.words[self.layout.base + super::COROUTINES + 1] =
            Header::with_kind(header, ty::JS_GENERATOR);
        let parent = self.object(&[])?;
        self.bindings
            .intrinsics
            .insert(js::ASYNC_ITERATOR_PROTOTYPE, parent);
        let id = js::ASYNC_ITERATOR_PROTO_SYMBOL_ASYNC_ITERATOR;
        let method = self.native_function(false, crate::engine::U)?;
        self.bindings.intrinsics.insert(id, method);
        self.bindings
            .handlers
            .insert(id, |_, _, receiver, _| Ok(receiver));
        self.iterator_symbol(
            js::ASYNC_ITERATOR_PROTOTYPE,
            js::SYMBOL_ASYNC_ITERATOR,
            id,
            5,
        )?;
        for (prototype, parent, methods, tag) in [
            (
                js::GENERATOR_PROTOTYPE,
                arrays::ITERATOR_PROTOTYPE,
                [
                    js::GENERATOR_PROTO_NEXT,
                    js::GENERATOR_PROTO_THROW,
                    js::GENERATOR_PROTO_RETURN,
                ],
                Some((js::GENERATOR_PROTO_SYMBOL_TO_STRING_TAG, "Generator")),
            ),
            (
                js::ASYNC_GENERATOR_PROTOTYPE,
                js::ASYNC_ITERATOR_PROTOTYPE,
                [
                    js::ASYNC_GENERATOR_PROTO_NEXT,
                    js::ASYNC_GENERATOR_PROTO_THROW,
                    js::ASYNC_GENERATOR_PROTO_RETURN,
                ],
                Some((
                    js::ASYNC_GENERATOR_PROTO_SYMBOL_TO_STRING_TAG,
                    "AsyncGenerator",
                )),
            ),
            (
                js::ASYNC_FROM_SYNC_ITERATOR_PROTOTYPE,
                js::ASYNC_ITERATOR_PROTOTYPE,
                [
                    js::ASYNC_FROM_SYNC_ITERATOR_PROTO_NEXT,
                    js::ASYNC_FROM_SYNC_ITERATOR_PROTO_THROW,
                    js::ASYNC_FROM_SYNC_ITERATOR_PROTO_RETURN,
                ],
                None,
            ),
        ] {
            let object = self.object(&[])?;
            self.vm
                .native_cells
                .prototypes
                .insert(object.bits, self.bindings.intrinsics[&parent].bits);
            self.bindings.intrinsics.insert(prototype, object);
            for (name, id) in ["next", "throw", "return"].into_iter().zip(methods) {
                let func = self.native_function(false, crate::engine::U)?;
                self.bindings.intrinsics.insert(id, func);
                self.bindings.handlers.insert(id, method_call);
                self.member(prototype, name, id)?;
            }
            if let Some((id, name)) = tag {
                let tag = self.string(name)?;
                self.bindings.intrinsics.insert(id, tag);
                self.iterator_symbol(prototype, js::SYMBOL_TO_STRING_TAG, id, 4)?;
            }
        }
        Ok(())
    }
}

fn method_call(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
    let mode = match id {
        js::GENERATOR_PROTO_NEXT
        | js::ASYNC_GENERATOR_PROTO_NEXT
        | js::ASYNC_FROM_SYNC_ITERATOR_PROTO_NEXT => resume_mode::NEXT,
        js::GENERATOR_PROTO_THROW
        | js::ASYNC_GENERATOR_PROTO_THROW
        | js::ASYNC_FROM_SYNC_ITERATOR_PROTO_THROW => resume_mode::THROW,
        js::GENERATOR_PROTO_RETURN
        | js::ASYNC_GENERATOR_PROTO_RETURN
        | js::ASYNC_FROM_SYNC_ITERATOR_PROTO_RETURN => resume_mode::RETURN,
        _ => return Err("Unknown AOT generator method.".into()),
    };
    let value = args.first().copied().unwrap_or(UNDEF);
    match id {
        js::GENERATOR_PROTO_NEXT | js::GENERATOR_PROTO_THROW | js::GENERATOR_PROTO_RETURN => {
            resume(c, receiver, mode, value)
        }
        js::ASYNC_FROM_SYNC_ITERATOR_PROTO_NEXT
        | js::ASYNC_FROM_SYNC_ITERATOR_PROTO_THROW
        | js::ASYNC_FROM_SYNC_ITERATOR_PROTO_RETURN => from_sync(c, receiver, mode, args),
        _ => async_resume(c, receiver, mode, value),
    }
}

fn prototype(c: &mut Calls<'_>, closure: u64, is_async: bool) -> Result<u64, String> {
    let base = c.bindings.intrinsics[&if is_async {
        js::ASYNC_GENERATOR_PROTOTYPE
    } else {
        js::GENERATOR_PROTOTYPE
    }]
        .bits;
    if closure == 0 {
        return Ok(base);
    }
    let key = c.layout.intern(&c.image, "prototype")?;
    if let Some(p) = objects::get(c, closure, key)? {
        return Ok(if numbers::is_object(c, p) { p } else { base });
    }
    let p = c.new_object(base)?;
    objects::store(c, closure, key, p)?;
    Ok(p)
}

fn create(c: &mut Calls<'_>, closure: u64, is_async: bool) -> Result<u64, String> {
    let proto = prototype(c, closure, is_async)?;
    let (class, tag) = if is_async {
        (class::ASYNC_GENERATOR, ty::JS_ASYNC_GENERATOR)
    } else {
        (class::GENERATOR, ty::JS_GENERATOR)
    };
    let mut words = Words::new(if is_async { 13 } else { 4 });
    words[0] = Header::with_kind(c.layout.object(Some(class), vec![], &[])?[0], tag);
    if is_async {
        words[2..11].copy_from_slice(&[
            enc_i32(0),
            UNDEF,
            UNDEF,
            NULL,
            UNDEF,
            enc_i32(-1),
            UNDEF,
            UNDEF,
            UNDEF,
        ]);
    }
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells.prototypes.insert(bits, proto);
    Ok(bits)
}

operation!(word new(c, closure: u64) {
    create(c, closure, false)
});
operation!(value new_async(c, closure: u64) {
    create(c, closure, true)
});
operation!(value new_library(c, closure: u64) {
    create(c, closure, false)
});
operation!(word get_prototype(c, closure: u64) {
    prototype(c, closure, false)
});
operation!(word take_prototype(c, generator: u64, closure: u64) {
    let is_async = matches!(c.vm.native_cell(generator),Some(NativeCell::Object(o)) if Header::kind(o[0])==ty::JS_ASYNC_GENERATOR);
    let p = prototype(c, closure, is_async)?;
    c.vm.native_cells.prototypes.insert(generator, p);
    c.vm.native_store(generator);
    Ok(0)
});

operation!(word async_from_sync(c, iterator: u64, next: u64) {
    let mut words = Words::new(4);
    words[0] = Header::with_kind(
        c.layout
            .object(Some(class::ASYNC_FROM_SYNC_ITERATOR), vec![], &[])?[0],
        ty::JS_ASYNC_FROM_SYNC_ITERATOR,
    );
    words[2..].copy_from_slice(&[iterator, next]);
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells.prototypes.insert(
        bits,
        c.bindings.intrinsics[&js::ASYNC_FROM_SYNC_ITERATOR_PROTOTYPE].bits,
    );
    Ok(bits)
});

const EXECUTING: i32 = -2;
const COMPLETED: i32 = -1;
const INITIAL: i32 = 0;
const YIELDED: i32 = 1;
const AWAITING: i32 = 4;
const ASYNC_YIELD: i32 = 5;
const ASYNC_YIELD_DIRECT: i32 = 6;
const STEP_STATUS: usize = super::COROUTINES + 38;
// This slot follows the nine JSC internal fields and frame-slot count.
const LAST_REQUEST: usize = 12;

fn slots(c: &Calls<'_>, generator: u64, is_async: bool) -> Result<(i32, u64), String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(generator) else {
        return Err("Expected an AOT generator.".into());
    };
    match (is_async, Header::kind(o[0]), o.len()) {
        (false, ty::JS_GENERATOR, 4) => Ok((o[3] as i32, o[2])),
        (true, ty::JS_ASYNC_GENERATOR, 13) => Ok((o[2] as i32, o[3])),
        _ => Err("Incompatible generator receiver.".into()),
    }
}

fn update(c: &mut Calls<'_>, generator: u64, state: i32, saved: u64) -> Result<(), String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(generator) else {
        return Err("Invalid generator handle.".into());
    };
    match (Header::kind(o[0]), o.len()) {
        (ty::JS_GENERATOR, 4) => {
            o[2] = saved;
            o[3] = (o[3] & !u64::from(u32::MAX)) | u64::from(state as u32);
        }
        (ty::JS_ASYNC_GENERATOR, 13) => {
            o[2] = enc_i32(state);
            o[3] = if saved == 0 { UNDEF } else { saved };
        }
        _ => return Err("Expected an AOT generator object.".into()),
    }
    c.vm.native_store(generator);
    Ok(())
}

#[skathi_macros::aot_fn]
unsafe fn save_yield(
    p: *const *const RuntimeTable,
    generator: u64,
    top: *const u64,
    bottom: *const u64,
    pc: *const u8,
    site: *const u64,
) -> OperationResult {
    // SAFETY: the yield stub retains the generator and its suspended image frame.
    let c = unsafe { calls(p) };
    let result = unsafe { super::capture(c, top, bottom, pc, site) }.and_then(|(frame, site)| {
        let is_async = slots(c, generator, true).is_ok();
        let (state, _) = slots(c, generator, is_async)?;
        let words = frame.encoded(c, site, is_async);
        let saved = c.vm.alloc_native(NativeCell::Object(words))?.bits;
        update(c, generator, state, saved)?;
        Ok(saved)
    });
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

fn enter(
    c: &mut Calls<'_>,
    generator: u64,
    saved: u64,
    mode: u32,
    value: u64,
) -> Result<u64, String> {
    if c.depth >= 64 {
        return Err("Maximum AOT generator depth exceeded.".into());
    }
    let Some(NativeCell::Object(o)) = c.vm.native_cell(saved) else {
        return Err("Missing suspended generator frame.".into());
    };
    if o.len() < super::PREFIX {
        return Err("Invalid AOT generator frame.".into());
    }
    let heap = o[3] & super::HEAP != 0;
    let offset = (o[4] as usize).wrapping_sub(c.vm.code.0 as usize);
    if !(1..c.image.executable().len()).contains(&offset) {
        return Err("Invalid AOT generator resume address.".into());
    }
    let pc = c.vm.code.0.wrapping_add(offset);
    update(c, generator, EXECUTING, saved)?;
    let result = if heap {
        let mut args = [UNDEF; 16];
        args[..3].copy_from_slice(&[saved, u64::from(mode), value]);
        // SAFETY: a heap-frame entry takes the saved frame, resume mode and sent value.
        c.run_native(|instance| unsafe { super::super::invoke(pc, instance, 0, UNDEF, 3, &args) })
    } else {
        let (frame, _) = super::Frame::decode(c, saved)?;
        // SAFETY: the execution context and resume address belong to the same image.
        c.run_native(|instance| unsafe { frame.enter(instance, pc, value, mode) })
    };
    if result.is_err() {
        update(c, generator, COMPLETED, 0)?;
    }
    result
}

fn result(c: &mut Calls<'_>, value: u64, done: bool) -> Result<u64, String> {
    let record = arrays::iterator_result(c, (!done).then_some(value))?;
    if done && value != UNDEF {
        let key = c.layout.intern(&c.image, "value")?;
        objects::store(c, record, key, value)?;
    }
    Ok(record)
}

fn resume(c: &mut Calls<'_>, generator: u64, mode: u32, value: u64) -> Result<u64, String> {
    let (state, saved) = slots(c, generator, false)?;
    if state == EXECUTING {
        return Err("Generator is already executing.".into());
    }
    if state == COMPLETED || state == INITIAL && mode != resume_mode::NEXT {
        update(c, generator, COMPLETED, 0)?;
        if mode == resume_mode::THROW {
            super::super::errors::throw(c, value);
            return Err("The generator threw an exception.".into());
        }
        return result(
            c,
            if mode == resume_mode::RETURN {
                value
            } else {
                UNDEF
            },
            true,
        );
    }
    let value = enter(
        c,
        generator,
        saved,
        mode,
        if state == INITIAL { UNDEF } else { value },
    )?;
    let (state, _) = slots(c, generator, false)?;
    let done = state == EXECUTING || state == COMPLETED;
    if done {
        update(c, generator, COMPLETED, 0)?;
    }
    result(c, value, done)
}

#[skathi_macros::aot_fn]
unsafe fn resume_generator(
    p: *const *const RuntimeTable,
    generator: u64,
    mode: u32,
    value: u64,
) -> OperationResult {
    // SAFETY: the active image retains the generator during the nested call.
    let c = unsafe { calls(p) };
    match resume(c, generator, mode, value) {
        Ok(value) => OperationResult {
            value,
            exception: 0,
        },
        Err(e) => {
            let exception = if let Ok(reason) = super::super::errors::take_exception(c) {
                super::super::errors::throw(c, reason)
            } else {
                super::super::errors::type_error(c, &e)
            };
            OperationResult {
                value: 0,
                exception,
            }
        }
    }
}

operation!(word at_start(c, generator: u64) {
    Ok(u64::from(slots(c, generator, false)?.0 == INITIAL))
});
operation!(word take_left(
    c,
    holder: u64,
    saved: u64,
    pc: u64,
    leaves: u32,
    held: u32
) {
    let already = slots(c, holder, false).is_ok();
    let proto = if holder == 0 {
        c.bindings.intrinsics[&js::GENERATOR_PROTOTYPE].bits
    } else if already {
        objects::parent(c, holder)
    } else {
        holder
    };
    if held == 0
        && super::iteration::get(c, proto, "return")?
            == c.bindings.intrinsics[&js::GENERATOR_PROTO_RETURN].bits
    {
        return Ok(UNDEF);
    }
    let generator = if already {
        holder
    } else {
        let g = create(c, 0, false)?;
        c.vm.native_cells.prototypes.insert(g, proto);
        g
    };
    if saved != 0 {
        let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(saved) else {
            return Err("Missing in-place generator frame.".into());
        };
        if o.len() <= super::PREFIX + 1 || o[3] & super::HEAP == 0 {
            return Err("Invalid in-place generator frame.".into());
        }
        o[super::PREFIX + 1] = generator;
        o[4] = pc;
        c.vm.native_store(saved);
        update(c, generator, YIELDED, saved)?;
    } else {
        update(
            c,
            generator,
            if leaves != 0 { COMPLETED } else { EXECUTING },
            0,
        )?;
    }
    Ok(generator)
});

use super::{iteration::get, promises};
use crate::engine::V;

// The microtask owns the record and traces all operands through its native handle.
#[repr(u64)]
#[derive(Clone, Copy)]
enum Action {
    Await,
    Deliver,
    Yield,
    Start,
}

fn wait_for(
    c: &mut Calls<'_>,
    value: u64,
    action: Action,
    generator: u64,
    target: u64,
    mode: u32,
    sent: u64,
) -> Result<(), String> {
    let source = promises::input(c, value)?;
    let mut fields = Words::new(7);
    fields[0] = Header::enumerator().bits();
    fields[2..].copy_from_slice(&[action as u64, generator, target, u64::from(mode), sent]);
    let owner = c.vm.alloc_native(NativeCell::Object(fields))?;
    let handle =
        c.vm.native_cells
            .handle(owner.bits)
            .ok_or("Missing async iterator continuation.")?;
    c.vm.resume_when_settled(source, handle);
    Ok(())
}

pub(super) fn continue_step(
    c: &mut Calls<'_>,
    owner: u64,
    input: Result<V, V>,
) -> Result<(), String> {
    let Some(NativeCell::Object(o)) = c.vm.native_cell(owner) else {
        return Err("Invalid async iterator continuation.".into());
    };
    let &[action, generator, target, mode, sent] =
        o.get(2..).ok_or("Invalid async continuation.")?
    else {
        return Err("Invalid async iterator arguments.".into());
    };
    let mode = mode as u32;
    if action == Action::Start as u64 {
        return drive(c, generator, target, mode, sent);
    }
    let reject = input.is_err();
    let value = c.bindings.wrap(c.vm, input.unwrap_or_else(|e| e))?;
    if action == Action::Await as u64 || action == Action::Yield as u64 && reject {
        return drive(
            c,
            generator,
            target,
            if reject {
                resume_mode::THROW
            } else {
                resume_mode::NEXT
            },
            value,
        );
    }
    release_request(c, generator, target);
    if reject {
        return finish(c, target, value, true);
    }
    let record = result(c, value, mode != 0)?;
    finish(c, target, record, false)
}

fn release_request(c: &mut Calls<'_>, generator: u64, target: u64) {
    if let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(generator)
        && o.get(LAST_REQUEST) == Some(&target)
    {
        o[LAST_REQUEST] = 0;
    }
}

fn finish(c: &mut Calls<'_>, target: u64, value: u64, reject: bool) -> Result<(), String> {
    let output = promises::handle(c, target)?;
    let value = c.vm.host_value(value)?;
    c.vm.promise_settle(output, reject, value);
    Ok(())
}

fn reject_error(c: &mut Calls<'_>, target: u64, error: &str) -> Result<(), String> {
    let output = promises::handle(c, target)?;
    let reason = match super::super::errors::take_exception(c) {
        Ok(value) => c.vm.host_value(value)?,
        Err(_) => c.vm.promise_error("TypeError", error),
    };
    c.vm.promise_settle(output, true, reason);
    Ok(())
}

fn from_sync(c: &mut Calls<'_>, receiver: u64, mode: u32, args: &[u64]) -> Result<u64, String> {
    let target = promises::pending(c)?;
    let work = (|| -> Result<(), String> {
        let Some(NativeCell::Object(o)) = c.vm.native_cell(receiver) else {
            return Err("Expected an async-from-sync iterator.".into());
        };
        if o.len() != 4 || Header::kind(o[0]) != ty::JS_ASYNC_FROM_SYNC_ITERATOR {
            return Err("Expected an async-from-sync iterator.".into());
        }
        let (iterator, next) = (o[2], o[3]);
        let method = match mode {
            resume_mode::NEXT => next,
            resume_mode::RETURN => get(c, iterator, "return")?,
            _ => get(c, iterator, "throw")?,
        };
        if matches!(method, NULL | UNDEF) {
            if mode == resume_mode::RETURN {
                let record = result(c, args.first().copied().unwrap_or(UNDEF), true)?;
                return finish(c, target, record, false);
            }
            if mode == resume_mode::THROW {
                let close = get(c, iterator, "return")?;
                if !matches!(close, NULL | UNDEF) {
                    c.host_call(close, iterator, &[])?;
                }
            }
            return Err("Missing synchronous iterator method.".into());
        }
        let record = c.host_call(method, iterator, &args[..args.len().min(1)])?;
        if !numbers::is_object(c, record) {
            return Err("Iterator method must return an object.".into());
        }
        let done = get(c, record, "done")?;
        let done = c.truthy(done);
        let value = get(c, record, "value")?;
        wait_for(c, value, Action::Deliver, 0, target, u32::from(done), 0)
    })();
    if let Err(e) = work {
        reject_error(c, target, &e)?;
    }
    Ok(target)
}

fn async_resume(c: &mut Calls<'_>, generator: u64, mode: u32, value: u64) -> Result<u64, String> {
    let target = promises::pending(c)?;
    if let Err(e) = slots(c, generator, true) {
        reject_error(c, target, &e)?;
        return Ok(target);
    }
    let Some(NativeCell::Object(o)) = c.vm.native_cell_mut(generator) else {
        unreachable!()
    };
    let previous = std::mem::replace(&mut o[LAST_REQUEST], target);
    c.vm.native_store(generator);
    if previous == 0 {
        drive(c, generator, target, mode, value)?;
    } else {
        wait_for(c, previous, Action::Start, generator, target, mode, value)?;
    }
    Ok(target)
}

fn drive(
    c: &mut Calls<'_>,
    generator: u64,
    target: u64,
    mode: u32,
    value: u64,
) -> Result<(), String> {
    let (state, saved) = slots(c, generator, true)?;
    if state == COMPLETED || state == INITIAL && mode != resume_mode::NEXT {
        update(c, generator, COMPLETED, 0)?;
        if mode == resume_mode::THROW {
            release_request(c, generator, target);
            return finish(c, target, value, true);
        }
        return wait_for(
            c,
            if mode == resume_mode::RETURN {
                value
            } else {
                UNDEF
            },
            Action::Deliver,
            generator,
            target,
            1,
            0,
        );
    }
    let mode = if state == AWAITING && mode == resume_mode::THROW {
        super::super::errors::throw(c, value);
        super::THROW_INTO_AWAIT
    } else {
        mode
    };
    let result = enter(
        c,
        generator,
        saved,
        mode,
        if state == INITIAL { UNDEF } else { value },
    );
    match result {
        Ok(value) => after_step(c, generator, target, value),
        Err(e) => {
            release_request(c, generator, target);
            reject_error(c, target, &e)
        }
    }
}

fn after_step(c: &mut Calls<'_>, generator: u64, target: u64, value: u64) -> Result<(), String> {
    match slots(c, generator, true)?.0 {
        AWAITING => wait_for(c, value, Action::Await, generator, target, 0, 0),
        ASYNC_YIELD => wait_for(c, value, Action::Yield, generator, target, 0, 0),
        ASYNC_YIELD_DIRECT => {
            let record = result(c, value, false)?;
            release_request(c, generator, target);
            finish(c, target, record, false)
        }
        _ => {
            update(c, generator, COMPLETED, 0)?;
            wait_for(c, value, Action::Deliver, generator, target, 1, 0)
        }
    }
}

operation!(value async_step(c, iterator: u64, sent: u64) {
    c.layout.words[c.layout.base + STEP_STATUS] &= !u64::from(u32::MAX);
    if slots(c, iterator, true).is_ok() {
        async_resume(
            c,
            iterator,
            resume_mode::NEXT,
            if sent == 0 { UNDEF } else { sent },
        )
    } else {
        from_sync(
            c,
            iterator,
            resume_mode::NEXT,
            if sent == 0 {
                &[]
            } else {
                std::slice::from_ref(&sent)
            },
        )
    }
});
operation!(value finish_step(
    c,
    generator: u64,
    returned: u64,
    _consumer_may_continue: u32
) {
    let target = promises::pending(c)?;
    after_step(c, generator, target, returned)?;
    c.layout.words[c.layout.base + STEP_STATUS] &= !u64::from(u32::MAX);
    Ok(target)
});

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_GENERATOR] = new as *const ();
    slots[op::NEW_ASYNC_GENERATOR] = new_async as *const ();
    slots[op::NEW_GENERATOR_OF_LIBRARY] = new_library as *const ();
    slots[op::GET_GENERATOR_PROTOTYPE] = get_prototype as *const ();
    slots[op::TAKE_GENERATOR_PROTOTYPE] = take_prototype as *const ();
    slots[op::TAKE_GENERATOR_LEFT_IN_PLACE] = take_left as *const ();
    slots[op::SAVE_FRAME_AND_YIELD] = save_yield as *const ();
    slots[op::RESUME_GENERATOR] = resume_generator as *const ();
    slots[op::IS_GENERATOR_SUSPENDED_AT_START] = at_start as *const ();
    slots[op::CREATE_ASYNC_FROM_SYNC_ITERATOR] = async_from_sync as *const ();
    slots[op::ASYNC_ITERATOR_STEP] = async_step as *const ();
    slots[op::FINISH_ASYNC_ITERATOR_STEP] = finish_step as *const ();
}
