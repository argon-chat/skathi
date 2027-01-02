use super::{Calls, RuntimeTable};
use crate::aot::abi::op;
use std::arch::naked_asm;
use std::mem::offset_of;

// On Unix x64 the image keeps these six registers live across preserve_most leaves.
#[cfg(all(unix, target_arch = "x86_64"))]
#[unsafe(naked)]
unsafe extern "sysv64" fn leaf<const SLOT: usize>() {
    naked_asm!(
        "push rcx",
        "push rdi",
        "push rsi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "mov r11d, {slot}",
        "call {check}",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rsi",
        "pop rdi",
        "pop rcx",
        "ret",
        slot = const SLOT,
        check = sym checked::<false>,
    );
}

const fn guard<const SLOT: usize>() -> *const () {
    #[cfg(all(unix, target_arch = "x86_64"))]
    if crate::aot::abi::preserve_most(SLOT) {
        return leaf::<SLOT> as *const ();
    }
    if crate::aot::abi::CAN_COLLECT[SLOT] {
        dispatch::<SLOT, true> as *const ()
    } else {
        dispatch::<SLOT, false> as *const ()
    }
}

// Preserve all argument registers, including the floating-point arguments.
#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn dispatch<const SLOT: usize, const COLLECT: bool>() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!(
        "mov x16, #{slot}",
        "b {check}",
        slot = const SLOT,
        check = sym checked::<COLLECT>,
    );
    #[cfg(target_arch = "x86_64")]
    naked_asm!(
        "mov r11d, {slot}",
        "jmp {check}",
        slot = const SLOT,
        check = sym checked::<COLLECT>,
    );
}

// Only the image's own frames may be discarded.
// A Rust callback always returns normally, including on failure.
#[cfg(target_arch = "x86_64")]
#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn checked<const COLLECT: bool>() {
    naked_asm!(
        ".if {collect}",
        "mov rax, [r13]",
        "call {poll}",
        ".endif",
        "mov rax, [r13]",
        "mov rax, [rax + r11 * 8 + {handlers}]",
        "test rax, rax",
        "jz 2f",
        "push r11",
        "call rax",
        "pop r10",
        "mov r11, [r13]",
        "mov r11, [r11 + {context}]",
        "cmp qword ptr [r11 + {failed}], 0",
        "jne 4f",
        "ret",
        "4:",
        "mov rdi, r13",
        "mov rsi, r10",
        "sub rsp, 8",
        "call {translate}",
        "add rsp, 8",
        "test rax, rax",
        "jz 3f",
        // A throwing operation returns its exception in RAX for void and RDX for value.
        "mov rdx, rax",
        "ret",
        "2:",
        "mov rax, [r13]",
        "mov [rax + {missing}], r11",
        "3:",
        "mov r11, [r13]",
        "mov r10, [rsp]",
        "mov [r11 + {failure_pc}], r10",
        "mov rsp, [r11 + {saved}]",
        "pop r11",
        "xor eax, eax",
        "jmp r11",
        handlers = const offset_of!(RuntimeTable, handlers),
        context = const offset_of!(RuntimeTable, context),
        missing = const offset_of!(RuntimeTable, missing_slot),
        failure_pc = const offset_of!(RuntimeTable, failure_pc),
        saved = const offset_of!(RuntimeTable, return_stack),
        failed = const offset_of!(Calls, failed),
        translate = sym super::errors::translate,
        collect = const COLLECT as usize,
        poll = sym super::safepoint::poll,
    );
}

