//! AArch64 leaf function. X0 points to Args, X1 to one 16-byte spill per slot.

use super::codegen::{self, Scalar, Target};
use super::{Fold, Lane, Step, INPUTS};
use crate::{Args, Op};
use std::mem::offset_of;

#[cfg(test)]
mod tests;

struct Neon {
    lane: Lane,
    bytes: Vec<u8>,
    start: usize,
}

#[cfg(test)]
pub(super) fn emit(code: &[Step], result: usize) -> Option<Vec<u8>> {
    emit_plan(Lane::F32, code, result, None, &[], 0)
}

#[cfg(test)]
pub(super) fn emit_fold(code: &[Step], result: usize, fold: Fold) -> Option<Vec<u8>> {
    emit_plan(fold.lane(), code, result, Some(fold), &[], 0)
}

pub(super) fn emit_plan(
    lane: Lane,
    code: &[Step],
    result: usize,
    fold: Option<Fold>,
    constants: &[u64],
    scalar_mask: u8,
) -> Option<Vec<u8>> {
    codegen::emit::<Neon>(lane, code, result, fold, constants, scalar_mask)
}

impl Neon {
    fn word(&mut self, value: u32) {
        self.bytes.extend(value.to_le_bytes());
    }

    fn argument(&mut self, reg: u32, offset: usize) {
        self.word(0xf940_0000 | ((offset as u32 / 8) << 10) | reg);
    }

    fn vector(&mut self, opcode: u32, dst: u8, a: u8, b: u8) {
        self.word(opcode | (u32::from(b) << 16) | (u32::from(a) << 5) | u32::from(dst));
    }

    fn float_size(&self) -> u32 {
        u32::from(self.lane == Lane::F64) << 22
    }
}

impl Target for Neon {
    const FMA_ACCUMULATOR: bool = true;

    fn begin(lane: Lane, inputs: [bool; INPUTS], _: bool, reducing: bool) -> (Self, &'static [u8]) {
        // V8..V15 have callee-saved lanes. The loop needs no stack frame.
        const VOLATILE: &[u8] = &[
            0, 1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31,
        ];
        let mut body = Self {
            lane,
            bytes: Vec::new(),
            start: 0,
        };
        body.argument(2, offset_of!(Args, dst));
        let sources = [
            offset_of!(Args, a),
            offset_of!(Args, b),
            offset_of!(Args, c),
        ];
        for (i, offset) in sources.into_iter().enumerate() {
            if inputs[i] {
                body.argument(3 + i as u32, offset);
            }
        }
        body.argument(6, offset_of!(Args, bytes));
        body.word(0xaa1f_03e7); // mov x7, xzr
        let registers = if reducing {
            body.word(0xad40_0440); // ldp q0, q1, [x2]
            &VOLATILE[2..]
        } else {
            VOLATILE
        };
        (body, registers)
    }

    fn broadcast(&mut self, reg: u8, value: Scalar) {
        let dst = u32::from(reg);
        let wide = self.lane == Lane::F64;
        match value {
            Scalar::Parameter(slot) => {
                let ld1r = if wide { 0x4d40_cc00 } else { 0x4d40_c800 };
                self.word(ld1r | ((3 + u32::from(slot)) << 5) | dst);
            }
            Scalar::Literal(0) => self.word(0x4f00_0400 | dst), // movi vd.4s, #0
            Scalar::Literal(bits) => {
                // MOVZ initializes the entire register, MOVK fills the remaining nonzero halfwords.
                let mut opcode = if wide { 0xd280_0008 } else { 0x5280_0008 };
                for i in 0..self.lane.unit() / 2 {
                    let part = (bits >> (16 * i)) as u32 & 0xffff;
                    if part != 0 {
                        self.word(opcode | (i as u32) << 21 | part << 5);
                        opcode |= 1 << 29;
                    }
                }
                let dup = if wide { 0x4e08_0d00 } else { 0x4e04_0d00 };
                self.word(dup | dst);
            }
        }
    }

    fn start_loop(&mut self) {
        self.start = self.bytes.len();
    }

    fn spill(&mut self, reg: u8, slot: usize) {
        self.word(0x3d80_0020 | ((slot as u32) << 10) | u32::from(reg)); // str q, [x1, #slot * 16]
    }

