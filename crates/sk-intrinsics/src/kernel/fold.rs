use super::{Args, Fold, Formula, Isa, Kernel, Lane, Op};
use crate::{reduction, Reduce};
use Fold::*;

impl Fold {
    pub fn lane(self) -> Lane {
        match self {
            SumF32 | MinF32 | MaxF32 => Lane::F32,
            SumF64 | MinF64 | MaxF64 => Lane::F64,
            SumI32 | MinI32 | MaxI32 => Lane::I32,
        }
    }

    fn float(self) -> Option<Reduce> {
        match self {
            SumF32 => Some(Reduce::SumF32),
            MinF32 => Some(Reduce::MinF32),
            MaxF32 => Some(Reduce::MaxF32),
            SumF64 => Some(Reduce::SumF64),
            MinF64 => Some(Reduce::MinF64),
            MaxF64 => Some(Reduce::MaxF64),
            _ => None,
        }
    }

    fn accumulator(self) -> Accumulator {
        match self {
            SumI32 => Accumulator::Integer(self, [0; 8]),
            MinI32 => Accumulator::Integer(self, [i32::MAX; 8]),
            MaxI32 => Accumulator::Integer(self, [i32::MIN; 8]),
            SumF64 | MinF64 | MaxF64 => {
                let op = self.float().unwrap();
                Accumulator::Double(op, [op.initial64(); 4])
            }
            SumF32 | MinF32 | MaxF32 => {
                let op = self.float().unwrap();
                Accumulator::Float(op, [op.initial(); 8])
            }
        }
    }
}

pub(super) enum Accumulator {
    Float(Reduce, [f32; 8]),
    Double(Reduce, [f64; 4]),
    Integer(Fold, [i32; 8]),
}

impl Accumulator {
    #[cfg(any(
        all(any(windows, target_os = "linux"), target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    ))]
    pub(super) fn data(&mut self) -> *mut u8 {
        match self {
            Self::Float(_, lanes) => lanes.as_mut_ptr().cast(),
            Self::Double(_, lanes) => lanes.as_mut_ptr().cast(),
            Self::Integer(_, lanes) => lanes.as_mut_ptr().cast(),
        }
    }

    fn finish(self) -> f64 {
        use reduction::{horizontal, horizontal64};
        match self {
            Self::Float(op, lanes) => f64::from(horizontal(lanes, |x, y| op.combine(x, y))),
            Self::Double(op, lanes) => horizontal64(lanes, |x, y| op.combine64(x, y)),
            Self::Integer(op, lanes) => f64::from(match op {
                SumI32 => horizontal(lanes, i32::wrapping_add),
                MinI32 => horizontal(lanes, i32::min),
                MaxI32 => horizontal(lanes, i32::max),
                _ => unreachable!(),
            }),
        }
    }

    pub(super) unsafe fn accumulate(&mut self, src: *const u8, bytes: usize) {
        // SAFETY: each block except the last is a multiple of 32 bytes. The source
        // holds complete elements of this accumulator's type, possibly unaligned.
        unsafe {
            match self {
                Self::Float(op, lanes) => {
                    *lanes = reduction::accumulate(
                        Op::AddF32.best(),
                        *op,
                        src,
                        std::ptr::null(),
                        bytes,
                        *lanes,
                    );
                }
                Self::Double(op, lanes) => {
                    *lanes = reduction::accumulate64(
                        Op::AddF64.best(),
                        *op,
                        src,
                        std::ptr::null(),
                        bytes,
                        *lanes,
                    );
                }
                Self::Integer(op, lanes) => match op {
                    SumI32 => integers(lanes, src, bytes, i32::wrapping_add),
                    MinI32 => integers(lanes, src, bytes, i32::min),
                    MaxI32 => integers(lanes, src, bytes, i32::max),
                    _ => unreachable!(),
                },
            }
        }
    }
}

unsafe fn integers(
    lanes: &mut [i32; 8],
    src: *const u8,
    bytes: usize,
    combine: impl Fn(i32, i32) -> i32,
) {
    let whole = bytes / 32 * 32;
    for offset in (0..whole).step_by(32) {
        // SAFETY: all eight values fit before the end of the block.
        let chunk = unsafe { src.add(offset).cast::<[i32; 8]>().read_unaligned() };
        for (lane, x) in lanes.iter_mut().zip(chunk) {
            *lane = combine(*lane, x);
        }
    }
    for (i, offset) in (whole..bytes).step_by(4).enumerate() {
        // SAFETY: a partial vector contains only complete i32 values.
        let x = unsafe { src.add(offset).cast::<i32>().read_unaligned() };
        lanes[i] = combine(lanes[i], x);
    }
}

impl Kernel {
    pub(super) fn direct_reduction(&self) -> Option<(Reduce, [usize; 2])> {
        if !self.constants.is_empty() {
            return None;
        }
        match (self.fold?, &*self.steps) {
            (fold, []) => Some((fold.float()?, [self.inputs - 1, 0])),
            (SumF32, [step]) if step.formula == Formula::Single(Op::MulF32) => {
                Some((Reduce::DotF32, [step.args[0], step.args[1]]))
            }
            (SumF64, [step]) if step.formula == Formula::Single(Op::MulF64) => {
                Some((Reduce::DotF64, [step.args[0], step.args[1]]))
            }
            _ => None,
        }
    }

    /// # Safety
    /// The first `inputs()` sources must be readable for `bytes` bytes for this call.
    pub unsafe fn reduce(&self, sources: [*const u8; 3], bytes: usize) -> f64 {
        // SAFETY: the caller provided every source as a full buffer.
        unsafe { self.reduce_with(sources, bytes, [None; 2]) }
    }

    /// # Safety
    /// As for [Self::reduce]. A supplied scalar replaces the corresponding b or c pointer.
    pub unsafe fn reduce_with(
        &self,
        sources: [*const u8; 3],
        bytes: usize,
        scalars: [Option<u64>; 2],
    ) -> f64 {
        let fold = self.fold.expect("expected a reduction kernel");
        assert!(bytes.is_multiple_of(self.lane.unit()));
        if bytes == 0 {
            return fold.accumulator().finish();
        }
        if scalars == [None; 2]
            && let Some((op, [a, b])) = self.direct_reduction()
        {
            // SAFETY: a direct reduction reads its operands from the input buffers.
            return unsafe { crate::reduce(Isa::Auto, op, sources[a], sources[b], bytes) };
        }
        let [a, b, c] = sources;
        let mut args = Args {
            dst: std::ptr::null_mut(),
            a,
            b,
            c,
            bytes,
            shift: 0,
        };
        let mask = self.bind(&mut args, &scalars);
        let mut lanes = fold.accumulator();
        #[cfg(any(
            all(any(windows, target_os = "linux"), target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64")
        ))]
        if let Some(entry) = self.entries[usize::from(mask >> 1)] {
            // SAFETY: the section is bound to this exact graph and reduction.
            unsafe { entry.reduce(args, self.live, mask, &mut lanes) };
            return lanes.finish();
        }
        // SAFETY: the identity reads its only live input. Other plans write their
        // final step into reusable block storage before accumulating its lanes.
        unsafe {
            if mask == 0 && self.steps.is_empty() {
                lanes.accumulate(sources[self.inputs - 1], bytes);
            } else {
                self.run_blocks(args, mask, Some(&mut lanes));
            }
        }
        lanes.finish()
    }
}
