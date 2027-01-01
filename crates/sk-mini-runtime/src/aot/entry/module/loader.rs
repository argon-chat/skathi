use super::{
    calls, word, Image, Instance, Layout, NativeCell, OperationResult, RuntimeTable, Value,
    ENTRY_COUNT, MODULE_SIZE, PROGRAM_TABLES, UNDEF,
};
use crate::aot::abi::{export_kind, js, module_kind, op, require_result, slot_repr};
use crate::aot::cell::Integrity;
use crate::aot::entry::{
    arrays, descriptors, enumeration, errors, numbers, objects, promises, strings, Calls, Closure,
    ClosureInfo,
};
use redjs::webapi::util::{enc_bool, NULL, TRUE};
use std::collections::{HashMap, HashSet};

mod bindings;
mod namespace;
mod operations;
#[cfg(test)]
mod tests;
pub(in crate::aot::entry) use bindings::dispatch;
pub(in crate::aot::entry) use namespace::export;
pub(super) use operations::install;

type ResultOf<T> = Result<T, String>;

const INVALID: &str = "Invalid module record in the AOT image.";
const NO_ID: u32 = 0xff_ffff;
const MODULE_DIRECTORIES: usize = 67;
const MODULE_REQUESTS: usize = 69;
const MODULE_EXPORTS: usize = 74;
const INDIRECT_EXPORTS: usize = 75;
const MODULE_FAILURES: usize = 81;
const COMPILED_RUNTIME_MODULES: usize = 98;
const LINKED: u8 = 1;
const IN_RECORD: u8 = 2;
const EVALUATED: u8 = 3;
const EVALUATING: u8 = 4;
pub(super) const RUNTIME_START: usize = 0x23b0 / 8;

fn small(row: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([row[offset], row[offset + 1], row[offset + 2], 0])
}

impl<'a> Image<'a> {
    pub(super) fn evaluates_itself(&self, id: u32) -> ResultOf<bool> {
        Ok(self.module_data(id)?[13] & 0x10 != 0)
    }

    fn module_data(&self, id: u32) -> ResultOf<&'a [u8]> {
        // Only the manifest is one-based. The image ends with a sentinel record.
        let start = id as usize * MODULE_SIZE;
        self.modules
            .get(start..start + 2 * MODULE_SIZE)
            .ok_or_else(|| INVALID.into())
    }

    fn module_list(&self, id: u32, at: usize, table: usize, size: usize) -> ResultOf<&'a [u8]> {
        let data = self.module_data(id)?;
        let first = small(data, at) as usize;
        let end = small(data, at + MODULE_SIZE) as usize;
        self.records(table, size)?
            .get(first * size..end * size)
            .ok_or_else(|| INVALID.into())
    }

    fn module_text(&self, id: u32) -> ResultOf<String> {
        let (text, wide) = self.text_by_id(id).ok_or(INVALID)?;
        Ok(if wide {
            let units = text
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .collect::<Vec<_>>();
            String::from_utf16_lossy(&units)
        } else {
            text.iter().copied().map(char::from).collect()
        })
    }

    fn module_path(&self, id: u32) -> ResultOf<String> {
        let data = self.module_data(id)?;
        let mut path = vec![self.module_text(word(data, 0))?];
        let directories = self.records(MODULE_DIRECTORIES, 6)?;
        let mut directory = small(data, 4);
        while directory != NO_ID {
            if path.len() > directories.len() / 6 {
                return Err(INVALID.into());
            }
            let row = directories
                .chunks_exact(6)
                .nth(directory as usize)
                .ok_or(INVALID)?;
            path.push(self.module_text(small(row, 3))?);
            directory = small(row, 0);
        }
        path.reverse();
        Ok(path.concat())
    }

    fn closure_number(&self, id: u32) -> ResultOf<u32> {
        id.checked_sub(word(self.section(PROGRAM_TABLES).ok_or(INVALID)?, 56))
            .ok_or_else(|| INVALID.into())
    }
}

