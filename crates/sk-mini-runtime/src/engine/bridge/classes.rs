use super::*;
use redjs::capi::{
    JSClassDefinition, JSClassRef, JSObjectFinalizeCallback, JSObjectRef,
    JSPropertyNameAccumulatorRef, JSStringRef, JSValueRef,
};
use std::cell::RefCell;
use std::ffi::CStr;
use std::ptr::{null, null_mut};
use std::sync::Arc;

type Get = unsafe extern "C" fn(G, JSObjectRef, JSStringRef, *mut JSValueRef) -> JSValueRef;
type Set = unsafe extern "C" fn(G, JSObjectRef, JSStringRef, JSValueRef, *mut JSValueRef) -> bool;
type Delete = unsafe extern "C" fn(G, JSObjectRef, JSStringRef, *mut JSValueRef) -> bool;
type Names = unsafe extern "C" fn(G, JSObjectRef, JSPropertyNameAccumulatorRef);

struct Class {
    name: String,
    parent: Option<Arc<Class>>,
    finalize: JSObjectFinalizeCallback,
    get: Option<Get>,
    set: Option<Set>,
    delete: Option<Delete>,
    names: Option<Names>,
}

impl Class {
    fn chain(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self), |c| c.parent.as_deref())
    }
}

// JSObjectGetPrivate has no context argument. Each thread owns at most one live VM.
thread_local! {
    static PRIVATE: RefCell<HashMap<u64, G>> = RefCell::new(HashMap::new());
}

pub(super) struct Instance {
    class: Arc<Class>,
    handle: u64,
}

impl Instance {
    pub(super) fn index(&self) -> usize {
        idx(dec(self.handle)).unwrap()
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        for class in self.class.chain() {
            if let Some(finalize) = class.finalize {
                // SAFETY: the handle still owns its private data during finalization.
                unsafe { finalize(self.handle as JSObjectRef) }
            }
        }
        PRIVATE.with_borrow_mut(|map| map.remove(&self.handle));
    }
}

#[derive(Default)]
pub(in crate::engine) struct Classes {
    objects: HashMap<V, Instance>,
    #[cfg(all(test, feature = "gc-profile"))]
    pub(super) force_sparse: Option<bool>,
}

impl Classes {
    pub(in crate::engine) fn len(&self) -> usize {
        self.objects.len()
    }
    pub(super) fn sweep(
        &mut self,
        marked: &[bool],
        retired: Option<&[usize]>,
        pending: &mut Finalizers,
    ) {
        // Probing random keys is more expensive per slot than a linear scan.
        if let Some(slots) = retired.filter(|slots| {
            let sparse = slots.len() <= self.objects.len() / 32;
            #[cfg(all(test, feature = "gc-profile"))]
            let sparse = self.force_sparse.unwrap_or(sparse);
            sparse
        }) {
            pending.classes.extend(
                slots
                    .iter()
                    .filter_map(|&i| self.objects.remove(&(BASE + i as V))),
            );
        } else {
            pending.classes.extend(
                self.objects
                    .extract_if(|&v, _| !live(v, marked))
                    .map(|(_, instance)| instance),
            );
        }
        pending
            .classes
            .sort_unstable_by_key(|instance| instance.handle);
    }

    pub(in crate::engine) fn contains(&self, v: V) -> bool {
        self.objects.contains_key(&v)
    }

    pub(in crate::engine) fn name(&self, v: V) -> Option<&str> {
        self.objects.get(&v).map(|o| o.class.name.as_str())
    }

    fn hook<T>(&self, v: V, key: &str, which: impl Fn(&Class) -> Option<T>) -> Option<T> {
        if key.starts_with('\0') {
            return None;
        }
        self.objects.get(&v)?.class.chain().find_map(which)
    }
}

