use super::{
    classes::class, objects, operations::calls, Header, Image, NativeCell, OperationResult,
    RuntimeTable, Value, Vm, ENTRY_COUNT,
};
use crate::aot::abi::{op, ty};
use crate::aot::cell::{PrivateField, Words};
use crate::aot::{word, PROGRAM_TABLES};
use redjs::webapi::util::{enc_bool, enc_i32};

const PRIVATE: u8 = 0x40;
const BRAND: u8 = 0x80;
const OPTIONAL: u8 = 1;
const OUT_OF_LINE: u8 = 2;
const FIELD_SIZE: usize = 12;

fn name(field: &[u8]) -> u32 {
    word(field, 0) & 0xff_ffff
}

fn token(vm: &mut Vm, image: &Image<'_>, index: u32) -> Result<Value, String> {
    let program = image.section(PROGRAM_TABLES).unwrap();
    let layout = class(program, index).ok_or("Invalid AOT class index.")?;
    let inherited = if layout.base == u32::MAX {
        &[][..]
    } else {
        class(program, layout.base)
            .ok_or("Invalid base of AOT class.")?
            .fields
    };
    let brand = layout.fields.chunks_exact(FIELD_SIZE).position(|f| {
        f[4] & (BRAND | OPTIONAL) == BRAND
            && !inherited
                .chunks_exact(FIELD_SIZE)
                .any(|b| name(b) == name(f))
    });
    // JSCellButterfly has four fixed slots before the names. The two optional
    // structure caches stay null so ordinary receivers use the runtime path.
    let len = 4 + layout.fields.len() / FIELD_SIZE;
    let mut words = Words::new(2 + len);
    words[0] = Header::class_token().bits();
    words[1] = (len as u64) << 32 | len as u64;
    words[2] = enc_i32(index as i32);
    words[3] = enc_i32(brand.map_or(-1, |i| i as i32));
    vm.alloc_native(NativeCell::ClassToken(words))
}

fn inline_slot(fields: &[u8], key: u32, len: usize) -> Result<Option<objects::Slot>, String> {
    fields
        .chunks_exact(FIELD_SIZE)
        .find(|f| name(f) == key && f[4] & (PRIVATE | OUT_OF_LINE) == PRIVATE)
        .map(|field| objects::Slot::parse(field, len))
        .transpose()
}

#[derive(Clone, Copy)]
enum Action {
    Get,
    Has,
    Define(u64),
    Set(u64),
}

fn access(
    vm: &mut Vm,
    image: &Image<'_>,
    object: u64,
    token: u64,
    field: u32,
    action: Action,
) -> Result<u64, String> {
    let Some(NativeCell::ClassToken(t)) = vm.native_cell(token) else {
        return Err("Invalid private field token.".into());
    };
    let layout = class(image.section(PROGRAM_TABLES).unwrap(), t[2] as u32)
        .ok_or("Invalid private field layout.")?;
    let declared = layout
        .fields
        .chunks_exact(FIELD_SIZE)
        .nth(field as usize)
        .filter(|f| f[4] & PRIVATE != 0)
        .ok_or("Invalid AOT private field index.")?;
    let is_brand = declared[4] & BRAND != 0;
    let mut inline = None;
    let mut current = None;
    match vm.native_cell(object) {
        None
        | Some(
            NativeCell::String(_)
            | NativeCell::Symbol(_)
            | NativeCell::BigInt(_)
            | NativeCell::ClassToken(_),
        ) => {
            return Err("A private field needs an object receiver.".into());
        }
        Some(NativeCell::Object(o)) if Header::kind(o[0]) == ty::COMPILED_OBJECT => {
            let fields = objects::fields(image, objects::shape(o))?;
            let brand = t[3] as u32;
            let belongs = if brand == u32::MAX || is_brand {
                true
            } else {
                let f = layout
                    .fields
                    .chunks_exact(FIELD_SIZE)
                    .nth(brand as usize)
                    .ok_or("Invalid AOT class brand.")?;
                match inline_slot(fields, name(f), o.len())? {
                    Some(slot) => slot.read(o)? == Some(token),
                    None => false,
                }
            };
            if belongs && let Some(slot) = inline_slot(fields, name(declared), o.len())? {
                let value = slot.read(o)?;
                if !is_brand || value.is_none() || value == Some(token) {
                    inline = Some(slot);
                    current = value;
                }
            }
        }
        _ => {}
    }
    let side = vm.native_cells.private.get_mut(&object).and_then(|slots| {
        slots
            .iter_mut()
            .find(|f| f.token == token && f.index == field)
    });
    if let Some(slot) = &side {
        current = Some(slot.value);
    }
    let value = match action {
        Action::Has => return Ok(enc_bool(current.is_some())),
        Action::Get => return current.ok_or_else(|| "The object lacks this private field.".into()),
        Action::Set(_) if current.is_none() => {
            return Err("Cannot write an absent private field.".into());
        }
        Action::Define(_) if current.is_some() => {
            return Err("Cannot define a private field twice.".into());
        }
        Action::Set(value) | Action::Define(value) => value,
    };
    if is_brand && value != token {
        return Err("Invalid AOT private brand.".into());
    }
    if let Some(slot) = side {
        slot.value = value;
    } else if let Some(slot) = inline {
        let Some(NativeCell::Object(o)) = vm.native_cell_mut(object) else {
            return Err("Invalid private field owner.".into());
        };
        slot.write(o, value)?;
    } else {
        vm.native_cells
            .private
            .entry(object)
            .or_default()
            .push(PrivateField {
                token,
                index: field,
                value,
            });
    }
    vm.native_store(object);
    Ok(0)
}

