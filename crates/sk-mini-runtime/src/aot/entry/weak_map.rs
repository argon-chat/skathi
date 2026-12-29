use super::{
    operations::calls, Calls, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::op;
use crate::aot::weak::{WeakCollection, WeakKind};
use redjs::webapi::util::enc_bool;

use crate::aot::abi::builtin;
use redjs::webapi::util::NULL;

struct WeakMap;
#[skathi_macros::aot_class(WeakMap)]
impl WeakMap {
    #[constructor]
    fn new_map(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        construct(c, WeakKind::Map, args)
    }

    #[method(get, has, set, delete)]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        call(
            c,
            WeakKind::Map,
            builtin::WeakMap.method_name(id)?,
            receiver,
            args,
        )
    }

    #[method(getOrInsert, getOrInsertComputed)]
    fn insert(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let key = args.first().copied().unwrap_or(UNDEF);
        let init = args.get(1).copied().unwrap_or(UNDEF);
        let computed = id == crate::aot::abi::js::WEAK_MAP_PROTO_GET_OR_INSERT_COMPUTED;
        if computed && !c.callable(init) {
            return Err("WeakMap.getOrInsertComputed requires a callback.".into());
        }
        let Some(NativeCell::WeakCollection(m)) = c.vm.native_cell(receiver) else {
            return Err("Expected a WeakMap receiver.".into());
        };
        if m.kind != WeakKind::Map {
            return Err("Expected a WeakMap receiver.".into());
        }
        if let Some(value) = m.get(key) {
            return Ok(value);
        }
        validate_key(c, key)?;
        let value = if computed {
            c.host_call(init, UNDEF, &[key])?
        } else {
            init
        };
        call(c, WeakKind::Map, "set", receiver, &[key, value])?;
        Ok(value)
    }
}

struct WeakSet;
#[skathi_macros::aot_class(WeakSet)]
impl WeakSet {
    #[constructor]
    fn new_set(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        construct(c, WeakKind::Set, args)
    }

    #[method(add, has, delete)]
    fn method(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        call(
            c,
            WeakKind::Set,
            builtin::WeakSet.method_name(id)?,
            receiver,
            args,
        )
    }
}

fn construct(c: &mut Calls<'_>, kind: WeakKind, args: &[u64]) -> Result<u64, String> {
    let target = create(c, kind)?;
    if let Some(&source) = args.first()
        && !matches!(source, NULL | UNDEF)
    {
        for entry in super::arrays::iterable(c, source)? {
            if kind == WeakKind::Set {
                call(c, kind, "add", target, &[entry])?;
            } else {
                if !super::numbers::is_object(c, entry) {
                    return Err("WeakMap expects key-value entries.".into());
                }
                let key = super::keyed::read(c, entry, redjs::webapi::util::enc_i32(0))?;
                let value = super::keyed::read(c, entry, redjs::webapi::util::enc_i32(1))?;
                call(c, kind, "set", target, &[key, value])?;
            }
        }
    }
    Ok(target)
}

fn validate_key(c: &Calls<'_>, key: u64) -> Result<(), String> {
    if super::numbers::is_object(c, key)
        || matches!(c.vm.native_cell(key),Some(NativeCell::Symbol(o)) if o[8] & (1 << 33)==0)
    {
        Ok(())
    } else {
        Err("Weak collections require objects or unregistered symbols as keys.".into())
    }
}

pub(super) fn create(c: &mut Calls<'_>, kind: WeakKind) -> Result<u64, String> {
    let start = c.layout.base + 0x2318 / 8;
    let seeds = [c.layout.words[start], c.layout.words[start + 1]];
    let bits =
        c.vm.alloc_native(NativeCell::WeakCollection(WeakCollection::new(kind, seeds)))?
            .bits;
    let prototype = match kind {
        WeakKind::Map => super::intrinsics::WEAK_MAP_PROTOTYPE,
        WeakKind::Set => super::intrinsics::WEAK_SET_PROTOTYPE,
    };
    if let Some(proto) = c.bindings.intrinsics.get(&prototype) {
        c.vm.native_cells.prototypes.insert(bits, proto.bits);
    }
    Ok(bits)
}

