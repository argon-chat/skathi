use super::{
    calls, op, Calls, FlatString, Header, InstancePtr, NativeCell, OperationResult, ENTRY_COUNT,
    TOO_LONG,
};
use crate::aot::{
    cage::Local,
    entry::{arrays, numbers},
};
use std::mem::offset_of;

const INVALID: &str = "Invalid AOT string builder.";
const GROW_FAILED: &str = "Cannot grow the AOT string builder.";
const MAX_LENGTH: usize = i32::MAX as usize;
const INITIAL_CAPACITY: usize = 4096;

// Generated code writes Latin-1 directly and computes length as position + outside.
#[repr(C)]
struct Record {
    header: Header,
    characters: *mut u8,
    position: u32,
    limit: u32,
    outside: u32,
    reserved: [u32; 7],
    next_free: u64,
    last_string: u64,
    last_length: u32,
}

const _: () = {
    assert!(offset_of!(Record, characters) == 8);
    assert!(offset_of!(Record, position) == 16);
    assert!(offset_of!(Record, limit) == 20);
    assert!(offset_of!(Record, outside) == 24);
    assert!(offset_of!(Record, next_free) == 56);
    assert!(offset_of!(Record, last_string) == 64);
    assert!(offset_of!(Record, last_length) == 72);
};

pub(crate) struct Storage {
    record: Local<Record>,
    prefix: Vec<u16>,
    tail: Vec<u8>,
}

impl Storage {
    fn new() -> Self {
        let mut tail = vec![0; INITIAL_CAPACITY];
        let record = Local::new(Record {
            header: Header::enumerator(),
            characters: tail.as_mut_ptr(),
            position: 0,
            limit: INITIAL_CAPACITY as u32,
            outside: 0,
            reserved: [0; 7],
            next_free: 0,
            last_string: 0,
            last_length: 0,
        });
        Self {
            record,
            prefix: Vec::new(),
            tail,
        }
    }

    pub(crate) fn address(&self) -> u64 {
        std::ptr::from_ref(&*self.record) as u64
    }

    pub(crate) fn publish(&mut self) -> u64 {
        std::ptr::from_mut(&mut *self.record) as u64
    }

    pub(crate) fn bytes(&self) -> usize {
        size_of::<Record>() + self.tail.capacity() + self.prefix.capacity() * size_of::<u16>()
    }

    fn sync_limit(&mut self) {
        self.record.outside = self.prefix.len() as u32;
        self.record.limit = self.tail.len().min(MAX_LENGTH - self.prefix.len()) as u32;
    }

    fn reserve(&mut self, length: usize) -> Result<u64, String> {
        let start = self.record.position as usize;
        if length > MAX_LENGTH - self.prefix.len() - start {
            return Err(TOO_LONG.into());
        }
        // AOT may issue a final word-sized write. It commits the logical length separately.
        let end = start + length.next_multiple_of(size_of::<u64>());
        if end > self.tail.len() {
            self.tail
                .try_reserve(end - self.tail.len())
                .map_err(|_| GROW_FAILED)?;
            self.tail.resize(self.tail.capacity(), 0);
            self.record.characters = self.tail.as_mut_ptr();
            self.sync_limit();
        }
        Ok(self.record.characters.wrapping_add(start) as u64)
    }

    fn append(&mut self, units: &[u16]) -> Result<(), String> {
        let start = self.record.position as usize;
        if units.iter().all(|&u| u <= 255) {
            self.reserve(units.len())?;
            for (dest, &unit) in self.tail[start..].iter_mut().zip(units) {
                *dest = unit as u8;
            }
            self.record.position += units.len() as u32;
        } else {
            if units.len() > MAX_LENGTH - self.prefix.len() - start {
                return Err(TOO_LONG.into());
            }
            self.prefix
                .try_reserve(start + units.len())
                .map_err(|_| GROW_FAILED)?;
            self.prefix
                .extend(self.tail[..start].iter().copied().map(u16::from));
            self.prefix.extend_from_slice(units);
            self.record.position = 0;
            self.sync_limit();
        }
        Ok(())
    }

