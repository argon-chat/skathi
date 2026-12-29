use crate::engine::{VirtualAlloc, VirtualFree};
use std::alloc::{handle_alloc_error, Layout};
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;
use std::rc::Rc;

// Cell32 is the low 32 bits of address >> 3. Small indices are reserved.
const WINDOW: usize = 1 << 35;
const PREFIX: usize = 1 << 24;
const RESERVE: usize = 1 << 31;
const CHUNK: usize = 1 << 16;

struct Arena {
    reservation: NonNull<u8>,
    base: usize,
    limit: usize,
    state: RefCell<State>,
}

struct State {
    next: usize,
    committed: usize,
    free: [Vec<NonNull<u8>>; 32],
}

thread_local! {
    static ARENA: Rc<Arena> = Rc::new(Arena::new());
}

pub(super) fn base() -> u64 {
    ARENA.with(|arena| arena.base as u64)
}

impl Arena {
    fn new() -> Self {
        // A compressed zero extension points at the read-only bitmap at +8 MiB.
        // Reserve only our prefix and heap after finding an aligned address.
        let layout = Layout::from_size_align(RESERVE, 16).unwrap();
        for _ in 0..16 {
            // SAFETY: the large reservation is only used to locate an aligned free range.
            let probe = unsafe { VirtualAlloc(std::ptr::null_mut(), WINDOW + RESERVE, 0x2000, 1) };
            if probe.is_null() {
                handle_alloc_error(layout);
            }
            let base = probe.addr().next_multiple_of(WINDOW);
            // SAFETY: release our probe and try to reserve its aligned subrange.
            let ptr = unsafe {
                VirtualFree(probe, 0, 0x8000);
                VirtualAlloc(std::ptr::without_provenance_mut(base), RESERVE, 0x2000, 1)
            };
            let Some(reservation) = NonNull::new(ptr) else {
                continue;
            };
            // SAFETY: the page lies in the prefix and Windows zeroes newly committed memory.
            if unsafe { VirtualAlloc(ptr.add(8 << 20), 4096, 0x1000, 2) }.is_null() {
                // SAFETY: no blocks ever escaped from this reservation.
                unsafe {
                    VirtualFree(ptr, 0, 0x8000);
                }
                handle_alloc_error(layout);
            }
            return Self {
                reservation,
                base,
                limit: RESERVE,
                state: RefCell::new(State {
                    next: PREFIX,
                    committed: PREFIX,
                    free: Default::default(),
                }),
            };
        }
        handle_alloc_error(layout)
    }

    fn allocate(self: &Rc<Self>, layout: Layout) -> Block {
        assert!(layout.align() <= 16);
        let mut state = self.state.borrow_mut();
        let size = layout.size().max(16).next_power_of_two();
        if size > RESERVE {
            handle_alloc_error(layout);
        }
        let class = size.trailing_zeros() as usize;
        let ptr = if let Some(ptr) = state.free[class].pop() {
            ptr
        } else {
            let end = state.next + size;
            if end > self.limit {
                handle_alloc_error(layout);
            }
            if end > state.committed {
                let top = end.next_multiple_of(CHUNK);
                // SAFETY: the interval lies on page boundaries inside the reserved region.
                let pages = unsafe {
                    VirtualAlloc(
                        self.reservation.as_ptr().add(state.committed),
                        top - state.committed,
                        0x1000,
                        4,
                    )
                };
                if pages.is_null() {
                    handle_alloc_error(layout);
                }
                state.committed = top;
            }
            // SAFETY: all preceding blocks have sizes divisible by 16 and end before this block.
            let ptr = unsafe { self.reservation.add(state.next) };
            state.next = end;
            ptr
        };
        Block {
            arena: self.clone(),
            ptr,
            class,
        }
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        // SAFETY: every live block keeps a strong reference to this arena.
        unsafe {
            VirtualFree(self.reservation.as_ptr(), 0, 0x8000);
        }
    }
}

pub(super) struct Block {
    arena: Rc<Arena>,
    ptr: NonNull<u8>,
    class: usize,
}

impl Block {
    pub(super) fn zeroed(bytes: usize) -> Self {
        let block = ARENA.with(|arena| arena.allocate(Layout::from_size_align(bytes, 16).unwrap()));
        // SAFETY: this block is freshly allocated and is writable for the requested length.
        unsafe {
            block.ptr.as_ptr().write_bytes(0, bytes);
        }
        block
    }
    pub(super) fn ptr(&self) -> *mut u8 {
        self.ptr.as_ptr()
    }
    pub(super) fn capacity(&self) -> usize {
        1 << self.class
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        self.arena.state.borrow_mut().free[self.class].push(self.ptr);
    }
}

pub(super) struct Local<T> {
    block: Block,
    marker: std::marker::PhantomData<T>,
}

impl<T> Local<T> {
    pub(super) fn new(value: T) -> Self {
        let block = ARENA.with(|arena| arena.allocate(Layout::new::<T>()));
        // SAFETY: the arena allocated storage for precisely this type.
        unsafe { block.ptr().cast::<T>().write(value) };
        Self {
            block,
            marker: std::marker::PhantomData,
        }
    }
}

impl<T> Deref for Local<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the block holds one initialized T until drop.
        unsafe { &*self.block.ptr().cast::<T>() }
    }
}

impl<T> DerefMut for Local<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: this mutable borrow uniquely owns the initialized T.
        unsafe { &mut *self.block.ptr().cast::<T>() }
    }
}

impl<T> Drop for Local<T> {
    fn drop(&mut self) {
        // SAFETY: destroy the value once before the block goes back to the free list.
        unsafe { std::ptr::drop_in_place(self.block.ptr().cast::<T>()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::cell::Words;

    #[test]
    fn narrow_links_are_aligned_reused_and_cleared() {
        let first = Block::zeroed(64);
        let address = first.ptr() as u64;
        let index = (address >> 3) as u32;
        assert!(index >= 1 << 21);
        assert!(address.is_multiple_of(16));
        assert_eq!(base() + (u64::from(index) << 3), address);
        let mut words = Words::new(4);
        words[2] = (u64::from(index) << 32) | 2;
        words[3] = 10;
        words.narrow_fields(vec![16, 20, 24]);
        assert_eq!(words.narrow_edges().collect::<Vec<_>>(), [address]);
        // SAFETY: this live block owns 64 writable bytes.
        unsafe { first.ptr().write_bytes(0xff, 64) };
        drop(first);
        let next = Block::zeroed(64);
        assert_eq!(next.ptr() as u64, address);
        // SAFETY: zeroed initializes the entire requested range.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(next.ptr(), 64) },
            &[0; 64]
        );
    }
}
