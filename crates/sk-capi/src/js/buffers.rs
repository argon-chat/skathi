use super::{op, page, Context, Report, Request, Scope, Slice, Value};
use redjs::{api::TaKind, capi, glue};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

static ALLOCATIONS: AtomicU32 = AtomicU32::new(0);

pub(super) fn count() -> u32 {
    ALLOCATIONS.load(Ordering::Acquire)
}

unsafe extern "C" fn free(data: *mut c_void, allocation: *mut c_void) {
    // SAFETY: the ArrayBuffer owns this exact boxed slice and invokes its deallocator once.
    unsafe {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(
            data.cast::<u8>(),
            allocation as usize,
        )))
    };
    ALLOCATIONS.fetch_sub(1, Ordering::Release);
}

pub(super) struct WeakBuffer {
    group: *mut c_void,
    weak: *mut c_void,
}

impl WeakBuffer {
    fn value(&self) -> Option<Value> {
        // SAFETY: the page owns the weak handle and accesses it only on the VM thread.
        let ptr = unsafe { capi::JSWeakGetObject(self.weak) };
        (!ptr.is_null()).then_some(Value(ptr as u64))
    }

    pub(super) fn detach(self, cx: &Context) {
        if let Some(value) = self.value() {
            let _ = cx.arraybuffer_detach(value);
        }
    }
}

impl Drop for WeakBuffer {
    fn drop(&mut self) {
        // SAFETY: release once in the group that allocated this handle.
        unsafe { capi::JSWeakRelease(self.group, self.weak) }
    }
}

fn checked_length(size: u64, detached: bool, shared: bool) -> Result<usize, &'static str> {
    if detached {
        return Err("The backing buffer has been detached");
    }
    if shared {
        return Err("Copy shared storage into a private view before accessing it");
    }
    if size > i32::MAX as u64 {
        return Err("The buffer cannot be represented by a managed span");
    }
    Ok(size as usize)
}

pub(super) fn operation(s: &Scope<'_>, req: &mut Request) -> Result<Report, Report> {
    let cx = s.cx;
    match req.op {
        op::COPY => {
            // SAFETY: the caller lends these input bytes until return.
            let bytes = unsafe { req.data.bytes() }?;
            let value = s.checked(cx.typedarray(TaKind::U8, bytes.len()))?;
            req.x = s.keep(value);
            let info = s.checked(cx.typedarray_info(value))?;
            if !bytes.is_empty() {
                // SAFETY: this fresh Uint8Array spans exactly bytes.len() bytes, with no aliases.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), info.data.cast(), bytes.len())
                };
            }
        }
        op::EXTERNAL => {
            let length = req.kind as usize;
            if length > i32::MAX as usize {
                return Err("The requested buffer exceeds the managed span limit".into());
            }
            let size = length.max(1);
            let data = Box::into_raw(vec![0u8; size].into_boxed_slice()).cast::<c_void>();
            ALLOCATIONS.fetch_add(1, Ordering::Release);
            // SAFETY: JSC takes the allocation and calls free on failure, detach or collection.
            let value = s.checked(unsafe {
                cx.arraybuffer_external(data, length, Some(free), size as *mut c_void)
            })?;
            req.x = s.keep(value);
            // SAFETY: the scope protects value while its weak handle is installed.
            let handle = unsafe {
                let group = capi::JSContextGetGroup(cx.raw());
                WeakBuffer {
                    group,
                    weak: capi::JSWeakCreate(group, value.0 as _),
                }
            };
            page(|p| {
                if p.buffers.len() >= 32 && p.buffers.len() == p.buffers.capacity() {
                    p.buffers.retain(|b| b.value().is_some());
                }
                p.buffers.push(handle);
            });
        }
        op::VIEW => {
            let value = s.get(req.x)?;
            let mut info = glue::RjsBrandInfo::default();
            // SAFETY: the live local roots the view. Read full-width offsets before using the 32-bit view API.
            let brand = unsafe { glue::rjs_brand(cx.raw(), value.0, &mut info) };
            let (ptr, length) = if brand == glue::brand::VIEW {
                let width = match info.ta_kind {
                    1..=3 | 12 => 1,
                    4 | 5 | 13 => 2,
                    6..=8 => 4,
                    9..=11 => 8,
                    _ => return Err("Unsupported typed-array view".into()),
                };
                let mut size = info.length.saturating_mul(width);
                if info.flags & glue::brand::F_RESIZABLE != 0 {
                    let mut backing = 0;
                    // SAFETY: this is a branded view and its buffer stays reachable through it.
                    if unsafe { glue::rjs_view_buffer(cx.raw(), value.0, &mut backing) } != 0 {
                        return Err("Cannot inspect the backing store".into());
                    }
                    let buffer = s.checked(cx.arraybuffer_info(Value(backing)))?;
                    if info.flags & glue::brand::F_LENGTH_TRACKING != 0 {
                        size = buffer.byte_length.saturating_sub(info.byte_offset) / width * width;
                    }
                    if info.byte_offset > buffer.byte_length {
                        info.byte_offset = 0;
                    }
                }
                let view = s.checked(cx.typedarray_info(value))?;
                let length = checked_length(size, view.detached != 0, view.shared != 0)?;
                if length != view.byte_length as usize {
                    return Err("The requested view is outside its backing buffer".into());
                }
                req.kind = view.kind;
                req.reference = info.byte_offset;
                (view.data, length)
            } else {
                let info = s.checked(cx.arraybuffer_info(value))?;
                req.kind = 0;
                req.reference = 0;
                (
                    info.data,
                    checked_length(info.byte_length, info.detached != 0, info.shared != 0)?,
                )
            };
            if ptr.is_null() && length != 0 {
                return Err("The buffer cannot be represented by a managed span".into());
            }
            req.data = Slice {
                data: ptr.cast(),
                len: length,
            };
        }
        _ => s.checked(cx.arraybuffer_detach(s.get(req.x)?))?,
    }
    Ok(Report::ok())
}

#[test]
fn view_lengths_are_validated_before_narrowing() {
    assert_eq!(checked_length(0, false, false), Ok(0));
    assert!(checked_length(0, true, false).is_err());
    assert!(checked_length(0, false, true).is_err());
    assert!(checked_length(1u64 << 32, false, false).is_err());
}
