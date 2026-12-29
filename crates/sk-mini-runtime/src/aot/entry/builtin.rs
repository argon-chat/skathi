use super::{descriptors, host::GETTER, Calls, Instance, NativeCell, UNDEF};
use crate::aot::abi::js;

pub(super) type Handler = fn(&mut Calls<'_>, u32, u64, &[u64]) -> Result<u64, String>;

pub(crate) struct Class {
    pub(crate) id: u32,
    pub(crate) name: &'static str,
    pub(crate) global: bool,
    pub(crate) constructor: bool,
    pub(crate) prototype: Option<u32>,
    pub(crate) parent: Option<u32>,
    pub(crate) prototype_parent: Option<u32>,
    pub(crate) methods: &'static [Method],
}

pub(crate) struct Method {
    id: u32,
    name: &'static str,
    prototype: bool,
    symbol: Option<u32>,
    alias: Option<u32>,
}

impl Method {
    pub(super) fn is_prototype_name(&self, name: &str) -> bool {
        self.prototype && self.name == name
    }

    pub(crate) const fn new(
        id: u32,
        name: &'static str,
        prototype: bool,
        symbol: Option<u32>,
        alias: Option<u32>,
    ) -> Self {
        Self {
            id,
            name,
            prototype,
            symbol,
            alias,
        }
    }

    pub(crate) const fn getter(
        id: u32,
        name: &'static str,
        prototype: bool,
        symbol: Option<u32>,
        alias: Option<u32>,
    ) -> Self {
        Self::new(id | GETTER, name, prototype, symbol, alias)
    }
}

impl Class {
    pub(super) fn named_method(&self, id: u32) -> Option<(u32, &'static str)> {
        let method = self
            .methods
            .iter()
            .find(|m| m.id & !GETTER == id && m.symbol.is_none())?;
        Some((
            if method.prototype {
                self.prototype?
            } else {
                self.id
            },
            method.name,
        ))
    }

    pub(super) const fn member(&self, name: &str, prototype: bool, getter: bool) -> u32 {
        let mut i = 0;
        while i < self.methods.len() {
            let method = &self.methods[i];
            if method.prototype == prototype
                && (method.id & GETTER != 0) == getter
                && name.len() == method.name.len()
            {
                let mut j = 0;
                while j < name.len() && name.as_bytes()[j] == method.name.as_bytes()[j] {
                    j += 1;
                }
                if j == name.len() {
                    assert!(
                        method.alias.is_none(),
                        "An AOT alias uses its target's handler"
                    );
                    return method.id;
                }
            }
            i += 1;
        }
        panic!("Unknown AOT method for this class")
    }

    pub(super) fn method_name(&self, id: u32) -> Result<&'static str, String> {
        self.methods
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.name)
            .ok_or_else(|| format!("Unknown {} method {id}.", self.name))
    }
}

pub(super) struct Registration {
    pub(super) spec: &'static Class,
    pub(super) call: Option<Handler>,
    pub(super) construct: Option<Handler>,
    pub(super) methods: &'static [(u32, Handler)],
    pub(super) fallback: Option<Handler>,
}

inventory::collect!(Registration);

impl Registration {
    pub(super) const fn checked(self) -> Self {
        assert!(
            self.spec.constructor == (self.call.is_some() || self.construct.is_some()),
            "AOT class needs a call or constructor entry, namespaces accept neither"
        );
        let mut i = 0;
        while i < self.methods.len() {
            let mut j = 0;
            while j < i {
                assert!(
                    self.methods[i].0 != self.methods[j].0,
                    "Duplicate AOT method"
                );
                j += 1;
            }
            i += 1;
        }
        self
    }

    fn handler(&self, id: u32) -> Option<Handler> {
        self.methods
            .iter()
            .find(|m| m.0 == id)
            .map(|m| m.1)
            .or(if id & GETTER == 0 {
                self.fallback
            } else {
                None
            })
    }
}