impl Calls<'_> {
    pub(in crate::aot::entry) fn is_namespace(&self, value: u64) -> bool {
        self.globals.loader.owners.contains_key(&value)
    }

    pub(in crate::aot::entry) fn is_namespace_of(&self, value: u64, module: u32) -> bool {
        self.globals.loader.owners.get(&value) == Some(&module)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Callback {
    Module { id: u32, kind: u32 },
    SettlePromise { reject: bool },
}

#[derive(Default)]
pub(super) struct Loader {
    status: Box<[u8]>,
    failure: HashMap<u32, String>,
    thrown: HashMap<u32, Value>,
    synchronous: HashMap<u32, bool>,
    imported: HashSet<u32>,
    edges: HashSet<(u32, u32)>,
    counters: HashMap<(u32, u32), u64>,
    namespaces: HashMap<(u32, u64, bool), Value>,
    owners: HashMap<u64, u32>,
    fields: HashMap<(u64, u32), namespace::Binding>,
    module_objects: HashMap<u32, Value>,
    metadata: HashMap<(u32, u64), Value>,
    functions: HashMap<Callback, Value>,
    callbacks: HashMap<u64, Callback>,
    original: HashMap<u32, Vec<Value>>,
    mocks: HashMap<u32, Value>,
    host_modules: HashMap<u32, Value>,
    native_bindings: HashMap<u32, Value>,
    load_stack: Vec<u32>,
}

impl Loader {
    pub(super) fn new(layout: &mut Layout, image: &Image<'_>) -> Self {
        let mut status =
            vec![LINKED; (image.modules.len() / MODULE_SIZE).saturating_sub(1)].into_boxed_slice();
        // Generated module starts read ModuleWords directly and can publish Evaluated.
        layout.words[layout.base + 0x23a0 / 8] = status.as_mut_ptr() as u64;
        layout.words[layout.base + 0x23a8 / 8] = u64::from(EVALUATING);
        Self {
            status,
            ..Self::default()
        }
    }

    pub(super) fn start(&mut self, index: usize) {
        self.status[index] = EVALUATING;
    }

    pub(super) fn finish(&mut self, index: usize, result: &ResultOf<()>) {
        self.status[index] = if let Err(message) = result {
            self.failure.insert(index as u32, message.clone());
            IN_RECORD
        } else {
            EVALUATED
        };
    }

    fn status(&self, id: u32) -> ResultOf<u8> {
        self.status
            .get(id as usize)
            .copied()
            .ok_or_else(|| INVALID.into())
    }

    fn mock(&self, id: u32, importer: u32, reader: u32) -> Option<u64> {
        if id == importer || id == reader {
            return None;
        }
        self.mocks.get(&id).map(|v| v.bits)
    }
}

impl Instance<'_> {
    /// Bind an embedded runtime module by its registry ID.
    pub fn bind_runtime_module(&mut self, id: u32, value: &Value) -> ResultOf<()> {
        self.vm.native_cells.check(value)?;
        self.globals.loader.host_modules.insert(id, value.clone());
        Ok(())
    }

    /// Bind a native value by the index supplied by the AOT host.
    pub fn bind_native(&mut self, index: u32, value: &Value) -> ResultOf<()> {
        self.vm.native_cells.check(value)?;
        self.globals
            .loader
            .native_bindings
            .insert(index, value.clone());
        Ok(())
    }

    /// Supply exports for dynamic loader calls. Compiled static reads remain bound.
    pub fn mock_module(&mut self, id: u32, exports: &Value) -> ResultOf<()> {
        self.image.module_data(id)?;
        let bits = self.vm.native_cells.check(exports)?;
        if matches!(
            self.vm.native_cell(bits),
            None | Some(NativeCell::String(_) | NativeCell::Symbol(_) | NativeCell::BigInt(_))
        ) {
            return Err("A module mock requires an object of exports.".into());
        }
        self.globals.loader.mocks.insert(id, exports.clone());
        Ok(())
    }
}

fn object(c: &mut Calls<'_>) -> ResultOf<u64> {
    let words = c.layout.object(None, vec![], &[])?;
    Ok(c.vm.alloc_native(NativeCell::Object(words))?.bits)
}

fn string(c: &mut Calls<'_>, value: &str) -> ResultOf<u64> {
    Ok(c.vm.alloc_native(NativeCell::string(value))?.bits)
}

fn put(c: &mut Calls<'_>, target: u64, name: &str, value: u64) -> ResultOf<()> {
    let key = c.layout.intern(&c.image, name)?;
    objects::store(c, target, key, value)
}

