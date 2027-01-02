use rustc_hash::FxHashMap;
use std::collections::{btree_map, hash_map, BTreeMap};

const INLINE: usize = 3;
pub(crate) const PROPERTY_BATCH: usize = 128;

// Only maps spanning multiple GC slices need to resume in key order. JS uses added_keys.
pub(in crate::aot) enum Members {
    Inline {
        keys: [u32; INLINE],
        values: [u64; INLINE],
        len: u8,
    },
    Table(FxHashMap<u32, u64>),
    Tree(BTreeMap<u32, u64>),
}

impl Default for Members {
    fn default() -> Self {
        Self::Inline {
            keys: [0; INLINE],
            values: [0; INLINE],
            len: 0,
        }
    }
}

impl Members {
    #[inline]
    pub(in crate::aot) fn get(&self, key: &u32) -> Option<&u64> {
        match self {
            Self::Inline { keys, values, len } => {
                let i = keys[..*len as usize].iter().position(|k| k == key)?;
                Some(&values[i])
            }
            Self::Table(table) => table.get(key),
            Self::Tree(tree) => tree.get(key),
        }
    }

    pub(in crate::aot) fn get_mut(&mut self, key: &u32) -> Option<&mut u64> {
        match self {
            Self::Inline { keys, values, len } => {
                let i = keys[..*len as usize].iter().position(|k| k == key)?;
                Some(&mut values[i])
            }
            Self::Table(table) => table.get_mut(key),
            Self::Tree(tree) => tree.get_mut(key),
        }
    }

    pub(in crate::aot) fn insert(&mut self, key: u32, value: u64) -> Option<u64> {
        match self {
            Self::Inline { keys, values, len } => {
                let n = *len as usize;
                if let Some(i) = keys[..n].iter().position(|&k| k == key) {
                    return Some(std::mem::replace(&mut values[i], value));
                }
                if n < INLINE {
                    keys[n] = key;
                    values[n] = value;
                    *len += 1;
                } else {
                    let mut table =
                        FxHashMap::with_capacity_and_hasher(INLINE + 1, Default::default());
                    table.extend(keys.iter().copied().zip(values.iter().copied()));
                    table.insert(key, value);
                    *self = Self::Table(table);
                }
                None
            }
            Self::Table(table) => {
                let old = table.insert(key, value);
                if table.len() > PROPERTY_BATCH {
                    *self = Self::Tree(table.drain().collect());
                }
                old
            }
            Self::Tree(tree) => tree.insert(key, value),
        }
    }

    pub(in crate::aot) fn remove(&mut self, key: &u32) {
        match self {
            Self::Inline { keys, values, len } => {
                if let Some(i) = keys[..*len as usize].iter().position(|k| k == key) {
                    *len -= 1;
                    keys[i] = keys[*len as usize];
                    values[i] = values[*len as usize];
                }
            }
            Self::Table(table) => {
                table.remove(key);
            }
            Self::Tree(tree) => {
                tree.remove(key);
            }
        }
    }

    pub(in crate::aot) fn iter(&self) -> impl Iterator<Item = (&u32, &u64)> {
        self.resume(0)
    }

    pub(super) fn resume(&self, start: u32) -> impl Iterator<Item = (&u32, &u64)> {
        enum Entries<'a> {
            Inline(std::iter::Zip<std::slice::Iter<'a, u32>, std::slice::Iter<'a, u64>>),
            Table(hash_map::Iter<'a, u32, u64>),
            Tree(btree_map::Range<'a, u32, u64>),
        }
        let mut entries = match self {
            Self::Inline { keys, values, len } => {
                Entries::Inline(keys[..*len as usize].iter().zip(values))
            }
            Self::Table(table) => Entries::Table(table.iter()),
            Self::Tree(tree) => Entries::Tree(tree.range(start..)),
        };
        std::iter::from_fn(move || match &mut entries {
            Entries::Inline(it) => it.next(),
            Entries::Table(it) => it.next(),
            Entries::Tree(it) => it.next(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_replacement_removal_and_growth() {
        let mut members = Members::default();
        let mut expected = BTreeMap::new();
        for key in (0..=PROPERTY_BATCH as u32).map(|key| key.wrapping_mul(0x9e37_79b9)) {
            let value = u64::from(key) + 1;
            assert_eq!(members.insert(key, value), None);
            assert_eq!(members.insert(key, 0), Some(value));
            *members.get_mut(&key).unwrap() = value;
            expected.insert(key, value);
            assert_eq!(members.get(&key), Some(&value));
            members.remove(&0);
            assert_eq!(members.get(&0), None);
            assert_eq!(members.insert(0, 1), None);
            assert_eq!(members.iter().count(), expected.len());
            assert!(members.iter().all(|(k, v)| expected.get(k) == Some(v)));
        }
        assert!(matches!(members, Members::Tree(_)));
    }

    #[test]
    fn a_partial_scan_can_resume_after_removing_the_next_key() {
        let mut members = Members::default();
        for i in (0..=PROPERTY_BATCH as u32).rev() {
            members.insert(i, u64::from(i));
        }
        members.insert(u32::MAX, 42);
        let next = *members.resume(0).nth(PROPERTY_BATCH).unwrap().0;
        members.remove(&next);
        members.remove(&0);
        assert_eq!(members.resume(next).collect::<Vec<_>>(), [(&u32::MAX, &42)]);
    }
}
