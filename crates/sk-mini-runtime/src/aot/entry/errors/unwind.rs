use super::{
    calls, objects, Calls, NativeCell, OperationResult, Ptr, RuntimeTable, THROWN_VALUE,
    VM_EXCEPTION,
};
use crate::aot::{
    abi::{op, stub_family, stub_frame},
    entry::side,
    wide, word, Image, ENTRY_COUNT,
};
use std::arch::naked_asm;

const STACK_OF_HANDLER: usize = THROWN_VALUE + 1;
const RETURN_OF_AWAITED_CALL: usize = THROWN_VALUE + 2;
const STUB_ADDRESSES: usize = 23;
const STUB_RETURN_SITES: usize = 24;
const SHARED_COPIES: usize = 10;
const FAMILY_SHIFT: u32 = 55;
const FORM_SHIFT: u32 = 48;

fn stub(image: &Image<'_>, family: u64, form: bool) -> Option<usize> {
    let key = ((family + 1) << FAMILY_SHIFT) | (u64::from(form) << FORM_SHIFT);
    image
        .section(STUB_ADDRESSES)?
        .chunks_exact(16)
        .find_map(|row| {
            let offset = word(row, 8) as usize;
            (wide(row, 0) == key && offset < image.executable().len()).then_some(offset)
        })
}

fn stub_frame(image: &Image<'_>, pc: usize) -> Option<u8> {
    let shared = word(image.bytes, 352) as usize;
    let offset = image
        .section(SHARED_COPIES)?
        .chunks_exact(4)
        .find_map(|row| {
            pc.checked_sub(word(row, 0) as usize)
                .filter(|&n| n < shared)
        })?;
    let records = image.section(STUB_RETURN_SITES)?.as_chunks::<8>().0;
    let index = records
        .binary_search_by_key(&(offset as u32), |row| word(row, 0))
        .ok()?;
    Some(records[index][4])
}

fn stub_above(kind: u8) -> usize {
    match kind {
        stub_frame::ENGINE_CALLEE
        | stub_frame::BELOW_SPILLED_ARGUMENTS
        | stub_frame::PLAIN_FUNCTION_CONSTRUCT
        | stub_frame::PLAIN_FUNCTION_CONSTRUCT_MAKES_THIS => side::SPILLED_ARGUMENT_BYTES,
        _ => 0,
    }
}

#[cfg(target_os = "linux")]
impl Image<'_> {
    /// Return slot relative to SP (None for a saved FP) and bytes above it, without touching the VM.
    pub fn unwind_frame(&self, resume: usize) -> (Option<usize>, usize) {
        let pc = resume.wrapping_sub(self.code().as_ptr().addr());
        if pc > self.executable().len() {
            return (None, 0);
        }
        if let Some(kind) = stub_frame(self, pc) {
            return (
                (kind == stub_frame::AT_STUB_ENTRY).then_some(0),
                stub_above(kind),
            );
        }
        side::unwind_frame(self, pc).unwrap_or((None, 0))
    }
}

struct Stack {
    low: usize,
    high: usize,
}

impl Stack {
    unsafe fn new(p: Ptr, bottom: usize) -> Self {
        // SAFETY: run_native fixes this limit before invoking the image.
        Self {
            low: bottom,
            high: unsafe { (**p).return_stack as usize },
        }
    }

    fn word(&self, at: usize) -> Option<usize> {
        if at < self.low || at >= self.high || !at.is_multiple_of(8) {
            return None;
        }
        // SAFETY: the trusted return-site metadata identifies an initialized stack word.
        Some(unsafe { *(at as *const usize) })
    }

    fn next(&self, at: usize, code: usize) -> Option<(usize, usize)> {
        let caller = self.word(at)?;
        let pc = self.word(at.checked_add(8)?)?.checked_sub(code)?;
        Some((caller, pc))
    }
}

