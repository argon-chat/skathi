use super::*;
use crate::aot::{
    abi::{js, BOXED_METHODS},
    entry::{callbacks, objects, tests::fixture},
    Value,
};
use redjs::webapi::util::{enc_f64, enc_i32, FALSE, TRUE, UNDEF};

#[test]
fn integer_return_preserves_signed_zero_and_length_limits() {
    let double = |n: f64| n.to_bits().wrapping_add(1 << 49);
    for n in [i32::MIN as f64, 0., i32::MAX as f64] {
        assert!(integer_as_written(double(n), 0));
    }
    for n in [-0., -1.5, i32::MIN as f64 - 1., f64::INFINITY, f64::NAN] {
        assert!(!integer_as_written(double(n), 1 << 31));
    }
    let limit = (1u64 << 32) as f64;
    assert!(!integer_as_written(enc_f64(limit), 0));
    assert!(integer_as_written(enc_f64(limit), 1 << 31));
    assert!(!integer_as_written(enc_f64(limit + 1.), 1 << 31));
    assert!(!integer_as_written(TRUE, 0));
}

#[test]
fn validation_slots_are_registered() {
    let mut slots = [std::ptr::null(); ENTRY_COUNT];
    install(&mut slots);
    for i in (248..=257).chain([331, 332, 622]) {
        assert!(!slots[i].is_null(), "Missing slot {i}");
    }
    assert_eq!(slots.iter().filter(|p| !p.is_null()).count(), 13);
}

