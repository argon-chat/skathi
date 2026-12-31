use super::cell::{Header, Integrity};
use redjs::webapi::util::{dec_f64, enc_f64, TAG_NUMBER};

const MAX_VECTOR_LENGTH: usize = 0x1000_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(super) enum Kind {
    Int32 = 5,
    Double = 7,
    Boxed = 9,
}

impl Kind {
    pub(super) fn decode(indexing: u32) -> Result<Self, String> {
        match indexing {
            5 => Ok(Self::Int32),
            7 => Ok(Self::Double),
            9 => Ok(Self::Boxed),
            _ => Err(format!("Unsupported AOT array indexing type {indexing}.")),
        }
    }

    fn header(self) -> Header {
        match self {
            Self::Int32 => Header::array_int32(),
            Self::Double => Header::array_double(),
            Self::Boxed => Header::array(),
        }
    }

    fn hole(self) -> u64 {
        if self == Self::Double {
            f64::NAN.to_bits()
        } else {
            0
        }
    }

    fn including(self, value: u64) -> Self {
        if self == Self::Boxed || value == 0 || value >= TAG_NUMBER {
            self
        } else if dec_f64(value).is_some_and(|n| !n.is_nan()) {
            Self::Double
        } else {
            Self::Boxed
        }
    }

    fn encode(self, value: u64) -> u64 {
        if self == Self::Double {
            dec_f64(value).unwrap_or(f64::NAN).to_bits()
        } else {
            value
        }
    }

    fn boxed(self, raw: u64) -> u64 {
        if self != Self::Double {
            return raw;
        }
        let n = f64::from_bits(raw);
        if n.is_nan() {
            0
        } else {
            enc_f64(n)
        }
    }
}

#[repr(C, align(16))]
struct ArrayCell {
    header: Header,
    butterfly: *mut u64,
}

const _: () = assert!(std::mem::offset_of!(ArrayCell, butterfly) == 8);

pub(crate) struct Array {
    cell: super::cage::Local<ArrayCell>,
    storage: Storage,
    restrictions: Option<Box<Restrictions>>,
}

// Compiled reads of a tagged template's .raw access the word immediately
// before the indexing header. Ordinary arrays need no property prefix.
struct Storage {
    words: Vec<u64>,
    header: usize,
}

impl std::ops::Deref for Storage {
    type Target = [u64];
    fn deref(&self) -> &[u64] {
        &self.words[self.header..]
    }
}

impl std::ops::DerefMut for Storage {
    fn deref_mut(&mut self) -> &mut [u64] {
        &mut self.words[self.header..]
    }
}

#[derive(Clone, Copy)]
pub(super) struct IndexAttributes {
    pub accessor: Option<u32>,
    pub writable: bool,
    pub enumerable: bool,
    pub configurable: bool,
}

#[derive(Default)]
struct Restrictions {
    level: Integrity,
    readonly_length: bool,
    custom_prototype: bool,
    indices: std::collections::BTreeMap<usize, IndexAttributes>,
}

impl Array {
    pub(super) fn poison(&mut self) {
        self.cell.header = Header::object(0);
        self.cell.butterfly = std::ptr::null_mut();
        self.storage[0] = 0;
    }

    pub(super) fn new(values: &[u64]) -> Result<Self, String> {
        let len = values.len();
        let capacity = if len == 0 { 5 } else { len.max(3) };
        let mut array = Self::holes(Kind::Boxed, len, capacity)?;
        array.storage[1..=len].copy_from_slice(values);
        Ok(array)
    }

    pub(super) fn template(values: &[u64], raw: u64) -> Result<Self, String> {
        let mut array = Self::allocate(Kind::Boxed, values.len(), values.len(), Some(raw))?;
        array.storage[1..].copy_from_slice(values);
        Ok(array)
    }

    pub(super) fn holes(kind: Kind, len: usize, capacity: usize) -> Result<Self, String> {
        Self::allocate(kind, len, capacity, None)
    }

    fn allocate(kind: Kind, len: usize, capacity: usize, raw: Option<u64>) -> Result<Self, String> {
        if len > capacity || capacity > MAX_VECTOR_LENGTH {
            return Err("Invalid or oversized AOT array storage.".into());
        }
        let header = usize::from(raw.is_some());
        let mut words = Vec::new();
        words
            .try_reserve_exact(header + capacity + 1)
            .map_err(|_| "Cannot allocate AOT array storage.")?;
        words.extend(raw);
        words.push((capacity as u64) << 32 | len as u64);
        words.resize(header + capacity + 1, kind.hole());
        let mut storage = Storage { words, header };
        let cell = super::cage::Local::new(ArrayCell {
            header: kind.header(),
            butterfly: storage.as_mut_ptr().wrapping_add(1),
        });
        Ok(Self {
            cell,
            storage,
            restrictions: None,
        })
    }

