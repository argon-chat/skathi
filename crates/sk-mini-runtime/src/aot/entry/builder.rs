use super::{
    operations::calls, Calls, Header, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::op;
use crate::aot::string::FlatString;
use std::collections::HashMap;
use std::mem::MaybeUninit;

mod heap;
pub(crate) use heap::Storage;

type InstancePtr = *const *const RuntimeTable;
type Owners = HashMap<(usize, usize), Vec<u16>>;
const CAPACITY: usize = 128;
const SLACK: usize = 16;
const INVALID: &str = "Invalid AOT stack string builder.";
const TOO_LONG: &str = "AOT string builder exceeds the string length limit.";

// Only the first three words are initialized by StackStringBuilderBegin.
#[repr(C)]
struct Record {
    saved: usize,
    limit: usize,
    origin: usize,
    reserved: [MaybeUninit<usize>; 2],
    buffer: [MaybeUninit<u8>; CAPACITY + SLACK],
}

const _: () = {
    assert!(std::mem::offset_of!(Record, buffer) == 40);
    assert!(size_of::<Record>() == 184);
};

struct Builder<'a> {
    record: &'a mut Record,
    key: (usize, usize),
    used: usize,
    capacity: usize,
}

impl<'a> Builder<'a> {
    fn open(
        record: &'a mut Record,
        cursor: usize,
        owners: &mut Owners,
        depth: usize,
    ) -> Result<Self, String> {
        let key = (depth, std::ptr::from_mut(record).addr());
        let base = record.buffer.as_ptr().addr();
        let capacity = record
            .limit
            .checked_sub(base)
            .filter(|&n| n <= CAPACITY)
            .ok_or(INVALID)?;
        let used = cursor
            .checked_sub(base)
            .filter(|&n| n <= capacity + SLACK)
            .ok_or(INVALID)?;
        if capacity == CAPACITY {
            owners.remove(&key);
        } else if owners.get(&key).ok_or(INVALID)?.len() != base.wrapping_sub(record.origin) {
            return Err(INVALID.into());
        }
        Ok(Self {
            record,
            key,
            used,
            capacity,
        })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the stub advanced the cursor over initialized Latin-1 bytes only.
        // open checked the cursor against both capacity and the 16-byte write allowance.
        unsafe { std::slice::from_raw_parts(self.record.buffer.as_ptr().cast(), self.used) }
    }

    fn append(
        &mut self,
        owners: &mut Owners,
        units: impl ExactSizeIterator<Item = u16> + Clone,
        leaf: bool,
    ) -> Result<u64, String> {
        let base = self.record.buffer.as_ptr().addr();
        if self.used + units.len() <= self.capacity && units.clone().all(|u| u <= 255) {
            let end = self.used + units.len();
            for (dest, unit) in self.record.buffer[self.used..end].iter_mut().zip(units) {
                dest.write(unit as u8);
            }
            self.record.saved = base + end;
            return Ok(self.record.saved as u64);
        }
        if leaf {
            // The wide-string probe retries via StackStringBuilderAppend on a miss.
            return Ok(0);
        }
        let prefix = owners.entry(self.key).or_default();
        let added = self.used + units.len();
        if prefix.len() + added > i32::MAX as usize {
            return Err(TOO_LONG.into());
        }
        prefix
            .try_reserve(added)
            .map_err(|_| "Cannot grow the AOT string builder.")?;
        prefix.extend(self.bytes().iter().copied().map(u16::from));
        prefix.extend(units);
        // JIT length is cursor - origin. A limit distinct from buffer + 128
        // prevents inline comparisons and one-byte finishes from skipping the prefix.
        self.record.limit = base + (CAPACITY - 1).min(i32::MAX as usize - prefix.len());
        self.record.origin = base.wrapping_sub(prefix.len());
        self.record.saved = base;
        Ok(base as u64)
    }

