use super::{operations::active_calls, Calls, RuntimeTable, Vm};
use crate::aot::cage;
use std::arch::{asm, naked_asm};
use std::mem::offset_of;
use std::time::Instant;

// The v6 compiler keeps owners of interior pointers live at collecting calls.
// Only suspension sites have exact maps. Match other spills against this VM's cells.
#[skathi_macros::aot_fn]
unsafe fn collect(bottom: usize) {
    // SAFETY: both trampolines run synchronously inside the innermost run_native.
    let c = unsafe { active_calls() };
    let table = c.layout.words[c.layout.base] as *const RuntimeTable;
    // SAFETY: invoke and resume set this before transferring control to the image.
    let top = unsafe { (*table).return_stack.addr() };
    let start = Instant::now();
    let (low, high) = crate::engine::stack_limits();
    if bottom < low.saturating_add(64 * 1024)
        || bottom >= top
        || top > high
        || !(bottom | top).is_multiple_of(8)
        || !c.vm.image_poll_due()
        || c.vm.terminating()
    {
        return;
    }

    let base = cage::base();
    let words = (bottom..top).step_by(8).flat_map(|at| {
        let word: u64;
        // SAFETY: the spill and every stopped frame lie within these stack bounds.
        // Padding can be uninitialized, so sample machine words without Rust loads.
        unsafe {
            #[cfg(target_arch = "x86_64")]
            asm!("mov {}, [{}]", out(reg) word, in(reg) at, options(nostack, readonly, preserves_flags));
            #[cfg(target_arch = "aarch64")]
            asm!("ldr {}, [{}]", out(reg) word, in(reg) at, options(nostack, readonly, preserves_flags));
        }
        let narrow = [word as u32, (word >> 32) as u32].into_iter()
            .filter(|&index| index >= super::objects::MIN_CELL)
            .map(move |index| base + (u64::from(index) << 3));
        std::iter::once(word).chain(narrow)
    });
    c.collect_stopped(words, start);
}

impl Calls<'_> {
    fn collect_stopped(&mut self, words: impl Iterator<Item = u64>, start: Instant) {
        if self.vm.poll_image_cleanup(start) {
            return;
        }
        let mut roots = Vec::new();
        let mut possible = 0;
        let mut visit = |bits| {
            possible += 1;
            if let Some(handle) = self.vm.native_cells.handle(bits) {
                roots.push(handle);
            }
        };
        words.for_each(&mut visit);
        self.module.statics(self.layout).for_each(&mut visit);
        self.layout.visit_roots(&mut visit);
        self.constants.checks.visit_roots(visit);
        self.vm.collect_image(&roots, possible, start);
    }

    // One Rust operation may invoke many callbacks before the image can poll again.
    pub(super) fn with_callbacks<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        self.vm.enter_callback_loop();
        let result = run(self);
        self.vm.leave_image_scope();
        result
    }

    pub(super) fn between_callbacks(&mut self, roots: impl Iterator<Item = u64>) {
        if self.vm.image_poll_due() {
            self.collect_stopped(roots, Instant::now());
        }
    }
}

// RAX holds the table. Both callers enter with a 16-byte aligned stack after CALL.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub(super) unsafe extern "sysv64" fn poll() {
    naked_asm!(
        "mov rax, [rax + {context}]",
        "mov rax, [rax + {vm}]",
        "cmp byte ptr [rax + {pending}], 0",
        "je 2f",
        "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
        "push rdi", "push rsi", "push rdx", "push rcx",
        "push r8", "push r9", "push r10", "push r11",
        "sub rsp, 128",
        "movaps [rsp], xmm0", "movaps [rsp + 16], xmm1",
        "movaps [rsp + 32], xmm2", "movaps [rsp + 48], xmm3",
        "movaps [rsp + 64], xmm4", "movaps [rsp + 80], xmm5",
        "movaps [rsp + 96], xmm6", "movaps [rsp + 112], xmm7",
        "mov rdi, rsp",
        "call {collect}",
        "movaps xmm0, [rsp]", "movaps xmm1, [rsp + 16]",
        "movaps xmm2, [rsp + 32]", "movaps xmm3, [rsp + 48]",
        "movaps xmm4, [rsp + 64]", "movaps xmm5, [rsp + 80]",
        "movaps xmm6, [rsp + 96]", "movaps xmm7, [rsp + 112]",
        "add rsp, 128",
        "pop r11", "pop r10", "pop r9", "pop r8",
        "pop rcx", "pop rdx", "pop rsi", "pop rdi",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "2:",
        "ret",
        context = const offset_of!(RuntimeTable, context),
        vm = const offset_of!(Calls, vm),
        pending = const Vm::IMAGE_POLL,
        collect = sym collect,
    )
}

// X17 holds the table. The image stub has already saved its return address.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(super) unsafe extern "C" fn poll() {
    naked_asm!(
        "ldr x17, [x17, #{context}]",
        "ldr x17, [x17, #{vm}]",
        "mov x16, #{pending}",
        "ldrb w17, [x17, x16]",
        "cbz w17, 2f",
        "stp x0, x1, [sp, #-16]!", "stp x2, x3, [sp, #-16]!",
        "stp x4, x5, [sp, #-16]!", "stp x6, x7, [sp, #-16]!",
        "stp x8, x9, [sp, #-16]!", "stp x10, x11, [sp, #-16]!",
        "stp x12, x13, [sp, #-16]!", "stp x14, x15, [sp, #-16]!",
        "stp x19, x20, [sp, #-16]!", "stp x21, x22, [sp, #-16]!",
        "stp x23, x24, [sp, #-16]!", "stp x25, x26, [sp, #-16]!",
        "stp x27, x28, [sp, #-16]!", "stp x29, x30, [sp, #-16]!",
        "stp d8, d9, [sp, #-16]!", "stp d10, d11, [sp, #-16]!",
        "stp d12, d13, [sp, #-16]!", "stp d14, d15, [sp, #-16]!",
        "stp q0, q1, [sp, #-32]!", "stp q2, q3, [sp, #-32]!",
        "stp q4, q5, [sp, #-32]!", "stp q6, q7, [sp, #-32]!",
        "mov x0, sp",
        "bl {collect}",
        "ldp q6, q7, [sp], #32", "ldp q4, q5, [sp], #32",
        "ldp q2, q3, [sp], #32", "ldp q0, q1, [sp], #32",
        "ldp d14, d15, [sp], #16", "ldp d12, d13, [sp], #16",
        "ldp d10, d11, [sp], #16", "ldp d8, d9, [sp], #16",
        "ldp x29, x30, [sp], #16", "ldp x27, x28, [sp], #16",
        "ldp x25, x26, [sp], #16", "ldp x23, x24, [sp], #16",
        "ldp x21, x22, [sp], #16", "ldp x19, x20, [sp], #16",
        "ldp x14, x15, [sp], #16", "ldp x12, x13, [sp], #16",
        "ldp x10, x11, [sp], #16", "ldp x8, x9, [sp], #16",
        "ldp x6, x7, [sp], #16", "ldp x4, x5, [sp], #16",
        "ldp x2, x3, [sp], #16", "ldp x0, x1, [sp], #16",
        "2:",
        "ret",
        context = const offset_of!(RuntimeTable, context),
        vm = const offset_of!(Calls, vm),
        pending = const Vm::IMAGE_POLL,
        collect = sym collect,
    )
}