// Apple Clang's preserve_most leaves keep x9..x15 live across a call. The
// emitted stub can reuse them immediately after the operation returns.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn checked<const COLLECT: bool>() {
    naked_asm!(
        ".if {collect}",
        "stp x16, x30, [sp, #-16]!",
        "ldr x17, [x26]",
        "bl {poll}",
        "ldp x16, x30, [sp], #16",
        ".endif",
        "ldr x17, [x26]",
        "add x17, x17, x16, lsl #3",
        "ldr x17, [x17, #{handlers}]",
        "cbz x17, 2f",
        "stp x9, x10, [sp, #-16]!",
        "stp x11, x12, [sp, #-16]!",
        "stp x13, x14, [sp, #-16]!",
        "stp x15, xzr, [sp, #-16]!",
        "stp x16, x30, [sp, #-16]!",
        "blr x17",
        "ldr x17, [x26]",
        "ldr x17, [x17, #{context}]",
        "ldr x17, [x17, #{failed}]",
        "cbz x17, 4f",
        "mov x0, x26",
        "ldr x1, [sp]",
        "bl {translate}",
        "ldr x30, [sp, #8]",
        "cbz x0, 3f",
        "mov x1, x0",
        "4:",
        "ldp x16, x30, [sp], #16",
        "ldp x15, xzr, [sp], #16",
        "ldp x13, x14, [sp], #16",
        "ldp x11, x12, [sp], #16",
        "ldp x9, x10, [sp], #16",
        "ret",
        "2:",
        "ldr x17, [x26]",
        "str x16, [x17, #{missing}]",
        "3:",
        "ldr x17, [x26]",
        "str x30, [x17, #{failure_pc}]",
        "ldr x17, [x17, #{saved}]",
        "mov sp, x17",
        "ldr x17, [sp]",
        "mov x0, #0",
        "br x17",
        handlers = const offset_of!(RuntimeTable, handlers),
        context = const offset_of!(RuntimeTable, context),
        missing = const offset_of!(RuntimeTable, missing_slot),
        failure_pc = const offset_of!(RuntimeTable, failure_pc),
        saved = const offset_of!(RuntimeTable, return_stack),
        failed = const offset_of!(Calls, failed),
        translate = sym super::errors::translate,
        collect = const COLLECT as usize,
        poll = sym super::safepoint::poll,
    );
}

pub(super) fn install(table: &mut RuntimeTable) {
    // All implemented callbacks use register arguments. The non-callable entries
    // are class info and other data pointers, and must never contain a trampoline.
    macro_rules! guards {
        ($($id:literal => $name:literal,)*) => { [$(const { guard::<$id>() }),*] };
    }
    table.slots = crate::aot::abi::runtime_operations!(guards);
    let pointers = op::HANDLE_EXCEPTION..op::RAW_TO_STRING;
    table.slots[pointers.clone()].copy_from_slice(&table.handlers[pointers]);

    // These leaves cannot set Calls::failed. The arm64 guard also saves x9..x15.
    #[cfg(target_arch = "x86_64")]
    for slot in [
        op::BARRIER_SLOW,
        op::REMEMBER_ELEMENT,
        op::REMEMBER_OBJECTS,
        op::FILL_SITE_CACHE,
        op::FILL_SITE_ANSWERS,
        op::CLAIM_READ_GROUP_ROW,
        op::TO_BOOLEAN,
        op::TYPE_OF,
        op::IS_CALLABLE,
    ] {
        #[cfg(unix)]
        if crate::aot::abi::preserve_most(slot) {
            continue;
        }
        if !crate::aot::abi::CAN_COLLECT[slot] && !crate::aot::abi::CAN_THROW[slot] {
            table.slots[slot] = table.handlers[slot];
        }
    }
}

#[test]
fn direct_operations_need_no_poll_or_exception_translation() {
    use crate::aot::abi;
    let mut table = RuntimeTable::default();
    install(&mut table);
    for (slot, &entry) in table.slots.iter().enumerate() {
        if (op::HANDLE_EXCEPTION..op::RAW_TO_STRING).contains(&slot)
            || entry != table.handlers[slot]
        {
            continue;
        }
        assert!(
            !abi::CAN_COLLECT[slot] && !abi::CAN_THROW[slot],
            "{}",
            abi::OPERATIONS[slot]
        );
        #[cfg(all(unix, target_arch = "x86_64"))]
        assert!(!abi::preserve_most(slot));
    }
    assert_ne!(
        table.slots[op::STOP_AT_NATIVE_RESULT],
        table.handlers[op::STOP_AT_NATIVE_RESULT]
    );
}
