//! Value entries of the Windows x64 Bun AOT v6 image.
#![cfg(all(target_os = "windows", target_arch = "x86_64"))]

use super::array::Array;
use super::cell::{Header, NativeCell};
use super::closure::{Closure, ClosureInfo};
use super::layout::Layout;
use super::{Image, RuntimeTable, Value, ENTRY_COUNT};
use crate::Vm;
use redjs::webapi::util::UNDEF;
use std::arch::asm;
mod builder;
pub(crate) use builder::Storage as StringBuilder;
pub(crate) mod builtin;
mod callbacks;
mod concat;
mod promises;
pub(crate) use promises::{array_result, AsyncArray};
pub(super) mod suspend;
pub(crate) use suspend::resume;
mod json;
pub(crate) use json::import_json;
mod bigint;
mod boxed;
mod math;
mod numbers;
pub(crate) use numbers::parse_number;
mod proxy;
mod side;
mod sort {
    use super::{numbers, Calls, UNDEF};
    use redjs::webapi::util::dec_f64;
    use std::cmp::Ordering;

    fn text(c: &mut Calls<'_>, value: u64) -> Result<Vec<u16>, String> {
        let v = numbers::primitive(c, value, "string")?;
        c.primitive_units(v)
    }
    fn compare(
        c: &mut Calls<'_>,
        a: u64,
        b: u64,
        comparator: u64,
        numeric: bool,
    ) -> Result<Ordering, String> {
        if a == UNDEF || b == UNDEF {
            return Ok((a == UNDEF).cmp(&(b == UNDEF)));
        }
        if comparator != UNDEF {
            let result = c.host_call(comparator, UNDEF, &[a, b])?;
            return Ok(numbers::coerce(c, result)?
                .partial_cmp(&0.)
                .unwrap_or(Ordering::Equal));
        }
        if numeric {
            let x = dec_f64(a).ok_or("Expected a numeric typed array element.")?;
            let y = dec_f64(b).ok_or("Expected a numeric typed array element.")?;
            return Ok(if x.is_nan() || y.is_nan() {
                x.is_nan().cmp(&y.is_nan())
            } else {
                x.total_cmp(&y)
            });
        }
        Ok(text(c, a)?.cmp(&text(c, b)?))
    }

    pub(super) fn stable(
        c: &mut Calls<'_>,
        items: &mut [u64],
        comparator: u64,
        numeric: bool,
    ) -> Result<(), String> {
        if comparator != UNDEF && !c.callable(comparator) {
            return Err("The sort comparison function must be callable or undefined.".into());
        }
        // JS comparators can throw or give inconsistent answers. Rust's sort_by requires a total order.
        let mut scratch = vec![0; items.len()];
        let mut width = 1;
        while width < items.len() {
            for pair in items.chunks_mut(2 * width) {
                if pair.len() <= width {
                    continue;
                }
                let (mut left, mut right) = pair.split_at(width);
                let out = &mut scratch[..pair.len()];
                for slot in out.iter_mut() {
                    if right.is_empty()
                        || (!left.is_empty()
                            && compare(c, left[0], right[0], comparator, numeric)?
                                != Ordering::Greater)
                    {
                        *slot = left[0];
                        left = &left[1..];
                    } else {
                        *slot = right[0];
                        right = &right[1..];
                    }
                }
                pair.copy_from_slice(out);
            }
            width *= 2;
        }
        Ok(())
    }
}
pub(crate) use callbacks::{
    coerce_string, construct, define_property, delete_property, dispatch, has_property,
    image_error, json_unbox, own_data, own_keys, plain_object, proxy_target, read_property,
    read_symbol, registered_symbol, throw_host, write_property,
};
mod constants;
mod control;
mod errors;
mod finalizers;
mod functions {
    use super::{arguments, instanceof, Calls, NativeCell, UNDEF};
    use redjs::webapi::util::enc_bool;

    struct Function;
    #[skathi_macros::aot_class(Function)]
    impl Function {
        #[call]
        #[constructor]
        fn construct(_: &mut Calls<'_>, _: &[u64]) -> Result<u64, String> {
            Err("Dynamic function compilation is unavailable in mini. Compile the function with the application.".into())
        }

        #[method]
        fn bind(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
            c.bind_method(receiver, args)
        }

        #[method]
        fn call(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
            c.host_call(
                receiver,
                args.first().copied().unwrap_or(UNDEF),
                args.get(1..).unwrap_or_default(),
            )
        }