type InstancePtr = *const *const RuntimeTable;

#[skathi_macros::aot_fn]
unsafe fn new_token(instance: InstancePtr, index: u32) -> u64 {
    // SAFETY: the allocating stub borrows the active instance synchronously.
    let c = unsafe { calls(instance) };
    token(c.vm, &c.image, index)
        .map(|v| v.bits)
        .unwrap_or_else(|e| c.fail(e))
}

macro_rules! reader {
    ($name:ident, $action:ident) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(
            instance: InstancePtr,
            object: u64,
            token: u64,
            field: u32,
        ) -> OperationResult {
            // SAFETY: the stub cannot re-enter the image while reading the slot.
            let c = unsafe { calls(instance) };
            let value = access(c.vm, &c.image, object, token, field, Action::$action)
                .unwrap_or_else(|e| c.fail(e));
            OperationResult {
                value,
                exception: 0,
            }
        }
    };
}
macro_rules! writer {
    ($name:ident, $action:ident) => {
        #[skathi_macros::aot_fn]
        unsafe fn $name(
            instance: InstancePtr,
            object: u64,
            token: u64,
            field: u32,
            value: u64,
        ) -> u64 {
            // SAFETY: the stub cannot re-enter the image while writing the slot.
            let c = unsafe { calls(instance) };
            if let Err(e) = access(c.vm, &c.image, object, token, field, Action::$action(value)) {
                c.fail(e);
            }
            0
        }
    };
}
reader!(get, Get);
reader!(has, Has);
writer!(set, Set);
writer!(define, Define);

pub(super) fn install(slots: &mut [*const (); ENTRY_COUNT]) {
    slots[op::NEW_CLASS_TOKEN] = new_token as *const ();
    slots[op::PRIVATE_GET] = get as *const ();
    slots[op::PRIVATE_HAS] = has as *const ();
    slots[op::PRIVATE_SET] = set as *const ();
    slots[op::PRIVATE_DEFINE] = define as *const ();
}

#[cfg(test)]
mod tests {
    use super::super::classes::CLASSES;
    use super::*;
    use crate::aot::{
        entry::{tests::compile, Instance},
        SECTIONS,
    };

