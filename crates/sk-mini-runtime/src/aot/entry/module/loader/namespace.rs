use super::*;

pub(super) enum Binding {
    Static(u32),
    Field(Value, u32),
}

pub(super) fn read_slot(c: &Calls<'_>, slot: u32, owner: u64) -> ResultOf<Option<u64>> {
    let words = if owner == 0 {
        &c.layout.words[c.layout.statics.clone()]
    } else {
        let Some(NativeCell::Object(words)) = c.vm.native_cell(owner) else {
            return Err("Missing AOT module environment.".into());
        };
        &words[..]
    };
    objects::Slot::variable(slot, words.len())?.read(words)
}

pub(in crate::aot::entry) fn export(c: &Calls<'_>, base: u64, key: u32) -> Option<ResultOf<u64>> {
    let loader = &c.globals.loader;
    if loader.fields.is_empty() {
        return None;
    }
    let (slot, owner) = match loader.fields.get(&(base, key))? {
        Binding::Static(slot) => (*slot, 0),
        Binding::Field(owner, slot) => (*slot, owner.bits),
    };
    Some(read_slot(c, slot, owner).and_then(|value| {
        value.ok_or_else(|| {
            format!(
                "Cannot access '{}' before initialization.",
                c.layout.name(&c.image, key).unwrap_or_default()
            )
        })
    }))
}

fn bind(
    c: &mut Calls<'_>,
    base: u64,
    key: u32,
    row: &[u8],
    environment: u64,
    depth: usize,
) -> ResultOf<()> {
    if depth > 64 {
        return Err("Circular AOT re-export.".into());
    }
    let payload = word(row, 4);
    let binding = match row[3] & 7 {
        export_kind::VARIABLE if row[7] == slot_repr::DEFERRED_CLOSURE => {
            let number = c.image.closure_number(payload & NO_ID)?;
            let function = c.singleton(number)?;
            return objects::store(c, base, key, function);
        }
        export_kind::VARIABLE => Binding::Static(payload),
        export_kind::NAMESPACE => {
            let ns = get_namespace(c, payload, 0, row[3] & 0x40 != 0)?;
            return objects::store(c, base, key, ns);
        }
        export_kind::INDIRECT | export_kind::FIELD => {
            let index = c
                .image
                .records(INDIRECT_EXPORTS, 8)?
                .chunks_exact(8)
                .nth(payload as usize)
                .ok_or(INVALID)?;
            let target = word(index, 0);
            let name_or_slot = word(index, 4);
            let mut exports = c
                .image
                .module_list(target, 24, MODULE_EXPORTS, 8)?
                .chunks_exact(8);
            if row[3] & 7 == export_kind::INDIRECT {
                let export = exports
                    .find(|e| small(e, 0) == name_or_slot)
                    .ok_or("Missing AOT re-export.")?;
                return bind(c, base, key, export, environment, depth + 1);
            }
            let owner = if environment == 0 {
                let hidden = exports.find(|e| e[3] & 7 == 7).ok_or(INVALID)?;
                read_slot(c, word(hidden, 4), 0)?.ok_or(INVALID)?
            } else {
                environment
            };
            Binding::Field(c.vm.native_cells.root(owner)?, name_or_slot)
        }
        _ => return Err(INVALID.into()),
    };
    c.globals.loader.fields.insert((base, key), binding);
    Ok(())
}