        #[method]
        fn apply(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
            if !c.callable(receiver) {
                return Err("Function.apply requires a callable receiver.".into());
            }
            arguments::apply(
                c,
                receiver,
                args.first().copied().unwrap_or(UNDEF),
                args.get(1).copied().unwrap_or(UNDEF),
            )
        }

        #[method]
        fn has_instance(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
            instanceof::ordinary(c, receiver, args.first().copied().unwrap_or(UNDEF)).map(enc_bool)
        }

        #[method]
        fn to_string(c: &mut Calls<'_>, receiver: u64, _: &[u64]) -> Result<u64, String> {
            if !c.callable(receiver) {
                return Err("Function.toString requires a callable receiver.".into());
            }
            // AOT images omit the source text.
            Ok(c.vm
                .alloc_native(NativeCell::string("function () { [native code] }"))?
                .bits)
        }
    }
}
mod guard {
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
}
mod host;
mod instanceof {
    use super::{
        objects, operations::calls, Calls, NativeCell, OperationResult, RuntimeTable, ENTRY_COUNT,
    };
    use crate::aot::abi::js;
    use crate::aot::abi::op;
    use redjs::webapi::util::{NULL, UNDEF};

    type InstancePtr = *const *const RuntimeTable;

    pub(super) fn inherits(c: &Calls<'_>, value: u64, prototype: u64) -> bool {
        if matches!(
            c.vm.native_cell(value),
            None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
        ) {
            return false;
        }
        let mut value = value;
        for _ in 0..256 {
            value = objects::parent(c, value);
            if value == NULL {
                return false;
            }
            if value == prototype {
                return true;
            }
        }
        false
    }

    pub(super) fn ordinary(
        c: &mut Calls<'_>,
        constructor: u64,
        value: u64,
    ) -> Result<bool, String> {
        if !c.callable(constructor)
            || matches!(
                c.vm.native_cell(value),
                None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
            )
        {
            return Ok(false);
        }
        if let Some(NativeCell::Bound(o)) = c.vm.native_cell(constructor) {
            return ordinary(c, o[4], value);
        }
        let key = c.layout.intern(&c.image, "prototype")?;
        let proto = objects::get(c, constructor, key)?.ok_or("Missing constructor prototype.")?;
        if !super::numbers::is_object(c, proto) {
            return Err("The constructor prototype must be an object.".into());
        }
        Ok(inherits(c, value, proto))
    }

    fn check(c: &mut Calls<'_>, value: u64, constructor: u64) -> Result<bool, String> {
        let Some(NativeCell::Symbol(s)) =
            c.vm.native_cell(c.bindings.intrinsics[&js::SYMBOL_HAS_INSTANCE].bits)
        else {
            return Err("Missing Symbol.hasInstance.".into());
        };
        let key = s[9] as u32;
        if let Some(method) = objects::get(c, constructor, key)?
            && !matches!(method, NULL | UNDEF)
        {
            let v = c.host_call(method, constructor, &[value])?;
            return Ok(c.truthy(v));
        }
        if !c.callable(constructor) {
            return Err("The right side of instanceof is not callable.".into());
        }
        ordinary(c, constructor, value)
    }

    unsafe extern "sysv64" fn test<const MODE: u8>(
        p: InstancePtr,
        a: u64,
        b: u64,
    ) -> OperationResult {
        // SAFETY: the stub holds the value and the constructor or prototype live.
        let c = unsafe { calls(p) };
        let result = match MODE {
            0 => check(c, a, b),
            1 => Ok(inherits(c, a, b)),
            _ => Ok(inherits(c, b, a)),
        };
        let value = result.map(u64::from).unwrap_or_else(|e| c.fail(e));
        OperationResult {
            value,
            exception: 0,
        }
    }

    pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
        slots[op::INSTANCE_OF_AND_CACHE] = test::<0> as *const ();
        slots[op::DEFAULT_HAS_INSTANCE] = test::<1> as *const ();
        slots[op::IS_PROTO_OF] = test::<2> as *const ();
    }
}
mod intrinsics;
mod module;
mod object_class;
mod symbols;

pub(super) fn validate_statics(layout: &mut Layout, image: &Image<'_>) -> Result<(), String> {
    module::State::new(layout, image).map(|_| ())
}

pub struct ValueEntry {
    pub closure: u32,
    pub parameters: usize,
    pub offset: usize,
}