    fn program_with_private_field() -> Vec<u8> {
        let mut bytes = vec![0; 592 + 256];
        let pos = SECTIONS + PROGRAM_TABLES * 8;
        bytes[pos..pos + 4].copy_from_slice(&592u32.to_le_bytes());
        bytes[pos + 4..pos + 8].copy_from_slice(&256u32.to_le_bytes());
        let program = &mut bytes[592..];
        for (at, value) in [
            (36, 36u32),
            (CLASSES, 104),
            (CLASSES + 4, 6),
            (104, 0x8000_0000),
            (112, 0x8),
            (116, 1),
            (124, 184),
            (128, u32::MAX),
            (184, 1),
            (188, 35),
            (200, 1),
            (220, PRIVATE as u32),
        ] {
            program[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn private_fields_belong_to_one_evaluation_and_trace_their_owners_edges() {
        let bytes = program_with_private_field();
        let image = Image {
            bytes: &bytes,
            code: &[],
            modules: &[],
        };
        let mut vm = Vm::from_image(crate::engine::Image::load(&[0xc3]).unwrap()).unwrap();
        assert!(token(&mut vm, &image, 34).is_err());
        assert!(token(&mut vm, &image, 36).is_err());
        let first = token(&mut vm, &image, 35).unwrap();
        let second = token(&mut vm, &image, 35).unwrap();
        let mut object = Words::new(2);
        object[0] = Header::object(crate::aot::cell::FIRST_OBJECT).bits();
        let owner = vm.alloc_native(NativeCell::Object(object)).unwrap();
        let object = owner.bits;
        let field = |vm: &mut Vm, t: u64, op| access(vm, &image, object, t, 0, op);
        let a = first.bits;
        let b = second.bits;
        assert!(field(&mut vm, a, Action::Get).is_err());
        assert!(field(&mut vm, a, Action::Set(object)).is_err());
        assert!(access(&mut vm, &image, Value::NULL.bits, a, 0, Action::Has).is_err());
        assert!(access(&mut vm, &image, object, a, 1, Action::Has).is_err());
        field(&mut vm, a, Action::Define(Value::UNDEFINED.bits)).unwrap();
        assert_eq!(field(&mut vm, a, Action::Has), Ok(enc_bool(true)));
        assert_eq!(field(&mut vm, b, Action::Has), Ok(enc_bool(false)));
        assert!(field(&mut vm, a, Action::Define(object)).is_err());
        field(&mut vm, b, Action::Define(object)).unwrap();
        vm.collect(true);
        let child = vm.alloc_native(NativeCell::string("new")).unwrap().bits;
        field(&mut vm, a, Action::Set(child)).unwrap();
        drop((first, second));
        vm.collect(false);
        vm.collect(true);
        assert!(vm.native_cell(child).is_some());
        assert_eq!(field(&mut vm, a, Action::Get), Ok(child));
        assert_eq!(field(&mut vm, b, Action::Get), Ok(object));
        drop(owner);
        vm.collect(true);
        for address in [object, a, b, child] {
            assert!(vm.native_cell(address).is_none());
        }
        assert!(vm.native_cells.private.is_empty());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn incremented_private_fields_obey_the_image_integer_range() {
        let bytes = compile(
            r#"
            class Counter {
                #next = 1;
                take() { return this.#next++; }
            }
            class Requests {
                #counter = new Counter();
                send() { return this.#counter.take(); }
            }
            const requests = new Requests();
            globalThis.requests = requests;
            globalThis.read = () => requests.send();
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: the module and its synchronous reader share the same live image.
        unsafe {
            m.evaluate(1).unwrap();
            let read = m.global("read").unwrap();
            for id in 1..=4 {
                assert_eq!(m.call(&read, &[]).unwrap().as_number(), Some(id as f64));
            }
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn private_fields_keep_packed_numbers_and_references() {
        let bytes = compile(
            r#"
            class Counters {
                #value = 1.5;
                #ids: number[] = [];
                add(id:number) { this.#ids.push(id); this.#value += id; }
                total() { return this.#value + this.#ids.length; }
            }
            const c=new Counters();
            c.add(4);
            globalThis.counter=c;
            globalThis.read=()=>c.total();
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Instance::new(&image).unwrap();
        // SAFETY: this synchronous module only reads and updates its own class.
        unsafe { m.evaluate(1) }.unwrap();
        m.collect(true);
        let read = m.global("read").unwrap();
        // SAFETY: the exported reader expects no arguments.
        assert_eq!(
            unsafe { m.call(&read, &[]) }.unwrap().as_number(),
            Some(6.5)
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_private_methods_use_a_captured_class_token() {
        let bytes = compile(
            r#"
            export function factory() {
                return class C {
                    #x: unknown;
                    constructor(x: unknown) {this.#x = x}
                    static probe(o: C) {return o.#x;}
                    static has(o: C) {return #x in o;}
                    static write(o: C,x: unknown) {o.#x=x;}
                };
            }
            Object.assign(globalThis,{factory});
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        assert!((1..=5).all(|slot| image.uses(slot)));
        let mut m = Instance::new(&image).unwrap();
        let factory = m.closure(1, &[]).unwrap();
        // SAFETY: this factory defines three named static methods on a full constructor.
        let class = unsafe { m.call(&factory, &[]) }.unwrap();
        m.collect(true);
        let mut member = |key| {
            let id = m.layout.key(&image, key).unwrap();
            let bits = *m.vm.native_cells.members[&class.bits].get(&id).unwrap();
            m.vm.native_cells.root(bits).unwrap()
        };
        let probe = member("probe");
        let has = member("has");
        let write = member("write");
        let prototype = member("prototype").bits;
        let Some(NativeCell::Closure(method)) = m.vm.native_cell(probe.bits) else {
            panic!("Missing static method");
        };
        let brand = method.captures()[0];
        let owner = m.object(&[]).unwrap();
        // SAFETY: the three static method entries take an ordinary object,
        // fall through to the private helpers and share the rooted token.
        unsafe {
            assert_eq!(
                m.call(&has, std::slice::from_ref(&owner))
                    .unwrap()
                    .as_bool(),
                Some(false)
            );
            access(
                &mut m.vm,
                &image,
                owner.bits,
                brand,
                1,
                Action::Define(Value::NULL.bits),
            )
            .unwrap();
            assert_eq!(
                m.call(&has, std::slice::from_ref(&owner))
                    .unwrap()
                    .as_bool(),
                Some(true)
            );
            m.collect(true);
            for i in 0..32 {
                let expected = format!("field {i}");
                let new = m.string(&expected).unwrap();
                m.call(&write, &[owner.clone(), new]).unwrap();
                m.collect(false);
                let result = m.call(&probe, std::slice::from_ref(&owner)).unwrap();
                assert_eq!(m.text(&result).unwrap(), expected);
            }
        }
        let ids = [
            class.bits, prototype, probe.bits, has.bits, write.bits, brand,
        ];
        drop((class, probe, has, write, owner));
        m.collect(true);
        for id in ids {
            assert!(m.vm.native_cell(id).is_none());
            assert!(!m.vm.native_cells.members.contains_key(&id));
        }
    }
}