fn lookup(c: &mut Calls<'_>, stack: &Stack) -> Option<OperationResult> {
    let code = c.vm.code.0 as usize;
    let (mut fp, mut pc) = stack.next(stack.low, code)?;
    let mut sp = stack.low + 16;
    let mut through_callee = false;
    while sp <= stack.high && pc < c.image.executable().len() {
        let (at, above, frameless) = if let Some(kind) = stub_frame(&c.image, pc) {
            if kind == stub_frame::MODULE_START && stack.word(fp.checked_sub(16)?)? != 0 {
                let next_step = fp.checked_sub(8)?;
                let step = stack.word(next_step)?;
                let resume = fp.checked_sub(32)?;
                if resume < stack.low || fp > stack.high {
                    return None;
                }
                // SAFETY: ModuleStartFrame owns this checked next-step slot. The
                // low bit directs the loader to abandon the throwing module.
                unsafe { *(next_step as *mut usize) = step | 1 };
                c.layout.words[c.layout.base + STACK_OF_HANDLER] = resume as u64;
                c.end_loans(fp);
                return Some(OperationResult {
                    value: (code + pc) as u64,
                    exception: fp as u64,
                });
            }
            if matches!(
                kind,
                stub_frame::ADAPTER
                    | stub_frame::CONSTRUCT_ADAPTER
                    | stub_frame::SAVED_FRAME_ADAPTER
                    | stub_frame::HANDLER_OF_JOB
                    | stub_frame::CONSTRUCT_ADAPTER_MAKES_THIS
                    | stub_frame::IN_HOST_CALL_FRAME
            ) {
                return None;
            }
            let empty = kind == stub_frame::AT_STUB_ENTRY;
            (
                if empty { sp.checked_sub(8)? } else { fp },
                stub_above(kind),
                empty,
            )
        } else {
            let site = side::return_site(&c.image, pc)?;
            let frame = site.frame;
            let at = if frame.frameless {
                sp.checked_add(frame.bytes)?
            } else {
                fp
            };
            if at < sp || at > stack.high {
                return None;
            }
            let handler = if site.awaited && through_callee {
                c.layout.words[c.layout.base + RETURN_OF_AWAITED_CALL] = (code + pc) as u64;
                Some(stub(&c.image, stub_family::REJECT_AWAITED_CALL, false)?)
            } else if let Some(offset) = site.handler {
                Some(offset)
            } else if site.rejects {
                Some(stub(
                    &c.image,
                    stub_family::REJECT_IN_FRAME,
                    frame.above >= side::SPILLED_ARGUMENT_BYTES,
                )?)
            } else {
                None
            };
            if let Some(offset) = handler {
                let resume = at.checked_sub(frame.bytes)?;
                if resume < stack.low || resume > stack.high || !resume.is_multiple_of(8) {
                    return None;
                }
                c.layout.words[c.layout.base + STACK_OF_HANDLER] = resume as u64;
                c.end_loans(at);
                return Some(OperationResult {
                    value: (code + offset) as u64,
                    exception: fp as u64,
                });
            }
            let mut slot = at.checked_sub(frame.first_save * 8)?;
            let mut registers = frame.registers;
            while registers != 0 {
                #[cfg(target_arch = "x86_64")]
                let save = match registers.trailing_zeros() {
                    3 => 0,
                    n @ 12..=15 => n as usize - 11,
                    _ => return None,
                };
                #[cfg(target_arch = "aarch64")]
                let save = match registers.trailing_zeros() {
                    // Packed x19..x28 and d8..d15, in VMEntryRecord order.
                    n @ 3..=12 => n as usize - 3,
                    n @ 24..=31 => n as usize - 14,
                    _ => return None,
                };
                c.layout.entry_saves[save] = stack.word(slot)? as u64;
                registers &= registers - 1;
                slot += 8;
            }
            through_callee = true;
            (at, frame.above, frame.frameless)
        };
        let next = at.checked_add(16 + above)?;
        if next <= sp {
            return None;
        }
        if !frameless {
            fp = stack.word(at)?;
        }
        pc = stack.word(at.checked_add(8)?)?.checked_sub(code)?;
        sp = next;
    }
    None
}

fn describe(c: &mut Calls<'_>, value: u64) -> String {
    // User-defined exceptions can carry messages too. Never invoke JS while unwinding.
    let text = if matches!(c.vm.native_cell(value), Some(NativeCell::Object(_)))
        && let Some(key) = c.layout.lookup(&c.image, "message")
        && let Ok(Some(message)) = objects::own(c, value, key)
        && matches!(c.vm.native_cell(message), Some(NativeCell::String(_)))
    {
        message
    } else {
        value
    };
    c.primitive_units(text)
        .map(|s| String::from_utf16_lossy(&s))
        .unwrap_or_else(|_| "JavaScript exception".into())
}

