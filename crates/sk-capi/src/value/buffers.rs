use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::thread::{self, ThreadId};

use sk_app::embed::{__private::complete_task, NativeBuffer};

use crate::module::Outcome;
use crate::{boundary, Report, CLOSED};

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Owned,
    Call(ThreadId),
    Task(u64),
}

struct Entry {
    bytes: NativeBuffer,
    scope: Scope,
    locked: Option<ThreadId>,
    closed: bool,
}

struct Deferred {
    remaining: usize,
    result: Outcome,
}

struct Registry {
    next: u64,
    buffers: BTreeMap<u64, Entry>,
    tasks: BTreeMap<u64, Vec<u64>>,
    deferred: BTreeMap<u64, Deferred>,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    next: 1,
    buffers: BTreeMap::new(),
    tasks: BTreeMap::new(),
    deferred: BTreeMap::new(),
});

fn registry() -> MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

impl Registry {
    fn insert(&mut self, bytes: NativeBuffer, scope: Scope) -> u64 {
        let id = self.next;
        self.next = id.checked_add(1).expect("native buffer IDs exhausted");
        self.buffers.insert(
            id,
            Entry {
                bytes,
                scope,
                locked: None,
                closed: false,
            },
        );
        if let Scope::Task(task) = scope {
            self.tasks.entry(task).or_default().push(id);
        }
        id
    }

    fn expire(&mut self, id: u64) -> bool {
        if let Some(entry) = self.buffers.get_mut(&id) {
            if entry.locked.is_some() {
                entry.closed = true;
                return true;
            }
            self.buffers.remove(&id);
        }
        false
    }

    fn close_task(&mut self, task: u64) -> usize {
        self.tasks
            .remove(&task)
            .into_iter()
            .flatten()
            .filter(|&id| self.expire(id))
            .count()
    }
}

pub(super) fn lend(bytes: NativeBuffer, task: Option<u64>) -> u64 {
    let scope = task
        .map(Scope::Task)
        .unwrap_or_else(|| Scope::Call(thread::current().id()));
    registry().insert(bytes, scope)
}

pub(super) fn end_call(ids: &[u64]) {
    if !ids.is_empty() {
        let mut state = registry();
        for id in ids {
            // Call views never leave the invoking thread, even if a C caller forgot to unlock.
            state.buffers.remove(id);
        }
    }
}

pub(crate) fn revoke(task: u64) {
    let mut state = registry();
    state.close_task(task);
    state.deferred.remove(&task);
}

pub(crate) fn finish(task: u64, result: Outcome) -> bool {
    let mut state = registry();
    if state.deferred.contains_key(&task) {
        return false;
    }
    let remaining = state.close_task(task);
    if remaining != 0 {
        // Cancellation can race with a worker holding a span. Do not block the UI or
        // return these bytes to JS until the last worker has finished with them.
        state.deferred.insert(task, Deferred { remaining, result });
        return true;
    }
    drop(state);
    complete_task(task, result)
}

pub(super) fn take(id: u64) -> Result<NativeBuffer, &'static str> {
    let mut state = registry();
    let Some(entry) = state.buffers.get(&id).filter(|entry| !entry.closed) else {
        return Err("the native buffer was released or transferred");
    };
    if entry.scope != Scope::Owned {
        return Err("only a host-allocated buffer can be transferred");
    }
    if entry.locked.is_some() {
        return Err("unlock the native buffer before transferring it");
    }
    Ok(state.buffers.remove(&id).unwrap().bytes)
}

