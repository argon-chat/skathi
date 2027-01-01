use super::{
    descriptors, objects, operations::calls, Calls, Closure, ClosureInfo, NativeCell,
    OperationResult, RuntimeTable, ENTRY_COUNT,
};
use crate::aot::abi::{builtin, op};
use crate::aot::{range, word, PROGRAM_TABLES};
use redjs::webapi::util::{NULL, UNDEF};

pub(super) const CLASSES: usize = 68 + 3 * 8;
const CONSTRUCTED_ALLOCATIONS: usize = 68 + 7 * 8;
const CONSTRUCT_ENTRIES: usize = 68 + 44 * 8;
const REQUESTS: usize = 68 + 58 * 8;

pub(super) struct Class<'a> {
    pub(super) fields: &'a [u8],
    pub(super) base: u32,
    rank: usize,
    pub(super) constructor: u32,
    proven_once: bool,
    methods: &'a [[u8; 8]],
    static_methods: &'a [[u8; 8]],
}

pub(super) fn class(program: &[u8], index: u32) -> Option<Class<'_>> {
    let count = word(program, 36);
    if index >= count {
        return None;
    }
    // Each group of 32 layout indices carries an occupancy mask and a prefix count.
    let classes = range(program, CLASSES, 4)?;
    let group = classes.get((index as usize / 32) * 8..)?.get(..8)?;
    let mask = word(group, 0);
    let bit = 1 << (index % 32);
    if mask & bit == 0 {
        return None;
    }
    let rank = word(group, 4) as usize + (mask & (bit - 1)).count_ones() as usize;
    let pos = count.div_ceil(32) as usize * 8 + rank * 4;
    let offset = word(classes.get(pos..pos + 4)?, 0) as usize;
    let layout = program.get(offset..offset + 32)?;
    let flags = word(layout, 0);
    if flags & 15 != 1 || word(layout, 4) != index {
        return None;
    }
    let prefix = 56 + 4 * ((flags >> 28) & 1) + 16 * ((flags >> 29) & 1);
    let data = offset.checked_sub(prefix as usize)?;
    let fields = (word(layout, 16) & 0xffff) as usize;
    let start = offset + 32;
    let operands = (word(layout, 16) >> 16) as usize;
    let first = start + fields * 12 + operands * 4;
    let instance_count = word(program, data + 16) as usize;
    let count = instance_count + word(program, data + 20) as usize;
    let records = program.get(first..first + count * 8)?.as_chunks::<8>().0;
    let (methods, static_methods) = records.split_at(instance_count);
    Some(Class {
        fields: program.get(start..start + fields * 12)?,
        base: word(program, data),
        rank,
        constructor: word(program, data + 8),
        proven_once: flags >> 19 & 3 == 2,
        methods,
        static_methods,
    })
}

fn function(c: &Calls<'_>, closure: u64) -> Result<u32, String> {
    let Some(NativeCell::Closure(f)) = c.vm.native_cell(closure) else {
        return Err("The AOT class requires a constructor closure.".into());
    };
    let program = c.image.section(PROGRAM_TABLES).unwrap();
    let number = (f.word() >> 32) as u32 & 0x3f_ffff;
    word(program, 56)
        .checked_add(number)
        .filter(|&id| id < word(program, 60))
        .ok_or_else(|| "Invalid AOT constructor function number.".into())
}

