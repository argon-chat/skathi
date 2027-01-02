#![allow(unsafe_op_in_unsafe_fn, non_snake_case)]
use super::{dec, enc, live, vm, Finalizers, G};
use crate::engine::{boolean, num, Cell, Vm, U, V};
use redjs::{
    capi::{self, JSTypedArrayBytesDeallocator, JSValueRef},
    glue::{brand, RjsAbInfo, RjsBrandInfo, RjsHeldBytes, RjsTaInfo, BAD_ARG, OK},
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::{
    cell::UnsafeCell,
    ptr::{self, null_mut},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
};

#[cfg(test)]
mod leases;

const MAX_BYTES: usize = 128 * 1024 * 1024;
const DATA_VIEW: u32 = 12;
const FLOAT16: u32 = 13;
const TYPES: [&str; 12] = [
    "",
    "Int8Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "Int16Array",
    "Uint16Array",
    "Int32Array",
    "Uint32Array",
    "Float32Array",
    "Float64Array",
    "BigInt64Array",
    "BigUint64Array",
];

fn kind(name: &str) -> Option<u32> {
    if name == "Float16Array" {
        return Some(FLOAT16);
    }
    TYPES
        .iter()
        .position(|&s| s == name)
        .filter(|&i| i != 0)
        .map(|i| i as u32)
}
fn type_name(k: u32) -> &'static str {
    if k == FLOAT16 {
        "Float16Array"
    } else {
        TYPES[k as usize]
    }
}
fn from_capi(id: u32) -> Option<u32> {
    (1..TYPES.len() as u32).find(|&k| capi::ta_kind_to_capi(k) == id)
}
fn width(k: u32) -> usize {
    match k {
        0..=3 | DATA_VIEW => 1,
        4 | 5 | FLOAT16 => 2,
        6..=8 => 4,
        9..=11 => 8,
        _ => unreachable!(),
    }
}

fn encode(k: u32, x: f64) -> u64 {
    match k {
        FLOAT16 => half::f16::from_f64(x).to_bits() as u64,
        9 => x.to_bits(),
        8 => (x as f32).to_bits() as u64,
        3 => x.clamp(0., 255.).round_ties_even() as u64,
        _ => (x.trunc() % 4294967296.) as i64 as u64,
    }
}
fn decode(k: u32, x: u64) -> V {
    num(match k {
        FLOAT16 => half::f16::from_bits(x as u16).to_f64(),
        1 => x as i8 as f64,
        2 | 3 => x as u8 as f64,
        4 => x as i16 as f64,
        5 => x as u16 as f64,
        6 => x as i32 as f64,
        7 => x as u32 as f64,
        8 => f32::from_bits(x as u32) as f64,
        9 => f64::from_bits(x),
        _ => unreachable!(),
    })
}

enum Storage {
    Local(Box<[UnsafeCell<u64>]>),
    External {
        ptr: G,
        release: JSTypedArrayBytesDeallocator,
        context: G,
    },
}
impl Drop for Storage {
    fn drop(&mut self) {
        if let Storage::External {
            ptr,
            release: Some(f),
            context,
        } = *self
        {
            // SAFETY: the owner gave up this allocation when it created the buffer.
            unsafe { f(ptr, context) }
        }
    }
}

/// A backing allocation retained until the last native owner releases it.
#[must_use]
pub struct BufferCharge {
    counter: Arc<AtomicU64>,
    bytes: usize,
}

impl BufferCharge {
    fn new(counter: &Arc<AtomicU64>, bytes: usize) -> Self {
        counter.fetch_add(bytes as u64, Relaxed);
        Self {
            counter: counter.clone(),
            bytes,
        }
    }
}

impl Drop for BufferCharge {
    fn drop(&mut self) {
        self.counter.fetch_sub(self.bytes as u64, Relaxed);
    }
}

pub(super) struct Bytes {
    storage: Storage,
    charge: Option<BufferCharge>,
    n: usize,
    max: Option<usize>,
    lease: bool,
}
impl Bytes {
    fn new(n: usize) -> Option<Self> {
        if n > MAX_BYTES {
            return None;
        }
        let mut words = Vec::new();
        let size = n.div_ceil(8).max(1);
        words.try_reserve_exact(size).ok()?;
        words.resize_with(size, || UnsafeCell::new(0));
        Some(Self {
            storage: Storage::Local(words.into_boxed_slice()),
            charge: None,
            n,
            max: None,
            lease: false,
        })
    }
    fn with_limit(n: usize, max: Option<usize>) -> Result<Self, String> {
        let capacity = max.unwrap_or(n);
        if n > capacity {
            return Err("ArrayBuffer length exceeds maxByteLength.".into());
        }
        let mut bytes = Self::new(capacity).ok_or("ArrayBuffer exceeds the mini memory limit.")?;
        bytes.n = n;
        bytes.max = max;
        Ok(bytes)
    }
    unsafe fn external(
        ptr: G,
        n: usize,
        release: JSTypedArrayBytesDeallocator,
        context: G,
        lease: bool,
    ) -> Option<Self> {
        let storage = Storage::External {
            ptr,
            release,
            context,
        };
        if ptr.is_null() || n > u32::MAX as usize {
            return None;
        }
        Some(Self {
            storage,
            charge: None,
            n,
            max: None,
            lease,
        })
    }
    fn capacity(&self) -> usize {
        match &self.storage {
            Storage::Local(words) => size_of_val(&**words),
            Storage::External { .. } => self.n,
        }
    }
    fn ptr(&self) -> *mut u8 {
        match &self.storage {
            Storage::Local(words) => words.as_ptr().cast_mut().cast(),
            Storage::External { ptr, .. } => ptr.cast(),
        }
    }
    fn read_word(&self, k: u32, offset: usize) -> u64 {
        let mut word = 0u64;
        assert!(offset + width(k) <= self.n);
        // SAFETY: views stay in bounds and the single VM thread serializes JS and native accesses.
        unsafe {
            ptr::copy_nonoverlapping(
                self.ptr().add(offset),
                (&mut word as *mut u64).cast(),
                width(k),
            );
        }
        word
    }
    fn read(&self, k: u32, offset: usize) -> V {
        decode(k, self.read_word(k, offset))
    }
    fn write(&self, k: u32, offset: usize, word: u64) {
        assert!(offset + width(k) <= self.n);
        // SAFETY: view bounds were checked. Local storage is interior mutable, external storage is borrowed exclusively.
        unsafe {
            ptr::copy_nonoverlapping(
                (&word as *const u64).cast(),
                self.ptr().add(offset),
                width(k),
            );
        }
    }
}

#[derive(Copy, Clone)]
struct View {
    ab: V,
    offset: usize,
    len: usize,
    k: u32,
    // Resizable buffers can bring a temporarily out-of-bounds view back into range.
    requested: Option<(usize, Option<usize>)>,
}

impl View {
    fn bounds(&self, n: usize) -> Option<(usize, usize)> {
        let Some((offset, length)) = self.requested else {
            return Some((self.offset, self.len));
        };
        let available = n.checked_sub(offset)? / width(self.k);
        let length = length.unwrap_or(available);
        (length <= available).then_some((offset, length))
    }
}

pub(crate) struct BufferUsage {
    pub(crate) local: u64,
    pub(crate) external: u64,
    pub(crate) leased: u64,
}

impl BufferUsage {
    pub(crate) fn total(&self) -> u64 {
        // A revocable lease borrows host memory outside the VM's heap limit.
        self.local + self.external
    }
}

#[derive(Default)]
pub(crate) struct Buffers {
    buffers: FxHashMap<V, Option<Rc<Bytes>>>,
    views: FxHashMap<V, View>,
    pinned: FxHashMap<V, Rc<Bytes>>,
    local: Arc<AtomicU64>,
    external: Arc<AtomicU64>,
    leased: Arc<AtomicU64>,
}
impl Buffers {
    pub(crate) fn typed_bytes(&self) -> usize {
        let mut seen = FxHashSet::default();
        self.views
            .values()
            .filter(|view| view.k != DATA_VIEW && seen.insert(view.ab))
            .map(|view| self.owner_bytes(view.ab))
            .sum()
    }

