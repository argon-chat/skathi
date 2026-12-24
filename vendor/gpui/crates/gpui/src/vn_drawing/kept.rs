use std::ops::Range;

/// Changed ranges closer than this many records are copied together.
const JOINED_GAP: u32 = 64;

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
    }

    /// The ranges a copy made at `synced` lacks; `synced` is brought up to date. A copy that
    /// missed changes another one took gets everything, as a new one (0) does.
    pub fn take_changes(&mut self, synced: &mut u64) -> Vec<Range<u32>> {
        let whole = *synced != self.epoch;
        if self.dirty.is_empty() && !whole {
            return Vec::new();
        }
        let mut dirty = std::mem::take(&mut self.dirty);
        if !dirty.is_empty() {
            self.epoch += 1;
        }
        *synced = self.epoch;
        if whole {
            return std::iter::once(0..self.len())
                .filter(|range| !range.is_empty())
                .collect();
        }
        dirty.sort_unstable_by_key(|range| range.start);
        let mut joined: Vec<Range<u32>> = Vec::new();
        for range in dirty {
            match joined.last_mut() {
                Some(last) if range.start <= last.end + JOINED_GAP => {
                    last.end = last.end.max(range.end);
                }
                _ => joined.push(range),
            }
        }
        joined
    }
}

/// Ranges of a [`VnKept`] given back by parts, by their length.
#[derive(Debug, Default)]
pub(super) struct Freed(crate::support::collections::FxHashMap<u32, Vec<u32>>);

impl Freed {
    pub fn put(&mut self, start: u32, len: u32) {
        if len > 0 {
            self.0.entry(len).or_default().push(start);
        }
    }

    pub fn take(&mut self, len: u32) -> Option<u32> {
        self.0.get_mut(&len)?.pop()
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
}
