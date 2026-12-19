//! What the std classes share: argument decoding that throws, bytes in and out, classes that stay
//! off the global object.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use sk_runtime::redjs::capi::JSClassRef;
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

pub(crate) mod failure;
pub(crate) mod tasks;
#[cfg(feature = "fs-policy")]
pub(crate) mod workers;

pub(super) const RANGE_ERROR: u32 = 2;
pub(super) const SYNTAX_ERROR: u32 = 3;

pub(super) const KIND_STRING: u32 = 5;
pub(super) const KIND_BIGINT: u32 = 7;
pub(super) const KIND_OBJECT: u32 = 8;
pub(super) const KIND_FUNCTION: u32 = 9;

pub(super) const TA_U32: u32 = 7;
pub(super) const TA_F64: u32 = 9;
pub(super) const TA_DATA_VIEW: u32 = 12;

/// The exception is already pending in the VM.
pub(super) struct Thrown;
pub(super) type Js<T> = Result<T, Thrown>;

/// A host function whose body is `Js<u64>`: an `Err` returns to the VM with its exception pending.
macro_rules! std_fn {
    ($vis:vis fn $name:ident($g:ident, $args:ident) $body:block) => {
        sk_runtime::host_fn!($vis fn $name($g, $args) {
            #[allow(unused_unsafe)]
            let run = || -> $crate::stdlib::support::Js<u64> { unsafe { $body } };
            run().unwrap_or(sk_runtime::redjs::webapi::util::UNDEF)
        });
    };
}
pub(super) use std_fn;

pub(super) unsafe fn type_error<T>(g: *mut c_void, message: &str) -> Js<T> {
    unsafe {
        throw_type_error(g, message);
        Err(Thrown)
    }
}

pub(super) unsafe fn range_error<T>(g: *mut c_void, message: &str) -> Js<T> {
    unsafe {
        throw_error(g, RANGE_ERROR, message);
        Err(Thrown)
    }
}

pub(super) unsafe fn syntax_error<T>(g: *mut c_void, message: &str) -> Js<T> {
    unsafe {
        throw_error(g, SYNTAX_ERROR, message);
        Err(Thrown)
    }
}

pub(super) unsafe fn kind(g: *mut c_void, v: u64) -> u32 {
    unsafe { glue::rjs_kind(g, v) }
}

pub(super) unsafe fn number(g: *mut c_void, v: u64) -> Js<f64> {
    unsafe { to_number(g, v).map_err(|()| Thrown) }
}

/// A count, an offset or a size: an integer from 0 to 2^53.
pub(super) unsafe fn count(g: *mut c_void, v: u64, what: &str) -> Js<usize> {
    unsafe {
        let n = number(g, v)?;
        if n.fract() != 0.0 || !(0.0..=9_007_199_254_740_992.0).contains(&n) {
            return range_error(g, &format!("{what} must be a non-negative integer"));
        }
        Ok(n as usize)
    }
}

pub(super) unsafe fn string(g: *mut c_void, v: u64, what: &str) -> Js<String> {
    unsafe {
        if kind(g, v) != KIND_STRING {
            return type_error(g, &format!("{what} must be a string"));
        }
        match read_string(g, v) {
            Some(s) => Ok(s),
            None => Err(Thrown),
        }
    }
}

/// A member of an options bag; `undefined` when there is no bag.
pub(super) unsafe fn option(g: *mut c_void, bag: u64, name: &str) -> u64 {
    unsafe {
        if is_cell(bag) {
            get(g, bag, name)
        } else {
            UNDEF
        }
    }
}

/// [`option`], rethrowing what a getter on the bag throws.
pub(super) unsafe fn try_option(g: *mut c_void, bag: u64, name: &str) -> Js<u64> {
    unsafe {
        if is_cell(bag) {
            try_get(g, bag, name).map_err(|()| Thrown)
        } else {
            Ok(UNDEF)
        }
    }
}

/// One of `names` by its position, or `default` for `undefined`.
pub(super) unsafe fn choice(
    g: *mut c_void,
    v: u64,
    names: &[&str],
    default: usize,
    what: &str,
) -> Js<usize> {
    unsafe {
        if v == UNDEF {
            return Ok(default);
        }
        let given = if kind(g, v) == KIND_STRING {
            read_string(g, v)
        } else {
            None
        };
        match given.and_then(|s| names.iter().position(|n| *n == s)) {
            Some(i) => Ok(i),
            None => {
                let list = names
                    .iter()
                    .map(|n| format!("\"{n}\""))
                    .collect::<Vec<_>>()
                    .join(", ");
                type_error(g, &format!("{what} must be one of {list}"))
            }
        }
    }
}

/// A typed array, a DataView or an ArrayBuffer, whose buffer is held in place while this lives: a
/// detach, a transfer or a lease revoke meanwhile is refused or copies, so `data` stays valid across
/// calls into script. A typed array whose storage is the engine's has no buffer to hold; script
/// that reads its `buffer` moves it.
pub(super) struct View {
    pub data: *mut u8,
    pub len: usize,
    /// Elements, as the typed array counts them; bytes for an ArrayBuffer or a DataView.
    pub length: usize,
    pub kind: u32,
    pub byte_offset: usize,
    _held: Held<'static>,
}

