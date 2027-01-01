//! Value entries of the Bun AOT v6 image.

use super::array::Array;
use super::cell::{Header, NativeCell};
use super::closure::{Closure, ClosureInfo};
use super::layout::Layout;
use super::{Image, RuntimeTable, Value, ENTRY_COUNT};
use crate::Vm;
use redjs::webapi::util::UNDEF;
#[cfg(all(target_arch = "x86_64", not(target_os = "linux")))]
use std::arch::asm;
#[cfg(target_arch = "aarch64")]
mod arm64;
#[cfg(target_arch = "aarch64")]
use arm64::invoke;
mod builder;
pub(crate) use builder::Storage as StringBuilder;
pub(crate) mod builtin;
mod callbacks;
mod concat;
mod promises;
pub(crate) use promises::{array_result, keyed_result, promise_finally, settlement, AsyncArray};
pub(super) mod suspend;
pub(crate) use suspend::resume;
mod date;
mod json;
mod locale;
pub(crate) use json::import_json;
pub(super) use locale::pattern::Formatter;
pub(crate) mod bigint;
mod boxed;
mod math;
mod numbers;
pub(crate) use numbers::parse_number;
mod proxy;
mod regexp;
mod side;
mod sort;
pub(crate) use callbacks::{
    coerce_bigint_word, coerce_string, construct, define_property, delete_property, dispatch,
    has_property, image_error, json_unbox, own_data, own_keys, plain_object, proxy_key_list,
    proxy_target, read_global, read_property, read_symbol, reflect_construct, registered_symbol,
    throw_host, wrapper_method, write_property,
};
mod constants;
mod control;
mod errors;
mod finalizers;
mod functions;
mod guard;
mod host;
mod instanceof;
mod intrinsics;
mod iterators;
mod module;
mod object_class;
mod safepoint;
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
            let offset = super::closure::entry_offset(word);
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

#[cfg(target_arch = "x86_64")]
macro_rules! call_image {
    ($asm:ident, [$($before:expr),* $(,)?], $($after:tt)*) => {
        $asm!(
            $($before,)*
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
            $($after)*
        )
    }
}

// Inline assembly's stack changes are invisible to the host's DWARF unwinder.
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[unsafe(naked)]
unsafe extern "C" fn invoke_linux(
    pc: *mut u8,
    instance: *mut u64,
    callee: u64,
    receiver: u64,
    argc: usize,
    values: &[u64; 16],
    cage: u64,
) -> u64 {
    use std::arch::naked_asm;
    call_image!(
        naked_asm,
        [
            ".cfi_startproc",
            "push rbp", ".cfi_def_cfa_offset 16", ".cfi_offset rbp, -16",
            "mov rbp, rsp", ".cfi_def_cfa_register rbp",
            "push rbx", ".cfi_offset rbx, -24",
            "push r12", ".cfi_offset r12, -32",
            "push r13", ".cfi_offset r13, -40",
            "push r14", ".cfi_offset r14, -48",
            "push r15", ".cfi_offset r15, -56",
            "mov r12, rdi",
            "mov r13, rsi",
            "mov r14, [rbp + 16]",
            "mov r10, r8",
            "mov r8, rdx",
            "mov rax, rcx",
            "mov rdi, [r9]",
            "mov rsi, [r9 + 8]",
            "mov rdx, [r9 + 16]",
            "mov rcx, [r9 + 24]",
        ],
        "pop r15", ".cfi_restore r15",
        "pop r14", ".cfi_restore r14",
        "pop r13", ".cfi_restore r13",
        "pop r12", ".cfi_restore r12",
        "pop rbx", ".cfi_restore rbx",
        "pop rbp", ".cfi_def_cfa rsp, 8", ".cfi_restore rbp",
        "ret",
        ".cfi_endproc",
        saved = const std::mem::offset_of!(RuntimeTable, return_stack),
    )
}

#[cfg(target_arch = "x86_64")]
unsafe fn invoke(
    pc: *mut u8,
    instance: *mut u64,
    callee: u64,
    receiver: u64,
    argc: usize,
    values: &[u64; 16],
) -> u64 {
    // SAFETY: the caller has checked this entry's requirements. AOTConvention.h
    // pins the entry, instance and cage in r12–r14. Use SysV clobbers even on Win64.
    #[cfg(target_os = "linux")]
    unsafe {
        invoke_linux(
            pc,
            instance,
            callee,
            receiver,
            argc,
            values,
            super::cage::base(),
        )
    }
    #[cfg(not(target_os = "linux"))]
    unsafe {
        let result;
        call_image!(
            asm,
            ["push rbx", "push rbp", "push r15"],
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
        result
    }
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
        #[cfg(windows)]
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

    /// Snapshot runtime counters and GC pause statistics for inspection.
    pub fn stats(&mut self) -> serde_json::Value {
        let mut stats = self.vm.stats();
        let (live, cached) = super::cage::usage();
        stats["cageLiveBytes"] = live.into();
        stats["cageCachedBytes"] = cached.into();
        stats["propertyCacheBytes"] = self.layout.property_cache_bytes().into();
        #[cfg(feature = "gc-profile")]
        if let Some(profile) = stats.get_mut("survival") {
            profile["staticLeafCandidateBytes"] = self.constants.static_leaf_bytes(&self.vm).into();
        }
        stats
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
            module: &mut self.module,
            constants: &mut self.constants,
            globals: &mut self.globals,
            vm: &mut self.vm,
            layout: &mut self.layout,
            image: self.image,
            bindings: &self.bindings,
            error: None,
        };
        let result = calls.invoke_callback(address, UNDEF, &values);
        calls.module.refresh(calls.vm, calls.layout)?;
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
    module: &'a mut module::State,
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
        self.invoke_entry(callee, receiver, args, None)
    }

    fn invoke_entry(
        &mut self,
        callee: u64,
        receiver: u64,
        args: &[u64],
        constructor: Option<u64>,
    ) -> Result<u64, String> {
        if self.depth >= 64 {
            return Err("Maximum AOT callback depth exceeded.".into());
        }
        let Some(NativeCell::Closure(closure)) = self.vm.native_cell(callee) else {
            return Err("Expected a callable image closure.".into());
        };
        let word = constructor.unwrap_or_else(|| closure.word());
        let pc = super::closure::entry_offset(word);
        let argc = args.len();
        if word & (1 << 62) == 0
            || (constructor.is_none() && word >> 63 != 0)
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
        self.layout.sync_cell_caches(self.vm.native_collections());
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
            module: self.module,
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
            active.vm.enter_image_scope();
            let bits = enter(instance);
            active.vm.leave_image_scope();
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
pub(crate) use descriptors::typed_index_name;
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
