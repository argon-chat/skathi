use super::{
    operations::calls, Image, Instance, Layout, NativeCell, OperationResult, RuntimeTable, Value,
    Vm, ENTRY_COUNT, UNDEF,
};
use crate::aot::abi::{js, module_kind, op};
use crate::aot::{range, wide, word, MODULE_SIZE, PROGRAM_TABLES};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

mod globals {
    use super::super::{
        descriptors, objects, operations::calls, Calls, OperationResult, RuntimeTable, ENTRY_COUNT,
        UNDEF,
    };
    use crate::aot::abi::{global_step, op};

    type InstancePtr = *const *const RuntimeTable;

    pub(super) fn missing(c: &mut Calls<'_>, key: u32) -> String {
        let name = c
            .layout
            .name(&c.image, key)
            .unwrap_or_else(|| key.to_string());
        let message = format!("{name} is not defined.");
        super::super::errors::raise(c, crate::aot::abi::builtin::ReferenceError.id, &message);
        message
    }

    unsafe extern "sysv64" fn get<const TYPEOF: bool>(
        p: InstancePtr,
        key: u32,
        _cache: usize,
    ) -> OperationResult {
        // SAFETY: the installed instance owns the identifier and globals throughout this lookup.
        let c = unsafe { calls(p) };
        let result = objects::get(c, c.globals.object.bits, key).and_then(|v| match v {
            Some(value) => Ok(value),
            None if TYPEOF => Ok(UNDEF),
            None => Err(missing(c, key)),
        });
        OperationResult {
            value: result.unwrap_or_else(|e| c.fail(e)),
            exception: 0,
        }
    }

    unsafe extern "sysv64" fn set<const STRICT: bool>(
        p: InstancePtr,
        key: u32,
        _cache: usize,
        value: u64,
    ) -> u64 {
        // SAFETY: the calling frame keeps the assigned value live across a possible setter.
        let c = unsafe { calls(p) };
        let global = c.globals.object.bits;
        let result = (|| {
            if STRICT && !objects::has(c, global, key)? {
                return Err(missing(c, key));
            }
            objects::assign(c, global, key, value, STRICT)
        })();
        if let Err(e) = result {
            c.fail(e);
        }
        0
    }

    unsafe extern "sysv64" fn delete(p: InstancePtr, key: u32) -> OperationResult {
        // SAFETY: this operation runs synchronously on the owning instance.
        let c = unsafe { calls(p) };
        let value = objects::delete(c, c.globals.object.bits, key, false)
            .map(u64::from)
            .unwrap_or_else(|e| c.fail(e));
        OperationResult {
            value,
            exception: 0,
        }
    }

    fn declare(c: &mut Calls<'_>, key: u32, step: u32, function: bool) -> Result<(), String> {
        let global = c.globals.object.bits;
        let present = c.globals.get(key).is_some();
        match step {
            // Module lexical bindings live in image statics, outside the global object.
            global_step::FIND_DUPLICATE => Ok(()),
            global_step::CHECK_PROPERTY | global_step::CREATE => {
                if !present && !descriptors::extensible(c, global) {
                    return Err(
                        "Cannot declare a variable on a non-extensible global object.".into(),
                    );
                }
                if function
                    && present
                    && !descriptors::configurable(c, global, key)
                    && !(descriptors::is_enumerable(c, global, key)
                        && matches!(
                            descriptors::write_mode(c, global, key)?,
                            descriptors::Write::Store
                        ))
                {
                    return Err(
                        "Cannot replace a protected global property with a function.".into(),
                    );
                }
                if step == global_step::CREATE
                    && (!present || function && descriptors::configurable(c, global, key))
                {
                    descriptors::define_field(c, global, key, UNDEF)?;
                }
                Ok(())
            }
            _ => Err("Unknown global declaration step.".into()),
        }
    }

    unsafe extern "sysv64" fn declare_global(
        p: InstancePtr,
        key: u32,
        step: u32,
        function: u32,
    ) -> u64 {
        // SAFETY: the declaration key belongs to the active image.
        let c = unsafe { calls(p) };
        if let Err(e) = declare(c, key, step, function != 0) {
            c.fail(e);
        }
        0
    }

    pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
        slots[op::GET_FREE_NAME] = get::<false> as *const ();
        slots[op::GET_FREE_NAME_FOR_TYPE_OF] = get::<true> as *const ();
        slots[op::SET_FREE_NAME] = set::<true> as *const ();
        slots[op::SET_FREE_NAME_SLOPPY] = set::<false> as *const ();
        slots[op::DELETE_FREE_NAME] = delete as *const ();
        slots[op::DECLARE_GLOBAL] = declare_global as *const ();
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::aot::entry::{callbacks, tests::fixture};
        use redjs::webapi::util::enc_i32;

