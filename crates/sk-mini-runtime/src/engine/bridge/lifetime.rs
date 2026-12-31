use super::*;
use redjs::capi::{JSObjectRef, JSValueRef};
use std::collections::{hash_map, VecDeque};
use std::ptr::null_mut;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, Weak,
};
use std::time::Duration;

// The owner pins a live cell before handing work off. Completion or cancellation
// releases that pin once, on any thread. Shutdown drops the whole count table.
type Pins = HashMap<u64, usize>;
static PINS: Mutex<Vec<ContextSlot>> = Mutex::new(Vec::new());

struct ContextSlot {
    key: usize,
    pins: Option<Pins>,
}

// The handle space is reusable. The opaque context key includes a generation
// so that late releases cannot reach the next occupant of the same slot.
fn attach_pins() -> Result<G, String> {
    let mut slots = PINS.lock().unwrap();
    let index = slots
        .iter()
        .position(|s| s.pins.is_none())
        .unwrap_or(slots.len());
    if index == CONTEXT_SLOTS {
        return Err(
            "Too many active Mini contexts. Close an unused VM before creating another.".into(),
        );
    }
    if index == slots.len() {
        slots.push(ContextSlot {
            key: index,
            pins: None,
        });
    }
    let slot = &mut slots[index];
    slot.key = slot
        .key
        .checked_add(CONTEXT_SLOTS)
        .ok_or("Mini context IDs exhausted")?;
    slot.pins = Some(Pins::new());
    Ok(std::ptr::without_provenance_mut(slot.key))
}

fn pins_for(slots: &mut [ContextSlot], g: G) -> Option<&mut Pins> {
    let slot = slots.get_mut(g as usize % CONTEXT_SLOTS)?;
    if slot.key != g as usize {
        return None;
    }
    slot.pins.as_mut()
}

