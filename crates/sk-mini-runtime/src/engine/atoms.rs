use super::*;
use std::ops::Range;

pub(super) const ATOMS: V = BASE + super::gc::MAX_IMAGE_CELLS as V;
pub(super) const END: V = ATOMS + 4_000_000;

#[derive(Default)]
pub(super) struct Atoms {
    bytes: String,
    offsets: Vec<Range<usize>>,
    index: HashMap<String, V>,
}

impl Atoms {
    pub fn intern(&mut self, s: String) -> V {
        if let Some(&v) = self.index.get(&s) {
            return v;
        }
        let v = ATOMS + self.offsets.len() as V;
        assert!(v < END);
        let start = self.bytes.len();
        self.bytes.push_str(&s);
        self.offsets.push(start..self.bytes.len());
        self.index.insert(s, v);
        v
    }

    pub fn seal(&mut self) {
        self.index = HashMap::new();
        self.bytes.shrink_to_fit();
        self.offsets.shrink_to_fit();
    }

    pub fn get(&self, v: V) -> Option<&str> {
        let span = self.offsets.get(v.wrapping_sub(ATOMS) as usize)?;
        Some(&self.bytes[span.clone()])
    }

    pub fn len(&self) -> usize {
        self.offsets.len()
    }
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    #[cfg(feature = "gc-profile")]
    pub fn storage_bytes(&self) -> usize {
        self.bytes.capacity() + self.offsets.capacity() * size_of::<Range<usize>>()
    }
}