fn check(c: &mut Calls<'_>, f: impl FnOnce(Ptr)) -> Result<u64, String> {
    c.run_native(|p| {
        f(p.cast());
        0
    })
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn fresh_results_and_ended_lifetimes_follow_the_heap() {
    fixture("(){return 1}", |m, _| {
        let a = m.array(&[]).unwrap();
        let b = m.array(&[]).unwrap();
        // SAFETY: the live instance and value handles stay pinned through all probes.
        unsafe { m.context() };
        callbacks::with_frame(&mut m.vm, |c| {
            let epoch = c.run_native(|_| unsafe { effects::collections(0) })?;
            let fresh = |c: &mut Calls<'_>, value: u64, before, receiver, first| {
                check(c, |p| unsafe {
                    check_fresh(p, value, before, 9, receiver, first)
                })
            };
            fresh(c, TRUE, epoch, TRUE, TRUE)?;
            assert!(fresh(c, a.bits, epoch, a.bits, 0)
                .unwrap_err()
                .contains("receiver"));
            assert!(fresh(c, a.bits, epoch, 0, a.bits)
                .unwrap_err()
                .contains("first argument"));
            fresh(c, a.bits, epoch, 0, 0)?;
            assert!(fresh(c, a.bits, epoch, 0, 0)
                .unwrap_err()
                .contains("previously"));
            c.vm.collect(true);
            let next = c.run_native(|_| unsafe { effects::collections(0) })?;
            assert_ne!(next, epoch);
            fresh(c, a.bits, epoch, 0, 0)?;
            assert!(fresh(c, b.bits, next, 0, 0)
                .unwrap_err()
                .contains("survived"));
            check(c, |p| unsafe {
                poison_at_frame(p, a.bits, 1 << 31 | 10, 64);
                poison_at_frame(p, b.bits, 11, 64);
            })?;
            for v in [&a, &b] {
                assert!(c.vm.native_cells.check(v).unwrap_err().contains("lifetime"));
                assert!(c.vm.native_cell(v.bits).is_none());
            }
            c.vm.collect(true);
            Ok(())
        })
        .unwrap();
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn effects_digest_separates_storage_elements_properties_and_counters() {
    const COUNTS: u64 = 1 << 63;
    const SECOND: u64 = 1 << 62;
    const STORE: u64 = 1 << 61;
    const REST: u64 = 1 << 60;
    fixture("(a: {x:number}){return a.x}", |m, _| {
        let a = m.array(&[Value::number(1.)]).unwrap();
        let obj = m.object(&[("x", Value::number(1.))]).unwrap();
        // SAFETY: run_native keeps the instance active for the synchronous digest requests.
        unsafe { m.context() };
        callbacks::with_frame(&mut m.vm, |c| {
            let digest = |c: &mut Calls<'_>, value, lanes| {
                c.run_native(|_| unsafe { effects::digest(value, lanes) })
            };
            let pair = |c: &mut Calls<'_>, value, lanes| -> Result<_, String> {
                Ok((digest(c, value, lanes)?, digest(c, 0, REST)?))
            };
            let before = pair(c, a.bits, 0xff)?;
            let Some(NativeCell::Array(array)) = c.vm.native_cell_mut(a.bits) else {
                unreachable!()
            };
            array.put(0, enc_i32(2))?;
            let after = pair(c, a.bits, 0xff)?;
            assert_ne!(before, after);
            assert_eq!(
                ((before.0 ^ after.0) | (before.1 ^ after.1)) & !(0xff << 40),
                0
            );
            let key = c.layout.intern(&c.image, "x")?;
            let before = pair(c, obj.bits, SECOND | 0xff)?;
            objects::store(c, obj.bits, key, enc_i32(3))?;
            let after = pair(c, obj.bits, SECOND | 0xff)?;
            assert_ne!(before, after);
            assert_eq!(
                ((before.0 ^ after.0) | (before.1 ^ after.1)) & !(0xff << 16),
                0
            );
            let handle = c.vm.aot_typed_new(2, &[crate::engine::num(4.)])?;
            let view = c.bindings.wrap(c.vm, handle)?;
            let storage = pair(c, view, 0xff)?;
            let before = pair(c, view, SECOND | 0xff)?;
            c.vm.buffer_write(handle, 2, 17.);
            let after = pair(c, view, SECOND | 0xff)?;
            assert_ne!(before, after);
            assert_eq!(storage, pair(c, view, 0xff)?);
            assert_eq!(
                ((before.0 ^ after.0) | (before.1 ^ after.1)) & !(0xff << 24),
                0
            );
            assert_eq!(digest(c, 0, COUNTS | 0xff)?, 0);
            digest(c, 0, STORE | 5)?;
            assert_eq!(digest(c, 0, COUNTS | 0xff)?, 0x9e << 40);
            assert_eq!(digest(c, 0, COUNTS | 0x1f)?, 0);
            assert_eq!(pair(c, TRUE, 0xff)?, (0, 0));
            Ok(())
        })
        .unwrap();
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn invalid_proofs_and_results_fail_the_current_frame_only() {
    fixture("(){return 1}", |m, f| {
        // SAFETY: the owner stays pinned and every report runs in a separate active frame.
        unsafe { m.context() };
        callbacks::with_frame(&mut m.vm, |c| {
            unsafe {
                assert!(check(c, |p| host_result(p, TRUE, f.bits, 8)).is_err());
                assert!(check(c, |p| check_integer(p, enc_f64(-0.), 8)).is_err());
                assert!(check(c, |p| false_proof(p, TRUE, 1, 0, 0x80)).is_err());
                assert!(check(c, |p| stale_load(p, 1, 0)).is_err());
                assert!(check(c, |p| effects::false_effects(p, 1, 0, 2, 0, 1)).is_err());
                check(c, |p| check_integer(p, enc_f64(4294967296.), 1 << 31))?;
            }
            Ok(())
        })
        .unwrap();
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn stale_cache_validates_values_and_inherited_methods_without_running_getters() {
    fixture("(){return {get x(){throw 42;}}}", |m, f| {
        let obj = m.object(&[("x", Value::number(1.))]).unwrap();
        let a = m.array(&[]).unwrap();
        // SAFETY: the entry only allocates an object. The property checks must never run its getter.
        let accessor = unsafe { m.call(f, &[]) }.unwrap();
        unsafe { m.context() };
        callbacks::with_frame(&mut m.vm, |c| {
            let key = c.layout.intern(&c.image, "x")?;
            let child = c.new_object(obj.bits)?;
            let query = |c: &mut Calls<'_>, value, answer, stub: u32| {
                check(c, |p| unsafe {
                    answers::stale_answer(p, value, answer, key, stub << 8)
                })
            };
            query(c, child, enc_i32(1), 2)?;
            query(c, child, TRUE, 5)?;
            query(c, child, FALSE, 6)?;
            query(c, accessor.bits, TRUE, 5)?;
            assert!(query(c, child, enc_i32(2), 2).is_err());
            assert!(query(c, child, FALSE, 4).is_err());
            let form = BOXED_METHODS
                .iter()
                .position(|&id| id == js::ARRAY_PROTO_PUSH)
                .unwrap() as u32;
            let push = c.bindings.intrinsics[&js::ARRAY_PROTO_PUSH].bits;
            check(c, |p| unsafe {
                answers::stale_member(p, a.bits, push, form)
            })?;
            assert!(check(c, |p| unsafe {
                answers::stale_member(p, a.bits, UNDEF, form)
            })
            .is_err());
            check(c, |p| unsafe { answers::stale_member(p, a.bits, 0, form) })?;
            let key = c.layout.intern(&c.image, "push")?;
            objects::store(c, a.bits, key, UNDEF)?;
            assert!(check(c, |p| unsafe { answers::stale_member(p, a.bits, 0, form) }).is_err());
            Ok(())
        })
        .unwrap();
    });
}