impl Instance<'_> {
    pub(super) fn bind_classes(&mut self) -> Result<(), String> {
        let mut classes = inventory::iter::<Registration>
            .into_iter()
            .collect::<Vec<_>>();
        classes.sort_unstable_by_key(|r| r.spec.id);
        for registration in &classes {
            let class = registration.spec;
            if self.bindings.intrinsics.contains_key(&class.id) {
                return Err(format!("Duplicate AOT class {}.", class.name));
            }
            let global = if class.constructor {
                let constructor = self.native_function(true, crate::engine::U)?;
                if let Some(super::NativeCell::Method(words, _)) =
                    self.vm.native_cell_mut(constructor.bits)
                {
                    words[0] = super::Header::builtin_constructor(class.name).bits();
                }
                self.bindings.dispatch.insert(constructor.bits, class.id);
                self.bindings.constructors.insert(class.id, registration);
                constructor
            } else {
                self.object(&[])?
            };
            if class.global {
                let key = self.layout.intern(&self.image, class.name)?;
                self.globals.set(&mut self.vm, key, global.bits)?;
            }
            self.bindings.intrinsics.insert(class.id, global);
            if let Some(proto) = class.prototype {
                let prototype = if proto == js::FUNCTION_PROTOTYPE {
                    let function = self.native_function(false, crate::engine::U)?;
                    self.bindings.dispatch.insert(function.bits, proto);
                    self.bindings.handlers.insert(proto, |_, _, _, _| Ok(UNDEF));
                    function
                } else if class.id == js::ARRAY {
                    self.array(&[])?
                } else {
                    self.object(&[])?
                };
                self.bindings.intrinsics.insert(proto, prototype);
                self.member(class.id, "prototype", proto)?;
            }
            for m in class.methods.iter().filter(|m| m.alias.is_none()) {
                let handler: Option<Handler> =
                    if !m.prototype && m.id & GETTER != 0 && m.symbol == Some(js::SYMBOL_SPECIES) {
                        Some(|_, _, receiver, _| Ok(receiver))
                    } else {
                        registration.handler(m.id)
                    };
                if let Some(handler) = handler {
                    let function = self.native_function(false, crate::engine::U)?;
                    self.bindings.dispatch.insert(function.bits, m.id);
                    self.bindings.handlers.insert(m.id, handler);
                    self.bindings.intrinsics.insert(m.id, function);
                }
            }
        }
        self.vm.native_cells.prototypes.insert(
            self.bindings.intrinsics[&js::FUNCTION_PROTOTYPE].bits,
            self.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits,
        );
        self.bind_symbols()?;
        // Parents and aliases can reference a later class in the compiler table.
        for registration in classes {
            let class = registration.spec;
            for (id, parent) in [
                (Some(class.id), class.parent),
                (class.prototype, class.prototype_parent),
            ] {
                if let (Some(id), Some(parent)) = (id, parent) {
                    let parent = self
                        .bindings
                        .intrinsics
                        .get(&parent)
                        .ok_or_else(|| format!("Missing parent for {}.", class.name))?;
                    self.vm
                        .native_cells
                        .prototypes
                        .insert(self.bindings.intrinsics[&id].bits, parent.bits);
                }
            }
            for method in class.methods {
                if let Some(target) = method.alias {
                    let value = self.bindings.intrinsics.get(&target).ok_or_else(|| {
                        format!("Missing target of {}.{}.", class.name, method.name)
                    })?;
                    self.bindings.intrinsics.insert(method.id, value.clone());
                }
                if !self.bindings.intrinsics.contains_key(&method.id) {
                    continue;
                }
                let holder = if method.prototype {
                    class.prototype.unwrap()
                } else {
                    class.id
                };
                if method.id & GETTER != 0 {
                    self.bind_getter(holder, method)?;
                } else if let Some(symbol) = method.symbol {
                    let flags = match symbol {
                        js::SYMBOL_HAS_INSTANCE => 0,
                        js::SYMBOL_TO_PRIMITIVE => descriptors::CONFIGURABLE,
                        _ => descriptors::CONFIGURABLE | descriptors::WRITABLE,
                    };
                    self.iterator_symbol(holder, symbol, method.id, flags)?;
                } else {
                    self.member(holder, method.name, method.id)?;
                }
            }
        }
        Ok(())
    }

    fn bind_getter(&mut self, holder: u32, method: &Method) -> Result<(), String> {
        let base = self.bindings.intrinsics[&holder].bits;
        let getter = self.bindings.intrinsics[&method.id].bits;
        let key = if let Some(symbol) = method.symbol {
            let Some(NativeCell::Symbol(s)) =
                self.vm.native_cell(self.bindings.intrinsics[&symbol].bits)
            else {
                return Err("Missing well-known AOT accessor symbol.".into());
            };
            s[9] as u32
        } else {
            self.layout.intern(&self.image, method.name)?
        };
        let cells = &mut self.vm.native_cells;
        cells.members.entry(base).or_default().insert(key, UNDEF);
        cells.added_keys.entry(base).or_default().push(key);
        cells
            .descriptors
            .entry(base)
            .or_default()
            .insert(key, descriptors::CONFIGURABLE);
        cells
            .accessors
            .entry(base)
            .or_default()
            .insert(key, [getter, UNDEF]);
        Ok(())
    }
}
impl Calls<'_> {
    pub(super) fn function_as_built(&self, form: u32) -> Result<u64, String> {
        let Some(&id) = crate::aot::abi::BOXED_METHODS.get(form as usize) else {
            return Ok(0);
        };
        let Some(original) = self
            .bindings
            .intrinsics
            .get(&id)
            .or_else(|| self.bindings.intrinsics.get(&(id | GETTER)))
        else {
            return Ok(0);
        };
        for registration in inventory::iter::<super::builtin::Registration> {
            let class = registration.spec;
            if let Some(method) = class.methods.iter().find(|m| m.id & !GETTER == id) {
                let holder = if method.prototype {
                    class.prototype
                } else {
                    Some(class.id)
                };
                let Some(holder) = holder.and_then(|key| self.bindings.intrinsics.get(&key)) else {
                    return Ok(0);
                };
                let intact =
                    self.vm
                        .native_cells
                        .members
                        .get(&holder.bits)
                        .is_some_and(|members| {
                            members.iter().any(|(&key, &v)| {
                                self.layout.name(&self.image, key).as_deref() == Some(method.name)
                                    && (v == original.bits
                                        || super::descriptors::accessor(self, holder.bits, key)
                                            .is_some_and(|pair| pair[0] == original.bits))
                            })
                        });
                return Ok(if intact { original.bits } else { 0 });
            }
        }
        Ok(0)
    }
}
