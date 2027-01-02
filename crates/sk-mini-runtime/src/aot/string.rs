use super::{cell::Header, ENTRY_COUNT};
use crate::aot::abi::op;
use std::borrow::Cow;
use std::mem::offset_of;

mod leaf;
pub(crate) use leaf::find_units;

const BUFFER_OWNED: u32 = 1;
const IS_8_BIT: u32 = 1 << 2;
const ONE_REF: u32 = 2;

#[repr(C, align(16))]
struct JSString {
    header: Header,
    value: Box<StringImpl>,
}

#[repr(C)]
struct StringImpl {
    ref_count: u32,
    length: u32,
    data: *const u8,
    hash_and_flags: u32,
}

const _: () = {
    assert!(size_of::<JSString>() == 16);
    assert!(offset_of!(JSString, value) == 8);
    assert!(size_of::<StringImpl>() == 24);
    assert!(offset_of!(StringImpl, length) == 4);
    assert!(offset_of!(StringImpl, data) == 8);
    assert!(offset_of!(StringImpl, hash_and_flags) == 16);
};

enum Characters {
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

pub(crate) struct FlatString {
    cell: super::cage::Local<JSString>,
    characters: Characters,
}

impl FlatString {
    pub(super) fn new(header: Header, text: &str) -> Self {
        Self::from_utf16(header, text.encode_utf16())
    }

    pub(super) fn from_utf16(header: Header, units: impl Iterator<Item = u16> + Clone) -> Self {
        let characters = if units.clone().all(|u| u <= 0xff) {
            Characters::Latin1(units.map(|u| u as u8).collect())
        } else {
            Characters::Utf16(units.collect())
        };
        let (length, data, flags) = match &characters {
            Characters::Latin1(s) => (s.len(), s.as_ptr(), IS_8_BIT),
            Characters::Utf16(s) => (s.len(), s.as_ptr().cast(), 0),
        };
        assert!(length <= i32::MAX as usize);
        let value = Box::new(StringImpl {
            ref_count: ONE_REF,
            length: length as u32,
            data,
            hash_and_flags: BUFFER_OWNED | flags,
        });
        Self {
            cell: super::cage::Local::new(JSString { header, value }),
            characters,
        }
    }

    pub(super) fn address(&self) -> u64 {
        std::ptr::from_ref(&*self.cell) as u64
    }

    pub(super) fn implementation(&self) -> u64 {
        std::ptr::from_ref(&*self.cell.value) as u64
    }

    pub(super) fn hash_and_flags(&self) -> u32 {
        self.cell.value.hash_and_flags
    }

    pub(super) fn characters(&self) -> (u64, bool) {
        (
            self.cell.value.data as u64,
            self.cell.value.hash_and_flags & IS_8_BIT != 0,
        )
    }

    pub(super) fn len(&self) -> u32 {
        self.cell.value.length
    }

    pub(super) fn substring(&self, from: i32, to: i32) -> Option<Self> {
        let range = from as usize..to as usize;
        Some(match &self.characters {
            Characters::Latin1(s) => Self::from_utf16(
                Header::string(),
                s.get(range)?.iter().copied().map(u16::from),
            ),
            Characters::Utf16(s) => {
                Self::from_utf16(Header::string(), s.get(range)?.iter().copied())
            }
        })
    }

    pub(super) fn unit(&self, index: usize) -> Option<u16> {
        match &self.characters {
            Characters::Latin1(s) => s.get(index).copied().map(u16::from),
            Characters::Utf16(s) => s.get(index).copied(),
        }
    }

    pub(super) fn ascii(&self) -> Option<&str> {
        match &self.characters {
            Characters::Latin1(s) if s.is_ascii() => std::str::from_utf8(s).ok(),
            _ => None,
        }
    }