    pub(crate) fn owner_bytes(&self, v: V) -> usize {
        self.bytes(v)
            .filter(|b| !b.lease)
            .and_then(|b| b.charge.as_ref())
            .map_or(0, |charge| charge.bytes)
    }
    pub(crate) fn retained(&self) -> BufferUsage {
        BufferUsage {
            local: self.local.load(Relaxed),
            external: self.external.load(Relaxed),
            leased: self.leased.load(Relaxed),
        }
    }
    pub(crate) fn byte_usage(&self) -> u64 {
        self.retained().total()
    }
    pub(crate) fn trace(&self, v: V, roots: &mut Vec<V>) {
        if let Some(view) = self.views.get(&v) {
            roots.push(view.ab)
        }
    }
    pub(super) fn sweep(&mut self, marked: &[bool], pending: &mut Finalizers) {
        self.pinned.retain(|&v, _| live(v, marked));
        self.views.retain(|&v, _| live(v, marked));
        for (_, bytes) in self.buffers.extract_if(|&v, _| !live(v, marked)) {
            if let Some(b) = bytes
                && matches!(b.storage, Storage::External { .. })
            {
                pending.buffers.push(b);
            }
        }
    }
    fn bytes(&self, ab: V) -> Option<&Rc<Bytes>> {
        self.buffers.get(&ab)?.as_ref()
    }
}

impl Vm {
    pub(crate) fn aot_array_buffer(&mut self, n: usize, max: Option<usize>) -> Result<V, String> {
        self.attach_buffer(Bytes::with_limit(n, max)?)
            .ok_or_else(|| "Unable to allocate ArrayBuffer.".into())
    }

    pub(crate) fn aot_buffer_method(
        &mut self,
        method: &str,
        receiver: V,
        args: &[V],
    ) -> Result<V, String> {
        let value = self
            .buffer_builtin(method, receiver, args)
            .ok_or("Invalid buffer method or receiver.")?;
        if self.failed() {
            let error = self.take_exception();
            return Err(self.text(error));
        }
        Ok(value)
    }

    pub(crate) fn aot_buffer_length(&self, ab: V) -> Result<usize, String> {
        self.bridge
            .buffers
            .bytes(ab)
            .map(|b| b.n)
            .ok_or_else(|| "Expected an attached ArrayBuffer.".into())
    }

    pub(crate) fn aot_change_buffer(
        &mut self,
        ab: V,
        n: usize,
        transfer: bool,
        fixed: bool,
    ) -> Result<(V, Vec<V>), String> {
        let bufs = &self.bridge.buffers;
        let b = bufs.bytes(ab).ok_or("Expected an attached ArrayBuffer.")?;
        let mut affected = vec![ab];
        for (&v, view) in &bufs.views {
            if view.ab == ab {
                affected.push(v);
            }
        }
        let pins = affected
            .iter()
            .filter(|v| bufs.pinned.contains_key(v))
            .count();
        if b.lease || !matches!(b.storage, Storage::Local(_)) || Rc::strong_count(b) != 1 + pins {
            return Err("Cannot change a buffer owned or borrowed by the host.".into());
        }
        if transfer {
            let new = Bytes::with_limit(n, if fixed { None } else { b.max })?;
            // SAFETY: the two allocations are separate and have at least the copied length.
            unsafe { ptr::copy_nonoverlapping(b.ptr(), new.ptr(), b.n.min(n)) }
            let result = self
                .attach_buffer(new)
                .ok_or("Unable to transfer ArrayBuffer.")?;
            for v in &affected {
                self.bridge.buffers.pinned.remove(v);
            }
            self.remove_buffer(ab, false, true)
                .ok_or("Unable to detach ArrayBuffer.")?;
            return Ok((result, affected));
        }
        if n > b.max.ok_or("Cannot resize a fixed-length ArrayBuffer.")? {
            return Err("ArrayBuffer length exceeds maxByteLength.".into());
        }
        let bufs = &mut self.bridge.buffers;
        for v in &affected {
            bufs.pinned.remove(v);
        }
        let b = bufs
            .buffers
            .get_mut(&ab)
            .and_then(Option::as_mut)
            .and_then(Rc::get_mut)
            .ok_or("Unable to resize a borrowed ArrayBuffer.")?;
        if n < b.n {
            // SAFETY: the entire reserved capacity remains allocated across resizes.
            unsafe { ptr::write_bytes(b.ptr().add(n), 0, b.n - n) }
        }
        b.n = n;
        for v in &affected[1..] {
            let view = bufs.views.get_mut(v).unwrap();
            (view.offset, view.len) = view.bounds(n).unwrap_or_default();
        }
        Ok((U, affected))
    }

    pub(crate) fn aot_data_word(
        &mut self,
        receiver: V,
        offset: usize,
        little: bool,
        value: Option<u64>,
    ) -> Result<u64, String> {
        let &view = self
            .bridge
            .buffers
            .views
            .get(&receiver)
            .filter(|v| v.k == DATA_VIEW)
            .ok_or("Expected a DataView.")?;
        let bytes = self
            .bridge
            .buffers
            .bytes(view.ab)
            .ok_or("Detached DataView.")?;
        if offset.checked_add(8).is_none_or(|end| end > view.len) {
            return Err("DataView offset out of range.".into());
        }
        let start = view.offset + offset;
        let order = |word: u64| if little { word } else { word.swap_bytes() };
        if let Some(word) = value {
            bytes.write(9, start, order(word));
            Ok(0)
        } else {
            Ok(order(bytes.read_word(9, start)))
        }
    }

    pub(crate) fn pin_aot_typed(&mut self, v: V) -> Result<Option<RjsHeldBytes>, String> {
        let Some(ab) = self.buffer_owner(v) else {
            return Ok(None);
        };
        if let Some(b) = self.bridge.buffers.bytes(ab).cloned() {
            // Host detachment must not invalidate raw pointers published to native code.
            self.bridge.buffers.pinned.insert(v, b);
        }
        Ok(self.expose(v, false))
    }

    pub(crate) fn aot_view_bytes(&self, v: V) -> Option<&[u8]> {
        let buffers = &self.bridge.buffers;
        let view = buffers.views.get(&v);
        let bytes = buffers.bytes(view.map_or(v, |t| t.ab))?;
        let (offset, len) = if let Some(view) = view {
            let (offset, count) = view.bounds(bytes.n)?;
            (offset, count.checked_mul(width(view.k))?)
        } else {
            (0, bytes.n)
        };
        if offset.checked_add(len)? > bytes.n {
            return None;
        }
        // SAFETY: the owner retains the checked range while the AOT mutator is stopped.
        Some(unsafe { std::slice::from_raw_parts(bytes.ptr().add(offset), len) })
    }

    pub(crate) fn aot_view_kind(&self, v: V) -> Option<u32> {
        let view = self.bridge.buffers.views.get(&v)?;
        let b = self.bridge.buffers.bytes(view.ab)?;
        view.bounds(b.n)?;
        Some(view.k)
    }

    pub(crate) fn aot_view_mode(&self, v: V) -> u64 {
        let view = self.bridge.buffers.views[&v];
        let mode = if view.k == DATA_VIEW { 0x88 } else { 0x10 };
        match view.requested {
            Some((_, None)) => mode | 5,
            Some(_) => mode | 4,
            None => mode,
        }
    }

    pub(crate) fn bigint_view(&self, v: V) -> bool {
        self.bridge
            .buffers
            .views
            .get(&v)
            .is_some_and(|view| matches!(view.k, 10 | 11))
    }

    pub(crate) fn bigint_word(&self, v: V, index: usize) -> Option<(u32, u64)> {
        let (view, b) = self.typed_parts(v)?;
        (matches!(view.k, 10 | 11) && index < view.len)
            .then(|| (view.k, b.read_word(view.k, view.offset + index * 8)))
    }

    pub(crate) fn write_bigint(&mut self, v: V, index: usize, word: u64) {
        if let Some((view, b)) = self.typed_parts(v)
            && matches!(view.k, 10 | 11)
            && index < view.len
        {
            b.write(view.k, view.offset + index * 8, word);
        }
    }

    pub(crate) fn aot_typed_get(&self, v: V, index: usize) -> Option<u64> {
        self.typed_number(v, index).map(enc)
    }

    pub(crate) fn typed_len(&self, v: V) -> Option<usize> {
        self.typed_view(v).map(|view| view.len)
    }

    pub(crate) fn subarray_source(&self, v: V) -> Option<(u32, V, usize)> {
        let view = self.typed_view(v)?;
        let offset = view.requested.map_or(view.offset, |(offset, _)| offset);
        Some((view.k, view.ab, offset))
    }

    fn typed_view(&self, v: V) -> Option<View> {
        self.buffer_view(v).filter(|view| view.k != DATA_VIEW)
    }

