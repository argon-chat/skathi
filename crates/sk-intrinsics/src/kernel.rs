//! Reusable expressions and reductions over buffers and scalar operands.

use std::mem::MaybeUninit;

use crate::{Args, Isa, Op};
use fusion::Formula;

#[cfg(any(
    all(test, target_pointer_width = "64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
mod arm64;
#[cfg(any(
    all(test, target_pointer_width = "64"),
    all(any(windows, target_os = "linux"), target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
mod codegen;
mod fold;
mod fusion;
#[cfg(any(
    all(any(windows, target_os = "linux"), target_arch = "x86_64"),
    all(target_os = "macos", target_arch = "aarch64")
))]
pub mod image;
#[cfg(test)]
mod tests;
#[cfg(any(
    all(test, target_pointer_width = "64"),
    all(any(windows, target_os = "linux"), target_arch = "x86_64")
))]
mod x64;

pub const MAX_STEPS: usize = 64;
const INPUTS: usize = 3;
const SLOTS: usize = INPUTS + MAX_STEPS;
pub const MAX_CONSTANTS: usize = 16;
const VALUE_SLOTS: usize = SLOTS + MAX_CONSTANTS;
const OUTPUT: usize = SLOTS - 1;
const SCRATCH: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    F32,
    F64,
    I32,
}

