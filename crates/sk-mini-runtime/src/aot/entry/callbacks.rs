use super::{Calls, Instance, NativeCell, Vm};
use crate::aot::abi::js;
use crate::engine::V;

pub(super) fn with_host_frame<T>(
    vm: &mut Vm,
    f: impl FnOnce(&mut Calls<'_>) -> Result<T, String>,
) -> Result<T, String> {
    with_frame(vm, |c| {
        let result = f(c);
        if result.is_err()
            && let Ok(bits) = super::errors::take_exception(c)
        {
            let reason = c.vm.host_value(bits)?;
            c.vm.raise(reason);
        }
        result
    })
}

pub(crate) fn throw_host(vm: &mut Vm, reason: V) -> Result<(), String> {
    with_frame(vm, |c| {
        let bits = c.bindings.wrap(c.vm, reason)?;
        super::errors::throw(c, bits);
        Ok(())
    })
}

pub(crate) fn image_error(vm: &mut Vm, name: &str, message: &str) -> Result<V, String> {
    with_frame(vm, |c| {
        let id = c
            .bindings
            .constructors
            .values()
            .find(|r| {
                r.spec.name == name && (r.spec.id == js::ERROR || r.spec.parent == Some(js::ERROR))
            })
            .ok_or("Unknown native error class.")?
            .spec
            .id;
        let bits = super::errors::make(c, id, message)?;
        c.vm.host_value(bits)
    })
}

pub(crate) fn json_unbox(vm: &mut Vm, bits: u64) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let value = super::json::unbox(c, bits)?;
        c.vm.host_value(value)
    })
}

pub(crate) fn coerce_string(vm: &mut Vm, bits: u64) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let text = super::strings::text(c, bits)?;
        c.vm.host_value(text)
    })
}

pub(crate) fn coerce_bigint_word(vm: &mut Vm, value: V) -> Result<u64, String> {
    if vm.native_cells.active.is_null() && vm.native_cells.owner.is_null() {
        let value = vm.number_primitive(value)?;
        let bits = vm
            .host_primitive(value)?
            .ok_or("Expected a BigInt value.")?;
        return super::bigint::primitive_word(vm, bits);
    }
    with_host_frame(vm, |c| {
        let bits = c.bindings.wrap(c.vm, value)?;
        super::bigint::to_u64(c, bits)
    })
}

pub(crate) fn proxy_key_list(vm: &mut Vm, array: u64) -> Result<Vec<String>, String> {
    with_host_frame(vm, |c| {
        let len = super::arrays::access::length(c, array)?;
        (0..len)
            .map(|i| {
                let bits = super::arrays::access::element(c, array, i, false)?;
                let key = c.vm.host_value(bits)?;
                Ok(c.vm.text(key))
            })
            .collect()
    })
}

pub(crate) fn dispatch(vm: &mut Vm, callee: u64, this: V, args: &[V]) -> Result<V, String> {
    with_host_frame(vm, |c| c.redjs_call(callee, this, args))
}

pub(crate) fn construct(vm: &mut Vm, callee: u64, args: &[V]) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let args = args
            .iter()
            .map(|&v| c.bindings.wrap(c.vm, v))
            .collect::<Result<Vec<_>, _>>()?;
        let bits = super::classes::construct(c, callee, callee, &args)?;
        // A subclass can put its prototype on the wrapper of a native base object.
        c.vm.native_cells
            .handle(bits)
            .ok_or_else(|| "Missing AOT instance handle.".into())
    })
}

pub(crate) fn reflect_construct(vm: &mut Vm, args: &[V]) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let mut values = Vec::with_capacity(args.len().min(3));
        for (i, &v) in args.iter().take(3).enumerate() {
            if i != 1
                && let Some(name) = c.vm.native_name(v)
                && let Some(class) = c
                    .bindings
                    .constructors
                    .values()
                    .find(|r| r.spec.name == name)
            {
                values.push(c.bindings.intrinsics[&class.spec.id].bits);
            } else {
                values.push(c.bindings.wrap(c.vm, v)?);
            }
        }
        let bits = super::proxy::reflect_construct(c, &values)?;
        c.vm.host_value(bits)
    })
}

pub(crate) fn wrapper_method(vm: &mut Vm, receiver: V, name: &str) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let base = c.bindings.wrap(c.vm, receiver)?;
        let key = property_key(c, name)?;
        let bits = super::objects::get(c, base, key)?.unwrap_or(super::UNDEF);
        c.vm.host_value(bits)
    })
}