    fn typed_number(&self, v: V, index: usize) -> Option<V> {
        let view = self.typed_view(v)?;
        let b = self.bridge.buffers.bytes(view.ab)?;
        (!matches!(view.k, 10 | 11) && index < view.len)
            .then(|| b.read(view.k, view.offset + index * width(view.k)))
    }

    pub(in crate::engine) fn typed_get(&mut self, v: V, index: usize) -> Option<V> {
        if let Some(value) = self.typed_number(v, index) {
            return Some(value);
        }
        let (kind, word) = self.bigint_word(v, index)?;
        Some(
            crate::aot::entry::bigint::from_word(self, kind, word)
                .and_then(|value| self.host_value(value.bits))
                .unwrap_or_else(|e| self.fail(e)),
        )
    }

    fn typed_word(&mut self, k: u32, value: V) -> Option<u64> {
        let word = if matches!(k, 10 | 11) {
            crate::aot::entry::coerce_bigint_word(self, value)
        } else if matches!(
            self.cell(value),
            Some(Cell::Aot(crate::aot::cell::NativeCell::BigInt(_)))
        ) {
            Err("Cannot convert a BigInt to a number.".into())
        } else {
            return Some(encode(k, self.number(value)));
        };
        match word {
            Ok(word) => Some(word),
            Err(message) => {
                if !self.failed() {
                    let error = self.error_object("TypeError", message);
                    self.raise(error);
                }
                None
            }
        }
    }

    pub(in crate::engine) fn typed_set(&mut self, v: V, index: usize, value: V) {
        let Some(k) = self.typed_view(v).map(|view| view.k) else {
            return;
        };
        if let Some(word) = self.typed_word(k, value)
            && let Some((view, b)) = self.typed_parts(v)
            && index < view.len
        {
            b.write(k, view.offset + index * width(k), word);
        }
    }

    pub(crate) fn aot_typed_new(&mut self, k: u32, args: &[V]) -> Result<V, String> {
        self.typed_new(k, args)
            .filter(|&v| v != U)
            .ok_or_else(|| "Invalid AOT typed array length or offset.".into())
    }

    pub(crate) fn is_data_view(&self, v: V) -> bool {
        self.bridge
            .buffers
            .views
            .get(&v)
            .is_some_and(|view| view.k == DATA_VIEW)
    }
    pub(crate) fn is_buffer(&self, v: V) -> bool {
        self.bridge.buffers.buffers.contains_key(&v)
    }
    fn attach_buffer(&mut self, mut b: Bytes) -> Option<V> {
        let capacity = b.capacity();
        let buffers = &self.bridge.buffers;
        let counter = match &b.storage {
            Storage::Local(_) => &buffers.local,
            Storage::External { .. } if b.lease => &buffers.leased,
            Storage::External { .. } => &buffers.external,
        };
        // A transfer keeps the sender's charge until another VM adopts the bytes.
        let fresh = b.charge.take().is_none() && !b.lease;
        b.charge = Some(BufferCharge::new(counter, capacity));
        let ab = self.attach_counted_buffer(b)?;
        if fresh {
            self.gc.charge(capacity);
        }
        Some(ab)
    }
    fn attach_counted_buffer(&mut self, mut b: Bytes) -> Option<V> {
        let ab = self.object(None);
        if ab == U {
            // Only leases leave the callback context with the caller on failure.
            if b.lease
                && let Storage::External { release, .. } = &mut b.storage
            {
                *release = None;
            }
            return None;
        }
        self.bridge.buffers.buffers.insert(ab, Some(Rc::new(b)));
        Some(ab)
    }
    fn attach_view(&mut self, ab: V, k: u32, offset: usize, length: Option<usize>) -> Option<V> {
        let b = self.bridge.buffers.bytes(ab)?;
        let w = width(k);
        let remain = b.n.checked_sub(offset)?;
        if !offset.is_multiple_of(w)
            || (length.is_none() && b.max.is_none() && !remain.is_multiple_of(w))
        {
            return None;
        }
        let len = length.unwrap_or(remain / w);
        if len > remain / w || !(b.ptr() as usize).is_multiple_of(w) {
            return None;
        }
        let requested = b.max.map(|_| (offset, length));
        let v = if k == DATA_VIEW {
            self.object(None)
        } else {
            if len > MAX_BYTES / w {
                return None;
            }
            self.alloc(Cell::Typed)
        };
        if v == U {
            return None;
        }
        self.bridge.buffers.views.insert(
            v,
            View {
                ab,
                k,
                offset,
                len,
                requested,
            },
        );
        Some(v)
    }
    fn buffer_view(&self, v: V) -> Option<View> {
        self.bridge.buffers.views.get(&v).copied()
    }
    fn buffer_owner(&self, v: V) -> Option<V> {
        if self.is_buffer(v) {
            Some(v)
        } else {
            self.buffer_view(v).map(|view| view.ab)
        }
    }
    fn transferable(&self, bytes: &Rc<Bytes>) -> bool {
        if bytes.lease {
            return false;
        }
        let count = Rc::strong_count(bytes);
        if count == 1 {
            return true;
        }
        // Only image pins can be revoked while the calling frame is suspended in redjs.
        let pins = self
            .bridge
            .buffers
            .pinned
            .values()
            .filter(|v| Rc::ptr_eq(v, bytes))
            .count();
        count == 1 + pins && !self.native_cells.active.is_null()
    }

    fn take_for_transfer(&mut self, ab: V, movable: bool) -> Option<Bytes> {
        let bytes = self.bridge.buffers.bytes(ab)?;
        if !self.transferable(bytes) || (movable && !matches!(bytes.storage, Storage::Local(_))) {
            return None;
        }
        let pinned = self
            .bridge
            .buffers
            .pinned
            .iter()
            .filter_map(|(&v, pin)| Rc::ptr_eq(pin, bytes).then_some(v))
            .collect::<Vec<_>>();
        for v in &pinned {
            self.bridge.buffers.pinned.remove(v);
        }
        let bytes = self.remove_buffer(ab, false, movable)?;
        if !pinned.is_empty() {
            // Invalidate every published pointer before another thread may adopt these bytes.
            crate::aot::entry::refresh_detached(self, pinned).expect("Invalid AOT buffer mirror");
        }
        Some(bytes)
    }

    fn remove_buffer(&mut self, ab: V, lease: bool, movable: bool) -> Option<Bytes> {
        let b = self.bridge.buffers.bytes(ab)?;
        if b.lease != lease
            || Rc::strong_count(b) != 1
            || (movable && !matches!(b.storage, Storage::Local(_)))
        {
            return None;
        }
        let b = self.bridge.buffers.buffers.get_mut(&ab)?.take()?;
        for view in self.bridge.buffers.views.values_mut() {
            if view.ab == ab {
                view.len = 0;
                view.offset = 0;
            }
        }
        Rc::try_unwrap(b).ok()
    }
    pub(crate) fn buffer_write(&mut self, v: V, i: usize, x: f64) {
        let Some(view) = self.typed_view(v) else {
            return;
        };
        if i < view.len
            && let Some(b) = self.bridge.buffers.bytes(view.ab)
        {
            b.write(view.k, view.offset + i * width(view.k), encode(view.k, x));
        }
    }
    fn typed_parts(&self, v: V) -> Option<(View, &Bytes)> {
        let view = self.typed_view(v)?;
        let bytes = self.bridge.buffers.bytes(view.ab)?;
        view.bounds(bytes.n)?;
        Some((view, bytes))
    }

    pub(crate) fn copy_typed(
        &mut self,
        target: V,
        offset: usize,
        source: V,
        start: usize,
        count: usize,
    ) -> Result<(), String> {
        self.copy_elements::<false>(target, offset, source, start, count)
    }

    pub(crate) fn slice_typed(
        &mut self,
        target: V,
        source: V,
        start: usize,
        count: usize,
    ) -> Result<(), String> {
        self.copy_elements::<true>(target, 0, source, start, count)
    }