#[skathi_macros::aot_fn]
unsafe fn find_handler(_: *const (), p: Ptr, frame: usize) -> OperationResult {
    // SAFETY: the handle-exception stub has just saved the caller's frame pointer and PC.
    let stack = unsafe { Stack::new(p, frame) };
    let c = unsafe { calls(p) };
    let pending = std::mem::take(&mut c.layout.vm[VM_EXCEPTION]);
    let code = c.vm.code.0 as usize;
    let caller = stack.next(frame, code).map(|(_, pc)| pc);
    let mut origin = c.layout.throw_origin.take().or(caller);
    let mut value = c.layout.words[c.layout.base + THROWN_VALUE];
    if value == 0 && pending > 1 {
        value = pending;
    }
    if let Some(kept) = c.layout.take_cleanup(caller.map_or(0, |pc| code + pc)) {
        let offset = (kept as usize).wrapping_sub(code);
        if offset < c.image.executable().len() {
            origin = Some(offset);
        } else if super::exception_value(c, kept) == Some(value) {
            value = kept;
        }
    }
    if let Some(raw) = super::exception_value(c, value) {
        // A fast catch consumes thrownValue directly. An exception cell needs Catch instead.
        c.layout.words[c.layout.base + THROWN_VALUE] = 0;
        c.layout.vm[VM_EXCEPTION] = value;
        value = raw;
    }
    if value != 0
        && let Some(result) = lookup(c, &stack)
    {
        return result;
    }
    c.layout.vm[VM_EXCEPTION] = 0;
    c.layout.words[c.layout.base + THROWN_VALUE] = value;
    let mut error = describe(c, value);
    if let Some(pc) = origin
        && pc < c.image.executable().len()
    {
        error.push_str(&format!(" (image +0x{pc:x})"));
    }
    c.fail(error);
    OperationResult {
        value: 0,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn lookup_handler() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!("mov x2, x29","b {find}",find=sym find_handler);
    #[cfg(target_arch = "x86_64")]
    naked_asm!("mov rdx, rbp","jmp {find}",find=sym find_handler);
}

#[skathi_macros::aot_fn]
unsafe fn throw_pc(p: Ptr, frame: usize, return_slot: usize) -> usize {
    // SAFETY: the guard and operation stub remain on the image stack.
    let stack = unsafe { Stack::new(p, return_slot) };
    let c = unsafe { calls(p) };
    let code = c.vm.code.0 as usize;
    let mut fp = frame;
    let mut pc = stack.word(return_slot).and_then(|p| p.checked_sub(code));
    while let Some(at) = pc {
        if side::return_site(&c.image, at).is_some() {
            return code + at;
        }
        let Some((caller, offset)) = stack.next(fp, code) else {
            break;
        };
        if caller == fp {
            break;
        }
        fp = caller;
        pc = Some(offset);
    }
    c.fail("No AOT caller for AddressOfThrow.".into()) as usize
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn address_of_throw() {
    // The guard pushes the operation number and its own return address.
    #[cfg(target_arch = "aarch64")]
    naked_asm!("mov x1, x29","add x2, sp, #8","b {find}",find=sym throw_pc);
    #[cfg(target_arch = "x86_64")]
    naked_asm!("mov rsi, rbp","lea rdx, [rsp + 16]","jmp {find}",find=sym throw_pc);
}

#[skathi_macros::aot_fn]
unsafe fn exception_entry(p: Ptr) -> usize {
    // SAFETY: the trampoline runs on the active image's owning thread.
    let c = unsafe { calls(p) };
    if let Some(offset) = stub(&c.image, stub_family::HANDLE_EXCEPTION, false) {
        return c.vm.code.0 as usize + offset;
    }
    c.fail("The AOT image lacks its exception trampoline.".into());
    0
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn handle_exception() {
    #[cfg(target_arch = "aarch64")]
    naked_asm!(
        "stp x29, x30, [sp, #-16]!",
        "mov x0, x26",
        "bl {entry}",
        "ldp x29, x30, [sp], #16",
        "cbz x0, 2f",
        "br x0",
        "2:",
        "ldr x17, [x26]",
        "ldr x17, [x17, #{saved}]",
        "mov sp, x17",
        "ldr x17, [sp]",
        "br x17",
        entry = sym exception_entry,
        saved = const std::mem::offset_of!(RuntimeTable, return_stack),
    );
    #[cfg(target_arch = "x86_64")]
    naked_asm!(
        "mov rdi, r13",
        "sub rsp, 8",
        "call {entry}",
        "add rsp, 8",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "mov r11, [r13]",
        "mov rsp, [r11 + {saved}]",
        "pop r11",
        "xor eax, eax",
        "jmp r11",
        entry=sym exception_entry,
        saved=const std::mem::offset_of!(RuntimeTable,return_stack),
    );
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::LOOKUP_EXCEPTION_HANDLER] = lookup_handler as *const ();
    slots[op::ADDRESS_OF_THROW] = address_of_throw as *const ();
    slots[op::HANDLE_EXCEPTION] = handle_exception as *const ();
}
