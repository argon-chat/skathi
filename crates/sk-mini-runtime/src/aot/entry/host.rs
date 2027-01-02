use super::{Calls, Header, Instance, NativeCell, RuntimeTable, Value, Vm};
use crate::aot::abi::{
    builtin,
    host::{Owner, CELLS, CLASSES, FRESH_ARRAY_METHODS},
    js, ty,
};
use crate::aot::cell::Words;
use crate::aot::{layout::GENERIC_HOST_CLASS, word};
use crate::engine::V;
use redjs::webapi::util::{cf_argc, cf_this};
use rustc_hash::FxHashMap;
use std::collections::HashMap;
use std::ffi::c_void;

const BUILTIN_CELLS: usize = 59;
const BUILTIN_MASK: u32 = 0x00ff_ffff;
pub(super) const GETTER: u32 = 1 << 24;
pub(super) const SETTER: u32 = 2 << 24;
const VALUE: u32 = 3 << 24;

#[cfg(test)]
mod tests;

struct Binding {
    constructor: Value,
    receiver: Words,
    prototype: Value,
}

struct HostTemplates {
    function: Words,
    object: Words,
    constructor: Words,
    length: u32,
    name: u32,
}

impl Vm {
    pub(crate) fn returns_fresh_array(&self, function: V) -> bool {
        FRESH_ARRAY_METHODS.iter().any(|&(class, name)| {
            self.host_prototype(class)
                .and_then(|proto| self.host_field(Some(proto), name))
                == Some(function)
        })
    }
}

#[derive(Default)]
pub(super) struct Bindings {
    pub(super) cells: Vec<u64>,
    pub(super) host_roots: Vec<Value>,
    adapter: Option<HostTemplates>,
    classes: HashMap<&'static str, Binding>,
    prototypes: FxHashMap<V, &'static str>,
    pub(super) constructors: FxHashMap<u32, &'static super::builtin::Registration>,
    pub(super) handlers: FxHashMap<u32, super::builtin::Handler>,
    pub(super) dispatch: FxHashMap<u64, u32>,
    pub(super) intrinsics: FxHashMap<u32, Value>,
}

pub(super) fn executable(constructor: bool) -> Box<[u64; 8]> {
    let mut executable = Box::new([0; 8]);
    executable[0] = Header::native_executable().bits();
    executable[0x28 / 8] = dispatch::<false, false> as *const () as u64;
    executable[0x30 / 8] = if constructor {
        dispatch::<true, false> as *const () as u64
    } else {
        non_constructor as *const () as u64
    };
    // NativeExecutable::indexOfBoxedCall is 255 for an ordinary native callback.
    executable[0x38 / 8] = 255 << 8;
    executable
}

impl Bindings {
    pub(super) fn module_function(&self, vm: &mut Vm) -> Result<Value, String> {
        let adapter = self
            .adapter
            .as_ref()
            .ok_or("Missing AOT host function template.")?;
        vm.alloc_native(NativeCell::Method(
            adapter.function.clone(),
            crate::engine::U,
        ))
    }