pub(super) fn set_parent(c: &mut Calls<'_>, object: u64, parent: u64) -> Result<(), String> {
    if !matches!(
        c.vm.native_cell(object),
        Some(
            NativeCell::Object(_)
                | NativeCell::Closure(_)
                | NativeCell::Array(_)
                | NativeCell::Host(..)
                | NativeCell::Method(..)
                | NativeCell::Bound(_)
                | NativeCell::Collection(_)
                | NativeCell::WeakCollection(_)
                | NativeCell::Boxed(_)
        )
    ) || (parent != NULL
        && !matches!(
            c.vm.native_cell(parent),
            Some(
                NativeCell::Object(_)
                    | NativeCell::Closure(_)
                    | NativeCell::Method(..)
                    | NativeCell::Array(_)
                    | NativeCell::Collection(_)
                    | NativeCell::WeakCollection(_)
                    | NativeCell::Boxed(_)
                    | NativeCell::Bound(_)
                    | NativeCell::Host(..)
            )
        ))
    {
        return Err("Expected an object and its prototype.".into());
    }
    let mut next = parent;
    for _ in 0..256 {
        if next == NULL {
            break;
        }
        if next == object {
            return Err("Cyclic AOT prototype.".into());
        }
        next = objects::parent(c, next);
    }
    if next != NULL {
        return Err("AOT prototype chain is too long.".into());
    }
    c.layout.set_compiled_parent(c.vm, object, parent)?;
    if let Some(NativeCell::Collection(o)) = c.vm.native_cell_mut(object) {
        // IsPristine permits generated calls to bypass overridden Map and Set methods.
        o[0] &= !(1 << 54);
    }
    c.vm.native_cells.prototypes.insert(object, parent);
    c.vm.native_store(object);
    Ok(())
}

fn prototype(c: &mut Calls<'_>, constructor: u64) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, "prototype")?;
    objects::get(c, constructor, key)?
        .filter(|&value| value == NULL || super::numbers::is_object(c, value))
        .ok_or_else(|| "The AOT constructor prototype must be an object or null.".into())
}

pub(super) fn allocation_parent(
    c: &mut Calls<'_>,
    target: u64,
    fallback: u64,
) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, "prototype")?;
    Ok(objects::get(c, target, key)?
        .filter(|&value| super::numbers::is_object(c, value))
        .unwrap_or(fallback))
}

pub(super) fn init_prototype(
    c: &mut Calls<'_>,
    constructor: u64,
    key: u32,
    attributes: u8,
) -> Result<u64, String> {
    let ctor_key = c.layout.intern(&c.image, "constructor")?;
    let words = c.layout.object(None, vec![], &[])?;
    let proto = c.vm.alloc_native(NativeCell::Object(words))?;
    descriptors::define_native(
        c,
        proto.bits,
        ctor_key,
        constructor,
        descriptors::WRITABLE | descriptors::CONFIGURABLE,
        None,
    )?;
    let cells = &mut c.vm.native_cells;
    cells
        .members
        .entry(constructor)
        .or_default()
        .insert(key, proto.bits);
    // A lazily created prototype precedes the function's user-defined properties.
    cells
        .added_keys
        .entry(constructor)
        .or_default()
        .insert(0, key);
    cells
        .descriptors
        .entry(constructor)
        .or_default()
        .insert(key, attributes);
    c.vm.native_store(constructor);
    Ok(proto.bits)
}