/// Callable ClosureWords carry the boxed entry offset, distinct from the direct function body.
pub fn value_entries<'a>(image: &Image<'a>) -> impl Iterator<Item = ValueEntry> + 'a {
    const CLOSURE_WORDS: usize = 6;
    let code_len = image.executable().len();
    image
        .section(CLOSURE_WORDS)
        .unwrap_or_default()
        .chunks_exact(8)
        .filter_map(move |bytes| {
            let word = u64::from_le_bytes(bytes.try_into().unwrap());
            let offset = word as u32 as usize;
            // AOTClosureWord.h encodes arity inverted and carries new.target separately.
            if word >> 62 != 1 || !(1..code_len).contains(&offset) {
                return None;
            }
            Some(ValueEntry {
                closure: (word >> 32) as u32 & 0x3f_ffff,
                parameters: 15 - ((word >> 58) as usize & 15),
                offset,
            })
        })
}

unsafe fn invoke(
    pc: *mut u8,
    instance: *mut u64,
    callee: u64,
    receiver: u64,
    argc: usize,
    values: &[u64; 16],
) -> u64 {
    let result;
    // SAFETY: the caller has checked this entry's requirements. AOTConvention.h
    // pins the entry, instance and cage in r12–r14. Use SysV clobbers even on Win64.
    unsafe {
        asm!(
            "push rbx",
            "push rbp",
            "push r15",
            "lea r11, [rip + 2f]",
            "push r11",
            "mov r11, [r13]",
            "mov [r11 + {saved}], rsp",
            "sub rsp, 96",
            "movups xmm0, [r9 + 32]",
            "movups xmm1, [r9 + 48]",
            "movups xmm2, [r9 + 64]",
            "movups xmm3, [r9 + 80]",
            "movups xmm4, [r9 + 96]",
            "movups xmm5, [r9 + 112]",
            "movups [rsp], xmm0",
            "movups [rsp + 16], xmm1",
            "movups [rsp + 32], xmm2",
            "movups [rsp + 48], xmm3",
            "movups [rsp + 64], xmm4",
            "movups [rsp + 80], xmm5",
            "call r12",
            "mov r11, [r13]",
            "mov rsp, [r11 + {saved}]",
            "add rsp, 8",
            "2:",
            "pop r15",
            "pop rbp",
            "pop rbx",
            saved = const std::mem::offset_of!(RuntimeTable, return_stack),
            inlateout("r12") pc => _,
            inlateout("r13") instance => _,
            inlateout("r14") super::cage::base() => _,
            inlateout("rax") receiver => result,
            in("r8") callee,
            in("r10") argc,
            in("r9") values.as_ptr(),
            in("rdi") values[0],
            in("rsi") values[1],
            in("rdx") values[2],
            in("rcx") values[3],
            clobber_abi("sysv64"),
        );
    }
    result
}

/// One mapped image with its own module state, global object and heap.
pub struct Instance<'a> {
    image: Image<'a>,
    vm: Vm,
    table: Box<RuntimeTable>,
    executable: Box<[u64; 8]>,
    constructor_executable: Box<[u64; 8]>,
    bindings: host::Bindings,
    layout: Layout,
    globals: module::Globals,
    constants: constants::Constants,
    module: module::State,
}

impl<'a> Instance<'a> {
    pub fn new(image: &Image<'a>) -> Result<Self, String> {
        redjs::icu::initialize()?;
        let mut layout = Layout::new(image)?;
        let code = crate::engine::Image::map(image.code(), image.executable().len())?;
        layout.link_handlers(image, code.0)?;
        let mut vm = Vm::from_image(code)?;
        let globals = module::Globals::new(&mut vm, &mut layout, image)?;
        let constants = constants::Constants::new(&mut vm, &mut layout, image)?;
        let module = module::State::new(&mut layout, image)?;
        let mut instance = Self {
            image: *image,
            vm,
            globals,
            constants,
            module,
            table: Box::default(),
            executable: host::executable(false),
            constructor_executable: host::executable(true),
            bindings: host::Bindings::default(),
            layout,
        };
        guard::install(&mut instance.table);
        instance.bind_builtins()?;
        Ok(instance)
    }

    /// Return the redjs context of a pinned instance on its owning thread.
    ///
    /// # Safety
    /// The instance must stay at the same address for the duration of all uses.
    pub unsafe fn context(&mut self) -> *mut std::ffi::c_void {
        self.vm.native_cells.owner = std::ptr::from_mut(self).cast();
        self.vm.red_ctx()
    }

