use super::*;
use crate::aot::entry;
struct Atom {
    key: String,
    private: Option<usize>,
}
unsafe fn slot(a: G) -> Option<usize> {
    (*a.cast::<Atom>()).private
}
pub(super) unsafe fn key<'a>(a: G) -> &'a str {
    &(*a.cast::<Atom>()).key
}
fn atom(s: String) -> G {
    Box::into_raw(Box::new(Atom {
        key: s,
        private: None,
    }))
    .cast()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_atom8(_: G, p: *const u8, n: usize) -> G {
    atom(String::from_utf8_lossy(slice(p, n)).into_owned())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_atom16(_: G, p: *const u16, n: usize) -> G {
    atom(String::from_utf16_lossy(slice(p, n)))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_atom_free(_: G, a: G) {
    if !a.is_null() {
        drop(Box::from_raw(a.cast::<Atom>()))
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_atom_private(g: G, _: *const u8, _: usize) -> G {
    let b = &mut vm(g).bridge;
    b.serial += 1;
    Box::into_raw(Box::new(Atom {
        key: String::new(),
        private: Some(b.serial),
    }))
    .cast()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_atom_wellknown(_: G, k: u32) -> G {
    atom(format!("\0s{k}"))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_atom_iterator(g: G) -> G {
    rjs_atom_wellknown(g, 0)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_global(g: G) -> u64 {
    enc(vm(g).global)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_global_reset_prototype(g: G, proto: u64) -> i32 {
    JSObjectSetPrototype(g, rjs_global(g) as G, proto as _);
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_global_this(g: G) -> u64 {
    rjs_global(g)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_object_create(g: G, proto: u64, out: *mut u64) -> i32 {
    let m = vm(g);
    let v = m.object(idx(dec(proto)).map(|_| dec(proto)));
    result(m, v, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_array_create(g: G, n: u32, out: *mut u64) -> i32 {
    if n > 1_000_000 {
        return 2;
    }
    let m = vm(g);
    // The host can publish a reference to the array before filling it (structured clone).
    let v = if !m.native_cells.active.is_null() || !m.native_cells.owner.is_null() {
        crate::aot::cell::NativeCell::array_with_length(n as usize)
            .and_then(|cell| m.alloc_native(cell))
            .and_then(|value| m.host_value(value.bits))
            .unwrap_or_else(|e| m.fail(e))
    } else {
        m.array(vec![U; n as usize])
    };
    result(m, v, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_array_length(g: G, obj: u64, out: *mut u32) -> i32 {
    let m = vm(g);
    let len = m.get(dec(obj), "length");
    *out = m.number(len) as u32;
    result(m, U, std::ptr::null_mut())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_array_dense(g: G, obj: u64, out: *mut u32) -> i32 {
    let m = vm(g);
    let v = dec(obj);
    if let Some(Cell::List(xs)) = m.cell(v)
        && !m.bridge.side.contains_key(&v)
    {
        *out = xs.len() as u32;
        1
    } else {
        0
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_async_iterator_prototype(g: G) -> u64 {
    let m = vm(g);
    if m.bridge.async_iterator == 0 {
        let p = m.object(None);
        m.bridge.async_iterator = p;
        m.builtins.insert("%AsyncIteratorPrototype%".into(), p);
    }
    enc(m.bridge.async_iterator)
}
impl Vm {
    pub(in crate::engine) fn sequence_index(&self, v: V, key: &str) -> Option<usize> {
        if matches!(self.cell(v), Some(Cell::Typed)) {
            entry::typed_index_name(key)
        } else {
            key.parse().ok()
        }
    }

    pub(in crate::engine) fn props(&self, v: V) -> Option<&Object> {
        self.cell(v)
            .and_then(Cell::object)
            .or_else(|| self.bridge.side.get(&v))
    }
    pub(in crate::engine) fn props_mut(&mut self, v: V) -> Option<&mut Object> {
        if self.cell(v)?.object().is_some() {
            self.cell_mut(v)?.object_mut()
        } else if !self.isstr(v) {
            self.gc.remember(idx(v)?);
            Some(self.bridge.side.entry(v).or_default())
        } else {
            None
        }
    }
    pub(in crate::engine) fn define_data(&mut self, v: V, k: &str, x: V, attrs: u32) -> bool {
        if let Some(Cell::Aot(cell)) = self.cell(v) {
            return entry::define_property(self, cell.address(), k, x, attrs, None)
                .inspect_err(|e| {
                    self.fail(e.clone());
                })
                .is_ok();
        }
        if let Some((target, handler)) = self.proxy(v) {
            let key = self.string(k.to_owned());
            let desc = self.object(None);
            self.set(desc, "value", x);
            for (name, bit) in [("writable", 1), ("enumerable", 2), ("configurable", 4)] {
                self.set(desc, name, boolean(attrs & bit == 0));
            }
            return match self.trap(handler, "defineProperty", &[target, key, desc]) {
                Some(done) => self.truth(done),
                None => self.define_data(target, k, x, attrs),
            };
        }
        if self.sequence_len(v).is_some() && (k == "length" || self.sequence_index(v, k).is_some())
        {
            self.set(v, k, x);
            return !self.failed();
        }
        let Some(o) = self.props_mut(v) else {
            return false;
        };
        o.getters.remove(k);
        o.setters.remove(k);
        o.fields.insert(k.to_owned(), x);
        if attrs == 0 {
            o.attrs.remove(k);
        } else {
            o.attrs.insert(k.to_owned(), attrs);
        }
        true
    }
    pub(in crate::engine) fn prop_read(&mut self, v: V, k: &str) -> Option<V> {
        if v == self.global
            && k.starts_with("on")
            && let Some(bits) = self.bridge.worker_global
        {
            return Some(
                crate::aot::entry::read_property(self, bits, k).unwrap_or_else(|e| self.fail(e)),
            );
        }
        if let Some((target, handler)) = self.proxy(v) {
            let key = self.string(k.to_owned());
            return Some(
                self.trap(handler, "get", &[target, key, v])
                    .unwrap_or_else(|| self.get(target, k)),
            );
        }
        if let Some(Cell::Aot(cell)) = self.cell(v) {
            let bits = cell.address();
            return Some(
                crate::aot::entry::read_property(self, bits, k).unwrap_or_else(|e| self.fail(e)),
            );
        }
        if self.bridge.classes.contains(v)
            && let Some(r) = self.named_get(v, k)
        {
            return Some(r);
        }
        let mut x = v;
        for _ in 0..64 {
            let o = self.props(x)?;
            if let Some(&v) = o.fields.get(k) {
                return Some(v);
            }
            if let Some(&f) = o.getters.get(k) {
                return Some(if f == U { U } else { self.call(f, v, &[]) });
            }
            x = o.proto?;
        }
        None
    }
    pub(in crate::engine) fn prop_write(&mut self, v: V, k: &str, val: V) -> bool {
        if let Some((target, handler)) = self.proxy(v) {
            let key = self.string(k.to_owned());
            match self.trap(handler, "set", &[target, key, val, v]) {
                Some(done) if !self.truth(done) => {
                    self.fail("Proxy rejected the property write");
                }
                Some(_) => {}
                None => {
                    self.set(target, k, val);
                }
            }
            return true;
        }
        if let Some(Cell::Aot(cell)) = self.cell(v) {
            let bits = cell.address();
            if let Err(e) = crate::aot::entry::write_property(self, bits, k, val) {
                self.fail(e);
            }
            return true;
        }
        if self.bridge.classes.contains(v) && self.named_set(v, k, val) {
            return true;
        }
        let mut x = v;
        for _ in 0..64 {
            let Some(o) = self.props(x) else { break };
            if let Some(&f) = o.setters.get(k) {
                if f != U {
                    self.call(f, v, &[val]);
                } else {
                    self.fail(format!("Read-only property {k}"));
                }
                return true;
            }
            if o.fields.contains_key(k) {
                if o.attrs.get(k).copied().unwrap_or(0) & 1 != 0 {
                    self.fail(format!("Read-only property {k}"));
                    return true;
                }
                break;
            }
            let Some(p) = o.proto else { break };
            x = p;
        }
        false
    }
    pub(in crate::engine) fn has_key(&mut self, v: V, k: &str, own: bool) -> bool {
        if let Some(Cell::Aot(cell)) = self.cell(v) {
            return crate::aot::entry::has_property(self, cell.address(), k, own).unwrap_or_else(
                |e| {
                    self.fail(e);
                    false
                },
            );
        }
        if let Some((target, handler)) = self.proxy(v) {
            if own {
                return self.proxy_descriptor(v, k).is_some_and(|desc| desc != U);
            }
            let key = self.string(k.to_owned());
            return match self.trap(handler, "has", &[target, key]) {
                Some(found) => self.truth(found),
                None => self.has_key(target, k, false),
            };
        }
        if let Some(len) = self.sequence_len(v)
            && (k == "length" || self.sequence_index(v, k).is_some_and(|i| i < len))
        {
            return true;
        }
        let mut x = v;
        for _ in 0..64 {
            let Some(o) = self.props(x) else { break };
            if o.fields.contains_key(k) || o.getters.contains_key(k) {
                return true;
            }
            if own {
                break;
            }
            let Some(p) = o.proto else { break };
            x = p;
        }
        false
    }
    pub(in crate::engine) fn enumerable(&mut self, v: V, parents: bool) -> Vec<String> {
        if let Some(Cell::Aot(cell)) = self.cell(v) {
            return crate::aot::entry::own_keys(self, cell.address()).unwrap_or_else(|e| {
                self.fail(e);
                Vec::new()
            });
        }
        let mut keys = self
            .proxy_keys(v, false)
            .unwrap_or_else(|| self.named_names(v));
        if let Some(len) = self.sequence_len(v) {
            keys.extend((0..len).map(|i| i.to_string()))
        }
        let mut x = v;
        for _ in 0..64 {
            let Some(o) = self.props(x) else { break };
            for k in o.fields.keys().chain(o.getters.keys()) {
                if !k.starts_with('\0')
                    && o.attrs.get(k).copied().unwrap_or(0) & 2 == 0
                    && !keys.contains(k)
                {
                    keys.push(k.clone());
                }
            }
            if !parents {
                break;
            }
            let Some(p) = o.proto else { break };
            x = p;
        }
        keys
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_define_accessor(
    g: G,
    obj: u64,
    a: G,
    get: u64,
    set: u64,
    attrs: u32,
) -> i32 {
    let m = vm(g);
    if let Some(Cell::Aot(cell)) = m.cell(dec(obj)) {
        if slot(a).is_some() {
            return 2;
        }
        let pair = Some([dec(get), dec(set)]);
        return match entry::define_property(m, cell.address(), key(a), U, attrs, pair) {
            Ok(()) => 0,
            Err(error) => {
                m.fail(error);
                2
            }
        };
    }
    let Some(o) = m.props_mut(dec(obj)) else {
        return 2;
    };
    let k = key(a);
    o.fields.remove(k);
    o.getters.insert(k.into(), dec(get));
    o.setters.insert(k.into(), dec(set));
    o.attrs.insert(k.into(), attrs);
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_define(g: G, obj: u64, a: G, val: u64, attrs: u32) -> i32 {
    if let Some(id) = slot(a) {
        let Some(o) = vm(g).props_mut(dec(obj)) else {
            return 2;
        };
        o.private.insert(id, dec(val));
        return 0;
    }
    if vm(g).define_data(dec(obj), key(a), dec(val), attrs) {
        0
    } else {
        2
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_define_index(g: G, obj: u64, i: u32, val: u64) -> i32 {
    if vm(g).define_data(dec(obj), &i.to_string(), dec(val), 0) {
        0
    } else {
        2
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_define_v(g: G, obj: u64, k: u64, val: u64) -> i32 {
    let m = vm(g);
    if m.define_data(dec(obj), &m.text(dec(k)), dec(val), 0) {
        0
    } else {
        2
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_define_many(
    g: G,
    obj: u64,
    atoms: *const G,
    vals: *const u64,
    n: usize,
    attrs: u32,
) -> i32 {
    for (&a, &v) in slice(atoms, n).iter().zip(slice(vals, n)) {
        let rc = rjs_define(g, obj, a, v, attrs);
        if rc != 0 {
            return rc;
        }
    }
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_set(g: G, obj: u64, a: G, val: u64) -> i32 {
    let m = vm(g);
    if slot(a).is_some() {
        return rjs_define(g, obj, a, val, 0);
    }
    m.set(dec(obj), key(a), dec(val));
    result(m, U, std::ptr::null_mut())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_set_index(g: G, obj: u64, i: u32, val: u64) -> i32 {
    let m = vm(g);
    m.set(dec(obj), &i.to_string(), dec(val));
    result(m, U, std::ptr::null_mut())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_get(g: G, obj: u64, a: G, out: *mut u64) -> i32 {
    let m = vm(g);
    let v = dec(obj);
    if matches!(v, U | N) {
        *out = 10;
        return 2;
    }
    if slot(a).is_some() {
        *out = rjs_private_slot(g, obj, a);
        return 0;
    }
    let x = m.get(v, key(a));
    result(m, x, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_get_index(g: G, obj: u64, i: u32, out: *mut u64) -> i32 {
    let m = vm(g);
    let x = m.get(dec(obj), &i.to_string());
    result(m, x, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_get_v(g: G, obj: u64, k: u64, out: *mut u64) -> i32 {
    let m = vm(g);
    let x = match m.cell(dec(k)) {
        Some(Cell::Aot(cell @ crate::aot::cell::NativeCell::Symbol(_))) => {
            entry::read_symbol(m, dec(obj), cell.address()).unwrap_or_else(|e| m.fail(e))
        }
        _ => m.get(dec(obj), &m.text(dec(k))),
    };
    result(m, x, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_get_path(
    g: G,
    mut v: u64,
    atoms: *const G,
    n: usize,
    out: *mut u64,
) -> i32 {
    for &a in slice(atoms, n) {
        let rc = rjs_get(g, v, a, out);
        if rc != 0 {
            return rc;
        }
        v = *out
    }
    *out = v;
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_get_many(g: G, obj: u64, atoms: *const G, n: usize, out: *mut u64) -> i32 {
    for (i, &a) in slice(atoms, n).iter().enumerate() {
        if rjs_get(g, obj, a, out.add(i)) != 0 {
            *out.add(i) = 10;
        }
    }
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_has(g: G, obj: u64, a: G) -> i32 {
    if let Some(id) = slot(a) {
        return vm(g)
            .props(dec(obj))
            .is_some_and(|o| o.private.contains_key(&id)) as i32;
    }
    let m = vm(g);
    let found = m.has_key(dec(obj), key(a), false);
    property_status(m, i32::from(found))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_private_slot(g: G, obj: u64, a: G) -> u64 {
    enc(vm(g)
        .props(dec(obj))
        .and_then(|o| o.private.get(&slot(a)?))
        .copied()
        .unwrap_or(U))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_get_own_data(g: G, obj: u64, a: G, out: *mut u64) -> i32 {
    let m = vm(g);
    let v = dec(obj);
    let value = if let Some(id) = slot(a) {
        m.props(v).and_then(|o| o.private.get(&id)).copied()
    } else if let Some(Cell::Aot(cell)) = m.cell(v) {
        let bits = cell.address();
        crate::aot::entry::own_data(m, bits, key(a)).ok().flatten()
    } else {
        let name = key(a);
        m.props(v)
            .and_then(|o| o.fields.get(name))
            .copied()
            .or_else(|| {
                if name == "length" {
                    return Some(num(m.sequence_len(v)? as f64));
                }
                let i = name.parse::<usize>().ok()?;
                m.sequence_item(v, i).filter(|_| i.to_string() == name)
            })
    };
    if let Some(x) = value {
        *out = enc(x);
        1
    } else {
        0
    }
}
unsafe fn own(m: &mut Vm, v: V, k: &str, out: *mut u64) -> i32 {
    let found = m.has_key(v, k, true);
    if m.failed() {
        result(m, U, out);
        return -1;
    }
    if !found {
        return 0;
    }
    let x = m.get(v, k);
    if result(m, x, out) == 0 {
        1
    } else {
        -1
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_own_get_index(g: G, obj: u64, i: u32, out: *mut u64) -> i32 {
    own(vm(g), dec(obj), &i.to_string(), out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_own_get_v(g: G, obj: u64, k: u64, out: *mut u64) -> i32 {
    let m = vm(g);
    let k = m.text(dec(k));
    own(m, dec(obj), &k, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_plain_object(g: G, value: u64) -> i32 {
    let m = vm(g);
    let v = dec(value);
    i32::from(match m.cell(v) {
        Some(Cell::Aot(cell)) => crate::aot::entry::plain_object(m, cell.address()),
        Some(Cell::Obj(obj)) => {
            !obj.error
                && obj
                    .proto
                    .is_none_or(|p| p == N || Some(p) == m.host_prototype("Object"))
        }
        _ => false,
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_has_own_v(g: G, obj: u64, key: u64, exc: *mut u64) -> i32 {
    let m = vm(g);
    let v = dec(obj);
    if matches!(m.cell(v), None | Some(Cell::Str(_))) {
        return -2;
    }
    let name = m.text(dec(key));
    let has = m.has_key(v, &name, true);
    if m.failed() {
        result(m, U, exc);
        return -1;
    }
    i32::from(has)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_hide_shared_buffer_constructor(g: G) -> i32 {
    let m = vm(g);
    let Some(proto) = m.host_prototype("SharedArrayBuffer") else {
        return 0;
    };
    i32::from(delete_key(m, proto, "constructor") != 1)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_delete(g: G, obj: u64, a: G) -> i32 {
    let m = vm(g);
    let v = dec(obj);
    let k = key(a);
    if let Some(id) = slot(a) {
        if let Some(o) = m.props_mut(v) {
            o.private.remove(&id);
        }
        return 1;
    }
    let deleted = delete_key(m, v, k);
    property_status(m, deleted)
}

fn property_status(m: &mut Vm, status: i32) -> i32 {
    if m.failed() {
        m.take_exception();
        return -1;
    }
    status
}

pub(super) fn delete_key(m: &mut Vm, v: V, k: &str) -> i32 {
    if let Some(Cell::Aot(cell)) = m.cell(v) {
        return match entry::delete_property(m, cell.address(), k) {
            Ok(deleted) => i32::from(deleted),
            Err(error) => {
                m.fail(error);
                -1
            }
        };
    }
    if let Some((target, handler)) = m.proxy(v) {
        let key = m.string(k.to_owned());
        return match m.trap(handler, "deleteProperty", &[target, key]) {
            Some(_) if m.failed() => -1,
            Some(done) => i32::from(m.truth(done)),
            None => delete_key(m, target, k),
        };
    }
    if m.named_delete(v, k) {
        return 1;
    }
    let Some(o) = m.props_mut(v) else { return -2 };
    if o.attrs.get(k).copied().unwrap_or(0) & 4 != 0 {
        return 0;
    }
    o.fields.remove(k);
    o.attrs.remove(k);
    o.getters.remove(k);
    o.setters.remove(k);
    1
}
unsafe fn keys(m: &mut Vm, names: Vec<String>, out: *mut u64) -> i32 {
    let names = names.into_iter().map(|s| m.string(s)).collect();
    let list = m.array(names);
    result(m, list, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_own_keys(g: G, obj: u64, out: *mut u64) -> i32 {
    let m = vm(g);
    let names = m.enumerable(dec(obj), false);
    keys(m, names, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_first_own_keys(
    g: G,
    obj: u64,
    max: u32,
    total: *mut u32,
    out: *mut u64,
) -> i32 {
    let m = vm(g);
    let mut names = m.enumerable(dec(obj), false);
    if let Some(total) = total.as_mut() {
        *total = names.len() as u32;
    }
    names.truncate(max as usize);
    keys(m, names, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_enumerable_keys(g: G, obj: u64, out: *mut u64) -> i32 {
    let m = vm(g);
    let names = m.enumerable(dec(obj), true);
    keys(m, names, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn JSObjectGetPrototype(g: G, obj: G) -> *const c_void {
    let m = vm(g);
    let v = dec(obj as u64);
    enc(if matches!(m.cell(v), Some(Cell::Iter(..))) {
        m.native("Iterator.prototype")
    } else {
        m.props(v).and_then(|o| o.proto).unwrap_or(N)
    }) as _
}
#[unsafe(no_mangle)]
unsafe extern "C" fn JSObjectSetPrototype(g: G, obj: G, proto: *const c_void) {
    let v = dec(proto as u64);
    if let Some(o) = vm(g).props_mut(dec(obj as u64)) {
        o.proto = idx(v).map(|_| v)
    }
}

#[test]
fn typed_view_host_properties_use_only_canonical_numeric_indices() {
    let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
    let view = m.aot_typed_new(2, &[num(2.)]).unwrap();
    m.set(view, "1", num(9.));
    for key in ["tag", "01", "+1", "1.0", "1e0"] {
        assert!(m.define_data(view, key, num(11.), 0));
        m.set(view, key, num(17.));
        assert!(m.has_key(view, key, true));
        assert_eq!(m.get(view, key), num(17.));
        assert_eq!(delete_key(&mut m, view, key), 1);
        assert!(!m.has_key(view, key, true));
        assert_eq!(m.get(view, key), U);
    }
    for key in ["-1", "-0", "0.5", "2", "NaN", "Infinity"] {
        m.set(view, key, num(3.));
        assert!(!m.has_key(view, key, true));
        assert_eq!(m.get(view, key), U);
    }
    assert_eq!(m.get(view, "0"), num(0.));
    assert_eq!(m.get(view, "1"), num(9.));
    assert!(!m.failed());
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn host_reads_activation_defined_by_the_image() {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };
    use redjs::webapi::util::{call, define, get, is_cell, make_fn, FALSE, TRUE, UNDEF};

    #[redjs::host_fn]
    unsafe fn active(g: G, _: G) -> u64 {
        let activation = get(g, rjs_global(g), "__SK_ACTIVATION__");
        if !is_cell(activation) {
            return UNDEF;
        }
        call(g, get(g, activation, "isActive"), activation, &[]).unwrap_or(UNDEF)
    }

    let bytes = compile(
        r#"
        declare const __SK_AOT_HOST__: { active(): boolean };
        let at = -Infinity;
        const activation = Object.freeze({
            isActive: () => Date.now() - at <= 5000,
            consume: () => { at = -Infinity; },
        });
        Object.defineProperty(globalThis, "__SK_ACTIVATION__", {value: activation, configurable: true});
        globalThis.before = __SK_AOT_HOST__.active();
        at = Date.now();
        globalThis.during = __SK_AOT_HOST__.active();
        activation.consume();
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the owner stays pinned across synchronous callbacks and collection.
    unsafe {
        let g = m.context();
        let check = make_fn(g, "active", 0, active);
        define(g, rjs_global(g), "active", check, 0);
        m.import_global("active").unwrap();
        m.evaluate(1).unwrap();
        assert!(m.global("__SK_ACTIVATION__").is_some());
        assert_eq!(m.global("before").unwrap().bits, FALSE);
        assert_eq!(m.global("during").unwrap().bits, TRUE);
        m.collect(true);
        assert_eq!(active(g, std::ptr::null_mut()), FALSE);
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn host_looks_up_registered_symbol_keys_on_image_objects() {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };
    let bytes = compile(
        r#"
        const key = Symbol.for("writer");
        globalThis.owner = { [key]: 42, "Symbol(writer)": 0 };
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the owner stays pinned and the symbol registry retains the key.
    unsafe {
        let g = m.context();
        m.evaluate(1).unwrap();
        let owner = m.global("owner").unwrap();
        let handle = vm(g).host_value(owner.bits).unwrap();
        let global = vm(g).global;
        let symbol = vm(g).get(global, "Symbol");
        let lookup = vm(g).get(symbol, "for");
        let label = vm(g).string("writer".into());
        let key = vm(g).call(lookup, symbol, &[label]);
        assert!(!vm(g).failed());
        m.collect(true);
        let mut out = 0;
        assert_eq!(rjs_get_v(g, enc(handle), enc(key), &mut out), glue::OK);
        assert_eq!(dec(out), num(42.));
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_definitions_delete_and_private_roots_share_one_owner() {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };
    let bytes = compile(
        r#"
        globalThis.owner = {};
        globalThis.getValue = function(this: {x:number}) { return this.x + 1; };
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the module and its private slot stay rooted, and the atoms belong to g.
    unsafe {
        let g = m.context();
        m.evaluate(1).unwrap();
        let [owner, getter] = ["owner", "getValue"].map(|name| {
            let value = m.global(name).unwrap();
            enc(vm(g).host_value(value.bits).unwrap())
        });
        let private = rjs_atom_private(g, std::ptr::null(), 0);
        let x = atom("x".into());
        let y = atom("y".into());
        let child = vm(g).string("retained".into());
        assert_eq!(rjs_define(g, owner, private, enc(child), 0), 0);
        assert_eq!(rjs_define(g, owner, x, enc(num(41.)), 0), 0);
        assert_eq!(rjs_define_accessor(g, owner, y, getter, enc(U), 0), 0);
        m.collect(true);
        let mut out = 0;
        assert_eq!(rjs_get(g, owner, private, &mut out), 0);
        assert_eq!(vm(g).text(dec(out)), "retained");
        assert_eq!(rjs_get(g, owner, y, &mut out), 0);
        assert_eq!(dec(out), num(42.));
        assert_eq!(rjs_delete(g, owner, x), 1);
        assert_eq!(rjs_get(g, owner, x, &mut out), 0);
        assert_eq!(dec(out), U);
        for key in [x, y, private] {
            rjs_atom_free(g, key);
        }
    }
}