fn get(c: &mut Calls<'_>, target: u64, name: &str) -> ResultOf<u64> {
    let key = c.layout.intern(&c.image, name)?;
    Ok(objects::get(c, target, key)?.unwrap_or(UNDEF))
}

fn file_path(specifier: &str) -> ResultOf<String> {
    let Some(url) = specifier.strip_prefix("file://") else {
        return Ok(specifier.to_owned());
    };
    let mut path = super::super::uri::decode(url, true)?;
    if matches!(path.as_bytes(), [b'/', drive, b':', b'/', ..] if drive.is_ascii_alphabetic()) {
        path.remove(0);
    }
    Ok(path)
}

fn resolve(c: &mut Calls<'_>, specifier: u64, referrer: u32) -> ResultOf<u32> {
    let text = strings::text(c, specifier)?;
    let specifier = String::from_utf16_lossy(&c.primitive_units(text)?).replace('\\', "/");
    let mut path = file_path(&specifier)?;
    if path.starts_with("./") || path.starts_with("../") {
        let origin = c.image.module_path(referrer)?.replace('\\', "/");
        let (directory, _) = origin.rsplit_once('/').unwrap_or(("", ""));
        let mut pieces: Vec<_> = directory.split('/').collect();
        for piece in path.split('/') {
            match piece {
                "." | "" => {}
                ".." => {
                    pieces.pop();
                }
                _ => pieces.push(piece),
            }
        }
        path = pieces.join("/");
    }
    for id in 0..c.globals.loader.status.len() as u32 {
        let candidate = c.image.module_path(id)?.replace('\\', "/");
        if candidate == path || candidate == specifier {
            return Ok(id);
        }
    }
    Err(format!(
        "Cannot find module '{specifier}' in the AOT image. Include it in the bundle."
    ))
}

fn run_body(c: &mut Calls<'_>, id: u32, sync: bool) -> ResultOf<()> {
    let data = c.image.module_data(id)?;
    let kind = data[14] & 7;
    if matches!(kind, module_kind::EXTERNAL | module_kind::RUNTIME) {
        let name = c.image.module_path(id)?;
        return Err(format!(
            "Module '{name}' is not bundled. Register it with the host."
        ));
    }
    if kind == module_kind::SOURCE_TEXT && data[12] & 1 != 0 && sync {
        return Err("A module with top-level await cannot be required synchronously.".into());
    }
    if !c.image.evaluates_itself(id)? {
        for row in c
            .image
            .module_list(id, 21, MODULE_REQUESTS, 3)?
            .chunks_exact(3)
        {
            let flags = row[2];
            if flags & 0xa0 == 0 {
                let target = small(row, 0) & 0xf_ffff;
                evaluate(c, target, sync)?;
            }
        }
    }
    let body = small(data, 15);
    if body == NO_ID {
        return Ok(());
    }
    if body == NO_ID - 1 {
        return Err("The AOT module needs its compiled start function.".into());
    }
    let callee = c.singleton(c.image.closure_number(body)?)?;
    let args = if kind == module_kind::COMMON_JS {
        let module = bindings::module_object(c, id)?;
        let exports = get(c, module, "exports")?;
        let require = bindings::function(c, id, js::MODULE_REQUIRE)?;
        let args = vec![exports, require, module];
        let roots = args
            .iter()
            .map(|&v| c.vm.native_cells.root(v))
            .collect::<ResultOf<_>>()?;
        c.globals.loader.original.insert(id, roots);
        args
    } else {
        vec![]
    };
    let running = c.layout.base + RUNTIME_START;
    let previous = std::mem::replace(&mut c.layout.words[running], u64::from(id) + 1);
    let result = c.invoke_callback(callee, UNDEF, &args);
    c.layout.words[running] = previous;
    c.globals.loader.original.remove(&id);
    result.map(|_| ())
}

