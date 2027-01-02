use super::{dec, enc, numeric, Cell, Vm, F, N, T, U, V};
use crate::aot::cell::NativeCell;

impl Vm {
    /// Copy a fresh redjs array into the image for return from a native callback.
    ///
    /// # Safety
    /// The callback must own the active mini context and the array must belong to it.
    pub unsafe fn fresh_array_result(g: *mut std::ffi::c_void, array: u64) -> Result<u64, String> {
        // SAFETY: the calling host callback holds the live mini context.
        let vm = unsafe { super::vm(g) };
        if matches!(vm.cell(dec(array)), Some(Cell::Aot(NativeCell::Array(_)))) {
            return Ok(array);
        }
        crate::aot::entry::array_result(vm, dec(array)).map(enc)
    }

    pub(crate) fn host_value(&mut self, bits: u64) -> Result<V, String> {
        if !redjs::webapi::util::is_cell(bits) {
            return Ok(dec(bits));
        }
        match self.native_cell(bits) {
            Some(NativeCell::String(s)) => match s.wide() {
                Some(units) => Ok(self.owned_utf16_string(units.into())),
                None => Ok(self.string(s.to_string_lossy())),
            },
            Some(NativeCell::Host(_, v) | NativeCell::Method(_, v)) if *v != U => Ok(*v),
            Some(
                NativeCell::Object(_)
                | NativeCell::BigInt(_)
                | NativeCell::Boxed(_)
                | NativeCell::Method(..)
                | NativeCell::Array(_)
                | NativeCell::Symbol(_)
                | NativeCell::Collection(_)
                | NativeCell::WeakCollection(_)
                | NativeCell::Closure(_)
                | NativeCell::Bound(_),
            ) => self
                .native_cells
                .handle(bits)
                .ok_or_else(|| "Missing AOT handle.".into()),
            _ => Err("Unsupported AOT host argument. Expected a primitive or host object.".into()),
        }
    }

    fn host_result(&mut self, v: V) -> Result<V, String> {
        if self.failed() {
            let error = self.take_exception();
            if !self.native_cells.active.is_null() {
                crate::aot::entry::throw_host(self, error)?;
            }
            Err(self.text(error))
        } else {
            Ok(v)
        }
    }

    pub(crate) fn is_host_constructor(&self, handle: V) -> bool {
        matches!(self.cell(handle),Some(Cell::Host(_, c, _)) if *c!=0)
    }

    pub(crate) fn native_name(&self, handle: V) -> Option<&str> {
        match self.cell(handle)? {
            Cell::Native(name) => Some(name),
            _ => None,
        }
    }

    pub(crate) fn construct_host(&mut self, name: &str, args: &[u64]) -> Result<V, String> {
        let ctor = self.get(self.global, name);
        if !self.is_host_constructor(ctor) {
            return Err(format!("Missing redjs constructor for {name}."));
        }
        self.construct_host_handle(ctor, args)
    }

    pub(crate) fn construct_host_handle(&mut self, ctor: V, args: &[u64]) -> Result<V, String> {
        self.dispatch_image_args(ctor, U, args, ctor)
    }

    fn dispatch_image_args(&mut self, fun: V, this: V, args: &[u64], ctor: V) -> Result<V, String> {
        let mut inline = [U; super::INLINE_ARGS];
        let mut overflow;
        let values = if let Some(slice) = inline.get_mut(..args.len()) {
            slice
        } else {
            overflow = vec![U; args.len()];
            &mut overflow[..]
        };
        for (slot, &arg) in values.iter_mut().zip(args) {
            *slot = self.host_value(arg)?;
        }
        let result = self.dispatch(fun, this, values, ctor);
        self.host_result(result)
    }

    pub(crate) fn host_field(&self, receiver: Option<V>, name: &str) -> Option<V> {
        let mut current = receiver.unwrap_or(self.global);
        for _ in 0..64 {
            let o = self.props(current)?;
            if let Some(&v) = o.fields.get(name) {
                return Some(v);
            }
            if o.getters.contains_key(name) {
                return None;
            }
            current = o.proto?;
        }
        None
    }

    pub(crate) fn host_accessor(&self, receiver: Option<V>, name: &str, setter: bool) -> Option<V> {
        let o = self.props(receiver.unwrap_or(self.global))?;
        let map = if setter { &o.setters } else { &o.getters };
        map.get(name).copied().filter(|&v| self.callable(v))
    }