fn make_class(
    c: &mut Calls<'_>,
    request: u32,
    constructor: u64,
    heritage: u64,
    parent: u64,
) -> Result<u64, String> {
    let program = c.image.section(PROGRAM_TABLES).unwrap();
    let index = range(program, REQUESTS, 4)
        .and_then(|bytes| bytes.get(request as usize..request as usize + 4))
        .map(|r| word(r, 0))
        .ok_or("Missing AOT class request.")?;
    let class = class(program, index).ok_or("Invalid AOT class index.")?;
    if class.constructor != function(c, constructor)? {
        return Err("The AOT constructor does not match the class definition.".into());
    }
    let proto_key = c.layout.key(&c.image, "prototype")?;
    let proto = init_prototype(c, constructor, proto_key, 0)?;
    if !matches!(parent, 0 | UNDEF) {
        set_parent(c, proto, parent)?;
    }
    if !matches!(heritage, 0 | NULL | UNDEF) {
        set_parent(c, constructor, heritage)?;
    }
    let first = word(program, 56);
    for (holder, methods) in [(proto, class.methods), (constructor, class.static_methods)] {
        for row in methods {
            let packed = word(row, 0);
            let flags = packed >> 26;
            // Explicit DefineMethod calls supply the closure and any computed key later.
            if flags & 4 != 0 {
                continue;
            }
            if flags & 1 != 0 {
                return Err("Missing computed AOT class method key.".into());
            }
            let number = word(row, 4)
                .checked_sub(first)
                .ok_or("Invalid AOT method function number.")?;
            let capture = flags & 2 != 0;
            let function = if class.proven_once && !capture {
                c.singleton(number)?
            } else {
                let info = ClosureInfo::read(&c.image, number)?;
                let Some(NativeCell::Closure(ctor)) = c.vm.native_cell(constructor) else {
                    return Err("Expected an AOT class constructor.".into());
                };
                let captures = ctor
                    .captures()
                    .get(..usize::from(capture))
                    .ok_or("Missing AOT class method environment.")?;
                let closure = Closure::new(info, captures)?;
                c.vm.alloc_native(NativeCell::Closure(closure))?.bits
            };
            descriptors::define_method(c, holder, packed & 0xff_ffff, function, packed >> 24 & 3)?;
        }
    }
    // A single evaluation can bypass SetConstructPrototype even with captured variables.
    // Image code indexes by class rank, allocations by function.
    if class.proven_once {
        let root = c.vm.native_cells.root(proto)?;
        let slot = c
            .layout
            .class_prototypes
            .get_mut(class.rank)
            .ok_or("Invalid AOT class prototype index.")?;
        c.layout.pinned_prototypes.insert(class.constructor, root);
        *slot = proto;
    }
    Ok(constructor)
}

pub(super) fn allocation_prototype(c: &mut Calls<'_>, number: u32) -> Result<Option<u64>, String> {
    let program = c.image.section(PROGRAM_TABLES).unwrap();
    let rows = range(program, CONSTRUCTED_ALLOCATIONS, 6)
        .ok_or("Invalid AOT constructor allocation table.")?
        .as_chunks::<6>()
        .0;
    let found = rows
        .binary_search_by_key(&number, |row| word(row, 0) & 0xff_ffff)
        .map_err(|_| "Missing AOT constructor for allocation.")?;
    let function = word(&rows[found], 2) >> 8;
    if let Some(proto) = c.layout.pinned_prototypes.get(&function) {
        return Ok(Some(proto.bits));
    }
    // Plain constructors with a proven stable prototype can omit SetConstructPrototype.
    if let Some(number) = function.checked_sub(word(program, 56))
        && let Ok(info) = ClosureInfo::read(&c.image, number)
        && info.fixed_prototype
        && info.count == 0
        && info.executable == 1
    {
        let constructor = c.singleton(number)?;
        return prototype(c, constructor).map(Some);
    }
    Ok(None)
}

fn method(
    c: &mut Calls<'_>,
    constructor: u64,
    property: u64,
    function: u64,
    bits: u32,
) -> Result<(), String> {
    let key = match c.vm.native_cell(property) {
        Some(NativeCell::String(_)) => descriptors::property_key(c, property)?,
        Some(NativeCell::Symbol(s)) => s[9] as u32,
        _ => return Err("Expected a string or symbol class method name.".into()),
    };
    let holder = if bits & 1 != 0 {
        constructor
    } else {
        prototype(c, constructor)?
    };
    descriptors::define_method(c, holder, key, function, bits >> 1 & 3)
}

