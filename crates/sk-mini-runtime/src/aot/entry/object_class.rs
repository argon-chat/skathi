use super::{
    boxed, classes, collections, descriptors,
    enumeration::{self, Form},
    instanceof, keyed, numbers, objects, proxy, Calls, NativeCell, UNDEF,
};
use crate::aot::abi::js;
use redjs::webapi::util::{enc_bool, enc_i32, FALSE, NULL, TRUE};

fn first(args: &[u64]) -> u64 {
    args.first().copied().unwrap_or(UNDEF)
}

struct Object;
#[skathi_macros::aot_class(Object)]
impl Object {
    #[constructor]
    #[call]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let value = first(args);
        if matches!(value, NULL | UNDEF) {
            c.new_object(c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits)
        } else {
            boxed::object(c, value)
        }
    }

    #[method]
    fn is_prototype_of(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        Ok(enc_bool(instanceof::inherits(c, first(args), receiver)))
    }

    #[static_method]
    fn has_own(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        keyed::has(c, first(args), args.get(1).copied().unwrap_or(UNDEF), true).map(enc_bool)
    }

    #[method]
    fn has_own_property(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        keyed::has(c, receiver, first(args), true).map(enc_bool)
    }

    #[method]
    fn to_string(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        c.object_tag(receiver)
    }

    #[method(propertyIsEnumerable)]
    fn enumerable(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let key = descriptors::property_key(c, first(args))?;
        Ok(enc_bool(
            objects::own(c, receiver, key)?.is_some()
                && descriptors::is_enumerable(c, receiver, key),
        ))
    }

    #[method]
    fn to_locale_string(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        let key = c.layout.intern(&c.image, "toString")?;
        let method = objects::get(c, receiver, key)?.unwrap_or(UNDEF);
        c.host_call(method, receiver, &[])
    }

    #[method]
    fn value_of(c: &mut Calls<'_>, receiver: u64, _args: &[u64]) -> Result<u64, String> {
        boxed::object(c, receiver)
    }

    #[static_method]
    fn assign(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        enumeration::assign(c, args)
    }

    #[static_method]
    fn group_by(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        collections::group_by(c, id, args)
    }

    #[static_method(entries, getOwnPropertyNames, getOwnPropertySymbols, keys, values)]
    fn list(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let form = match id {
            js::OBJECT_ENTRIES => Form::Entries,
            js::OBJECT_GET_OWN_PROPERTY_NAMES => Form::Names,
            js::OBJECT_GET_OWN_PROPERTY_SYMBOLS => Form::Symbols,
            js::OBJECT_KEYS => Form::Keys,
            js::OBJECT_VALUES => Form::Values,
            _ => unreachable!(),
        };
        enumeration::list(c, first(args), form)
    }

    #[static_method(create, defineProperties)]
    fn define_properties(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let create = id == js::OBJECT_CREATE;
        let target = if create {
            c.new_object(first(args))?
        } else {
            first(args)
        };
        match args.get(1) {
            None | Some(&UNDEF) if create => Ok(target),
            Some(&source) => enumeration::define_properties(c, target, source),
            _ => Err("Object.defineProperties requires property descriptors.".into()),
        }
    }

    #[static_method]
    fn from_entries(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let target = Self::construct(c, &[])?;
        for pair in super::arrays::iterable(c, first(args))? {
            if !numbers::is_object(c, pair) {
                return Err("Object.fromEntries expects key-value entries.".into());
            }
            let name = keyed::read(c, pair, enc_i32(0))?;
            let value = keyed::read(c, pair, enc_i32(1))?;
            let key = descriptors::property_key(c, name)?;
            descriptors::define_field(c, target, key, value)?;
        }
        Ok(target)
    }

    #[static_method]
    fn define_property(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        descriptors::define_property(c, args)
    }

    #[static_method(getOwnPropertyDescriptors)]
    fn descriptors(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        enumeration::descriptors(c, first(args))
    }

    #[static_method(getOwnPropertyDescriptor)]
    fn descriptor(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        descriptors::get_own_property_descriptor(c, args)
    }

    #[static_method]
    fn is(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        Ok(enc_bool(c.equal(
            first(args),
            args.get(1).copied().unwrap_or(UNDEF),
            true,
        )))
    }

    #[static_method(freeze, isExtensible, isFrozen, isSealed, preventExtensions, seal)]
    fn integrity(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        descriptors::integrity(c, id, first(args))
    }

    #[static_method(setPrototypeOf)]
    fn set_prototype(c: &mut Calls<'_>, id: u32, _: u64, args: &[u64]) -> Result<u64, String> {
        let target = first(args);
        let parent = args.get(1).copied().unwrap_or(UNDEF);
        let reflect = id == js::REFLECT_SET_PROTO_OF;
        if parent != NULL && !numbers::is_object(c, parent) {
            return Err("Expected an object or null prototype.".into());
        }
        if !numbers::is_object(c, target) {
            return if reflect || matches!(target, NULL | UNDEF) {
                Err("Expected an object target for setPrototypeOf.".into())
            } else {
                Ok(target)
            };
        }
        if !descriptors::extensible(c, target) && objects::parent(c, target) != parent {
            return if reflect {
                Ok(FALSE)
            } else {
                Err("Cannot change the prototype of a non-extensible object.".into())
            };
        }
        classes::set_parent(c, target, parent)?;
        Ok(if reflect { TRUE } else { target })
    }

    #[static_method(getPrototypeOf)]
    fn prototype(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        let target = boxed::object(c, first(args))?;
        if !c.vm.native_cells.prototypes.contains_key(&target)
            && let Some(&NativeCell::Host(_, handle)) = c.vm.native_cell(target)
            && let Some(parent) = c.vm.host_parent(handle)
        {
            let bits = c.bindings.wrap(c.vm, parent)?;
            c.vm.native_cells.prototypes.insert(target, bits);
        }
        Ok(objects::parent(c, target))
    }
}

struct Reflect;
#[skathi_macros::aot_class(Reflect)]
impl Reflect {
    #[static_method]
    fn apply(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        proxy::reflect_apply(c, args)
    }
    #[static_method]
    fn construct(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        proxy::reflect_construct(c, args)
    }
    #[static_method(defineProperty)]
    fn define(c: &mut Calls<'_>, args: &[u64]) -> Result<u64, String> {
        descriptors::reflect_define(c, args)
    }

    #[static_method(
        deleteProperty,
        get,
        getOwnPropertyDescriptor,
        getPrototypeOf,
        has,
        isExtensible,
        ownKeys,
        preventExtensions,
        set,
        setPrototypeOf
    )]
    fn target(c: &mut Calls<'_>, id: u32, receiver: u64, args: &[u64]) -> Result<u64, String> {
        let target = first(args);
        if !numbers::is_object(c, target) {
            return Err("Reflect requires an object target.".into());
        }
        match id {
            js::REFLECT_OWN_KEYS => enumeration::list(c, target, Form::All),
            js::REFLECT_GET_OWN_PROPERTY_DESCRIPTOR => Object::descriptor(c, args),
            js::REFLECT_GET_PROTO_OF => Object::prototype(c, args),
            js::REFLECT_SET_PROTO_OF => Object::set_prototype(c, id, receiver, args),
            js::REFLECT_IS_EXTENSIBLE | js::REFLECT_PREVENT_EXTENSIONS => {
                Object::integrity(c, id, receiver, args)
            }
            _ => keyed::reflect(c, id, args),
        }
    }
}
