use super::{
    callbacks, operations::calls, promises, Calls, Header, NativeCell, OperationResult,
    RuntimeTable, Vm, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::op;
use crate::aot::{cage, cell::Words};
use crate::engine::V;
use std::{arch::asm, mem::MaybeUninit};

fn run(c: &mut Calls<'_>, f: impl FnOnce(&mut Calls<'_>) -> Result<u64, String>) -> u64 {
    f(c).unwrap_or_else(|e| c.fail(e))
}

macro_rules! operation {
    (word $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        unsafe extern "sysv64" fn $name(instance: *const *const RuntimeTable, $($arg: $ty),*) -> u64 {
            // SAFETY: the calling stub holds all operands in this active image.
            $crate::aot::entry::suspend::run(unsafe { calls(instance) }, |$c| $body)
        }
    };
    (value $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        unsafe extern "sysv64" fn $name(instance: *const *const RuntimeTable, $($arg: $ty),*) -> OperationResult {
            // SAFETY: the calling stub holds all operands in this active image.
            let value = $crate::aot::entry::suspend::run(unsafe { calls(instance) }, |$c| $body);
            OperationResult { value, exception: 0 }
        }
    };
}
mod generator;
mod iteration;
mod map {
    use super::super::side::{frame_maps, u32_at};
    use crate::aot::Image;

    fn bits(data: &[u8]) -> Vec<usize> {
        let mut result = Vec::new();
        for (i, b) in data.as_chunks::<4>().0.iter().enumerate() {
            let mut word = u32::from_le_bytes(*b);
            while word != 0 {
                result.push(i * 32 + word.trailing_zeros() as usize);
                word &= word - 1;
            }
        }
        result
    }

    fn decode(words: &[u8], offset: u32) -> Option<(Vec<usize>, Vec<usize>)> {
        let data = words.get((offset as usize).checked_mul(4)?..)?;
        let (header, wide, narrow) = match u32_at(data, 0)? {
            0x1_0000 => (12, u32_at(data, 1)? as usize, u32_at(data, 2)? as usize),
            value @ 0..=0xffff => (4, (value & 255) as usize, (value >> 8) as usize),
            _ => return None,
        };
        // A stack frame contains at most 65535 words. Location zero denotes RBX.
        if wide > 2048 || narrow > 4096 {
            return None;
        }
        let (values, rest) = data.get(header..)?.split_at_checked(wide.checked_mul(4)?)?;
        let references = rest.get(..narrow.checked_mul(4)?)?;
        Some((bits(values), bits(references)))
    }

    pub(super) fn locations(
        image: &Image<'_>,
        resume_offset: usize,
        map_offset: u32,
    ) -> Result<(Vec<usize>, Vec<usize>), String> {
        frame_maps(image, resume_offset)
            .and_then(|words| decode(words, map_offset))
            .ok_or_else(|| {
                format!(
                    "Invalid AOT saved-frame map {map_offset} at code offset {resume_offset:#x}."
                )
            })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn reads_short_and_long_maps_with_original_bit_indices() {
            let words = [0x102u32, 0x8000_0001, 2, 8, 0x1_0000, 0, 2, 0, 2].map(u32::to_le_bytes);
            let words = words.as_flattened();
            assert_eq!(decode(words, 0), Some((vec![0, 31, 33], vec![3])));
            assert_eq!(decode(words, 4), Some((vec![], vec![33])));
            assert_eq!(decode(&words[..words.len() - 1], 4), None);
            assert_eq!(decode(words, u32::MAX), None);
            assert_eq!(decode(&0x1_0001u32.to_le_bytes(), 0), None);
        }
    }
}

const PREFIX: usize = 8;
const HEAP: u64 = 128 << 48;
const AT_YIELD: u64 = 2 << 56;
const THROW_INTO_AWAIT: u32 = 1 << 8;
const COROUTINES: usize = 0x24f0 / 8;
pub(super) const LAST_RESOLVED: usize = COROUTINES + 5;

fn heap_words(count: usize, pc: u64) -> Result<Words, String> {
    if count > u16::MAX as usize {
        return Err("AOT heap frame is too large.".into());
    }
    let mut o = Words::new(PREFIX + count);
    o[0] = Header::enumerator().bits();
    o[2] = count as u64;
    o[3] = HEAP | AT_YIELD;
    o[4] = pc;
    o[6] = count as u64;
    Ok(o)
}