    fn copy_elements<const FORWARD: bool>(
        &mut self,
        target: V,
        offset: usize,
        source: V,
        start: usize,
        count: usize,
    ) -> Result<(), String> {
        let invalid = "Typed array range is out of bounds.";
        let (src, from) = self.typed_parts(source).ok_or(invalid)?;
        let (dst, to) = self.typed_parts(target).ok_or(invalid)?;
        if start > src.len
            || count > src.len - start
            || offset > dst.len
            || count > dst.len - offset
        {
            return Err(invalid.into());
        }
        let (sw, dw) = (width(src.k), width(dst.k));
        let begin = src.offset + start * sw;
        let out = dst.offset + offset * dw;
        if matches!(src.k, 10 | 11) != matches!(dst.k, 10 | 11) {
            return Err("Cannot mix BigInt and number typed arrays.".into());
        }
        let source_addr = from.ptr().addr() + begin;
        let target_addr = to.ptr().addr() + out;
        let overlap =
            source_addr < target_addr + count * dw && target_addr < source_addr + count * sw;
        if FORWARD && overlap && src.k == dst.k {
            // A slice species can alias the source. Each byte observes previous writes.
            for i in 0..count * sw {
                to.write(2, out + i, from.read_word(2, begin + i));
            }
            return Ok(());
        }
        if src.k == dst.k || (matches!(src.k, 10 | 11) && !(FORWARD && overlap)) {
            // SAFETY: both ranges are in bounds. copy permits overlapping subarrays.
            unsafe { ptr::copy(from.ptr().add(begin), to.ptr().add(out), count * sw) }
            return Ok(());
        }
        let snapshot;
        let (from, begin) = if !FORWARD && overlap {
            snapshot = Bytes::new(count * sw).ok_or("Unable to copy the typed array.")?;
            // SAFETY: the snapshot is distinct and fits the checked range, even for aliased external buffers.
            unsafe { ptr::copy_nonoverlapping(from.ptr().add(begin), snapshot.ptr(), count * sw) }
            (&snapshot, 0)
        } else {
            (from, begin)
        };
        for i in 0..count {
            let word = if matches!(src.k, 10 | 11) {
                from.read_word(src.k, begin + i * sw)
            } else {
                encode(dst.k, f64::from_bits(from.read(src.k, begin + i * sw)))
            };
            to.write(dst.k, out + i * dw, word);
        }
        Ok(())
    }

    pub(crate) fn fill_typed(&mut self, v: V, start: usize, end: usize, x: f64) {
        if let Some(view) = self.typed_view(v) {
            self.fill_word(v, start, end, encode(view.k, x));
        }
    }

    fn fill_word(&mut self, v: V, start: usize, end: usize, word: u64) {
        let Some((view, b)) = self.typed_parts(v) else {
            return;
        };
        let end = end.min(view.len);
        if start >= end {
            return;
        }
        let w = width(view.k);
        if w == 1 || word == 0 {
            // SAFETY: the range is clipped to the attached view.
            unsafe {
                ptr::write_bytes(
                    b.ptr().add(view.offset + start * w),
                    word as u8,
                    (end - start) * w,
                )
            }
        } else {
            for i in start..end {
                b.write(view.k, view.offset + i * w, word);
            }
        }
    }

    pub(crate) fn buffer_brand(&mut self, v: V) -> Option<RjsBrandInfo> {
        let mut info = RjsBrandInfo::default();
        if self.is_buffer(v) {
            info.brand = brand::ARRAY_BUFFER;
            if let Some(b) = self.bridge.buffers.bytes(v) {
                info.data = b.ptr().cast();
                info.byte_length = b.n as u64;
                if !self.transferable(b) {
                    info.flags |= brand::F_NOT_DETACHABLE;
                } else if matches!(b.storage, Storage::Local(_)) {
                    info.flags |= brand::F_MOVABLE;
                }
            } else {
                info.flags |= brand::F_DETACHED;
            }
        } else {
            let view = self.buffer_view(v)?;
            info.brand = brand::VIEW;
            info.ta_kind = view.k;
            info.byte_offset = view.offset as u64;
            info.length = view.len as u64;
            info.byte_length = (view.len * width(view.k)) as u64;
            if self.bridge.buffers.bytes(view.ab).is_none() {
                info.flags |= brand::F_DETACHED
            }
        }
        Some(info)
    }
    pub(crate) fn buffer_get(&mut self, v: V, key: &str) -> Option<V> {
        if let Some(&view) = self
            .bridge
            .buffers
            .views
            .get(&v)
            .filter(|view| view.k == DATA_VIEW)
        {
            return match key {
                "buffer" => Some(view.ab),
                "constructor" => Some(self.native("DataView")),
                "byteLength" | "byteOffset" if self.bridge.buffers.bytes(view.ab).is_none() => {
                    Some(self.fail("Detached DataView"))
                }
                "byteLength" => Some(num(view.len as f64)),
                "byteOffset" => Some(num(view.offset as f64)),
                _ if data_view_method(key).is_some() => {
                    Some(self.native(&format!("DataView.prototype.{key}")))
                }
                _ => None,
            };
        }
        if self.is_buffer(v) {
            return match key {
                "byteLength" => Some(num(self.bridge.buffers.bytes(v).map_or(0, |b| b.n) as f64)),
                "maxByteLength" => Some(num(self
                    .bridge
                    .buffers
                    .bytes(v)
                    .map_or(0, |b| b.max.unwrap_or(b.n))
                    as f64)),
                "detached" => Some(boolean(self.bridge.buffers.bytes(v).is_none())),
                "resizable" => Some(boolean(
                    self.bridge
                        .buffers
                        .bytes(v)
                        .is_some_and(|b| b.max.is_some()),
                )),
                "slice" => Some(self.native("ArrayBuffer.prototype.slice")),
                "constructor" => Some(self.native("ArrayBuffer")),
                _ => None,
            };
        }
        let view = match self.cell(v)? {
            Cell::Typed => self.typed_view(v)?,
            Cell::Native(ty) if key == "BYTES_PER_ELEMENT" => {
                return Some(num(width(kind(ty)?) as f64));
            }
            _ => return None,
        };
        match key {
            "byteLength" => Some(num((view.len * width(view.k)) as f64)),
            "byteOffset" => Some(num(view.offset as f64)),
            "buffer" => Some(view.ab),
            "constructor" => Some(self.native(type_name(view.k))),
            "BYTES_PER_ELEMENT" => Some(num(width(view.k) as f64)),
            _ => None,
        }
    }
    fn to_index(&self, v: V) -> Option<usize> {
        let n = self.number(v).trunc();
        if n.is_nan() {
            Some(0)
        } else if n < 0. || n > u32::MAX as f64 {
            None
        } else {
            Some(n as usize)
        }
    }
    fn new_typed(&mut self, k: u32, len: usize) -> Option<V> {
        let ab = self.attach_buffer(Bytes::new(len.checked_mul(width(k))?)?)?;
        self.attach_view(ab, k, 0, Some(len))
    }

