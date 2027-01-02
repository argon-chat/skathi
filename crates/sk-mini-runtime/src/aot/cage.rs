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

const SLOTS: usize = 1024;
// Poisoned cells still have a GC handle, but image code must no longer see them.
const POISONED: u32 = 1 << 31;

struct Page {
    used: usize,
    slots: [u32; SLOTS],
}

// Each VM indexes only the blocks it published, even when several VMs share the arena.
pub(super) struct Handles {
    start: u64,
    pages: Vec<Option<Box<Page>>>,
}

impl Default for Handles {
    fn default() -> Self {
        Self {
            start: base() + PREFIX as u64,
            pages: Vec::new(),
        }
    }
}

impl Handles {
    #[inline]
    fn slot(&self, address: u64) -> Option<u32> {
        // Rotate misalignment into the page index so the bounds check also rejects interior pointers.
        const _: () = assert!(usize::BITS == 64 && ALIGN.is_power_of_two());
        let index = address
            .wrapping_sub(self.start)
            .rotate_right(ALIGN.trailing_zeros()) as usize;
        let page = self.pages.get(index / SLOTS)?.as_ref()?;
        Some(page.slots[index % SLOTS])
    }

    #[inline]
    pub(super) fn get(&self, address: u64) -> Option<u64> {
        let slot = self.slot(address)? & !POISONED;
        (slot != 0).then_some(crate::engine::BASE - 1 + u64::from(slot))
    }

    #[inline]
    pub(super) fn live_index(&self, address: u64) -> Option<usize> {
        let index = self.slot(address)?.wrapping_sub(1);
        (index < POISONED - 1).then_some(index as usize)
    }

    pub(super) fn poison(&mut self, address: u64) {
        let index = (address - self.start) as usize / ALIGN;
        let page = self.pages[index / SLOTS].as_mut().unwrap();
        let slot = &mut page.slots[index % SLOTS];
        debug_assert_ne!(*slot, 0);
        *slot |= POISONED;
    }

    pub(super) fn insert(&mut self, address: u64, handle: u64) -> bool {
        let offset = address.wrapping_sub(self.start);
        assert!(offset < (RESERVE - PREFIX) as u64 && offset.is_multiple_of(ALIGN as u64));
        let index = offset as usize / ALIGN;
        if index / SLOTS >= self.pages.len() {
            self.pages.resize_with(index / SLOTS + 1, || None);
        }
        let page = self.pages[index / SLOTS].get_or_insert_with(|| {
            Box::new(Page {
                used: 0,
                slots: [0; SLOTS],
            })
        });
        let slot = &mut page.slots[index % SLOTS];
        let replaced = *slot != 0;
        page.used += usize::from(!replaced);
        let encoded = u32::try_from(handle - crate::engine::BASE + 1).unwrap();
        assert!(encoded < POISONED);
        *slot = encoded;
        replaced
    }

    pub(super) fn remove(&mut self, address: u64) {
        let index = (address - self.start) as usize / ALIGN;
        let page = self.pages[index / SLOTS].as_mut().unwrap();
        let slot = &mut page.slots[index % SLOTS];
        debug_assert_ne!(*slot, 0);
        *slot = 0;
        page.used -= 1;
        if page.used == 0 {
            self.pages[index / SLOTS] = None;
        }
    }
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
    use crate::engine::BASE;

    #[test]
    fn handles_require_exact_addresses_in_the_publishing_vm() {
        let mut handles = Handles::default();
        let other = Handles::default();
        let address = handles.start;
        let next = address + (ALIGN * SLOTS) as u64;
        assert!(!handles.insert(address, BASE));
        assert!(!handles.insert(next, BASE + 1));
        assert_eq!(other.get(address), None);
        for offset in 1..ALIGN as u64 {
            assert_eq!(handles.get(address + offset), None);
            assert_eq!(handles.live_index(next + offset), None);
        }
        for word in [
            0,
            u64::MAX,
            address - 16,
            address + 16,
            address + (1 << 32),
            address + WINDOW as u64,
        ] {
            assert_eq!(handles.get(word), None);
            assert_eq!(handles.live_index(word), None);
        }
        assert_eq!(handles.live_index(address), Some(0));
        handles.poison(address);
        assert_eq!(handles.live_index(address), None);
        assert_eq!(handles.get(address), Some(BASE));
        assert_eq!(handles.live_index(next), Some(1));
        assert!(handles.insert(address, BASE + 2));
        assert_eq!(handles.live_index(address), Some(2));
        assert_eq!(handles.get(address), Some(BASE + 2));
        handles.remove(address);
        assert!(handles.pages[0].is_none());
        assert_eq!(handles.get(address), None);
        assert_eq!(handles.get(next), Some(BASE + 1));
    }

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