pub(crate) fn plain_object(vm: &mut Vm, receiver: u64) -> bool {
    use crate::aot::abi::ty;
    if !matches!(vm.native_cell(receiver), Some(NativeCell::Object(words))
        if matches!(super::Header::kind(words[0]), ty::FINAL_OBJECT | ty::COMPILED_OBJECT))
    {
        return false;
    }
    with_frame(vm, |c| {
        let parent = super::objects::parent(c, receiver);
        Ok(parent == redjs::webapi::util::NULL
            || parent == c.bindings.intrinsics[&super::intrinsics::OBJECT_PROTOTYPE].bits)
    })
    .unwrap_or(false)
}

fn symbol(c: &Calls<'_>, name: &str) -> Option<u64> {
    let id = match name {
        "\0s0" => js::SYMBOL_ITERATOR,
        "\0s1" => js::SYMBOL_TO_STRING_TAG,
        "\0s2" => js::SYMBOL_ASYNC_ITERATOR,
        "\0s3" => js::SYMBOL_HAS_INSTANCE,
        crate::engine::SYMBOL_TO_PRIMITIVE => js::SYMBOL_TO_PRIMITIVE,
        _ => return None,
    };
    Some(c.bindings.intrinsics[&id].bits)
}

fn property_key(c: &mut Calls<'_>, name: &str) -> Result<u32, String> {
    if let Some(bits) = symbol(c, name) {
        super::descriptors::property_key(c, bits)
    } else {
        c.layout.intern(&c.image, name)
    }
}

pub(crate) fn has_property(
    vm: &mut Vm,
    receiver: u64,
    name: &str,
    own: bool,
) -> Result<bool, String> {
    with_host_frame(vm, |c| {
        let key = property_key(c, name)?;
        if own {
            Ok(super::descriptors::own(c, receiver, key)?.is_some())
        } else {
            super::objects::has(c, receiver, key)
        }
    })
}

pub(crate) fn own_keys(vm: &mut Vm, receiver: u64) -> Result<Vec<String>, String> {
    with_host_frame(vm, |c| {
        Ok(super::enumeration::properties(c, receiver, false, false)?
            .into_iter()
            .map(|p| p.name)
            .collect())
    })
}

pub(crate) fn own_data(vm: &mut Vm, receiver: u64, name: &str) -> Result<Option<V>, String> {
    with_frame(vm, |c| {
        if super::proxy::of(c, receiver).is_some() {
            return Ok(None);
        }
        let key = property_key(c, name)?;
        super::descriptors::own(c, receiver, key)?
            .filter(|d| d.pair.is_none())
            .map(|d| c.vm.host_value(d.value))
            .transpose()
    })
}

/// A revoked proxy is still a proxy, but no longer exposes its target.
pub(crate) fn proxy_target(vm: &mut Vm, receiver: u64) -> Option<V> {
    if !matches!(vm.native_cell(receiver), Some(NativeCell::Object(o))
        if super::Header::kind(o[0]) == crate::aot::abi::ty::PROXY_OBJECT)
    {
        return None;
    }
    let target = with_frame(vm, |c| {
        let target = super::proxy::of(c, receiver)
            .map(|proxy| proxy.target)
            .filter(|&target| target != redjs::webapi::util::NULL)
            .unwrap_or(super::UNDEF);
        c.vm.host_value(target)
    });
    Some(target.unwrap_or(crate::engine::U))
}

pub(crate) fn registered_symbol(vm: &mut Vm, name: V) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let name = c.bindings.wrap(c.vm, name)?;
        let bits = c.symbol_call(js::SYMBOL_FOR, super::UNDEF, name)?;
        c.vm.host_value(bits)
    })
}

pub(crate) fn read_symbol(vm: &mut Vm, receiver: V, key: u64) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let base = c.bindings.wrap(c.vm, receiver)?;
        let bits = super::keyed::read(c, base, key)?;
        c.vm.host_value(bits)
    })
}

pub(crate) fn read_global(vm: &mut Vm, name: &str) -> Result<V, String> {
    if vm.native_cells.active.is_null() && vm.native_cells.owner.is_null() {
        return Ok(crate::engine::U);
    }
    with_host_frame(vm, |c| {
        let Some(key) = c.layout.lookup(&c.image, name) else {
            return Ok(crate::engine::U);
        };
        // A full lookup can reenter the host through a lazy global.
        let bits = super::objects::lookup::get_own(c, c.globals.object.bits, key)?;
        c.vm.host_value(bits)
    })
}

pub(crate) fn read_property(vm: &mut Vm, receiver: u64, name: &str) -> Result<V, String> {
    with_host_frame(vm, |c| {
        let bits = if super::keyed::read_length(c, receiver).is_some() {
            let key = match symbol(c, name) {
                Some(bits) => bits,
                None => c.vm.alloc_image_cell(NativeCell::string(name))?,
            };
            super::keyed::read(c, receiver, key)?
        } else {
            let key = property_key(c, name)?;
            super::objects::get(c, receiver, key)?.unwrap_or(super::UNDEF)
        };
        c.vm.host_value(bits)
    })
}

