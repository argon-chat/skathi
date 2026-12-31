use super::super::lifetime;
use super::*;
use crate::engine::{Image, N, T};
use std::cell::Cell;

unsafe extern "C" fn release(_: G, ctx: G) {
    // SAFETY: the counter is owned by the test and outlives the VM.
    let count = unsafe { &*ctx.cast::<Cell<usize>>() };
    count.set(count.get() + 1);
}

fn with_lease(run: impl FnOnce(&mut Vm, V, &Cell<usize>)) {
    let mut memory = [0u32; 4];
    let releases = Cell::new(0);
    let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
    let mut ab = 0;
    // SAFETY: both the aligned storage and release counter remain valid until shutdown.
    let status = unsafe {
        rjs_arraybuffer_lease(
            m.red_ctx(),
            memory.as_mut_ptr().cast(),
            size_of_val(&memory) as u64,
            release,
            (&raw const releases).cast_mut().cast(),
            &mut ab,
        )
    };
    assert_eq!(status, OK);
    run(&mut m, dec(ab), &releases);
    drop(m);
    assert_eq!(releases.get(), 1);
}

#[test]
fn rejected_lease_leaves_the_callback_context_with_the_caller() {
    let mut memory = 0u8;
    let releases = Cell::new(0usize);
    let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
    m.heap.resize_with(1_000_000, || None);
    let mut ab = 0;
    // SAFETY: the byte and counter remain live even if the engine accepts ownership.
    let status = unsafe {
        rjs_arraybuffer_lease(
            m.red_ctx(),
            (&raw mut memory).cast(),
            1,
            release,
            (&raw const releases).cast_mut().cast(),
            &mut ab,
        )
    };
    assert_eq!(status, BAD_ARG);
    assert_eq!(ab, 0);
    assert_eq!(releases.get(), 0);
    // SAFETY: the failed lease left both pointers available for the no-copy API.
    let buffer = unsafe {
        JSObjectMakeArrayBufferWithBytesNoCopy(
            m.red_ctx(),
            (&raw mut memory).cast(),
            1,
            Some(release),
            (&raw const releases).cast_mut().cast(),
            null_mut(),
        )
    };
    assert!(buffer.is_null());
    assert_eq!(releases.get(), 1);
    drop(m);
    assert_eq!(releases.get(), 1);
}

#[test]
fn revocation_waits_for_every_hold_then_detaches_all_aliases_once() {
    with_lease(|m, ab, releases| {
        let words = m.aot_typed_new(7, &[ab, num(4.)]).unwrap();
        let data = m.aot_typed_new(DATA_VIEW, &[ab, num(2.)]).unwrap();
        let g = m.red_ctx();
        // SAFETY: both guards borrow live views on the VM thread until explicitly dropped.
        unsafe {
            let first = redjs::webapi::util::Held::new(g, enc(words));
            let second = redjs::webapi::util::hold_bytes(g, enc(data)).unwrap();
            assert!(first.is_held() && second.held.is_held());
            m.scoped_roots(&[words, data], |m| m.collect(true));
            assert_eq!(rjs_arraybuffer_revoke(g, enc(ab)), BAD_ARG);
            drop(first);
            assert_eq!(rjs_arraybuffer_revoke(g, enc(ab)), BAD_ARG);
            m.buffer_write(words, 0, 42.);
            assert_eq!(second.byte_length, 14);
            assert_eq!(second.data.add(2).read(), 42);
            drop(second);
            assert_eq!(rjs_arraybuffer_detach(g, enc(ab)), BAD_ARG);
            assert_eq!(releases.get(), 0);
            assert_eq!(rjs_arraybuffer_revoke(g, enc(ab)), OK);
            assert_eq!(releases.get(), 1);
            assert_eq!(m.typed_len(words), Some(0));
            assert!(m.aot_view_bytes(data).is_none());
            assert_eq!(rjs_arraybuffer_revoke(g, enc(ab)), OK);
        }
        m.collect(true);
    });
}

