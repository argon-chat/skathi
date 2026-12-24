use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

/// Changed ranges closer than this many records are copied together.
const JOINED_GAP: u32 = 64;
/// Changed ranges listed before they are joined: a picture nobody shows is copied by no one.
const MAX_LISTED: usize = 4096;

/// Records with a copy on the GPU, and what changed since that copy was made.
#[derive(Debug)]
pub struct VnKept<T> {
    data: Vec<T>,
    dirty: Vec<Range<u32>>,
    epoch: u64,
}

impl<T> Default for VnKept<T> {
    fn default() -> Self {
        Self {
            data: Vec::new(),
            dirty: Vec::new(),
            epoch: 1,
        }
    }
}

impl<T: Copy + Default + PartialEq> VnKept<T> {
    #[allow(missing_docs)]
    pub fn data(&self) -> &[T] {
        &self.data
    }

    pub(super) fn len(&self) -> u32 {
        self.data.len() as u32
    }

    pub(super) fn grow(&mut self, by: u32) -> u32 {
        let start = self.len();
        self.data.resize((start + by) as usize, T::default());
        self.touch(start..start + by);
        start
    }

    pub(super) fn set(&mut self, index: u32, value: T) {
        if self.data[index as usize] != value {
            self.data[index as usize] = value;
            self.touch(index..index + 1);
        }
    }

    pub(super) fn write(&mut self, start: u32, items: &[T]) {
        self.data[start as usize..][..items.len()].copy_from_slice(items);
        self.touch(start..start + items.len() as u32);
    }

    pub(super) fn replace(&mut self, items: Vec<T>) {
        self.data = items;
        self.dirty.clear();
        self.touch(0..self.len());
    }

    fn touch(&mut self, range: Range<u32>) {
        if range.is_empty() {
            return;
        }
        match self.dirty.last_mut() {
            Some(last) if range.start >= last.start && range.start <= last.end => {
                last.end = last.end.max(range.end);
            }
            _ => self.dirty.push(range),
        }
        if self.dirty.len() > MAX_LISTED {
            let listed = joined(std::mem::take(&mut self.dirty));
            self.dirty = match (listed.first(), listed.last()) {
                (Some(first), Some(last)) if listed.len() > MAX_LISTED / 2 => {
                    std::iter::once(first.start..last.end).collect()
                }
                _ => listed,
            };
        }
    }

    /// The bytes a copy made at `synced` lacks.
    pub fn owed(&self, synced: u64) -> u64 {
        let records = match synced == self.epoch {
            true => self.dirty.iter().map(|range| range.len()).sum(),
            false => self.data.len(),
        };
        (records * size_of::<T>()) as u64
    }

    /// The ranges a copy made at `synced` lacks; `synced` is brought up to date. A copy that
    /// missed changes another one took gets everything, as a new one (0) does.
    pub fn take_changes(&mut self, synced: &mut u64) -> Vec<Range<u32>> {
        let whole = *synced != self.epoch;
        if self.dirty.is_empty() && !whole {
            return Vec::new();
        }
        let dirty = std::mem::take(&mut self.dirty);
        if !dirty.is_empty() {
            self.epoch += 1;
        }
        *synced = self.epoch;
        if whole {
            return std::iter::once(0..self.len())
                .filter(|range| !range.is_empty())
                .collect();
        }
        joined(dirty)
    }
}

fn joined(mut ranges: Vec<Range<u32>>) -> Vec<Range<u32>> {
    ranges.sort_unstable_by_key(|range| range.start);
    let mut joined: Vec<Range<u32>> = Vec::new();
    for range in ranges {
        match joined.last_mut() {
            Some(last) if range.start <= last.end + JOINED_GAP => {
                last.end = last.end.max(range.end);
            }
            _ => joined.push(range),
        }
    }
    joined
}

/// The ranges of a [`VnKept`] no part has. Neighbours are one range.
#[derive(Debug, Default)]
pub(super) struct Freed {
    by_start: BTreeMap<u32, u32>,
    by_len: BTreeSet<(u32, u32)>,
}

impl Freed {
    pub fn put(&mut self, mut start: u32, mut len: u32) {
        if len == 0 {
            return;
        }
        if let Some(after) = self.remove(start + len) {
            len += after;
        }
        if let Some((&before, &room)) = self.by_start.range(..start).next_back()
            && before + room == start
        {
            self.remove(before);
            start = before;
            len += room;
        }
        self.insert(start, len);
    }

    /// A range of `len` from the smallest one that has room for it.
    pub fn take(&mut self, len: u32) -> Option<u32> {
        let (room, start) = *self.by_len.range((len, 0)..).next()?;
        self.remove(start);
        if room > len {
            self.insert(start + len, room - len);
        }
        Some(start)
    }

    /// The range that ends at `end`, to be made longer.
    pub fn take_last(&mut self, end: u32) -> Option<(u32, u32)> {
        let (&start, &len) = self.by_start.last_key_value()?;
        (start + len == end).then(|| {
            self.remove(start);
            (start, len)
        })
    }

    fn insert(&mut self, start: u32, len: u32) {
        self.by_start.insert(start, len);
        self.by_len.insert((len, start));
    }

    fn remove(&mut self, start: u32) -> Option<u32> {
        let len = self.by_start.remove(&start)?;
        self.by_len.remove(&(len, start));
        Some(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_that_missed_changes_gets_everything() {
        let mut kept = VnKept::<u32>::default();
        kept.grow(1000);
        let (mut first, mut second) = (0, 0);
        assert_eq!(kept.take_changes(&mut first), [0..1000]);
        assert_eq!(kept.take_changes(&mut second), [0..1000]);
        assert!(kept.take_changes(&mut first).is_empty());

        kept.set(4, 9);
        kept.set(8, 9);
        kept.set(500, 9);
        assert_eq!(kept.take_changes(&mut first), [4..9, 500..501]);
        assert_eq!(kept.take_changes(&mut second), [0..1000]);
        kept.set(1, 5);
        assert_eq!(kept.take_changes(&mut first), [1..2]);
    }

    #[test]
    fn changes_nobody_copies_stay_few() {
        let mut kept = VnKept::<u32>::default();
        kept.grow(1_000_000);
        let mut synced = 0;
        kept.take_changes(&mut synced);
        for round in 1..4 {
            for at in (0..5_000).rev() {
                kept.set(at * 200, round);
            }
            assert!(kept.dirty.len() <= MAX_LISTED);
        }
        let copied = kept.take_changes(&mut synced);
        assert!((0..5_000).all(|at| copied.iter().any(|range| range.contains(&(at * 200)))));
    }

    #[test]
    fn freed_neighbours_are_one_range_and_a_range_is_split() {
        let mut freed = Freed::default();
        for start in [0, 20, 10] {
            freed.put(start, 10);
        }
        assert_eq!(freed.take(25), Some(0));
        assert_eq!(freed.take(6), None);
        assert_eq!(freed.take_last(30), Some((25, 5)));
        assert_eq!(freed.take(1), None);
    }
}
