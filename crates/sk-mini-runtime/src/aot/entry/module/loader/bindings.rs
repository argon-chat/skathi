use super::*;

pub(super) fn function(c: &mut Calls<'_>, id: u32, kind: u32) -> ResultOf<u64> {
    callback(c, Callback::Module { id, kind })
}

fn callback(c: &mut Calls<'_>, identity: Callback) -> ResultOf<u64> {
    if let Some(value) = c.globals.loader.functions.get(&identity) {
        return Ok(value.bits);
    }
    let value = c.bindings.module_function(c.vm)?;
    let bits = value.bits;
    c.globals.loader.functions.insert(identity, value);
    c.globals.loader.callbacks.insert(bits, identity);
    if let Callback::Module {
        id,
        kind: js::MODULE_REQUIRE,
    } = identity
    {
        let resolve = function(c, id, js::MODULE_REQUIRE_RESOLVE)?;
        put(c, bits, "resolve", resolve)?;
    }
    Ok(bits)
}

pub(in crate::aot::entry) fn dispatch(
    c: &mut Calls<'_>,
    callee: u64,
    args: &[u64],
    constructing: bool,
) -> Option<ResultOf<u64>> {
    let &callback = c.globals.loader.callbacks.get(&callee)?;
    Some((|| {
        if constructing {
            return Err("A module loader function is not a constructor.".into());
        }
        match callback {
            Callback::Module { id, kind } => {
                let specifier = args.first().copied().unwrap_or(UNDEF);
                let target = resolve(c, specifier, id)?;
                if kind == js::MODULE_REQUIRE {
                    require(c, target, id, None)
                } else {
                    resolved_path(c, target, kind == js::IMPORT_META_RESOLVE)
                }
            }
            Callback::SettlePromise { reject } => {
                let &[promise, value, ..] = args else {
                    return Err(INVALID.into());
                };
                promises::settle_value(c, promise, value, reject)?;
                Ok(UNDEF)
            }
        }
    })())
}

pub(super) fn module_object(c: &mut Calls<'_>, id: u32) -> ResultOf<u64> {
    if let Some(module) = c.globals.loader.module_objects.get(&id) {
        return Ok(module.bits);
    }
    let path = c.image.module_path(id)?;
    let directory = path.rsplit_once(['/', '\\']).map_or("", |(dir, _)| dir);
    let module = object(c)?;
    let exports = object(c)?;
    let children = arrays::of(c, &[])?;
    let filename = string(c, &path)?;
    let path = string(c, directory)?;
    let require = function(c, id, js::MODULE_REQUIRE)?;
    let loaded = enc_bool(c.globals.loader.status(id)? == EVALUATED);
    for (name, value) in [
        ("id", filename),
        ("filename", filename),
        ("path", path),
        ("exports", exports),
        ("require", require),
        ("children", children),
        ("loaded", loaded),
        ("parent", NULL),
    ] {
        put(c, module, name, value)?;
    }
    c.globals
        .loader
        .module_objects
        .insert(id, c.vm.native_cells.root(module)?);
    Ok(module)
}

