use super::{
    classes,
    descriptors::{self, Own, CONFIGURABLE, ENUMERABLE, WRITABLE},
    enumeration,
    intrinsics::OBJECT_PROTOTYPE,
    objects, Array, Calls, Header, NativeCell, UNDEF,
};
use crate::aot::{abi::ty, cell::Words};
use redjs::webapi::util::NULL;

mod access;
pub(super) use access::install;

const REVOKED: &str = "Cannot perform an operation on a revoked Proxy.";

#[skathi_macros::aot_class(Proxy)]
impl Proxy {
    #[constructor]
    fn new_proxy(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        create(c, args)
    }

    #[static_method]
    fn revocable(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let proxy = Self::new_proxy(c, args)?;
        let revoke = c.revoker(proxy)?;
        let record = c.new_object(c.bindings.intrinsics[&OBJECT_PROTOTYPE].bits)?;
        for (name, value) in [("proxy", proxy), ("revoke", revoke)] {
            let key = c.layout.intern(&c.image, name)?;
            objects::store(c, record, key, value)?;
        }
        Ok(record)
    }
}

pub(super) fn revoke(c: &mut Calls<'_>, callee: u64) -> Result<u64, String> {
    let Some(NativeCell::Bound(revoker)) = c.vm.native_cell_mut(callee) else {
        return Err("Missing Proxy revocation function.".into());
    };
    let proxy = std::mem::replace(&mut revoker[5], UNDEF);
    if proxy == UNDEF {
        return Ok(UNDEF);
    }
    let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(proxy) else {
        return Err("Missing revocable Proxy.".into());
    };
    // Keep the callable and constructor bits, which remain observable after revocation.
    words[2] = NULL;
    words[3] = NULL;
    words[4] = 0;
    words[5..].fill(u64::MAX);
    Ok(UNDEF)
}

fn create(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let &[target, handler, ..] = args else {
        return Err("Proxy requires a target and a handler.".into());
    };
    if !is_object(c, target) || !is_object(c, handler) {
        return Err("Proxy target and handler must be objects.".into());
    }
    // The target and handler are traced as ordinary wide edges. The handler
    // structure IDs stay empty and all thirteen trap offsets require lookup.
    let mut words = Words::new(7);
    words[0] = Header::proxy().bits();
    if c.callable(target) {
        words[0] |= 2 << 48;
        if constructible(c, target) {
            words[0] |= 0x80 << 48;
        }
    }
    words[2] = target;
    words[3] = handler;
    words[5..].fill(u64::MAX);
    Ok(c.vm.alloc_native(NativeCell::Object(words))?.bits)
}

fn is_object(c: &Calls<'_>, value: u64) -> bool {
    match c.vm.native_cell(value) {
        Some(NativeCell::Object(o)) => Header::kind(o[0]) >= ty::OBJECT,
        Some(
            NativeCell::Array(_)
            | NativeCell::Boxed(_)
            | NativeCell::Host(..)
            | NativeCell::Collection(_)
            | NativeCell::WeakCollection(_)
            | NativeCell::Bound(_)
            | NativeCell::Method(..)
            | NativeCell::Closure(_),
        ) => true,
        _ => false,
    }
}

pub(super) fn constructible(c: &Calls<'_>, target: u64) -> bool {
    if let Some(registration) = c
        .bindings
        .dispatch
        .get(&target)
        .and_then(|id| c.bindings.constructors.get(id))
    {
        return registration.construct.is_some();
    }
    match c.vm.native_cell(target) {
        Some(NativeCell::Bound(o)) => o[4] != 0 && constructible(c, o[4]),
        Some(NativeCell::Method(o, _)) => Header::kind(o[0]) == ty::INTERNAL_FUNCTION,
        Some(NativeCell::Closure(f)) => {
            f.word() >> 63 != 0
                || super::ClosureInfo::read(&c.image, f.number())
                    .is_ok_and(|info| info.executable != 0)
        }
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::PROXY_OBJECT => {
            o[0] & (0x80 << 48) != 0
        }
        _ => false,
    }
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn is_constructor(
    instance: *const *const super::RuntimeTable,
    value: u64,
) -> usize {
    // SAFETY: this operation inspects a live cell in the current instance.
    usize::from(constructible(
        unsafe { super::operations::calls(instance) },
        value,
    ))
}

pub(super) fn reflect_apply(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let &[callee, receiver, list, ..] = args else {
        return Err("Reflect.apply requires a function, receiver and argument list.".into());
    };
    if !c.callable(callee) {
        return Err("Reflect.apply requires a callable target.".into());
    }
    let values = super::arguments::values(c, list)?;
    c.host_call(callee, receiver, &values)
}

pub(super) fn reflect_construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
    let &[callee, list, ..] = args else {
        return Err("Reflect.construct requires a constructor and argument list.".into());
    };
    let target = args.get(2).copied().unwrap_or(callee);
    if !constructible(c, callee) || !constructible(c, target) {
        return Err(
            "Reflect.construct requires constructible target and newTarget functions.".into(),
        );
    }
    let values = super::arguments::values(c, list)?;
    classes::construct(c, callee, target, &values)
}