pub(super) fn detach_pins(g: G) {
    let mut slots = PINS.lock().unwrap();
    let slot = &mut slots[g as usize % CONTEXT_SLOTS];
    assert_eq!(slot.key, g as usize);
    slot.pins = None;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSValueProtect(g: G, value: JSValueRef) {
    let v = dec(value as u64);
    if current(g)
        && unsafe { vm(g) }.cell(v).is_some()
        && let Some(pins) = pins_for(&mut PINS.lock().unwrap(), g)
    {
        *pins.entry(value as u64).or_default() += 1;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSValueUnprotect(g: G, value: JSValueRef) {
    let v = value as u64;
    if let Some(pins) = pins_for(&mut PINS.lock().unwrap(), g)
        && let Some(n) = pins.get_mut(&v)
    {
        *n -= 1;
        if *n == 0 {
            pins.remove(&v);
        }
    }
}

type Finalizer = unsafe extern "C" fn(usize);
type DestroyMap = unsafe extern "C" fn(G, G);

struct WeakMap {
    values: HashMap<usize, V>,
    data: G,
    destroyed: DestroyMap,
}

#[derive(Default)]
pub(super) struct WeakCallbacks {
    collected: VecDeque<(usize, Finalizer)>,
    destroyed: hash_map::IntoIter<usize, Box<WeakMap>>,
}

impl WeakCallbacks {
    pub(super) fn is_empty(&self) -> bool {
        self.collected.is_empty() && self.destroyed.len() == 0
    }

    pub(super) fn run_one(&mut self) -> bool {
        if let Some((index, done)) = self.collected.pop_front() {
            // SAFETY: detach removes the trampoline registration exactly once.
            unsafe { done(index) }
        } else if let Some((ptr, map)) = self.destroyed.next() {
            // SAFETY: the box keeps the map and its callback data live through the call.
            unsafe { (map.destroyed)(ptr as G, map.data) }
        } else {
            return false;
        }
        true
    }
}

#[derive(Default)]
pub(super) struct WeakState {
    maps: HashMap<usize, Box<WeakMap>>,
    weak: Vec<Weak<AtomicU64>>,
    finalizers: Vec<(V, usize, Finalizer)>,
    requested: bool,
    full_requested: bool,
    extra: u64,
    stats: ffi::RjsGcStats,
    observing: bool,
}

impl WeakState {
    pub(super) fn attach(&mut self) -> Result<G, String> {
        self.observing = true;
        self.stats.ram_size = physical_memory();
        attach_pins()
    }

    fn expire(&mut self, alive: impl Fn(V) -> bool, pending: &mut WeakCallbacks) {
        self.weak.retain(|entry| {
            let Some(handle) = entry.upgrade() else {
                return false;
            };
            if alive(dec(handle.load(Ordering::Acquire))) {
                return true;
            }
            handle.store(0, Ordering::Release);
            false
        });
        self.finalizers.retain(|&(v, index, done)| {
            if alive(v) {
                return true;
            }
            pending.collected.push_back((index, done));
            false
        });
    }

    pub(super) fn sweep(&mut self, marked: &[bool], full: bool, pending: &mut WeakCallbacks) {
        self.expire(|v| live(v, marked), pending);
        for map in self.maps.values_mut() {
            map.values.retain(|_, v| live(*v, marked));
        }
        if full {
            self.full_requested = false;
        }
        self.requested = self.full_requested;
        self.extra = 0;
    }

    pub(super) fn clear(&mut self, pending: &mut WeakCallbacks) {
        self.expire(|_| false, pending);
        pending.destroyed = std::mem::take(&mut self.maps).into_iter();
    }
}

impl Vm {
    pub(in crate::engine) fn gc_requested(&self) -> bool {
        self.bridge.weak.requested
    }
    pub(in crate::engine) fn full_requested(&self) -> bool {
        self.bridge.weak.full_requested
    }
    pub(in crate::engine) fn record_gc(&mut self, full: bool, elapsed: Duration) {
        let w = &mut self.bridge.weak;
        if !w.observing {
            return;
        }
        let stats = &mut w.stats;
        stats.last_ms = elapsed.as_secs_f64() * 1000.;
        if full {
            stats.full_collections += 1;
            stats.full_ms += stats.last_ms;
        } else {
            stats.eden_collections += 1;
            stats.eden_ms += stats.last_ms;
        }
    }
    pub(in crate::engine) fn extend_gc_time(&mut self, elapsed: Duration) {
        let w = &mut self.bridge.weak;
        if w.observing {
            let ms = elapsed.as_secs_f64() * 1000.;
            w.stats.last_ms += ms;
            w.stats.full_ms += ms;
        }
    }
    pub(in crate::engine) fn trace_pins(&mut self, todo: &mut Vec<V>) {
        if let Some(pins) = pins_for(&mut PINS.lock().unwrap(), self.bridge.context) {
            todo.extend(pins.keys().copied().map(dec));
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_on_collect(g: G, object: u64, index: usize, done: Finalizer) {
    let m = unsafe { vm(g) };
    let target = dec(object);
    // A reentrant registration on a detached object must not follow its slot.
    let target = if m.cell(target).is_some() { target } else { U };
    m.bridge.weak.finalizers.push((target, index, done));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSContextGetGroup(g: G) -> G {
    g
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakCreate(group: G, object: JSObjectRef) -> G {
    let m = unsafe { vm(group) };
    let handle = Arc::new(AtomicU64::new(0));
    if m.cell(dec(object as u64)).is_some() {
        handle.store(object as u64, Ordering::Relaxed);
        m.bridge.weak.weak.push(Arc::downgrade(&handle));
    }
    Arc::into_raw(handle) as G
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakGetObject(weak: G) -> JSObjectRef {
    // SAFETY: JSWeakRelease ends the lifetime of this weak handle.
    unsafe { weak.cast::<AtomicU64>().as_ref() }
        .map_or(null_mut(), |h| h.load(Ordering::Acquire) as JSObjectRef)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakRelease(_group: G, weak: G) {
    if !weak.is_null() {
        // SAFETY: this releases the reference from JSWeakCreate.
        unsafe { Arc::decrement_strong_count(weak.cast::<AtomicU64>()) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakObjectMapCreate(g: G, data: G, destroyed: DestroyMap) -> G {
    let mut map = Box::new(WeakMap {
        values: Default::default(),
        data,
        destroyed,
    });
    let key = std::ptr::from_mut(&mut *map).cast::<c_void>();
    unsafe { vm(g) }.bridge.weak.maps.insert(key as usize, map);
    key
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_global_weak_object_map(g: G, data: G, destroyed: DestroyMap) -> G {
    unsafe { JSWeakObjectMapCreate(g, data, destroyed) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakObjectMapSet(g: G, map: G, key: G, object: JSObjectRef) {
    let m = unsafe { vm(g) };
    let v = dec(object as u64);
    let live = m.cell(v).is_some();
    if let Some(map) = m.bridge.weak.maps.get_mut(&(map as usize)) {
        if live {
            map.values.insert(key as usize, v);
        } else {
            map.values.remove(&(key as usize));
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakObjectMapGet(g: G, map: G, key: G) -> JSObjectRef {
    unsafe { vm(g) }
        .bridge
        .weak
        .maps
        .get(&(map as usize))
        .and_then(|map| map.values.get(&(key as usize)))
        .map_or(null_mut(), |&v| enc(v) as JSObjectRef)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSWeakObjectMapRemove(g: G, map: G, key: G) {
    if let Some(map) = unsafe { vm(g) }.bridge.weak.maps.get_mut(&(map as usize)) {
        map.values.remove(&(key as usize));
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_gc(g: G, mode: i32) {
    let m = unsafe { vm(g) };
    // The FFI caller can still hold unregistered handles until the next safepoint.
    m.bridge.weak.requested = true;
    m.gc.request_image_poll();
    m.bridge.weak.full_requested |= mode != 1;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_gc_timers_due_s(g: G) -> f64 {
    let m = unsafe { vm(g) };
    if m.bridge.weak.requested || m.gc_in_progress() {
        0.0
    } else {
        -1.0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_marked_by_last_collection(g: G, v: u64) -> i32 {
    i32::from(unsafe { vm(g) }.gc.was_marked(dec(v)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_report_extra_memory(g: G, bytes: u64) {
    let m = vm(g);
    m.gc.charge(bytes as usize);
    let weak = &mut m.bridge.weak;
    weak.extra = weak.extra.saturating_add(bytes);
}

fn usage(m: &Vm) -> ffi::RjsHeapUsage {
    let w = &m.bridge.weak;
    let count = (m.heap.len() - m.free.len() - m.gc.quarantined()) as u64;
    let cell = std::mem::size_of::<Option<Cell>>() as u64;
    let buffers = m.bridge.buffers.byte_usage();
    let extra = w.extra.saturating_add(buffers);
    ffi::RjsHeapUsage {
        size: (count * cell).saturating_add(extra),
        capacity: (m.heap.capacity() as u64 * cell).saturating_add(extra),
        extra_memory: extra,
        array_buffers: buffers,
        object_count: count,
        protected_object_count: pins_for(&mut PINS.lock().unwrap(), m.bridge.context)
            .map_or(0, |p| p.len() as u64),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_heap_stats(g: G, out: *mut ffi::RjsHeapStats) {
    if let Some(out) = unsafe { out.as_mut() } {
        let u = usage(unsafe { vm(g) });
        *out = ffi::RjsHeapStats {
            heap_size: u.size,
            heap_capacity: u.capacity,
            extra_memory: u.extra_memory,
            object_count: u.object_count,
            protected_object_count: u.protected_object_count,
            global_object_count: 1,
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_heap_usage(g: G, out: *mut ffi::RjsHeapUsage) {
    if let Some(out) = unsafe { out.as_mut() } {
        *out = usage(unsafe { vm(g) });
    }
}

#[cfg(target_os = "macos")]
fn physical_memory() -> u64 {
    let mut bytes = 0u64;
    let mut size = size_of_val(&bytes);
    // SAFETY: hw.memsize writes a 64-bit byte count to the supplied buffer.
    unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            std::ptr::from_mut(&mut bytes).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        );
    }
    bytes
}

#[cfg(target_os = "linux")]
fn physical_memory() -> u64 {
    // SAFETY: both sysconf keys return scalar limits without touching user memory.
    unsafe {
        let pages = libc::sysconf(libc::_SC_PHYS_PAGES).max(0) as u64;
        let size = libc::sysconf(libc::_SC_PAGESIZE).max(0) as u64;
        pages.saturating_mul(size)
    }
}

#[cfg(windows)]
fn physical_memory() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetPhysicallyInstalledSystemMemory(kib: *mut u64) -> i32;
    }
    let mut kib = 0;
    // SAFETY: Windows writes one u64 to our output parameter.
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 {
        kib.saturating_mul(1024)
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_gc_observe(g: G, on: i32) {
    unsafe { vm(g) }.bridge.weak.observing = on != 0;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rjs_gc_stats(g: G, out: *mut ffi::RjsGcStats) {
    if let Some(out) = unsafe { out.as_mut() } {
        *out = unsafe { vm(g) }.bridge.weak.stats;
    }
}
