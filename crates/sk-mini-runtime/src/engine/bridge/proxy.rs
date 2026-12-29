use super::*;

impl Vm {
    pub(in crate::engine) fn construct_proxy(&mut self, ctor: V, args: &[V]) -> V {
        let [target, handler, ..] = *args else {
            return self.fail("Proxy requires a target and a handler");
        };
        if ctor == U
            || [target, handler]
                .into_iter()
                .any(|v| self.cell(v).is_none() || self.isstr(v))
        {
            return self.fail("Use new Proxy with an object target and handler");
        }
        if self.callable(target) {
            return self.fail("Host-created callable proxies are unsupported");
        }
        let proxy = self.alloc(Cell::Proxy(target, handler));
        if let Some(proto) = self.props(target).and_then(|o| o.proto)
            && let Some(o) = self.props_mut(proxy)
        {
            o.proto = Some(proto);
        }
        proxy
    }

    pub(super) fn proxy(&self, value: V) -> Option<(V, V)> {
        match self.cell(value)? {
            Cell::Proxy(target, handler) => Some((*target, *handler)),
            _ => None,
        }
    }

    pub(super) fn trap(&mut self, handler: V, name: &str, args: &[V]) -> Option<V> {
        let method = self.get(handler, name);
        if self.failed() {
            return Some(U);
        }
        if matches!(method, U | N) {
            return None;
        }
        Some(self.call(method, handler, args))
    }

    pub(super) fn proxy_descriptor(&mut self, proxy: V, name: &str) -> Option<V> {
        let (target, handler) = self.proxy(proxy)?;
        let key = self.string(name.to_owned());
        Some(
            self.trap(handler, "getOwnPropertyDescriptor", &[target, key])
                .unwrap_or_else(|| {
                    let f = self.native("Object.getOwnPropertyDescriptor");
                    self.call(f, U, &[target, key])
                }),
        )
    }