    fn typed_new(&mut self, k: u32, args: &[V]) -> Option<V> {
        let a = args.first().copied().unwrap_or(U);
        if self.is_buffer(a) {
            let offset = self.to_index(args.get(1).copied().unwrap_or(U))?;
            let n = match args.get(2).copied() {
                Some(x) if x != U => Some(self.to_index(x)?),
                _ => None,
            };
            return self.attach_view(a, k, offset, n);
        }
        if k == DATA_VIEW {
            return None;
        }
        if let Some(len) = self.typed_len(a) {
            let target = self.new_typed(k, len)?;
            self.copy_typed(target, 0, a, 0, len).ok()?;
            return Some(target);
        }
        if let Some(source) = self.items(a) {
            let len = source.len();
            let w = width(k);
            let b = Bytes::new(len.checked_mul(w)?)?;
            for i in 0..len {
                let v = self.items(a)?.get(i).copied().unwrap_or(U);
                b.write(k, i * w, self.typed_word(k, v)?);
            }
            let ab = self.attach_buffer(b)?;
            return self.attach_view(ab, k, 0, Some(len));
        }
        self.new_typed(k, self.to_index(a)?)
    }
    fn view_range(&self, len: usize, args: &[V]) -> (usize, usize) {
        let at = |i: usize, default: usize| match args.get(i).copied() {
            None | Some(U) => default,
            Some(x) => {
                let n = self.number(x) as isize;
                if n < 0 {
                    len.saturating_sub(n.unsigned_abs())
                } else {
                    len.min(n as usize)
                }
            }
        };
        let start = at(0, 0);
        (start, at(1, len).max(start))
    }
    pub(crate) fn buffer_builtin(&mut self, key: &str, receiver: V, args: &[V]) -> Option<V> {
        let a = args.first().copied().unwrap_or(U);
        if let Some(k) = kind(key) {
            return Some(
                self.typed_new(k, args)
                    .unwrap_or_else(|| self.fail("Invalid typed array range or length")),
            );
        }
        if key == "ArrayBuffer" {
            return Some(
                self.to_index(a)
                    .and_then(Bytes::new)
                    .and_then(|b| self.attach_buffer(b))
                    .unwrap_or_else(|| self.fail("Invalid ArrayBuffer length")),
            );
        }
        if key == "ArrayBuffer.isView" {
            return Some(boolean(self.buffer_view(a).is_some()));
        }
        if key == "DataView" {
            return Some(
                self.typed_new(DATA_VIEW, args)
                    .unwrap_or_else(|| self.fail("Invalid DataView range")),
            );
        }
        if let Some(name) = key.strip_prefix("DataView.prototype.") {
            let (write, k) = data_view_method(name)?;
            let Some(&view) = self
                .bridge
                .buffers
                .views
                .get(&receiver)
                .filter(|view| view.k == DATA_VIEW)
            else {
                return Some(self.fail("Expected a DataView"));
            };
            let Some(b) = self.bridge.buffers.bytes(view.ab) else {
                return Some(self.fail("Detached DataView"));
            };
            let w = width(k);
            let Some(pos) = self.to_index(a).filter(|&i| i + w <= view.len) else {
                return Some(self.fail("DataView offset out of range"));
            };
            let start = view.offset + pos;
            let little = args
                .get(if write { 2 } else { 1 })
                .is_some_and(|&v| self.truth(v));
            let order = |word: u64| {
                if little {
                    word
                } else {
                    word.swap_bytes() >> ((8 - w) * 8)
                }
            };
            if write {
                let word = encode(k, self.number(args.get(1).copied().unwrap_or(U)));
                b.write(k, start, order(word));
                return Some(U);
            }
            return Some(decode(k, order(b.read_word(k, start))));
        }
        if key == "ArrayBuffer.prototype.slice" {
            let Some(b) = self.bridge.buffers.bytes(receiver) else {
                return Some(self.fail("Detached ArrayBuffer"));
            };
            let (start, end) = self.view_range(b.n, args);
            let Some(copy) = Bytes::new(end - start) else {
                return Some(self.fail("ArrayBuffer slice too large"));
            };
            // SAFETY: the source is clipped to b.n and the new buffer is separate.
            unsafe { ptr::copy_nonoverlapping(b.ptr().add(start), copy.ptr(), end - start) }
            return Some(self.attach_buffer(copy).unwrap_or(U));
        }
        let method = key.strip_prefix("seq.")?;
        let view = self.typed_view(receiver)?;
        let Some(b) = self
            .bridge
            .buffers
            .bytes(view.ab)
            .filter(|b| view.bounds(b.n).is_some())
        else {
            return Some(self.fail("The typed array is detached or out of bounds."));
        };
        let (k, len) = (view.k, view.len);
        match method {
            "set" => {
                let Some(count) = self.sequence_len(a) else {
                    return Some(self.fail("Expected an array or typed array"));
                };
                let offset = self.to_index(args.get(1).copied().unwrap_or(U));
                let Some(offset) = offset.filter(|&o| o <= len && count <= len - o) else {
                    return Some(self.fail("Typed array write out of range"));
                };
                if self.items(a).is_some() {
                    for i in 0..count {
                        let x = self.sequence_item(a, i).unwrap_or(U);
                        self.typed_set(receiver, offset + i, x);
                        if self.failed() {
                            return Some(U);
                        }
                    }
                } else if let Err(e) = self.copy_typed(receiver, offset, a, 0, count) {
                    return Some(self.fail(e));
                }
                Some(U)
            }
            "fill" => {
                let Some(word) = self.typed_word(k, a) else {
                    return Some(U);
                };
                let (start, end) = self.view_range(len, args.get(1..).unwrap_or_default());
                self.fill_word(receiver, start, end, word);
                Some(receiver)
            }
            "reverse" => {
                for i in 0..len / 2 {
                    let left = view.offset + i * width(k);
                    let right = view.offset + (len - 1 - i) * width(k);
                    let word = b.read_word(k, left);
                    b.write(k, left, b.read_word(k, right));
                    b.write(k, right, word);
                }
                Some(receiver)
            }
            "slice" => {
                let (start, end) = self.view_range(len, args);
                let Some(result) = self.new_typed(k, end - start) else {
                    return Some(self.fail("Unable to allocate typed array slice."));
                };
                Some(
                    match self.copy_typed(result, 0, receiver, start, end - start) {
                        Ok(()) => result,
                        Err(e) => self.fail(e),
                    },
                )
            }
            "subarray" => {
                let (start, end) = self.view_range(len, args);
                let v = self.attach_view(
                    view.ab,
                    k,
                    view.offset + start * width(k),
                    if view.requested.is_some_and(|(_, len)| len.is_none())
                        && args.get(1).is_none_or(|&v| v == U)
                    {
                        None
                    } else {
                        Some(end - start)
                    },
                );
                Some(v.unwrap_or_else(|| self.fail("Invalid subarray")))
            }
            _ => None,
        }
    }

    fn expose(&mut self, v: V, hold: bool) -> Option<RjsHeldBytes> {
        let ab = self.buffer_owner(v)?;
        let view = self.bridge.buffers.views.get(&v);
        let mut info = RjsHeldBytes {
            view: u32::from(view.is_some()),
            kind: view.map_or(0, |t| t.k),
            ..Default::default()
        };
        if let Some(b) = self.bridge.buffers.bytes(ab) {
            let offset = view.map_or(0, |t| t.offset);
            let len = view.map_or(b.n, |t| t.len);
            info.byte_offset = offset as u64;
            info.length = len as u64;
            info.byte_length = (len * width(info.kind)) as u64;
            info.data = b.ptr().wrapping_add(offset).cast();
            if hold {
                info.token = Rc::into_raw(b.clone()).cast_mut().cast()
            }
        }
        Some(info)
    }
}

#[test]
fn bigint_sequences_preserve_words_in_generic_methods_and_promises() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    for (k, last) in [(10, "-1"), (11, "18446744073709551615")] {
        let view = m.aot_typed_new(k, &[num(2.)]).unwrap();
        m.write_bigint(view, 0, 7);
        m.write_bigint(view, 1, u64::MAX);
        let joined = m.sequence(view, "join", &[]);
        assert_eq!(m.text(joined), format!("7,{last}"));
        let first = m.sequence(view, "at", &[num(0.)]);
        assert_eq!(m.text(first), "7");
        assert!(!m.equal(first, num(7.)));
        let indexed = m.get(view, "0");
        assert!(m.equal(first, indexed));
        assert!(m.truth(first));
        let promise = m.promise_call("Promise.all", U, &[view], false);
        m.drain_jobs();
        let result = m.promise_state(promise).unwrap().unwrap();
        let items = m.items(result).unwrap();
        assert!(m.equal(items[0], first));
        assert_eq!(m.text(items[1]), last);
        m.write_bigint(view, 0, 0);
        let zero = m.get(view, "0");
        assert!(!m.truth(zero));
        assert!(!m.equal(zero, first));
        assert!(!m.failed());
    }
}

#[test]
fn bigint_view_writes_convert_before_storing_and_reject_numbers() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    for k in [10, 11] {
        let input = m.aot_typed_new(k, &[num(1.)]).unwrap();
        let word = (1 << 60) + 3;
        m.write_bigint(input, 0, word);
        let big = m.get(input, "0");
        let text = m.string("-1".into());
        let list = m.array(vec![big, text]);
        let ctor = m.get(m.global, type_name(k));
        let view = m.call(ctor, U, &[list]);
        assert_eq!(m.bigint_word(view, 0), Some((k, word)));
        assert_eq!(m.bigint_word(view, 1), Some((k, u64::MAX)));
        m.set(view, "1", big);
        assert_eq!(m.bigint_word(view, 1), Some((k, word)));
        m.buffer_builtin("seq.fill", view, &[text]);
        assert_eq!(m.bigint_word(view, 0), Some((k, u64::MAX)));
        m.buffer_builtin("seq.set", view, &[list]);
        assert_eq!(m.bigint_word(view, 0), Some((k, word)));
        let bad = m.array(vec![num(2.)]);
        let numeric = m.aot_typed_new(2, &[num(1.)]).unwrap();
        for op in ["index", "constructor", "seq.set", "seq.fill", "numeric"] {
            match op {
                "index" => {
                    m.set(view, "0", num(2.));
                }
                "constructor" => {
                    m.call(ctor, U, &[bad]);
                }
                "numeric" => {
                    m.set(numeric, "0", big);
                }
                "seq.set" => {
                    m.buffer_builtin(op, view, &[bad]);
                }
                _ => {
                    m.buffer_builtin(op, view, &[num(2.)]);
                }
            }
            assert!(m.failed(), "{op}");
            let error = m.take_exception();
            let name = m.get(error, "name");
            assert_eq!(m.text(name), "TypeError", "{op}");
            assert_eq!(m.bigint_word(view, 0), Some((k, word)));
        }
    }
}