    pub(crate) fn host_class(&self, name: &str) -> Option<(V, V)> {
        let &ctor = self.props(self.global)?.fields.get(name)?;
        if !self.is_host_constructor(ctor) {
            return None;
        }
        let &proto = self.props(ctor)?.fields.get("prototype")?;
        Some((ctor, proto))
    }

    pub(crate) fn host_prototype(&self, name: &str) -> Option<V> {
        self.host_class(name).map(|(_, proto)| proto)
    }

    pub(crate) fn call_host(
        &mut self,
        function: V,
        this: u64,
        global: u64,
        args: &[u64],
    ) -> Result<u64, String> {
        let receiver = if this == global {
            self.global
        } else {
            self.host_value(this)?
        };
        let value = self.dispatch_image_args(function, receiver, args, U)?;
        // The image reads a JSArray's butterfly directly. Only fresh results may be copied.
        if matches!(self.cell(value), Some(Cell::List(_))) && self.returns_fresh_array(function) {
            return crate::aot::entry::array_result(self, value);
        }
        Ok(value)
    }

    pub(crate) fn is_promise_handle(&self, handle: V) -> bool {
        matches!(self.cell(handle), Some(Cell::Promise(_)))
    }

    pub(crate) fn host_primitive(&mut self, value: V) -> Result<Option<u64>, String> {
        if let Some(text) = self.str_ref(value) {
            if let Some(&bits) = self.native_cells.host_strings.get(&value) {
                return Ok(Some(bits));
            }
            let string = match self.bridge.strings.get(&value) {
                Some(units) => NativeCell::string16(units),
                None => NativeCell::string(text),
            };
            let bits = self.alloc_native(string)?.bits;
            self.native_cells.host_strings.insert(value, bits);
            Ok(Some(bits))
        } else if numeric(value) || matches!(value, U | T | F | N) {
            Ok(Some(enc(value)))
        } else if let Some(Cell::Aot(cell)) = self.cell(value) {
            Ok(Some(cell.address()))
        } else {
            Ok(None)
        }
    }

    pub(crate) fn host_parent(&self, receiver: V) -> Option<V> {
        self.props(receiver)?.proto
    }

    pub(crate) fn host_proxy_has(
        &mut self,
        receiver: V,
        name: &str,
    ) -> Result<Option<bool>, String> {
        if self.proxy(receiver).is_none() {
            return Ok(None);
        }
        let found = self.has_key(receiver, name, false);
        self.host_result(U).map(|_| Some(found))
    }

    pub(crate) fn host_proxy_delete(
        &mut self,
        receiver: V,
        name: &str,
    ) -> Result<Option<bool>, String> {
        if self.proxy(receiver).is_none() && !matches!(self.cell(receiver), Some(Cell::Typed)) {
            return Ok(None);
        }
        let deleted = super::props::delete_key(self, receiver, name);
        self.host_result(U).map(|_| Some(deleted == 1))
    }

    pub(crate) fn host_keys(&mut self, receiver: V, all: bool) -> Vec<String> {
        if let Some(keys) = self.proxy_keys(receiver, all) {
            return keys;
        }
        let Some(o) = self.props(receiver) else {
            return vec![];
        };
        let mut keys = o
            .fields
            .keys()
            .chain(o.getters.keys())
            .filter(|k| {
                !k.starts_with('\0') && (all || o.attrs.get(*k).copied().unwrap_or(0) & 2 == 0)
            })
            .cloned()
            .collect::<Vec<_>>();
        keys.sort_unstable();
        keys
    }

    pub(crate) fn host_descriptor(
        &mut self,
        receiver: V,
        key: &str,
    ) -> Option<(V, u8, Option<[V; 2]>)> {
        if let Some(desc) = self.proxy_descriptor(receiver, key) {
            if desc == U {
                return None;
            }
            let mut attrs = 0;
            for (name, bit) in [("writable", 1), ("enumerable", 2), ("configurable", 4)] {
                let bit_value = self.get(desc, name);
                if self.truth(bit_value) {
                    attrs |= bit;
                }
            }
            if self.has_key(desc, "get", true) || self.has_key(desc, "set", true) {
                return Some((
                    U,
                    attrs,
                    Some([self.get(desc, "get"), self.get(desc, "set")]),
                ));
            }
            return Some((self.get(desc, "value"), attrs, None));
        }
        let o = self.props(receiver)?;
        let attrs = !(o.attrs.get(key).copied().unwrap_or(0) as u8) & 7;
        if let Some(&v) = o.fields.get(key) {
            return Some((v, attrs, None));
        }
        let &get = o.getters.get(key)?;
        Some((
            U,
            attrs,
            Some([get, o.setters.get(key).copied().unwrap_or(U)]),
        ))
    }