pub(super) fn call(
    c: &mut Calls<'_>,
    kind: WeakKind,
    name: &str,
    map: u64,
    args: &[u64],
) -> Result<u64, String> {
    let key = args.first().copied().unwrap_or(UNDEF);
    let Some(NativeCell::WeakCollection(m)) = c.vm.native_cell(map) else {
        return Err("Expected a weak collection receiver.".into());
    };
    if m.kind != kind {
        return Err("Incompatible weak collection receiver.".into());
    }
    match name {
        "get" if kind == WeakKind::Map => return Ok(m.get(key).unwrap_or(UNDEF)),
        "has" => return Ok(enc_bool(m.get(key).is_some())),
        "set" if kind == WeakKind::Map => {}
        "add" if kind == WeakKind::Set => {}
        "delete" => {}
        _ => return Err(format!("Unsupported weak collection method {name}.")),
    }
    if name != "delete" {
        validate_key(c, key)?;
    }
    let Some(NativeCell::WeakCollection(m)) = c.vm.native_cell_mut(map) else {
        return Err("Expected a weak collection receiver.".into());
    };
    if name == "delete" {
        return Ok(enc_bool(m.delete(key)));
    }
    let before = m.bytes();
    m.set(key, args.get(1).copied().unwrap_or(UNDEF))?;
    let growth = m.bytes().saturating_sub(before);
    c.vm.native_charge(growth);
    Ok(map)
}

unsafe extern "sysv64" fn new_weak_map(instance: *const *const RuntimeTable) -> u64 {
    // SAFETY: this is the current image's synchronous allocation stub.
    let c = unsafe { calls(instance) };
    create(c, WeakKind::Map).unwrap_or_else(|e| c.fail(e))
}

unsafe extern "sysv64" fn new_weak_set(instance: *const *const RuntimeTable) -> u64 {
    // SAFETY: this is the current image's synchronous allocation stub.
    let c = unsafe { calls(instance) };
    create(c, WeakKind::Set).unwrap_or_else(|e| c.fail(e))
}