#[test]
fn bigint_writes_use_number_hint_without_an_image() {
    use crate::engine::T;
    use redjs::webapi::util::{cf_arg, cf_this};

    #[skathi_macros::aot_fn]
    unsafe fn value_of(g: G, frame: G) -> u64 {
        // SAFETY: the receiver belongs to this synchronous host call.
        let (m, receiver) = unsafe { (vm(g), dec(cf_this(frame))) };
        enc(m.get(receiver, "result"))
    }

    #[skathi_macros::aot_fn]
    unsafe fn primitive(g: G, frame: G) -> u64 {
        // SAFETY: the conversion hook receives its hint and receiver in this frame.
        let (m, receiver, hint) = unsafe { (vm(g), dec(cf_this(frame)), dec(cf_arg(frame, 0))) };
        m.set(receiver, "hint", hint);
        enc(m.get(receiver, "exotic"))
    }

    #[skathi_macros::aot_fn]
    unsafe fn throw_receiver(g: G, frame: G) -> u64 {
        // SAFETY: the receiver is rooted by this host call.
        unsafe { vm(g).raise(dec(cf_this(frame))) };
        enc(T)
    }

    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let view = m.aot_typed_new(10, &[num(1.)]).unwrap();
    let object = m.object(None);
    let ordinary = m.alloc(Cell::host(value_of as *const () as usize, 0, U, 0));
    m.set(object, "valueOf", ordinary);
    m.set(object, "result", T);
    m.set(view, "0", object);
    assert_eq!(m.bigint_word(view, 0), Some((10, 1)));
    assert!(!m.failed());

    m.set(object, "result", object);
    let string = m.native("String");
    m.set(object, "toString", string);
    m.set(view, "0", object);
    assert_eq!(m.bigint_word(view, 0), Some((10, 0)));
    assert!(!m.failed());

    let symbol = m.get(m.global, "Symbol");
    let key = m.get(symbol, "toPrimitive");
    let hook = m.alloc(Cell::host(primitive as *const () as usize, 0, U, 1));
    m.set(object, &m.text(key), hook);
    let exact = m.string("9007199254740993".into());
    m.set(object, "exotic", exact);
    m.buffer_builtin("seq.fill", view, &[object]);
    let hint = m.get(object, "hint");
    assert_eq!(m.text(hint), "number");
    assert_eq!(m.bigint_word(view, 0), Some((10, 9007199254740993)));

    m.set(object, "exotic", object);
    m.set(view, "0", object);
    let error = m.take_exception();
    let name = m.get(error, "name");
    assert_eq!(m.text(name), "TypeError");
    assert_eq!(m.bigint_word(view, 0), Some((10, 9007199254740993)));

    let throwing = m.alloc(Cell::host(throw_receiver as *const () as usize, 0, U, 0));
    m.set(object, &m.text(key), throwing);
    m.set(view, "0", object);
    assert_eq!(m.take_exception(), object);
    assert_eq!(m.bigint_word(view, 0), Some((10, 9007199254740993)));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn bigint_host_writes_coerce_image_objects_and_propagate_exceptions() {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };
    let bytes = compile(
        r#"
        globalThis.good = { valueOf() { return 18446744073709551619n; } };
        globalThis.marker = new Error("marker");
        globalThis.bad = { valueOf() { throw globalThis.marker; } };
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut instance = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the owner stays pinned and retains the three globals during conversion.
    unsafe {
        let g = instance.context();
        instance.evaluate(1).unwrap();
        let [good, bad, marker] = ["good", "bad", "marker"].map(|name| {
            let value = instance.global(name).unwrap();
            vm(g).host_value(value.bits).unwrap()
        });
        let m = vm(g);
        let view = m.aot_typed_new(11, &[num(1.)]).unwrap();
        m.set(view, "0", good);
        assert_eq!(m.bigint_word(view, 0), Some((11, 3)));
        m.set(view, "0", bad);
        assert_eq!(m.take_exception(), marker);
        assert_eq!(m.bigint_word(view, 0), Some((11, 3)));
    }
}

#[test]
fn pinned_writes_are_visible_inside_the_next_host_callback() {
    #[skathi_macros::aot_fn]
    unsafe fn read(g: G, frame: G) -> u64 {
        // SAFETY: red_call supplies this VM's context and call frame.
        let (m, receiver) = unsafe { (vm(g), redjs::webapi::util::cf_this(frame)) };
        enc(m.get(dec(receiver), "0"))
    }
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let view = m.aot_typed_new(2, &[num(1.)]).unwrap();
    let held = m.pin_aot_typed(view).unwrap().unwrap();
    // SAFETY: the pinned one-byte view is live until this VM is dropped.
    unsafe { held.data.cast::<u8>().write(73) };
    assert_eq!(
        m.red_call(U, view, &[], U, read as *const () as usize),
        num(73.)
    );
}

#[test]
fn aliases_read_live_bytes_between_native_calls() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let bytes = m.aot_typed_new(2, &[num(12.)]).unwrap();
    let ab = m.get(bytes, "buffer");
    let words = m.aot_typed_new(5, &[ab, num(2.), num(3.)]).unwrap();
    let data = m.aot_typed_new(DATA_VIEW, &[ab, num(1.)]).unwrap();
    let held = m.pin_aot_typed(bytes).unwrap().unwrap();
    let iter = m.sequence_iterator(words, "values");
    // SAFETY: the pin covers all twelve bytes and no other thread can access them.
    unsafe { held.data.cast::<u8>().add(3).write(0x12) };
    assert_eq!(m.get(words, "0"), num(0x1200 as f64));
    assert_eq!(m.iterator_next(iter), Some(Some(num(0x1200 as f64))));
    m.aot_buffer_method(
        "DataView.prototype.setUint16",
        data,
        &[num(2.), num(0xabcd as f64)],
    )
    .unwrap();
    assert_eq!(
        m.sequence_snapshot(words).unwrap(),
        [num(0xab00 as f64), num(0xcd as f64), num(0.)]
    );
    m.set(words, "1", num(0x9876 as f64));
    assert_eq!(m.get(bytes, "4"), num(0x76 as f64));
    // SAFETY: the original pin is still live.
    assert_eq!(unsafe { held.data.cast::<u8>().add(5).read() }, 0x98);
}

#[test]
fn views_have_constant_heap_cost_and_keep_only_their_owner_alive() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let ab = m.aot_array_buffer(1024 * 1024, None).unwrap();
    let before = m.gc.allocated;
    let small = m.aot_typed_new(2, &[ab, num(0.), num(1.)]).unwrap();
    let small_cost = m.gc.allocated - before;
    let before = m.gc.allocated;
    let large = m.aot_typed_new(2, &[ab]).unwrap();
    assert_eq!(m.gc.allocated - before, small_cost);
    m.pin_aot_typed(small).unwrap().unwrap();
    m.pin_aot_typed(large).unwrap().unwrap();
    assert_eq!(m.bridge.buffers.typed_bytes(), 1024 * 1024);
    assert_eq!(m.bridge.buffers.byte_usage(), 1024 * 1024);
    m.buffer_write(small, 0, 187.);
    m.scoped_roots(&[large], |m| {
        m.collect(true);
        assert!(m.typed_len(small).is_none());
        assert!(!m.bridge.buffers.pinned.contains_key(&small));
        assert_eq!(m.get(large, "0"), num(187.));
        assert_eq!(m.get(large, "buffer"), ab);
        m.collect(false);
        assert_eq!(m.aot_buffer_length(ab), Ok(1024 * 1024));
    });
    m.collect(true);
    assert!(!m.is_buffer(ab));
    assert!(!m.bridge.buffers.pinned.contains_key(&large));
    assert_eq!(m.bridge.buffers.byte_usage(), 0);
}

