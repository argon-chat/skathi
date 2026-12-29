use super::{Calls, RuntimeTable};
use crate::aot::abi::op;
use std::arch::naked_asm;
use std::mem::offset_of;

// Preserve all argument registers, including the floating-point arguments.
#[unsafe(naked)]
unsafe extern "sysv64" fn dispatch<const SLOT: usize>() {
    naked_asm!(
        "mov r11d, {slot}",
        "jmp {check}",
        slot = const SLOT,
        check = sym checked,
    );
}

// r13 is pinned by AOTConvention. Only the image's own frames may be discarded.
// A Rust callback always returns normally, including on failure.
#[unsafe(naked)]
unsafe extern "sysv64" fn checked() {
    naked_asm!(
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
    );
}

pub(super) fn install(table: &mut RuntimeTable) {
    // All implemented callbacks use register arguments. The non-callable entries
    // are class info and other data pointers, and must never contain a trampoline.
    macro_rules! guards {
        ($($id:literal => $name:literal,)*) => { [$(dispatch::<$id> as *const ()),*] };
    }
    table.slots = crate::aot::abi::runtime_operations!(guards);
    let pointers = op::HANDLE_EXCEPTION..op::RAW_TO_STRING;
    table.slots[pointers.clone()].copy_from_slice(&table.handlers[pointers]);
}
