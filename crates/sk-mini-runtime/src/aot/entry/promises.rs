use super::{
    arrays, classes, descriptors, keyed, numbers, objects, operations::calls, proxy, Calls,
    NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{builtin, js, op};
use crate::engine::{Group, PromiseFn, U, V};
use redjs::webapi::util::{enc_i32, NULL};

struct Promise;

impl super::Instance<'_> {
    pub(super) fn bind_promise_methods(&mut self) -> Result<(), String> {
        let length = self.layout.intern(&self.image, "length")?;
        let name = self.layout.intern(&self.image, "name")?;
        for method in builtin::Promise.methods {
            let (label, arity) = match method.name {
                "constructor" => ("Promise", 1),
                "species" => ("get [Symbol.species]", 0),
                "then" => ("then", 2),
                "withResolvers" => ("withResolvers", 0),
                name => (name, 1),
            };
            let label = self.string(label)?;
            for (key, value) in [(length, enc_i32(arity)), (name, label.bits)] {
                self.intrinsic_property(method.id, key, value, descriptors::CONFIGURABLE);
            }
        }
        Ok(())
    }
}

#[skathi_macros::aot_class(Promise)]
impl Promise {
    #[constructor]
    fn construct(c: &mut Calls<'_>, _: u32, target: u64, args: &[u64]) -> Result<u64, String> {
        let executor = args.first().copied().unwrap_or(UNDEF);
        if !c.callable(executor) {
            return Err("Promise requires a callable executor.".into());
        }
        let promise = pending_for_target(c, target)?;
        let value = handle(c, promise)?;
        let executor = c.vm.host_value(executor)?;
        c.vm.execute_promise(value, executor);
        Ok(promise)
    }

    #[static_method(all, allSettled, allKeyed, allSettledKeyed, any, race)]
    fn combine(c: &mut Calls<'_>, id: u32, ctor: u64, args: &[u64]) -> Result<u64, String> {
        let kind = match builtin::Promise.method_name(id)? {
            "all" => Group::All,
            "allKeyed" => Group::AllKeyed(c.vm.array(Vec::new())),
            "allSettled" => Group::Settled,
            "allSettledKeyed" => Group::SettledKeyed(c.vm.array(Vec::new())),
            "any" => Group::Any,
            "race" => Group::Race,
            _ => unreachable!(),
        };
        let source = args.first().copied().unwrap_or(UNDEF);
        aggregate(c, ctor, kind, Items::Source(source))
    }

    #[static_method(resolve)]
    fn resolve(c: &mut Calls<'_>, _: u32, ctor: u64, args: &[u64]) -> Result<u64, String> {
        resolve(c, ctor, args.first().copied().unwrap_or(UNDEF))
    }

    #[static_method(reject)]
    fn reject(c: &mut Calls<'_>, _: u32, ctor: u64, args: &[u64]) -> Result<u64, String> {
        let cap = Capability::new(c, ctor)?;
        cap.settle(c, true, args.first().copied().unwrap_or(UNDEF))
    }

    #[static_method(try)]
    fn attempt(c: &mut Calls<'_>, _: u32, ctor: u64, args: &[u64]) -> Result<u64, String> {
        if !numbers::is_object(c, ctor) {
            return Err("Promise.try requires an object receiver.".into());
        }
        let callback = args.first().copied().unwrap_or(UNDEF);
        match c.host_call(callback, UNDEF, args.get(1..).unwrap_or_default()) {
            Ok(value) => resolve(c, ctor, value),
            Err(error) => {
                let reason = rejection(c, &error)?;
                let cap = Capability::new(c, ctor)?;
                let reason = c.bindings.wrap(c.vm, reason)?;
                cap.settle(c, true, reason)
            }
        }
    }

    #[static_method(withResolvers)]
    fn with_resolvers(c: &mut Calls<'_>, _: u32, ctor: u64, _: &[u64]) -> Result<u64, String> {
        let cap = Capability::new(c, ctor)?;
        let result = c.new_object(c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits)?;
        for (name, value) in [
            ("promise", cap.promise),
            ("resolve", c.bindings.wrap(c.vm, cap.pair[0])?),
            ("reject", c.bindings.wrap(c.vm, cap.pair[1])?),
        ] {
            let key = c.layout.intern(&c.image, name)?;
            descriptors::define_field(c, result, key, value)?;
        }
        Ok(result)
    }