#[test]
fn data_view_keeps_its_buffer_alive_through_minor_and_incremental_collections() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let ab = m.aot_array_buffer(8, None).unwrap();
    let view = m.aot_typed_new(DATA_VIEW, &[ab, num(2.)]).unwrap();
    m.scoped_roots(&[view], |m| {
        m.collect(false);
        assert_eq!(m.aot_buffer_length(ab), Ok(8));
        m.collect_incremental();
        assert_eq!(m.get(view, "buffer"), ab);
        assert_eq!(m.aot_view_bytes(view).unwrap().len(), 6);
    });
    m.collect(true);
    assert!(!m.is_buffer(ab));
}

#[test]
fn resizable_storage_counts_reserved_words_until_transfer_or_detachment() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let ab = m.aot_array_buffer(6, Some(69)).unwrap();
    let view = m.aot_typed_new(2, &[ab]).unwrap();
    m.aot_change_buffer(ab, 0, false, false).unwrap();
    m.scoped_roots(&[view], |m| {
        for full in [false, true] {
            m.collect(full);
            assert_eq!(m.bridge.buffers.retained().local, 72);
            assert_eq!(m.bridge.buffers.typed_bytes(), 72);
        }
    });
    let (other, _) = m.aot_change_buffer(ab, 9, true, true).unwrap();
    assert_eq!(m.bridge.buffers.typed_bytes(), 0);
    assert_eq!(m.bridge.buffers.byte_usage(), 16);
    // SAFETY: the transferred ArrayBuffer belongs to this context.
    assert_eq!(
        unsafe { rjs_arraybuffer_detach(m.red_ctx(), enc(other)) },
        OK
    );
    assert_eq!(m.bridge.buffers.byte_usage(), 0);
}

#[test]
fn transfers_retain_one_charge_until_adoption_or_cancellation() {
    use redjs::agent::BufferContents;

    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let g = m.red_ctx();
    const SIZE: usize = 32 * 1024;
    for i in 0..64 {
        let ab = m.aot_array_buffer(SIZE, None).unwrap();
        let view = m.aot_typed_new(2, &[ab]).unwrap();
        m.scoped_roots(&[view], |m| m.collect(false));
        // SAFETY: the view rooted its backing store through the minor collection.
        let contents = unsafe { BufferContents::take(g, enc(ab)) }.unwrap();
        m.scoped_roots(&[view], |m| m.collect(true));
        assert_eq!(m.bridge.buffers.typed_bytes(), 0);
        assert_eq!(m.bridge.buffers.byte_usage(), SIZE as u64);
        if i % 2 == 0 {
            // SAFETY: adoption consumes the only owner in the active context.
            let adopted = dec(unsafe { contents.adopt(g) });
            assert!(m.gc.allocated < SIZE);
            m.scoped_roots(&[adopted], |m| m.collect(false));
            assert_eq!(m.bridge.buffers.byte_usage(), SIZE as u64);
        } else {
            drop(contents);
        }
        m.collect(true);
        assert_eq!(m.bridge.buffers.byte_usage(), 0);
    }
}

#[test]
fn transfer_can_outlive_its_vm_and_change_owners_on_another_thread() {
    use redjs::agent::BufferContents;

    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let sender = m.bridge.buffers.local.clone();
    let ab = m.aot_array_buffer(1024, None).unwrap();
    // SAFETY: the buffer is attached and has no outstanding borrows.
    let contents = unsafe { BufferContents::take(m.red_ctx(), enc(ab)) }.unwrap();
    drop(m);
    assert_eq!(sender.load(Relaxed), 1024);
    let receiver = std::thread::spawn(move || {
        let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
        // SAFETY: the receiver is active on this thread and takes the sole token.
        let ab = dec(unsafe { contents.adopt(m.red_ctx()) });
        m.scoped_roots(&[ab], |m| m.collect(true));
        assert_eq!(sender.load(Relaxed), 0);
        assert_eq!(m.bridge.buffers.byte_usage(), 1024);
        m.bridge.buffers.local.clone()
    })
    .join()
    .unwrap();
    assert_eq!(receiver.load(Relaxed), 0);
}

#[test]
fn native_regions_share_one_charge_through_detach_reuse_and_last_release() {
    struct Chunk {
        data: [u8; 8192],
        _charge: BufferCharge,
    }

    unsafe extern "C" fn release(_: G, context: G) {
        // SAFETY: every region hands off one strong reference to its chunk.
        unsafe { Arc::decrement_strong_count(context.cast::<Chunk>()) }
    }

    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let g = m.red_ctx();
    let chunk = Arc::new(Chunk {
        data: [0; 8192],
        // SAFETY: the owner keeps the charge even while the chunk is idle.
        _charge: unsafe { retain_external(g, 8192) },
    });
    for _ in 0..32 {
        let before = m.gc.allocated;
        let [first, second] = [0, 4096].map(|start| {
            let context = Arc::into_raw(chunk.clone()).cast_mut().cast();
            let ptr = chunk.data[start..].as_ptr().cast_mut().cast();
            // SAFETY: these disjoint ranges remain live and are never written.
            unsafe { retained_array_buffer(g, ptr, 4096, release, context) }.unwrap()
        });
        assert!(m.gc.allocated - before < 4096);
        m.scoped_roots(&[dec(first), dec(second)], |m| m.collect(false));
        // SAFETY: the first range is still attached to this context.
        assert_eq!(unsafe { rjs_arraybuffer_detach(g, first) }, OK);
        assert_eq!(m.bridge.buffers.byte_usage(), 8192);
        m.collect(true);
        assert_eq!(Arc::strong_count(&chunk), 1);
        assert_eq!(m.bridge.buffers.byte_usage(), 8192);
    }
    std::thread::spawn(move || drop(chunk)).join().unwrap();
    assert_eq!(m.bridge.buffers.byte_usage(), 0);
}

#[test]
fn host_hold_keeps_external_bytes_alive_after_the_last_view_is_collected() {
    unsafe extern "C" fn release(_: G, context: G) {
        // SAFETY: the test keeps this counter alive until the VM and its hold are gone.
        unsafe { *context.cast::<usize>() += 1 };
    }

    let mut releases = 0usize;
    let mut storage = [0u32; 2];
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let g = m.red_ctx();
    // SAFETY: the external storage and release counter outlive the VM.
    let ab = unsafe {
        JSObjectMakeArrayBufferWithBytesNoCopy(
            g,
            storage.as_mut_ptr().cast(),
            size_of_val(&storage),
            Some(release),
            (&raw mut releases).cast(),
            null_mut(),
        )
    };
    let ab = dec(ab as u64);
    let view = m.aot_typed_new(7, &[ab, num(4.)]).unwrap();
    let pin = m.pin_aot_typed(view).unwrap().unwrap();
    let mut hold = RjsHeldBytes::default();
    // SAFETY: the live view is owned by this VM and hold is writable.
    assert_eq!(unsafe { rjs_bytes_hold(g, enc(view), &mut hold) }, OK);
    assert_eq!(hold.data, pin.data);
    m.buffer_write(view, 0, 42.);
    m.collect(true);
    assert!(!m.is_buffer(ab));
    assert_eq!(releases, 0);
    assert_eq!(m.bridge.buffers.retained().external, 8);
    // SAFETY: the hold retains the second word until unhold consumes the token.
    unsafe {
        assert_eq!(hold.data.cast::<u32>().read(), 42);
        rjs_arraybuffer_unhold(g, hold.token);
    }
    assert_eq!(releases, 1);
    assert_eq!(m.bridge.buffers.byte_usage(), 0);
    drop(m);
    assert_eq!(releases, 1);
}

#[test]
fn borrowed_lease_stays_visible_to_its_last_hold_outside_the_heap() {
    unsafe extern "C" fn release(_: G, _: G) {}
    let mut storage = [0u8; 4096];
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let g = m.red_ctx();
    let mut ab = 0;
    let mut token = null_mut();
    let before = m.gc.allocated;
    // SAFETY: storage outlives the VM and both the output locations are writable.
    unsafe {
        assert_eq!(
            rjs_arraybuffer_lease(
                g,
                storage.as_mut_ptr().cast(),
                storage.len() as u64,
                release,
                null_mut(),
                &mut ab,
            ),
            OK
        );
        rjs_arraybuffer_hold(g, ab, &mut token);
    }
    assert!(m.gc.allocated - before < storage.len());
    assert!(!token.is_null());
    for full in [false, true] {
        m.collect(full);
        assert_eq!(m.bridge.buffers.retained().leased, 4096);
        assert_eq!(m.bridge.buffers.byte_usage(), 0);
    }
    let counter = m.bridge.buffers.leased.clone();
    drop(m);
    assert_eq!(counter.load(Relaxed), 4096);
    // SAFETY: Mini's raw token owns one count independently of the context.
    unsafe { rjs_arraybuffer_unhold(null_mut(), token) };
    assert_eq!(counter.load(Relaxed), 0);
}

