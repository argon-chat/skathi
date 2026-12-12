//! Win64 leaf function. RCX points to Args, RDX to one 32-byte spill per slot.

use super::codegen::{self, Scalar, Target};
use super::{Fold, Lane, Step, INPUTS};
use crate::{Args, Op};
use std::collections::BTreeMap;
use std::mem::offset_of;

#[cfg(test)]
mod tests;

const MASK: u8 = 5;
const ACC: u8 = 4;

struct Avx2 {
    lane: Lane,
    bytes: Vec<u8>,
    start: usize,
    literals: BTreeMap<u64, Vec<usize>>,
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
    codegen::emit::<Avx2>(lane, code, result, fold, constants, scalar_mask)
}

impl Avx2 {
    // vmovups using [r8 + rax] through [r11 + rax], or [rdx + slot * 32].
    fn buffer(&mut self, opcode: u8, reg: u8, base: u8) {
        self.bytes
            .extend([0xc4, 0xc1, 0x7c, opcode, 0x04 | reg << 3, base]);
    }

    fn temporary(&mut self, opcode: u8, reg: u8, slot: usize) {
        self.bytes.extend([0xc5, 0xfc, opcode, 0x82 | reg << 3]);
        self.bytes.extend((slot as u32 * 32).to_le_bytes());
    }

    fn vector(&mut self, opcode: u8, dst: u8, a: u8, b: u8) {
        let prefix = if self.lane == Lane::F64 { 0xfd } else { 0xfc };
        self.bytes
            .extend([0xc5, prefix ^ (a << 3), opcode, 0xc0 | dst << 3 | b]);
    }

    fn integer(&mut self, opcode: u8, dst: u8, a: u8, b: u8) {
        self.bytes
            .extend([0xc5, 0xfd ^ (a << 3), opcode, 0xc0 | dst << 3 | b]);
    }

    fn extended(&mut self, [map, prefix]: [u8; 2], opcode: u8, dst: u8, a: u8, b: u8) {
        self.bytes
            .extend([0xc4, map, prefix ^ (a << 3), opcode, 0xc0 | dst << 3 | b]);
    }

    fn compare(&mut self, predicate: u8, dst: u8, a: u8, b: u8) {
        self.vector(0xc2, dst, a, b);
        self.bytes.push(predicate);
    }

    fn accumulate(&mut self, fold: Fold, out: u8, work: usize) {
        // Extrema need two temporaries outside the result and all hoisted broadcasts.
        let count = work.min(4) as u8;
        let temp = (out + 1) % count;
        match fold {
            Fold::SumF32 | Fold::SumF64 => self.vector(0x58, ACC, ACC, out),
            Fold::SumI32 => self.integer(0xfe, ACC, ACC, out),
            Fold::MinI32 => self.extended([0xe2, 0x7d], 0x39, ACC, ACC, out),
            Fold::MaxI32 => self.extended([0xe2, 0x7d], 0x3d, ACC, ACC, out),
            // Packed float extrema choose the right operand on ties and unordered
            // pairs. Combine both orders for signed zero and preserve NaNs.
            Fold::MinF32 | Fold::MinF64 => {
                self.vector(0x5d, temp, ACC, out);
                self.vector(0x5d, ACC, out, ACC);
                self.vector(0x56, ACC, temp, ACC);
            }
            Fold::MaxF32 | Fold::MaxF64 => {
                let unordered = (out + 2) % count;
                self.compare(0x03, unordered, ACC, out);
                self.vector(0x5f, temp, ACC, out);
                self.vector(0x5f, ACC, out, ACC);
                self.vector(0x54, ACC, temp, ACC);
                self.vector(0x56, ACC, ACC, unordered);
            }
        }
    }
}

impl Target for Avx2 {
    const FMA_ACCUMULATOR: bool = false;

    fn begin(
        lane: Lane,
        inputs: [bool; INPUTS],
        abs: bool,
        reducing: bool,
    ) -> (Self, &'static [u8]) {
        let mut body = Self {
            lane,
            bytes: Vec::new(),
            start: 0,
            literals: BTreeMap::new(),
        };
        // R8..R10 = inputs, R11 = output, RCX = length, RAX = byte offset.
        let sources = [
            offset_of!(Args, a),
            offset_of!(Args, b),
            offset_of!(Args, c),
        ];
        for (i, offset) in sources.into_iter().enumerate() {
            if inputs[i] {
                body.bytes
                    .extend([0x4c, 0x8b, 0x41 | (i as u8) << 3, offset as u8]);
            }
        }
        const { assert!(offset_of!(Args, dst) == 0) }
        body.bytes.extend([0x4c, 0x8b, 0x19]);
        body.bytes
            .extend([0x48, 0x8b, 0x49, offset_of!(Args, bytes) as u8]);
        body.bytes.extend([0x31, 0xc0]);
        if abs {
            // vpcmpeqd followed by vpsrld or vpsrlq clears each sign bit in YMM5.
            let shift = if lane == Lane::F64 { 0x73 } else { 0x72 };
            body.bytes
                .extend([0xc5, 0xd5, 0x76, 0xed, 0xc5, 0xd5, shift, 0xd5, 1]);
        }

        if reducing {
            body.bytes.extend([0xc4, 0xc1, 0x7c, 0x10, 0x23]); // vmovups ymm4, [r11]
        }
        let registers: &[u8] = match (reducing, abs) {
            (true, true) => &[0, 1, 2, 3],
            (true, false) => &[0, 1, 2, 3, 5],
            (false, true) => &[0, 1, 2, 3, 4],
            (false, false) => &[0, 1, 2, 3, 4, 5],
        };
        (body, registers)
    }