    pub(super) fn wrap(&self, vm: &mut Vm, handle: crate::engine::V) -> Result<u64, String> {
        if let Some(bits) = vm.host_primitive(handle)? {
            return Ok(bits);
        }
        if let Some(&bits) = vm.native_cells.wrappers.get(&handle) {
            return Ok(bits);
        }
        if let Some(bits) = super::typed::wrap(self, vm, handle)? {
            return Ok(bits);
        }
        let HostTemplates {
            function,
            object,
            constructor,
            length,
            name,
        } = self
            .adapter
            .as_ref()
            .ok_or("The redjs adapter is not initialized.")?;
        let binding = vm
            .host_parent(handle)
            .and_then(|p| self.prototypes.get(&p))
            .and_then(|name| self.classes.get(name));
        let cell = if vm.is_host_constructor(handle) {
            NativeCell::Method(constructor.clone(), handle)
        } else if vm.callable(handle) {
            NativeCell::Method(function.clone(), handle)
        } else if vm.is_promise_handle(handle) {
            let mut words = Words::new(4);
            words[0] = Header::promise().bits();
            NativeCell::Host(words, handle)
        } else {
            let mut words = binding.map_or(object, |class| &class.receiver).clone();
            if vm.is_host_error(handle) {
                words[0] = Header::with_kind(words[0], ty::ERROR_INSTANCE);
            }
            NativeCell::Host(words, handle)
        };
        let bits = vm.alloc_image_cell(cell)?;
        if vm.is_promise_handle(handle) {
            vm.native_cells.prototypes.insert(
                bits,
                self.intrinsics[&super::intrinsics::PROMISE_PROTOTYPE].bits,
            );
        } else if let Some(arity) = vm.promise_function_arity(handle) {
            let empty = vm.alloc_native(NativeCell::string(""))?.bits;
            for (key, value) in [
                (*length, redjs::webapi::util::enc_i32(arity)),
                (*name, empty),
            ] {
                vm.native_cells.builtin_property(
                    bits,
                    key,
                    value,
                    super::descriptors::CONFIGURABLE,
                );
            }
        } else if let Some(class) = binding {
            vm.native_cells
                .prototypes
                .insert(bits, class.prototype.bits);
        } else if vm.is_host_error(handle) {
            vm.native_cells.prototypes.insert(
                bits,
                self.intrinsics[&builtin::Error.prototype.unwrap()].bits,
            );
        }
        vm.bind_wrapper(handle, bits);
        Ok(bits)
    }
}