pub(super) struct Proxy {
    pub(super) target: u64,
    handler: u64,
    callable: bool,
}

pub(super) fn of(c: &Calls<'_>, base: u64) -> Option<Proxy> {
    from_cell(c.vm.native_cell(base)?)
}

pub(super) fn from_cell(cell: &NativeCell) -> Option<Proxy> {
    match cell {
        NativeCell::Object(o) if Header::kind(o[0]) == ty::PROXY_OBJECT => Some(Proxy {
            target: o[2],
            handler: o[3],
            callable: cell.callable(),
        }),
        _ => None,
    }
}

pub(super) fn target(c: &Calls<'_>, mut value: u64) -> u64 {
    while let Some(p) = of(c, value) {
        value = p.target;
    }
    value
}

pub(super) fn checked_target(c: &Calls<'_>, mut value: u64) -> Result<u64, String> {
    while let Some(p) = of(c, value) {
        p.check()?;
        value = p.target;
    }
    Ok(value)
}

pub(super) fn extensible(c: &mut Calls<'_>, mut base: u64) -> Result<bool, String> {
    let mut answers = vec![];
    while let Some(p) = of(c, base) {
        if let Some(method) = p.method(c, "isExtensible")? {
            let result = c.host_call(method, p.handler, &[p.target])?;
            answers.push(c.truthy(result));
        }
        base = p.target;
    }
    let actual = descriptors::extensible(c, base);
    if answers.iter().any(|&v| v != actual) {
        return Err("Proxy isExtensible trap contradicts its target.".into());
    }
    Ok(actual)
}

pub(super) fn on_write(c: &Calls<'_>, mut base: u64, key: u32) -> Result<Option<Proxy>, String> {
    for _ in 0..256 {
        if let Some(proxy) = of(c, base) {
            return Ok(Some(proxy));
        }
        if descriptors::typed_element_in_bounds(c, base, key).is_some()
            || objects::own(c, base, key)?.is_some()
        {
            return Ok(None);
        }
        base = objects::parent(c, base);
        if base == NULL {
            return Ok(None);
        }
    }
    Err("AOT prototype chain is cyclic or too long.".into())
}

fn property(c: &mut Calls<'_>, key: u32) -> Result<u64, String> {
    if let Some(&symbol) = c.vm.native_cells.symbols.get(&key) {
        return Ok(symbol);
    }
    c.property_name(key)
}

impl Proxy {
    pub(super) fn descriptor(&self, c: &mut Calls<'_>, key: u32) -> Result<Option<Own>, String> {
        let reported = self.trap(c, "getOwnPropertyDescriptor", key, &[])?;
        if let Some(value) = reported
            && value != UNDEF
            && !is_object(c, value)
        {
            return Err(
                "Proxy getOwnPropertyDescriptor must return an object or undefined.".into(),
            );
        }
        self.check_depth(c)?;
        c.depth += 1;
        let current = descriptors::own(c, self.target, key);
        c.depth -= 1;
        let current = current?;
        let Some(reported) = reported else {
            return Ok(current);
        };
        if reported == UNDEF {
            if let Some(desc) = current
                && (desc.attrs & CONFIGURABLE == 0 || !extensible(c, self.target)?)
            {
                return Err("Proxy getOwnPropertyDescriptor hid a protected property.".into());
            }
            return Ok(None);
        }
        let extensible = extensible(c, self.target)?;
        let desc = Own::from_trap(c, reported)?;
        let valid = match current {
            None => extensible && desc.attrs & CONFIGURABLE != 0,
            Some(old) if old.attrs & CONFIGURABLE != 0 => desc.attrs & CONFIGURABLE != 0,
            Some(old) => {
                (old.attrs ^ desc.attrs) & (ENUMERABLE | CONFIGURABLE | WRITABLE) == 0
                    && old.pair == desc.pair
                    && (old.pair.is_some()
                        || old.attrs & WRITABLE != 0
                        || c.equal(old.value, desc.value, true))
            }
        };
        if !valid {
            return Err("Proxy getOwnPropertyDescriptor contradicts its target.".into());
        }
        Ok(Some(desc))
    }