#[repr(C)]
struct Bytes {
    data: *mut u8,
    len: usize,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_buffer_alloc(len: usize, out: *mut u64) -> Report {
    boundary(|| {
        // SAFETY: the caller lends one writable ID slot.
        let out = unsafe { out.as_mut() }.ok_or("supply a buffer ID output")?;
        *out = 0;
        if len > i32::MAX as usize {
            return Err(Report::invalid(
                "use a native buffer of at most 2147483647 bytes",
            ));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(len)
            .map_err(|_| "cannot allocate the requested native buffer")?;
        bytes.resize(len, 0);
        *out = registry().insert(NativeBuffer::from(bytes), Scope::Owned);
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_buffer_lock(id: u64, out: *mut Bytes) -> Report {
    boundary(|| {
        // SAFETY: the caller lends a writable view slot.
        let out = unsafe { out.as_mut() }.ok_or("supply a buffer view output")?;
        *out = Bytes {
            data: std::ptr::null_mut(),
            len: 0,
        };
        let mut state = registry();
        let entry = state
            .buffers
            .get_mut(&id)
            .filter(|e| !e.closed)
            .ok_or_else(|| Report::new(CLOSED, 0, "the native buffer has expired".into()))?;
        let current = thread::current().id();
        if matches!(entry.scope, Scope::Call(owner) if owner != current) {
            return Err(Report::invalid(
                "use a borrowed buffer only on the callback thread",
            ));
        }
        if entry.locked.is_some() {
            return Err(Report::invalid("the native buffer is in use"));
        }
        entry.locked = Some(current);
        let len = entry.bytes.len();
        *out = Bytes {
            data: entry.bytes.as_mut_ptr(),
            len,
        };
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
extern "C" fn skathi_buffer_unlock(id: u64) {
    let mut state = registry();
    let Some(entry) = state.buffers.get_mut(&id) else {
        return;
    };
    if entry.locked != Some(thread::current().id()) {
        return;
    }
    entry.locked = None;
    if !entry.closed {
        return;
    }
    let scope = entry.scope;
    state.buffers.remove(&id);
    if let Scope::Task(task) = scope {
        if let Some(deferred) = state.deferred.get_mut(&task) {
            deferred.remaining -= 1;
            if deferred.remaining == 0 {
                let deferred = state.deferred.remove(&task).unwrap();
                // Keep duplicate completions out until the reserved result is queued.
                complete_task(task, deferred.result);
            }
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn skathi_buffer_release(id: u64) {
    let mut state = registry();
    if state
        .buffers
        .get(&id)
        .is_some_and(|e| e.scope == Scope::Owned)
    {
        state.expire(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{skathi_result_free, OK};

    fn lock(id: u64, expected: i32) -> Bytes {
        let mut bytes = Bytes {
            data: std::ptr::null_mut(),
            len: 0,
        };
        // SAFETY: the view is writable and the report is freed once.
        unsafe {
            let report = skathi_buffer_lock(id, &mut bytes);
            assert_eq!(report.status, expected);
            skathi_result_free(report);
        }
        bytes
    }

    #[test]
    fn a_transfer_moves_the_original_storage_once() {
        for size in [0, 1 << 20] {
            let mut id = 0;
            // SAFETY: a writable ID and a fresh report.
            unsafe {
                let report = skathi_buffer_alloc(size, &mut id);
                assert_eq!(report.status, OK);
                skathi_result_free(report);
            }
            let view = lock(id, OK);
            assert_eq!(view.len, size);
            assert!(take(id).is_err());
            skathi_buffer_unlock(id);
            let owned = take(id).unwrap();
            assert_eq!(view.data.cast_const(), owned.as_ptr());
            assert!(take(id).is_err());
            skathi_buffer_release(id);
            skathi_buffer_release(id);
            lock(id, CLOSED);
        }
    }

    #[test]
    fn sync_loans_are_exclusive_and_expire_on_return() {
        let id = lend(NativeBuffer::zeroed(64), None);
        std::thread::spawn(move || {
            lock(id, crate::INVALID_ARGUMENT);
        })
        .join()
        .unwrap();
        lock(id, OK);
        lock(id, crate::INVALID_ARGUMENT);
        skathi_buffer_unlock(id);
        assert!(take(id).is_err());
        end_call(&[id]);
        lock(id, CLOSED);
    }

    #[test]
    fn task_revoke_keeps_an_active_span_and_rejects_late_completion() {
        let task = u64::MAX;
        let id = lend(NativeBuffer::zeroed(64), Some(task));
        assert!(take(id).is_err());
        let view = lock(id, OK);
        assert!(finish(task, Ok(super::super::Dynamic::Null)));
        assert!(!finish(task, Ok(super::super::Dynamic::Null)));
        revoke(task);
        lock(id, CLOSED);
        // SAFETY: revocation defers release until this lock is returned.
        unsafe { *view.data = 13 };
        skathi_buffer_unlock(id);
        assert!(!registry().buffers.contains_key(&id));
        assert!(!finish(task, Ok(super::super::Dynamic::Null)));
    }
}