pub(super) fn get_namespace(
    c: &mut Calls<'_>,
    id: u32,
    environment: u64,
    deferred: bool,
) -> ResultOf<u64> {
    let identity = (id, environment, deferred);
    if let Some(value) = c.globals.loader.namespaces.get(&identity) {
        return Ok(value.bits);
    }
    let data = c.image.module_data(id)?;
    if c.globals.loader.namespaces.len() > c.globals.loader.status.len().saturating_mul(2) + 256 {
        return Err("Too many AOT namespace instances.".into());
    }
    let namespace = object(c)?;
    c.vm.native_cells.prototypes.insert(namespace, NULL);
    c.globals
        .loader
        .namespaces
        .insert(identity, c.vm.native_cells.root(namespace)?);
    c.globals.loader.owners.insert(namespace, id);
    let result = (|| {
        let mut keys = Vec::new();
        for row in c
            .image
            .module_list(id, 24, MODULE_EXPORTS, 8)?
            .chunks_exact(8)
        {
            if row[3] & 7 >= 4 {
                continue;
            }
            let name = c.image.module_text(small(row, 0))?;
            let key = c.layout.intern(&c.image, &name)?;
            keys.push(key);
            bind(c, namespace, key, row, environment, 0)?;
        }
        let common_js = data[14] & 7 == module_kind::COMMON_JS;
        if common_js {
            let value = require(c, id, u32::MAX, None)?;
            let default = c.layout.intern(&c.image, "default")?;
            objects::store(c, namespace, default, value)?;
            if numbers::is_object(c, value) {
                for property in enumeration::properties(c, value, false, false)? {
                    if property.name != "default"
                        && let Some(field) = property.read(c, value)?
                    {
                        put(c, namespace, &property.name, field)?;
                    }
                }
            }
        }
        let symbol = c.bindings.intrinsics[&js::SYMBOL_TO_STRING_TAG].bits;
        let key = descriptors::property_key(c, symbol)?;
        let tag = string(c, "Module")?;
        objects::store(c, namespace, key, tag)?;
        let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(namespace) else {
            return Err(INVALID.into());
        };
        c.layout.guard_stores(words)?;
        let cells = &mut c.vm.native_cells;
        cells
            .descriptors
            .entry(namespace)
            .or_default()
            .insert(key, 0);
        let added = cells.added_keys.entry(namespace).or_default();
        let level = if common_js || !keys.is_empty() {
            Integrity::Sealed
        } else {
            Integrity::Frozen
        };
        for key in keys {
            if !added.contains(&key) {
                added.push(key);
            }
        }
        cells.integrity.insert(namespace, level);
        if !deferred
            && environment == 0
            && data[13] & 2 != 0
            && matches!(data[14] & 7, module_kind::SOURCE_TEXT | module_kind::DATA)
        {
            let words = &mut c.layout.words[c.layout.statics.clone()];
            objects::Slot::variable(word(data, 8), words.len())?.write(words, namespace)?;
        }
        Ok(namespace)
    })();
    if result.is_err() {
        let loader = &mut c.globals.loader;
        loader.namespaces.remove(&identity);
        loader.owners.remove(&namespace);
        loader.fields.retain(|&(base, _), _| base != namespace);
    }
    result
}

fn plain(c: &Calls<'_>, base: u64) -> bool {
    matches!(c.vm.native_cell(base), Some(NativeCell::Object(_)))
        && !c.globals.loader.owners.contains_key(&base)
}

fn live(
    c: &mut Calls<'_>,
    target: u64,
    source: u64,
    from: u32,
    to: u32,
    getter: u64,
    reuse: bool,
) -> ResultOf<()> {
    if !plain(c, target)
        || !plain(c, source)
        || objects::index(c, to).is_some()
        || !c.callable(getter)
    {
        return Err(INVALID.into());
    }
    if reuse && let Some(value) = objects::own(c, source, from)? {
        let accessor = descriptors::accessor(c, source, from).is_some();
        let marker = c.layout.intern(&c.image, "__esModule")?;
        if (accessor && objects::own(c, source, marker)?.is_some_and(|v| c.truthy(v)))
            || (!accessor
                && !descriptors::configurable(c, source, from)
                && matches!(
                    descriptors::write_mode(c, source, from)?,
                    descriptors::Write::Blocked
                ))
        {
            let descriptor = descriptors::describe(c, source, from, value)?;
            return descriptors::define_from_descriptor(c, target, to, descriptor).map(|_| ());
        }
    }
    let descriptor = object(c)?;
    put(c, descriptor, "get", getter)?;
    put(c, descriptor, "enumerable", TRUE)?;
    descriptors::define_from_descriptor(c, target, to, descriptor).map(|_| ())
}

pub(super) fn define_live(
    c: &mut Calls<'_>,
    target: u64,
    source: u64,
    key: u64,
    alias: u64,
    getter: u64,
) -> ResultOf<()> {
    let from = descriptors::property_key(c, key)?;
    let to = if alias == UNDEF {
        from
    } else {
        descriptors::property_key(c, alias)?
    };
    live(c, target, source, from, to, getter, true)
}

pub(super) fn re_export(
    c: &mut Calls<'_>,
    target: u64,
    source: u64,
    getter: u32,
    rule: u32,
) -> ResultOf<()> {
    let info = ClosureInfo::read(&c.image, getter)?;
    if info.references != 2 || info.count != 2 || !plain(c, source) || source == target {
        return Err(INVALID.into());
    }
    for property in enumeration::properties(c, source, false, false)? {
        if property.name == "default" {
            continue;
        }
        let key = property.key.ok_or(INVALID)?;
        if objects::own(c, target, key)?.is_some() {
            continue;
        }
        let name = c.property_name(key)?;
        let captures = if rule & 1 == 0 {
            [name, source]
        } else {
            [source, name]
        };
        let closure = Closure::new(info, &captures)?;
        let function = c.vm.alloc_native(NativeCell::Closure(closure))?.bits;
        live(c, target, source, key, key, function, rule & 2 != 0)?;
    }
    Ok(())
}