    fn load(&mut self, reg: u8, slot: usize) {
        let slot = slot as u32;
        if slot < INPUTS as u32 {
            self.word(0x3ce7_6800 | ((3 + slot) << 5) | u32::from(reg)); // ldr q, [x3..x5, x7]
        } else {
            self.word(0x3dc0_0020 | (slot << 10) | u32::from(reg)); // ldr q, [x1, #slot * 16]
        }
    }

    fn operation(&mut self, op: Op, dst: u8, [a, b, c]: [u8; INPUTS]) -> Option<()> {
        use Op::*;
        let size = self.float_size();
        match op {
            AddF32 | AddF64 => self.vector(0x4e20_d400 | size, dst, a, b),
            SubF32 | SubF64 => self.vector(0x4ea0_d400 | size, dst, a, b),
            MulF32 | MulF64 => self.vector(0x6e20_dc00 | size, dst, a, b),
            DivF32 | DivF64 => self.vector(0x6e20_fc00 | size, dst, a, b),
            AbsF32 | AbsF64 => self.vector(0x4ea0_f800 | size, dst, a, 0),
            SqrtF32 | SqrtF64 => self.vector(0x6ea1_f800 | size, dst, a, 0),
            EqualF32 | EqualF64 => self.vector(0x4e20_e400 | size, dst, a, b),
            GreaterThanF32 | GreaterThanF64 => self.vector(0x6ea0_e400 | size, dst, a, b),
            LessThanF32 | LessThanF64 => self.vector(0x6ea0_e400 | size, dst, b, a),
            AddI32 => self.vector(0x4ea0_8400, dst, a, b),
            SubI32 => self.vector(0x6ea0_8400, dst, a, b),
            MulI32 => self.vector(0x4ea0_9c00, dst, a, b),
            EqualI32 => self.vector(0x6ea0_8c00, dst, a, b),
            GreaterThanI32 => self.vector(0x4ea0_3400, dst, a, b),
            LessThanI32 => self.vector(0x4ea0_3400, dst, b, a),
            SelectF32 | SelectF64 | SelectI32 => {
                // BSL consumes the mask. BIF and BIT consume the true and false operands.
                if dst == b {
                    self.vector(0x6ee0_1c00, dst, c, a);
                } else if dst == c {
                    self.vector(0x6ea0_1c00, dst, b, a);
                } else {
                    if dst != a {
                        self.vector(0x4ea0_1c00, dst, a, a);
                    }
                    self.vector(0x6e60_1c00, dst, b, c);
                }
            }
            MulAddF32 | MulAddF64 => {
                self.vector(0x6e20_dc00 | size, dst, a, b);
                self.vector(0x4e20_d400 | size, dst, dst, c);
            }
            FmaF32 | FmaF64 => {
                if dst != c {
                    self.vector(0x4ea0_1c00, dst, c, c); // mov vd.16b, vc.16b
                }
                self.vector(0x4e20_cc00 | size, dst, a, b);
            }
            _ => return None,
        }
        Some(())
    }

    fn finish(mut self, result: u8, fold: Option<Fold>, _: usize) -> Vec<u8> {
        if let Some(fold) = fold {
            let opcode = match fold {
                Fold::SumF32 | Fold::SumF64 => 0x4e20_d400 | self.float_size(),
                Fold::MinF32 | Fold::MinF64 => 0x4ea0_f400 | self.float_size(),
                Fold::MaxF32 | Fold::MaxF64 => 0x4e20_f400 | self.float_size(),
                Fold::SumI32 => 0x4ea0_8400,
                Fold::MinI32 => 0x4ea0_6c00,
                Fold::MaxI32 => 0x4ea0_6400,
            };
            // Two copies preserve the same 32-byte group of accumulators as AVX2.
            let graph = self.start..self.bytes.len();
            self.vector(opcode, 0, 0, result);
            self.word(0x9100_40e7); // add x7, x7, #16
            self.bytes.extend_from_within(graph);
            self.vector(opcode, 1, 1, result);
        } else {
            self.word(0x3ca7_6840 | u32::from(result)); // str q, [x2, x7]
        }
        self.word(0x9100_40e7); // add x7, x7, #16
        self.word(0xeb06_00ff); // cmp x7, x6
        let back = (self.bytes.len() - self.start) as u32 / 4;
        self.word(0x5400_0003 | ((back.wrapping_neg() & 0x7ffff) << 5)); // b.lo
        if fold.is_some() {
            self.word(0xad00_0440); // stp q0, q1, [x2]
        }
        self.word(0xd65f_03c0); // ret
        self.bytes
    }
}