unsafe fn retain(class: JSClassRef) -> Option<Arc<Class>> {
    if class.is_null() {
        return None;
    }
    // SAFETY: every live JSClassRef came from Arc::into_raw in JSClassCreate.
    unsafe {
        Arc::increment_strong_count(class.cast::<Class>());
        Some(Arc::from_raw(class.cast::<Class>()))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSClassCreate(definition: *const JSClassDefinition) -> JSClassRef {
    // SAFETY: redjs supplies the C ABI hooks in JSClassDefinition, with names valid for this call.
    let class = unsafe {
        let Some(d) = definition.as_ref() else {
            return null_mut();
        };
        Class {
            name: if d.class_name.is_null() {
                "Object".to_owned()
            } else {
                CStr::from_ptr(d.class_name).to_string_lossy().into_owned()
            },
            parent: retain(d.parent_class),
            finalize: d.finalize,
            get: std::mem::transmute::<*const c_void, Option<Get>>(d.get_property),
            set: std::mem::transmute::<*const c_void, Option<Set>>(d.set_property),
            delete: std::mem::transmute::<*const c_void, Option<Delete>>(d.delete_property),
            names: std::mem::transmute::<*const c_void, Option<Names>>(d.get_property_names),
        }
    };
    Arc::into_raw(Arc::new(class)) as JSClassRef
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSClassRelease(class: JSClassRef) {
    if !class.is_null() {
        // SAFETY: release the caller's reference, leaving live instances and subclasses intact.
        unsafe { Arc::decrement_strong_count(class.cast::<Class>()) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectMake(ctx: G, class: JSClassRef, data: G) -> JSObjectRef {
    let m = unsafe { vm(ctx) };
    let v = m.object(None);
    let handle = enc(v);
    if let Some(class) = unsafe { retain(class) } {
        PRIVATE.with_borrow_mut(|map| map.insert(handle, data));
        let instance = Instance { class, handle };
        if v != U {
            m.bridge.classes.objects.insert(v, instance);
        }
    }
    if v == U {
        null_mut()
    } else {
        handle as JSObjectRef
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectGetPrivate(object: JSObjectRef) -> G {
    PRIVATE.with_borrow(|map| map.get(&(object as u64)).copied().unwrap_or(null_mut()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSObjectSetPrivate(object: JSObjectRef, data: G) -> bool {
    PRIVATE.with_borrow_mut(|map| {
        let Some(slot) = map.get_mut(&(object as u64)) else {
            return false;
        };
        *slot = data;
        true
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSValueIsObjectOfClass(ctx: G, v: JSValueRef, class: JSClassRef) -> bool {
    let m = unsafe { vm(ctx) };
    m.bridge
        .classes
        .objects
        .get(&dec(v as u64))
        .is_some_and(|o| {
            o.class
                .chain()
                .any(|c| std::ptr::eq(c, class.cast::<Class>()))
        })
}

impl Vm {
    pub(in crate::engine) fn named_get(&mut self, obj: V, key: &str) -> Option<V> {
        let get = self.bridge.classes.hook(obj, key, |c| c.get)?;
        let mut name: Vec<_> = key.encode_utf16().collect();
        let mut error = null();
        // SAFETY: the name and exception slot are borrowed only during this callback.
        let result = unsafe {
            get(
                self.red_ctx(),
                enc(obj) as JSObjectRef,
                std::ptr::from_mut(&mut name).cast(),
                &mut error,
            )
        };
        if !error.is_null() {
            return Some(self.raise(dec(error as u64)));
        }
        (!result.is_null()).then(|| dec(result as u64))
    }

    pub(in crate::engine) fn named_set(&mut self, obj: V, key: &str, value: V) -> bool {
        let Some(set) = self.bridge.classes.hook(obj, key, |c| c.set) else {
            return false;
        };
        let mut name: Vec<_> = key.encode_utf16().collect();
        let mut error = null();
        // SAFETY: the class owns the callback and the private data lives through this call.
        let handled = unsafe {
            set(
                self.red_ctx(),
                enc(obj) as JSObjectRef,
                std::ptr::from_mut(&mut name).cast(),
                enc(value) as JSValueRef,
                &mut error,
            )
        };
        if !error.is_null() {
            self.raise(dec(error as u64));
            return true;
        }
        handled
    }

    pub(in crate::engine) fn named_delete(&mut self, obj: V, key: &str) -> bool {
        let Some(delete) = self.bridge.classes.hook(obj, key, |c| c.delete) else {
            return false;
        };
        let mut name: Vec<_> = key.encode_utf16().collect();
        let mut error = null();
        // SAFETY: the name and exception slot are borrowed only during this callback.
        let handled = unsafe {
            delete(
                self.red_ctx(),
                enc(obj) as JSObjectRef,
                std::ptr::from_mut(&mut name).cast(),
                &mut error,
            )
        };
        if !error.is_null() {
            self.raise(dec(error as u64));
            return true;
        }
        handled
    }

    pub(in crate::engine) fn named_names(&mut self, obj: V) -> Vec<String> {
        let mut out = vec![];
        if let Some(names) = self.bridge.classes.hook(obj, "", |c| c.names) {
            // SAFETY: JSPropertyNameAccumulatorAddName accesses this local vector synchronously.
            unsafe {
                names(
                    self.red_ctx(),
                    enc(obj) as JSObjectRef,
                    std::ptr::from_mut(&mut out).cast(),
                )
            }
        }
        out
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSStringCreateWithCharacters(
    chars: *const u16,
    len: usize,
) -> JSStringRef {
    let units = if len == 0 {
        vec![]
    } else {
        // SAFETY: the C API provides len initialized UTF-16 code units.
        unsafe { std::slice::from_raw_parts(chars, len) }.to_owned()
    };
    Box::into_raw(Box::new(units)).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSStringRelease(string: JSStringRef) {
    if !string.is_null() {
        // SAFETY: only owned strings from JSStringCreateWithCharacters are released.
        unsafe { drop(Box::from_raw(string.cast::<Vec<u16>>())) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSStringGetLength(string: JSStringRef) -> usize {
    unsafe { string.cast::<Vec<u16>>().as_ref() }.map_or(0, Vec::len)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSStringGetCharactersPtr(string: JSStringRef) -> *const u16 {
    unsafe { string.cast::<Vec<u16>>().as_ref() }.map_or(null(), Vec::as_ptr)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JSPropertyNameAccumulatorAddName(
    accumulator: JSPropertyNameAccumulatorRef,
    name: JSStringRef,
) {
    // SAFETY: named_names passes a live Vec<String> and redjs owns the string for this call.
    unsafe {
        let names = &mut *accumulator.cast::<Vec<String>>();
        let key = String::from_utf16_lossy(&*name.cast::<Vec<u16>>());
        if !names.contains(&key) {
            names.push(key);
        }
    }
}
