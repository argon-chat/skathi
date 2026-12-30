//! Native leaf functions in the application's read-only executable section.

#[cfg(target_arch = "aarch64")]
use super::arm64 as target;
use super::{parse, Args, Isa, Kernel, INPUTS, SLOTS};
#[cfg(target_arch = "x86_64")]
use super::{x64 as target, Formula, Op};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::MaybeUninit;

#[cfg(target_arch = "x86_64")]
pub const ISA: Isa = Isa::Avx2;
#[cfg(target_arch = "aarch64")]
pub const ISA: Isa = Isa::Neon;
const MAGIC: &[u8] = match ISA {
    Isa::Avx2 => b"SKF32\0\x01\0",
    Isa::Neon => b"SKF32\0\x01\x01",
    _ => unreachable!(),
};
const VECTOR: usize = match ISA {
    Isa::Avx2 => 32,
    Isa::Neon => 16,
    _ => unreachable!(),
};
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

/// Emits each live input combination that has no built-in loop.
pub fn build(plans: &str) -> Result<Vec<u8>, &'static str> {
    let mut section = MAGIC.to_vec();
    for source in plans.lines().collect::<BTreeSet<_>>() {
        let invalid = "invalid SIMD kernel plan, rebuild with a matching CLI";
        let mut plan = parse(source).ok_or(invalid)?;
        let kernel = plan.lower().ok_or(invalid)?;
        let builtin = kernel.constants.is_empty()
            && match plan.fold {
                Some(_) => kernel.direct_reduction().is_some(),
                None => kernel.steps.len() <= 1,
            };
        for variant in 0u8..4 {
            let mask = variant << 1;
            if mask & !kernel.live != 0 || (variant == 0 && builtin) {
                continue;
            }
            let body = target::emit_plan(
                plan.lane,
                &plan.code,
                plan.result,
                plan.fold,
                &plan.constants.0,
                mask,
            )
            .ok_or("cannot lower SIMD kernel for this workload")?;
            let size = u16::try_from(body.len()).map_err(|_| "SIMD kernel function too large")?;
            let prefix = if variant == 0 { 0 } else { 2 };
            section.extend_from_slice(&(source.len() as u16 + prefix).to_le_bytes());
            section.extend_from_slice(&size.to_le_bytes());
            if variant != 0 {
                section.extend([b'!', b'0' + variant]);
            }
            section.extend_from_slice(source.as_bytes());
            section.resize(section.len().next_multiple_of(16), 0xcc);
            section.extend_from_slice(&body);
            if section.len() > MAX_BYTES {
                return Err("SIMD kernel image exceeds 32 MiB, reduce the number of kernels");
            }
        }
    }
    if section.len() == MAGIC.len() {
        section.clear();
    }
    Ok(section)
}

fn records(bytes: &[u8]) -> Option<BTreeMap<&str, &[u8]>> {
    if bytes.len() > MAX_BYTES || !bytes.starts_with(MAGIC) {
        return None;
    }
    let mut entries = BTreeMap::new();
    let mut at = MAGIC.len();
    while at < bytes.len() {
        let [a, b, c, d] = *bytes.get(at..)?.first_chunk::<4>()?;
        let name = u16::from_le_bytes([a, b]) as usize;
        let size = u16::from_le_bytes([c, d]) as usize;
        at += 4;
        let source = std::str::from_utf8(bytes.get(at..at + name)?).ok()?;
        at = (at + name).next_multiple_of(16);
        let body = bytes.get(at..at + size)?;
        if source.is_empty()
            || body.is_empty()
            || (cfg!(target_arch = "aarch64") && !size.is_multiple_of(4))
            || entries.insert(source, body).is_some()
        {
            return None;
        }
        at += size;
    }
    (!entries.is_empty()).then_some(entries)
}