pub(crate) fn write_property(
    vm: &mut Vm,
    receiver: u64,
    name: &str,
    value: V,
) -> Result<(), String> {
    with_host_frame(vm, |c| {
        let key = property_key(c, name)?;
        let value = c.bindings.wrap(c.vm, value)?;
        super::objects::put(c, receiver, key, value)?;
        c.vm.native_store(receiver);
        Ok(())
    })
}

pub(crate) fn define_property(
    vm: &mut Vm,
    receiver: u64,
    name: &str,
    value: V,
    attributes: u32,
    pair: Option<[V; 2]>,
) -> Result<(), String> {
    with_host_frame(vm, |c| {
        let key = property_key(c, name)?;
        let value = c.bindings.wrap(c.vm, value)?;
        let pair = match pair {
            Some([get, set]) => Some([c.bindings.wrap(c.vm, get)?, c.bindings.wrap(c.vm, set)?]),
            None => None,
        };
        super::descriptors::define_native(c, receiver, key, value, !(attributes as u8), pair)?;
        c.vm.native_store(receiver);
        Ok(())
    })
}

pub(crate) fn delete_property(vm: &mut Vm, receiver: u64, name: &str) -> Result<bool, String> {
    with_host_frame(vm, |c| {
        let key = property_key(c, name)?;
        super::objects::delete(c, receiver, key, false)
    })
}

pub(super) fn with_frame<T>(
    vm: &mut Vm,
    f: impl FnOnce(&mut Calls<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let active = vm.native_cells.active.cast::<Calls<'_>>();
    if !active.is_null() {
        // SAFETY: invoke_callback publishes this frame only for the synchronous call.
        // Reborrow the suspended frame's other fields, using the VM from redjs.
        unsafe {
            let mut nested = Calls {
                vm,
                module: &mut *(*active).module,
                image: (*active).image,
                bindings: (*active).bindings,
                globals: &mut *(*active).globals,
                layout: &mut *(*active).layout,
                constants: &mut *(*active).constants,
                depth: (*active).depth,
                failed: 0,
                error: None,
            };
            return f(&mut nested);
        }
    }

    let owner = vm.native_cells.owner.cast::<Instance<'_>>();
    if owner.is_null() {
        return Err("The AOT callback has no live host context.".into());
    }
    // SAFETY: Instance::context pins the owner on this thread. No image frame is
    // running. Only the disjoint non-VM fields are accessed through the owner.
    unsafe {
        let layout = &mut (*owner).layout;
        let bindings = &(*owner).bindings;
        let image = (*owner).image;
        layout.prepare(&image, vm.code.0, (*owner).table.as_ptr(), &bindings.cells);
        let mut frame = Calls {
            vm,
            module: &mut (*owner).module,
            layout,
            image,
            bindings,
            globals: &mut (*owner).globals,
            constants: &mut (*owner).constants,
            depth: 0,
            failed: 0,
            error: None,
        };
        let result = f(&mut frame);
        (*owner).module.refresh(vm, layout)?;
        result
    }
}

impl Calls<'_> {
    fn redjs_call(&mut self, callee: u64, this: V, args: &[V]) -> Result<V, String> {
        let receiver = self.bindings.wrap(self.vm, this)?;
        let args = args
            .iter()
            .map(|&v| self.bindings.wrap(self.vm, v))
            .collect::<Result<Vec<_>, _>>()?;
        let bits = self.host_call(callee, receiver, &args)?;
        super::promises::input(self, bits)
    }
}