impl Instance<'_> {
    /// Share a value registered by the redjs host with this image.
    pub fn import_global(&mut self, name: &str) -> Result<(), String> {
        let handle = self
            .vm
            .host_property(None, name)?
            .ok_or_else(|| format!("Missing redjs global {name}."))?;
        let bits = self.bindings.wrap(&mut self.vm, handle)?;
        let key = self.layout.intern(&self.image, name)?;
        self.bind_host_global(name, key, bits)
    }

    fn bind_host_global(&mut self, name: &str, key: u32, bits: u64) -> Result<(), String> {
        self.globals.set(&mut self.vm, key, bits)?;
        if let Some(attrs) = self.vm.host_global_attributes(name) {
            self.vm
                .native_cells
                .descriptors
                .entry(self.globals.object.bits)
                .or_default()
                .insert(key, attrs);
        }
        Ok(())
    }

    /// Share registered host functions referenced by name in the image.
    pub fn import_globals_with_prefix(&mut self, prefix: &str) -> Result<(), String> {
        for name in self.vm.host_globals(prefix) {
            if self.layout.key(&self.image, &name).is_ok() {
                self.import_global(&name)?;
            }
        }
        Ok(())
    }

    /// Import the host's data properties while preserving image intrinsics and lazy accessors.
    pub fn import_host_globals(&mut self) -> Result<(), String> {
        self.bind_host_cells()?;
        for (name, handle) in self.vm.host_global_fields() {
            let key = self.layout.intern(&self.image, &name)?;
            if self.globals.get(key).is_none() {
                let bits = self.bindings.wrap(&mut self.vm, handle)?;
                self.bind_host_global(&name, key, bits)?;
            }
        }
        Ok(())
    }

    pub(super) fn bind_builtins(&mut self) -> Result<(), String> {
        let keys = self.image.records(BUILTIN_CELLS, 4)?;
        let object = self.layout.object(Some(GENERIC_HOST_CLASS), vec![], &[])?;
        self.bindings.adapter = Some(HostTemplates {
            function: self.function_template(false),
            object,
            constructor: self.function_template(true),
            length: self.layout.intern(&self.image, "length")?,
            name: self.layout.intern(&self.image, "name")?,
        });
        self.bind_intrinsics()?;
        self.bindings.cells.resize(keys.len() / 4, 0);
        for (i, key) in keys.chunks_exact(4).enumerate() {
            let raw = word(key, 0);
            let id = match raw & !BUILTIN_MASK {
                0 | VALUE => raw & BUILTIN_MASK,
                GETTER | SETTER => raw,
                _ => continue,
            };
            if let Some(value) = self.bindings.intrinsics.get(&id) {
                self.bindings.cells[i] = value.bits;
                continue;
            }
            if id == js::GLOBAL_THIS {
                self.bindings.cells[i] = self.globals.object.bits;
            }
        }
        self.bind_host_cells()
    }

    fn bind_host_cells(&mut self) -> Result<(), String> {
        for &(_, name) in CLASSES {
            if let Some(key) = self.layout.lookup(&self.image, name)
                && self.globals.get(key).is_none()
                && self.vm.host_class(name).is_some()
            {
                let bits = self.bind_class(name)?.constructor.bits;
                self.bind_host_global(name, key, bits)?;
            }
        }
        for (i, key) in self
            .image
            .records(BUILTIN_CELLS, 4)?
            .chunks_exact(4)
            .enumerate()
        {
            if self.bindings.cells[i] != 0 {
                continue;
            }
            let raw = word(key, 0);
            let Ok(index) = CELLS.binary_search_by_key(&(raw & BUILTIN_MASK), |row| row.0) else {
                continue;
            };
            let (_, owner, name) = &CELLS[index];
            let kind = raw & !BUILTIN_MASK;
            let receiver = match owner {
                Owner::Global => {
                    if matches!(kind, 0 | VALUE)
                        && let Some(key) = self.layout.lookup(&self.image, name)
                        && let Some(bits) = self.globals.get(key)
                    {
                        self.bindings
                            .host_roots
                            .push(self.vm.native_cells.root(bits)?);
                        self.bindings.cells[i] = bits;
                        continue;
                    }
                    if self.vm.host_class(name).is_some()
                        && CLASSES.iter().any(|row| row.1 == *name)
                    {
                        self.bind_class(name)?;
                    }
                    None
                }
                Owner::Static(owner) => {
                    let Some(handle) = self.vm.host_field(None, owner) else {
                        continue;
                    };
                    Some(handle)
                }
                Owner::Prototype(owner) => {
                    let Some(prototype) = self.vm.host_prototype(owner) else {
                        continue;
                    };
                    self.bind_class(owner)?;
                    Some(prototype)
                }
            };
            // An eager accessor read would use the holder as its receiver.
            let handle = match kind {
                GETTER | SETTER => self.vm.host_accessor(receiver, name, kind == SETTER),
                0 | VALUE => self.vm.host_field(receiver, name),
                _ => None,
            };
            if let Some(handle) = handle {
                let bits = self.bindings.wrap(&mut self.vm, handle)?;
                self.bindings
                    .host_roots
                    .push(self.vm.native_cells.root(bits)?);
                self.bindings.cells[i] = bits;
            }
        }
        Ok(())
    }

    pub(super) fn native_function(
        &mut self,
        constructor: bool,
        target: crate::engine::V,
    ) -> Result<Value, String> {
        let words = self.function_template(constructor);
        self.vm.alloc_native(NativeCell::Method(words, target))
    }

    pub(super) fn builtin_constructor(&mut self, name: &str) -> Result<Value, String> {
        let header = Header::builtin_constructor(name).bits();
        let internal = Header::kind(header) == ty::INTERNAL_FUNCTION;
        let mut words = self.function_template(internal);
        words[0] = header;
        if !internal {
            // JSFunction stubs read and cache boxed calls through the executable, not a code pointer.
            words[3] = self.constructor_executable.as_ptr() as u64;
        }
        self.vm
            .alloc_native(NativeCell::Method(words, crate::engine::U))
    }

    fn function_template(&self, constructor: bool) -> Words {
        let mut words = if constructor {
            let mut w = Words::new(6);
            w[0] = Header::constructor().bits();
            w[2] = dispatch::<false, false> as *const () as u64;
            w[3] = dispatch::<true, false> as *const () as u64;
            w
        } else {
            let mut w = Words::new(4);
            w[0] = Header::method().bits();
            w[3] = self.executable.as_ptr() as u64;
            w
        };
        words[if constructor { 5 } else { 2 }] = self.table.as_ptr() as u64;
        words
    }

    fn bind_class(&mut self, name: &str) -> Result<&Binding, String> {
        let Some(&(class, name)) = CLASSES.iter().find(|(_, n)| *n == name) else {
            return Err(format!("Unsupported AOT host class {name}."));
        };

        if self.bindings.classes.contains_key(name) {
            return Ok(&self.bindings.classes[name]);
        }
        let (ctor, proto) = self
            .vm
            .host_class(name)
            .ok_or_else(|| format!("Missing redjs prototype for {name}."))?;
        let bits = self.bindings.wrap(&mut self.vm, ctor)?;
        let constructor = self.vm.native_cells.root(bits)?;
        // Prototype methods must remain inherited so instances can shadow them.
        let receiver = self.layout.object(Some(class), vec![], &[])?;
        let bits = self.bindings.wrap(&mut self.vm, proto)?;
        let prototype = self.vm.native_cells.root(bits)?;
        if name == "DOMException" {
            self.vm.native_cells.prototypes.insert(
                bits,
                self.bindings.intrinsics[&builtin::Error.prototype.unwrap()].bits,
            );
        }
        self.bindings.prototypes.insert(proto, name);
        let key = self.layout.intern(&self.image, "prototype")?;
        self.vm
            .native_cells
            .members
            .entry(constructor.bits)
            .or_default()
            .insert(key, prototype.bits);
        Ok(self.bindings.classes.entry(name).or_insert(Binding {
            constructor,
            receiver,
            prototype,
        }))
    }

    /// Construct a redjs receiver and expose the native methods named by the image.
    pub fn construct(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let binding = self.bind_class(name)?;
        let object = binding.receiver.clone();
        let prototype = binding.prototype.bits;
        let receiver = self.vm.construct_host(name, &self.encode(args)?)?;
        let value = self.vm.alloc_native(NativeCell::Host(object, receiver))?;
        self.vm
            .native_cells
            .prototypes
            .insert(value.bits, prototype);
        self.vm.bind_wrapper(receiver, value.bits);
        Ok(value)
    }
}

