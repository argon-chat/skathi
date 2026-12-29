use crate::js::{Context, Error, HostArgs, Result, Roots, Value};
use redjs::{capi::JSClassRef, context, glue, webapi::util};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    sync::{Arc, OnceLock},
};

pub(super) struct Scope<'a> {
    pub c: &'a Context,
    roots: RefCell<Roots<'a>>,
}

pub(super) fn stringify(js: &Scope, v: Value) -> Result<String> {
    if js.c.kind(v) == 6 {
        let string = js.read(js.c.global(), "String")?;
        return js
            .c
            .to_rust_string(js.keep(js.c.call(string, Value::undefined(), &[v])?));
    }
    js.c.to_rust_string(v)
}

thread_local! {
    static KEYS: RefCell<HashMap<(context::ContextId, &'static str), usize>> = RefCell::new(HashMap::new());
}

type Callback = Arc<dyn Fn(&Scope, &HostArgs) -> Result<Value> + Send + Sync>;

fn class() -> JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    // SAFETY: this process-wide brand only stores Callback.
    *CLASS
        .get_or_init(|| unsafe { util::make_host_class::<Callback>("InspectorCallback") as usize })
        as _
}

sk_runtime::host_fn!(fn invoke(g, args) {
    // SAFETY: the callee and its private slot are live under the calling VM's lock.
    let c = unsafe { Context::from_raw(g) };
    let js = Scope::new(&c);
    let data = js.slot(args.callee(), "callback");
    // SAFETY: copy the brand-checked handle before calling back into the VM.
    let Some(f) = (unsafe { util::host_data::<Callback>(g,class(),data.0) }).map(|f| f.clone()) else {
        return Value::undefined().0;
    };
    match f(&js,&args) {
        Ok(v) => v.0,
        Err(e) => {
            c.throw(match e { Error::Exception(v)=>v, _=>c.error(0,&e.to_string()) });
            Value::undefined().0
        }
    }
});

impl<'a> Scope<'a> {
    pub fn new(c: &'a Context) -> Self {
        Self {
            c,
            roots: RefCell::new(Roots::new(c)),
        }
    }
    pub fn keep(&self, v: Value) -> Value {
        self.roots.borrow_mut().keep(v)
    }
    pub fn str(&self, s: &str) -> Value {
        self.keep(self.c.string(s))
    }
    pub fn instance(&self, v: Value, class: &str) -> bool {
        if self.c.kind(v) < 8 {
            return false;
        }
        let proto = self.get(self.get(self.c.global(), class), "prototype");
        // SAFETY: v is an object in this realm and the prototype is checked before use.
        self.c.kind(proto) >= 8 && unsafe { util::proto_chain_has(self.c.raw(), v.0, proto.0) }
    }
    pub fn get(&self, v: Value, key: &str) -> Value {
        if v.is_undefined() || v.is_null() {
            return Value::undefined();
        }
        self.read(v, key).unwrap_or(Value::undefined())
    }
    pub fn read(&self, v: Value, key: &str) -> Result<Value> {
        self.c.get(v, &self.c.atom(key)).map(|v| self.keep(v))
    }
    pub fn index(&self, v: Value, i: u32) -> Value {
        self.keep(self.c.get_index(v, i).unwrap_or(Value::undefined()))
    }
    pub fn set(&self, v: Value, key: &str, value: Value) -> Result<()> {
        self.c.set(v, &self.c.atom(key), value)
    }
    pub fn text(&self, v: Value) -> String {
        if v.is_undefined() || v.is_null() {
            return String::new();
        }
        self.c.to_rust_string(v).unwrap_or_default()
    }
    pub fn field(&self, v: Value, key: &str) -> String {
        self.text(self.get(v, key))
    }
    pub fn call(&self, v: Value, key: &str, args: &[Value]) -> Result<Value> {
        self.c
            .call(self.read(v, key)?, v, args)
            .map(|v| self.keep(v))
    }
    pub fn builtin(&self, name: &str, key: &str, args: &[Value]) -> Result<Value> {
        self.call(self.read(self.c.global(), name)?, key, args)
    }
    pub fn error(&self, e: Error) -> String {
        match e {
            Error::Exception(v) => self
                .c
                .to_rust_string(self.keep(v))
                .unwrap_or_else(|_| "JS exception".into()),
            _ => e.to_string(),
        }
    }
    pub fn forward(&self, args: &HostArgs) -> Result<Value> {
        let values: Vec<_> = (0..args.argc()).map(|i| args.arg(i)).collect();
        self.forward_with(args, &values)
    }
    /// Calls what the callee wraps, with other arguments.
    pub fn forward_with(&self, args: &HostArgs, values: &[Value]) -> Result<Value> {
        let f = self.slot(args.callee(), "original");
        self.c.call(f, args.this(), values).map(|v| self.keep(v))
    }
    fn key(&self, name: &'static str) -> *mut c_void {
        KEYS.with(|keys| {
            *keys
                .borrow_mut()
                .entry((self.c.id(), name))
                .or_insert_with(|| {
                    context::on_forget(|_, id| {
                        KEYS.with(|keys| keys.borrow_mut().retain(|(owner, _), _| *owner != id))
                    });
                    // SAFETY: context owns the atom until teardown.
                    unsafe { util::context_private_key(self.c.raw(), name) as usize }
                }) as _
        })
    }
    pub fn slot(&self, obj: Value, key: &'static str) -> Value {
        // SAFETY: the slot belongs to the same live realm as obj.
        self.keep(Value(unsafe {
            util::get_a(self.c.raw(), obj.0, self.key(key))
        }))
    }
    pub fn attach(&self, obj: Value, key: &'static str, value: Value) {
        // SAFETY: both values and the private name belong to this context.
        unsafe {
            glue::rjs_define(self.c.raw(), obj.0, self.key(key), value.0, 0);
        }
    }

    // Captures are Rust data only. Keep JS references on the function via attach so JSC traces cycles.
    pub fn callback(
        &self,
        name: &str,
        arity: u32,
        f: impl Fn(&Scope, &HostArgs) -> Result<Value> + Send + Sync + 'static,
    ) -> Value {
        let f: Callback = Arc::new(f);
        // SAFETY: invoke has the host ABI and class() finalizes exactly a Callback.
        unsafe {
            let fun = self.keep(Value(util::make_fn(self.c.raw(), name, arity, invoke)));
            let state = self.keep(Value(util::host_create(self.c.raw(), class(), 0, f)));
            self.attach(fun, "callback", state);
            fun
        }
    }
    pub fn wrap(
        &self,
        obj: Value,
        name: &'static str,
        arity: u32,
        f: impl Fn(&Scope, &HostArgs) -> Result<Value> + Send + Sync + 'static,
    ) -> Result<()> {
        let orig = self.read(obj, name)?;
        if self.c.kind(orig) != 9 || !self.slot(orig, "original").is_undefined() {
            return Ok(());
        }
        let fun = self.callback(name, arity, f);
        self.attach(fun, "original", orig);
        self.set(obj, name, fun)
    }
}