    #[method(then)]
    fn then(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let yes = c.vm.host_value(args.first().copied().unwrap_or(UNDEF))?;
        let no = c.vm.host_value(args.get(1).copied().unwrap_or(UNDEF))?;
        chain_result(c, receiver, yes, no)
    }

    #[method(catch)]
    fn catch(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        invoke_then(
            c,
            receiver,
            &[UNDEF, args.first().copied().unwrap_or(UNDEF)],
        )
    }

    #[method(finally)]
    fn finally(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        if !numbers::is_object(c, receiver) {
            return Err("Promise.prototype.finally requires an object receiver.".into());
        }
        let ctor = species(c, receiver)?;
        let f = args.first().copied().unwrap_or(UNDEF);
        let mut handlers = [f; 2];
        if c.callable(f) {
            let callback = c.vm.host_value(f)?;
            let constructor = c.vm.host_value(ctor)?;
            for (i, handler) in handlers.iter_mut().enumerate() {
                let v = c.vm.promise_function(PromiseFn::Finally {
                    constructor,
                    callback,
                    reject: i == 1,
                });
                *handler = c.bindings.wrap(c.vm, v)?;
            }
        }
        invoke_then(c, receiver, &handlers)
    }
}

type InstancePtr = *const *const RuntimeTable;

pub(super) fn input(c: &mut Calls<'_>, bits: u64) -> Result<V, String> {
    if matches!(c.vm.native_cell(bits),Some(NativeCell::Host(_,v)) if c.vm.is_promise_handle(*v)) {
        return handle(c, bits);
    }
    c.vm.host_value(bits)
}

fn property(c: &mut Calls<'_>, object: u64, name: &str) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, name)?;
    Ok(objects::get(c, object, key)?.unwrap_or(UNDEF))
}

fn invoke_then(c: &mut Calls<'_>, object: u64, args: &[u64]) -> Result<u64, String> {
    let method = property(c, object, "then")?;
    c.host_call(method, object, args)
}

fn chain_result(c: &mut Calls<'_>, receiver: u64, yes: V, no: V) -> Result<u64, String> {
    let source = handle(c, receiver)?;
    let ctor = species(c, receiver)?;
    if ctor == c.bindings.intrinsics[&js::PROMISE].bits {
        let next = c.vm.promise_new();
        c.vm.promise_then_into(source, yes, no, next);
        return c.bindings.wrap(c.vm, next);
    }
    let cap = Capability::new(c, ctor)?;
    c.vm.promise_chain(source, yes, no, cap.pair);
    Ok(cap.promise)
}

fn species(c: &mut Calls<'_>, receiver: u64) -> Result<u64, String> {
    let default = c.bindings.intrinsics[&js::PROMISE].bits;
    let ctor = property(c, receiver, "constructor")?;
    if ctor == UNDEF {
        return Ok(default);
    }
    if !numbers::is_object(c, ctor) {
        return Err("The promise constructor must be an object.".into());
    }
    let symbol = c.bindings.intrinsics[&js::SYMBOL_SPECIES].bits;
    match keyed::read(c, ctor, symbol)? {
        NULL | UNDEF => Ok(default),
        value if proxy::constructible(c, value) => Ok(value),
        _ => Err("Promise species must be a constructor.".into()),
    }
}

struct Capability {
    promise: u64,
    pair: [V; 2],
}

impl Capability {
    fn new(c: &mut Calls<'_>, ctor: u64) -> Result<Self, String> {
        if ctor == c.bindings.intrinsics[&js::PROMISE].bits {
            let target = c.vm.promise_new();
            return Ok(Self {
                promise: c.bindings.wrap(c.vm, target)?,
                pair: c.vm.resolvers(target, 0),
            });
        }
        if !proxy::constructible(c, ctor) {
            return Err("Expected a promise constructor.".into());
        }
        let executor = c.vm.promise_function(PromiseFn::Executor([U; 2]));
        let bits = c.bindings.wrap(c.vm, executor)?;
        let promise = classes::construct(c, ctor, ctor, &[bits])?;
        let pair =
            c.vm.capability_pair(executor)
                .filter(|pair| pair.iter().all(|&f| c.vm.callable(f)))
                .ok_or("Promise constructor must supply callable resolve and reject functions.")?;
        Ok(Self { promise, pair })
    }