    pub(super) fn try_text(&self) -> Option<Cow<'_, str>> {
        if let Some(text) = self.ascii() {
            return Some(Cow::Borrowed(text));
        }
        match &self.characters {
            Characters::Latin1(s) => Some(Cow::Owned(s.iter().copied().map(char::from).collect())),
            Characters::Utf16(s) => String::from_utf16(s).ok().map(Cow::Owned),
        }
    }

    pub(crate) fn wide(&self) -> Option<&[u16]> {
        match &self.characters {
            Characters::Latin1(_) => None,
            Characters::Utf16(s) => Some(s),
        }
    }

    pub(super) fn bytes(&self) -> usize {
        size_of::<JSString>()
            + size_of::<StringImpl>()
            + match &self.characters {
                Characters::Latin1(s) => s.capacity(),
                Characters::Utf16(s) => s.capacity() * 2,
            }
    }

    pub(crate) fn to_string_lossy(&self) -> String {
        match &self.characters {
            Characters::Latin1(s) => s.iter().copied().map(char::from).collect(),
            Characters::Utf16(s) => String::from_utf16_lossy(s),
        }
    }
}

impl StringImpl {
    unsafe fn units(&self) -> impl Iterator<Item = u16> + '_ {
        let narrow = self.hash_and_flags & IS_8_BIT != 0;
        (0..self.length as usize).map(move |i| {
            // SAFETY: the two leaf operations receive resolved StringImpls with
            // length readable units of the designated width for the whole call.
            unsafe {
                if narrow {
                    u16::from(*self.data.add(i))
                } else {
                    *self.data.cast::<u16>().add(i)
                }
            }
        })
    }
}

#[skathi_macros::aot_fn]
unsafe fn compare(a: &StringImpl, b: &StringImpl) -> i64 {
    // SAFETY: the AOT stub handles ropes before passing the two flat strings.
    unsafe { a.units().cmp(b.units()) as i64 }
}

#[skathi_macros::aot_fn]
unsafe fn equal(a: &StringImpl, b: &StringImpl) -> usize {
    // SAFETY: both operations take the same resolved StringImpl pointers.
    usize::from(a.length == b.length && unsafe { compare(a, b) } == 0)
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    leaf::install(slots);
    slots[op::STRING_IMPLS_ARE_EQUAL] = equal as *const ();
    slots[op::COMPARE_STRING_IMPLS] = compare as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_strings_keep_their_cells_and_code_units_when_moved() {
        for (text, narrow) in [("", true), ("é\0ÿ", true), ("Ā🦀", false)] {
            let s = FlatString::new(Header::string(), text);
            let address = s.address();
            let moved = Box::new(s);
            assert_eq!(address, moved.address());
            assert_eq!(address & 15, 0);
            let value = &moved.cell.value;
            assert_eq!(value.hash_and_flags & IS_8_BIT != 0, narrow);
            assert_eq!(value.length as usize, text.encode_utf16().count());
            // SAFETY: moved owns both the StringImpl and its backing buffer.
            assert!(unsafe { value.units() }.eq(text.encode_utf16()));
            assert_eq!(moved.to_string_lossy(), text);
        }
    }

    #[test]
    fn comparison_uses_unsigned_utf16_units_including_lone_surrogates() {
        let a = FlatString::new(Header::string(), "ÿ");
        let b = FlatString::from_utf16(Header::string(), [0xd800].into_iter());
        let c = FlatString::new(Header::string(), "🦀");
        let d = FlatString::new(Header::string(), "\u{e000}");
        let e = FlatString::new(Header::string(), "ÿ");
        assert_eq!(b.to_string_lossy(), "\u{fffd}");
        // SAFETY: all five flat strings own their buffers for the duration of the calls.
        unsafe {
            assert_eq!(equal(&a.cell.value, &e.cell.value), 1);
            assert_eq!(equal(&a.cell.value, &b.cell.value), 0);
            assert_eq!(compare(&a.cell.value, &b.cell.value), -1);
            assert_eq!(compare(&b.cell.value, &c.cell.value), -1);
            assert_eq!(compare(&d.cell.value, &c.cell.value), 1);
        }
    }
}