    pub(super) fn keys(&self, c: &mut Calls<'_>) -> Result<Vec<u32>, String> {
        let Some(method) = self.method(c, "ownKeys")? else {
            return self.target_keys(c);
        };
        let list = c.host_call(method, self.handler, &[self.target])?;
        let mut keys = vec![];
        let mut seen = std::collections::HashSet::new();
        for item in super::arguments::values(c, list)? {
            if !matches!(
                c.vm.native_cell(item),
                Some(NativeCell::String(_) | NativeCell::Symbol(_))
            ) {
                return Err("Proxy ownKeys trap must return only strings and symbols.".into());
            }
            let key = descriptors::property_key(c, item)?;
            if !seen.insert(key) {
                return Err("Proxy ownKeys trap returned a duplicate key.".into());
            }
            keys.push(key);
        }
        let extensible = extensible(c, self.target)?;
        let actual = self.target_keys(c)?;
        for key in actual {
            let desc = descriptors::own(c, self.target, key)?;
            if !seen.remove(&key)
                && (!extensible || desc.is_some_and(|d| d.attrs & CONFIGURABLE == 0))
            {
                return Err("Proxy ownKeys trap omitted a protected key.".into());
            }
        }
        if !extensible && !seen.is_empty() {
            return Err("Proxy ownKeys trap added a key to a non-extensible target.".into());
        }
        Ok(keys)
    }

    fn target_keys(&self, c: &mut Calls<'_>) -> Result<Vec<u32>, String> {
        self.check_depth(c)?;
        c.depth += 1;
        let props = enumeration::properties(c, self.target, true, true);
        c.depth -= 1;
        props?
            .into_iter()
            .map(|p| match p.key {
                Some(key) => Ok(key),
                None => c.layout.intern(&c.image, &p.name),
            })
            .collect()
    }

    fn check_depth(&self, c: &Calls<'_>) -> Result<(), String> {
        if c.depth >= 64 {
            return Err("Maximum AOT Proxy lookup depth exceeded.".into());
        }
        Ok(())
    }

    fn check(&self) -> Result<(), String> {
        if self.handler == NULL {
            Err(REVOKED.into())
        } else {
            Ok(())
        }
    }

    pub(super) fn callable(&self, _c: &Calls<'_>) -> bool {
        self.callable
    }

    pub(super) fn apply(
        &self,
        c: &mut Calls<'_>,
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        if !self.callable(c) {
            return Err("Proxy target is not callable.".into());
        }
        let Some(method) = self.method(c, "apply")? else {
            return c.host_call(self.target, receiver, args);
        };
        let list =
            c.vm.alloc_native(NativeCell::Array(Array::new(args)?))?
                .bits;
        c.host_call(method, self.handler, &[self.target, receiver, list])
    }

    pub(super) fn construct(
        &self,
        c: &mut Calls<'_>,
        new_target: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        self.check()?;
        if !constructible(c, self.target) {
            return Err("Proxy target is not a constructor.".into());
        }
        let Some(method) = self.method(c, "construct")? else {
            return classes::construct(c, self.target, new_target, args);
        };
        let list =
            c.vm.alloc_native(NativeCell::Array(Array::new(args)?))?
                .bits;
        let value = c.host_call(method, self.handler, &[self.target, list, new_target])?;
        if !is_object(c, value) {
            return Err("Proxy construct trap must return an object.".into());
        }
        Ok(value)
    }