pub struct Image(BTreeMap<&'static str, [Option<Entry>; 4]>);

#[cfg(target_arch = "x86_64")]
fn compatible(kernel: &Kernel, avx2: bool, fma: bool) -> bool {
    avx2 && (fma
        || !kernel
            .steps
            .iter()
            .any(|s| matches!(s.formula, Formula::Single(Op::FmaF32 | Op::FmaF64))))
}

impl Image {
    /// # Safety
    /// The section must be trusted output of [build], mapped executable and immutable for the process lifetime.
    pub unsafe fn from_mapped(bytes: &'static [u8]) -> Option<Self> {
        if !(bytes.as_ptr() as usize).is_multiple_of(16) {
            return None;
        }
        let mut table = BTreeMap::new();
        for (key, body) in records(bytes)? {
            let (variant, source) = match key.as_bytes() {
                [b'!', n @ b'1'..=b'3', _, ..] => (usize::from(n - b'0'), &key[2..]),
                [b'!', ..] => return None,
                _ => (0, key),
            };
            // SAFETY: the trusted section pairs each graph and input shape with its leaf ABI.
            let function = unsafe { std::mem::transmute::<*const u8, Function>(body.as_ptr()) };
            table.entry(source).or_insert([None; 4])[variant] = Some(Entry(function));
        }
        Some(Self(table))
    }

    /// Binds an exact graph only on CPUs that can run all its instructions.
    pub fn lookup(&self, source: &str) -> Option<Kernel> {
        let entries = self.0.get(source)?;
        let mut kernel = Kernel::decode(source)?;
        #[cfg(target_arch = "x86_64")]
        if !compatible(&kernel, ISA.is_supported(), Isa::Fma.is_supported()) {
            return None;
        }
        #[cfg(target_arch = "aarch64")]
        if !ISA.is_supported() {
            return None;
        }
        kernel.entries = *entries;
        Some(kernel)
    }
}

// The x64 emitter puts both arguments in RCX and RDX on every host.
#[cfg(target_arch = "x86_64")]
type Function = unsafe extern "win64" fn(*const Args, *mut u8);
#[cfg(target_arch = "aarch64")]
type Function = unsafe extern "C" fn(*const Args, *mut u8);

impl Kernel {
    pub fn has_buffer_entry(&self) -> bool {
        self.entries[0].is_some()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Entry(Function);

impl Entry {
    pub(super) unsafe fn run(self, args: Args, live: u8, mask: u8) {
        // SAFETY: the caller checked the ranges of the mapped pointwise kernel.
        unsafe { self.execute::<VECTOR, false>(args, live, mask) }
    }

    pub(super) unsafe fn reduce(
        self,
        args: Args,
        live: u8,
        mask: u8,
        lanes: &mut super::fold::Accumulator,
    ) {
        // SAFETY: the reducer reads and updates exactly 32 bytes of accumulator lanes.
        unsafe {
            self.execute::<32, true>(
                Args {
                    dst: lanes.data(),
                    ..args
                },
                live,
                mask,
            )
        }
    }

    #[inline(never)]
    unsafe fn execute<const STRIDE: usize, const REDUCE: bool>(
        self,
        args: Args,
        live: u8,
        mask: u8,
    ) {
        let mut spill = [MaybeUninit::<u8>::uninit(); SLOTS * VECTOR];
        let scratch = spill.as_mut_ptr().cast();
        let whole = args.bytes / STRIDE * STRIDE;
        if whole != 0 {
            // SAFETY: the loop only visits complete vectors and spills at most one vector per slot.
            unsafe {
                (self.0)(
                    &Args {
                        bytes: whole,
                        ..args
                    },
                    scratch,
                )
            };
        }
        let tail = args.bytes - whole;
        if tail == 0 {
            return;
        }

        // Copy every source before the store. Duplicate valid lanes to avoid new FP exceptions.
        let mut lanes = [[0u8; STRIDE]; INPUTS];
        let mut sources = [args.a, args.b, args.c];
        for (index, (src, buf)) in sources.iter_mut().zip(&mut lanes).enumerate() {
            if (live & !mask) & (1 << index) == 0 {
                continue;
            }
            // SAFETY: the remaining bytes are inside the source and disjoint from this stack frame.
            unsafe { std::ptr::copy_nonoverlapping((*src).add(whole), buf.as_mut_ptr(), tail) };
            for i in tail..STRIDE {
                buf[i] = buf[i - tail];
            }
            *src = buf.as_ptr();
        }
        let [a, b, c] = sources;
        let mut dst = [0u8; STRIDE];
        let output = if REDUCE {
            // SAFETY: the leaf accumulates independently per lane. Only the valid
            // prefix is committed, so the remaining accumulators stay untouched.
            unsafe { std::ptr::copy_nonoverlapping(args.dst, dst.as_mut_ptr(), tail) };
            for i in tail..STRIDE {
                dst[i] = dst[i - tail];
            }
            args.dst
        } else {
            // SAFETY: the destination covers the complete pointwise range.
            unsafe { args.dst.add(whole) }
        };
        let last = Args {
            dst: dst.as_mut_ptr(),
            a,
            b,
            c,
            bytes: STRIDE,
            shift: 0,
        };
        // SAFETY: all buffers cover a whole vector. Only the valid tail is copied back.
        unsafe {
            (self.0)(&last, scratch);
            std::ptr::copy_nonoverlapping(dst.as_ptr(), output, tail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn only_a_live_fused_operation_requires_fma() {
        let fused = Kernel::decode("4f012b3").unwrap();
        let separate = Kernel::decode("5m01a32b4").unwrap();
        let dead = Kernel::decode("5f012d01b4").unwrap();
        for kernel in [&fused, &separate, &dead] {
            assert!(!compatible(kernel, false, false));
            assert!(!compatible(kernel, false, true));
            assert!(compatible(kernel, true, true));
        }
        assert!(!compatible(&fused, true, false));
        assert!(compatible(&separate, true, false));
        assert!(compatible(&dead, true, false));
    }

    #[test]
    fn double_plans_reuse_builtin_loops_and_keep_separate_shapes() {
        assert!(build("$+0\n$-0\n$*0\n$+3m00\n$3b0").unwrap().is_empty());
        let bytes = build("4l01t301\n$4l01t301\n$+3s01\n$4l01t301").unwrap();
        let table = records(&bytes).unwrap();
        assert_eq!(table.len(), 6);
        for prefix in ["", "!1"] {
            let source = format!("{prefix}$4l01t301");
            let single = format!("{prefix}4l01t301");
            assert_ne!(table[&*source], table[&*single]);
            assert!(table.contains_key(&*format!("{prefix}$+3s01")));
        }
        #[cfg(target_arch = "x86_64")]
        {
            assert!(!compatible(
                &Kernel::decode("$4f012b3").unwrap(),
                true,
                false
            ));
            assert!(compatible(
                &Kernel::decode("$5m01a32b4").unwrap(),
                true,
                false
            ));
        }
    }

    #[test]
    fn emits_only_unique_live_shapes_and_aligns_their_entries() {
        let graphs = "0\n6m00m11a34q5\n5s01b3d42\n5s01b3d42\n4b0d31\n";
        let bytes = build(graphs).unwrap();
        let table = records(&bytes).unwrap();
        assert_eq!(table.len(), 7);
        for key in [
            "5s01b3d42",
            "!15s01b3d42",
            "!25s01b3d42",
            "!35s01b3d42",
            "4b0d31",
            "!14b0d31",
            "!16m00m11a34q5",
        ] {
            let at = table[key].as_ptr() as usize - bytes.as_ptr() as usize;
            assert_eq!(at % 16, 0);
        }
        assert!(build("0\n3b0\n").unwrap().is_empty());
        assert_eq!(bytes, build("4b0d31\n5s01b3d42\n6m00m11a34q5").unwrap());
    }

    #[test]
    fn integer_and_float_plans_keep_distinct_entries_in_one_image() {
        let bytes = build("4l01t301\n~4l01t301\n~4l01t301\n~3a01\n~4m01a32").unwrap();
        let table = records(&bytes).unwrap();
        assert_eq!(table.len(), 9);
        assert_ne!(table["4l01t301"], table["~4l01t301"]);
        assert!(table.contains_key("~4m01a32"));
        assert!(build("4l01t301\n~4e01a32").is_err());
    }

    #[test]
    fn emits_distinct_reductions_and_reuses_direct_float_loops() {
        assert!(build("+0\n-0\n*0\n+3m00").unwrap().is_empty());
        let variants = build("*1\n+3m01").unwrap();
        let keys = records(&variants).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains_key("!1*1") && keys.contains_key("!1+3m01"));
        let bytes = build("+3s01\n-3s01\n*3s01\n~+3s01\n~*0\n+3s01").unwrap();
        let table = records(&bytes).unwrap();
        assert_eq!(table.len(), 9);
        assert_ne!(table["+3s01"], table["-3s01"]);
        assert_ne!(table["-3s01"], table["*3s01"]);
        assert_ne!(table["+3s01"], table["~+3s01"]);
        assert!(table.contains_key("~*0"));
        assert!(build("+3s01\n~+3e01").is_err());
    }

    #[test]
    fn refuses_code_for_another_architecture() {
        let mut bytes = build("4b0d31").unwrap();
        assert_eq!(bytes[7], u8::from(cfg!(target_arch = "aarch64")));
        bytes[7] ^= 1;
        assert!(records(&bytes).is_none());
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn refuses_a_partial_instruction_even_if_the_record_fits() {
        let mut bytes = build("4b0d30").unwrap();
        let len = u16::from_le_bytes([bytes[10], bytes[11]]);
        bytes[10..12].copy_from_slice(&(len - 1).to_le_bytes());
        bytes.pop();
        assert!(records(&bytes).is_none());
    }

    #[test]
    fn malformed_input_and_truncated_sections_are_rejected() {
        for plan in ["4q0a33\n3b3", "7", "4m01q4", "3b0\n\n3b0", "é"] {
            assert!(build(plan).is_err());
        }
        let mut bytes = build("4b0d30").unwrap();
        for end in 0..bytes.len() {
            assert!(records(&bytes[..end]).is_none());
        }
        bytes[0] = 0;
        assert!(records(&bytes).is_none());
    }
}