impl Lane {
    pub const fn unit(self) -> usize {
        match self {
            Self::F64 => 8,
            Self::F32 | Self::I32 => 4,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fold {
    SumF32,
    MinF32,
    MaxF32,
    SumF64,
    MinF64,
    MaxF64,
    SumI32,
    MinI32,
    MaxI32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub op: Op,
    /// Input slots 0..3, then results in definition order. Constants use [Constants::intern].
    pub args: [usize; INPUTS],
}

#[derive(Default)]
pub struct Constants(Vec<u64>);

impl Constants {
    /// Returns an operand slot, interning by lane bits to distinguish the two signed zeros.
    pub fn intern(&mut self, bits: u64) -> Option<usize> {
        if let Some(i) = self.0.iter().position(|&value| value == bits) {
            return Some(SLOTS + i);
        }
        if self.0.len() == MAX_CONSTANTS {
            return None;
        }
        self.0.push(bits);
        Some(SLOTS + self.0.len() - 1)
    }
}

struct Instruction {
    formula: Formula,
    isa: Option<Isa>,
    args: [usize; INPUTS],
    dst: usize,
}

pub struct Kernel {
    lane: Lane,
    fold: Option<Fold>,
    steps: Box<[Instruction]>,
    inputs: usize,
    live: u8,
    constants: Box<[u64]>,
    temps: usize,
    #[cfg(any(
        all(any(windows, target_os = "linux"), target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64")
    ))]
    entries: [Option<image::Entry>; 4],
}

struct Plan {
    lane: Lane,
    fold: Option<Fold>,
    code: Vec<Step>,
    constants: Constants,
    result: usize,
}

// Prefixes must be outside the slot alphabet ('0' through 'r').
fn parse(source: &str) -> Option<Plan> {
    let (lane, source) = match source.as_bytes().first()? {
        b'~' => (Lane::I32, &source[1..]),
        b'$' => (Lane::F64, &source[1..]),
        _ => (Lane::F32, source),
    };
    let fold = match (lane, source.as_bytes().first()?) {
        (Lane::F32, b'+') => Some(Fold::SumF32),
        (Lane::F32, b'-') => Some(Fold::MinF32),
        (Lane::F32, b'*') => Some(Fold::MaxF32),
        (Lane::F64, b'+') => Some(Fold::SumF64),
        (Lane::F64, b'-') => Some(Fold::MinF64),
        (Lane::F64, b'*') => Some(Fold::MaxF64),
        (Lane::I32, b'+') => Some(Fold::SumI32),
        (Lane::I32, b'-') => Some(Fold::MinI32),
        (Lane::I32, b'*') => Some(Fold::MaxI32),
        _ => None,
    };
    let source = if fold.is_some() { &source[1..] } else { source };
    let digits = lane.unit() * 2;
    if source.len() > 1 + MAX_STEPS * (2 + 2 * (1 + digits)) || !source.is_ascii() {
        return None;
    }
    let mut bytes = source.bytes();
    let slot = |b: u8| b.checked_sub(b'0').map(usize::from).filter(|&i| i < SLOTS);
    let result = slot(bytes.next()?)?;
    let mut constants = Constants::default();
    let mut steps = Vec::new();
    while let Some(code) = bytes.next() {
        if steps.len() == MAX_STEPS {
            return None;
        }
        let op = match (lane, code) {
            (Lane::F32, b'a') => Op::AddF32,
            (Lane::F32, b's') => Op::SubF32,
            (Lane::F32, b'm') => Op::MulF32,
            (Lane::F32, b'd') => Op::DivF32,
            (Lane::F32, b'b') => Op::AbsF32,
            (Lane::F32, b'q') => Op::SqrtF32,
            (Lane::F32, b'f') => Op::FmaF32,
            (Lane::F32, b'e') => Op::EqualF32,
            (Lane::F32, b'g') => Op::GreaterThanF32,
            (Lane::F32, b'l') => Op::LessThanF32,
            (Lane::F32, b't') => Op::SelectF32,
            (Lane::F64, b'a') => Op::AddF64,
            (Lane::F64, b's') => Op::SubF64,
            (Lane::F64, b'm') => Op::MulF64,
            (Lane::F64, b'd') => Op::DivF64,
            (Lane::F64, b'b') => Op::AbsF64,
            (Lane::F64, b'q') => Op::SqrtF64,
            (Lane::F64, b'f') => Op::FmaF64,
            (Lane::F64, b'e') => Op::EqualF64,
            (Lane::F64, b'g') => Op::GreaterThanF64,
            (Lane::F64, b'l') => Op::LessThanF64,
            (Lane::F64, b't') => Op::SelectF64,
            (Lane::I32, b'a') => Op::AddI32,
            (Lane::I32, b's') => Op::SubI32,
            (Lane::I32, b'm') => Op::MulI32,
            (Lane::I32, b'e') => Op::EqualI32,
            (Lane::I32, b'g') => Op::GreaterThanI32,
            (Lane::I32, b'l') => Op::LessThanI32,
            (Lane::I32, b't') => Op::SelectI32,
            _ => return None,
        };
        let mut args = [0; INPUTS];
        for (index, arg) in args[..op.inputs()].iter_mut().enumerate() {
            let tag = bytes.next()?;
            *arg = if tag == b'#' && index > 0 {
                let mut bits = 0;
                for _ in 0..digits {
                    bits = (bits << 4) | u64::from(char::from(bytes.next()?).to_digit(16)?);
                }
                constants.intern(bits)?
            } else {
                slot(tag)?
            };
        }
        steps.push(Step { op, args });
    }
    Some(Plan {
        constants,
        lane,
        fold,
        code: steps,
        result,
    })
}

impl Plan {
    fn lower(&mut self) -> Option<Kernel> {
        // A terminal dot is encoded as multiply followed by sum and costs one operation.
        if self.fold.is_some()
            && self.code.len() >= MAX_STEPS
            && !(matches!(self.fold, Some(Fold::SumF32 | Fold::SumF64 | Fold::SumI32))
                && self.result == SLOTS - 1
                && matches!(self.code.last()?.op, Op::MulF32 | Op::MulF64 | Op::MulI32))
        {
            return None;
        }
        let constants = &self.constants.0;
        if constants.iter().any(|&v| match self.lane {
            Lane::F64 => !f64::from_bits(v).is_finite(),
            Lane::F32 => v > u64::from(u32::MAX) || !f32::from_bits(v as u32).is_finite(),
            Lane::I32 => v > u64::from(u32::MAX),
        }) {
            return None;
        }
        self.result = canonicalize(self.lane, &mut self.code, self.result, constants.len())?;
        Kernel::lower(self.lane, &self.code, self.result, self.fold, constants)
    }
}

// Validate even unreachable steps. Only identical ordered operands are interchangeable.
fn canonicalize(
    lane: Lane,
    code: &mut Vec<Step>,
    result: usize,
    constants: usize,
) -> Option<usize> {
    use Op::*;
    if code.len() > MAX_STEPS || result >= INPUTS + code.len() {
        return None;
    }
    let mut ids = [0; SLOTS];
    let mut masks = [false; SLOTS];
    ids[..INPUTS].copy_from_slice(&[0, 1, 2]);
    let mut count = 0;
    for i in 0..code.len() {
        let mut step = code[i];
        if !matches!(
            (lane, step.op),
            (
                Lane::F32,
                AddF32
                    | SubF32
                    | MulF32
                    | DivF32
                    | SqrtF32
                    | AbsF32
                    | FmaF32
                    | MulAddF32
                    | EqualF32
                    | LessThanF32
                    | GreaterThanF32
                    | SelectF32
            ) | (
                Lane::F64,
                AddF64
                    | SubF64
                    | MulF64
                    | DivF64
                    | SqrtF64
                    | AbsF64
                    | FmaF64
                    | MulAddF64
                    | EqualF64
                    | LessThanF64
                    | GreaterThanF64
                    | SelectF64
            ) | (
                Lane::I32,
                AddI32 | SubI32 | MulI32 | EqualI32 | LessThanI32 | GreaterThanI32 | SelectI32
            )
        ) {
            return None;
        }
        masks[INPUTS + i] = step.op.is_comparison();
        let select = matches!(step.op, SelectF32 | SelectF64 | SelectI32);
        let arity = step.op.inputs();
        step.args[arity..].fill(0);
        for (index, id) in step.args[..arity].iter_mut().enumerate() {
            if index != 0 && (SLOTS..SLOTS + constants).contains(id) {
                continue;
            }
            if *id >= INPUTS + i || masks[*id] != (select && index == 0) {
                return None;
            }
            *id = ids[*id];
        }
        let index = code[..count]
            .iter()
            .position(|&s| s == step)
            .unwrap_or_else(|| {
                code[count] = step;
                count += 1;
                count - 1
            });
        ids[INPUTS + i] = INPUTS + index;
    }
    code.truncate(count);
    (!masks[result]).then_some(ids[result])
}

impl Kernel {
    /// Validates an expression emitted by the bundler.
    pub fn decode(source: &str) -> Option<Self> {
        parse(source)?.lower()
    }