    /// Borrow the redjs context for native API installation on the owning thread.
    ///
    /// # Safety
    /// The callback must not leak the context, reenter the image, or retain unrooted JS handles.
    pub unsafe fn with_context<R>(&mut self, f: impl FnOnce(*mut std::ffi::c_void) -> R) -> R {
        f(self.vm.red_ctx())
    }

    /// Keep a borrowed redjs context current while invoking this instance.
    ///
    /// # Safety
    /// The callback must not move or replace the instance, leak the context, or use
    /// the context during an active mutable operation on the VM.
    pub unsafe fn with_context_mut<R>(
        &mut self,
        f: impl FnOnce(*mut std::ffi::c_void, &mut Self) -> R,
    ) -> R {
        let context = self.vm.red_ctx();
        f(context, self)
    }

    pub fn string(&mut self, text: &str) -> Result<Value, String> {
        self.vm.alloc_native(NativeCell::string(text))
    }

    pub fn text(&self, value: &Value) -> Result<String, String> {
        match self.vm.native_cell(self.vm.native_cells.check(value)?) {
            Some(NativeCell::String(s)) => Ok(s.to_string_lossy()),
            _ => Err("Expected an AOT string.".into()),
        }
    }

    pub fn array(&mut self, values: &[Value]) -> Result<Value, String> {
        let words = self.encode(values)?;
        self.vm.alloc_native(NativeCell::Array(Array::new(&words)?))
    }

    pub fn object(&mut self, fields: &[(&str, Value)]) -> Result<Value, String> {
        let mut keys = Vec::with_capacity(fields.len());
        let mut values = Vec::with_capacity(fields.len());
        for (name, value) in fields {
            keys.push(self.layout.key(&self.image, name)?);
            values.push(self.vm.native_cells.check(value)?);
        }
        let object = self.layout.object(None, keys, &values)?;
        self.vm.alloc_native(NativeCell::Object(object))
    }

    pub fn closure(&mut self, number: u32, captures: &[Value]) -> Result<Value, String> {
        let info = ClosureInfo::read(&self.image, number)?;
        if info.word >> 62 != 1 || info.count != info.references {
            return Err("Expected a callable AOT closure with boxed captures.".into());
        }
        let closure = Closure::new(info, &self.encode(captures)?)?;
        self.vm.alloc_native(NativeCell::Closure(closure))
    }

    fn encode(&self, values: &[Value]) -> Result<Vec<u64>, String> {
        values
            .iter()
            .map(|v| self.vm.native_cells.check(v))
            .collect()
    }

    /// Service pending collection requests after the host releases the frame's handles.
    pub fn after_wave(&mut self) {
        self.vm.after_host_wave();
    }

    pub fn collect(&mut self, full: bool) {
        self.vm.collect(full);
    }

    /// Run one trusted boxed function with up to fifteen arguments.
    ///
    /// # Safety
    /// Use trusted code with initialized instance fields, supported cell layouts and register-only
    /// callbacks. All callbacks must preserve the frame and exception conventions of the image.
    pub unsafe fn call(&mut self, callee: &Value, args: &[Value]) -> Result<Value, String> {
        let address = self.vm.native_cells.check(callee)?;
        let Some(NativeCell::Closure(c)) = self.vm.native_cell(address) else {
            return Err("Expected a callable AOT closure.".into());
        };
        let word = c.word();
        if word >> 62 != 1 || args.len() > 15 {
            return Err("Unexpected AOT entry kind or arity.".into());
        }
        let values = self.encode(args)?;
        self.layout.prepare(
            &self.image,
            self.vm.code.0,
            self.table.as_ptr(),
            &self.bindings.cells,
        );
        let mut calls = Calls {
            failed: 0,
            depth: 0,
            constants: &mut self.constants,
            globals: &mut self.globals,
            vm: &mut self.vm,
            layout: &mut self.layout,
            image: self.image,
            bindings: &self.bindings,
            error: None,
        };
        let result = calls.invoke_callback(address, UNDEF, &values);
        self.module.refresh(calls.vm, calls.layout)?;
        let bits = result?;
        let result = self.vm.native_cells.root(bits)?;
        self.vm.end_turn_gc();
        Ok(result)
    }
}