impl View {
    pub fn element_size(&self) -> usize {
        if self.length == 0 {
            1
        } else {
            self.len / self.length
        }
    }

    pub fn bytes(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: the held buffer keeps `data..data+len` in place and alive (see `View`).
        unsafe { std::slice::from_raw_parts(self.data, self.len) }
    }

    /// # Safety
    /// Nothing else reads or writes the bytes while the result lives.
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn bytes_mut(&self) -> &mut [u8] {
        if self.len == 0 {
            return &mut [];
        }
        // SAFETY: as `bytes`; exclusive by the caller's contract.
        unsafe { std::slice::from_raw_parts_mut(self.data, self.len) }
    }
}

/// A typed array or a DataView; a detached one is empty.
pub(super) unsafe fn typed_view(g: *mut c_void, v: u64) -> Option<View> {
    unsafe { view_of(g, v, false) }
}

/// A typed array, a DataView or an ArrayBuffer.
pub(super) unsafe fn buffer_source(g: *mut c_void, v: u64) -> Option<View> {
    unsafe { view_of(g, v, true) }
}

unsafe fn view_of(g: *mut c_void, v: u64, buffers: bool) -> Option<View> {
    unsafe {
        let held = hold_bytes(g, v)?;
        if !held.view && !buffers {
            return None;
        }
        let live = !held.data.is_null();
        Some(View {
            data: held.data,
            len: if live { held.byte_length } else { 0 },
            length: if live { held.length } else { 0 },
            kind: held.kind,
            byte_offset: held.byte_offset,
            _held: held.held,
        })
    }
}

/// Bytes from [`bytes_arg`]: a held buffer source, or the memory of a `NativeBuffer`, which the
/// region keeps allocated whatever script frees.
pub(super) enum Bytes {
    View(View),
    Native(super::memory::Region),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Bytes::View(view) => view.bytes(),
            // SAFETY: the region is held for the borrow.
            Bytes::Native(region) => unsafe { region.bytes() },
        }
    }
}

/// A buffer source or a `NativeBuffer`; one freed throws `InvalidStateError`.
pub(super) unsafe fn bytes_arg(g: *mut c_void, v: u64, what: &str) -> Js<Bytes> {
    unsafe {
        if let Some(view) = buffer_source(g, v) {
            return Ok(Bytes::View(view));
        }
        match super::memory::region_of(g, v, &what)? {
            Some(region) => Ok(Bytes::Native(region)),
            None => type_error(
                g,
                &format!("{what} must be an ArrayBuffer, a typed array or a DataView"),
            ),
        }
    }
}

/// A new typed array of `kind` and its zeroed bytes, valid until script runs.
pub(super) unsafe fn typed_array<'a>(
    g: *mut c_void,
    kind: u32,
    len: usize,
) -> Js<(u64, &'a mut [u8])> {
    unsafe {
        let mut out = UNDEF;
        if sk_runtime::redjs::ffi::redjs_typedarray_create(g, kind, len, &mut out) != 0 {
            return range_error(g, "the array could not be allocated");
        }
        match typed_view(g, out) {
            // SAFETY: a new array nothing else has seen; the caller fills it before script runs.
            Some(view) if view.len > 0 => {
                Ok((out, std::slice::from_raw_parts_mut(view.data, view.len)))
            }
            Some(_) => Ok((out, &mut [])),
            None => Err(Thrown),
        }
    }
}

pub(super) unsafe fn construct(g: *mut c_void, class: u64, args: &[u64]) -> Js<u64> {
    unsafe {
        let global = glue::rjs_global(g);
        let list = new_array(g);
        for (i, arg) in args.iter().enumerate() {
            set_i(g, list, i as u32, *arg);
        }
        let reflect = get(g, get(g, global, "Reflect"), "construct");
        call(g, reflect, UNDEF, &[class, list]).map_err(|_| Thrown)
    }
}

pub(super) unsafe fn big_uint(g: *mut c_void, v: u64) -> Js<u64> {
    unsafe {
        let big = get(g, glue::rjs_global(g), "BigInt");
        call(g, big, UNDEF, &[js_string(g, &v.to_string())]).map_err(|_| Thrown)
    }
}

pub(super) unsafe fn big_int(g: *mut c_void, v: i64) -> Js<u64> {
    unsafe {
        let big = get(g, glue::rjs_global(g), "BigInt");
        call(g, big, UNDEF, &[js_string(g, &v.to_string())]).map_err(|_| Thrown)
    }
}