operation!(word heap_frame(c, count: u32, pc: u64) {
    let o = heap_words(count as usize, pc)?;
    Ok(c.vm.alloc_native(NativeCell::Object(o))?.bits)
});

pub(in crate::aot) struct Frame {
    words: Vec<MaybeUninit<u64>>,
    skip: usize,
    mask: u64,
    register: u64,
    pc: usize,
    promise: u64,
}

impl Frame {
    fn slot(&self, location: usize) -> Result<*const u64, String> {
        if location == 0 {
            return Ok(&self.register);
        }
        let index = self
            .words
            .len()
            .checked_sub(location)
            .filter(|&i| i >= self.skip && location > self.mask.count_ones() as usize)
            .ok_or("Invalid AOT suspension map location.")?;
        Ok(self.words[index].as_ptr())
    }

    fn roots(&self, c: &Calls<'_>, offset: u32) -> Result<Words, String> {
        let (values, narrow) = map::locations(&c.image, self.pc, offset)?;
        let mut roots = Words::new(3 + values.len() + narrow.len());
        roots[0] = Header::enumerator().bits();
        roots[2] = self.promise;
        let mut output = roots[3..].iter_mut();
        for pos in values {
            // SAFETY: the image's live slot map identifies initialized boxed values.
            let bits = unsafe { *self.slot(pos)? };
            *output.next().unwrap() = bits;
        }
        for pos in narrow {
            let ptr = self.slot(pos.div_ceil(2))?.cast::<u32>();
            // SAFETY: only the half-word identified by the map is initialized.
            let index = unsafe { *ptr.add(pos % 2) };
            if index >= super::objects::MIN_CELL {
                *output.next().unwrap() = cage::base() + (u64::from(index) << 3);
            }
        }
        Ok(roots)
    }

    unsafe fn enter(&self, instance: *mut u64, pc: *mut u8, value: u64, mode: u32) -> u64 {
        let result;
        // SAFETY: the image suspended at pc with this stack layout. Recreate the
        // frame record and callee saves on the current stack. Carry clear enters
        // the fulfillment path. Both normal and guarded exits restore our stack.
        unsafe {
            asm!(
                "push rbx", "push rbp", "push r15",
                "lea r11, [rip + 2f]",
                "push r11",
                "mov r11, [r13]",
                "mov [r11 + {saved}], rsp",
                "call 3f",
                "mov r11, [r13]",
                "mov rsp, [r11 + {saved}]",
                "add rsp, 8",
                "jmp 2f",
                "3:",
                "push rbp",
                "mov rbp, rsp",
                "test rcx, rcx",
                "jz 5f",
                "4:",
                "dec rcx",
                "push qword ptr [rdi + rcx * 8]",
                "test rcx, rcx",
                "jnz 4b",
                "5:",
                "test r8d, 2",
                "jz 6f",
                "mov [rbp - 8], r15",
                "6:",
                "test r8d, 1",
                "jz 8f",
                "cmp r8d, 3",
                "jne 7f",
                "mov [rbp - 16], rbx",
                "jmp 9f",
                "7:",
                "mov [rbp - 8], rbx",
                "9:",
                "mov rbx, r10",
                "8:",
                "mov rax, rdx",
                "mov r10d, esi",
                "test esi, {throws}",
                "jz 8f",
                "push r9",
                "mov r11, [r13]",
                "jmp qword ptr [r11 + {handler}]",
                "8:",
                "clc",
                "jmp r9",
                "2:",
                "pop r15", "pop rbp", "pop rbx",
                saved=const std::mem::offset_of!(RuntimeTable,return_stack),
                throws=const THROW_INTO_AWAIT,
                handler=const op::HANDLE_EXCEPTION*8,
                inlateout("r12") pc=>_,
                inlateout("r13") instance=>_,
                inlateout("r14") cage::base()=>_,
                in("r9") pc,
                in("rdx") value,
                in("esi") mode,
                in("rdi") self.words.as_ptr(),
                in("rcx") self.words.len(),
                in("r8") self.mask,
                in("r10") self.register,
                lateout("rax") result,
                clobber_abi("sysv64"),
            );
        }
        result
    }
}