    fn roll_back(&mut self, checkpoint: u32) -> Result<(), String> {
        if checkpoint > self.record.outside + self.record.position {
            return Err("Invalid AOT string builder checkpoint.".into());
        }
        self.record.position = checkpoint.saturating_sub(self.record.outside);
        self.prefix.truncate(checkpoint as usize);
        self.sync_limit();
        Ok(())
    }

    fn snapshot(&self) -> FlatString {
        let bytes = &self.tail[..self.record.position as usize];
        let units = self
            .prefix
            .iter()
            .copied()
            .chain(bytes.iter().copied().map(u16::from));
        FlatString::from_utf16(Header::string(), units)
    }

    fn discard(&mut self) {
        self.prefix = Vec::new();
        self.tail = Vec::new();
        self.record.characters = std::ptr::null_mut();
        self.record.position = 0;
        self.sync_limit();
    }
}

fn update<T>(
    c: &mut Calls<'_>,
    builder: u64,
    f: impl FnOnce(&mut Storage) -> Result<T, String>,
) -> Result<T, String> {
    let Some(NativeCell::StringBuilder(storage)) = c.vm.native_cell_mut(builder) else {
        return Err(INVALID.into());
    };
    if storage.record.characters.is_null() || storage.record.position > storage.record.limit {
        return Err(INVALID.into());
    }
    let before = storage.bytes();
    let result = f(storage);
    let growth = storage.bytes().saturating_sub(before);
    c.vm.native_charge(growth);
    result
}

#[skathi_macros::aot_fn]
unsafe fn begin(p: InstancePtr) -> u64 {
    // SAFETY: the allocating image holds its current instance.
    let c = unsafe { calls(p) };
    c.vm.alloc_native(NativeCell::StringBuilder(Box::new(Storage::new())))
        .map(|v| v.bits)
        .unwrap_or_else(|e| c.fail(e))
}

