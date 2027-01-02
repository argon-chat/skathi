use super::{calls, header, Calls, Header, NativeCell, Ptr};
use crate::aot::{
    abi::{js, op, opcode, stub_family, ty},
    entry::{enumeration, objects, operations::active_calls},
};

const COUNTS: u64 = 1 << 63;
const SECOND: u64 = 1 << 62;
const STORE: u64 = 1 << 61;
const REST: u64 = 1 << 60;
const MULTIPLIER: u64 = 0x9e37_79b9_7f4a_7c15;

#[derive(Default)]
pub(super) struct Effects {
    writes: [u64; 8],
    rest: u64,
}

struct Digest([u64; 8]);

impl Digest {
    fn mix(&mut self, lane: usize, word: u64) {
        let hash = (self.0[lane] ^ word).wrapping_mul(MULTIPLIER);
        self.0[lane] = hash ^ (hash >> 29);
    }

    fn words(&mut self, lane: usize, words: &[u64]) {
        for &word in words {
            self.mix(lane, word);
        }
    }

    fn bytes(&mut self, lane: usize, bytes: &[u8]) {
        let (words, tail) = bytes.as_chunks::<8>();
        for &word in words {
            self.mix(lane, u64::from_le_bytes(word));
        }
        for &byte in tail {
            self.mix(lane, u64::from(byte));
        }
    }

    fn first(&mut self, c: &Calls<'_>, cell: &NativeCell, kind: u8) {
        match cell {
            NativeCell::String(s) => {
                let (data, _) = s.characters();
                self.words(
                    6,
                    &[
                        s.implementation(),
                        u64::from(s.hash_and_flags()),
                        u64::from(s.len()),
                        data,
                    ],
                );
            }
            NativeCell::Object(o) if kind == ty::COMPILED_OBJECT => {
                self.mix(0, o[1] >> 32);
                self.mix(1, o[1] & 0xf800_0000);
                if let Ok(order) = enumeration::record_order(c, o) {
                    for &key in order {
                        self.mix(1, u64::from(u16::from_le_bytes(key)));
                    }
                } else {
                    self.mix(1, o[1] & 0x07ff_ffff);
                }
                self.words(2, &o[2..]);
                if let Some(ext) = &o.extension {
                    self.words(2, &ext.words);
                }
            }
            NativeCell::Array(a) => {
                let storage = a.storage();
                self.mix(4, header(cell) >> 32 & 0x1f);
                self.mix(4, storage[1..].as_ptr() as u64);
                self.mix(4, a.len() as u64);
                self.mix(4, storage[0] >> 32);
                self.words(5, &storage[1..=a.len()]);
            }
            NativeCell::Host(o, handle) if (ty::ARRAY_BUFFER..=ty::DATA_VIEW).contains(&kind) => {
                if kind == ty::ARRAY_BUFFER {
                    self.words(7, &[o[5], o[9]]);
                } else {
                    self.words(7, &o[2..6]);
                    self.mix(
                        7,
                        c.vm.aot_view_bytes(*handle)
                            .map_or(0, |bytes| bytes.len() as u64),
                    );
                }
            }
            _ => {}
        }
    }

    fn named(&mut self, c: &Calls<'_>, cell: &NativeCell, header: u64) {
        let value = cell.address();
        let registry = &c.vm.native_cells;
        let mut sum = 0u64;
        // A rehash alone must not change a property digest.
        let mut property = |key: u32, bits: u64| {
            const KEY: u64 = 0xbf58_476d_1ce4_e5b9;
            let word = (bits ^ u64::from(key).wrapping_mul(KEY)).wrapping_mul(MULTIPLIER);
            sum = sum.wrapping_add((word ^ (word >> 29)).wrapping_mul(KEY));
        };
        if Header::kind(header) != ty::COMPILED_OBJECT
            && let NativeCell::Object(o) | NativeCell::Host(o, _) = cell
            && let Some(keys) = c.layout.inline_keys(header as u32)
        {
            for (&key, &bits) in keys.iter().zip(&o[2..]) {
                property(key, bits);
            }
        }
        if let Some(members) = registry.members.get(&value) {
            for (&key, &bits) in members.iter() {
                property(key, bits);
            }
        }
        if let Some(attributes) = registry.descriptors.get(&value) {
            for (&key, &flags) in attributes {
                property(key, u64::from(flags));
            }
        }
        if let Some(accessors) = registry.accessors.get(&value) {
            for (&key, &[get, set]) in accessors {
                property(key, get ^ set.rotate_left(32));
            }
        }
        if sum != 0 {
            self.mix(2, sum);
        }
    }