#[repr(C)]
struct Calls<'a> {
    failed: u64,
    depth: usize,
    globals: &'a mut module::Globals,
    constants: &'a mut constants::Constants,
    vm: &'a mut Vm,
    layout: &'a mut Layout,
    bindings: &'a host::Bindings,
    image: Image<'a>,
    error: Option<String>,
}

#[repr(C)]
struct OperationResult {
    value: u64,
    exception: u64,
}

impl Calls<'_> {
    fn invoke_callback(&mut self, callee: u64, receiver: u64, args: &[u64]) -> Result<u64, String> {
        self.invoke_entry(callee, receiver, args, false)
    }

    fn invoke_entry(
        &mut self,
        callee: u64,
        receiver: u64,
        args: &[u64],
        constructing: bool,
    ) -> Result<u64, String> {
        if self.depth >= 64 {
            return Err("Maximum AOT callback depth exceeded.".into());
        }
        let Some(NativeCell::Closure(closure)) = self.vm.native_cell(callee) else {
            return Err("Expected a callable image closure.".into());
        };
        let word = closure.word();
        let pc = word as u32 as usize;
        let argc = args.len();
        if word & (1 << 62) == 0
            || (!constructing && word >> 63 != 0)
            || argc > 15
            || !(1..self.image.executable().len()).contains(&pc)
        {
            return Err("Unsupported AOT callback entry or arity.".into());
        }
        let mut values = [UNDEF; 16];
        values[..argc].copy_from_slice(args);
        let code = self.vm.code.0.wrapping_add(pc);
        // SAFETY: the live closure and entry ABI were checked above.
        self.run_native(|instance| unsafe {
            invoke(code, instance, callee, receiver, argc, &values)
        })
    }

    fn run_native(&mut self, enter: impl FnOnce(*mut u64) -> u64) -> Result<u64, String> {
        if self.vm.terminating() {
            return Err("Worker terminated.".into());
        }
        let instance = self
            .layout
            .words
            .as_mut_ptr()
            .wrapping_add(self.layout.base);
        let table = self.layout.words[self.layout.base] as *mut RuntimeTable;
        self.layout.last_miss = None;
        self.layout.throw_origin = None;
        let mut active = Calls {
            failed: 0,
            depth: self.depth + 1,
            vm: self.vm,
            layout: self.layout,
            constants: self.constants,
            globals: self.globals,
            bindings: self.bindings,
            image: self.image,
            error: None,
        };
        // SAFETY: prepare installed the owning instance's table. The image is stopped
        // while we switch contexts. Nested callbacks return before the outer one resumes.
        unsafe {
            let outer = (*table).context;
            let previous = active.vm.native_cells.active;
            let saved = (*table).return_stack;
            (*table).context = std::ptr::from_mut(&mut active).cast();
            active.vm.native_cells.active = (*table).context;
            (*table).missing_slot = ENTRY_COUNT;
            (*table).failure_pc = 0;
            let outer_calls = operations::ACTIVE.replace((*table).context);
            let bits = enter(instance);
            operations::ACTIVE.set(outer_calls);
            active.end_loans(usize::MAX);
            active
                .layout
                .builders
                .retain(|&(depth, _), _| depth < active.depth);
            active.vm.native_cells.active = previous;
            (*table).return_stack = saved;
            (*table).context = outer;
            if active.vm.terminating() {
                return Err("Worker terminated.".into());
            }
            let missing = (*table).missing_slot;
            if missing != ENTRY_COUNT {
                return Err(format!(
                    "Unsupported AOT operation {}.",
                    super::table::entry_label(missing)
                ));
            }
            if let Some(mut error) = active.error {
                let offset = (*table).failure_pc.wrapping_sub(active.vm.code.0 as usize);
                if offset < active.image.executable().len() && !error.contains("image +0x") {
                    error.push_str(&format!(" (image +0x{offset:x})"));
                }
                return Err(error);
            }
            Ok(bits)
        }
    }

    fn fail(&mut self, error: String) -> u64 {
        self.failed = 1;
        self.error.get_or_insert(error);
        UNDEF
    }
}

mod arguments;
mod arrays;
mod checks;
mod classes;
mod collections;
mod data;
mod descriptors;
mod enumeration;
mod keyed;
mod objects;
mod operations;
mod private;
mod strings;
mod typed;
pub(crate) use typed::refresh_detached;
mod uri;
mod weak_map;
pub(super) use operations::install;
#[cfg(test)]
pub(crate) mod tests;