unsafe extern "sysv64" fn weak_set_add(
    instance: *const *const RuntimeTable,
    set: u64,
    key: u64,
) -> OperationResult {
    // SAFETY: the stub keeps the set and key live while its buffer is resized.
    let c = unsafe { calls(instance) };
    let value = call(c, WeakKind::Set, "add", set, &[key]).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn weak_map_set(
    instance: *const *const RuntimeTable,
    map: u64,
    key: u64,
    value: u64,
) -> OperationResult {
    // SAFETY: the stub keeps the map, key and value live while its buffer is resized.
    let c = unsafe { calls(instance) };
    let value = call(c, WeakKind::Map, "set", map, &[key, value]).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_WEAK_MAP] = new_weak_map as *const ();
    slots[op::NEW_WEAK_SET] = new_weak_set as *const ();
    slots[op::WEAK_MAP_SET] = weak_map_set as *const ();
    slots[op::WEAK_SET_ADD] = weak_set_add as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::cell::{Header, Words, FIRST_OBJECT};
    use crate::aot::entry::{tests::compile, Image, Instance, Value, Vm};

    fn object(vm: &mut Vm) -> Value {
        let mut words = Words::new(2);
        words[0] = Header::object(FIRST_OBJECT).bits();
        vm.alloc_native(NativeCell::Object(words)).unwrap()
    }

    fn map(vm: &mut Vm) -> Value {
        vm.alloc_native(NativeCell::WeakCollection(WeakCollection::new(
            WeakKind::Map,
            [2, 3],
        )))
        .unwrap()
    }

    fn link(vm: &mut Vm, owner: u64, key: u64, value: u64) {
        let Some(NativeCell::WeakCollection(m)) = vm.native_cell_mut(owner) else {
            panic!()
        };
        m.set(key, value).unwrap();
    }

    #[test]
    fn only_a_reachable_map_and_key_keep_the_value_alive() {
        let mut vm = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
        let m = map(&mut vm);
        let key = object(&mut vm);
        vm.collect(true);
        let other = map(&mut vm).bits;
        let chain = object(&mut vm).bits;
        let value = object(&mut vm).bits;
        let dead = object(&mut vm).bits;
        let abandoned = map(&mut vm).bits;
        let lost = object(&mut vm).bits;
        link(&mut vm, m.bits, key.bits, chain);
        link(&mut vm, m.bits, chain, other);
        link(&mut vm, other, key.bits, value);
        link(&mut vm, m.bits, dead, dead);
        link(&mut vm, abandoned, key.bits, lost);
        vm.collect(false);
        for id in [dead, abandoned, lost] {
            assert!(vm.native_cell(id).is_none());
        }
        vm.collect_incremental();
        for id in [other, chain, value] {
            assert!(vm.native_cell(id).is_some());
        }
        vm.collect(true);
        for id in [other, chain, value] {
            assert!(vm.native_cell(id).is_some());
        }
        drop(key);
        vm.collect(true);
        for id in [other, chain, value] {
            assert!(vm.native_cell(id).is_none());
        }
        let Some(NativeCell::WeakCollection(map)) = vm.native_cell(m.bits) else {
            panic!()
        };
        assert_eq!(map.ephemerons().count(), 0);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn computed_weak_set_methods_share_native_key_state() {
        super::super::tests::fixture(
            "(key:object, add:string, has:string, remove:string) {
            const s = new WeakSet<object>();
            return s[add](key) === s && s[has](key) && s[remove](key) && !s.has(key);
        }",
            |m, f| {
                let key = m.array(&[]).unwrap();
                let add = m.string("add").unwrap();
                let has = m.string("has").unwrap();
                let remove = m.string("delete").unwrap();
                // SAFETY: all three dynamic keys resolve to methods of the fresh WeakSet.
                let ok = unsafe { m.call(f, &[key, add, has, remove]) }.unwrap();
                assert_eq!(ok.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn weak_set_probes_rehash_sweep_and_delete_without_retaining_keys() {
        let bytes = compile(
            r#"
            export function create() {return new WeakSet<object>();}
            export function add(m: WeakSet<object>, k:object) {return m.add(k);}
            export function has(m: WeakSet<object>, k:object) {return m.has(k);}
            export function remove(m: WeakSet<object>, k:object) {return m.delete(k);}
            Object.assign(globalThis,{create,add,has,remove});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::NEW_WEAK_SET) && image.uses(op::WEAK_SET_ADD));
        let mut m = Instance::new(&image).unwrap();
        let add = m.closure(1, &[]).unwrap();
        let create = m.closure(2, &[]).unwrap();
        let has = m.closure(3, &[]).unwrap();
        let remove = m.closure(4, &[]).unwrap();
        // SAFETY: the four audited entries allocate a weak set, probe its one-word
        // buckets, and invoke the bound delete method with rooted object keys.
        unsafe {
            let set = m.call(&create, &[]).unwrap();
            m.collect(true);
            let mut keys = Vec::new();
            for _ in 0..96 {
                let key = m.object(&[]).unwrap();
                let pair = [set.clone(), key];
                assert_eq!(m.call(&has, &pair).unwrap().as_bool(), Some(false));
                assert_eq!(m.call(&add, &pair).unwrap().bits, set.bits);
                assert_eq!(m.call(&add, &pair).unwrap().bits, set.bits);
                assert_eq!(m.call(&has, &pair).unwrap().as_bool(), Some(true));
                keys.push(pair);
            }
            let retired = keys.drain(24..).map(|p| p[1].bits).collect::<Vec<_>>();
            m.collect(false);
            m.collect(true);
            let Some(NativeCell::WeakCollection(table)) = m.vm.native_cell(set.bits) else {
                panic!("Missing WeakSet");
            };
            for ptr in retired {
                assert!(m.vm.native_cell(ptr).is_none());
                assert!(table.get(ptr).is_none());
            }
            for pair in &keys {
                assert_eq!(m.call(&has, pair).unwrap().as_bool(), Some(true));
                assert_eq!(m.call(&remove, pair).unwrap().as_bool(), Some(true));
                assert_eq!(m.call(&has, pair).unwrap().as_bool(), Some(false));
                assert_eq!(m.call(&remove, pair).unwrap().as_bool(), Some(false));
                m.call(&add, pair).unwrap();
            }
            m.collect(true);
            for pair in keys {
                assert_eq!(m.call(&has, &pair).unwrap().as_bool(), Some(true));
            }
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn weak_map_delete_builtin_updates_native_probes() {
        super::super::tests::fixture(
            "(k:object,v:unknown){ const m=new WeakMap<object, unknown>(); m.set(k,v); return m.delete(k) && !m.has(k);}",
            |m, f| {
                let key = m.object(&[]).unwrap();
                // SAFETY: the delete builtin receives the newly allocated WeakMap
                // and the same rooted key as the generated set and has stubs.
                let result = unsafe { m.call(f, &[key, Value::NULL]) }.unwrap();
                assert_eq!(result.as_bool(), Some(true));
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn weak_map_native_probes_share_the_resized_and_swept_buffer() {
        let bytes = compile(
            r#"
            export function create() {return new WeakMap<object, unknown>();}
            export function lookup(m: WeakMap<object,unknown>, k:object) {return m.get(k);}
            export function add(m: WeakMap<object,unknown>, k:object, v:unknown) {return m.set(k,v);}
            export function has(m: WeakMap<object,unknown>, k:object) {return m.has(k);}
            Object.assign(globalThis,{create,lookup,add,has});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::NEW_WEAK_MAP) && image.uses(op::WEAK_MAP_SET));
        let mut m = Instance::new(&image).unwrap();
        let add = m.closure(1, &[]).unwrap();
        let create = m.closure(2, &[]).unwrap();
        let has = m.closure(3, &[]).unwrap();
        let lookup = m.closure(4, &[]).unwrap();
        // SAFETY: the four entries use boxed WeakMaps, object keys and flat strings.
        // The aligned buffer is borrowed only while the generated probe is running.
        unsafe {
            let map = m.call(&create, &[]).unwrap();
            let mut keys = vec![];
            for i in 0..96 {
                let key = m.object(&[]).unwrap();
                let value = m.string(&format!("value {i}")).unwrap();
                assert_eq!(
                    m.call(&add, &[map.clone(), key.clone(), value])
                        .unwrap()
                        .bits,
                    map.bits
                );
                keys.push((i, key));
            }
            keys.retain(|(i, _)| i % 3 == 0);
            m.collect(true);
            for (i, key) in &keys {
                let pair = [map.clone(), key.clone()];
                assert_eq!(m.call(&has, &pair).unwrap().as_bool(), Some(true));
                let result = m.call(&lookup, &pair).unwrap();
                assert_eq!(m.text(&result).unwrap(), format!("value {i}"));
            }
            let key = m.object(&[]).unwrap();
            let pair = [map.clone(), key.clone()];
            assert_eq!(m.call(&has, &pair).unwrap().as_bool(), Some(false));
            assert!(m.call(&lookup, &pair).unwrap().is_undefined());
            m.call(&add, &[map.clone(), key.clone(), Value::NULL])
                .unwrap();
            let value = m.string("overwritten").unwrap();
            m.call(&add, &[map, key, value]).unwrap();
            m.collect(false);
            let result = m.call(&lookup, &pair).unwrap();
            assert_eq!(m.text(&result).unwrap(), "overwritten");
        }
    }
}
