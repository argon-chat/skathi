use super::{calls, Calls, Header, NativeCell, Ptr};
use crate::aot::{
    abi::{js, ty, BOXED_METHODS},
    entry::{
        builtin::Registration,
        classes, descriptors,
        host::GETTER,
        numbers,
        objects::{
            self,
            lookup::{lookup, Lookup},
        },
    },
    word, PROGRAM_TABLES,
};
use redjs::webapi::util::{NULL, TRUE, UNDEF};

const VALUE: u8 = 0;
const ABSENT: u8 = 1;
const ACCESSOR: u8 = 2;
const PRESENT: u8 = 3;
const ABSENT_OWN: u8 = 4;

const CALL_METHOD: u8 = 0;
const NO_EXTRA_PROPERTY: u8 = 1;
const READ_UNLESS_AS_MADE: u8 = 3;
const TRUTH: u8 = 4;
const PRESENCE: u8 = 5;
const OWN: u8 = 6;
const PENDING_GETTER: u8 = 7;
const CACHED_GETTER: u8 = 8;
const PROVEN_ABSENT: u8 = 9;
const TYPED_OWN: u8 = 11;
const WALK: u8 = 12;
const FUNCTION: u8 = 13;
const STORE: u8 = 14;
const PLAIN_INSTANCE: u8 = 15;
const UNCHANGED_HOLDER: u8 = 16;
const UNCHANGED_CHAIN: u8 = 17;
const UNCHANGED_MEMBER: u8 = 18;

fn probe(c: &Calls<'_>, base: u64, key: u32, own_only: bool) -> Lookup {
    if matches!(base, 0 | NULL | UNDEF) || objects::index(c, key).is_some() {
        return Lookup::Slow;
    }
    if numbers::is_object(c, base) || own_only {
        return lookup(c, base, key, own_only);
    }
    if let Ok(Some(value)) = objects::own(c, base, key) {
        return Lookup::Data(value);
    }
    lookup(c, objects::parent(c, base), key, false)
}

fn method(c: &Calls<'_>, id: u32) -> Option<(u64, &'static str, u64)> {
    let (holder, name) = inventory::iter::<Registration>
        .into_iter()
        .find_map(|r| r.spec.named_method(id))?;
    let builtins = &c.bindings.intrinsics;
    let original = builtins.get(&id).or_else(|| builtins.get(&(id | GETTER)))?;
    Some((builtins.get(&holder)?.bits, name, original.bits))
}

fn unchanged_method(c: &mut Calls<'_>, receiver: Option<u64>, read: u64, id: u32) -> Option<bool> {
    let (holder, name, original) = method(c, id)?;
    if read != 0 {
        return Some(read == original);
    }
    let key = c.layout.lookup(&c.image, name)?;
    match probe(c, receiver.unwrap_or(holder), key, receiver.is_none()) {
        Lookup::Data(bits) | Lookup::Accessor([bits, _]) => Some(bits == original),
        Lookup::Absent => Some(false),
        Lookup::Slow => None,
    }
}

fn plain_instance(c: &Calls<'_>, receiver: u64, index: u32) -> Option<bool> {
    let NativeCell::Object(o) = c.vm.native_cell(receiver)? else {
        return None;
    };
    if Header::kind(o[0]) != ty::COMPILED_OBJECT {
        return None;
    }
    let class = classes::class(c.image.section(PROGRAM_TABLES)?, index);
    let prototype = class
        .as_ref()
        .and_then(|row| c.layout.pinned_prototypes.get(&row.constructor));
    let fields = objects::fields(&c.image, objects::shape(o)).ok()?;
    let mut parent = objects::parent(c, receiver);
    for _ in 0..256 {
        if parent == NULL || prototype.is_some_and(|p| p.bits == parent) {
            return Some(true);
        }
        let held = c
            .layout
            .pinned_prototypes
            .values()
            .any(|p| p.bits == parent);
        if held && prototype.is_none() {
            return None;
        }
        for field in fields.chunks_exact(12) {
            let key = word(field, 0) & 0xff_ffff;
            if field[4] & 0xc4 != 0 || field[5] & 0x40 != 0 || key == 0 {
                continue;
            }
            if held
                && !class
                    .as_ref()?
                    .fields
                    .chunks_exact(12)
                    .any(|f| word(f, 0) & 0xff_ffff == key)
            {
                continue;
            }
            match probe(c, parent, key, true) {
                Lookup::Data(_) if !held => return Some(false),
                Lookup::Accessor(_) => return Some(false),
                _ => {}
            }
        }
        parent = objects::parent(c, parent);
    }
    Some(false)
}

