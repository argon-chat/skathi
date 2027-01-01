use super::*;

type Ptr = *const *const RuntimeTable;

fn raise(c: &mut Calls<'_>, error: &str) -> u64 {
    match errors::take_exception(c) {
        Ok(value) => errors::throw(c, value),
        Err(_) => errors::type_error(c, error),
    }
}

fn caught(c: &mut Calls<'_>, token: u64) -> ResultOf<u64> {
    if token == 1 {
        errors::take_exception(c)
    } else {
        Ok(errors::exception_value(c, token).unwrap_or(token))
    }
}

macro_rules! operation {
    ($slot:ident, $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(p: Ptr, $($arg: $ty),*) -> OperationResult {
            // SAFETY: the stub supplies this instance and keeps its arguments live.
            let $c = unsafe { calls(p) };
            let run = |$c: &mut Calls<'_>| -> ResultOf<u64> { $body };
            match run($c) {
                Ok(value) => OperationResult { value, exception: 0 },
                Err(e) => OperationResult { value: UNDEF, exception: raise($c, &e) },
            }
        }
    };
    (leaf $slot:ident, $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(p: Ptr, $($arg: $ty),*) -> u64 {
            // SAFETY: the stub supplies this instance and keeps its arguments live.
            let $c = unsafe { calls(p) };
            let run = |$c: &mut Calls<'_>| -> ResultOf<u64> { $body };
            run($c).unwrap_or_else(|e| $c.fail(e))
        }
    };
    (void $slot:ident, $name:ident($c:ident $(, $arg:ident: $ty:ty)*) $body:block) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(p: Ptr, $($arg: $ty),*) -> u64 {
            // SAFETY: the stub supplies this instance and keeps its arguments live.
            let $c = unsafe { calls(p) };
            let run = |$c: &mut Calls<'_>| -> ResultOf<()> { $body };
            run($c).map(|_| 0).unwrap_or_else(|e| raise($c, &e))
        }
    };
}

macro_rules! register {
    ($($kind:ident $slot:ident => $name:ident($($args:tt)*) $body:block)*) => {
        $(register!(@one $kind $slot, $name($($args)*) $body);)*
        pub(in crate::aot::entry::module) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
            $(slots[op::$slot] = $name as *const ();)*
            slots[op::IS_NAMESPACE_OF_MODULE] = is_namespace as *const ();
        }
    };
    (@one value $($rest:tt)*) => {operation!($($rest)*);};
    (@one $kind:ident $($rest:tt)*) => {operation!($kind $($rest)*);};
}

#[skathi_macros::aot_fn]
#[unsafe(naked)]
unsafe fn is_namespace() {
    #[cfg(target_arch = "aarch64")]
    std::arch::naked_asm!("mov x2, x26", "b {target}", target = sym namespace_owner);
    #[cfg(target_arch = "x86_64")]
    std::arch::naked_asm!("mov rdx, r13", "jmp {target}", target = sym namespace_owner);
}

#[skathi_macros::aot_fn]
unsafe fn namespace_owner(value: u64, id: u32, p: Ptr) -> u64 {
    // SAFETY: the leaf ABI omits the instance, pinned by the caller.
    u64::from(unsafe { calls(p) }.globals.loader.owners.get(&value) == Some(&id))
}

fn failure(c: &Calls<'_>, mut id: u32, require: bool) -> ResultOf<String> {
    let failures = c.image.records(MODULE_FAILURES, 12)?;
    for _ in 0..failures.len() / 12 {
        let row = failures.chunks_exact(12).nth(id as usize).ok_or(INVALID)?;
        let importer = word(row, 0);
        let specifier = word(row, 4);
        if importer & (1 << 29) != 0 {
            id = specifier;
            continue;
        }
        let name = c.image.module_text(specifier)?;
        let target = importer & 0x1fff_ffff;
        if importer & (1 << 31) != 0 {
            let path = if importer & (1 << 30) != 0 {
                c.image.module_text(target)?
            } else {
                c.image.module_path(target)?
            };
            return Ok(format!("Module '{path}' does not export '{name}'."));
        }
        let action = if require { "require" } else { "import" };
        let path = c.image.module_path(target)?;
        return Ok(format!(
            "Cannot {action} '{name}' from '{path}'. Include it in the bundle."
        ));
    }
    Err(INVALID.into())
}