unsafe fn capture(
    c: &mut Calls<'_>,
    top: *const u64,
    bottom: *const u64,
    pc: *const u8,
    site: *const u64,
) -> Result<(Frame, u64), String> {
    let pc = (pc as usize).wrapping_sub(c.vm.code.0 as usize);
    let bytes = (top as usize).wrapping_sub(bottom as usize);
    if pc == 0
        || pc >= c.image.executable().len()
        || bytes > u16::MAX as usize * 8
        || !bytes.is_multiple_of(8)
    {
        return Err("Invalid suspended AOT frame.".into());
    }
    // SAFETY: the suspension stub supplies the site word and preserved RBX.
    let (site, register) = unsafe { (*site, *site.add(1)) };
    let mask = (site >> 18) & 3;
    let pairs = (site >> 20) as usize & 15;
    let skip = 2 * if pairs == 15 {
        (site >> 40) as u16 as usize
    } else {
        pairs
    };
    let count = bytes / 8;
    let saved = mask.count_ones() as usize;
    if skip + saved > count {
        return Err("Invalid AOT suspension layout.".into());
    }
    let mut frame = Frame {
        words: vec![MaybeUninit::new(0); count],
        skip,
        mask,
        register,
        pc,
        promise: 0,
    };
    // SAFETY: dead padding can be uninitialized. Only the image and its
    // stack map inspect the copied bytes. Register saves belong to the caller.
    unsafe {
        std::ptr::copy_nonoverlapping(
            bottom.add(skip).cast(),
            frame.words.as_mut_ptr().add(skip),
            count - skip - saved,
        );
    }
    Ok((frame, site))
}

fn save(c: &mut Calls<'_>, awaited: u64, mut frame: Frame, site: u64) -> Result<u64, String> {
    let location = (site >> 24) as u16 as usize;
    // SAFETY: the promise location is a boxed value in the suspended frame.
    let promise = unsafe { *frame.slot(location)? };
    if matches!(c.vm.native_cell(promise),Some(NativeCell::Host(_,v)) if c.vm.is_promise_handle(*v))
    {
        frame.promise = promise;
    } else if matches!(promise, 0 | super::UNDEF | redjs::webapi::util::NULL) {
        // A fused async call can defer creating its own promise. The redjs
        // queue needs a concrete result for its caller's await.
        let promise = c.vm.promise_new();
        frame.promise = c.bindings.wrap(c.vm, promise)?;
        if location == 0 {
            frame.register = frame.promise;
        } else {
            let count = frame.words.len();
            frame.words[count - location].write(frame.promise);
        }
    } else {
        return Err("Invalid result promise in an AOT suspension.".into());
    }
    queue(c, awaited, frame, (site & 0x3ffff) as u32)
}

fn queue(c: &mut Calls<'_>, awaited: u64, frame: Frame, offset: u32) -> Result<u64, String> {
    let output = frame.promise;
    let roots = frame.roots(c, offset)?;
    let owner = c.vm.alloc_native(NativeCell::Object(roots))?;
    let handle =
        c.vm.native_cells
            .handle(owner.bits)
            .ok_or("Missing saved AOT frame.")?;
    let source = promises::input(c, awaited)?;
    c.vm.native_cells.suspended.insert(owner.bits, frame);
    c.vm.resume_when_settled(source, handle);
    Ok(output)
}

pub(crate) fn resume(vm: &mut Vm, owner: V, input: Result<V, V>) -> Result<(), String> {
    callbacks::with_frame(vm, |c| {
        let bits = c.bindings.wrap(c.vm, owner)?;
        let Some(frame) = c.vm.native_cells.suspended.remove(&bits) else {
            return generator::continue_step(c, bits, input);
        };
        let promise = promises::handle(c, frame.promise)?;
        let value = c.bindings.wrap(c.vm, input.unwrap_or_else(|v| v))?;
        let mode = if input.is_err() {
            super::errors::throw(c, value);
            THROW_INTO_AWAIT
        } else {
            0
        };
        let pc = c.vm.code.0.wrapping_add(frame.pc);
        // SAFETY: the reaction and saved machine frame are owned by this image.
        match c.run_native(|instance| unsafe { frame.enter(instance, pc, value, mode) }) {
            Ok(output) => {
                promises::handle(c, frame.promise)?;
                if output != frame.promise
                    && let Ok(next) = promises::handle(c, output)
                {
                    c.vm.promise_settle(promise, false, next);
                }
            }
            Err(error) => {
                let reason = if let Ok(value) = super::errors::take_exception(c) {
                    c.vm.host_value(value)?
                } else {
                    c.vm.string(error)
                };
                c.vm.promise_settle(promise, true, reason);
            }
        }
        Ok(())
    })
}

