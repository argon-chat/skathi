use super::{operations::calls, Calls, Header, NativeCell, RuntimeTable, ENTRY_COUNT};
use crate::aot::abi::{op, ty};
use redjs::webapi::util::{dec_f64, TAG_NUMBER};
use std::collections::HashSet;

mod answers;
mod effects;
#[cfg(test)]
mod tests;
mod types;

#[derive(Default)]
pub(super) struct State {
    epoch: u64,
    returned: HashSet<u64>,
    effects: effects::Effects,
    lent: Vec<Loan>,
}

impl State {
    pub(super) fn visit_roots(&self, mut visit: impl FnMut(u64)) {
        // end_loans poisons the original cell by address when its frame unwinds.
        for loan in &self.lent {
            visit(loan.value);
        }
    }
}

type Ptr = *const *const RuntimeTable;

struct Loan {
    depth: usize,
    frame: usize,
    value: u64,
    function: u32,
}

impl Calls<'_> {
    fn poison(&mut self, value: u64, function: u32) {
        match self.vm.native_cell_mut(value) {
            Some(NativeCell::Object(o))
                if matches!(
                    Header::kind(o[0]),
                    ty::COMPILED_OBJECT | ty::COMPILED_ENVIRONMENT
                ) =>
            {
                if o.len() >= 2 {
                    o[0] = Header::object(0).bits();
                }
                o[1..].fill(0);
                o.extension = None;
            }
            Some(NativeCell::Array(a)) => a.poison(),
            Some(NativeCell::Closure(f)) => f.poison(),
            _ => return,
        }
        self.vm.native_cells.poisoned.insert(value, function);
    }

    pub(super) fn end_loans(&mut self, frame: usize) {
        while let Some(loan) = self.constants.checks.lent.last()
            && loan.depth == self.depth
            && loan.frame <= frame
        {
            let loan = self.constants.checks.lent.pop().unwrap();
            self.poison(loan.value, loan.function);
        }
    }
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn poison_cell() {
    #[cfg(target_arch = "aarch64")]
    std::arch::naked_asm!("mov x3, x29", "b {check}", check = sym poison_at_frame);
    #[cfg(target_arch = "x86_64")]
    std::arch::naked_asm!("mov rcx, rbp", "jmp {check}", check = sym poison_at_frame);
}

#[skathi_macros::aot_fn]
unsafe fn poison_at_frame(p: Ptr, value: u64, function: u32, frame: usize) {
    const ENGINE_FRAME: u32 = 1 << 30;
    const LENT: u32 = 1 << 31;
    // Mini has no interpreted JSFunction callees to inspect on an engine call frame.
    if function & ENGINE_FRAME != 0 {
        return;
    }
    // SAFETY: the stub supplies the current image's cell and frame while the mutator is stopped.
    let c = unsafe { calls(p) };
    let lent = &mut c.constants.checks.lent;
    if function & LENT != 0 {
        lent.push(Loan {
            depth: c.depth,
            frame,
            value,
            function: function & !LENT,
        });
        return;
    }
    if let Some(index) = lent.iter().rposition(|loan| loan.value == value) {
        lent.remove(index);
    }
    c.poison(value, function);
}

fn header(cell: &NativeCell) -> u64 {
    // SAFETY: all published cells in the registry have an initialized, aligned JSCell header.
    unsafe { (cell.address() as *const u64).read() }
}

#[skathi_macros::aot_fn]
unsafe fn host_result(p: Ptr, value: u64, function: u64, kinds: u32) {
    // SAFETY: the stub retains the function and result while reporting this mismatch.
    let c = unsafe { calls(p) };
    c.fail(format!(
        "AOT host function {function:#x} returned {value:#x}, expected type mask {kinds:#x}."
    ));
}

fn integer_as_written(value: u64, written: u32) -> bool {
    let maximum = if written >> 31 == 0 {
        i32::MAX as f64
    } else {
        (1u64 << 32) as f64
    };
    // The compiler handles tagged integers inline. The slow path must reject -0.
    value & TAG_NUMBER != TAG_NUMBER
        && dec_f64(value).is_some_and(|n| {
            (i32::MIN as f64..=maximum).contains(&n) && (n as i64 as f64).to_bits() == n.to_bits()
        })
}

#[skathi_macros::aot_fn]
unsafe fn check_integer(p: Ptr, value: u64, written: u32) {
    if !integer_as_written(value, written) {
        // SAFETY: the stub reports a result from the current invocation.
        unsafe { calls(p) }.fail(format!(
            "AOT builtin {} returned {value:#x} outside its declared integer range.",
            written >> 9 & 0x3f_ffff
        ));
    }
}

#[skathi_macros::aot_fn]
unsafe fn check_fresh(p: Ptr, result: u64, before: u64, builtin: u32, receiver: u64, first: u64) {
    // SAFETY: the caller holds all three values live across the check.
    let c = unsafe { calls(p) };
    if !c
        .vm
        .native_cell(result)
        .is_some_and(|cell| Header::kind(header(cell)) >= ty::OBJECT)
    {
        return;
    }
    let epoch = c.vm.native_collections();
    let state = &mut c.constants.checks;
    if state.epoch != epoch {
        state.returned.clear();
        state.epoch = epoch;
    }
    let reason = if result == receiver {
        "the receiver"
    } else if result == first {
        "the first argument"
    } else if !state.returned.insert(result) {
        "an object previously returned as fresh"
    } else if before == epoch && c.vm.native_survived_collection(result) {
        "an object that survived a collection before this call"
    } else {
        return;
    };
    c.fail(format!(
        "AOT builtin {builtin} promised a fresh object but returned {reason}."
    ));
}

#[skathi_macros::aot_fn]
unsafe fn false_proof(p: Ptr, value: u64, function: u32, position: u32, proof: u32) {
    // SAFETY: the reporting stub holds this frame until it returns to the guard.
    unsafe { calls(p) }.fail(format!(
        "AOT proof {} failed at function {function}, position {position}. Expected mask {:#x}, found {value:#x}.",
        proof & 15, proof >> 4
    ));
}

#[skathi_macros::aot_fn]
unsafe fn stale_load(p: Ptr, function: u32, position: u32) {
    // SAFETY: the reporting stub holds this frame until it returns to the guard.
    unsafe { calls(p) }.fail(format!(
        "AOT load elimination check failed at function {function}, position {position}. Memory changed after the first load."
    ));
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::STOP_AT_HOST_RESULT] = host_result as *const ();
    slots[op::STOP_UNLESS_NATIVE_RESULT_IS_INTEGER_AS_WRITTEN] = check_integer as *const ();
    slots[op::CHECK_FRESH_RESULT] = check_fresh as *const ();
    slots[op::POISON_CELL] = poison_cell as *const ();
    slots[op::STOP_AT_FALSE_PROOF] = false_proof as *const ();
    slots[op::STOP_AT_STALE_LOAD] = stale_load as *const ();
    slots[op::STOP_UNLESS_VALUE_HAS_TYPE] = types::stop_unless_value_has_type as *const ();
    slots[op::STOP_AT_FALSE_EFFECTS] = effects::false_effects as *const ();
    slots[op::DIGEST_FOR_EFFECTS_NET] = effects::digest as *const ();
    slots[op::COLLECTIONS_FOR_EFFECTS_NET] = effects::collections as *const ();
    slots[op::STOP_AT_STALE_ANSWER] = answers::stale_answer as *const ();
    slots[op::STOP_AT_STALE_MEMBER_OF_BUILTIN_CLASS] = answers::stale_member as *const ();
    slots[op::VALUE_HAS_TYPE] = types::value_has_type as *const ();
}