fn evaluate(c: &mut Calls<'_>, id: u32, sync: bool) -> ResultOf<()> {
    match c.globals.loader.status(id)? {
        EVALUATING | EVALUATED => return Ok(()),
        IN_RECORD => {
            if let Some(value) = c.globals.loader.thrown.get(&id) {
                errors::throw(c, value.bits);
            }
            return Err(c
                .globals
                .loader
                .failure
                .get(&id)
                .cloned()
                .unwrap_or_else(|| "AOT module evaluation failed.".into()));
        }
        _ => {}
    }
    if c.globals.loader.load_stack.len() >= 256 {
        return Err("AOT module nesting limit exceeded.".into());
    }
    c.globals.loader.synchronous.entry(id).or_insert(sync);
    if !c.image.evaluates_itself(id)? {
        c.globals.loader.start(id as usize);
    }
    c.globals.loader.load_stack.push(id);
    let result = run_body(c, id, sync);
    c.globals.loader.load_stack.pop();
    c.globals.loader.finish(id as usize, &result);
    if result.is_err()
        && let Ok(value) = errors::take_exception(c)
    {
        c.globals
            .loader
            .thrown
            .insert(id, c.vm.native_cells.root(value)?);
        errors::throw(c, value);
    }
    if let Some(module) = c.globals.loader.module_objects.get(&id) {
        put(c, module.bits, "loaded", enc_bool(result.is_ok()))?;
    }
    result
}

fn record(c: &mut Calls<'_>, id: u32, from: u32, requirer: Option<u64>) -> ResultOf<()> {
    c.image.module_data(id)?;
    if from == u32::MAX {
        return Ok(());
    }
    c.image.module_data(from)?;
    if c.globals.loader.edges.insert((from, id)) {
        let parent = match requirer {
            Some(value) if numbers::is_object(c, value) => value,
            _ => bindings::module_object(c, from)?,
        };
        let child = bindings::module_object(c, id)?;
        if get(c, child, "parent")? == NULL {
            put(c, child, "parent", parent)?;
        }
        let children = get(c, parent, "children")?;
        if let Some(NativeCell::Array(list)) = c.vm.native_cell(children) {
            let key = c.layout.intern(&c.image, &list.len().to_string())?;
            objects::put(c, children, key, child)?;
        }
    }
    Ok(())
}

fn require(c: &mut Calls<'_>, id: u32, from: u32, caller: Option<u64>) -> ResultOf<u64> {
    if let Some(value) = c.globals.loader.mock(id, from, from) {
        return Ok(value);
    }
    let data = c.image.module_data(id)?;
    let kind = data[14] & 7;
    if matches!(kind, module_kind::RUNTIME | module_kind::RUNTIME_SOURCE) {
        let registry = small(data, 18);
        if let Some(value) = c.globals.loader.host_modules.get(&registry) {
            return Ok(value.bits);
        }
    }
    record(c, id, from, caller)?;
    evaluate(c, id, true)?;
    if data[13] & 2 != 0 && matches!(kind, module_kind::COMMON_JS | module_kind::RUNTIME_SOURCE) {
        let slot = word(data, 8);
        if let Some(value) = namespace::read_slot(c, slot, 0)? {
            return Ok(value);
        }
    }
    if kind == module_kind::COMMON_JS {
        let module = bindings::module_object(c, id)?;
        return get(c, module, "exports");
    }
    let ns = namespace::get_namespace(c, id, 0, false)?;
    match data[14] >> 6 {
        require_result::MODULE_EXPORTS => get(c, ns, "module.exports"),
        require_result::DEFAULT_EXPORT => get(c, ns, "default"),
        _ => Ok(ns),
    }
}

fn import(c: &mut Calls<'_>, target: ResultOf<u32>, from: u32, options: u64) -> ResultOf<u64> {
    let promise = c.vm.promise_new();
    let result = target.and_then(|id| {
        if options != UNDEF && !numbers::is_object(c, options) {
            return Err("Import options must be an object.".into());
        }
        if let Some(mock) = c.globals.loader.mock(id, from, from) {
            return Ok(mock);
        }
        c.globals.loader.imported.insert(id);
        evaluate(c, id, false)?;
        namespace::get_namespace(c, id, 0, false)
    });
    let (rejected, value) = match result {
        Ok(bits) => (false, c.vm.host_value(bits)?),
        Err(message) => {
            let reason = match errors::take_exception(c) {
                Ok(value) => c.vm.host_value(value)?,
                Err(_) => c.vm.promise_error("TypeError", &message),
            };
            (true, reason)
        }
    };
    c.vm.promise_settle(promise, rejected, value);
    c.bindings.wrap(c.vm, promise)
}