unsafe extern "sysv64" fn save_and_await(
    instance: *const *const RuntimeTable,
    awaited: u64,
    top: *const u64,
    bottom: *const u64,
    pc: *const u8,
    site: *const u64,
) -> OperationResult {
    // SAFETY: the image is stopped at the suspension stub for this call.
    let c = unsafe { calls(instance) };
    let value = unsafe { capture(c, top, bottom, pc, site) }
        .and_then(|(frame, site)| save(c, awaited, frame, site))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    generator::install(slots);
    iteration::install(slots);
    slots[op::NEW_HEAP_FRAME] = heap_frame as *const ();
    slots[op::SAVE_FRAME_AND_AWAIT] = save_and_await as *const ();
    slots[op::SAVE_FRAME_AND_AWAIT_CALL] = save_and_await as *const ();
    slots[op::SAVE_FRAME_AND_AWAIT_IN_MODULE_BODY] = save_and_await as *const ();
    slots[op::SAVE_FRAME_AND_AWAIT_RESOLUTION] = save_and_await as *const ();
    slots[op::AWAIT_WITH_SAVED_FRAME] = await_saved as *const ();
    slots[op::AWAIT_CALL_WITH_SAVED_FRAME] = await_saved as *const ();
    slots[op::AWAIT_WITH_SAVED_FRAME_IN_MODULE_BODY] = await_saved as *const ();
    slots[op::AWAIT_RESOLUTION_WITH_SAVED_FRAME] = await_saved as *const ();
}

impl Frame {
    fn encoded(&self, c: &Calls<'_>, site: u64, asynchronous: bool) -> Words {
        let skip_top = if self.mask == 3 { 2 } else { 0 };
        let count = self.words.len() - self.skip - skip_top;
        let mut words = Words::new(PREFIX + count);
        words[0] = Header::enumerator().bits();
        words[2] = count as u64 | (self.skip as u64) << 16;
        words[3] = ((site & 0x3ffff) + 1)
            | (u64::from(asynchronous) * 2) << 32
            | self.mask << 48
            | AT_YIELD;
        words[4] = c.vm.code.0.wrapping_add(self.pc) as u64;
        words[6] = self.register;
        // SAFETY: the two disjoint buffers hold count whole words. Use the same
        // machine copy as the AOT stubs, including the inactive stack padding.
        unsafe {
            asm!("rep movsq",
                inout("rsi") self.words.as_ptr().add(self.skip)=>_,
                inout("rdi") words.as_mut_ptr().add(PREFIX)=>_,
                inout("rcx") count=>_,
                options(nostack,preserves_flags),
            );
        }
        // Subsequent yields overwrite the same frame directly. Any half-slot can
        // hold a compressed reference on a different suspension path.
        words.narrow_fields((6 * 8..(PREFIX + count) as u32 * 8).step_by(4).collect());
        words
    }

    fn decode(c: &Calls<'_>, saved: u64) -> Result<(Self, u32), String> {
        let Some(NativeCell::Object(o)) = c.vm.native_cell(saved) else {
            return Err("Invalid AOT saved frame.".into());
        };
        if o.len() < PREFIX || o[3] & HEAP != 0 || o.len() != PREFIX + o[2] as u16 as usize {
            return Err("Invalid AOT stack frame length.".into());
        }
        let register = o[6];
        let skip = (o[2] >> 16) as u16 as usize;
        let mask = (o[3] >> 48) & 3;
        let pc = (o[4] as usize).wrapping_sub(c.vm.code.0 as usize);
        let count = o.len() - PREFIX;
        let len = count + skip + if mask == 3 { 2 } else { 0 };
        if !(1..c.image.executable().len()).contains(&pc)
            || len > u16::MAX as usize
            || !len.is_multiple_of(2)
            || mask.count_ones() as usize > len - skip
        {
            return Err("Invalid AOT frame resume location.".into());
        }
        let mut words = vec![MaybeUninit::new(0); len];
        for (target, &value) in words[skip..].iter_mut().zip(&o[PREFIX..]) {
            target.write(value);
        }
        let frame = Self {
            words,
            register,
            skip,
            mask,
            pc,
            promise: o[5],
        };
        let offset = (o[3] as u32)
            .checked_sub(1)
            .ok_or("Missing AOT suspension map.")?;
        Ok((frame, offset))
    }
}

operation!(value await_saved(c, awaited: u64, saved: u64) {
    let (mut frame, offset) = Frame::decode(c, saved)?;
    if frame.promise == 0 || frame.promise == saved {
        frame.promise = promises::pending(c)?;
    }
    queue(c, awaited, frame, offset)
});