    fn second(&mut self, c: &Calls<'_>, cell: &NativeCell, header: u64) {
        let kind = Header::kind(header);
        if kind == ty::COMPILED_ENVIRONMENT {
            self.words(4, cell.references());
            return;
        }
        if kind < ty::OBJECT {
            return;
        }
        self.mix(0, header & 0xffff_ffff);
        self.mix(1, objects::parent(c, cell.address()));
        self.named(c, cell, header);
        match cell {
            NativeCell::Closure(f) => {
                for &capture in f.references() {
                    if let Some(NativeCell::Object(o)) = c.vm.native_cell(capture)
                        && Header::kind(o[0]) == ty::COMPILED_ENVIRONMENT
                    {
                        self.words(4, &o[1..]);
                    }
                }
            }
            NativeCell::Host(_, handle) if (ty::ARRAY_BUFFER..=ty::DATA_VIEW).contains(&kind) => {
                if let Some(bytes) = c.vm.aot_view_bytes(*handle) {
                    if bytes.len() <= 8192 {
                        self.bytes(3, bytes);
                    } else {
                        self.bytes(3, &bytes[..4096]);
                        self.bytes(3, &bytes[bytes.len() - 4096..]);
                    }
                }
            }
            NativeCell::Collection(o) => {
                self.mix(5, o[2]);
                if let Some(NativeCell::CompactTable(t, _)) = c.vm.native_cell(o[2]) {
                    let entries = &t[1..];
                    if entries.len() <= 1024 {
                        self.words(5, entries);
                    } else {
                        self.words(5, &entries[..512]);
                        self.words(5, &entries[entries.len() - 512..]);
                    }
                }
            }
            NativeCell::Host(_, handle) if kind == ty::JS_PROMISE => {
                let state = match c.vm.promise_state(*handle) {
                    None => [0, 0],
                    Some(Ok(value)) => [1, value],
                    Some(Err(value)) => [2, value],
                };
                self.words(6, &state);
            }
            NativeCell::Object(o) => match kind {
                ty::JS_DATE => self.mix(6, o[2]),
                ty::REG_EXP_OBJECT => self.words(7, &o[2..4]),
                ty::JS_ARRAY_ITERATOR
                | ty::JS_MAP_ITERATOR
                | ty::JS_SET_ITERATOR
                | ty::JS_STRING_ITERATOR
                | ty::JS_REG_EXP_STRING_ITERATOR
                | ty::JS_ASYNC_FROM_SYNC_ITERATOR => self.words(6, &o[2..]),
                _ => {}
            },
            _ => {}
        }
    }
}

