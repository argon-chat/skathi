use super::{Calls, Header, NativeCell, UNDEF};
use crate::aot::abi::{class, js, ty};
use crate::aot::cell::Finalizer;
use crate::engine::V;
use redjs::webapi::util::{enc_bool, is_cell};

const REGISTRY: u32 = js::FINALIZATION_REGISTRY;
const WEAK_REF: u32 = js::WEAK_REF;
const REGISTER: u32 = js::FINALIZATION_REGISTRY_PROTO_REGISTER;
const UNREGISTER: u32 = js::FINALIZATION_REGISTRY_PROTO_UNREGISTER;
const DEREF: u32 = js::WEAK_REF_PROTO_DEREF;

fn handle(c: &Calls<'_>, bits: u64) -> Result<V, String> {
    c.vm.native_cells
        .handle(bits)
        .ok_or_else(|| "Expected a live AOT cell.".into())
}

fn weak_target(c: &Calls<'_>, bits: u64) -> Result<V, String> {
    let valid = match c.vm.native_cell(bits) {
        None | Some(NativeCell::String(_) | NativeCell::ClassToken(_) | NativeCell::BigInt(_)) => {
            false
        }
        Some(NativeCell::Object(o)) => Header::kind(o[0]) >= ty::OBJECT,
        Some(NativeCell::Symbol(o)) => o[8] & (1 << 33) == 0,
        Some(_) => true,
    };
    if !valid {
        return Err("A weak reference requires an object or an unregistered symbol.".into());
    }
    handle(c, bits)
}

fn object(c: &mut Calls<'_>, prototype: u32) -> Result<u64, String> {
    let class = if prototype == js::WEAK_REF_PROTOTYPE {
        class::WEAK_REF
    } else {
        class::FINALIZATION_REGISTRY
    };
    let words = c.layout.object(Some(class), vec![], &[])?;
    let bits = c.vm.alloc_native(NativeCell::Object(words))?.bits;
    c.vm.native_cells
        .prototypes
        .insert(bits, c.bindings.intrinsics[&prototype].bits);
    Ok(bits)
}

struct FinalizerClass;
#[skathi_macros::aot_class(WeakRef, FinalizationRegistry)]
impl FinalizerClass {
    #[constructor]
    #[dispatch]
    fn call(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let first = args.first().copied().unwrap_or(UNDEF);
        match id {
            WEAK_REF => {
                let target = weak_target(c, first)?;
                let bits = object(c, js::WEAK_REF_PROTOTYPE)?;
                c.vm.native_cells.weak_refs.insert(bits);
                let owner = handle(c, bits)?;
                c.vm.set_weak_target(owner, target);
                Ok(bits)
            }
            DEREF => {
                if !c.vm.native_cells.weak_refs.contains(&receiver) {
                    return Err("WeakRef.deref requires a WeakRef receiver.".into());
                }
                let owner = handle(c, receiver)?;
                match c.vm.weak_target(owner) {
                    Some(target) => c.bindings.wrap(c.vm, target),
                    None => Ok(UNDEF),
                }
            }
            REGISTRY => {
                if !c.callable(first) {
                    return Err("FinalizationRegistry requires a callable cleanup function.".into());
                }
                let callback = if matches!(c.vm.native_cell(first), Some(NativeCell::Method(..))) {
                    c.bind_method(first, &[])?
                } else {
                    first
                };
                let callback = handle(c, callback)?;
                let bits = object(c, js::FINALIZATION_REGISTRY_PROTOTYPE)?;
                c.vm.native_cells
                    .finalizers
                    .insert(bits, Finalizer::new(callback));
                Ok(bits)
            }
            REGISTER | UNREGISTER => {
                let target = weak_target(c, first)?;
                let invalid = "Expected a FinalizationRegistry receiver.";
                if id == UNREGISTER {
                    let registry =
                        c.vm.native_cells
                            .finalizers
                            .get_mut(&receiver)
                            .ok_or(invalid)?;
                    return Ok(enc_bool(registry.unregister(target)));
                }
                let held = args.get(1).copied().unwrap_or(UNDEF);
                if first == held {
                    return Err("FinalizationRegistry holdings must differ from the target.".into());
                }
                let token = match args.get(2).copied().unwrap_or(UNDEF) {
                    UNDEF => None,
                    token => Some(weak_target(c, token)?),
                };
                // Preserve cell identity, including strings containing unpaired UTF-16 surrogates.
                let held = if is_cell(held) {
                    handle(c, held)?
                } else {
                    c.vm.host_value(held)?
                };
                let registry =
                    c.vm.native_cells
                        .finalizers
                        .get_mut(&receiver)
                        .ok_or(invalid)?;
                let growth = registry.register(target, held, token);
                c.vm.native_charge(growth);
                c.vm.native_store(receiver);
                Ok(UNDEF)
            }
            _ => Err("Unsupported AOT weak-reference method.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image, Value,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn weak_targets_clear_before_cleanup_and_tokens_cancel_pending_entries() {
        let bytes = compile(
            r#"
            const registry = new FinalizationRegistry<unknown>(held => { globalThis.cleaned = held; });
            globalThis.watch = (target: object, held: unknown, token: object) => {
                registry.register(target, held, token);
                return new WeakRef(target);
            };
            globalThis.peek = (ref: WeakRef<object>) => ref.deref();
            globalThis.cancel = (token: object) => registry.unregister(token);
        "#,
        );
        let image = Image::parse(&bytes).unwrap();
        let mut m = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the boxed owner remains pinned until all synchronous cleanup jobs finish.
        unsafe {
            let g = m.context();
            m.evaluate(1).unwrap();
            let watch = m.global("watch").unwrap();
            let peek = m.global("peek").unwrap();
            let cancel = m.global("cancel").unwrap();
            m.collect(true);

            let token = m.object(&[]).unwrap();
            for value in [1., 2.] {
                let dead = m.object(&[]).unwrap();
                m.call(&watch, &[dead, Value::number(value), token.clone()])
                    .unwrap();
            }
            m.collect(true);
            assert_eq!(
                m.call(&cancel, std::slice::from_ref(&token))
                    .unwrap()
                    .as_bool(),
                Some(true)
            );
            assert_eq!(m.call(&cancel, &[token]).unwrap().as_bool(), Some(false));
            redjs::web::checkpoint(g);
            assert!(m.global("cleaned").is_none());

            let target = m.object(&[]).unwrap();
            let held = m.object(&[]).unwrap();
            let held_bits = held.bits;
            let weak = m
                .call(&watch, &[target.clone(), held, target.clone()])
                .unwrap();
            assert_eq!(
                m.call(&peek, std::slice::from_ref(&weak)).unwrap().bits,
                target.bits
            );
            drop(target);
            m.collect(false);
            m.collect(true);
            assert!(m.call(&peek, &[weak]).unwrap().is_undefined());
            assert!(m.global("cleaned").is_none());
            assert!(m.vm.native_cell(held_bits).is_some());
            redjs::web::checkpoint(g);
            assert_eq!(m.global("cleaned").unwrap().bits, held_bits);
        }
    }
}