/// The low 64 bits of a bigint, or of an integer number.
pub(super) unsafe fn int64_bits(g: *mut c_void, v: u64, what: &str) -> Js<u64> {
    unsafe {
        if kind(g, v) == KIND_BIGINT {
            let big = get(g, glue::rjs_global(g), "BigInt");
            let wrapped =
                call(g, get(g, big, "asUintN"), big, &[enc_i32(64), v]).map_err(|_| Thrown)?;
            let hex = call(g, get(g, wrapped, "toString"), wrapped, &[enc_i32(16)])
                .map_err(|_| Thrown)?;
            let text = read_string(g, hex).unwrap_or_default();
            return Ok(u64::from_str_radix(&text, 16).unwrap_or(0));
        }
        let n = number(g, v)?;
        if n.fract() != 0.0 || n.abs() > 9_007_199_254_740_992.0 {
            return range_error(g, &format!("{what} must be an integer or a bigint"));
        }
        Ok(n as i64 as u64)
    }
}

thread_local! {
    static PROTOTYPES: RefCell<HashMap<(usize, &'static str), u64>> = RefCell::new(HashMap::new());
}

/// `define_class` without the global: a std class is reached by its module only.
pub(super) unsafe fn class(g: *mut c_void, spec: &ClassSpec<'static>) -> Class {
    unsafe {
        let class = define_class_unpublished(g, spec);
        PROTOTYPES.with(|p| p.borrow_mut().insert((g as usize, spec.name), class.proto));
        class
    }
}

pub(super) fn prototype(g: *mut c_void, name: &'static str) -> u64 {
    PROTOTYPES.with(|p| {
        p.borrow()
            .get(&(g as usize, name))
            .copied()
            .unwrap_or(UNDEF)
    })
}

thread_local! {
    static SLOTS: RefCell<HashMap<(usize, &'static str), usize>> = RefCell::new(HashMap::new());
}

/// Context `g` is going away while its thread goes on: a context made later at its address
/// starts with no classes or slots of its own.
pub(crate) fn forget_context(g: *mut c_void) {
    PROTOTYPES.with(|p| p.borrow_mut().retain(|(at, _), _| *at != g as usize));
    SLOTS.with(|s| s.borrow_mut().retain(|(at, _), _| *at != g as usize));
}

unsafe fn slot(g: *mut c_void, name: &'static str) -> *mut c_void {
    unsafe {
        SLOTS.with(|s| {
            *s.borrow_mut()
                .entry((g as usize, name))
                .or_insert_with(|| context_private_key(g, name) as usize)
        }) as *mut c_void
    }
}

/// A JS value an instance keeps alive, out of reach of the app's code.
pub(super) unsafe fn slot_set(g: *mut c_void, object: u64, name: &'static str, v: u64) {
    unsafe {
        glue::rjs_define(g, object, slot(g, name), v, 0);
    }
}

pub(super) unsafe fn slot_get(g: *mut c_void, object: u64, name: &'static str) -> u64 {
    unsafe { get_a(g, object, slot(g, name)) }
}

pub(super) unsafe fn static_fn(g: *mut c_void, object: u64, name: &str, arity: u32, f: HostFn) {
    unsafe {
        define(g, object, name, make_fn(g, name, arity, f), 2);
    }
}

/// Left out where the engine has no such symbol.
pub(super) unsafe fn symbol_method(
    g: *mut c_void,
    proto: u64,
    symbol: &str,
    name: &str,
    f: HostFn,
) {
    unsafe {
        let global = glue::rjs_global(g);
        let key = get(g, get(g, global, "Symbol"), symbol);
        if key == UNDEF {
            return;
        }
        let object = get(g, global, "Object");
        let desc = new_object(g, UNDEF);
        define(g, desc, "value", make_fn(g, name, 0, f), 0);
        define(g, desc, "writable", TRUE, 0);
        define(g, desc, "configurable", TRUE, 0);
        let _ = call(
            g,
            get(g, object, "defineProperty"),
            object,
            &[proto, key, desc],
        );
    }
}

/// A plain object of functions, as `Math` and `JSON` are.
pub(super) unsafe fn namespace(
    g: *mut c_void,
    tag: &str,
    functions: &[(&str, u32, HostFn)],
) -> u64 {
    unsafe {
        let object = new_object(g, UNDEF);
        to_string_tag(g, object, tag);
        for (name, arity, f) in functions {
            static_fn(g, object, name, *arity, *f);
        }
        object
    }
}

pub(super) fn host_class<T>(cell: &std::sync::OnceLock<usize>, name: &str) -> JSClassRef {
    *cell.get_or_init(|| unsafe { make_host_class::<T>(name) } as usize) as JSClassRef
}

/// A class whose instances carry `$ty`: its accessor, `$get`, and its maker, `$new`.
macro_rules! host_state {
    ($get:ident, $new:ident, $ty:ty, $cell:ident, $name:literal) => {
        static $cell: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

        unsafe fn $get<'a>(g: *mut c_void, this: u64) -> Js<&'a mut $ty> {
            unsafe {
                match host_data::<$ty>(g, host_class::<$ty>(&$cell, $name), this) {
                    Some(state) => Ok(state),
                    None => type_error(g, concat!("this is not a ", $name)),
                }
            }
        }

        unsafe fn $new(g: *mut c_void, state: $ty) -> u64 {
            unsafe {
                host_create(
                    g,
                    host_class::<$ty>(&$cell, $name),
                    prototype(g, $name),
                    state,
                )
            }
        }
    };
}
pub(super) use host_state;
