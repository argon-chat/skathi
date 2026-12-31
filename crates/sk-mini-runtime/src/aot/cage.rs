#[cfg(windows)]
use crate::engine::{VirtualAlloc, VirtualFree};
use std::alloc::{handle_alloc_error, Layout};
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::ptr::NonNull;
use std::rc::Rc;

#[cfg(all(test, feature = "gc-profile"))]
mod bench;

// Cell32 is the low 32 bits of address >> 3. Small indices are reserved.
const WINDOW: usize = 1 << 35;
const PREFIX: usize = 1 << 24;
const RESERVE: usize = 1 << 31;
const CHUNK: usize = 1 << 16;
const ALIGN: usize = 16;
const SMALL: usize = 512;

fn block_size(bytes: usize) -> usize {
    if bytes <= SMALL {
        bytes.max(1).next_multiple_of(ALIGN)
    } else {
        bytes.next_power_of_two()
    }
}

const fn class(size: usize) -> usize {
    if size <= SMALL {
        size / ALIGN - 1
    } else {
        SMALL / ALIGN - 1 + (size.ilog2() - SMALL.ilog2()) as usize
    }
}

struct Arena {
    reservation: NonNull<u8>,
    base: usize,
    limit: usize,
    state: RefCell<State>,
}

struct State {
    next: usize,
    committed: usize,
    free: [Vec<u32>; class(RESERVE) + 1],
}

thread_local! {
    static ARENA: Rc<Arena> = Rc::new(Arena::new());
}

pub(super) fn base() -> u64 {
    ARENA.with(|arena| arena.base as u64)
}

pub(super) fn usage() -> (usize, usize) {
    ARENA.with(|arena| {
        let state = arena.state.borrow();
        let mut cached = state.committed - state.next;
        for (index, offsets) in state.free.iter().enumerate() {
            let size = if index <= class(SMALL) {
                (index + 1) * ALIGN
            } else {
                SMALL << (index - class(SMALL))
            };
            cached += offsets.len() * size;
        }
        (state.committed - PREFIX - cached, cached)
    })
}

impl Arena {
    fn new() -> Self {
        let reservation = Self::reserve(Layout::from_size_align(RESERVE, ALIGN).unwrap());
        Self {
            reservation,
            base: reservation.as_ptr().addr(),
            limit: RESERVE,
            state: RefCell::new(State {
                next: PREFIX,
                committed: PREFIX,
                free: std::array::from_fn(|_| Vec::new()),
            }),
        }
    }

    #[cfg(unix)]
    fn reserve(layout: Layout) -> NonNull<u8> {
        // Keep the aligned subrange mapped while releasing the unused ends.
        // SAFETY: all boundaries are page-aligned and inside our own anonymous mapping.
        unsafe {
            let raw = libc::mmap(
                std::ptr::null_mut(),
                WINDOW + RESERVE,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if raw == libc::MAP_FAILED {
                handle_alloc_error(layout);
            }
            let left = raw.addr().next_multiple_of(WINDOW) - raw.addr();
            let base = raw.cast::<u8>().add(left);
            if left != 0 {
                libc::munmap(raw, left);
            }
            libc::munmap(base.add(RESERVE).cast(), WINDOW - left);
            if libc::mprotect(base.add(8 << 20).cast(), 16384, libc::PROT_READ) != 0 {
                handle_alloc_error(layout);
            }
            NonNull::new(base).unwrap()
        }
    }

    #[cfg(windows)]
    fn reserve(layout: Layout) -> NonNull<u8> {
        // A compressed zero extension points at the read-only bitmap at +8 MiB.
        // Reserve only our prefix and heap after finding an aligned address.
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
            return reservation;
        }
        handle_alloc_error(layout)
    }

    fn allocate(self: &Rc<Self>, layout: Layout) -> Block {
        assert!(layout.align() <= ALIGN);
        if layout.size() > RESERVE {
            handle_alloc_error(layout);
        }
        let size = block_size(layout.size());
        let mut state = self.state.borrow_mut();
        let offset = if let Some(offset) = state.free[class(size)].pop() {
            offset
        } else {
            let end = state.next + size;
            if end > self.limit {
                handle_alloc_error(layout);
            }
            if end > state.committed {
                let top = end.next_multiple_of(CHUNK);
                let start = self.reservation.as_ptr().wrapping_add(state.committed);
                let size = top - state.committed;
                #[cfg(windows)]
                // SAFETY: the interval lies on page boundaries inside the reserved region.
                let failed = unsafe { VirtualAlloc(start, size, 0x1000, 4) }.is_null();
                #[cfg(unix)]
                // SAFETY: the interval lies on page boundaries inside the reserved region.
                let failed = unsafe {
                    libc::mprotect(start.cast(), size, libc::PROT_READ | libc::PROT_WRITE) != 0
                };
                if failed {
                    handle_alloc_error(layout);
                }
                state.committed = top;
            }
            let offset = state.next as u32;
            state.next = end;
            offset
        };
        Block {
            arena: self.clone(),
            offset,
            size: size as u32,
        }
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        // SAFETY: every live block keeps a strong reference to this arena.
        unsafe {
            #[cfg(windows)]
            VirtualFree(self.reservation.as_ptr(), 0, 0x8000);
            #[cfg(unix)]
            libc::munmap(self.reservation.as_ptr().cast(), RESERVE);
        }
    }
}

pub(super) struct Block {
    arena: Rc<Arena>,
    offset: u32,
    size: u32,
}

const _: () = assert!(RESERVE <= u32::MAX as usize);

impl Block {
    pub(super) fn zeroed(bytes: usize) -> Self {
        let block = ARENA.with(|arena| arena.allocate(Layout::from_size_align(bytes, 16).unwrap()));
        // SAFETY: this block is freshly allocated and is writable for the requested length.
        unsafe {
            block.ptr().write_bytes(0, bytes);
        }
        block
    }
    pub(super) fn ptr(&self) -> *mut u8 {
        self.arena
            .reservation
            .as_ptr()
            .wrapping_add(self.offset as usize)
    }
    pub(super) fn capacity(&self) -> usize {
        self.size as usize
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        self.arena.state.borrow_mut().free[class(self.capacity())].push(self.offset);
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
    fn cached_blocks_are_reused_without_growing_the_arena() {
        let blocks = || [Block::zeroed(272), Block::zeroed(1025)];
        let initial = usage().0;
        drop(blocks());
        let (live, cached) = usage();
        assert_eq!(live, initial);
        for _ in 0..64 {
            let held = blocks();
            let size = 272 + 2048;
            assert_eq!(usage(), (live + size, cached - size));
            drop(held);
            assert_eq!(usage(), (live, cached));
        }
    }

    #[test]
    fn size_classes_keep_small_records_aligned_and_separate() {
        let mut sizes = [0; class(RESERVE) + 1];
        for bytes in (0..=SMALL).chain((SMALL.ilog2()..RESERVE.ilog2()).map(|n| (1 << n) + 1)) {
            let size = block_size(bytes);
            assert!(size >= bytes && size.is_multiple_of(ALIGN));
            let slot = &mut sizes[class(size)];
            assert!(*slot == 0 || *slot == size);
            *slot = size;
        }
        assert!(!sizes.contains(&0));
        let record = Block::zeroed(272);
        assert_eq!(record.capacity(), 272);
        let address = record.ptr();
        drop(record);
        let larger = Block::zeroed(273);
        assert_ne!(larger.ptr(), address);
        assert_eq!(Block::zeroed(264).ptr(), address);
    }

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