    fn broadcast(&mut self, reg: u8, value: Scalar) {
        let opcode = if self.lane == Lane::F64 { 0x19 } else { 0x18 };
        match value {
            Scalar::Parameter(slot) => {
                self.bytes
                    .extend([0xc4, 0xc2, 0x7d, opcode, reg << 3 | slot]);
            }
            Scalar::Literal(0) => self.vector(0x57, reg, reg, reg),
            Scalar::Literal(bits) => {
                self.bytes.extend([0xc4, 0xe2, 0x7d, opcode, reg << 3 | 5]);
                self.literals
                    .entry(bits)
                    .or_default()
                    .push(self.bytes.len());
                self.bytes.extend([0; 4]);
            }
        }
    }

    fn start_loop(&mut self) {
        self.start = self.bytes.len();
    }

    fn spill(&mut self, reg: u8, slot: usize) {
        self.temporary(0x11, reg, slot);
    }

    fn load(&mut self, reg: u8, slot: usize) {
        if slot < INPUTS {
            self.buffer(0x10, reg, slot as u8);
        } else {
            self.temporary(0x10, reg, slot);
        }
    }

    fn operation(&mut self, op: Op, dst: u8, regs: [u8; INPUTS]) -> Option<()> {
        use Op::*;
        let [a, b, c] = regs;
        match op {
            AddF32 | AddF64 => self.vector(0x58, dst, a, b),
            SubF32 | SubF64 => self.vector(0x5c, dst, a, b),
            MulF32 | MulF64 => self.vector(0x59, dst, a, b),
            DivF32 | DivF64 => self.vector(0x5e, dst, a, b),
            SqrtF32 | SqrtF64 => self.vector(0x51, dst, 0, a),
            AbsF32 | AbsF64 => self.vector(0x54, dst, a, MASK),
            EqualF32 | EqualF64 => self.compare(0x00, dst, a, b),
            GreaterThanF32 | GreaterThanF64 => self.compare(0x1e, dst, a, b),
            LessThanF32 | LessThanF64 => self.compare(0x11, dst, a, b),
            AddI32 => self.integer(0xfe, dst, a, b),
            SubI32 => self.integer(0xfa, dst, a, b),
            MulI32 => self.extended([0xe2, 0x7d], 0x40, dst, a, b),
            EqualI32 => self.integer(0x76, dst, a, b),
            GreaterThanI32 => self.integer(0x66, dst, a, b),
            LessThanI32 => self.integer(0x66, dst, b, a),
            SelectF32 | SelectF64 | SelectI32 => {
                // Every mask comes from a comparison, so the sign bit selects the entire lane.
                let blend = if op == SelectF64 { 0x4b } else { 0x4a };
                self.extended([0xe3, 0x7d], blend, dst, c, b);
                self.bytes.push(a << 4);
            }
            MulAddF32 | MulAddF64 => {
                self.vector(0x59, dst, a, b);
                self.vector(0x58, dst, dst, c);
            }
            FmaF32 | FmaF64 => {
                // VFMADD132/213/231 all consume the previous destination.
                let (opcode, x, y) = if dst == c {
                    (0xb8, a, b)
                } else if dst == b {
                    (0xa8, a, c)
                } else {
                    if dst != a {
                        self.vector(0x28, dst, 0, a);
                    }
                    (0x98, c, b)
                };
                let prefix = if op == FmaF64 { 0xfd } else { 0x7d };
                self.extended([0xe2, prefix], opcode, dst, x, y);
            }
            _ => return None,
        }
        Some(())
    }

    fn finish(mut self, out: u8, fold: Option<Fold>, work: usize) -> Vec<u8> {
        if let Some(fold) = fold {
            self.accumulate(fold, out, work);
        } else {
            self.buffer(0x11, out, 3);
        }
        let mut bytes = self.bytes;
        bytes.extend([0x48, 0x83, 0xc0, 32, 0x48, 0x39, 0xc8]); // add rax, 32; cmp rax, rcx
        bytes.extend([0x0f, 0x82]); // jb
        bytes.extend((self.start as i32 - (bytes.len() as i32 + 4)).to_le_bytes());
        if fold.is_some() {
            bytes.extend([0xc4, 0xc1, 0x7c, 0x11, 0x23]); // vmovups [r11], ymm4
        }
        bytes.extend([0xc5, 0xf8, 0x77, 0xc3]); // vzeroupper; ret
        for (bits, references) in self.literals {
            for at in references {
                let displacement = (bytes.len() - at - 4) as u32;
                bytes[at..at + 4].copy_from_slice(&displacement.to_le_bytes());
            }
            bytes.extend_from_slice(&bits.to_le_bytes()[..self.lane.unit()]);
        }
        bytes
    }
}
