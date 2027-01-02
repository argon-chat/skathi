use super::*;
use crate::aot::{
    entry::{callbacks, objects, tests::fixture, Instance},
    Value,
};
use redjs::webapi::util::{enc_i32, TRUE};

fn frame<T>(m: &mut Instance<'_>, f: impl FnOnce(&mut Calls<'_>) -> Result<T, String>) -> T {
    // SAFETY: the owner stays at the same address during this synchronous ABI call.
    unsafe { m.context() };
    callbacks::with_frame(&mut m.vm, f).unwrap()
}

fn stub(c: &Calls<'_>, base: u64, key: u32) -> (u64, u64) {
    let o = object(c, base).unwrap();
    let field = Field::named(c, o, key).unwrap().unwrap();
    let header = u64::from(o[0] as u32)
        | (u64::from(slot_kind::FIELD) << 32)
        | (u64::from(field.out_of_line()) << 40);
    (header, u64::from(word(&field.row, 8)))
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn cached_fields_distinguish_misses_storage_and_live_receivers() {
    fixture("(x:unknown){return {x,y:2};}", |m, f| {
        let key = m.layout.key(&m.image, "x").unwrap();
        for n in [7, 42] {
            // SAFETY: the fixture creates a record with an inline boxed field.
            let record = unsafe { m.call(f, &[Value::number(n as f64)]) }.unwrap();
            frame(m, |c| {
                let o = object(c, record.bits)?;
                let x = Field::lookup(c, o, key, Location::Inline)?.unwrap();
                assert!(Field::lookup(c, o, key, Location::Extension)?.is_none());
                let collision = key + FIELD_CACHE_SIZE as u32;
                assert!(Field::lookup(c, o, collision, Location::Inline)?.is_none());
                let again = Field::lookup(c, o, key, Location::Inline)?.unwrap();
                assert_eq!(again.row, x.row);
                assert_eq!(again.slot(o)?.unwrap().read(o)?, Some(enc_i32(n)));
                Ok(())
            });
            drop(record);
            m.collect(true);
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn field_stubs_share_deletion_creation_and_gc_with_named_reads() {
    fixture("(x:unknown){return {x,y:2};}", |m, f| {
        // SAFETY: this factory returns a record with an ordinary boxed field.
        let record = unsafe { m.call(f, &[Value::number(1.)]) }.unwrap();
        let base = record.bits;
        let key = m.layout.key(&m.image, "x").unwrap();
        let new = m.string("kept").unwrap();
        let proto = m.object(&[("x", Value::number(0.))]).unwrap();
        frame(m, |c| {
            let (header, payload) = stub(c, base, key);
            assert!(Field::from_stub(c, base, 0, payload).is_err());
            c.run_native(|p| {
                // SAFETY: both slot words were decoded from this object's own layout.
                unsafe {
                    let p = p.cast();
                    assert_eq!(read(p, base, header, payload, 0), enc_i32(1));
                    write::<false>(p, base, header, payload, TRUE, 0);
                    assert_eq!(read(p, base, header, payload, 0), TRUE);
                    assert_eq!(probe::<{ op::ARE_STORES_PASSED_ABOVE }>(p, base), 1);
                    assert_eq!(by_key::<{ op::HAS_EXTRA_PROPERTY }>(p, base, key), 1);
                }
                UNDEF
            })?;
            objects::delete(c, base, key, true)?;
            assert_eq!(own(c, base, key)?, None);
            c.vm.native_cells.prototypes.insert(base, proto.bits);
            descriptors::freeze(c, &[proto.bits])?;
            assert!(!stores_pass(c, base)?);
            c.vm.native_cells.prototypes.remove(&base);
            let header = header as u32 as u64 | (u64::from(slot_kind::FIELD_CREATION) << 32);
            c.run_native(|p| {
                // SAFETY: the slot is absent and both operands live through the creation.
                unsafe {
                    let p = p.cast();
                    assert_eq!(by_key::<{ op::HAS_EXTRA_PROPERTY }>(p, base, key), 0);
                    write::<true>(p, base, header, payload, new.bits, 0);
                    read(p, base, header, payload, 0)
                }
            })
            .map(|bits| assert_eq!(bits, new.bits))
        });
        let bits = new.bits;
        drop(new);
        m.collect(true);
        frame(m, |c| {
            assert_eq!(objects::get(c, base, key)?, Some(bits));
            assert!(c.vm.native_cell(bits).is_some());
            Ok(())
        });
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn a_deferred_method_captures_an_environment_once_and_survives_gc() {
    fixture(
        "(x:number){ let n=x; const o={name:'A',get:()=>++n}; return ()=>o.get(); }",
        |m, f| {
            // SAFETY: the factory closes over a private compiled record.
            let reader = unsafe { m.call(f, &[Value::number(40.)]) }.unwrap();
            let Some(NativeCell::Closure(closure)) = m.vm.native_cell(reader.bits) else {
                panic!()
            };
            let base = closure.captures()[0];
            let key = m.layout.key(&m.image, "get").unwrap();
            let bits = frame(m, |c| {
                let o = object(c, base)?;
                let field = Field::named(c, o, key)?.unwrap();
                assert!(field.slot(o)?.unwrap().needs_closure(o));
                let (header, payload) = stub(c, base, key);
                c.run_native(|p| {
                    // SAFETY: the environment and deferred closure slot belong to this image.
                    unsafe {
                        let p = p.cast();
                        let value = by_key::<{ op::MATERIALIZE_DEFERRED_CLOSURE }>(p, base, key);
                        assert_eq!(value, read(p, base, header, payload, 0));
                        value
                    }
                })
            });
            m.collect(true);
            assert!(matches!(
                m.vm.native_cell(bits),
                Some(NativeCell::Closure(_))
            ));
            for expected in [41., 42.] {
                // SAFETY: the closure and the captured environment belong to this instance.
                assert_eq!(
                    unsafe { m.call(&reader, &[]) }.unwrap().as_number(),
                    Some(expected)
                );
            }
            // SAFETY: this new instance materializes its own method from the compiled call.
            let second = unsafe { m.call(f, &[Value::number(4.)]) }.unwrap();
            m.collect(true);
            // SAFETY: the live closure retains both its record and environment.
            assert_eq!(
                unsafe { m.call(&second, &[]) }.unwrap().as_number(),
                Some(5.)
            );
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn moving_a_compressed_field_to_extra_properties_preserves_the_value() {
    let source = "(x:unknown,y:unknown){
        const state={tag:{value:x}, done:x!==undefined, saved:y};
        return ()=>state.done?state.tag.value:state.saved;
    }";
    fixture(source, |m, f| {
        // SAFETY: the result retains the record and we never execute it after changing its field type.
        let owner = unsafe { m.call(f, &[Value::number(1.), Value::NULL]) }.unwrap();
        let Some(NativeCell::Closure(closure)) = m.vm.native_cell(owner.bits) else {
            panic!()
        };
        let base = closure.captures()[0];
        let key = m.layout.key(&m.image, "tag").unwrap();
        frame(m, |c| {
            let (header, payload) = stub(c, base, key);
            c.run_native(|p| {
                // SAFETY: changing a held Cell32 to a number must move it outside the slot.
                unsafe {
                    let p = p.cast();
                    assert_eq!(probe::<{ op::ARE_HELD_FIELDS_FILLED }>(p, base), 1);
                    write::<false>(p, base, header, payload, enc_i32(17), 0);
                    assert_eq!(probe::<{ op::ARE_HELD_FIELDS_FILLED }>(p, base), 0);
                    assert_eq!(
                        by_key::<{ op::GET_FIELD_OUTSIDE_SLOT }>(p, base, key),
                        enc_i32(17)
                    );
                    assert_eq!(read(p, base, header, payload, 0), UNDEF);
                }
                UNDEF
            })?;
            assert_eq!(objects::get(c, base, key)?, Some(enc_i32(17)));
            objects::store(c, base, key, TRUE)?;
            assert_eq!(objects::get(c, base, key)?, Some(TRUE));
            Ok(())
        });
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn side_properties_stop_cached_additions_but_keep_existing_slots() {
    let source = "(o:{first:number,last?:number}, key:string){
        Object.defineProperty(o,key,{value:3,enumerable:true});
        o.first++;
        return o.last;
    }";
    fixture(source, |m, f| {
        let src = m.object(&[("first", Value::number(1.))]).unwrap();
        let dst = m
            .object(&[("first", Value::number(1.)), ("last", Value::NULL)])
            .unwrap();
        let structure = |m: &Instance<'_>, v: &Value| match m.vm.native_cell(v.bits) {
            Some(NativeCell::Object(o)) => o[0] as u32,
            _ => panic!(),
        };
        let before = structure(m, &src);
        let after = structure(m, &dst);
        let header = u64::from(before) | (u64::from(slot_kind::TRANSITION) << 32) | (3u64 << 48);
        let first = m.layout.key(&m.image, "first").unwrap();
        frame(m, |c| {
            transition(c, src.bits, header, u64::from(after), TRUE)
        });
        assert_eq!(structure(m, &src), after);
        let mut side = None;
        for name in ["last", "middle"] {
            let object = m.object(&[("first", Value::number(1.))]).unwrap();
            assert_eq!(structure(m, &object), before);
            let key = m.string(name).unwrap();
            // SAFETY: the fixture defines one side property on the supplied object.
            unsafe { m.call(f, &[object.clone(), key]) }.unwrap();
            let id = structure(m, &object);
            assert_ne!(id, before, "{name}");
            assert_eq!(id, *side.get_or_insert(id));
            assert_eq!(m.layout.slot(id, first), Some(2));
            assert!(!m.layout.guarded(id));
            frame(m, |c| {
                assert!(transition(c, object.bits, header, u64::from(after), TRUE).is_err());
                let current = (header & !u64::from(u32::MAX)) | u64::from(id);
                assert!(transition(c, object.bits, current, u64::from(after), TRUE).is_err());
                assert_eq!(objects::get(c, object.bits, first)?, Some(enc_i32(2)));
                Ok(())
            });
        }
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn cached_transition_installs_the_destination_layout_and_traces_its_child() {
    fixture("(o:{x:unknown}){return o.x;}", |m, f| {
        let src = m.object(&[]).unwrap();
        let dst = m.object(&[("x", Value::NULL)]).unwrap();
        let value = m.string("via transition").unwrap();
        let structure = |v: &Value| match m.vm.native_cell(v.bits) {
            Some(NativeCell::Object(o)) => u64::from(o[0] as u32),
            _ => panic!(),
        };
        let header = structure(&src) | (u64::from(slot_kind::TRANSITION) << 32) | (2u64 << 48);
        let payload = structure(&dst);
        frame(m, |c| {
            assert!(transition(c, src.bits, header, payload + 1, value.bits).is_err());
            c.run_native(|p| {
                // SAFETY: the transition was built from these two live structures and an inline property.
                unsafe { add(p.cast(), src.bits, header, payload, value.bits, 0) };
                UNDEF
            })
        });
        drop(value);
        m.collect(true);
        // SAFETY: the destination layout contains the property requested by the compiled read.
        let text = unsafe { m.call(f, &[src]) }.unwrap();
        assert_eq!(m.text(&text).unwrap(), "via transition");
    });
}