    fn settle(&self, c: &mut Calls<'_>, rejected: bool, value: u64) -> Result<u64, String> {
        let f = c.bindings.wrap(c.vm, self.pair[usize::from(rejected)])?;
        c.host_call(f, UNDEF, &[value])?;
        Ok(self.promise)
    }
}

fn resolve(c: &mut Calls<'_>, ctor: u64, value: u64) -> Result<u64, String> {
    if !numbers::is_object(c, ctor) {
        return Err("Promise.resolve requires an object receiver.".into());
    }
    let v = input(c, value)?;
    if c.vm.is_promise_handle(v) && property(c, value, "constructor")? == ctor {
        return Ok(value);
    }
    if ctor == c.bindings.intrinsics[&js::PROMISE].bits {
        let target = c.vm.promise_new();
        c.vm.promise_settle(target, false, v);
        return c.bindings.wrap(c.vm, target);
    }
    Capability::new(c, ctor)?.settle(c, false, value)
}

pub(crate) fn promise_finally(
    vm: &mut crate::Vm,
    ctor: V,
    callback: V,
    prior: Result<V, V>,
) -> Result<V, String> {
    super::callbacks::with_host_frame(vm, |c| {
        let callback = c.bindings.wrap(c.vm, callback)?;
        let ctor = c.bindings.wrap(c.vm, ctor)?;
        let value = c.host_call(callback, UNDEF, &[])?;
        let promise = resolve(c, ctor, value)?;
        let restore = c.vm.promise_function(PromiseFn::Restore(prior));
        let handler = c.bindings.wrap(c.vm, restore)?;
        let result = invoke_then(c, promise, &[handler])?;
        input(c, result)
    })
}

enum Items<'a> {
    Source(u64),
    Arguments(&'a [u64]),
}

impl Items<'_> {
    fn consume(
        self,
        c: &mut Calls<'_>,
        kind: Group,
        mut visit: impl FnMut(&mut Calls<'_>, u64) -> Result<(), String>,
    ) -> Result<(), String> {
        let source = match self {
            Self::Arguments(values) => return values.iter().try_for_each(|&item| visit(c, item)),
            Self::Source(source) => source,
        };
        let Some(keys) = kind.keys() else {
            return arrays::consume(c, source, visit);
        };
        if !numbers::is_object(c, source) {
            return Err("Keyed promise aggregation requires an object.".into());
        }
        for property in super::enumeration::copy_keys(c, source, true)? {
            if let Some(item) = property.read(c, source)? {
                let id = property.id(c)?;
                let key = match c.vm.native_cells.symbols.get(&id) {
                    Some(&symbol) => symbol,
                    None => c.property_name(id)?,
                };
                let key = c.vm.host_value(key)?;
                c.vm.mutate_items(keys, |keys| keys.push(key));
                visit(c, item)?;
            }
        }
        Ok(())
    }
}