fn append_units(c: &mut Calls<'_>, builder: u64, units: Result<Vec<u16>, String>) -> u64 {
    if let Err(e) = units.and_then(|units| update(c, builder, |b| b.append(&units))) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn append(p: InstancePtr, builder: u64, count: u32, parts: *const u64) -> u64 {
    // SAFETY: the image spills count boxed primitives in the current frame.
    let c = unsafe { calls(p) };
    let units = unsafe { arrays::arguments(count, parts) }.and_then(|parts| {
        // A failed conversion must leave the entire append uncommitted.
        let mut units = Vec::new();
        for &v in parts {
            let part = c.primitive_units(v)?;
            if part.len() > MAX_LENGTH - units.len() {
                return Err(TOO_LONG.into());
            }
            units.try_reserve(part.len()).map_err(|_| GROW_FAILED)?;
            units.extend(part);
        }
        Ok(units)
    });
    append_units(c, builder, units)
}

fn range_units(c: &Calls<'_>, value: u64, range: Option<(i32, i32)>) -> Result<Vec<u16>, String> {
    let Some(NativeCell::String(s)) = c.vm.native_cell(value) else {
        return Err("Expected an AOT string builder string operand.".into());
    };
    let (from, to) = range.unwrap_or((0, s.len() as i32));
    if from < 0 || to < from || to as u32 > s.len() {
        return Err("Invalid AOT string builder range.".into());
    }
    Ok((from as usize..to as usize)
        .map(|i| s.unit(i).unwrap())
        .collect())
}

#[skathi_macros::aot_fn]
unsafe fn append_string(p: InstancePtr, builder: u64, value: u64) -> u64 {
    // SAFETY: the frame roots the input string and builder.
    let c = unsafe { calls(p) };
    append_units(c, builder, range_units(c, value, None))
}

#[skathi_macros::aot_fn]
unsafe fn append_range(p: InstancePtr, builder: u64, value: u64, from: i32, to: i32) -> u64 {
    // SAFETY: the frame roots the string while the UTF-16 range is copied.
    let c = unsafe { calls(p) };
    append_units(c, builder, range_units(c, value, Some((from, to))))
}

#[skathi_macros::aot_fn]
unsafe fn radix(p: InstancePtr, builder: u64, number: f64, radix: i32) -> u64 {
    // SAFETY: the image supplies an unboxed number and radix.
    let c = unsafe { calls(p) };
    let units = numbers::radix_string(number, radix).map(|s| s.encode_utf16().collect());
    append_units(c, builder, units)
}

#[skathi_macros::aot_fn]
unsafe fn reserve(p: InstancePtr, builder: u64, size: usize) -> OperationResult {
    // SAFETY: the calling stub commits its writes before making another operation call.
    let c = unsafe { calls(p) };
    let value = update(c, builder, |b| b.reserve(size)).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn roll_back(p: InstancePtr, builder: u64, checkpoint: u32) {
    // SAFETY: a checkpoint belongs to this live builder.
    let c = unsafe { calls(p) };
    if let Err(e) = update(c, builder, |b| b.roll_back(checkpoint)) {
        c.fail(e);
    }
}

#[skathi_macros::aot_fn]
unsafe fn string<const FINISH: bool>(p: InstancePtr, builder: u64, _key: u32) -> OperationResult {
    // SAFETY: the image roots the builder until this operation returns its independent string.
    let c = unsafe { calls(p) };
    let value = update(c, builder, |b| {
        let text = b.snapshot();
        if FINISH {
            b.discard();
        }
        Ok(text)
    })
    .and_then(|s| c.vm.alloc_native(NativeCell::String(s)))
    .map(|v| v.bits)
    .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn discard(p: InstancePtr, builder: u64) {
    // SAFETY: the image releases this builder after its last use.
    let c = unsafe { calls(p) };
    if let Err(e) = update(c, builder, |b| {
        b.discard();
        Ok(())
    }) {
        c.fail(e);
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::STRING_BUILDER_BEGIN] = begin as *const ();
    slots[op::STRING_BUILDER_APPEND] = append as *const ();
    slots[op::STRING_BUILDER_APPEND_STRING] = append_string as *const ();
    slots[op::STRING_BUILDER_APPEND_STRING_RANGE] = append_range as *const ();
    slots[op::STRING_BUILDER_RESERVE] = reserve as *const ();
    slots[op::STRING_BUILDER_ROLL_BACK] = roll_back as *const ();
    slots[op::STRING_BUILDER_TO_STRING] = string::<false> as *const ();
    slots[op::STRING_BUILDER_FINISH] = string::<true> as *const ();
    slots[op::STRING_BUILDER_DISCARD] = discard as *const ();
    slots[op::APPEND_NUMBER_WITH_RADIX] = radix as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{
            callbacks,
            tests::{compile, fixture},
            Instance,
        },
        Image, Value,
    };
    use redjs::webapi::util::{enc_i32, NULL, TRUE};

    #[test]
    fn reservations_do_not_commit_padding_and_rollback_can_split_a_surrogate_pair() {
        let mut b = Storage::new();
        b.append(&vec![65; INITIAL_CAPACITY - 1]).unwrap();
        let cursor = b.reserve(3).unwrap() as *mut u8;
        // SAFETY: the three requested bytes have a full writable final word.
        unsafe { cursor.write_bytes(b'!', size_of::<u64>()) };
        assert_eq!(b.snapshot().len() as usize, INITIAL_CAPACITY - 1);
        b.record.position += 3;
        assert!(b.snapshot().to_string_lossy().ends_with("A!!!"));
        assert!(b.reserve(usize::MAX).is_err());
        b.roll_back(1).unwrap();
        b.append(&[0xd83e, 0xdd80]).unwrap();
        b.append(&[98, 99]).unwrap();
        let old = b.snapshot();
        b.roll_back(4).unwrap();
        assert_eq!(b.snapshot().to_string_lossy(), "A🦀b");
        b.roll_back(2).unwrap();
        assert_eq!(b.snapshot().unit(1), Some(0xd83e));
        assert!(b.roll_back(3).is_err());
        assert_eq!(old.to_string_lossy(), "A🦀bc");
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn heap_builder_operations_share_one_record() {
        fixture("(){return 0;}", |m, _| {
            let value = m.string("x🦀y").unwrap();
            let mut first = 0;
            let mut discarded = 0;
            // SAFETY: the instance stays pinned and the operation inputs live throughout the frame.
            unsafe { m.context() };
            let bits = callbacks::with_frame(&mut m.vm, |c| {
                c.run_native(|instance| {
                    let p: InstancePtr = instance.cast();
                    let parts = [enc_i32(42), TRUE, NULL];
                    // SAFETY: this frame uses the image's pinned SysV signatures and a live argument buffer.
                    unsafe {
                        let builder = begin(p);
                        append(p, builder, parts.len() as u32, parts.as_ptr());
                        append_range(p, builder, value.bits, 1, 3);
                        first = string::<false>(p, builder, 0).value;
                        append_string(p, builder, value.bits);
                        roll_back(p, builder, 12);
                        let cursor = reserve(p, builder, 1).value as *mut u8;
                        cursor.write(b':');
                        (*(builder as *mut Record)).position += 1;
                        radix(p, builder, -35.5, 2);
                        discarded = begin(p);
                        discard(p, discarded);
                        string::<true>(p, builder, 1).value
                    }
                })
            })
            .unwrap();
            let first = m.vm.native_cells.root(first).unwrap();
            let last = m.vm.native_cells.root(bits).unwrap();
            m.collect(true);
            assert!(m.vm.native_cell(discarded).is_none());
            assert_eq!(m.text(&first).unwrap(), "42truenull🦀");
            assert_eq!(m.text(&last).unwrap(), "42truenull🦀:-100011.1");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn compiled_loop_uses_heap_storage_under_a_handler() {
        fixture(
            r#"(part:string,n:number) {
            let s = "";
            try {
                for(let i=0; i<n; i++) s += "[" + part.slice(1,3) + "]" + i + ",";
            } catch { return s; }
            return s;
        }"#,
            |m, f| {
                for slot in [
                    op::STRING_BUILDER_BEGIN,
                    op::STRING_BUILDER_APPEND,
                    op::STRING_BUILDER_APPEND_STRING,
                    op::STRING_BUILDER_RESERVE,
                    op::STRING_BUILDER_ROLL_BACK,
                    op::STRING_BUILDER_TO_STRING,
                ] {
                    assert!(m.image.uses(slot));
                }
                for (part, count) in [("🦀", 12), ("éx", 2048), ("ab", 0)] {
                    let input = m.string(&format!("a{part}b")).unwrap();
                    // SAFETY: the loop only appends a checked string range and a bounded index.
                    let result =
                        unsafe { m.call(f, &[input, Value::number(count as f64)]) }.unwrap();
                    m.collect(true);
                    let want: String = (0..count).map(|i| format!("[{part}]{i},")).collect();
                    assert_eq!(m.text(&result).unwrap(), want);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn heap_builder_survives_suspension_and_gc() {
        let bytes = compile(
            r#"
            async function work(h:string, part:string, n:number) {
                let text=part;
                try {
                    text=h+part;
                    for(let i=0;i<n;++i) text+=i;
                    await Promise.resolve(0);
                    text+="-";
                    await Promise.resolve(1);
                } finally { globalThis.answer=String(text); }
            }
            work("a","я",3);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::STRING_BUILDER_BEGIN));
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the active instance stays pinned while the saved frame resumes.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            assert!(m.global("answer").is_none());
            m.collect(true);
            redjs::web::checkpoint(g);
        }
        m.after_wave();
        assert!(!m.vm.failed());
        assert!(m.vm.native_cells.suspended.is_empty());
        let answer = m.global("answer").unwrap();
        assert_eq!(m.text(&answer).unwrap(), "aя012-");
    }
}