impl Calls<'_> {
    fn builtin_value(&mut self, raw: u32) -> Result<u64, String> {
        let id = raw & BUILTIN_MASK;
        if let Ok(index) = CELLS.binary_search_by_key(&id, |row| row.0) {
            let (_, owner, name) = &CELLS[index];
            if matches!(owner, Owner::Global) {
                let key = self.layout.intern(&self.image, name)?;
                if let Some(value) = super::objects::get(self, self.globals.object.bits, key)? {
                    return Ok(value);
                }
            }
        }
        if let Some(value) = self.bindings.intrinsics.get(&id) {
            return Ok(value.bits);
        }
        let keys = self.image.records(BUILTIN_CELLS, 4)?;
        Ok(keys
            .chunks_exact(4)
            .zip(&self.bindings.cells)
            .find_map(|(key, &bits)| {
                let key = word(key, 0);
                (bits != 0 && (key == raw || key == id)).then_some(bits)
            })
            .unwrap_or(super::UNDEF))
    }
    pub(super) fn revoker(&mut self, proxy: u64) -> Result<u64, String> {
        let mut words = Words::new(6);
        words[..4].copy_from_slice(&self.bindings.adapter.as_ref().unwrap().function);
        // Bound functions with no target carry the revocable proxy as their only edge.
        words[5] = proxy;
        self.vm.alloc_image_cell(NativeCell::Bound(words))
    }

    pub(super) fn bind_method(&mut self, callee: u64, args: &[u64]) -> Result<u64, String> {
        let template = &self.bindings.adapter.as_ref().unwrap().function;
        let mut words = Words::new(6 + args.len().saturating_sub(1));
        words[..4].copy_from_slice(template);
        if let Some(NativeCell::Bound(old)) = self.vm.native_cell(callee)
            && old[4] != 0
        {
            let suffix = args.get(1..).unwrap_or_default();
            words = Words::new(old.len() + suffix.len());
            words[..old.len()].copy_from_slice(old);
            words[old.len()..].copy_from_slice(suffix);
        } else if self.callable(callee) {
            words[4] = callee;
            words[5] = args.first().copied().unwrap_or(super::UNDEF);
            words[6..].copy_from_slice(args.get(1..).unwrap_or_default());
        } else {
            return Err("Function.bind requires a callable receiver.".into());
        }
        words[0] = self.layout.bound_function_header()?.bits();
        self.vm.alloc_image_cell(NativeCell::Bound(words))
    }

    pub(super) fn cache_host_prototype(&mut self, receiver: u64, parent: V) -> Result<(), String> {
        let bits = self.bindings.wrap(self.vm, parent)?;
        self.vm.native_cells.prototypes.insert(receiver, bits);
        self.vm.native_store(receiver);
        Ok(())
    }

    pub(super) fn host_construct(
        &mut self,
        callee: u64,
        new_target: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        self.dispatch_host(callee, new_target, args, true)
    }

    pub(super) fn host_call(
        &mut self,
        callee: u64,
        receiver: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        self.dispatch_host(callee, receiver, args, false)
    }

    fn dispatch_host(
        &mut self,
        callee: u64,
        receiver: u64,
        args: &[u64],
        constructing: bool,
    ) -> Result<u64, String> {
        let function = match self.vm.native_cell(callee) {
            Some(NativeCell::Closure(_)) => return self.invoke_callback(callee, receiver, args),
            Some(NativeCell::Bound(words)) => {
                let (target, this) = (words[4], words[5]);
                if target == 0 {
                    return super::proxy::revoke(self, callee);
                }
                if words.len() == 6 {
                    return self.host_call(target, this, args);
                }
                let mut values = Vec::with_capacity(words.len() - 6 + args.len());
                values.extend_from_slice(&words[6..]);
                values.extend_from_slice(args);
                return self.host_call(target, this, &values);
            }
            Some(NativeCell::Method(_, function)) => *function,
            _ => {
                if let Some(proxy) = super::proxy::of(self, callee) {
                    return proxy.apply(self, receiver, args);
                }
                return Err("Invalid AOT host callee.".into());
            }
        };
        if function == crate::engine::U {
            if let Some(&id) = self.bindings.dispatch.get(&callee) {
                return self.call_builtin(id, receiver, args, constructing);
            }
            if let Some(result) = super::module::dispatch(self, callee, args, constructing) {
                return result;
            }
        } else if self.vm.is_host_constructor(function) {
            if constructing {
                let value = self.vm.construct_host_handle(function, args)?;
                let bits = self.bindings.wrap(self.vm, value)?;
                if let Some(proto) = self.vm.host_parent(value) {
                    self.cache_host_prototype(bits, proto)?;
                }
                return Ok(bits);
            }
            if let Some((name, _)) = self
                .bindings
                .classes
                .iter()
                .find(|(_, b)| b.constructor.bits == callee)
            {
                return Err(format!("The {name} constructor requires new."));
            }
        }
        let handle = self
            .vm
            .call_host(function, receiver, self.globals.object.bits, args)?;
        self.bindings.wrap(self.vm, handle)
    }

    fn call_builtin(
        &mut self,
        id: u32,
        receiver: u64,
        args: &[u64],
        constructing: bool,
    ) -> Result<u64, String> {
        if let Some(registration) = self.bindings.constructors.get(&id) {
            let name = registration.spec.name;
            let handler = if constructing {
                registration.construct.ok_or_else(|| {
                    format!("{name} is not a constructor. Call {name} without new.")
                })?
            } else {
                registration
                    .call
                    .ok_or_else(|| format!("The {name} constructor requires new."))?
            };
            return handler(self, id, receiver, args);
        }
        if constructing {
            return Err("The AOT method is not a constructor.".into());
        }
        self.intrinsic(id, receiver, args)
    }

    pub(super) fn host_get(
        &mut self,
        handle: crate::engine::V,
        key: u32,
    ) -> Result<Option<u64>, String> {
        let Some(name) = self.layout.name(&self.image, key) else {
            return Ok(None);
        };
        let prop = self.vm.host_property(Some(handle), &name)?;
        prop.map(|h| self.bindings.wrap(self.vm, h)).transpose()
    }
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn non_constructor(table: *const RuntimeTable, _frame: *mut c_void) -> u64 {
    // SAFETY: the callee's scope is the current table throughout a native call.
    let c = unsafe { &mut *(*table).context.cast::<Calls<'_>>() };
    super::errors::host_exception(c, "This host function is not a constructor.")
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn fill_value(p: *const *const RuntimeTable, raw: u32) -> super::OperationResult {
    // SAFETY: the builtin table is pinned by the active realm.
    let c = unsafe { super::operations::calls(p) };
    let value = c.builtin_value(raw).unwrap_or_else(|e| c.fail(e));
    super::OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn custom_getter(
    p: *const *const RuntimeTable,
    receiver: u64,
    _overload: u32,
    key: u32,
) -> super::OperationResult {
    // SAFETY: the calling stub retains the receiver through getter dispatch.
    let c = unsafe { super::operations::calls(p) };
    let value = super::objects::get(c, receiver, key)
        .map(|v| v.unwrap_or(super::UNDEF))
        .unwrap_or_else(|e| c.fail(e));
    super::OperationResult {
        value,
        exception: 0,
    }
}

// The mini host has one virtual call target. The callee and realm come from the frame.
#[cfg(target_arch = "x86_64")]
pub(super) static CALL_LINK: unsafe extern "sysv64" fn() = dispatch::<false, true>;
#[cfg(target_arch = "aarch64")]
pub(super) static CALL_LINK: unsafe extern "C" fn() = dispatch::<false, true>;

// CallEngineCallee has already spilled the arguments. Dispatch fills in the
// two-word frame record above the code block.
#[skathi_macros::aot_fn]
#[unsafe(naked)]
pub(super) unsafe fn virtual_call() {
    #[cfg(target_arch = "aarch64")]
    std::arch::naked_asm!(
        "ldr x0, [x26]",
        "sub x1, sp, #16",
        "ldr x16, [x0, #{link}]",
        "ldr x16, [x16]",
        "br x16",
        link = const crate::aot::abi::op::CALL_LINK_INFO_FOR_CALL * size_of::<usize>(),
    );
    #[cfg(target_arch = "x86_64")]
    std::arch::naked_asm!(
        "mov rdi, [r13]",
        "lea rsi, [rsp - 8]",
        "mov r11, [rdi + {link}]",
        "jmp [r11]",
        link = const crate::aot::abi::op::CALL_LINK_INFO_FOR_CALL * size_of::<usize>(),
    )
}

// Native host calls receive the table as their first argument, even when the
// host frame has repurposed the instance register.
#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn dispatch<const CONSTRUCT: bool, const ENGINE: bool>() {
    #[cfg(target_arch = "aarch64")]
    std::arch::naked_asm!(
        "stp x0, x30, [sp, #-16]!",
        "mov x17, x0",
        "bl {poll}",
        "bl {callback}",
        "ldp x16, x30, [sp], #16",
        "ldr x17, [x16, #{context}]",
        "ldr x17, [x17, #{failed}]",
        "cbnz x17, 2f",
        ".if {engine}",
        "cbnz x0, 3f",
        "mov sp, x29",
        "ldp x29, x30, [sp], #16",
        "add sp, sp, #64",
        "ldr x17, [x16, #{handler}]",
        "br x17",
        "3:",
        ".endif",
        "ret",
        "2:",
        "ldr x17, [x16, #{saved}]",
        "mov sp, x17",
        "ldr x17, [sp]",
        "mov x0, #0",
        "br x17",
        context = const std::mem::offset_of!(RuntimeTable, context),
        saved = const std::mem::offset_of!(RuntimeTable, return_stack),
        failed = const std::mem::offset_of!(Calls, failed),
        callback = sym callback::<CONSTRUCT>,
        poll = sym super::safepoint::poll,
        handler = const crate::aot::abi::op::HANDLE_EXCEPTION * 8,
        engine = const ENGINE as usize,
    );
    #[cfg(target_arch = "x86_64")]
    std::arch::naked_asm!(
        "mov rax, rdi",
        "call {poll}",
        "push rdi",
        "call {callback}",
        "pop r11",
        "mov r10, [r11 + {context}]",
        "cmp qword ptr [r10 + {failed}], 0",
        "jne 2f",
        // An engine callee returns without a VM exception check. Undo its
        // register saves and four spilled argument slots before unwinding.
        ".if {engine}",
        "test rax, rax",
        "jnz 3f",
        "mov r14, [rbp - 8]",
        "mov r15, [rbp - 16]",
        "mov rsp, rbp",
        "pop rbp",
        "pop r10",
        "add rsp, 32",
        "push r10",
        "jmp qword ptr [r11 + {handler}]",
        "3:",
        ".endif",
        "ret",
        "2:",
        "mov rsp, [r11 + {saved}]",
        "pop r11",
        "xor eax, eax",
        "jmp r11",
        context = const std::mem::offset_of!(RuntimeTable, context),
        saved = const std::mem::offset_of!(RuntimeTable, return_stack),
        failed = const std::mem::offset_of!(Calls, failed),
        callback = sym callback::<CONSTRUCT>,
        poll = sym super::safepoint::poll,
        handler = const crate::aot::abi::op::HANDLE_EXCEPTION * 8,
        engine = const ENGINE as usize,
    );
}

#[skathi_macros::aot_fn]
unsafe fn callback<const CONSTRUCT: bool>(table: *const RuntimeTable, frame: *mut c_void) -> u64 {
    // SAFETY: JSFunction's scope is the stable table. The image provides the six
    // fixed CallFrame words followed by the declared number of arguments.
    let (calls, callee, receiver, args) = unsafe {
        let calls = &mut *(*table).context.cast::<Calls<'_>>();
        let words = frame.cast::<u64>();
        let args = std::slice::from_raw_parts(words.add(6), cf_argc(frame) as usize);
        (calls, *words.add(3), cf_this(frame), args)
    };
    let result = if CONSTRUCT {
        calls.host_construct(callee, callee, args)
    } else {
        calls.host_call(callee, receiver, args)
    };
    match result {
        Ok(bits) => bits,
        Err(error) => super::errors::host_exception(calls, &error),
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn lazy_host_prototype_survives_a_minor_collection() {
    use redjs::webapi::util::{define, new_object, UNDEF};

    super::tests::fixture(
        "(target: object) { return Object.getPrototypeOf(target); }",
        |m, f| {
            // SAFETY: the receiver and its prototype belong to this context and are published together.
            unsafe {
                m.with_context(|g| {
                    let target = new_object(g, new_object(g, UNDEF));
                    define(g, redjs::glue::rjs_global(g), "target", target, 0);
                });
            }
            m.import_global("target").unwrap();
            let target = m.global("target").unwrap();
            m.collect(true);
            assert!(!m.vm.native_cells.prototypes.contains_key(&target.bits));
            // SAFETY: the boxed entry reads the prototype of the rooted receiver.
            let parent = unsafe { m.call(f, std::slice::from_ref(&target)) }
                .unwrap()
                .bits;
            assert_eq!(m.vm.native_cells.prototypes[&target.bits], parent);
            m.collect(false);
            assert!(m.vm.native_cell(parent).is_some());
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn js_function_constructors_support_boxed_calls_and_construction() {
    use crate::aot::{abi::builtin, entry::tests::compile, Image};

    let bytes = compile(
        r#"
        function call(fn: (arg: unknown) => unknown, arg: unknown) { return fn(arg); }
        const str = Reflect.construct(String, [false]);
        const num = new Number(true);
        const flag = new Boolean(0.5);
        const promise = new Promise(resolve => resolve(1));
        globalThis.result = call(String, false) === "false" && call(Number, true) === 1 &&
            call(Boolean, 0.5) === true && str.valueOf() === "false" &&
            num.valueOf() === 1 && flag.valueOf() && promise instanceof Promise;
        "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    for class in [
        builtin::Boolean,
        builtin::Number,
        builtin::String,
        builtin::Promise,
    ] {
        let bits = m.bindings.intrinsics[&class.id].bits;
        let Some(NativeCell::Method(words, _)) = m.vm.native_cell(bits) else {
            panic!("Missing {} constructor", class.name);
        };
        assert_eq!(Header::kind(words[0]), ty::JS_FUNCTION);
        assert_eq!(words[2], m.table.as_ptr() as u64);
        assert_eq!(words[3], m.constructor_executable.as_ptr() as u64);
    }
    // SAFETY: the module runs synchronously with a live image and instance.
    unsafe { m.evaluate(1) }.unwrap();
    assert_eq!(m.global("result").unwrap().as_bool(), Some(true));
}
