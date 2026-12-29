use super::*;
use crate::aot::cell::NativeCell;
use glue::brand;
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_kind(g: G, bits: u64) -> u32 {
    let m = vm(g);
    let v = dec(bits);
    match v {
        U | ABS => 0,
        N => 1,
        F | T => 2,
        _ if numeric(v) => {
            if bits >= 0xfffe000000000000 {
                3
            } else {
                4
            }
        }
        _ if m.isstr(v) => 5,
        _ if m.callable(v) => 9,
        _ if m.is_buffer(v) => 12,
        _ if m.is_data_view(v) => 11,
        _ => match m.cell(v) {
            Some(Cell::List(_) | Cell::Aot(NativeCell::Array(_))) => 10,
            Some(Cell::Typed) => 11,
            Some(Cell::Promise(_)) => 13,
            _ => 8,
        },
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_brand(g: G, bits: u64, out: *mut glue::RjsBrandInfo) -> u32 {
    let m = vm(g);
    let v = dec(bits);
    if let Some(info) = m.buffer_brand(v) {
        *out = info;
        return info.brand;
    }
    *out = Default::default();
    let b = if v == m.global {
        brand::GLOBAL
    } else if proxy_target(m, v).is_some() {
        brand::PROXY
    } else if m.callable(v) {
        brand::FUNCTION
    } else if m.bridge.classes.contains(v) {
        brand::OTHER
    } else {
        match m.cell(v) {
            None | Some(Cell::Str(_)) => brand::NONE,
            Some(Cell::Obj(o)) => {
                if !o.private.is_empty() {
                    (*out).flags |= brand::F_REDJS_SLOT
                }
                if o.error {
                    brand::ERROR
                } else {
                    brand::PLAIN
                }
            }
            Some(Cell::List(_) | Cell::Aot(NativeCell::Array(_))) => brand::ARRAY,
            Some(Cell::Aot(NativeCell::Object(_))) => brand::PLAIN,
            Some(Cell::Promise(_)) => brand::PROMISE,
            Some(Cell::Map(_)) => brand::MAP,
            _ => brand::OTHER,
        }
    };
    (*out).brand = b;
    b
}
pub(super) fn proxy_target(m: &mut Vm, value: V) -> Option<V> {
    match m.cell(value)? {
        Cell::Proxy(target, _) => Some(*target),
        Cell::Aot(cell) => {
            let bits = cell.address();
            crate::aot::entry::proxy_target(m, bits)
        }
        _ => None,
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_proxy_target(g: G, bits: u64) -> u64 {
    enc(proxy_target(vm(g), dec(bits)).unwrap_or(U))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_wrapper_value(_: G, _: u64, _: *mut u64) -> i32 {
    2
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_regexp_parts(_: G, _: u64, _: *mut u64, _: *mut u64) -> i32 {
    2
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_to_boolean(g: G, v: u64) -> i32 {
    vm(g).truth(dec(v)) as i32
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_to_number_x(g: G, v: u64, out: *mut f64, err: *mut u64) -> i32 {
    let m = vm(g);
    *out = m.number(dec(v));
    result(m, U, err)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_to_number(g: G, v: u64, out: *mut f64) -> i32 {
    rjs_to_number_x(g, v, out, std::ptr::null_mut())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_strict_equals(g: G, a: u64, b: u64) -> i32 {
    vm(g).equal(dec(a), dec(b)) as i32
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_to_string(g: G, bits: u64, out: *mut u64) -> i32 {
    let m = vm(g);
    let v = dec(bits);
    let x = m.string_value(v);
    result(m, x, out)
}
impl Vm {
    fn primitive_result(&self, value: V) -> Result<bool, String> {
        if let Some(error) = &self.err {
            return Err(error.clone());
        }
        Ok(matches!(
            self.cell(value),
            None | Some(
                Cell::Str(_)
                    | Cell::Aot(
                        NativeCell::BigInt(_) | NativeCell::String(_) | NativeCell::Symbol(_)
                    )
            )
        ))
    }

    pub(crate) fn number_primitive(&mut self, value: V) -> Result<V, String> {
        if self.primitive_result(value)? {
            return Ok(value);
        }
        let method = self.get(value, SYMBOL_TO_PRIMITIVE);
        if !matches!(method, U | N) {
            if !self.callable(method) {
                return Err("Symbol.toPrimitive must be callable.".into());
            }
            let hint = self.string("number".into());
            let result = self.call(method, value, &[hint]);
            return self
                .primitive_result(result)?
                .then_some(result)
                .ok_or_else(|| "Symbol.toPrimitive must return a primitive.".into());
        }
        for key in ["valueOf", "toString"] {
            let method = self.get(value, key);
            if self.callable(method) {
                let result = self.call(method, value, &[]);
                if self.primitive_result(result)? {
                    return Ok(result);
                }
            }
        }
        Err("Cannot convert this object to a primitive.".into())
    }

    pub(in crate::engine) fn string_value(&mut self, v: V) -> V {
        if self.isstr(v) {
            return v;
        }
        if let Some(Cell::Aot(cell)) = self.cell(v) {
            return crate::aot::entry::coerce_string(self, cell.address())
                .unwrap_or_else(|e| self.fail(e));
        }
        if self.cell(v).and_then(Cell::object).is_some()
            && let Some(f) = self.prop_read(v, "toString")
            && self.callable(f)
        {
            let t = self.call(f, v, &[]);
            if self.isstr(t) {
                return t;
            }
        }
        self.string(self.text(v))
    }
    pub(crate) fn is_host_error(&self, value: V) -> bool {
        matches!(self.cell(value), Some(Cell::Obj(obj)) if obj.error)
    }

    pub(in crate::engine) fn error_object(&mut self, name: &str, msg: String) -> V {
        if (!self.native_cells.active.is_null() || !self.native_cells.owner.is_null())
            && let Ok(error) = crate::aot::entry::image_error(self, name, &msg)
        {
            return error;
        }
        self.host_error_object(name, msg)
    }

    fn host_error_object(&mut self, name: &str, msg: String) -> V {
        let proto = self.native(&format!("{name}.prototype"));
        let err = self.object(Some(proto));
        let n = self.string(name.to_owned());
        let s = self.string(msg);
        self.define_data(proto, "name", n, 2);
        if self.prop_read(proto, "toString").is_none() {
            let f = self.native("Error.prototype.toString");
            self.define_data(proto, "toString", f, 2);
        }
        if !self.text(s).is_empty() {
            self.define_data(err, "message", s, 2);
        }
        if let Some(o) = self.props_mut(err) {
            o.error = true;
        }
        err
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_string8(g: G, p: *const u8, n: usize, out: *mut u64) -> i32 {
    let m = vm(g);
    let s = m.string(String::from_utf8_lossy(slice(p, n)).into_owned());
    result(m, s, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_string16(g: G, p: *const u16, n: usize, out: *mut u64) -> i32 {
    let m = vm(g);
    let s = m.utf16_string(slice(p, n));
    result(m, s, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_string_latin1(g: G, p: *const u8, n: usize, out: *mut u64) -> i32 {
    let m = vm(g);
    let s = m.string(slice(p, n).iter().copied().map(char::from).collect());
    result(m, s, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_string_info(g: G, bits: u64, out: *mut ffi::RjsStr) -> i32 {
    let m = vm(g);
    let v = dec(bits);
    if !m.isstr(v) {
        return 2;
    }
    let s = m.string_units(v);
    *out = ffi::RjsStr {
        ptr: s.as_ptr().cast(),
        len: s.len() as u32,
        is8bit: 0,
    };
    0
}
impl Vm {
    pub(crate) fn utf16_string(&mut self, units: &[u16]) -> V {
        self.owned_utf16_string(units.into())
    }

    pub(super) fn owned_utf16_string(&mut self, units: Box<[u16]>) -> V {
        let s = self.string(String::from_utf16_lossy(&units));
        if s != U {
            self.gc.charge(units.len() * 2);
            self.bridge.strings.insert(s, units);
        }
        s
    }

    pub(crate) fn text_units(&self, v: V) -> Vec<u16> {
        self.bridge
            .strings
            .get(&v)
            .map_or_else(|| self.text(v).encode_utf16().collect(), |s| s.to_vec())
    }

    pub(super) fn string_units(&mut self, v: V) -> &[u16] {
        if !self.bridge.strings.contains_key(&v) {
            let units = self.text(v).encode_utf16().collect::<Vec<_>>();
            self.gc.charge(units.len() * 2);
            self.bridge.strings.insert(v, units.into_boxed_slice());
        }
        &self.bridge.strings[&v]
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_validate_utf8(p: *const u8, n: usize) -> bool {
    std::str::from_utf8(slice(p, n)).is_ok()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_utf16_length(p: *const u8, n: usize) -> usize {
    std::str::from_utf8(slice(p, n)).map_or(0, |s| s.encode_utf16().count())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_utf8_to_utf16(p: *const u8, n: usize, out: *mut u16) -> usize {
    let Ok(s) = std::str::from_utf8(slice(p, n)) else {
        return 0;
    };
    let mut count = 0;
    for u in s.encode_utf16() {
        *out.add(count) = u;
        count += 1
    }
    count
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_utf16_to_utf8(p: *const u16, n: usize, out: *mut u8) -> usize {
    let Ok(s) = String::from_utf16(slice(p, n)) else {
        return 0;
    };
    if !s.is_empty() {
        std::ptr::copy_nonoverlapping(s.as_ptr(), out, s.len())
    }
    s.len()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_throw(g: G, err: u64) {
    vm(g).raise(dec(err));
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_exception_pending(g: G, out: *mut u64) -> i32 {
    let m = vm(g);
    if m.failed() {
        let e = m.take_exception();
        if !out.is_null() {
            *out = enc(e)
        }
        1
    } else {
        0
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_error_create(g: G, k: u32, p: *const u16, n: usize, out: *mut u64) -> i32 {
    let m = vm(g);
    let name = match k {
        1 => "TypeError",
        2 => "RangeError",
        3 => "SyntaxError",
        _ => "Error",
    };
    // redjs builds DOMException from a bare Error, then sets its host prototype and private slots.
    let e = if k == 0 && p.is_null() && n == 0 {
        m.host_error_object(name, String::new())
    } else {
        m.error_object(name, String::from_utf16_lossy(slice(p, n)))
    };
    result(m, e, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn rjs_error_info(g: G, e: u64, msg: *mut u64, stack: *mut u64) -> i32 {
    let m = vm(g);
    let v = dec(e);
    let s = m.prop_read(v, "message").unwrap_or(v);
    if !msg.is_null() {
        *msg = enc(m.string_value(s))
    }
    if !stack.is_null() {
        *stack = enc(m.prop_read(v, "stack").unwrap_or(U))
    }
    0
}
