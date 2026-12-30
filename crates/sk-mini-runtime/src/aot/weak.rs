use super::cell::Header;
use std::mem::offset_of;

const DELETED: u64 = u64::MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
// Discriminants are the native bucket stride in machine words.
#[repr(usize)]
pub(super) enum WeakKind {
    Set = 1,
    Map = 2,
}

#[repr(C, align(16))]
struct WeakCell {
    header: Header,
    butterfly: u64,
    buffer: *mut u64,
    capacity: u32,
    count: u32,
    deleted: u32,
}

const _: () = {
    assert!(offset_of!(WeakCell, buffer) == 16);
    assert!(offset_of!(WeakCell, capacity) == 24);
    assert!(offset_of!(WeakCell, count) == 28);
    assert!(offset_of!(WeakCell, deleted) == 32);
};

pub(crate) struct WeakCollection {
    cell: super::cage::Local<WeakCell>,
    buckets: Box<[u64]>,
    pub(super) kind: WeakKind,
    seeds: [u64; 2],
}

impl WeakCollection {
    pub(super) fn new(kind: WeakKind, seeds: [u64; 2]) -> Self {
        let mut buckets = vec![0; 4 * kind as usize].into_boxed_slice();
        let cell = super::cage::Local::new(WeakCell {
            header: match kind {
                WeakKind::Set => Header::weak_set(),
                WeakKind::Map => Header::weak_map(),
            },
            butterfly: 0,
            buffer: buckets.as_mut_ptr(),
            capacity: 4,
            count: 0,
            deleted: 0,
        });
        Self {
            cell,
            kind,
            buckets,
            seeds,
        }
    }

    pub(super) fn address(&self) -> u64 {
        std::ptr::from_ref(&*self.cell) as u64
    }

    pub(super) fn publish(&mut self) -> u64 {
        self.cell.buffer = self.buckets.as_mut_ptr();
        std::ptr::from_mut(&mut *self.cell) as u64
    }

    pub(super) fn bytes(&self) -> usize {
        size_of::<WeakCell>() + size_of_val(&*self.buckets)
    }

    // Generated get/has/set stubs probe the same table with a folded product.
    fn slot(&self, key: u64) -> usize {
        let product = u128::from(key ^ self.seeds[0]) * u128::from(key ^ self.seeds[1]);
        let mask = self.cell.capacity as usize - 1;
        let stride = self.kind as usize;
        let mut i = (product ^ (product >> 64)) as usize & mask;
        while self.buckets[i * stride] != 0 && self.buckets[i * stride] != key {
            i = (i + 1) & mask;
        }
        i * stride
    }

    pub(super) fn get(&self, key: u64) -> Option<u64> {
        let i = self.slot(key);
        (!matches!(self.buckets[i], 0 | DELETED)).then(|| self.buckets[i + self.kind as usize - 1])
    }

    pub(super) fn delete(&mut self, key: u64) -> bool {
        let i = self.slot(key);
        if matches!(self.buckets[i], 0 | DELETED) {
            return false;
        }
        self.buckets[i] = DELETED;
        if self.kind == WeakKind::Map {
            self.buckets[i + 1] = 0;
        }
        self.cell.count -= 1;
        self.cell.deleted += 1;
        true
    }

    pub(super) fn set(&mut self, key: u64, value: u64) -> Result<(), String> {
        let mut i = self.slot(key);
        if self.buckets[i] == 0 {
            if (self.cell.count + self.cell.deleted + 1) * 2 >= self.cell.capacity {
                let capacity = ((self.cell.count + 2) * 2).next_power_of_two();
                let stride = self.kind as usize;
                let size = capacity as usize * stride;
                let mut fresh = Vec::new();
                fresh
                    .try_reserve_exact(size)
                    .map_err(|_| "Cannot grow the weak collection.")?;
                fresh.resize(size, 0);
                let old = std::mem::replace(&mut self.buckets, fresh.into_boxed_slice());
                self.cell.capacity = capacity;
                for bucket in old.chunks_exact(stride) {
                    if !matches!(bucket[0], 0 | DELETED) {
                        let at = self.slot(bucket[0]);
                        self.buckets[at..at + stride].copy_from_slice(bucket);
                    }
                }
                self.cell.deleted = 0;
                i = self.slot(key);
            }
            self.cell.count += 1;
        }
        self.buckets[i] = key;
        if self.kind == WeakKind::Map {
            self.buckets[i + 1] = value;
        }
        self.cell.buffer = self.buckets.as_mut_ptr();
        Ok(())
    }

    pub(crate) fn ephemerons(&self) -> impl Iterator<Item = [u64; 2]> + '_ {
        let words = match self.kind {
            WeakKind::Map => &*self.buckets,
            WeakKind::Set => &[],
        };
        words
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .filter(|[k, _]| !matches!(*k, 0 | DELETED))
    }

    pub(crate) fn sweep(&mut self, live: impl Fn(u64) -> bool) {
        for bucket in self.buckets.chunks_exact_mut(self.kind as usize) {
            if !matches!(bucket[0], 0 | DELETED) && !live(bucket[0]) {
                bucket[0] = DELETED;
                bucket[1..].fill(0);
                self.cell.deleted += 1;
                self.cell.count -= 1;
            }
        }
        self.cell.buffer = self.buckets.as_mut_ptr();
    }
}