#[test]
fn typed_copies_preserve_source_bytes_across_overlap_and_conversion() {
    let mut m = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
    let ab = m.aot_array_buffer(16, None).unwrap();
    let bytes = m.aot_typed_new(2, &[ab, num(2.), num(4.)]).unwrap();
    let words = m.aot_typed_new(5, &[ab, num(2.), num(4.)]).unwrap();
    let input = m.array(vec![num(1.), num(2.), num(3.), num(4.)]);
    m.aot_buffer_method("seq.set", bytes, &[input]).unwrap();
    m.aot_buffer_method("seq.set", words, &[bytes]).unwrap();
    assert_eq!(m.sequence_snapshot(words), m.sequence_snapshot(input));
    m.copy_typed(words, 1, words, 0, 3).unwrap();
    assert_eq!(
        m.sequence_snapshot(words).unwrap(),
        [num(1.), num(1.), num(2.), num(3.)]
    );
    let bits = m.aot_typed_new(7, &[ab]).unwrap();
    let floats = m.aot_typed_new(8, &[ab, num(4.), num(2.)]).unwrap();
    let nan = 0x7fc0_1234 as f64;
    m.buffer_write(bits, 1, nan);
    let slice = m
        .aot_buffer_method("seq.slice", floats, &[num(0.), num(1.)])
        .unwrap();
    let copy = m.aot_typed_new(8, &[slice]).unwrap();
    m.aot_buffer_method("seq.reverse", floats, &[]).unwrap();
    assert_eq!(m.get(bits, "2"), num(nan));
    assert_eq!(m.aot_view_bytes(copy).unwrap(), &(nan as u32).to_le_bytes());
}

fn data_view_method(name: &str) -> Option<(bool, u32)> {
    let (write, ty) = if let Some(ty) = name.strip_prefix("get") {
        (false, ty)
    } else {
        (true, name.strip_prefix("set")?)
    };
    let k = match ty {
        "Int8" => 1,
        "Uint8" => 2,
        "Int16" => 4,
        "Uint16" => 5,
        "Int32" => 6,
        "Uint32" => 7,
        "Float32" => 8,
        "Float64" => 9,
        "Float16" => FLOAT16,
        _ => return None,
    };
    Some((write, k))
}

fn object(v: Option<V>) -> G {
    v.map_or(null_mut(), |v| enc(v) as G)
}

/// # Safety
/// `g` must be the current Mini context. Keep the charge with the allocation.
pub unsafe fn retain_external(g: G, capacity: usize) -> BufferCharge {
    let m = vm(g);
    m.gc.charge(capacity);
    BufferCharge::new(&m.bridge.buffers.external, capacity)
}

/// # Safety
/// `g` must be current and the charged range valid until `release`, called even on failure.
pub unsafe fn retained_array_buffer(
    g: G,
    ptr: G,
    len: usize,
    release: unsafe extern "C" fn(G, G),
    context: G,
) -> Option<u64> {
    let b = Bytes::external(ptr, len, Some(release), context, false)?;
    vm(g).attach_counted_buffer(b).map(enc)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectMakeTypedArray(
    g: G,
    ty: u32,
    len: usize,
    _exception: *mut JSValueRef,
) -> G {
    let Some(k) = from_capi(ty) else {
        return null_mut();
    };
    object(vm(g).new_typed(k, len))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectMakeTypedArrayWithArrayBufferAndOffset(
    g: G,
    ty: u32,
    buffer: G,
    offset: usize,
    len: usize,
    _exception: *mut JSValueRef,
) -> G {
    object(from_capi(ty).and_then(|k| vm(g).attach_view(dec(buffer as u64), k, offset, Some(len))))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectMakeArrayBufferWithBytesNoCopy(
    g: G,
    ptr: G,
    len: usize,
    release: JSTypedArrayBytesDeallocator,
    context: G,
    _exception: *mut JSValueRef,
) -> G {
    object(Bytes::external(ptr, len, release, context, false).and_then(|b| vm(g).attach_buffer(b)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectMakeTypedArrayWithBytesNoCopy(
    g: G,
    ty: u32,
    ptr: G,
    len: usize,
    release: JSTypedArrayBytesDeallocator,
    context: G,
    _exception: *mut JSValueRef,
) -> G {
    let Some(b) = Bytes::external(ptr, len, release, context, false) else {
        return null_mut();
    };
    let Some(k) = from_capi(ty) else {
        return null_mut();
    };
    let m = vm(g);
    let Some(ab) = m.attach_buffer(b) else {
        return null_mut();
    };
    let result = m.attach_view(ab, k, 0, None);
    if result.is_none() {
        m.bridge.buffers.buffers.remove(&ab);
    }
    object(result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_view_buffer(g: G, v: u64, out: *mut u64) -> i32 {
    let Some(view) = vm(g).buffer_view(dec(v)) else {
        return BAD_ARG;
    };
    *out = enc(view.ab);
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_typedarray_info(g: G, v: u64, out: *mut RjsTaInfo) -> i32 {
    let Some(x) = vm(g).expose(dec(v), false).filter(|x| x.view != 0) else {
        return BAD_ARG;
    };
    *out = RjsTaInfo {
        kind: x.kind,
        length: x.length as u32,
        byte_length: x.byte_length as u32,
        byte_offset: x.byte_offset as u32,
        data: x.data,
        detached: u32::from(x.data.is_null()),
        shared: 0,
    };
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_info(g: G, v: u64, out: *mut RjsAbInfo) -> i32 {
    let Some(x) = vm(g).expose(dec(v), false).filter(|x| x.view == 0) else {
        return BAD_ARG;
    };
    *out = RjsAbInfo {
        data: x.data,
        byte_length: x.byte_length,
        detached: u32::from(x.data.is_null()),
        shared: 0,
    };
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_hold(g: G, v: u64, out: *mut G) {
    *out = vm(g).expose(dec(v), true).map_or(null_mut(), |x| x.token);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_bytes_hold(g: G, v: u64, out: *mut RjsHeldBytes) -> i32 {
    if let Some(x) = vm(g).expose(dec(v), true) {
        *out = x;
        OK
    } else {
        *out = RjsHeldBytes::default();
        BAD_ARG
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_unhold(_g: G, token: G) {
    if !token.is_null() {
        // SAFETY: one strong count was transferred to this token by expose.
        drop(Rc::from_raw(token.cast::<Bytes>()));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_detach(g: G, v: u64) -> i32 {
    if vm(g).take_for_transfer(dec(v), false).is_some() {
        OK
    } else {
        BAD_ARG
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_lease(
    g: G,
    ptr: G,
    len: u64,
    release: unsafe extern "C" fn(G, G),
    ctx: G,
    out: *mut u64,
) -> i32 {
    if ptr.is_null() || len > u32::MAX as u64 {
        return BAD_ARG;
    }
    let Some(b) = Bytes::external(ptr, len as usize, Some(release), ctx, true) else {
        return BAD_ARG;
    };
    let Some(ab) = vm(g).attach_buffer(b) else {
        return BAD_ARG;
    };
    *out = enc(ab);
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_revoke(g: G, v: u64) -> i32 {
    let m = vm(g);
    let ab = dec(v);
    if matches!(m.bridge.buffers.buffers.get(&ab), Some(None))
        || m.remove_buffer(ab, true, false).is_some()
    {
        OK
    } else {
        BAD_ARG
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_take(g: G, v: u64, data: *mut G, len: *mut u64) -> G {
    let Some(b) = vm(g).take_for_transfer(dec(v), true) else {
        return null_mut();
    };
    *data = b.ptr().cast();
    *len = b.n as u64;
    Box::into_raw(Box::new(b)).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_adopt(g: G, contents: G, out: *mut u64) -> i32 {
    if contents.is_null() {
        return BAD_ARG;
    }
    // SAFETY: take hands out one Box and the caller transfers it exactly once.
    let bytes = Box::from_raw(contents.cast::<Bytes>());
    let Some(ab) = vm(g).attach_buffer(*bytes) else {
        return BAD_ARG;
    };
    *out = enc(ab);
    OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_arraybuffer_contents_free(contents: G) {
    if !contents.is_null() {
        // SAFETY: as for adopt, the caller still owns this Box.
        drop(Box::from_raw(contents.cast::<Bytes>()));
    }
}