fn make_this(c: &mut Calls<'_>, constructor: u64, target: u64) -> Result<u64, String> {
    let id = function(c, constructor)?;
    let parent = allocation_parent(
        c,
        target,
        c.bindings.intrinsics[&super::intrinsics::OBJECT_PROTOTYPE].bits,
    )?;
    let program = c.image.section(PROGRAM_TABLES).unwrap();
    let row = range(program, CONSTRUCTED_ALLOCATIONS, 6)
        .ok_or("Invalid AOT constructor allocation table.")?
        .chunks_exact(6)
        .find(|row| word(row, 2) >> 8 == id);
    let object = if let Some(row) = row {
        objects::allocate(c, word(row, 0) & 0xff_ffff)?
    } else {
        let words = c.layout.object(None, vec![], &[])?;
        c.vm.alloc_native(NativeCell::Object(words))?.bits
    };
    set_parent(c, object, parent)?;
    Ok(object)
}

type InstancePtr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn new_class(
    instance: InstancePtr,
    request: u32,
    constructor: u64,
    heritage: u64,
    parent: u64,
) -> OperationResult {
    // SAFETY: all arguments belong to the paused image frame.
    let c = unsafe { calls(instance) };
    let value = make_class(c, request, constructor, heritage, parent).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn define_method(
    instance: InstancePtr,
    class: u64,
    key: u64,
    function: u64,
    bits: u32,
) -> u64 {
    // SAFETY: the stub keeps the class and its method live through the store.
    let c = unsafe { calls(instance) };
    if let Err(e) = method(c, class, key, function, bits) {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn class_prototype(instance: InstancePtr, constructor: u64) -> u64 {
    // SAFETY: prototype lookup uses the active instance's cells synchronously.
    let c = unsafe { calls(instance) };
    prototype(c, constructor).unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn construct_prototype(instance: InstancePtr, target: u64) -> OperationResult {
    // SAFETY: the calling frame retains new.target.
    let c = unsafe { calls(instance) };
    let value = allocation_parent(
        c,
        target,
        c.bindings.intrinsics[&super::intrinsics::OBJECT_PROTOTYPE].bits,
    )
    .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn resolve_heritage(instance: InstancePtr, heritage: u64) -> OperationResult {
    if heritage == NULL {
        return OperationResult {
            value: NULL,
            exception: 0,
        };
    }
    // SAFETY: for an existing class the parent is its prototype.
    OperationResult {
        value: unsafe { class_prototype(instance, heritage) },
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn set_construct_prototype(
    instance: InstancePtr,
    object: u64,
    parent: u64,
    allocation: u32,
    _empty: u32,
) -> u64 {
    // SAFETY: the image retains the prototype and optional receiver.
    let c = unsafe { calls(instance) };
    let object = if object == 0 {
        objects::allocate(c, allocation)
    } else {
        Ok(object)
    };
    object
        .and_then(|o| set_parent(c, o, parent).map(|()| o))
        .unwrap_or_else(|e| c.fail(e))
}

#[skathi_macros::aot_fn]
unsafe fn set_literal_prototype(
    instance: InstancePtr,
    object: u64,
    parent: u64,
    strict: u32,
) -> u64 {
    // SAFETY: the stub holds the literal and prototype in this frame.
    let c = unsafe { calls(instance) };
    let primitive = parent != NULL && !super::numbers::is_object(c, parent);
    if (strict != 0 || !primitive)
        && let Err(e) = set_parent(c, object, parent)
    {
        c.fail(e);
    }
    0
}

#[skathi_macros::aot_fn]
unsafe fn create_this(instance: InstancePtr, constructor: u64, target: u64) -> OperationResult {
    // SAFETY: the constructor and new.target are live in the current image frame.
    let c = unsafe { calls(instance) };
    let value = make_this(c, constructor, target).unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn super_base(instance: InstancePtr, home: u64, kind: u32) -> u64 {
    // SAFETY: the home object is live on the calling frame.
    let c = unsafe { calls(instance) };
    let object = match kind {
        0 => home,
        1 => match prototype(c, home) {
            Ok(p) => p,
            Err(e) => return c.fail(e),
        },
        _ => return c.fail("Unknown AOT super home kind.".into()),
    };
    objects::parent(c, object)
}

pub(super) fn construct(
    c: &mut Calls<'_>,
    callee: u64,
    target: u64,
    args: &[u64],
) -> Result<u64, String> {
    if let Some(NativeCell::Bound(bound)) = c.vm.native_cell(callee) {
        let constructor = bound[4];
        if !super::proxy::constructible(c, constructor) {
            return Err("The bound target is not a constructor.".into());
        }
        let mut values = bound[6..].to_vec();
        values.extend_from_slice(args);
        let target = if target == callee {
            constructor
        } else {
            target
        };
        return construct(c, constructor, target, &values);
    }
    if let Some(p) = super::proxy::of(c, callee) {
        return p.construct(c, target, args);
    }
    if let Some(NativeCell::Closure(f)) = c.vm.native_cell(callee) {
        let mut entry = f.word();
        let mut allocates_this = entry >> 63 != 0;
        if !allocates_this {
            let program = c.image.section(PROGRAM_TABLES).unwrap();
            let rows = range(program, CONSTRUCT_ENTRIES, 8)
                .ok_or("Invalid AOT constructor entries.")?
                .as_chunks::<8>()
                .0;
            if let Ok(index) = rows.binary_search_by_key(&f.number(), |row| word(row, 0)) {
                let target = word(&rows[index], 4);
                if target != u32::MAX {
                    // Plain functions can have a separate boxed entry for new.target.
                    allocates_this = target >> 31 != 0;
                    entry = ClosureInfo::read(&c.image, target & 0x7fff_ffff)?.word;
                }
            }
        }
        let receiver = if !allocates_this {
            make_this(c, callee, target)?
        } else {
            UNDEF
        };
        let mut values = Vec::with_capacity(args.len() + 1);
        if entry & (1 << 57) != 0 {
            values.push(target);
        }
        values.extend_from_slice(args);
        let value = c.invoke_entry(callee, receiver, &values, Some(entry))?;
        if super::numbers::is_object(c, value) {
            return Ok(value);
        }
        if receiver == UNDEF {
            return Err("The AOT class constructor returned no object.".into());
        }
        return Ok(receiver);
    }
    let Some(NativeCell::Method(..)) = c.vm.native_cell(callee) else {
        return Err(format!("Expected an AOT constructor, got {callee:#x}."));
    };
    if !super::proxy::constructible(c, callee) {
        return Err("The native AOT function is not a constructor.".into());
    }
    if target == callee || callee == c.bindings.intrinsics[&builtin::Promise.id].bits {
        return c.host_construct(callee, target, args);
    }
    let map = callee == c.bindings.intrinsics[&builtin::Map.id].bits;
    let collection = map || callee == c.bindings.intrinsics[&builtin::Set.id].bits;
    let value = if collection {
        super::collections::create(c, map)?
    } else {
        c.host_construct(callee, target, args)?
    };
    let parent = allocation_parent(c, target, objects::parent(c, value))?;
    set_parent(c, value, parent)?;
    if collection {
        // The iterable constructor reads set/add through the new target's prototype.
        return super::collections::populate(c, value, map, args.first().copied().unwrap_or(UNDEF));
    }
    Ok(value)
}

#[skathi_macros::aot_fn]
unsafe fn construct_args(
    instance: InstancePtr,
    callee: u64,
    target: u64,
    count: u32,
    values: *const u64,
) -> OperationResult {
    // SAFETY: the image keeps count boxed arguments on its stack until the call returns.
    let (c, args) = unsafe { (calls(instance), super::arrays::arguments(count, values)) };
    let value = args
        .and_then(|args| construct(c, callee, target, args))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn construct_list(
    instance: InstancePtr,
    callee: u64,
    target: u64,
    list: u64,
) -> OperationResult {
    // SAFETY: all cells are live on the calling frame.
    let c = unsafe { calls(instance) };
    let value = if let Some(NativeCell::Array(a)) = c.vm.native_cell(list) {
        let args = a
            .elements()
            .map(|v| if v == 0 { UNDEF } else { v })
            .collect::<Vec<_>>();
        construct(c, callee, target, &args).unwrap_or_else(|e| c.fail(e))
    } else {
        c.fail("The AOT constructor expects an array of arguments.".into())
    };
    OperationResult {
        value,
        exception: 0,
    }
}

// Dynamic subclass prototypes can change between calls, so leave the
// optional structure cache empty and keep using the constructor lookup.
#[skathi_macros::aot_fn]
unsafe fn begin_member_guards(p: InstancePtr, index: u32, _at_end: u32) {
    // SAFETY: this operation runs after initial class members are installed.
    let c = unsafe { calls(p) };
    let Some(class) = c
        .image
        .section(PROGRAM_TABLES)
        .and_then(|b| class(b, index))
    else {
        c.fail("Unknown AOT class for member guards.".into());
        return;
    };
    // The mini VM performs descriptor-aware stores instead of patching watched code.
    if let Some(&proto) = c.layout.class_prototypes.get(class.rank)
        && let Some(NativeCell::Object(words)) = c.vm.native_cell_mut(proto)
        && let Err(e) = c.layout.guard_stores(words)
    {
        c.fail(e);
    }
}

#[skathi_macros::aot_fn]
fn remember_structure(_: InstancePtr, _object: u64, _class: u32, _offset: u32) -> usize {
    0
}

fn read_super(c: &mut Calls<'_>, base: u64, receiver: u64, key: u32) -> Result<u64, String> {
    if matches!(base, NULL | UNDEF) {
        return Err("Cannot read a property through a null super prototype.".into());
    }
    Ok(objects::resolve(c, base, key, true, receiver)?.unwrap_or(UNDEF))
}

#[skathi_macros::aot_fn]
unsafe fn super_by_id<const CLASS: bool>(
    p: InstancePtr,
    base: u64,
    receiver: u64,
    key: u32,
) -> OperationResult {
    // SAFETY: this prototype and receiver belong to the invoking image.
    let c = unsafe { calls(p) };
    let start = if CLASS {
        prototype(c, base).map(|home| objects::parent(c, home))
    } else {
        Ok(base)
    };
    let value = start
        .and_then(|start| read_super(c, start, receiver, key))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn super_get(p: InstancePtr, base: u64, key: u64, receiver: u64) -> OperationResult {
    // SAFETY: the stub retains all operands until property lookup completes.
    let c = unsafe { calls(p) };
    let value = descriptors::property_key(c, key)
        .and_then(|k| read_super(c, base, receiver, k))
        .unwrap_or_else(|e| c.fail(e));
    OperationResult {
        value,
        exception: 0,
    }
}

#[skathi_macros::aot_fn]
unsafe fn super_set(
    p: InstancePtr,
    base: u64,
    key: u64,
    value: u64,
    receiver: u64,
    mode: u32,
) -> u64 {
    // SAFETY: the original receiver is retained through the setter.
    let c = unsafe { calls(p) };
    match descriptors::property_key(c, key).and_then(|k| objects::set(c, base, k, value, receiver))
    {
        Ok(false) if mode != 0 => {
            c.fail("Cannot assign to a read-only super property.".into());
        }
        Err(e) => {
            c.fail(e);
        }
        _ => {}
    }
    0
}

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::GET_SUPER_BASE] = super_base as *const ();
    slots[op::BEGIN_MEMBER_GUARDS] = begin_member_guards as *const ();
    slots[op::GET_SUPER_PROPERTY_BY_ID] = super_by_id::<false> as *const ();
    slots[op::GET_SUPER_PROPERTY_OF_CLASS_BY_ID] = super_by_id::<true> as *const ();
    slots[op::SUPER_GET] = super_get as *const ();
    slots[op::SUPER_SET] = super_set as *const ();
    slots[op::DEFINE_METHOD] = define_method as *const ();
    slots[op::SET_LITERAL_PROTOTYPE] = set_literal_prototype as *const ();
    slots[op::CONSTRUCT] = construct_args as *const ();
    slots[op::CONSTRUCT_WITH_ARRAY] = construct_list as *const ();
    slots[op::SUPER_CONSTRUCT] = construct_args as *const ();
    slots[op::SUPER_CONSTRUCT_LIST] = construct_list as *const ();
    slots[op::CREATE_THIS] = create_this as *const ();
    slots[op::RESOLVE_HERITAGE] = resolve_heritage as *const ();
    slots[op::NEW_CLASS] = new_class as *const ();
    slots[op::GET_CLASS_PROTOTYPE] = class_prototype as *const ();
    slots[op::REMEMBER_STRUCTURE_OF_CLASS] = remember_structure as *const ();
    slots[op::GET_CONSTRUCT_PROTOTYPE] = construct_prototype as *const ();
    slots[op::SET_CONSTRUCT_PROTOTYPE] = set_construct_prototype as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::{tests::compile, Image, Instance};
    use crate::aot::abi::op;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn single_evaluation_class_keeps_its_prototype_when_the_constructor_captures() {
        let bytes = compile(
            r#"
            function makeCache(path: string) {
                class Cache {
                    readonly dir = path + "/tmp";
                    #used: string | null = null;
                    read() { return this.#used ?? this.dir; }
                }
                const cache = new Cache();
                return () => Reflect.get(cache, "read")?.call(cache);
            }
            globalThis.read = makeCache("home");
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: the module's global keeps the reader and its captured instance alive.
        unsafe {
            m.evaluate(1).unwrap();
            m.collect(true);
            let read = m.global("read").unwrap();
            let value = m.call(&read, &[]).unwrap();
            assert_eq!(m.text(&value).unwrap(), "home/tmp");
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_super_constructor_preserves_message_and_prototype() {
        let bytes = compile(
            r#"
            class Fault extends Error {
                constructor(message: string) { super(message); }
                read() { return this.message; }
            }
            const error = new Fault("test");
            globalThis.result = error.read();
            globalThis.parent = Object.getPrototypeOf(error) === Fault.prototype;
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!(image.uses(op::NEW_CLASS) && !image.uses(op::DEFINE_METHOD));
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this module only derives from the native Error constructor.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        let result = m.global("result").unwrap();
        assert_eq!(m.text(&result).unwrap(), "test");
        assert_eq!(m.global("parent").unwrap().as_bool(), Some(true));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_class_with_private_state_and_prototype_methods() {
        let bytes = compile(
            r#"
            export function probe(v: unknown) {
                class C {
                    #x: unknown;
                    constructor(x: unknown) {this.#x = x}
                    read() { return this.#x }
                    write(x: unknown) {this.#x = x}
                }
                const item = new C(42);
                item.write(v);
                return item.read();
            }
            Object.assign(globalThis, {probe});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!([1, 16, 35, 36, 40].iter().all(|&slot| image.uses(slot)));
        let mut m = Instance::new(&image).unwrap();
        let probe = m.closure(1, &[]).unwrap();
        let prototypes = m.vm.native_cells.prototypes.len();
        let members = m.vm.native_cells.members.len();
        for i in 0..32 {
            let expected = format!("instance {i}");
            let value = m.string(&expected).unwrap();
            // SAFETY: the fixture creates a class with boxed inline fields
            // and two prototype methods. The sole argument remains rooted.
            let result = unsafe { m.call(&probe, &[value]) }.unwrap();
            m.collect(i % 4 == 0);
            assert_eq!(m.text(&result).unwrap(), expected);
        }
        m.collect(true);
        assert_eq!(m.vm.native_cells.prototypes.len(), prototypes);
        assert_eq!(m.vm.native_cells.members.len(), members);
    }
}
