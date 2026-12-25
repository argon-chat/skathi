use std::ptr::{dangling_mut, from_ref, null_mut};
use std::sync::atomic::{AtomicPtr, Ordering};

/// Passes a value on the stack of a waiting thread to another one, which copies it. The pointer is
/// null, the value's, or dangling while the copy is made.
pub struct Slot<T>(AtomicPtr<T>);

impl<T> Slot<T> {
    pub const fn new() -> Slot<T> {
        Slot(AtomicPtr::new(null_mut()))
    }

    /// # Safety
    /// `value` stays where it is until [`Slot::take_back`] has returned.
    pub unsafe fn put(&self, value: &T) {
        self.0.store(from_ref(value).cast_mut(), Ordering::Release);
    }

    pub fn take<R>(&self, copy: impl FnOnce(&T) -> R) -> Option<R> {
        let value = self.0.load(Ordering::Acquire);
        if value.is_null()
            || self
                .0
                .compare_exchange(value, dangling_mut(), Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return None;
        }
        // SAFETY: by `put`, as `take_back` waits for the null below.
        let copied = copy(unsafe { &*value });
        self.0.store(null_mut(), Ordering::Release);
        Some(copied)
    }

    /// Nothing reads `value` after this. Whether nobody had taken it.
    pub fn take_back(&self, value: &T, pause: impl Fn()) -> bool {
        let value = from_ref(value).cast_mut();
        if self
            .0
            .compare_exchange(value, null_mut(), Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return true;
        }
        while self.0.load(Ordering::Acquire) == dangling_mut() {
            pause();
        }
        false
    }

    /// For the thread that takes, when it cannot finish the copy.
    pub fn clear(&self) {
        self.0.store(null_mut(), Ordering::Release);
    }
}