fn aggregate(c: &mut Calls<'_>, ctor: u64, kind: Group, items: Items<'_>) -> Result<u64, String> {
    let cap = Capability::new(c, ctor)?;
    let result = (|| -> Result<(), String> {
        let resolve = property(c, ctor, "resolve")?;
        if !c.callable(resolve) {
            return Err("The promise constructor needs a callable resolve method.".into());
        }
        let group = if matches!(kind, Group::Race) {
            U
        } else {
            c.vm.start_group()
        };
        let mut index = 0;
        items.consume(c, kind, |c, item| {
            if index >= 1_000_000 {
                return Err("Iterable exceeds the mini array budget.".into());
            }
            let promise = c.host_call(resolve, ctor, &[item])?;
            let mut pair = cap.pair;
            if group != U {
                c.vm.add_group_item(group);
                for (i, handler) in pair.iter_mut().enumerate() {
                    let reject = i == 1;
                    if kind.collects(reject) {
                        *handler = c.vm.promise_function(PromiseFn::Element {
                            group,
                            kind,
                            index,
                            reject,
                            finish: cap.pair,
                        });
                    }
                }
            }
            let then = property(c, promise, "then")?;
            const THEN: u32 = builtin::Promise.member("then", true, false);
            if then == c.bindings.intrinsics[&THEN].bits {
                chain_result(c, promise, pair[0], pair[1])?;
            } else {
                let yes = c.bindings.wrap(c.vm, pair[0])?;
                let no = c.bindings.wrap(c.vm, pair[1])?;
                c.host_call(then, promise, &[yes, no])?;
            }
            index += 1;
            Ok(())
        })?;
        if group != U
            && let Some(result) = c.vm.finish_group(group, kind)
        {
            let value = c.bindings.wrap(c.vm, result.unwrap_or_else(|e| e))?;
            cap.settle(c, result.is_err(), value)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let reason = rejection(c, &error)?;
        let reason = c.bindings.wrap(c.vm, reason)?;
        return cap.settle(c, true, reason);
    }
    Ok(cap.promise)
}

fn rejection(c: &mut Calls<'_>, error: &str) -> Result<V, String> {
    let reason = match super::errors::take_exception(c) {
        Ok(value) => value,
        Err(_) => super::errors::make(c, crate::aot::abi::builtin::TypeError.id, error)?,
    };
    c.vm.host_value(reason)
}

#[derive(Clone, Copy)]
enum Source {
    Iterator {
        object: V,
        next: V,
        asynchronous: bool,
    },
    ArrayLike {
        object: V,
        length: usize,
    },
}

#[derive(Clone, Copy)]
enum Phase {
    Step,
    Value,
    Mapped,
    Closing(V),
}

#[derive(Clone, Copy)]
pub(crate) struct AsyncArray {
    source: Source,
    mapper: V,
    this: V,
    list: V,
    phase: Phase,
}

impl AsyncArray {
    pub(crate) fn trace(&self, roots: &mut Vec<V>) {
        roots.extend([self.mapper, self.this, self.list]);
        match self.source {
            Source::Iterator { object, next, .. } => roots.extend([object, next]),
            Source::ArrayLike { object, .. } => roots.push(object),
        }
        if let Phase::Closing(reason) = self.phase {
            roots.push(reason);
        }
    }

    fn wait(self, c: &mut Calls<'_>, target: V, bits: u64, phase: Phase) -> Result<(), String> {
        let item = input(c, bits)?;
        c.vm.await_array_item(target, item, Self { phase, ..self });
        Ok(())
    }

    fn finish(self, c: &mut Calls<'_>, target: V) -> Result<(), String> {
        let result = wrap_list(c, self.list)?;
        c.vm.promise_settle(target, false, result);
        Ok(())
    }

    fn advance(self, c: &mut Calls<'_>, target: V) -> Result<(), String> {
        let value = match self.source {
            Source::Iterator {
                object,
                next,
                asynchronous,
            } => {
                let object = c.bindings.wrap(c.vm, object)?;
                let next = c.bindings.wrap(c.vm, next)?;
                if asynchronous {
                    let step = c.host_call(next, object, &[])?;
                    return self.wait(c, target, step, Phase::Step);
                }
                let iterator = super::arrays::ProtocolIterator { object, next };
                let Some(item) = iterator.step(c)? else {
                    return self.finish(c, target);
                };
                item
            }
            Source::ArrayLike { object, length } => {
                let index = c.vm.items(self.list).unwrap().len();
                if index == length {
                    return self.finish(c, target);
                }
                let object = c.bindings.wrap(c.vm, object)?;
                super::arrays::access::element(c, object, index, false)?
            }
        };
        self.wait(c, target, value, Phase::Value)
    }

    fn step(c: &mut Calls<'_>, value: V) -> Result<Option<V>, String> {
        let record = c.bindings.wrap(c.vm, value)?;
        if !super::numbers::is_object(c, record) {
            return Err("Iterator.next must return an object.".into());
        }
        let done = c.layout.intern(&c.image, "done")?;
        if super::objects::get(c, record, done)?.is_some_and(|v| c.truthy(v)) {
            return Ok(None);
        }
        let key = c.layout.intern(&c.image, "value")?;
        let item = super::objects::get(c, record, key)?.unwrap_or(UNDEF);
        input(c, item).map(Some)
    }

    fn accept(self, c: &mut Calls<'_>, target: V, value: V) -> Result<(), String> {
        let index = c.vm.items(self.list).unwrap().len();
        if index >= 1_000_000 {
            return Err("Array.fromAsync exceeds the mini array budget.".into());
        }
        if !matches!(self.phase, Phase::Mapped) && self.mapper != U {
            let mapper = c.bindings.wrap(c.vm, self.mapper)?;
            let this = c.bindings.wrap(c.vm, self.this)?;
            let item = c.bindings.wrap(c.vm, value)?;
            let mapped = c.host_call(mapper, this, &[item, enc_i32(index as i32)])?;
            return self.wait(c, target, mapped, Phase::Mapped);
        }
        c.vm.mutate_items(self.list, |v| v.push(value));
        self.advance(c, target)
    }

    fn close(self, c: &mut Calls<'_>, target: V, reason: V) -> Result<bool, String> {
        if let Source::Iterator {
            object,
            asynchronous,
            ..
        } = self.source
        {
            let iterator = c.bindings.wrap(c.vm, object)?;
            let key = c.layout.intern(&c.image, "return")?;
            if let Some(method) = super::objects::get(c, iterator, key)?
                && !matches!(method, UNDEF | NULL)
            {
                let record = c.host_call(method, iterator, &[])?;
                let cleanup = if asynchronous {
                    record
                } else {
                    if !super::numbers::is_object(c, record) {
                        return Err("Iterator.return must return an object.".into());
                    }
                    let done = c.layout.intern(&c.image, "done")?;
                    super::objects::get(c, record, done)?;
                    let value = c.layout.intern(&c.image, "value")?;
                    super::objects::get(c, record, value)?.unwrap_or(UNDEF)
                };
                self.wait(c, target, cleanup, Phase::Closing(reason))?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn resume(
        self,
        vm: &mut crate::Vm,
        target: V,
        result: Result<V, V>,
    ) -> Result<(), String> {
        super::callbacks::with_frame(vm, |c| {
            let result = match (self.phase, result) {
                (Phase::Closing(reason), _) | (Phase::Step, Err(reason)) => {
                    c.vm.promise_settle(target, true, reason);
                    return Ok(());
                }
                (Phase::Step, Ok(record)) => match Self::step(c, record) {
                    Ok(None) => return self.finish(c, target),
                    Ok(Some(item)) => Ok(item),
                    Err(error) => {
                        let reason = rejection(c, &error)?;
                        c.vm.promise_settle(target, true, reason);
                        return Ok(());
                    }
                },
                (_, result) => result,
            };
            let reason = match result {
                Err(reason) => reason,
                Ok(value) => match self.accept(c, target, value) {
                    Ok(()) => return Ok(()),
                    Err(error) => rejection(c, &error)?,
                },
            };
            match self.close(c, target, reason) {
                Ok(true) => return Ok(()),
                Err(_) => {
                    let _ = super::errors::take_exception(c);
                }
                Ok(false) => {}
            }
            c.vm.promise_settle(target, true, reason);
            Ok(())
        })
    }
}

fn async_source(c: &mut Calls<'_>, source: u64) -> Result<Source, String> {
    if matches!(source, UNDEF | NULL) {
        return Err("Array.fromAsync requires an iterable or array-like value.".into());
    }
    let symbol = c.bindings.intrinsics[&js::SYMBOL_ASYNC_ITERATOR].bits;
    let key = super::descriptors::property_key(c, symbol)?;
    let method = match super::objects::get(c, source, key)? {
        Some(method) => method,
        None => match c.vm.native_cell(source) {
            Some(&NativeCell::Host(_, handle)) => {
                let method = c.vm.host_property(Some(handle), "\0s2")?.unwrap_or(U);
                c.bindings.wrap(c.vm, method)?
            }
            _ => UNDEF,
        },
    };
    let asynchronous = !matches!(method, UNDEF | NULL);
    let iterator = if asynchronous {
        let iterator = c.host_call(method, source, &[])?;
        super::arrays::ProtocolIterator::direct(c, iterator)?
    } else if let Some(iterator) = super::arrays::ProtocolIterator::open(c, source)? {
        iterator
    } else {
        return Ok(Source::ArrayLike {
            object: c.vm.host_value(source)?,
            length: super::arrays::access::length(c, source)?,
        });
    };
    Ok(Source::Iterator {
        object: c.vm.host_value(iterator.object)?,
        next: c.vm.host_value(iterator.next)?,
        asynchronous,
    })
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
        AsyncArray {
            source: async_source(c, source)?,
            mapper: c.vm.host_value(mapper)?,
            this: c.vm.host_value(this)?,
            list: c.vm.array(Vec::new()),
            phase: Phase::Value,
        }
        .advance(c, p)
    })();
    if let Err(e) = result {
        let error = rejection(c, &e)?;
        c.vm.promise_settle(p, true, error);
    }
    c.bindings.wrap(c.vm, p)
}

pub(crate) fn array_result(vm: &mut crate::Vm, list: V) -> Result<V, String> {
    super::callbacks::with_frame(vm, |c| wrap_list(c, list))
}

pub(crate) fn keyed_result(vm: &mut crate::Vm, keys: V, list: V) -> Result<V, String> {
    super::callbacks::with_frame(vm, |c| {
        let result = c.new_object(NULL)?;
        let keys =
            c.vm.items(keys)
                .ok_or("Missing promise result keys.")?
                .clone();
        let values = c.vm.items(list).ok_or("Missing promise results.")?.clone();
        for (key, value) in keys.into_iter().zip(values) {
            let key = c.bindings.wrap(c.vm, key)?;
            let id = descriptors::property_key(c, key)?;
            let value = c.bindings.wrap(c.vm, value)?;
            descriptors::define_field(c, result, id, value)?;
        }
        c.vm.host_value(result)
    })
}

fn wrap_list(c: &mut Calls<'_>, list: V) -> Result<V, String> {
    let values = c.vm.items(list).ok_or("Missing promise results.")?.clone();
    let bits = values
        .into_iter()
        .map(|v| c.bindings.wrap(c.vm, v))
        .collect::<Result<Vec<_>, _>>()?;
    let array = super::arrays::of(c, &bits)?;
    c.vm.host_value(array)
}

#[skathi_macros::aot_fn]
unsafe fn all(p: InstancePtr, count: u32, ptr: *const u64, _direct: u32) -> OperationResult {
    // SAFETY: the PromiseAll stub spills count consecutive boxed arguments in the current frame.
    let c = unsafe { calls(p) };
    let result = unsafe { super::arrays::arguments(count, ptr) }.and_then(|items| {
        let ctor = c.bindings.intrinsics[&js::PROMISE].bits;
        aggregate(c, ctor, Group::All, Items::Arguments(items))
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

fn pending_for_target(c: &mut Calls<'_>, target: u64) -> Result<u64, String> {
    if target == c.bindings.intrinsics[&js::PROMISE].bits {
        return pending(c);
    }
    let fallback = c.bindings.intrinsics[&js::PROMISE_PROTOTYPE].bits;
    let parent = classes::allocation_parent(c, target, fallback)?;
    let value = pending(c)?;
    classes::set_parent(c, value, parent)?;
    Ok(value)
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

#[skathi_macros::aot_fn]
unsafe fn new(instance: InstancePtr) -> u64 {
    // SAFETY: the calling frame owns this pending promise.
    let c = unsafe { calls(instance) };
    pending(c).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn create(instance: InstancePtr, constructor: u64) -> OperationResult {
    // SAFETY: this constructor belongs to the active realm.
    let c = unsafe { calls(instance) };
    let result = pending_for_target(c, constructor);
    operation_result(c, result)
}

fn operation_result(c: &mut Calls<'_>, result: Result<u64, String>) -> OperationResult {
    match result {
        Ok(value) => OperationResult {
            value,
            exception: 0,
        },
        Err(error) => {
            super::errors::host_exception(c, &error);
            OperationResult {
                value: UNDEF,
                exception: 1,
            }
        }
    }
}

pub(super) fn settle_value(
    c: &mut Calls<'_>,
    promise: u64,
    bits: u64,
    reject: bool,
) -> Result<(), String> {
    let target = handle(c, promise)?;
    let value = input(c, bits)?;
    c.vm.promise_settle(target, reject, value);
    Ok(())
}

#[skathi_macros::aot_fn]
unsafe fn settle<const REJECT: bool>(instance: InstancePtr, promise: u64, bits: u64) -> u64 {
    // SAFETY: the image holds the target and resolution through this operation.
    let c = unsafe { calls(instance) };
    if let Err(e) = settle_value(c, promise, bits, REJECT) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn returned(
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
        let resolution = input(c, value)?;
        c.vm.promise_settle(target, false, resolution);
        Ok(output)
    })();
    OperationResult {
        value: result.unwrap_or_else(|e| c.fail(e)),
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn then(
    instance: InstancePtr,
    promise: u64,
    success: u64,
    failure: u64,
    derived: u64,
) -> OperationResult {
    // SAFETY: all arguments belong to the current image. The queue retains the reaction.
    let c = unsafe { calls(instance) };
    let result = if derived == 0 {
        Promise::then(c, promise, &[success, failure])
    } else {
        handle(c, promise).and_then(|v| {
            let next = handle(c, derived)?;
            let yes = c.vm.host_value(success)?;
            let no = c.vm.host_value(failure)?;
            c.vm.promise_then_into(v, yes, no, next);
            Ok(derived)
        })
    };
    operation_result(c, result)
}

#[skathi_macros::aot_fn]
unsafe fn catch(instance: InstancePtr, promise: u64, failure: u64) -> OperationResult {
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

#[skathi_macros::aot_fn]
unsafe fn settle_awaited(p: InstancePtr, promise: u64) -> u64 {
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

#[skathi_macros::aot_fn]
unsafe fn reject_thrown(p: InstancePtr, _frame: u64) -> OperationResult {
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

#[skathi_macros::aot_fn]
unsafe fn settled_result(p: InstancePtr, value: u64, status: u32) -> u64 {
    // SAFETY: the allSettled stub retains the settlement value until this returns.
    let c = unsafe { calls(p) };
    if !matches!(status, 1 | 2) {
        return c.fail("Expected a settled promise.".into());
    }
    settlement_object(c, value, status == 2).unwrap_or_else(|e| c.fail(e))
}

fn settlement_object(c: &mut Calls<'_>, value: u64, rejected: bool) -> Result<u64, String> {
    let (status, property) = if rejected {
        ("rejected", "reason")
    } else {
        ("fulfilled", "value")
    };
    let status = c.vm.alloc_native(NativeCell::string(status))?.bits;
    let object = c.new_object(c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits)?;
    for (name, bits) in [("status", status), (property, value)] {
        let key = c.layout.intern(&c.image, name)?;
        descriptors::define_field(c, object, key, bits)?;
    }
    Ok(object)
}

pub(crate) fn settlement(vm: &mut crate::Vm, value: V, rejected: bool) -> Result<V, String> {
    super::callbacks::with_frame(vm, |c| {
        let value = c.bindings.wrap(c.vm, value)?;
        let object = settlement_object(c, value, rejected)?;
        c.vm.host_value(object)
    })
}

const FUNCTION_BITS: u32 = 22;
const HANDLER_BITS: u32 = 3;
const CHAIN_PREFIX: usize = 5;

#[skathi_macros::aot_fn]
unsafe fn chain(p: InstancePtr, description: u32) -> u64 {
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

#[skathi_macros::aot_fn]
unsafe fn start<const VALUE: bool>(p: InstancePtr, value: u64, chain: u64) {
    // SAFETY: the completed chain and all captures are rooted in this stub.
    let c = unsafe { calls(p) };
    if let Err(e) = start_chain(c, value, chain, VALUE) {
        c.fail(e);
    }
}

#[cfg(test)]
mod tests {
    mod subclass;

    use super::*;
    use crate::aot::{
        entry::{
            callbacks,
            tests::{compile, fixture},
            Instance,
        },
        Image, Value,
    };

    fn checkpoint(source: &str, expected: &[(&str, f64)]) {
        let bytes = compile(source);
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the module and its microtasks run while the owner remains pinned.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            m.collect(true);
            redjs::web::checkpoint(g);
        }
        m.after_wave();
        for &(name, value) in expected {
            assert_eq!(
                m.global(name).and_then(|v| v.as_number()),
                Some(value),
                "{name}"
            );
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn from_async_keeps_async_values_and_awaits_each_mapper_in_order() {
        checkpoint(
            r#"
            let index = 0;
            let mapped = 0;
            const source = {
                [Symbol.iterator]() { throw 1; },
                [Symbol.asyncIterator]() {
                    return { next() {
                        if (mapped !== index) throw 2;
                        if (index === 2) return Promise.resolve({done: true});
                        return Promise.resolve({ done: false, value: Promise.resolve(++index) });
                    }};
                }
            };
            Array.fromAsync(source, (n, i) => (n as Promise<number>).then(v => {
                ++mapped;
                return v + i;
            })).then(a => { globalThis.answer = a[0] * 10 + a[1]; },
                e => { globalThis.answer = e; });
            const pending = new Promise(() => {});
            let sent = false;
            const once = { [Symbol.asyncIterator]() {
                return { next() {
                    const done = sent;
                    sent = true;
                    return Promise.resolve({done, value: pending});
                }};
            }};
            Array.fromAsync(once).then(a => { globalThis.same = a[0] === pending ? 1 : 0; });
        "#,
            &[("answer", 13.), ("same", 1.)],
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn from_async_waits_for_sync_cleanup_and_keeps_mapper_error() {
        checkpoint(
            r#"
            const marker = {};
            let order = "";
            const source = { [Symbol.iterator]() {
                return {
                    next() { return {done: false, value: 1}; },
                    return() {
                        return {
                            get done() { order += "d"; return true as const; },
                            get value() {
                                order += "v";
                                return Promise.resolve(0).then(() => {}).then(() => {
                                    order += "c";
                                    throw 42;
                                });
                            }
                        };
                    }
                };
            }};
            Array.fromAsync(source, () => { throw marker; })
                .catch(reason => { globalThis.closed = reason === marker && order === "dvc" ? 1 : 0; });
        "#,
            &[("closed", 1.)],
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn from_async_consumes_generators_and_closes_on_mapper_failure() {
        checkpoint(
            r#"
            const marker = {};
            const source = { async *[Symbol.asyncIterator]() { yield 1; } };
            Array.fromAsync(source).then(v => { globalThis.generator = v[0]; });
            let closed = 0;
            const iterator = { [Symbol.asyncIterator]() {
                return {
                    next() { return Promise.resolve({done: false, value: 1}); },
                    return() { return Promise.resolve(2).then(n => { closed = n; return {done: true, value: n}; }); }
                };
            }};
            Array.fromAsync(iterator, () => Promise.reject(marker))
                .catch(reason => { globalThis.closed = reason === marker ? closed : 0; });
        "#,
            &[("generator", 1.), ("closed", 2.)],
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn from_async_reads_sync_iterators_and_array_like_values_lazily() {
        checkpoint(
            r#"
            const a = [Promise.resolve(2), 3];
            const b = { length: 2, 0: 2, 1: 3 };
            Array.fromAsync(a, n => { a[1] = 4; return n; })
                .then(v => { globalThis.first = v[0] * 10 + v[1]; });
            Array.fromAsync(b, n => { b[1] = 5; return n; })
                .then(v => { globalThis.second = v[0] * 10 + v[1]; });
        "#,
            &[("first", 24.), ("second", 25.)],
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn promises_preserve_thenables_error_brands_and_rejection_identity() {
        checkpoint(
            r#"
            const marker = {};
            const source = { [Symbol.iterator]() { return { next() { throw marker; } }; } };
            Promise.all(source).catch(e => { globalThis.first = e === marker ? 1 : 0; });
            Array.fromAsync(source).catch(e => { globalThis.second = e === marker ? 1 : 0; });
            Promise.resolve({ then(resolve) { resolve(42); } }).then(x => { globalThis.third = x; });
            Promise.any([]).catch(e => {
                globalThis.fourth = e instanceof AggregateError && e.errors.length === 0 ? 1 : 0;
            });
            Promise.race(null as unknown as []).catch(e => { globalThis.fifth = e instanceof TypeError ? 1 : 0; });
            const boxed = new Number(5);
            Promise.resolve(boxed).then(v => { globalThis.sixth = v === boxed ? 1 : 0; });
            Promise.resolve(7n).then(v => { globalThis.seventh = v === 7n ? 1 : 0; });
            Promise.resolve({ get then() { throw marker; } })
                .catch(e => { globalThis.eighth = e === marker ? 1 : 0; });
            Promise.resolve("\ud800").then(v => { globalThis.ninth = v.charCodeAt(0); });
        "#,
            &[
                ("first", 1.),
                ("second", 1.),
                ("third", 42.),
                ("fourth", 1.),
                ("fifth", 1.),
                ("sixth", 1.),
                ("seventh", 1.),
                ("eighth", 1.),
                ("ninth", 0xd800 as f64),
            ],
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn reactions_adopt_promises_fulfilled_in_the_image() {
        checkpoint(
            r#"
            Promise.resolve().then(() => Promise.resolve())
                .then(() => { globalThis.empty = 1; });
            Promise.resolve(40).then(n => Promise.resolve(n + 2))
                .then(n => { globalThis.answer = n; });
        "#,
            &[("empty", 1.), ("answer", 42.)],
        );
    }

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