    pub(super) fn proxy_keys(&mut self, proxy: V, all: bool) -> Option<Vec<String>> {
        let (target, handler) = self.proxy(proxy)?;
        let Some(list) = self.trap(handler, "ownKeys", &[target]) else {
            return Some(self.host_keys(target, all));
        };
        let mut keys = if let Some(Cell::Aot(cell @ crate::aot::cell::NativeCell::Array(_))) =
            self.cell(list)
        {
            crate::aot::entry::proxy_key_list(self, cell.address()).unwrap_or_else(|e| {
                self.fail(e);
                Vec::new()
            })
        } else if let Some(len) = self.sequence_len(list) {
            (0..len)
                .map(|i| {
                    let key = self.sequence_item(list, i).unwrap_or(U);
                    self.text(key)
                })
                .collect()
        } else {
            self.fail("Proxy ownKeys must return an array");
            return Some(vec![]);
        };
        if !all {
            keys.retain(|key| {
                let Some(desc) = self.proxy_descriptor(proxy, key) else {
                    return false;
                };
                if desc == U {
                    return false;
                }
                let enumerable = self.get(desc, "enumerable");
                self.truth(enumerable)
            });
        }
        Some(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "sysv64" fn receiver(_g: G, frame: G) -> u64 {
        // SAFETY: red_call supplies the native redjs call frame.
        unsafe { redjs::webapi::util::cf_this(frame) }
    }

    #[test]
    fn host_proxy_preserves_method_receiver_and_traces_both_objects() {
        let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let constructor = m.get(m.global, "Proxy");
        let target = m.object(None);
        let handler = m.object(None);
        let method = m.alloc(Cell::Host(
            receiver as *const () as usize,
            0,
            Object::default(),
        ));
        m.define_data(target, "method", method, 2);
        for (name, path) in [
            ("get", "Reflect.get"),
            ("set", "Reflect.set"),
            ("has", "Reflect.has"),
            ("ownKeys", "Object.keys"),
            (
                "getOwnPropertyDescriptor",
                "Object.getOwnPropertyDescriptor",
            ),
        ] {
            let trap = m.native(path);
            m.define_data(handler, name, trap, 0);
        }
        let args = [enc(target), enc(handler)];
        let mut out = 0;
        // SAFETY: both encoded arguments belong to this VM and stay live through construction.
        let rc = unsafe {
            glue::rjs_construct(m.red_ctx(), enc(constructor), args.as_ptr(), 2, &mut out)
        };
        assert_eq!(rc, glue::OK);
        let proxy = dec(out);
        m.scoped_roots(&[proxy], |m| {
            m.collect(true);
            assert!(m.cell(target).is_some() && m.cell(handler).is_some());
            let f = m.get(proxy, "method");
            assert_eq!(f, method);
            assert_eq!(m.call(f, proxy, &[]), proxy);
            m.set(proxy, "name", num(4.));
            assert_eq!(m.get(target, "name"), num(4.));
            assert_eq!(m.host_proxy_has(proxy, "name").unwrap(), Some(true));
            assert_eq!(m.host_keys(proxy, false), ["name"]);
            assert_eq!(m.host_descriptor(proxy, "name"), Some((num(4.), 7, None)));
            assert_eq!(m.host_proxy_delete(proxy, "name").unwrap(), Some(true));
            assert_eq!(m.host_proxy_has(proxy, "name").unwrap(), Some(false));
        });
        m.collect(true);
        assert!(m.cell(target).is_none() && m.cell(handler).is_none());
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn host_proxy_own_keys_reads_native_array_elements() {
        use crate::aot::{
            entry::{tests::compile, Instance},
            Image,
        };

        unsafe extern "sysv64" fn keys(g: G, _: G) -> u64 {
            let mut list = 0;
            // SAFETY: the callback creates and fills the array in its active context.
            unsafe {
                if glue::rjs_array_create(g, 2, &mut list) != glue::OK {
                    return enc(U);
                }
                for (i, name) in ["second", "первый"].into_iter().enumerate() {
                    let key = vm(g).string(name.into());
                    if glue::rjs_define_index(g, list, i as u32, enc(key)) != glue::OK {
                        return enc(U);
                    }
                }
            }
            list
        }

        let bytes = compile("globalThis.value = {};");
        let image = Image::parse(&bytes).unwrap();
        let mut instance = Box::new(Instance::new(&image).unwrap());
        // SAFETY: the pinned instance owns this context until the end of the test.
        let m = unsafe { vm(instance.context()) };
        let target = m.object(None);
        m.define_data(target, "первый", T, 0);
        m.define_data(target, "second", T, 2);
        let handler = m.object(None);
        let trap = m.alloc(Cell::Host(keys as *const () as usize, 0, Object::default()));
        m.define_data(handler, "ownKeys", trap, 0);
        let ctor = m.get(m.global, "Proxy");
        let proxy = m.construct_proxy(ctor, &[target, handler]);
        assert_eq!(m.host_keys(proxy, true), ["second", "первый"]);
        assert_eq!(m.host_keys(proxy, false), ["первый"]);
        assert!(!m.failed());
    }

    #[test]
    fn host_storage_proxies_follow_the_installed_redjs_feature() {
        let mut m = Vm::from_image(Image::load(&[0xc3]).unwrap()).unwrap();
        let Some(storage) = m.host_property(None, "sessionStorage").unwrap() else {
            assert!(m.host_property(None, "Storage").unwrap().is_none());
            assert!(m.host_property(None, "localStorage").unwrap().is_none());
            return;
        };
        let proto = m.host_prototype("Storage").unwrap();
        let set = m.get(storage, "setItem");
        assert_eq!(set, m.get(proto, "setItem"));
        let key = m.string("a".into());
        let val = m.string("🦀".into());
        m.call(set, storage, &[key, val]);
        assert!(!m.failed());
        m.collect(true);
        let value = m.get(storage, "a");
        assert_eq!(m.text(value), "🦀");
        m.set(storage, "b", num(42.));
        assert!(m.define_data(storage, "c", T, 0));
        assert_eq!(m.get(storage, "length"), num(3.));
        assert_eq!(m.host_keys(storage, false), ["a", "b", "c"]);
        let (v, attrs, _) = m.host_descriptor(storage, "b").unwrap();
        assert_eq!((m.text(v), attrs), ("42".to_owned(), 7));
        assert_eq!(m.host_proxy_delete(storage, "a").unwrap(), Some(true));
        assert_eq!(m.host_proxy_has(storage, "a").unwrap(), Some(false));
        assert_eq!(m.get(storage, "length"), num(2.));
    }
}