fn unchanged_chain(c: &Calls<'_>, number: u32) -> Option<bool> {
    let program = c.image.section(PROGRAM_TABLES)?;
    let function = number.checked_add(word(program, 56))?;
    let mut prototype = c.layout.pinned_prototypes.get(&function)?.bits;
    let mut current = (0..word(program, 36))
        .find_map(|i| classes::class(program, i).filter(|row| row.constructor == function))?;
    for _ in 0..256 {
        if c.layout.pinned_prototypes.get(&current.constructor)?.bits != prototype {
            return Some(false);
        }
        prototype = objects::parent(c, prototype);
        if current.base == u32::MAX {
            return Some(prototype == c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits);
        }
        current = classes::class(program, current.base)?;
    }
    Some(false)
}

fn matches_answer(c: &mut Calls<'_>, base: u64, answer: u64, key: u32, flags: u32) -> Option<bool> {
    let stub = (flags >> 8) as u8;
    let kind = flags as u8;
    match stub {
        PLAIN_INSTANCE => return plain_instance(c, base, key),
        UNCHANGED_MEMBER => return unchanged_method(c, None, 0, base as u32),
        UNCHANGED_CHAIN => return unchanged_chain(c, answer as u32),
        UNCHANGED_HOLDER => {
            if base as u32 != js::OBJECT_PROTOTYPE {
                return None;
            }
            let holder = c.bindings.intrinsics.get(&js::OBJECT_PROTOTYPE)?.bits;
            let keys = c.vm.native_cells.added_keys.get(&holder)?;
            return Some(keys.iter().all(|&key| {
                let Some(name) = c.layout.name(&c.image, key) else {
                    return true;
                };
                name == "__proto__"
                    || crate::aot::abi::builtin::Object
                        .methods
                        .iter()
                        .any(|m| m.is_prototype_name(&name))
            }));
        }
        PROVEN_ABSENT if !numbers::is_object(c, base) => return None,
        READ_UNLESS_AS_MADE | WALK if answer == 0 => return None,
        CACHED_GETTER if !numbers::is_object(c, answer) => return None,
        _ => {}
    }
    let query = matches!(stub, CALL_METHOD | NO_EXTRA_PROPERTY | PROVEN_ABSENT);
    if !query && (flags & (1 << 16) != 0 || flags & (1 << 17) != 0 && matches!(answer, 0 | UNDEF)) {
        return None;
    }
    let own = matches!(stub, OWN | TYPED_OWN) || query && kind == ABSENT_OWN;
    let found = probe(c, base, key, own);
    let (actual, value) = match found {
        Lookup::Data(v) => (VALUE, v),
        Lookup::Accessor([get, _]) => (ACCESSOR, get),
        Lookup::Absent => (ABSENT, UNDEF),
        Lookup::Slow => return None,
    };
    if query {
        return Some(match kind {
            PRESENT => actual != ABSENT,
            ABSENT_OWN | ABSENT => actual == ABSENT,
            ACCESSOR => actual == ACCESSOR,
            _ => actual == VALUE && c.equal(answer, value, true),
        });
    }
    match stub {
        PRESENCE | OWN | TYPED_OWN => Some((answer == TRUE) == (actual != ABSENT)),
        STORE => Some(
            actual != ACCESSOR
                && matches!(
                    descriptors::write_mode(c, base, key).ok()?,
                    descriptors::Write::Store
                ),
        ),
        FUNCTION => Some(
            kind == actual
                && matches!(c.vm.native_cell(value), Some(NativeCell::Closure(f)) if f.number() == answer as u32),
        ),
        CACHED_GETTER | PENDING_GETTER => {
            let getter = match c.vm.native_cell(answer) {
                Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::GETTER_SETTER => o[1],
                _ => answer,
            };
            Some(actual == ACCESSOR && value == getter)
        }
        // Never re-run an accessor to validate its result.
        _ if actual == ACCESSOR && value != UNDEF => None,
        TRUTH => Some((answer == TRUE) == c.truthy(value)),
        _ => Some(c.equal(answer, value, true)),
    }
}

pub(super) unsafe extern "sysv64" fn stale_answer(
    p: Ptr,
    base: u64,
    answer: u64,
    key: u32,
    flags: u32,
) {
    // SAFETY: this inquiry uses the current instance without invoking getters or proxy traps.
    let c = unsafe { calls(p) };
    if matches_answer(c, base, answer, key, flags) == Some(false) {
        let name = c
            .layout
            .name(&c.image, key)
            .unwrap_or_else(|| key.to_string());
        c.fail(format!(
            "AOT property lookup check failed for {name:?} (stub {}).",
            flags >> 8 & 255
        ));
    }
}

pub(super) unsafe extern "sysv64" fn stale_member(p: Ptr, receiver: u64, read: u64, form: u32) {
    // SAFETY: the stub holds the receiver and any previously read callee live.
    let c = unsafe { calls(p) };
    if let Some(&id) = BOXED_METHODS.get(form as usize)
        && unchanged_method(c, Some(receiver), read, id) == Some(false)
    {
        c.fail(format!("AOT builtin method {id} changed before the call."));
    }
}