#[cfg(test)]
mod tests {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };
    use redjs::webapi::events;

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn inspector_reads_data_without_running_proxy_traps_or_getters() {
        let bytes = compile(
            r#"
            globalThis.reads = 0;
            const row = { n: 7, get problem() { ++globalThis.reads; return 8; } };
            const list = [row];
            globalThis.probe = new Proxy(list, { get() { ++globalThis.reads; return 9; } });
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the owner stays boxed through the synchronous module and inspector reads.
        unsafe {
            m.context();
            m.evaluate(1).unwrap();
        }
        let probe = m.global("probe").unwrap();
        let list = super::proxy_target(&mut m.vm, probe.bits).unwrap();
        let data = |vm: &mut crate::Vm, value, name: &str| {
            let bits = vm.host_primitive(value).unwrap().unwrap();
            super::own_data(vm, bits, name).unwrap()
        };
        assert_eq!(
            data(&mut m.vm, list, "length"),
            Some(crate::engine::num(1.))
        );
        let row = data(&mut m.vm, list, "0").unwrap();
        assert_eq!(data(&mut m.vm, row, "n"), Some(crate::engine::num(7.)));
        assert_eq!(data(&mut m.vm, row, "problem"), None);
        assert_eq!(m.global("reads").unwrap().as_number(), Some(0.));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn host_property_names_keep_symbols_indices_and_accessors_distinct() {
        use crate::engine::num;
        let bytes = compile(
            r#"
            const row = { n: 1, get x() { return this.n }, set x(v) { this.n = v },
                          [Symbol.iterator]: 4, "é": 5, "Ã©": 6 };
            globalThis.row = row;
            globalThis.items = [8, 9];
            "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the owner stays pinned throughout the calls into its image.
        unsafe {
            m.context();
            m.evaluate(1).unwrap();
        }
        let row = m.global("row").unwrap().bits;
        let items = m.global("items").unwrap().bits;
        super::write_property(&mut m.vm, row, "x", num(3.)).unwrap();
        super::write_property(&mut m.vm, items, "1", num(10.)).unwrap();
        m.collect(true);
        for (base, name, expected) in [
            (row, "x", 3.),
            (row, "n", 3.),
            (row, "\0s0", 4.),
            (row, "é", 5.),
            (row, "Ã©", 6.),
            (items, "1", 10.),
            (items, "length", 2.),
        ] {
            assert_eq!(
                super::read_property(&mut m.vm, base, name),
                Ok(num(expected)),
                "{name}"
            );
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_host_keeps_the_image_object_live_and_observes_writes() {
        let bytes = compile(
            r#"
            const item = {label: "before", get current() {return this.label}};
            globalThis.item = item;
            globalThis.readLabel = () => item.label;
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the owner stays pinned and the getter only reads a boxed field.
        unsafe {
            m.context();
            m.evaluate(1).unwrap();
        }
        let item = m.global("item").unwrap();
        let handle = m.vm.host_value(item.bits).unwrap();
        let label =
            m.vm.host_property(Some(handle), "current")
                .unwrap()
                .unwrap();
        assert_eq!(m.vm.host_value(item.bits).unwrap(), handle);
        let before = m.vm.host_primitive(label).unwrap().unwrap();
        let before = m.vm.native_cells.root(before).unwrap();
        assert_eq!(m.text(&before).unwrap(), "before");
        let updated = m.string("after").unwrap();
        m.vm.host_set(handle, "label", updated.bits).unwrap();
        drop(updated);
        m.collect(true);
        let read = m.global("readLabel").unwrap();
        // SAFETY: this is the synchronous, argument-free getter from the module above.
        let result = unsafe { m.call(&read, &[]) }.unwrap();
        assert_eq!(m.text(&result).unwrap(), "after");
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn host_can_bind_an_argument_to_a_native_callback() {
        use redjs::webapi::util as u;
        use std::ffi::c_void;

        #[redjs::host_fn]
        unsafe fn first(_: *mut c_void, frame: *mut c_void) -> u64 {
            // SAFETY: the host passes a live callback frame with two arguments.
            unsafe { u::cf_arg(frame, 0) }
        }

        let bytes = compile("globalThis.ready = true;");
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the instance owns the context and all functions through the synchronous calls.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            let callback = u::make_fn(g, "", 2, first);
            let bind = u::get(g, callback, "bind");
            let bound = u::call(g, bind, callback, &[u::UNDEF, u::enc_i32(42)]).unwrap();
            let result = u::call(g, bound, u::UNDEF, &[u::enc_i32(7)]).unwrap();
            assert_eq!(u::dec_f64(result), Some(42.));
        }
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_promise_uses_host_microtask_queue() {
        let bytes = compile(
            r#"
            const promise = Promise.resolve(41);
            promise.then(value => { globalThis.answer = value + 1; });
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the owner stays boxed, and the reaction has a single numeric argument.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            assert!(m.global("answer").is_none());
            m.collect(true);
            redjs::web::checkpoint(g);
        }
        m.after_wave();
        assert_eq!(m.global("answer").unwrap().as_number(), Some(42.));
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn event_reenters_image_after_gc() {
        let source = r#"
          declare const __SK_AOT_HOST__: typeof globalThis;
          const doc = __SK_AOT_HOST__.document;
          doc.addEventListener("custom", (event) => {
              globalThis.seen = event.type;
          });
        "#;
        let bytes = compile(source);
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        m.import_global("document").unwrap();
        // SAFETY: the owner stays boxed, and the listener only reads a native event.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            for full in [true, false, true] {
                m.collect(full);
                let doc = redjs::api::Context::from_raw(g)
                    .global_get("document")
                    .unwrap();
                let event = events::new_trusted_event(g, "custom");
                assert!(events::dispatch(g, doc.0, event));
                let seen = m.global("seen").unwrap();
                assert_eq!(m.text(&seen).unwrap(), "custom");
            }
        }
    }
}