    /// Compiles an f32 expression for this CPU.
    pub fn compile(code: Vec<Step>, result: usize) -> Option<Self> {
        Self::compile_for(Lane::F32, code, result)
    }

    /// Checks the type of every operand before selecting loops for this CPU.
    pub fn compile_for(lane: Lane, code: Vec<Step>, result: usize) -> Option<Self> {
        Self::compile_plan(lane, None, code, result, Constants::default())
    }

    /// Reduces the result of a validated graph to one number.
    pub fn compile_reduction(fold: Fold, code: Vec<Step>, result: usize) -> Option<Self> {
        Self::compile_plan(fold.lane(), Some(fold), code, result, Constants::default())
    }

    pub fn compile_plan(
        lane: Lane,
        fold: Option<Fold>,
        code: Vec<Step>,
        result: usize,
        constants: Constants,
    ) -> Option<Self> {
        if fold.is_some_and(|f| f.lane() != lane) {
            return None;
        }
        Plan {
            lane,
            fold,
            code,
            result,
            constants,
        }
        .lower()
    }

    fn lower(
        lane: Lane,
        code: &[Step],
        result: usize,
        fold: Option<Fold>,
        constants: &[u64],
    ) -> Option<Self> {
        let mut uses = [0; VALUE_SLOTS];
        uses[result] = 1;
        for (i, step) in code.iter().enumerate().rev() {
            if uses[INPUTS + i] > 0 {
                for &id in &step.args[..step.op.inputs()] {
                    uses[id] += 1;
                }
            }
        }
        let inputs = uses[..INPUTS].iter().rposition(|&n| n != 0)? + 1;
        let live = (0..inputs).fold(0, |mask, i| mask | (u8::from(uses[i] != 0) << i));
        let mut last = [0; SLOTS];
        last[result] = SLOTS;
        let mut steps = Vec::new();
        for (i, &step) in code.iter().enumerate().rev() {
            let dst = INPUTS + i;
            if last[dst] == 0 {
                continue;
            }
            let (formula, args) = fusion::select(step, code, &uses);
            for &id in args.iter().filter(|&&id| id < SLOTS) {
                last[id] = last[id].max(dst);
            }
            steps.push(Instruction {
                formula,
                isa: formula.best(lane),
                args,
                dst,
            });
        }
        steps.reverse();
        let temps = allocate(&mut steps, &last, result) + usize::from(fold.is_some());
        let literals = uses[SLOTS..]
            .iter()
            .rposition(|&count| count > 0)
            .map_or(0, |i| i + 1);
        Some(Self {
            lane,
            fold,
            steps: steps.into_boxed_slice(),
            inputs,
            live,
            constants: constants[..literals].into(),
            temps,
            #[cfg(any(
                all(any(windows, target_os = "linux"), target_arch = "x86_64"),
                all(target_os = "macos", target_arch = "aarch64")
            ))]
            entries: [None; 4],
        })
    }

    pub fn lane(&self) -> Lane {
        self.lane
    }

    pub fn fold(&self) -> Option<Fold> {
        self.fold
    }

    pub fn inputs(&self) -> usize {
        self.inputs
    }

    fn block(&self, mask: u8) -> usize {
        let count = self.temps + self.constants.len() + mask.count_ones() as usize;
        (SCRATCH / count.max(1)).min(4096) / 32 * 32
    }

    fn bind(&self, args: &mut Args, scalars: &[Option<u64>; 2]) -> u8 {
        let mut mask = 0;
        for (index, input) in [&mut args.b, &mut args.c].into_iter().enumerate() {
            if let Some(bits) = &scalars[index] {
                *input = std::ptr::from_ref(bits).cast();
                mask |= 2 << index;
            }
        }
        mask & self.live
    }

    /// # Safety
    /// The first `inputs()` sources and the output must meet [crate::run]'s requirements.
    pub unsafe fn run(&self, args: Args) {
        // SAFETY: the caller provided every source as a full buffer.
        unsafe { self.run_with(args, [None; 2]) }
    }

    /// # Safety
    /// As for [Self::run]. A supplied scalar replaces the corresponding b or c pointer.
    pub unsafe fn run_with(&self, mut args: Args, scalars: [Option<u64>; 2]) {
        assert!(self.fold.is_none());
        assert!(args.bytes.is_multiple_of(self.lane.unit()));
        if args.bytes == 0 {
            return;
        }
        let mask = self.bind(&mut args, &scalars);
        #[cfg(any(
            all(any(windows, target_os = "linux"), target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64")
        ))]
        if let Some(entry) = self.entries[usize::from(mask >> 1)] {
            // SAFETY: the image matched the graph and CPU when this kernel was bound.
            return unsafe { entry.run(args, self.live, mask) };
        }
        let sources = [args.a, args.b, args.c];
        // SAFETY: an identity copies its highest input. A single instruction can only use
        // inputs. All instruction sets were checked when constructing the plan.
        unsafe {
            match &self.steps[..] {
                _ if mask != 0 || !self.constants.is_empty() => self.run_blocks(args, mask, None),
                [] => std::ptr::copy(sources[self.inputs - 1], args.dst, args.bytes),
                [step] => {
                    let [a, b, c] = step.args.map(|id| sources[id]);
                    step.formula
                        .run(self.lane, step.isa, Args { a, b, c, ..args });
                }
                _ => self.run_blocks(args, 0, None),
            }
        }
    }

    #[inline(never)]
    unsafe fn run_blocks(
        &self,
        args: Args,
        mask: u8,
        mut reduction: Option<&mut fold::Accumulator>,
    ) {
        let block = self.block(mask);
        let mut scratch = [MaybeUninit::<u64>::uninit(); SCRATCH / 8];
        let mut blocks = scratch.chunks_exact_mut(block / 8);
        let mut slots = [std::ptr::null(); VALUE_SLOTS];
        let sources = [args.a, args.b, args.c];
        // Scalar operands keep the same block for the entire call.
        let mut broadcast = |bits: u64| {
            let buf = blocks.next().unwrap();
            let pair = if self.lane == Lane::F64 {
                bits
            } else {
                u64::from(bits as u32) * 0x1_0000_0001
            };
            buf[..args.bytes.min(block).div_ceil(8)].fill(MaybeUninit::new(pair));
            buf.as_ptr().cast()
        };
        for (i, &ptr) in sources.iter().enumerate() {
            if mask & (1 << i) != 0 {
                // SAFETY: bind points every marked source to one live u64.
                slots[i] = broadcast(unsafe { ptr.cast::<u64>().read() });
            }
        }
        for (i, &bits) in self.constants.iter().enumerate() {
            slots[SLOTS + i] = broadcast(bits);
        }
        if reduction.is_some() {
            slots[OUTPUT] = blocks.next().unwrap().as_mut_ptr().cast();
        }
        for (slot, buf) in slots[INPUTS..OUTPUT].iter_mut().zip(blocks) {
            *slot = buf.as_mut_ptr().cast();
        }
        for offset in (0..args.bytes).step_by(block) {
            let bytes = block.min(args.bytes - offset);
            // SAFETY: the inputs are valid for this block, temporaries refer to completed
            // writes, and only the final step writes the output (which may alias an input).
            unsafe {
                for (i, &ptr) in sources.iter().enumerate() {
                    if (self.live & !mask) & (1 << i) != 0 {
                        slots[i] = ptr.add(offset);
                    }
                }
                if reduction.is_none() {
                    slots[OUTPUT] = args.dst.add(offset);
                }
                for step in &self.steps {
                    let [a, b, c] = step.args.map(|id| slots[id]);
                    let dst = slots[step.dst].cast_mut();
                    step.formula.run(
                        self.lane,
                        step.isa,
                        Args {
                            dst,
                            a,
                            b,
                            c,
                            bytes,
                            shift: 0,
                        },
                    );
                }
                let result = if self.steps.is_empty() {
                    self.inputs - 1
                } else {
                    OUTPUT
                };
                if let Some(accumulator) = &mut reduction {
                    accumulator.accumulate(slots[result], bytes);
                } else if result != OUTPUT {
                    std::ptr::copy(slots[result], slots[OUTPUT].cast_mut(), bytes);
                }
            }
        }
    }
}

// Each loop loads all operands before its store, so its output can reuse a dying input.
fn allocate(steps: &mut [Instruction], last: &[usize; SLOTS], result: usize) -> usize {
    let mut slots = [0; SLOTS];
    let mut occupied = 0u64;
    let mut peak = 0;
    for step in steps {
        for id in &mut step.args {
            if (INPUTS..SLOTS).contains(id) {
                let index = slots[*id];
                if last[*id] == step.dst {
                    occupied &= !(1 << index);
                }
                *id = INPUTS + index;
            }
        }
        if step.dst == result {
            step.dst = OUTPUT;
        } else {
            let index = occupied.trailing_ones() as usize;
            occupied |= 1 << index;
            slots[step.dst] = index;
            step.dst = INPUTS + index;
            peak = peak.max(index + 1);
        }
    }
    peak
}