fn pack(lanes: u64, hashes: &[u64; 8], shift: u32) -> u64 {
    let mut packed = 0;
    for (lane, hash) in hashes.iter().enumerate() {
        if lanes & (1 << lane) != 0 {
            packed |= (hash >> shift & 0xff) << (lane * 8);
        }
    }
    packed
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn digest(value: u64, lanes: u64) -> u64 {
    // SAFETY: this leaf always runs synchronously under the current image's guard.
    let c = unsafe { active_calls() };
    let effects = &mut c.constants.checks.effects;
    if lanes & STORE != 0 {
        if let Some(writes) = effects.writes.get_mut(lanes as u8 as usize) {
            *writes = writes.wrapping_add(1);
        } else {
            c.fail("Invalid AOT effects counter.".into());
        }
        return 0;
    }
    if lanes & COUNTS != 0 {
        return pack(
            lanes,
            &effects.writes.map(|n| n.wrapping_mul(MULTIPLIER)),
            56,
        );
    }
    if lanes & REST != 0 {
        return effects.rest;
    }
    effects.rest = 0;
    let Some(cell) = c.vm.native_cell(value) else {
        return 0;
    };
    let mut digest = Digest([1; 8]);
    if lanes & SECOND != 0 {
        digest.second(c, cell, header(cell));
    } else {
        digest.first(c, cell, Header::kind(header(cell)));
    }
    c.constants.checks.effects.rest = pack(lanes, &digest.0, 48);
    pack(lanes, &digest.0, 56)
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn collections(_vm: u64) -> u64 {
    // SAFETY: the mini instance owns the collector corresponding to the image's VM pointer.
    unsafe { active_calls() }.vm.native_collections()
}

fn known_write(part: u32, rows: u32, differs: u64) -> bool {
    const WRITES: u32 = 3;
    const VARIABLE: u32 = 1 << 14;
    const SECOND_DIGEST: u32 = 1 << 15;
    const STRUCTURE: u64 = 0xff;
    const PROPERTIES: u64 = 0xff << 16;
    const OBJECT_FIELDS: u64 = 0xff << 16;
    let operation = rows & 0xffff;
    if part & 0xff != WRITES || part & VARIABLE != 0 || part >> 16 == 0xffff {
        return false;
    }
    // Materializing a deferred closure can fill its slot during a read.
    if part & SECOND_DIGEST == 0 {
        return matches!(
            operation,
            opcode::GET_DEFERRED_CLOSURE_SLOT | opcode::GET_DEFERRED_CLOSURE_SLOT_OR_UNDEFINED
        ) && differs & !OBJECT_FIELDS == 0;
    }
    let callee = rows >> 16;
    let row = if callee == 0xffff { operation } else { callee };
    let allowed = match row {
        0..2048 => match row {
            opcode::GET_CONSTRUCT_PROTOTYPE
            | opcode::PROP_GET
            | opcode::SUPER_GET
            | opcode::CHECK_ITERATION_RESTART
            | opcode::CHECK_INLINEE_FALLBACK => STRUCTURE | PROPERTIES,
            _ => return false,
        },
        2048..6144 => match (row - 2048) as usize {
            op::SET_CONSTRUCT_PROTOTYPE
            | op::DID_CREATE_FIELD
            | op::READ_RUNNING_NO_CODE
            | op::READ_BEFORE_LOOP => STRUCTURE,
            op::OBJECT_CREATE => PROPERTIES,
            _ => return false,
        },
        6144..8192 => match u64::from(row - 6144) {
            stub_family::ALLOCATE_CELL
            | stub_family::ALLOCATE_INSTANCE
            | stub_family::DID_CREATE_FIELD_OF_SLOT
            | stub_family::PUT_SLOT_OR_ADD => STRUCTURE,
            stub_family::BUILTIN_CELL => STRUCTURE | PROPERTIES,
            _ => return false,
        },
        _ if row - 8192 == js::OBJECT_CREATE => PROPERTIES,
        _ => return false,
    };
    differs & !allowed == 0
}

#[skathi_macros::aot_fn]
pub(super) unsafe fn false_effects(
    p: Ptr,
    function: u32,
    position: u32,
    part: u32,
    rows: u32,
    differs: u64,
) {
    if known_write(part, rows, differs) {
        return;
    }
    // SAFETY: the reporting stub holds this frame until it returns to the guard.
    unsafe { calls(p) }.fail(format!(
        "AOT effects check failed at function {function}, position {position} (part {part:#x}, rows {rows:#x}, difference {differs:#x})."
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_exceptions_only_cover_their_own_lanes() {
        let operation = opcode::GET_DEFERRED_CLOSURE_SLOT;
        assert!(known_write(3, operation, 1 << 16));
        assert!(!known_write(3, operation, (1 << 16) | 1));
        assert!(!known_write(0xffff_0003, operation, 1 << 16));
        let row = (2048 + op::OBJECT_CREATE as u32) << 16;
        assert!(known_write(0x8003, row, 1 << 16));
        assert!(!known_write(0x8003, row, 1));
    }
}