fn mock_source(c: &Calls<'_>, value: u64) -> Option<(u32, u64)> {
    let loader = &c.globals.loader;
    if let Some(&id) = loader.owners.get(&value) {
        return loader.mocks.get(&id).map(|v| (id, v.bits));
    }
    loader
        .mocks
        .iter()
        .find(|(_, mock)| mock.bits == value)
        .map(|(&id, mock)| (id, mock.bits))
}

fn abandoned(c: &mut Calls<'_>, id: u32, value: u64) -> ResultOf<()> {
    c.image.module_data(id)?;
    c.globals
        .loader
        .thrown
        .insert(id, c.vm.native_cells.root(value)?);
    let result = Err(format!(
        "Evaluation of '{}' failed.",
        c.image.module_path(id)?
    ));
    c.globals.loader.finish(id as usize, &result);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::entry::{callbacks::with_frame, tests::compile_files};

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn namespace_exports_are_writable_descriptors_but_reject_writes() {
        let bytes = compile_files(
            "entry.ts",
            r#"
            import * as ns from "./other.ts";
            const d = Object.getOwnPropertyDescriptor(ns, "x");
            globalThis.flags = (d?.writable ? 1 : 0) + (d?.enumerable ? 2 : 0) + (d?.configurable ? 4 : 0);
            globalThis.integrity = (Object.isSealed(ns) ? 1 : 0) + (Object.isFrozen(ns) ? 2 : 0);
            globalThis.set = Reflect.set(ns, "x", 2) ? 1 : 0;
            globalThis.define = Reflect.defineProperty(ns, "x", {value: 2}) ? 1 : 0;
            globalThis.result = ns.x;
            "#,
            &[("other.ts", "export let x = 1;")],
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: both modules belong to this pinned instance.
        unsafe {
            m.context();
            m.evaluate(1).unwrap();
        }
        let actual = ["flags", "integrity", "set", "define", "result"]
            .map(|k| m.global(k).and_then(|v| v.as_number()));
        assert_eq!(actual, [3., 1., 0., 0., 1.].map(Some));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn loader_slots_follow_the_current_instance() {
        let bytes = compile_files(
            "entry.ts",
            "export function load() { return import('./other.ts') } globalThis.load = load;",
            &[("other.ts", "export const a = 1;")],
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        let mock = m.object(&[]).unwrap();
        m.mock_module(1, &mock).unwrap();
        m.bind_native(1, &mock).unwrap();
        m.bind_runtime_module(3, &mock).unwrap();
        // SAFETY: the owner remains pinned throughout these calls into its own table.
        unsafe { m.context() };
        with_frame(&mut m.vm, |c| {
            let key = c.layout.intern(&c.image, "a")?;
            objects::store(c, mock.bits, key, Value::number(42.).bits)?;
            c.run_native(|p| {
                let p = p.cast();
                // SAFETY: these synchronous handlers take the active instance and rooted values.
                unsafe {
                    assert_eq!(native_binding(p, 1).value, mock.bits);
                    assert_eq!(builtin_module(p, 3).value, mock.bits);
                    assert_eq!(sees_mock(p, 1, 0, 0, 0), 1);
                    assert_eq!(mock_seen_by(p, 1, 0, 0), mock.bits);
                    assert_eq!(linked_below(p, 1, 0), 0);
                    assert_eq!(namespace_seen_by(p, 1, 0, 0).value, mock.bits);
                    assert_eq!(linked_mock(p, mock.bits), mock.bits);
                    assert_eq!(has_name(p, mock.bits, key, 0).value, 1);
                    assert_eq!(mock_seen_by(p, 1, 1, 1), 0);
                    assert_eq!(begin(p, 1).value, 1);
                    assert_eq!(begin(p, 1).value, 0);
                    assert_eq!(has_name(p, mock.bits, key, 1).value, 0);
                    assert_eq!(loader_stored(p), 0);
                    assert_eq!(require_if_imported(p, 1, 0).value, UNDEF);
                    count(p, 0, 0, 7);
                    count(p, 0, 0, 7);
                }
                0
            })?;
            assert_eq!(c.globals.loader.counters[&(0, 7)], 2);
            Ok(())
        })
        .unwrap();
    }
}

register! {
    leaf TRY_DEFINE_LIVE_BINDING => define_live(c, target: u64, source: u64, key: u64, alias: u64, getter: u64) {
        Ok(u64::from(namespace::define_live(c, target, source, key, alias, getter).is_ok()))
    }
    leaf TRY_RE_EXPORT_FIELDS => re_export(c, target: u64, source: u64, getter: u32, rule: u32) {
        Ok(u64::from(namespace::re_export(c, target, source, getter, rule).is_ok()))
    }
    value MODULE_BUILTIN_CELL => module_cell(c, builtin: u32, id: u32) {
        bindings::module_cell(c, id, builtin)
    }
    value GET_MODULE_NAMESPACE => namespace(c, id: u32, phase: u32) {
        namespace::get_namespace(c, id, 0, phase != 0)
    }
    value GET_NAMESPACE_OF_MODULE_ITSELF => original_namespace(c, id: u32) {
        namespace::get_namespace(c, id, 0, false)
    }
    value IMPORT_MODULE => import_module(c, id: u32, options: u64, from: u32) {
        import(c, Ok(id), from, options)
    }
    value REQUIRE_MODULE => require_module(c, id: u32, from: u32) {
        require(c, id, from, None)
    }
    value REQUIRE_MODULE_WITH_REQUIRER => require_with(c, id: u32, from: u32, caller: u64) {
        require(c, id, from, Some(caller))
    }
    void RECORD_REQUIRE => record_require(c, id: u32, from: u32, created: u32) {
        c.globals.loader.synchronous.entry(id).or_insert(true);
        if created != 0 { c.image.module_data(id).map(|_| ()) } else { record(c, id, from, None) }
    }
    void RECORD_REQUIRE_WITH_REQUIRER => record_with(c, id: u32, from: u32, created: u32, follows: u32, caller: u64) {
        if follows == 0 { c.globals.loader.synchronous.entry(id).or_insert(true); }
        record(c, id, from, (created == 0).then_some(caller))
    }
    value REQUIRE_IF_IMPORTED => require_if_imported(c, id: u32, from: u32) {
        if c.globals.loader.imported.contains(&id) { require(c, id, from, None) } else { Ok(UNDEF) }
    }
    leaf WAS_LOADED_SYNCHRONOUSLY => synchronous(c, id: u32) {
        Ok(u64::from(c.globals.loader.synchronous.get(&id).copied().unwrap_or(false)))
    }
    leaf SEES_MOCK_OF => sees_mock(c, id: u32, from: u32, reader: u32, keep: u32) {
        let seen = c.globals.loader.mock(id, from, reader);
        Ok(u64::from(seen.is_some() && (keep == 0 || !c.image.module_list(id, 24, MODULE_EXPORTS, 8)?.is_empty())))
    }
    leaf IS_LINKED_BELOW => linked_below(c, id: u32, from: u32) {
        Ok(u64::from(c.globals.loader.status(id)? >= LINKED && c.globals.loader.mock(id, from, from).is_none()))
    }
    leaf MOCK_SEEN_BY => mock_seen_by(c, id: u32, from: u32, reader: u32) {
        Ok(c.globals.loader.mock(id, from, reader).unwrap_or(0))
    }
    value NAMESPACE_SEEN_BY => namespace_seen_by(c, id: u32, from: u32, reader: u32) {
        match c.globals.loader.mock(id, from, reader) {
            Some(value) => Ok(value),
            None => namespace::get_namespace(c, id, 0, false),
        }
    }
    value INSTANCE_NAMESPACE => instance_namespace(c, environment: u64, id: u32, phase: u32) {
        namespace::get_namespace(c, id, environment, phase != 0)
    }
    value INSTANCE_IMPORT_META => instance_meta(c, environment: u64, id: u32) {
        bindings::import_meta(c, id, environment)
    }
    leaf ORIGINAL_ARGUMENT => original_argument(c, id: u32, index: u32) {
        let Some(args) = c.globals.loader.original.get(&id) else { return Ok(UNDEF) };
        let value = args.get(index as usize).ok_or(INVALID)?.bits;
        if args.len() == index as usize + 1 { c.globals.loader.original.remove(&id); }
        Ok(value)
    }
    leaf LINKED_MOCK => linked_mock(c, value: u64) {
        Ok(mock_source(c, value).map_or(UNDEF, |(_, mock)| mock))
    }
    leaf KEEPS_ORIGINAL_NAMES => keeps_names(c, value: u64) {
        let Some((id, _)) = mock_source(c, value) else { return Ok(0) };
        Ok(u64::from(!c.image.module_list(id, 24, MODULE_EXPORTS, 8)?.is_empty()))
    }
    value HAS_NAME_IN_MOCK => has_name(c, value: u64, key: u32, outside: u32) {
        let Some((id, mock)) = mock_source(c, value) else { return Ok(0) };
        if outside != 0 && c.globals.loader.status(id)? == EVALUATING { return Ok(0); }
        objects::has(c, mock, key).map(u64::from)
    }
    leaf ARE_LOADER_FUNCTIONS_STORED => loader_stored(c) {
        for (&callback, function) in &c.globals.loader.functions {
            if let Callback::Module { id, kind: js::MODULE_REQUIRE } = callback
                && let Some(module) = c.globals.loader.module_objects.get(&id)
                && let Some(key) = c.layout.lookup(&c.image, "require")
                && objects::own(c, module.bits, key)? != Some(function.bits) {
                return Ok(1);
            }
        }
        Ok(0)
    }
    leaf COUNT_EXECUTION => count(c, module: u32, description: u32, counter: u32) {
        c.image.module_data(module)?;
        let value = c.globals.loader.counters.entry((description, counter)).or_default();
        *value = value.wrapping_add(1);
        Ok(0)
    }
    value RESOLVE_MODULE => resolve_module(c, id: u32, _from: u32, _specifier: u32, url: u32) {
        bindings::resolved_path(c, id, url != 0)
    }
    void THROW_MODULE_FAILURE => module_failure(c, id: u32, require: u32) {
        Err(failure(c, id, require != 0)?)
    }
    value BEGIN_MODULE_EVALUATION => begin(c, id: u32) {
        let state = c.globals.loader.status(id)?;
        if state == IN_RECORD {
            evaluate(c, id, true)?;
            return Ok(0);
        }
        if state >= EVALUATED { return Ok(0); }
        c.globals.loader.start(id as usize);
        Ok(1)
    }
    value STOP_LOADING_BEHIND_FILE => stop(c, id: u32) {
        c.image.module_data(id)?;
        Ok(u64::from(c.globals.loader.load_stack.last().is_some_and(|&root| root != id)
            && !c.globals.loader.synchronous.get(&id).copied().unwrap_or(false)))
    }
    leaf ABANDON_MODULE_EVALUATION => abandon(c, id: u32, exception: u64) {
        let value = caught(c, exception)?;
        abandoned(c, id, value)?;
        Ok(0)
    }
    value RESUME_LOAD_AFTER_THROW => resume(c, id: u32, exception: u64, step: u32) {
        let value = caught(c, exception)?;
        let failed = step >> 5;
        if matches!(step & 15, 1 | 10) && c.globals.loader.status(id)? <= LINKED {
            abandoned(c, failed, value)?;
            require(c, id, u32::MAX, None)?;
        } else {
            abandoned(c, id, value)?;
            errors::throw(c, value);
            return Err(c.globals.loader.failure[&id].clone());
        }
        Ok(0)
    }
    value IMPORT_DYNAMIC => import_dynamic(c, specifier: u64, options: u64, from: u32) {
        let target = resolve(c, specifier, from);
        import(c, target, from, options)
    }
    value REQUIRE_DYNAMIC => require_dynamic(c, specifier: u64, from: u32) {
        let target = resolve(c, specifier, from)?;
        require(c, target, from, None)
    }
    value REQUIRE_DYNAMIC_WITH_REQUIRER => require_dynamic_with(c, specifier: u64, from: u32, caller: u64) {
        let target = resolve(c, specifier, from)?;
        require(c, target, from, Some(caller))
    }
    value RESOLVE_DYNAMIC => resolve_dynamic(c, specifier: u64, from: u32, url: u32, require: u32) {
        let target = resolve(c, specifier, from)?;
        bindings::resolved_path(c, target, url != 0 && require == 0)
    }
    value REQUIRE_BUILTIN_MODULE => builtin_module(c, id: u32) {
        bindings::builtin_module(c, id)
    }
    value NATIVE_BINDING => native_binding(c, index: u32) {
        c.globals.loader.native_bindings.get(&index).map(|v| v.bits).ok_or_else(|| format!("Native binding {index} is not registered. Bind it before loading the image."))
    }
    leaf LINK_TIME_CONSTANT => link_constant(c, index: u32) {
        bindings::link_constant(c, index)
    }
    void THROW_IF_IMPORT_IS_MISSING => check_import(c, request: u32) {
        let data = c.image.records(58, 4)?.get(request as usize..).filter(|r| r.len() >= 4).ok_or(INVALID)?;
        let count = word(data, 0) as usize;
        let checks = data.get(4..4 + 8 * count).ok_or(INVALID)?;
        for check in checks.chunks_exact(8) {
            let offset = word(check, 0);
            if namespace::read_slot(c, offset, 0)?.is_none() {
                return Err(failure(c, word(check, 4), false)?);
            }
        }
        Ok(())
    }
}