    fn execute(&mut self, c: &mut Calls<'_>, op: Op) -> Result<u64, String> {
        if self.used > self.capacity && !matches!(op, Op::Grow) {
            return Err(INVALID.into());
        }
        let owners = &mut c.layout.builders;
        match op {
            Op::Grow => self.append(owners, std::iter::empty(), false),
            Op::Unit(unit) => self.append(owners, std::iter::once(unit as u16), false),
            Op::Append(value) | Op::Range(value, _, _) | Op::Wide(value) => {
                if let Some(NativeCell::String(text)) = c.vm.native_cell(value) {
                    let (from, to) = match op {
                        Op::Range(_, from, to)
                            if from < 0 || to < from || to as u32 > text.len() =>
                        {
                            return Err("Invalid AOT string builder range.".into())
                        }
                        Op::Range(_, from, to) => (from as usize, to as usize),
                        _ => (0, text.len() as usize),
                    };
                    self.append(
                        owners,
                        (from..to).map(|i| text.unit(i).unwrap()),
                        matches!(op, Op::Wide(_)),
                    )
                } else if matches!(op, Op::Append(_)) {
                    let units = c.primitive_units(value)?;
                    self.append(&mut c.layout.builders, units.into_iter(), false)
                } else {
                    Err("Expected an AOT string builder string operand.".into())
                }
            }
            Op::String(finish) => {
                let prefix = owners.get(&self.key).map_or(&[][..], Vec::as_slice);
                if prefix.len() + self.used > i32::MAX as usize {
                    return Err(TOO_LONG.into());
                }
                let units = prefix
                    .iter()
                    .copied()
                    .chain(self.bytes().iter().copied().map(u16::from));
                let value = FlatString::from_utf16(Header::string(), units);
                if finish {
                    owners.remove(&self.key);
                }
                Ok(c.vm.alloc_native(NativeCell::String(value))?.bits)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Op {
    Grow,
    Append(u64),
    Unit(u32),
    Range(u64, i32, i32),
    String(bool),
    Wide(u64),
}

unsafe fn run(p: InstancePtr, record: *mut Record, cursor: usize, op: Op) -> OperationResult {
    // SAFETY: invoke pins this table and saves the high end of the current native frame.
    let (c, top) = unsafe { (calls(p), (**p).return_stack.addr()) };
    let bottom = std::ptr::addr_of!(op).addr();
    let address = record.addr();
    let result = if address > bottom
        && record.is_aligned()
        && top
            .checked_sub(address)
            .is_some_and(|room| room >= size_of::<Record>())
    {
        // SAFETY: the image allocated this aligned record in its suspended stack frame.
        let record = unsafe { &mut *record };
        Builder::open(record, cursor, &mut c.layout.builders, c.depth)
            .and_then(|mut b| b.execute(c, op))
    } else {
        Err(INVALID.into())
    };
    let value = result.unwrap_or_else(|e| {
        c.layout.builders.remove(&(c.depth, address));
        c.fail(e)
    });
    OperationResult {
        value,
        exception: 0,
    }
}

macro_rules! operation {
    ($name:ident, $op:expr $(, $arg:ident:$ty:ty)*) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(p:InstancePtr,record:*mut Record,cursor:usize,$($arg:$ty),*) -> OperationResult {
            // SAFETY: the synchronous builder operation owns the live frame record.
            unsafe{run(p,record,cursor,$op)}
        }
    };
}
operation!(grow, Op::Grow);
operation!(append,Op::Append(value),value:u64);
operation!(unit,Op::Unit(value),value:u32);
operation!(range,Op::Range(value,start,end),value:u64,start:i32,end:i32);
operation!(snapshot, Op::String(false));
operation!(finish,Op::String(true),_key:u32);

#[skathi_macros::aot_fn]
unsafe fn discard(p: InstancePtr, record: *mut Record) {
    // SAFETY: the frame is live. Discard only drops its owned prefix.
    let c = unsafe { calls(p) };
    c.layout.builders.remove(&(c.depth, record.addr()));
}

#[skathi_macros::aot_fn]
unsafe fn wide(p: InstancePtr, record: *mut Record, cursor: usize, string: u64) -> u64 {
    // SAFETY: this leaf only tries to copy an existing string into the live record.
    unsafe { run(p, record, cursor, Op::Wide(string)) }.value
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    heap::install(slots);
    slots[op::STACK_STRING_BUILDER_GROW] = grow as *const ();
    slots[op::STACK_STRING_BUILDER_APPEND] = append as *const ();
    slots[op::STACK_STRING_BUILDER_APPEND_CODE_UNIT] = unit as *const ();
    slots[op::STACK_STRING_BUILDER_APPEND_STRING_RANGE] = range as *const ();
    slots[op::STACK_STRING_BUILDER_TO_STRING] = snapshot as *const ();
    slots[op::STACK_STRING_BUILDER_FINISH] = finish as *const ();
    slots[op::STACK_STRING_BUILDER_DISCARD] = discard as *const ();
    slots[op::STACK_STRING_BUILDER_APPEND_WIDE] = wide as *const ();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{entry::tests::fixture, Value};

    #[test]
    fn overrun_slack_is_flushed_once_and_cursor_bounds_are_checked() {
        let mut record = Record {
            saved: 0,
            limit: 0,
            origin: 0,
            reserved: [MaybeUninit::uninit(); 2],
            buffer: [MaybeUninit::new(b'a'); CAPACITY + SLACK],
        };
        let base = record.buffer.as_ptr().addr();
        record.limit = base + CAPACITY;
        record.origin = base;
        let mut owners = Owners::new();
        for invalid in [base - 1, base + CAPACITY + SLACK + 1] {
            assert!(Builder::open(&mut record, invalid, &mut owners, 1).is_err());
        }
        let mut builder =
            Builder::open(&mut record, base + CAPACITY + SLACK, &mut owners, 1).unwrap();
        let key = builder.key;
        assert_eq!(
            builder
                .append(&mut owners, std::iter::empty(), false)
                .unwrap(),
            base as u64
        );
        assert_eq!(owners[&key], vec![b'a' as u16; CAPACITY + SLACK]);
        let mut builder = Builder::open(&mut record, base, &mut owners, 1).unwrap();
        assert_eq!(
            builder
                .append(&mut owners, [0xd83e, 0xdd80].into_iter(), true)
                .unwrap(),
            0
        );
        builder
            .append(&mut owners, [0xd83e, 0xdd80].into_iter(), false)
            .unwrap();
        assert_eq!(record.saved - record.origin, CAPACITY + SLACK + 2);
        assert_eq!(&owners[&key][CAPACITY + SLACK..], &[0xd83e, 0xdd80]);
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn loop_reuses_stack_tail_across_grows_and_utf16_appends() {
        fixture(
            r#"(a:string,n:number){let out="";for(let i=0;i<n;++i){out+="["+a+"]";}return out;}"#,
            |m, f| {
                assert!([120, 121, 125, 544]
                    .into_iter()
                    .all(|slot| m.image.uses(slot)));
                let long = "long".repeat(80);
                for (s, n) in [
                    ("", 0),
                    ("a", 2),
                    ("é", 85),
                    ("🦀я", 47),
                    (long.as_str(), 3),
                ] {
                    let part = m.string(s).unwrap();
                    // SAFETY: this bounded loop writes a stack builder and returns a flat string.
                    let output = unsafe { m.call(f, &[part, Value::number(n as f64)]) }.unwrap();
                    m.collect(true);
                    assert_eq!(m.text(&output).unwrap(), format!("[{s}]").repeat(n));
                    assert!(m.layout.builders.is_empty());
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn snapshot_preserves_appended_ranges_and_code_units() {
        fixture(
            r#"(a:string,n:number) {
                let out="";
                for(let i=0;i<n;++i){
                    out+="["+a.slice(1,3)+"]";
                    if(out.includes("z")) return out;
                    out+=String.fromCharCode(0x410+i);
                }
                return out;
            }"#,
            |m, f| {
                assert!([122, 123, 124, 125]
                    .into_iter()
                    .all(|slot| m.image.uses(slot)));
                for (s, expected) in [("x🦀q", "[🦀]А[🦀]Б[🦀]В"), ("xzzz", "[zz]")] {
                    let part = m.string(s).unwrap();
                    // SAFETY: this three-iteration loop only reads the checked substring range.
                    let result = unsafe { m.call(f, &[part, Value::number(3.)]) }.unwrap();
                    assert_eq!(m.text(&result).unwrap(), expected);
                    assert!(m.layout.builders.is_empty());
                }
            },
        );
    }
}