    pub(crate) fn host_lazy_global(&mut self, name: &str) -> Result<Option<V>, String> {
        if matches!(
            self.bridge.script,
            Some(redjs::webapi::worker::ScriptKind::Worklet)
        ) && matches!(name, "currentFrame" | "currentTime")
        {
            return self.host_property(None, name);
        }
        if self
            .props(self.global)
            .is_some_and(|o| o.getters.contains_key(name))
        {
            return self.host_property(None, name);
        }
        Ok(None)
    }

    pub(crate) fn host_global_attributes(&self, name: &str) -> Option<u8> {
        let global = self.props(self.global)?;
        let attrs = *global.attrs.get(name)?;
        global
            .fields
            .contains_key(name)
            .then_some(!(attrs as u8) & 7)
    }

    pub(crate) fn host_global_fields(&self) -> Vec<(String, V)> {
        let mut fields = self
            .props(self.global)
            .into_iter()
            .flat_map(|o| &o.fields)
            .filter(|(name, _)| {
                !name.starts_with('\0')
                    && (!matches!(
                        self.bridge.script,
                        Some(redjs::webapi::worker::ScriptKind::Worklet)
                    ) || !matches!(name.as_str(), "currentFrame" | "currentTime"))
            })
            .map(|(name, &value)| (name.clone(), value))
            .collect::<Vec<_>>();
        fields.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        fields
    }

    pub(crate) fn host_globals(&self, prefix: &str) -> Vec<String> {
        self.props(self.global)
            .into_iter()
            .flat_map(|o| o.fields.keys().chain(o.getters.keys()))
            .filter(|name| name.starts_with(prefix))
            .cloned()
            .collect()
    }

    pub(crate) fn host_property(
        &mut self,
        receiver: Option<V>,
        name: &str,
    ) -> Result<Option<V>, String> {
        let target = receiver.unwrap_or(self.global);
        if let Some(Cell::List(items)) = self.cell(target) {
            if name == "length" {
                return Ok(Some(super::num(items.len() as f64)));
            }
            if let Ok(index) = name.parse::<usize>()
                && index.to_string() == name
            {
                return Ok(items.get(index).copied());
            }
        }
        let value = self.prop_read(target, name);
        value.map(|v| self.host_result(v)).transpose()
    }

    pub(crate) fn host_set(&mut self, target: V, name: &str, bits: u64) -> Result<bool, String> {
        if matches!(self.cell(target), Some(Cell::Typed))
            && let Some((_, attrs, pair)) = self.host_descriptor(target, name)
            && pair.map_or(attrs & 1 == 0, |[_, set]| set == U)
        {
            return Ok(false);
        }
        let value = self.host_value(bits)?;
        let result = self.set(target, name, value);
        self.host_result(result).map(|_| true)
    }
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn host_throws_preserve_native_identity_and_error_type() {
    use super::{vm, G};
    use crate::aot::{
        entry::{tests::compile, Instance},
        Image,
    };

    #[skathi_macros::aot_fn]
    unsafe fn raise(g: G, frame: G) -> u64 {
        // SAFETY: the module supplies one rooted argument in the current redjs frame.
        unsafe {
            redjs::glue::rjs_throw(g, redjs::webapi::util::cf_arg(frame, 0));
        }
        enc(U)
    }

    let bytes = compile(
        r#"
        declare const __SK_AOT_HOST__: { raise: (reason: unknown) => void };
        const marker = new TypeError("marker");
        try { __SK_AOT_HOST__.raise(marker); }
        catch (e) { globalThis.caught = e === marker && e instanceof TypeError ? 1 : 0; }
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the host callback runs synchronously on the pinned module.
    unsafe {
        let host = vm(m.context());
        let function = host.alloc(Cell::host(raise as *const () as usize, 0, U, 1));
        host.define_data(host.global, "raise", function, 0);
        m.import_global("raise").unwrap();
        m.evaluate(1).unwrap();
    }
    assert_eq!(m.global("caught").and_then(|v| v.as_number()), Some(1.));
}
