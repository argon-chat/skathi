//! Register allocation for a single pass over a kernel's inputs.

use super::{Fold, Lane, Step, INPUTS, MAX_CONSTANTS, MAX_STEPS, SLOTS, VALUE_SLOTS};
use crate::Op;
use std::cmp::Reverse;

#[derive(Clone, Copy)]
pub(super) enum Scalar {
    Parameter(u8),
    Literal(u64),
}

pub(super) trait Target: Sized {
    const FMA_ACCUMULATOR: bool;
    fn begin(
        lane: Lane,
        inputs: [bool; INPUTS],
        abs: bool,
        reducing: bool,
    ) -> (Self, &'static [u8]);
    fn broadcast(&mut self, reg: u8, value: Scalar);
    fn start_loop(&mut self);
    fn load(&mut self, reg: u8, slot: usize);
    fn spill(&mut self, reg: u8, slot: usize);
    fn operation(&mut self, op: Op, dst: u8, args: [u8; INPUTS]) -> Option<()>;
    fn finish(self, result: u8, fold: Option<Fold>, work: usize) -> Vec<u8>;
}

struct Loop<T> {
    target: T,
    available: &'static [u8],
    regs: [Option<usize>; 32],
    uses: [u128; VALUE_SLOTS],
    scalars: [Option<Scalar>; VALUE_SLOTS],
    spilled: [bool; SLOTS],
}

pub(super) fn emit<T: Target>(
    lane: Lane,
    code: &[Step],
    result: usize,
    fold: Option<Fold>,
    constants: &[u64],
    scalar_mask: u8,
) -> Option<Vec<u8>> {
    if code.len() > MAX_STEPS
        || result >= INPUTS + code.len()
        || constants.len() > MAX_CONSTANTS
        || scalar_mask & !0b110 != 0
    {
        return None;
    }
    let mut scalars = [None; VALUE_SLOTS];
    for (i, slot) in scalars[..INPUTS].iter_mut().enumerate() {
        if scalar_mask & (1 << i) != 0 {
            *slot = Some(Scalar::Parameter(i as u8));
        }
    }
    for (slot, &bits) in scalars[SLOTS..].iter_mut().zip(constants) {
        *slot = Some(Scalar::Literal(bits));
    }
    // Each bit names a use, including the final store. Dead instructions must never
    // cause reads from inputs the caller didn't supply.
    let mut uses = [0u128; VALUE_SLOTS];
    uses[result] = 1 << code.len();
    let mut abs = false;
    let mut work = if matches!(
        fold,
        Some(Fold::MinF32 | Fold::MaxF32 | Fold::MinF64 | Fold::MaxF64)
    ) {
        3
    } else {
        1
    };
    for (i, step) in code.iter().enumerate().rev() {
        let live = uses[INPUTS + i] != 0;
        if live {
            abs |= matches!(step.op, Op::AbsF32 | Op::AbsF64);
            work = work.max(step.op.inputs());
        }
        for &arg in &step.args[..step.op.inputs()] {
            if arg >= INPUTS + i && !(SLOTS..SLOTS + constants.len()).contains(&arg) {
                return None;
            }
            if live {
                uses[arg] |= 1 << i;
            }
        }
    }

    let (mut target, registers) = T::begin(
        lane,
        std::array::from_fn(|i| uses[i] != 0),
        abs,
        fold.is_some(),
    );
    // Reserve registers for one full instruction. The most-used scalars stay live across iterations.
    let mut live_scalars: Vec<_> = scalars
        .iter()
        .enumerate()
        .filter_map(|(id, &value)| (uses[id] != 0).then_some((id, value?)))
        .collect();
    live_scalars.sort_by_key(|&(id, _)| Reverse(uses[id].count_ones()));
    let keep = live_scalars.len().min(registers.len() - work);
    let (available, reserved) = registers.split_at(registers.len() - keep);
    let mut regs = [None; 32];
    for (&reg, (id, value)) in reserved.iter().zip(live_scalars) {
        target.broadcast(reg, value);
        regs[reg as usize] = Some(id);
    }
    target.start_loop();
    let mut body = Loop {
        target,
        available,
        regs,
        uses,
        scalars,
        spilled: [false; SLOTS],
    };
    for (i, step) in code.iter().enumerate() {
        if body.uses[INPUTS + i] != 0 {
            body.instruction(i, step)?;
        }
    }
    let out = body.load(result, &[]);
    Some(body.target.finish(out, fold, available.len()))
}

impl<T: Target> Loop<T> {
    // Evict the value needed furthest in the future. Sources can be reread
    // until the final store, and a spilled SSA value never needs another store.
    fn take(&mut self, pinned: &[usize]) -> u8 {
        let reg = self
            .available
            .iter()
            .copied()
            .filter(|&r| self.regs[r as usize].is_none_or(|id| !pinned.contains(&id)))
            .max_by_key(|&r| self.regs[r as usize].map_or(128, |id| self.uses[id].trailing_zeros()))
            .unwrap();
        if let Some(id) = self.regs[reg as usize]
            && (INPUTS..SLOTS).contains(&id)
            && self.uses[id] != 0
            && !self.spilled[id]
        {
            self.target.spill(reg, id);
            self.spilled[id] = true;
        }
        reg
    }

    fn load(&mut self, slot: usize, pinned: &[usize]) -> u8 {
        if let Some(reg) = self.regs.iter().position(|&s| s == Some(slot)) {
            return reg as u8;
        }
        let reg = self.take(pinned);
        if let Some(value) = self.scalars[slot] {
            self.target.broadcast(reg, value);
        } else {
            debug_assert!(slot < INPUTS || self.spilled[slot]);
            self.target.load(reg, slot);
        }
        self.regs[reg as usize] = Some(slot);
        reg
    }

    fn instruction(&mut self, i: usize, step: &Step) -> Option<()> {
        let args = &step.args[..step.op.inputs()];
        let mut regs = [0; INPUTS];
        for (reg, &arg) in regs.iter_mut().zip(args) {
            *reg = self.load(arg, args);
            self.uses[arg] &= !(1 << i);
        }
        let dies = |id: usize, reg| self.uses[id] == 0 && self.available.contains(&reg);
        let dst = if T::FMA_ACCUMULATOR && matches!(step.op, Op::FmaF32 | Op::FmaF64) {
            // FMLA overwrites its addend. A copy must not overwrite either factor.
            if dies(args[2], regs[2]) {
                regs[2]
            } else {
                self.take(&args[..2])
            }
        } else {
            // A separate multiply must leave the addend intact until the add.
            let pinned = if matches!(step.op, Op::MulAddF32 | Op::MulAddF64) {
                &args[2..]
            } else {
                &[]
            };
            args.iter()
                .zip(regs)
                .find_map(|(&id, reg)| (dies(id, reg) && !pinned.contains(&id)).then_some(reg))
                .unwrap_or_else(|| self.take(pinned))
        };
        self.regs[dst as usize] = Some(INPUTS + i);
        self.target.operation(step.op, dst, regs)
    }
}