        #[test]
        #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
        fn free_names_distinguish_typeof_declarations_and_strict_assignment() {
            fixture("(){return 1;}", |m, _| {
                // SAFETY: the fixture remains pinned until all calls have returned.
                unsafe { m.context() };
                callbacks::with_frame(&mut m.vm, |c| {
                    let key = c.layout.intern(&c.image, "temporary")?;
                    // SAFETY: each call borrows this frame's identifier table and global object.
                    unsafe {
                        assert_eq!(
                            c.run_native(|p| get::<true>(p.cast(), key, 0).value)?,
                            UNDEF
                        );
                        assert!(c
                            .run_native(|p| get::<false>(p.cast(), key, 0).value)
                            .is_err());
                        let error = crate::aot::entry::errors::take_exception(c)?;
                        let proto = c.bindings.intrinsics
                            [&crate::aot::abi::builtin::ReferenceError.prototype.unwrap()]
                            .bits;
                        assert_eq!(objects::parent(c, error), proto);
                        assert!(c
                            .run_native(|p| set::<true>(p.cast(), key, 0, enc_i32(1)))
                            .is_err());
                        let error = crate::aot::entry::errors::take_exception(c)?;
                        assert_eq!(objects::parent(c, error), proto);
                        c.run_native(|p| set::<false>(p.cast(), key, 0, enc_i32(2)))?;
                        for step in [
                            global_step::FIND_DUPLICATE,
                            global_step::CHECK_PROPERTY,
                            global_step::CREATE,
                        ] {
                            c.run_native(|p| declare_global(p.cast(), key, step, 0))?;
                        }
                        assert_eq!(
                            c.run_native(|p| get::<false>(p.cast(), key, 0).value)?,
                            enc_i32(2)
                        );
                        c.run_native(|p| set::<true>(p.cast(), key, 0, enc_i32(3)))?;
                        assert_eq!(c.globals.get(key), Some(enc_i32(3)));
                        assert_eq!(c.run_native(|p| delete(p.cast(), key).value)?, 1);
                        assert!(c.globals.get(key).is_none());
                        c.run_native(|p| declare_global(p.cast(), key, global_step::CREATE, 1))?;
                        assert_eq!(c.globals.get(key), Some(UNDEF));
                    }
                    Ok(())
                })
                .unwrap()
            });
        }
    }
}
mod loader;
pub(super) use loader::{dispatch, export};

const RUNS: usize = 46;
const ROOTS: usize = 47;
const NARROW_ROOTS: usize = 48;
const CACHES: usize = 49;
const GLOBAL_BINDINGS: usize = 64;

impl<'a> Image<'a> {
    pub(in crate::aot) fn records(&self, index: usize, stride: usize) -> Result<&'a [u8], String> {
        let program = self.section(PROGRAM_TABLES).unwrap();
        range(program, 68 + index * 8, stride)
            .ok_or_else(|| format!("Invalid AOT program table {index}."))
    }

    pub(in crate::aot) fn initializer(&self, module: u32) -> Result<Option<u32>, String> {
        let body = self.entry_body(module)?;
        let row = &self.modules[(module as usize - 1) * MODULE_SIZE..];
        let synchronous = match row[14] & 7 {
            module_kind::SOURCE_TEXT => row[12] & 0x19 == 0 && row[13] & 1 == 0,
            module_kind::COMMON_JS => row[12] & 0x18 == 0,
            _ => false,
        };
        if !synchronous {
            return Err("The mini runtime requires a synchronous, linked source module.".into());
        }
        if word(row, 15) & 0xff_ffff == 0xff_fffe {
            return Err("The entry module requires a compiled module loader.".into());
        }
        let first = word(self.section(PROGRAM_TABLES).unwrap(), 56);
        let Some(id) = body else {
            return Ok(None);
        };
        let number = id
            .checked_sub(first)
            .ok_or("Invalid AOT module closure number.")?;
        let info = super::ClosureInfo::read(self, number)?;
        if info.word >> 62 != 1
            || info.word & (1 << 57) != 0
            || info.count != 0
            || (info.word >> 58) & 15 != 15
        {
            return Err("Expected a callable zero-argument module initializer.".into());
        }
        if !self.records(NARROW_ROOTS, 8)?.is_empty() {
            return Err("The module stores narrow AOT references outside the mini heap.".into());
        }
        Ok(Some(number))
    }
}