    fn trap(
        &self,
        c: &mut Calls<'_>,
        name: &str,
        key: u32,
        extra: &[u64],
    ) -> Result<Option<u64>, String> {
        let Some(method) = self.method(c, name)? else {
            return Ok(None);
        };
        let mut args = [self.target, property(c, key)?, UNDEF, UNDEF];
        args[2..2 + extra.len()].copy_from_slice(extra);
        c.host_call(method, self.handler, &args[..2 + extra.len()])
            .map(Some)
    }

    fn method(&self, c: &mut Calls<'_>, name: &str) -> Result<Option<u64>, String> {
        self.check()?;
        let id = c.layout.intern(&c.image, name)?;
        // The handler's prototype may itself be a proxy. Guard this lookup before
        // entering JS, where the normal callback depth limit takes over.
        self.check_depth(c)?;
        c.depth += 1;
        let method = objects::resolve(c, self.handler, id, true, self.handler);
        c.depth -= 1;
        let Some(method) = method? else {
            return Ok(None);
        };
        if matches!(method, NULL | UNDEF) {
            return Ok(None);
        }
        if !c.callable(method) {
            return Err(format!("Proxy {name} trap must be callable."));
        }
        Ok(Some(method))
    }

    pub(super) fn get(
        &self,
        c: &mut Calls<'_>,
        key: u32,
        receiver: u64,
    ) -> Result<Option<u64>, String> {
        let Some(result) = self.trap(c, "get", key, &[receiver])? else {
            return Ok(None);
        };
        access::validate_get(c, self.target, key, result).map(Some)
    }

    pub(super) fn has(&self, c: &mut Calls<'_>, key: u32) -> Result<Option<bool>, String> {
        let Some(result) = self.trap(c, "has", key, &[])? else {
            return Ok(None);
        };
        access::validate_has(c, self.target, key, result).map(Some)
    }

    pub(super) fn set(
        &self,
        c: &mut Calls<'_>,
        key: u32,
        value: u64,
        receiver: u64,
    ) -> Result<Option<bool>, String> {
        let Some(answer) = self.trap(c, "set", key, &[value, receiver])? else {
            return Ok(None);
        };
        access::validate_set(c, self.target, key, value, answer).map(Some)
    }

    pub(super) fn define(
        &self,
        c: &mut Calls<'_>,
        key: u32,
        desc: &descriptors::Description,
    ) -> Result<Option<bool>, String> {
        let Some(method) = self.method(c, "defineProperty")? else {
            return Ok(None);
        };
        let args = [self.target, property(c, key)?, desc.to_object(c)?];
        let result = c.host_call(method, self.handler, &args)?;
        if !c.truthy(result) {
            return Ok(Some(false));
        }
        let current = descriptors::own(c, self.target, key)?;
        let extensible = extensible(c, self.target)?;
        if !desc.valid_proxy_definition(c, current, extensible) {
            return Err("Proxy defineProperty trap contradicts its target.".into());
        }
        Ok(Some(true))
    }