    pub(super) fn literal(kind: Kind, values: &[u64], capacity: usize) -> Result<Self, String> {
        let kind = values.iter().copied().fold(kind, Kind::including);
        let mut a = Self::holes(kind, values.len(), capacity)?;
        for (out, &value) in a.storage[1..].iter_mut().zip(values) {
            *out = kind.encode(value);
        }
        Ok(a)
    }

    pub(crate) fn len(&self) -> usize {
        self.storage[0] as u32 as usize
    }

    fn restrictions(&mut self) -> &mut Restrictions {
        self.cell.header.guard_indexed_writes(true);
        self.restrictions.get_or_insert_with(Default::default)
    }

    pub(super) fn guard_inherited_elements(&mut self) {
        self.restrictions().custom_prototype = true;
        self.cell.header.guard_inherited_reads();
    }

    pub(super) fn restrict(&mut self, level: Integrity) {
        let limits = self.restrictions();
        limits.level = level;
        if level == Integrity::Frozen {
            limits.readonly_length = true;
        }
    }

    pub(super) fn lock_length(&mut self) {
        self.restrictions().readonly_length = true;
    }

    pub(super) fn length_writable(&self) -> bool {
        !self
            .restrictions
            .as_ref()
            .is_some_and(|r| r.readonly_length)
    }

    pub(super) fn allows_bulk_writes(&self) -> bool {
        self.restrictions.is_none()
    }

    pub(crate) fn track_indexed_writes(&mut self, enable: bool) {
        if self.restrictions.is_none() && self.kind() == Kind::Boxed {
            self.cell.header.guard_indexed_writes(enable);
        }
    }

    pub(super) fn fill_range(&mut self, start: usize, count: usize, value: u64) -> usize {
        if !self.allows_bulk_writes()
            || start > self.len()
            || count == 0
            || count > MAX_VECTOR_LENGTH - start
        {
            return 0;
        }
        let end = start + count;
        if end > self.len() && self.set_len(end).is_err() {
            return 0;
        }
        let kind = self.kind().including(value);
        self.widen(kind);
        self.storage[1 + start..=end].fill(kind.encode(value));
        count
    }

    pub(super) fn storage(&self) -> &[u64] {
        &self.storage
    }

    pub(super) fn attributes(&self, i: usize) -> Option<IndexAttributes> {
        self.restrictions.as_ref()?.indices.get(&i).copied()
    }

    pub(super) fn accessor(&self, i: usize) -> Option<u32> {
        self.attributes(i)?.accessor
    }

    pub(super) fn enumerable(&self, i: usize) -> bool {
        self.attributes(i).is_none_or(|a| a.enumerable)
    }

    pub(super) fn define(
        &mut self,
        index: usize,
        value: u64,
        attrs: IndexAttributes,
    ) -> Result<(), String> {
        if attrs.accessor.is_some() {
            self.guard_inherited_elements();
        }
        self.write(index, value)?;
        if attrs.writable && attrs.enumerable && attrs.configurable {
            if let Some(limits) = &mut self.restrictions {
                limits.indices.remove(&index);
            }
        } else {
            self.restrictions().indices.insert(index, attrs);
        }
        Ok(())
    }

    pub(super) fn can_put(&self, i: usize, value: u64) -> bool {
        let Some(r) = &self.restrictions else {
            return true;
        };
        let present = self.accessor(i).is_some() || self.element(i).is_some_and(|v| v != 0);
        if value == 0 {
            !present
                || (r.level < Integrity::Sealed && r.indices.get(&i).is_none_or(|a| a.configurable))
        } else if present {
            r.level < Integrity::Frozen && r.indices.get(&i).is_none_or(|a| a.writable)
        } else {
            r.level == Integrity::Extensible && (i < self.len() || !r.readonly_length)
        }
    }

    pub(super) fn resize(&mut self, requested: usize) -> Result<bool, String> {
        let mut len = requested;
        let prev = self.len();
        let kind = self.kind();
        if let Some(r) = &mut self.restrictions {
            if r.readonly_length {
                return Ok(false);
            }
            if len < prev {
                let sealed = r.level >= Integrity::Sealed;
                if sealed
                    && let Some(last) = self.storage[len + 1..=prev]
                        .iter()
                        .rposition(|&v| kind.boxed(v) != 0)
                {
                    len += last + 1;
                }
                if let Some((&last, _)) = r
                    .indices
                    .range(len..)
                    .rev()
                    .find(|(_, a)| sealed || !a.configurable)
                {
                    len = last + 1;
                }
                r.indices.retain(|&i, _| i < len);
            }
        }
        self.reserve(len)?;
        let hole = self.kind().hole();
        self.storage[1..][len.min(prev)..len.max(prev)].fill(hole);
        self.storage[0] = self.storage[0] & !0xffff_ffff | len as u64;
        Ok(len == requested)
    }