#[test]
fn native_holds_outlive_lease_slots_without_pinning_their_replacements() {
    with_lease(|m, ab, releases| {
        let view = m.aot_typed_new(2, &[ab]).unwrap();
        let alias = m.aot_typed_new(DATA_VIEW, &[ab]).unwrap();
        let g = m.red_ctx();
        // SAFETY: the guards own the bytes and the weak handle lives until JSWeakRelease.
        unsafe {
            let weak = lifetime::JSWeakCreate(g, enc(ab) as G);
            let first = redjs::webapi::util::Held::new(g, enc(view));
            let last = redjs::webapi::util::hold_bytes(g, enc(alias)).unwrap();
            assert!(first.is_held() && last.held.is_held());
            m.pin_aot_typed(view).unwrap().unwrap();
            m.buffer_write(view, 0, 93.);
            m.scoped_roots(&[alias], |m| m.collect(true));
            assert_eq!(lifetime::JSWeakGetObject(weak), enc(ab) as G);
            assert!(m.typed_len(view).is_none());
            m.collect(true);
            assert!(lifetime::JSWeakGetObject(weak).is_null());
            assert!(!m.is_buffer(ab));
            drop(first);
            assert_eq!(releases.get(), 0);
            let reused = (0..m.free.len())
                .map(|_| m.aot_array_buffer(1, None).unwrap())
                .find(|&v| v == ab)
                .unwrap();
            assert_eq!(last.data.read(), 93);
            drop(last);
            assert_eq!(releases.get(), 1);
            assert!(lifetime::JSWeakGetObject(weak).is_null());
            lifetime::JSWeakRelease(g, weak);
            assert_eq!(m.aot_view_bytes(reused), Some([0].as_slice()));
            m.collect(true);
            assert!(!m.is_buffer(reused));
        }
    });
}

#[test]
fn shutdown_releases_a_live_lease_with_multiple_image_pins_once() {
    with_lease(|m, ab, releases| {
        let view = m.aot_typed_new(2, &[ab]).unwrap();
        let data = m.aot_typed_new(DATA_VIEW, &[ab]).unwrap();
        for owner in [ab, view, data] {
            m.pin_aot_typed(owner).unwrap().unwrap();
        }
        m.scoped_roots(&[view, data], |m| m.collect(true));
        assert_eq!(releases.get(), 0);
    });
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn gpu_mapping_survives_pending_work_and_aliases_detach_on_device_loss() {
    fn call(m: &mut Vm, receiver: V, method: &str, args: &[V]) -> V {
        let f = m.get(receiver, method);
        let result = m.call(f, receiver, args);
        assert!(!m.failed(), "{method} threw {:?}", m.err);
        result
    }

    fn resolve(m: &mut Vm, promise: V) -> V {
        m.scoped_roots(&[promise], |m| m.settle_web());
        m.promise_state(promise)
            .expect("pending WebGPU promise")
            .unwrap_or_else(|e| panic!("WebGPU promise rejected: {}", m.text(e)))
    }

    let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
    let navigator = m.get(m.global, "navigator");
    let gpu = m.get(navigator, "gpu");
    let requested = call(&mut m, gpu, "requestAdapter", &[]);
    let adapter = resolve(&mut m, requested);
    assert_ne!(adapter, N, "no WebGPU adapter");
    let requested = call(&mut m, adapter, "requestDevice", &[]);
    let device = resolve(&mut m, requested);
    m.scoped_roots(&[device], |m| {
        let descriptor = m.object(None);
        m.set(descriptor, "size", num(16.));
        m.set(descriptor, "usage", num(6.)); // MAP_WRITE | COPY_SRC
        m.set(descriptor, "mappedAtCreation", T);
        let buffer = call(m, device, "createBuffer", &[descriptor]);
        let baseline = m.bridge.buffers.byte_usage();
        let initial = call(m, buffer, "getMappedRange", &[]);
        let words = m.aot_typed_new(7, &[initial]).unwrap();
        assert_eq!(m.bridge.buffers.byte_usage(), baseline + 16);
        m.buffer_write(words, 1, 42.);
        call(m, buffer, "unmap", &[]);
        assert_eq!(m.bridge.buffers.byte_usage(), baseline);
        assert_eq!(m.typed_len(words), Some(0));
        let mapping = call(m, buffer, "mapAsync", &[num(2.)]);
        m.scoped_roots(&[mapping], |m| {
            m.finish().unwrap();
            m.collect(true);
            assert!(m.bridge.classes.contains(buffer));
        });
        m.scoped_roots(&[buffer], |m| assert_eq!(resolve(m, mapping), U));
        let range = call(m, buffer, "getMappedRange", &[]);
        let alias = m.aot_typed_new(7, &[range, num(4.)]).unwrap();
        let data = m.aot_typed_new(DATA_VIEW, &[range]).unwrap();
        m.scoped_roots(&[alias, data], |m| {
            m.collect(false);
            assert_eq!(m.bridge.buffers.byte_usage(), baseline + 16);
            m.collect(true);
            assert_eq!(m.bridge.buffers.byte_usage(), baseline + 16);
            assert!(m.bridge.classes.contains(buffer));
            assert_eq!(m.get(alias, "0"), num(42.));
            call(m, device, "destroy", &[]);
            assert_eq!(m.bridge.buffers.byte_usage(), baseline);
            assert_eq!(m.typed_len(alias), Some(0));
            assert!(m.aot_view_bytes(data).is_none());
            assert!(m.aot_buffer_length(range).is_err());
        });
        m.finish().unwrap();
        m.collect(true);
        assert!(!m.bridge.classes.contains(buffer));
        assert!(!m.is_buffer(range));
    });
}