fn file_url(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut url = String::from(if path.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for b in path.bytes() {
        if b.is_ascii_graphic() && !b"\"<>#%`".contains(&b) {
            url.push(char::from(b));
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

#[test]
fn module_file_urls_round_trip() {
    for path in ["G:/app/тест #1%.js", "/tmp/file with spaces.js"] {
        assert_eq!(super::file_path(&file_url(path)).unwrap(), path);
    }
    assert_eq!(super::file_path("./a%20b").unwrap(), "./a%20b");
    assert!(super::file_path("file:///bad%xx").is_err());
}

pub(super) fn resolved_path(c: &mut Calls<'_>, id: u32, as_url: bool) -> ResultOf<u64> {
    let path = c.image.module_path(id)?;
    if as_url && (path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')) {
        string(c, &file_url(&path))
    } else {
        string(c, &path)
    }
}

pub(super) fn import_meta(c: &mut Calls<'_>, id: u32, environment: u64) -> ResultOf<u64> {
    let identity = (id, environment);
    if let Some(value) = c.globals.loader.metadata.get(&identity) {
        return Ok(value.bits);
    }
    let path = c.image.module_path(id)?;
    let (dir, file) = path.rsplit_once(['/', '\\']).unwrap_or(("", &path));
    let meta = object(c)?;
    c.vm.native_cells.prototypes.insert(meta, NULL);
    let url = resolved_path(c, id, true)?;
    let dir = string(c, dir)?;
    let file = string(c, file)?;
    let filename = string(c, &path)?;
    let main = enc_bool(c.image.module_data(id)?[12] & 0x40 != 0);
    let require = function(c, id, js::MODULE_REQUIRE)?;
    let resolve = function(c, id, js::IMPORT_META_RESOLVE)?;
    let resolve_sync = function(c, id, js::IMPORT_META_RESOLVE_SYNC)?;
    for (name, value) in [
        ("main", main),
        ("url", url),
        ("file", file),
        ("filename", filename),
        ("path", filename),
        ("dir", dir),
        ("dirname", dir),
        ("require", require),
        ("resolve", resolve),
        ("resolveSync", resolve_sync),
    ] {
        put(c, meta, name, value)?;
    }
    c.globals
        .loader
        .metadata
        .insert(identity, c.vm.native_cells.root(meta)?);
    Ok(meta)
}

pub(super) fn module_cell(c: &mut Calls<'_>, id: u32, builtin: u32) -> ResultOf<u64> {
    c.image.module_data(id)?;
    match builtin {
        js::IMPORT_META => import_meta(c, id, 0),
        js::MODULE_OBJECT => module_object(c, id),
        js::MODULE_REQUIRE | js::MODULE_OBJECT_REQUIRE | js::IMPORT_META_REQUIRE => {
            function(c, id, js::MODULE_REQUIRE)
        }
        js::MODULE_REQUIRE_RESOLVE | js::IMPORT_META_RESOLVE | js::IMPORT_META_RESOLVE_SYNC => {
            function(c, id, builtin)
        }
        js::MODULE_OBJECT_EXPORTS => {
            let module = module_object(c, id)?;
            get(c, module, "exports")
        }
        _ => Err(format!(
            "The host has no module binding for builtin {builtin}."
        )),
    }
}

pub(super) fn builtin_module(c: &mut Calls<'_>, id: u32) -> ResultOf<u64> {
    if let Some(value) = c.globals.loader.host_modules.get(&id) {
        return Ok(value.bits);
    }
    let record = c
        .image
        .records(COMPILED_RUNTIME_MODULES, 8)?
        .chunks_exact(8)
        .find(|row| word(row, 0) == id)
        .ok_or_else(|| {
            format!("Builtin module {id} is not registered. Bind it before loading the image.")
        })?;
    require(c, word(record, 4) & 0x3fff_ffff, u32::MAX, None)
}

pub(super) fn link_constant(c: &mut Calls<'_>, index: u32) -> ResultOf<u64> {
    let name = *crate::aot::abi::LINK_TIME_CONSTANTS
        .get(index as usize)
        .ok_or(INVALID)?;
    let path = match name {
        "applyFunction" => "Function.prototype.apply",
        "callFunction" => "Function.prototype.call",
        "isArray" => "Array.isArray",
        "arrayFromFastWithoutMapFn" => "Array.from",
        "defaultPromiseThen" => "Promise.prototype.then",
        // The loader settles an existing promise before an outer import promise adopts it.
        "rejectPromise" => return callback(c, Callback::SettlePromise { reject: true }),
        "resolvePromise" => return callback(c, Callback::SettlePromise { reject: false }),
        "newResolvedPromise" => "Promise.resolve",
        "newRejectedPromise" => "Promise.reject",
        "hasOwnPropertyFunction" => "Object.prototype.hasOwnProperty",
        "sameValue" => "Object.is",
        "jsonParse" => "JSON.parse",
        "jsonStringify" => "JSON.stringify",
        "min" => "Math.min",
        "ownKeys" => "Reflect.ownKeys",
        "reflectConstructFunction" => "Reflect.construct",
        "regExpBuiltinExec" => "RegExp.prototype.exec",
        "regExpCreate" => "RegExp",
        "stringIncludesInternal" => "String.prototype.includes",
        "stringIndexOfInternal" => "String.prototype.indexOf",
        "stringSubstring" => "String.prototype.substring",
        name => name,
    };
    let mut value = c.globals.object.bits;
    for member in path.split('.') {
        value = get(c, value, member)?;
    }
    if c.vm.native_cell(value).is_none() {
        return Err(format!("AOT link-time constant '{name}' is not installed."));
    }
    Ok(value)
}