    pub(super) fn kind(&self) -> Kind {
        // Inline stores can widen the indexing mode without entering Rust.
        match (self.cell.header.bits() >> 32) & 0x0f {
            5 => Kind::Int32,
            7 => Kind::Double,
            _ => Kind::Boxed,
        }
    }

    pub(super) fn element(&self, index: usize) -> Option<u64> {
        (index < self.len()).then(|| self.kind().boxed(self.storage[index + 1]))
    }

    pub(super) fn elements(&self) -> impl ExactSizeIterator<Item = u64> + '_ {
        let kind = self.kind();
        self.storage[1..=self.len()]
            .iter()
            .map(move |&raw| kind.boxed(raw))
    }

    pub(super) fn reserve(&mut self, needed: usize) -> Result<(), String> {
        if needed > MAX_VECTOR_LENGTH {
            return Err("Array exceeds the AOT contiguous storage limit.".into());
        }
        let capacity = self.storage.len() - 1;
        if needed <= capacity {
            return Ok(());
        }
        let next = (needed.max(capacity + capacity / 2) | 1).min(MAX_VECTOR_LENGTH);
        self.storage
            .words
            .try_reserve_exact(next - capacity)
            .map_err(|_| "Cannot grow AOT array storage.")?;
        self.storage
            .words
            .resize(self.storage.header + next + 1, self.kind().hole());
        self.storage[0] = (next as u64) << 32 | self.len() as u64;
        self.cell.butterfly = self.storage.as_mut_ptr().wrapping_add(1);
        Ok(())
    }

    pub(super) fn set_len(&mut self, len: usize) -> Result<(), String> {
        if self.resize(len)? {
            Ok(())
        } else {
            Err("Cannot change the array length because of a read-only length or a non-configurable index.".into())
        }
    }

    fn widen(&mut self, kind: Kind) {
        let old = self.kind();
        if old == kind {
            return;
        }
        for slot in &mut self.storage[1..] {
            *slot = kind.encode(old.boxed(*slot));
        }
        self.cell.header = kind.header();
        if let Some(limits) = &self.restrictions {
            self.cell.header.guard_indexed_writes(true);
            if limits.custom_prototype {
                self.cell.header.guard_inherited_reads();
            }
        }
    }

    pub(super) fn widen_to_double(&mut self) {
        if self.kind() == Kind::Int32 {
            self.widen(Kind::Double);
        }
    }

    pub(super) fn prepare_copy(&mut self, source: Kind, first: u64) {
        if self.kind() == Kind::Int32
            && (source == Kind::Double
                || (source == Kind::Boxed && first != 0 && first < TAG_NUMBER))
        {
            self.widen(source);
        }
    }

    pub(crate) fn put(&mut self, index: usize, value: u64) -> Result<(), String> {
        if !self.can_put(index, value) {
            return Err("Cannot change a restricted array index.".into());
        }
        if value == 0
            && let Some(limits) = &mut self.restrictions
        {
            limits.indices.remove(&index);
        }
        self.write(index, value)
    }

    fn write(&mut self, index: usize, value: u64) -> Result<(), String> {
        if index >= self.len() {
            self.set_len(index.saturating_add(1))?;
        }
        let kind = self.kind().including(value);
        self.widen(kind);
        self.storage[1 + index] = kind.encode(value);
        Ok(())
    }

    pub(super) fn reverse(&mut self) -> Result<(), String> {
        let len = self.len();
        if self.restrictions.is_some() {
            for i in 0..len / 2 {
                let j = len - i - 1;
                let left = self.kind().boxed(self.storage[i + 1]);
                let right = self.kind().boxed(self.storage[j + 1]);
                self.put(i, right)?;
                self.put(j, left)?;
            }
            return Ok(());
        }
        self.storage[1..=len].reverse();
        Ok(())
    }

    pub(super) fn replace(
        &mut self,
        at: usize,
        remove: usize,
        items: &[u64],
    ) -> Result<(), String> {
        let len = self.len();
        if at > len || remove > len - at {
            return Err("Invalid array replacement range.".into());
        }
        let end = len - remove + items.len();
        debug_assert!(self.allows_bulk_writes());
        if end > len {
            self.set_len(end)?;
        }
        if remove != items.len() {
            self.storage[1..].copy_within(at + remove..len, at + items.len());
        }
        if end < len {
            self.set_len(end)?;
        }
        let kind = items.iter().copied().fold(self.kind(), Kind::including);
        self.widen(kind);
        for (out, &item) in self.storage[at + 1..].iter_mut().zip(items) {
            *out = kind.encode(item);
        }
        Ok(())
    }

    pub(super) fn address(&self) -> u64 {
        std::ptr::from_ref(&*self.cell) as u64
    }

    pub(super) fn values(&self) -> &[u64] {
        // A subnormal double's raw bits can coincide with a live cell address.
        if self.kind() == Kind::Boxed {
            &self.storage[1..=self.len()]
        } else {
            &[]
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<ArrayCell>() + self.storage.words.capacity() * size_of::<u64>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redjs::webapi::util::{enc_f64, enc_i32, is_cell, NULL, TRUE, UNDEF};

    #[test]
    fn boxed_elements_follow_the_indexing_header() {
        let values = [enc_i32(-17), enc_f64(-0.), UNDEF, NULL, TRUE];
        let array = Array::new(&values).unwrap();
        let address = array.address();
        let moved = Box::new(array);
        assert!(is_cell(address));
        assert_eq!(moved.address(), address);
        assert_eq!(
            moved.cell.butterfly.cast_const(),
            moved.storage[1..].as_ptr()
        );
        assert_eq!(moved.storage[0], 5 << 32 | 5);
        assert_eq!(moved.values(), values);
    }

    #[test]
    fn template_raw_precedes_the_indexing_header() {
        let raw = Array::new(&[TRUE]).unwrap();
        let cooked = Array::template(&[UNDEF], raw.address()).unwrap();
        // SAFETY: the template reserves one property slot before its indexing header.
        assert_eq!(unsafe { *cooked.cell.butterfly.sub(2) }, raw.address());
        assert_eq!(cooked.values(), [UNDEF]);
        assert_eq!(cooked.len(), 1);
    }

    #[test]
    fn inline_append_updates_the_visible_length() {
        let array = Array::new(&[]).unwrap();
        assert_eq!(array.storage[0], 5 << 32);
        assert!(array.values().is_empty());
        let butterfly = array.cell.butterfly;
        // SAFETY: the empty array owns five writable slots and the preceding indexing header.
        unsafe {
            butterfly.write(UNDEF);
            butterfly.cast::<u32>().sub(2).write(1);
        }
        assert_eq!(array.values(), [UNDEF]);
        assert_eq!(array.storage[0], 5 << 32 | 1);
        assert_eq!(&array.storage[2..], &[0; 4]);
    }

    #[test]
    fn growth_widens_numeric_storage_and_preserves_holes() {
        let mut a = Array::literal(Kind::Int32, &[enc_i32(42)], 1).unwrap();
        assert_eq!(a.element(0), Some(enc_i32(42)));
        assert_eq!(a.element(usize::MAX), None);
        let address = a.address();
        a.put(3, enc_f64(-0.)).unwrap();
        assert_eq!(a.kind(), Kind::Double);
        assert!(a.values().is_empty());
        assert_eq!(a.element(2), Some(0));
        assert_eq!(a.element(3), Some(enc_f64(-0.)));
        assert!(f64::from_bits(a.storage[3]).is_nan());
        a.put(17, TRUE).unwrap();
        assert_eq!(a.kind(), Kind::Boxed);
        assert_eq!(a.address(), address);
        assert_eq!(a.cell.butterfly.cast_const(), a.storage[1..].as_ptr());
        assert_eq!(&a.values()[..4], &[enc_i32(42), 0, 0, enc_f64(-0.)]);
        a.set_len(3).unwrap();
        assert_eq!(a.element(3), None);
        a.set_len(18).unwrap();
        assert!(a.values()[3..].iter().all(|v| *v == 0));
        assert!(a.put(usize::MAX, UNDEF).is_err());
        assert_eq!(a.len(), 18);
    }

    #[test]
    fn returning_to_inline_writes_keeps_descriptor_guards() {
        let mut a = Array::new(&[TRUE]).unwrap();
        let original = a.cell.header.bits();
        a.track_indexed_writes(true);
        assert_ne!(a.cell.header.bits(), original);
        a.track_indexed_writes(false);
        assert_eq!(a.cell.header.bits(), original);
        a.track_indexed_writes(true);
        a.restrict(Integrity::Frozen);
        let restricted = a.cell.header.bits();
        a.track_indexed_writes(false);
        assert_eq!(a.cell.header.bits(), restricted);
        assert!(a.put(0, NULL).is_err());
    }

    #[test]
    fn raw_doubles_are_never_gc_edges_and_nan_is_preserved() {
        let address = 0x1234_5678;
        let number = enc_f64(f64::from_bits(address));
        let mut a = Array::literal(Kind::Double, &[number], 3).unwrap();
        assert_eq!(a.storage[1], address);
        assert!(a.values().is_empty());
        a.put(2, enc_f64(f64::NAN)).unwrap();
        assert_eq!(a.values(), &[number, 0, enc_f64(f64::NAN)]);
    }
}