    pub(super) fn delete(&self, c: &mut Calls<'_>, key: u32, strict: bool) -> Result<bool, String> {
        let Some(result) = self.trap(c, "deleteProperty", key, &[])? else {
            return objects::delete(c, self.target, key, strict);
        };
        let ok = c.truthy(result);
        if !ok && strict {
            return Err("Proxy deleteProperty trap rejected the deletion.".into());
        }
        if ok && access::protected(c, self.target, key)? {
            return Err("Proxy deleteProperty trap hid a non-configurable property.".into());
        }
        Ok(ok)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{tests::fixture, Value};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_array_forwards_indices_and_length() {
        fixture(
            r#"() {
            const a = [1,2];
            const p = new Proxy(a, {});
            p[2] = 9;
            if (!Array.isArray(p) || p.length !== 3 || a[2] !== 9 || !(1 in p)) return false;
            return delete p[1] && !(1 in a) && p[0] === 1;
        }"#,
            |m, f| {
                // SAFETY: this proxy forwards all indexed operations to the rooted array.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_apply_uses_the_host_call_abi() {
        fixture(
            r#"() {
            const p = new Proxy((v:number) => v+1, {
                apply(t,r,a) { return Reflect.apply(t,r,a)+2; }
            });
            return p(4);
        }"#,
            |m, f| {
                // SAFETY: the proxy forwards one number to a boxed closure in this image.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(result.as_number(), Some(7.));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_construct_forwards_new_target() {
        fixture(
            r#"() {
            class Box {
                value:number;
                constructor(v:number) { this.value = v; }
            }
            const p = new Proxy(Box, {
                construct(t,a,n) { a[0] += 3; return Reflect.construct(t,a,n); }
            });
            const box = new p(4);
            return box.value === 7 && Object.getPrototypeOf(box) === Box.prototype;
        }"#,
            |m, f| {
                for i in 0..300 {
                    // SAFETY: the trap passes a real argument array and an AOT class constructor.
                    let result = unsafe { m.call(f, &[]) }.unwrap();
                    assert_eq!(result.as_bool(), Some(true));
                    if i % 8 == 7 {
                        m.collect(true);
                    }
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_construct_uses_imported_redjs_constructor() {
        fixture(
            r#"(Ctor:new (q:string) => {get(k:string):string|null}) {
                const Wrapped = new Proxy(Ctor, {
                    construct(t,args,nt) {return Reflect.construct(t,args,nt);}
                });
                const params = new Wrapped("id=wrapped");
                const proxy = new Proxy(params, {
                    get(t,k) { return Reflect.get(t,k,t).bind(t); }
                });
                return proxy.get("id");
            }"#,
            |m, f| {
                let handle =
                    m.vm.host_property(None, "URLSearchParams")
                        .unwrap()
                        .unwrap();
                let bits = m.bindings.wrap(&mut m.vm, handle).unwrap();
                let ctor = m.vm.native_cells.root(bits).unwrap();
                // SAFETY: the wrapped host constructor and its prototype belong to this VM.
                let answer = unsafe { m.call(f, &[ctor]) }.unwrap();
                assert_eq!(m.text(&answer).unwrap(), "wrapped");
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_traps_keep_handler_and_target_across_gc() {
        fixture(
            r#"(p:Record<string,unknown>|null, key:string) {
            if (!p) {
              const handler = {
                marker: 3,
                get(t,k,r) { return k === "self" ? r : t[k] + this.marker; },
                set(t,k,v,r) { t[k] = r.self === r ? v + this.marker : 0; return true; },
                has(t,k) { return k in t; },
                deleteProperty(t,k) { return delete t[k]; }
              };
              return new Proxy({}, handler);
            }
            p[key] = 8;
            if (!(key in p) || p.self !== p || p[key] !== 14) return false;
            return delete p[key] && !(key in p);
        }"#,
            |m, f| {
                let key = m.string("dynamic 🌐").unwrap();
                // SAFETY: this factory returns a non-callable proxy with four ordinary traps.
                let proxy = unsafe { m.call(f, &[Value::NULL, key.clone()]) }.unwrap();
                m.collect(true);
                // SAFETY: the proxy roots both the handler and the target.
                let answer = unsafe { m.call(f, &[proxy, key]) }.unwrap();
                assert_eq!(answer.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn inherited_proxy_passes_the_original_receiver_to_reflect() {
        fixture(
            r#"() {
                const target = { x: 1, get self() { return this; } };
                const p = new Proxy(target, {
                    get(t,k,r) { return Reflect.get(t,k,r); },
                    set(t,k,v,r) { return Reflect.set(t,k,v,r); }
                });
                const child = Object.create(p);
                child.x = 7;
                return child.self === child && child.x === 7 && target.x === 1;
            }"#,
            |m, f| {
                // SAFETY: all receivers and both forwarding traps belong to this image.
                let answer = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(answer.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn proxy_fallback_preserves_accessor_receiver() {
        fixture(
            r#"() {
            const target = { x: 1, get self() { return this; } };
            const p = new Proxy(target, {});
            p.x = 5;
            return p.self === p && p.x === 5 && "x" in p && target.x === 5;
        }"#,
            |m, f| {
                // SAFETY: this probe forwards to its own mutable record and getter.
                let answer = unsafe { m.call(f, &[]) }.unwrap();
                assert_eq!(answer.as_bool(), Some(true));
            },
        );
    }
}