pub(super) struct Globals {
    pub(super) object: Value,
    values: HashMap<u32, Value>,
    entered: HashSet<u32>,
    pub(super) keys: Vec<u32>,
    loader: loader::Loader,
}

impl Globals {
    pub(super) fn new(vm: &mut Vm, layout: &mut Layout, image: &Image<'_>) -> Result<Self, String> {
        // Fast paths probe structure IDs and watchpoints in the JSGlobalObject prefix.
        let mut words = crate::aot::cell::Words::with_capacity(2, 0x4000 / 8);
        words[0] = layout.object(None, vec![], &[])?[0];
        let object = vm.alloc_native(NativeCell::Object(words))?;
        layout.words[layout.base + 0x70 / 8] = object.bits;
        let mut values = HashMap::new();
        let mut keys = Vec::new();
        for name in ["globalThis", "__SK_AOT_HOST__", "window", "self"] {
            if let Ok(key) = layout.key(image, name) {
                keys.push(key);
                values.insert(key, object.clone());
            }
        }
        if image.records(GLOBAL_BINDINGS, 4)?.len()
            != word(image.section(PROGRAM_TABLES).unwrap(), 16) as usize * 4
        {
            return Err("Inconsistent AOT global binding count.".into());
        }
        Ok(Self {
            object,
            values,
            entered: HashSet::new(),
            keys,
            loader: loader::Loader::new(layout, image),
        })
    }

    pub(super) fn get(&self, key: u32) -> Option<u64> {
        self.values.get(&key).map(|v| v.bits)
    }

    pub(super) fn set(&mut self, vm: &mut Vm, key: u32, bits: u64) -> Result<(), String> {
        let value = vm.native_cells.root(bits)?;
        if self.values.insert(key, value).is_none() {
            self.keys.push(key);
        }
        Ok(())
    }

    pub(super) fn remove(&mut self, key: u32) {
        self.values.remove(&key);
        self.keys.retain(|&k| k != key);
    }
}

fn binding(image: &Image<'_>, index: u32) -> Result<u32, String> {
    let record = image
        .records(GLOBAL_BINDINGS, 4)?
        .chunks_exact(4)
        .nth(index as usize)
        .ok_or("Invalid AOT global binding index.")?;
    Ok(word(record, 0))
}

