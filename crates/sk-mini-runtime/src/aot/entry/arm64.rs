use super::RuntimeTable;
use crate::aot::cage;
use std::arch::naked_asm;
use std::mem::{offset_of, MaybeUninit};

// An exception or a worker interrupt can discard every image frame. Save the
// caller's entire nonvolatile state around both kinds of entry.
macro_rules! enter {
    ($($instruction:literal),+ $(,)?) => {
        naked_asm!(
            "stp x29, x30, [sp, #-16]!",
            "mov x29, sp",
            "stp x19, x20, [sp, #-16]!",
            "stp x21, x22, [sp, #-16]!",
            "stp x23, x24, [sp, #-16]!",
            "stp x25, x26, [sp, #-16]!",
            "stp x27, x28, [sp, #-16]!",
            "stp d8, d9, [sp, #-16]!",
            "stp d10, d11, [sp, #-16]!",
            "stp d12, d13, [sp, #-16]!",
            "stp d14, d15, [sp, #-16]!",
            "adr x17, 2f",
            "stp x17, x29, [sp, #-16]!",
            "mov x26, x1",
            "ldr x16, [x26]",
            "mov x17, sp",
            "str x17, [x16, #{saved}]",
            "ldp x27, x28, [x26, #0x60]",
            "mov x11, x0",
            $($instruction,)+
            "3:",
            "ldr x16, [x26]",
            "ldr x17, [x16, #{saved}]",
            "mov sp, x17",
            "2:",
            "add sp, sp, #16",
            "ldp d14, d15, [sp], #16",
            "ldp d12, d13, [sp], #16",
            "ldp d10, d11, [sp], #16",
            "ldp d8, d9, [sp], #16",
            "ldp x27, x28, [sp], #16",
            "ldp x25, x26, [sp], #16",
            "ldp x23, x24, [sp], #16",
            "ldp x21, x22, [sp], #16",
            "ldp x19, x20, [sp], #16",
            "ldp x29, x30, [sp], #16",
            "ret",
            saved = const offset_of!(RuntimeTable, return_stack),
        )
    }
}

pub(super) unsafe fn invoke(
    pc: *mut u8,
    instance: *mut u64,
    callee: u64,
    receiver: u64,
    argc: usize,
    values: &[u64; 16],
) -> u64 {
    // SAFETY: the live arguments, entry and instance were verified by the caller.
    unsafe { invoke_entry(pc, instance, callee, receiver, argc, values, cage::base()) }
}

#[unsafe(naked)]
unsafe extern "C" fn invoke_entry(
    pc: *mut u8,
    instance: *mut u64,
    callee: u64,
    receiver: u64,
    argc: usize,
    values: &[u64; 16],
    base: u64,
) -> u64 {
    enter!(
        "mov x25, x6",
        "mov x8, x3",
        "mov x9, x4",
        "mov x10, x2",
        "mov x12, x5",
        "ldp q0, q1, [x12, #64]",
        "ldp q2, q3, [x12, #96]",
        "stp q0, q1, [sp, #-64]!",
        "stp q2, q3, [sp, #32]",
        "ldp x0, x1, [x12]",
        "ldp x2, x3, [x12, #16]",
        "ldp x4, x5, [x12, #32]",
        "ldp x6, x7, [x12, #48]",
        "blr x11",
    )
}

#[unsafe(naked)]
pub(super) unsafe extern "C" fn resume(
    pc: *mut u8,
    instance: *mut u64,
    value: u64,
    mode: u32,
    words: *const MaybeUninit<u64>,
    pairs: usize,
    base: u64,
    handler: *const (),
) -> u64 {
    enter!(
        "mov x25, x6",
        "adr x30, 3f",
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        "cbz x5, 5f",
        "4:",
        "sub x5, x5, #1",
        "ldr q0, [x4, x5, lsl #4]",
        "str q0, [sp, #-16]!",
        "cbnz x5, 4b",
        "5:",
        "mov x0, x2",
        "mov w9, w3",
        "cbz x7, 6f",
        "mov x30, x11",
        "br x7",
        "6:",
        "cmn xzr, xzr",
        "br x11",
    )
}