unsafe extern "sysv64" fn read(
    instance: *const *const RuntimeTable,
    index: u32,
) -> OperationResult {
    // SAFETY: this operation is synchronous on the active image.
    let c = unsafe { calls(instance) };
    let value = binding(&c.image, index)
        .and_then(|record| {
            let key = record & 0x0fff_ffff;
            match super::objects::get(c, c.globals.object.bits, key)? {
                Some(bits) => Ok(bits),
                None if record & 0xa000_0000 != 0x8000_0000 => Ok(UNDEF),
                None => Err(globals::missing(c, key)),
            }
        })
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn write<const SLOPPY: bool>(
    instance: *const *const RuntimeTable,
    index: u32,
    value: u64,
) -> u64 {
    // SAFETY: the installed instance owns the binding table and value handles.
    let c = unsafe { calls(instance) };
    if let Err(e) = binding(&c.image, index).and_then(|record| {
        let key = record & 0x0fff_ffff;
        if !SLOPPY && record & (1 << 31) != 0 && c.globals.get(key).is_none() {
            return Err(globals::missing(c, key));
        }
        super::objects::assign(c, c.globals.object.bits, key, value, !SLOPPY)
    }) {
        c.fail(e);
    }
    0
}

unsafe extern "sysv64" fn scope_has_binding(
    instance: *const *const RuntimeTable,
    scope: u64,
    key: u32,
) -> OperationResult {
    // SAFETY: the stub keeps the scope and its prototype chain rooted.
    let c = unsafe { calls(instance) };
    let result = (|| -> Result<bool, String> {
        if !super::objects::has(c, scope, key)? {
            return Ok(false);
        }
        let symbol = c.bindings.intrinsics[&js::SYMBOL_UNSCOPABLES].bits;
        let unscopables = super::descriptors::property_key(c, symbol)?;
        let Some(blocked) = super::objects::get(c, scope, unscopables)? else {
            return Ok(true);
        };
        if matches!(
            c.vm.native_cell(blocked),
            None | Some(NativeCell::Symbol(_) | NativeCell::String(_))
        ) {
            return Ok(true);
        }
        let hidden = super::objects::get(c, blocked, key)?.is_some_and(|v| c.truthy(v));
        Ok(!hidden)
    })();
    let value = result.map(u64::from).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

unsafe extern "sysv64" fn enter_once(instance: *const *const RuntimeTable, function: u32) {
    // SAFETY: this operation runs synchronously on the owning instance.
    let c = unsafe { calls(instance) };
    if !c.globals.entered.insert(function) {
        c.fail(format!("AOT function {function} can only be entered once."));
    }
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    globals::install(slots);
    loader::install(slots);
    slots[op::SCOPE_HAS_BINDING] = scope_has_binding as *const ();
    slots[op::ENTER_BODY_THAT_RUNS_ONCE] = enter_once as *const ();
    slots[op::GET_GLOBAL_BINDING] = read as *const ();
    slots[op::GET_GLOBAL_OBJECT_BINDING] = read as *const ();
    slots[op::SET_GLOBAL_BINDING] = write::<false> as *const ();
    slots[op::SET_GLOBAL_BINDING_SLOPPY] = write::<true> as *const ();
    slots[op::SET_GLOBAL_OBJECT_BINDING] = write::<false> as *const ();
    slots[op::SET_GLOBAL_OBJECT_BINDING_SLOPPY] = write::<true> as *const ();
}

pub(super) struct State {
    evaluation: Option<(u32, Result<(), String>)>,
    ranges: Vec<Range<usize>>,
    clear: Vec<Range<usize>>,
    roots: Vec<Value>,
}

impl State {
    pub(super) fn new(layout: &mut Layout, image: &Image<'_>) -> Result<Self, String> {
        let statics = &mut layout.words[layout.statics.clone()];
        let mut end = 0;
        for row in image.records(RUNS, 16)?.chunks_exact(16) {
            let start = word(row, 0) as usize;
            if start < end {
                return Err("Overlapping AOT static initializers.".into());
            }
            end = start + word(row, 4) as usize;
            statics
                .get_mut(start..end)
                .ok_or("Invalid AOT static initializer.")?
                .fill(wide(row, 8));
        }
        let ranges = |table| -> Result<Vec<Range<usize>>, String> {
            let mut last = 0;
            image
                .records(table, 8)?
                .chunks_exact(8)
                .map(|row| {
                    let offset = word(row, 0) as usize;
                    let len = word(row, 4) as usize;
                    if !(offset | len).is_multiple_of(8)
                        || offset < last
                        || offset + len > statics.len() * 8
                    {
                        return Err("Invalid AOT static reference range.".into());
                    }
                    last = offset + len;
                    Ok(offset / 8..last / 8)
                })
                .collect()
        };
        Ok(Self {
            evaluation: None,
            ranges: ranges(ROOTS)?,
            clear: ranges(CACHES)?,
            roots: vec![],
        })
    }

    // Collections run between calls. Capture roots even after a failed call, before
    // issuing another turn, and discard untraced profiling pointers.
    pub(super) fn refresh(&mut self, vm: &mut Vm, layout: &mut Layout) -> Result<(), String> {
        let statics = &mut layout.words[layout.statics.clone()];
        for range in &self.clear {
            statics[range.clone()].fill(0);
        }
        self.roots.clear();
        for range in &self.ranges {
            for &bits in &statics[range.clone()] {
                if vm.native_cells.handle(bits).is_some() {
                    self.roots.push(vm.native_cells.root(bits)?);
                }
            }
        }
        Ok(())
    }
}

impl Instance<'_> {
    /// Evaluate a linked, synchronous entry module once in this realm.
    ///
    /// # Safety
    /// The image and every reachable operation must satisfy the contract of `call`.
    pub unsafe fn evaluate(&mut self, module: u32) -> Result<(), String> {
        if let Some((id, result)) = &self.module.evaluation {
            return if *id == module {
                result.clone()
            } else {
                Err("This instance already has a different entry module.".into())
            };
        }
        let Some(number) = self.image.initializer(module)? else {
            self.module.evaluation = Some((module, Ok(())));
            return Ok(());
        };
        let function = self.closure(number, &[])?;
        let index = module as usize - 1;
        if !self.image.evaluates_itself(index as u32)? {
            self.globals.loader.start(index);
        }
        let running = self.layout.base + loader::RUNTIME_START;
        self.layout.words[running] = u64::from(module);
        // SAFETY: the module's validated boxed entry uses no arguments or captures.
        let result = unsafe { self.call(&function, &[]) }.map(|_| ());
        self.layout.words[running] = 0;
        self.globals.loader.finish(index, &result);
        self.module.evaluation = Some((module, result.clone()));
        result
    }

    pub fn global(&mut self, name: &str) -> Option<Value> {
        let key = self.layout.key(&self.image, name).ok()?;
        self.globals.values.get(&key).cloned()
    }
}
