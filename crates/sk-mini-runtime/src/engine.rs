mod atoms {
    use super::*;
    use std::ops::Range;

    pub(super) const ATOMS: V = BASE + 1_000_000;
    pub(super) const END: V = ATOMS + 4_000_000;

    #[derive(Default)]
    pub(super) struct Atoms {
        bytes: String,
        offsets: Vec<Range<usize>>,
        index: HashMap<String, V>,
    }

    impl Atoms {
        pub fn intern(&mut self, s: String) -> V {
            if let Some(&v) = self.index.get(&s) {
                return v;
            }
            let v = ATOMS + self.offsets.len() as V;
            assert!(v < END);
            let start = self.bytes.len();
            self.bytes.push_str(&s);
            self.offsets.push(start..self.bytes.len());
            self.index.insert(s, v);
            v
        }

        pub fn seal(&mut self) {
            self.index = HashMap::new();
            self.bytes.shrink_to_fit();
            self.offsets.shrink_to_fit();
        }

        pub fn get(&self, v: V) -> Option<&str> {
            let span = self.offsets.get(v.wrapping_sub(ATOMS) as usize)?;
            Some(&self.bytes[span.clone()])
        }

        pub fn len(&self) -> usize {
            self.offsets.len()
        }
        pub fn byte_len(&self) -> usize {
            self.bytes.len()
        }
    }
}
mod bridge;
pub use bridge::script_runtime;
use serde::Deserialize;
use serde_json::Value as Json;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};
mod gc;
mod ops {
    use super::*;
    fn int(n: f64) -> i32 {
        (n.trunc() % 4294967296.0) as i64 as i32
    }
    impl Vm {
        fn cmp(&self, a: V, b: V) -> Option<std::cmp::Ordering> {
            if self.isstr(a) && self.isstr(b) {
                Some(self.text(a).encode_utf16().cmp(self.text(b).encode_utf16()))
            } else {
                self.number(a).partial_cmp(&self.number(b))
            }
        }
        fn test(&self, a: V, ty: V) -> bool {
            match ty {
                0 => false,
                1 => a == U,
                2 => a == N,
                3 => matches!(a, N | U),
                4 => matches!(a, F | T),
                5 => numeric(a),
                6 | 7 => {
                    numeric(a)
                        && self.number(a).fract() == 0.
                        && if ty == 6 {
                            (i32::MIN as f64..=i32::MAX as f64).contains(&self.number(a))
                        } else {
                            (0.0..=u32::MAX as f64).contains(&self.number(a))
                        }
                }
                8 => self.isstr(a),
                11 => idx(a).is_some() && !self.isstr(a),
                12 => self.callable(a),
                13 => a != ABS,
                14 => a == ABS,
                15 => self.items(a).is_some(),
                16 => true,
                _ => false,
            }
        }
        fn type_of(&self, x: V) -> &'static str {
            match x {
                U | ABS => "undefined",
                T | F => "boolean",
                _ if self.isstr(x) => "string",
                _ if self.callable(x) => "function",
                _ if numeric(x) => "number",
                _ => "object",
            }
        }
        fn class_method(&mut self, ctor: V, key: V, fun: V, getter: bool) -> V {
            let proto = self.get(ctor, "prototype");
            let k = self.literal(key);
            if let Some(o) = self.cell_mut(proto).and_then(Cell::object_mut) {
                if getter {
                    o.getters.insert(k, fun);
                } else {
                    o.fields.insert(k, fun);
                }
            } else {
                return self.fail("Invalid method receiver");
            }
            fun
        }
        fn loose_eq(&self, a: V, b: V) -> bool {
            if matches!(a, U | N) || matches!(b, U | N) {
                return matches!(a, U | N) && matches!(b, U | N);
            }
            if self.type_of(a) == self.type_of(b) {
                return self.equal(a, b);
            }
            self.number(a) == self.number(b)
        }
    }
    macro_rules! table {
 ($m:ident,$a:ident,$b:ident,$c:ident; $($key:ident=>$body:expr),+ $(,)?)=>{
 pub(super) fn resolve(name:&str)->Result<Helper,String>{match name{
 $(stringify!($key)=>{#[allow(unused_variables)]extern "C" fn native($m:&mut Vm,$a:V,$b:V,$c:V)->V{ $body } Ok(native)},)+
 _=>Err(format!("Unsupported native import {name}")),
 }}
 }
}
    table! {m,a,b,c;
     OK=> (!m.failed())as V, Catch=>m.take_exception(), Guard=>m.guard(a as usize),
     CallerMap=>m.publish_map(a as usize), SuspendMap=>m.publish_map(a as usize),
     Const=>m.literals[a as usize],
     Data=>{let literal=m.literals[a as usize];if literal!=U {literal} else {m.import(&m.prog.constants[a as usize].clone())}},
     Arg=>{m.pending.push(a);U},
     Array=>{let xs=std::mem::take(&mut m.pending);m.array(xs)},
     Object=>m.object((a!=U&&a!=N).then_some(a)),
     Closure=>{let captures=std::mem::take(&mut m.pending);m.closure(a as usize,captures)},
     Class=>{let p=m.object(None);m.set(a,"prototype",p);m.set(p,"constructor",a);a},
     Method=>m.class_method(a,b,c,false),
     Getter=>m.class_method(a,b,c,true),
     Builtin=>{let k=m.literal(a);if k=="globalThis"{m.global}else if let Some(v)=m.prop_read(m.global,&k){v}else{m.native(&k)}},
     Var=>m.vars.get(&(a as usize)).copied().unwrap_or(ABS),
     Store=>{m.vars.insert(a as usize,b);b},
     Get=>m.get(a,&m.literal(b)),
     Set=>m.set(a,&m.literal(b),c),
     Index=>m.get(a,&m.text(b)),
     Write=>m.set(a,&m.text(b),c),
     Append=>if matches!(m.cell(a), Some(Cell::List(_))) {
        m.mutate_items(a, |xs| xs.push(b)).unwrap();
        a
     } else { m.fail("Cannot append to non-array") },
     Spread=>if let (Some(Cell::List(_)), Some(src)) = (m.cell(a), m.items(b).cloned()) {
        m.mutate_items(a, |xs| xs.extend(src)).unwrap();
        a
     } else { m.fail("Expected array spread") },
     Direct=>{let args=std::mem::take(&mut m.pending);m.invoke(a as usize,&args,m.gc.managed())},
     Call=>{let args=std::mem::take(&mut m.pending);m.dispatch_inner(a,b,&args,U,m.gc.managed())},
     CallList=>if let Some(args)=m.items(c).cloned(){m.dispatch_inner(a,b,&args,U,m.gc.managed())}else{m.fail("Expected argument array")},
     Construct=>{let args=std::mem::take(&mut m.pending);m.dispatch_inner(a,U,&args,if b==U{a}else{b},m.gc.managed())},
     CheckInitialized=>if a==ABS{m.fail("Read before initialization")}else{a},
     RequireObjectCoercible=>if matches!(a,U|N){m.fail("Expected non-null value")}else{a},
     Throw=>m.raise(a), Await=>{m.suspended=Some((a,b as usize,c as usize));U},
     Equal=>m.equal(a,b) as V,
     Truthy=>m.truth(a) as V,
     StrictEq=>boolean(m.equal(a,b)),
     Eq=>boolean(m.loose_eq(a,b)),
     Less=>boolean(m.cmp(a,b).is_some_and(|x|x.is_lt())),
     Greater=>boolean(m.cmp(a,b).is_some_and(|x|x.is_gt())),
     LessEq=>boolean(m.cmp(a,b).is_some_and(|x|x.is_le())),
     GreaterEq=>boolean(m.cmp(a,b).is_some_and(|x|x.is_ge())),
     LogicalNot=>boolean(!m.truth(a)),ToBoolean=>boolean(m.truth(a)),
     ToNumber=>num(m.number(a)),ToString=>m.string_value(a),TypeOf=>m.string(m.type_of(a).into()),
     TypeTest=>boolean(m.test(a,b)),
     Add=>if m.isstr(a)||m.isstr(b)||m.items(a).is_some()||m.items(b).is_some(){m.string(m.text(a)+&m.text(b))}else{num(m.number(a)+m.number(b))},
     Sub=>num(m.number(a)-m.number(b)),Mul=>num(m.number(a)*m.number(b)),Div=>num(m.number(a)/m.number(b)),
     Mod=>num(m.number(a)%m.number(b)),Pow=>num(m.number(a).powf(m.number(b))),
     Negate=>num(-m.number(a)),Increment=>num(m.number(a)+1.),Decrement=>num(m.number(a)-1.),
     BitAnd=>num((int(m.number(a))&int(m.number(b)))as f64),BitOr=>num((int(m.number(a))|int(m.number(b)))as f64),BitXor=>num((int(m.number(a))^int(m.number(b)))as f64),
     BitNot=>num((!int(m.number(a)))as f64),
     LShift=>num(int(m.number(a)).wrapping_shl(int(m.number(b))as u32)as f64),RShift=>num(int(m.number(a)).wrapping_shr(int(m.number(b))as u32)as f64),
     URShift=>num((int(m.number(a))as u32).wrapping_shr(int(m.number(b))as u32)as f64),
     Concat=>{let xs=std::mem::take(&mut m.pending);m.string(xs.iter().map(|&v|m.text(v)).collect())},
     InstanceOf=>{let proto=m.get(b,"prototype");let mut value=a;
     for _ in 0..64{if let Some(p)=m.cell(value).and_then(Cell::object).and_then(|o|o.proto){if p==proto{return T}value=p}else{break}}
     F},
     Iterator=>if m.items(a).is_some(){m.sequence_iterator(a,"values")}else{let iter=m.get(a,"\0s0");m.call(iter,a,&[])},
     Resume=>{let Some(v)=m.iterator_next(a)else{let f=m.get(a,"next");let rec=m.call(f,a,&[]);let done=m.get(rec,"done");let value=m.get(rec,"value");return m.array(vec![done,value])};
     m.array(vec![boolean(v.is_none()),v.unwrap_or(U)])},
     At=>m.items(a).and_then(|xs|xs.get(b as usize).copied()).unwrap_or(U),
    }
}
use gc::{ActiveFrame, Collector};
mod promises;
struct Continuation {
    id: usize,
    map: usize,
    saved: Box<[V]>,
    p: V,
    slot: usize,
    resume: usize,
}
mod stdlib;
pub type V = u64;
const TAG: u64 = 0x7ff9000000000000;
pub const U: V = TAG;
pub const N: V = TAG + 1;
const F: V = TAG + 2;
const T: V = TAG + 3;
const ABS: V = TAG + 4;
const BASE: V = TAG + 16;
pub fn boolean(x: bool) -> V {
    if x {
        T
    } else {
        F
    }
}
pub fn num(x: f64) -> V {
    if x.is_nan() {
        f64::NAN.to_bits()
    } else {
        x.to_bits()
    }
}
fn numeric(v: V) -> bool {
    v >> 48 != TAG >> 48
}
fn idx(v: V) -> Option<usize> {
    let i = v.wrapping_sub(BASE);
    (i < atoms::ATOMS - BASE).then_some(i as usize)
}
type Helper = extern "C" fn(&mut Vm, V, V, V) -> V;
type Entry = unsafe extern "C" fn(*mut Vm, *mut V, *const Helper) -> V;
#[derive(Deserialize)]
struct Func {
    offset: usize,
    slots: usize,
    maps: Vec<Box<[u32]>>,
    #[serde(default)]
    asynchronous: bool,
    params: Vec<String>,
    name: String,
}
#[derive(Deserialize)]
struct Var {
    id: usize,
    init: String,
    func: Option<usize>,
}
#[derive(Default, Deserialize)]
pub struct Program {
    funcs: HashMap<usize, Func>,
    vars: Vec<Var>,
    imports: Vec<String>,
    constants: Vec<Json>,
    entry: usize,
}
pub(crate) struct Image(pub(crate) *mut u8);
#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn VirtualAlloc(addr: *mut u8, len: usize, kind: u32, protect: u32) -> *mut u8;
    fn VirtualProtect(addr: *mut u8, len: usize, protect: u32, old: *mut u32) -> i32;
    pub(crate) fn VirtualFree(addr: *mut u8, len: usize, kind: u32) -> i32;
    fn GetCurrentProcess() -> isize;
    fn FlushInstructionCache(p: isize, addr: *const u8, len: usize) -> i32;
}
impl Image {
    pub(crate) fn load(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > 16000000 {
            return Err("Invalid native image size".into());
        }
        Self::map(bytes, bytes.len())
    }

    pub(crate) fn map(bytes: &[u8], executable: usize) -> Result<Self, String> {
        if executable == 0
            || executable > bytes.len()
            || (executable < bytes.len() && !executable.is_multiple_of(4096))
        {
            return Err("Invalid native executable range".into());
        }
        // SAFETY: the allocation belongs to Image and is sealed before its address escapes.
        unsafe {
            let p = VirtualAlloc(std::ptr::null_mut(), bytes.len(), 0x3000, 4);
            if p.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let image = Self(p);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            if VirtualProtect(p, bytes.len(), 2, &mut 0) == 0
                || VirtualProtect(p, executable, 32, &mut 0) == 0
                || FlushInstructionCache(GetCurrentProcess(), p, executable) == 0
            {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(image)
        }
    }
}
impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the unique owner releases its entire allocation after the last call.
        unsafe {
            VirtualFree(self.0, 0, 0x8000);
        }
    }
}
#[derive(Default)]
struct Object {
    frozen: bool,
    error: bool,
    private: BTreeMap<usize, V>,
    fields: BTreeMap<String, V>,
    getters: BTreeMap<String, V>,
    setters: BTreeMap<String, V>,
    attrs: BTreeMap<String, u32>,
    proto: Option<V>,
}
#[derive(Clone, Copy)]
enum IterMode {
    Keys,
    Values,
    Entries,
}

enum Cell {
    Aot(crate::aot::cell::NativeCell),
    Proxy(V, V),
    Host(usize, usize, Object),
    Promise(promises::PromiseState),
    Resolver(promises::Resolver),
    Continue(std::rc::Rc<Continuation>, bool),
    Str(String),
    Obj(Object),
    List(Vec<V>),
    Func(usize, Vec<V>, Object),
    Native(String),
    Iter(V, usize, IterMode),
    Map(Vec<(V, V)>),
    Typed(Vec<V>, String),
}
impl Cell {
    fn object(&self) -> Option<&Object> {
        match self {
            Self::Obj(o) | Self::Host(_, _, o) | Self::Func(_, _, o) => Some(o),
            _ => None,
        }
    }
    fn object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Self::Obj(o) | Self::Host(_, _, o) | Self::Func(_, _, o) => Some(o),
            _ => None,
        }
    }
}
pub struct Vm {
    gc: Collector,
    prog: Program,
    pub(crate) code: Image,
    pub(crate) native_cells: crate::aot::cell::Registry,
    api: Vec<Helper>,
    vars: HashMap<usize, V>,
    global: V,
    heap: Vec<Option<Cell>>,
    free: Vec<usize>,
    literals: Vec<V>,
    atoms: atoms::Atoms,
    builtins: HashMap<String, V>,
    pending: Vec<V>,
    err: Option<String>,
    jobs: promises::Jobs,
    thrown: Option<V>,
    suspended: Option<(V, usize, usize)>,
    depth: u32,
    budget: usize,

    clipboard: Option<String>,
    storage: BTreeMap<String, String>,
    path: Option<PathBuf>,
    dirty: bool,
    simulated: bool,
    now: f64,
    bridge: bridge::Bridge,
    rng: u32,
}
impl Vm {
    /// # Safety
    /// Both program and code must come from the same trusted sk-aot compilation.
    pub unsafe fn load(
        prog: Program,
        code: &[u8],
        path: Option<PathBuf>,
        asset: fn(&str) -> Option<&'static [u8]>,
    ) -> Result<Self, String> {
        if prog.funcs.values().any(|f| {
            f.offset >= code.len()
                || f.params.len() > f.slots
                || f.slots > 200000
                || f.maps.is_empty()
                || f.maps.iter().any(|map| {
                    map.iter().any(|&i| i as usize >= f.slots)
                        || map.windows(2).any(|p| p[0] >= p[1])
                })
        }) {
            return Err("Bad function table".into());
        }
        let mut m = Self::initialize(prog, Image::load(code)?, path, asset)?;
        m.invoke(m.prog.entry, &[], true);
        m.finish()?;
        Ok(m)
    }

    pub(crate) fn from_image(code: Image) -> Result<Self, String> {
        Self::initialize(Program::default(), code, None, |_| None)
    }

    fn initialize(
        prog: Program,
        code: Image,
        path: Option<PathBuf>,
        asset: fn(&str) -> Option<&'static [u8]>,
    ) -> Result<Self, String> {
        let api = prog
            .imports
            .iter()
            .map(|name| ops::resolve(name))
            .collect::<Result<Vec<_>, _>>()?;
        let storage = match path.as_ref().map(std::fs::read).transpose() {
            Ok(Some(data)) => serde_json::from_slice(&data).map_err(|e| e.to_string())?,
            Ok(None) => BTreeMap::new(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.to_string()),
        };
        let mut m = Self {
            prog,
            api,
            code,
            native_cells: Default::default(),
            vars: HashMap::new(),
            global: U,
            gc: Collector::new(),
            heap: vec![],
            free: vec![],
            literals: vec![],
            atoms: Default::default(),
            builtins: Default::default(),
            pending: vec![],
            err: None,
            jobs: Default::default(),
            thrown: None,
            suspended: None,
            depth: 0,
            budget: 2000000,

            clipboard: None,
            storage,
            path,
            dirty: false,
            simulated: std::env::args().any(|a| a == "--check" || a == "--inspect")
                && std::env::var_os("SK_REAL_CLOCK").is_none(),
            now: 0.,
            bridge: Default::default(),
            rng: 0x9e3779b9,
        };
        m.global = m.object(None);
        let proxy = m.native("Proxy");
        m.define_data(m.global, "Proxy", proxy, 2);
        m.red_install()?;
        redjs::webapi::fsutil::set_package_provider(m.red_ctx(), asset);
        // Data entries are templates. Each evaluation creates a distinct object graph.
        for x in &mut m.prog.constants {
            m.literals.push(match x {
                Json::String(s) => m.atoms.intern(std::mem::take(s)),
                _ => U,
            });
        }
        m.atoms.seal();
        for var in std::mem::take(&mut m.prog.vars) {
            let val = if let Some(id) = var.func {
                m.closure(id, vec![])
            } else if var.init == "Uninitialized" {
                ABS
            } else {
                U
            };
            m.vars.insert(var.id, val);
        }
        Ok(m)
    }
    pub(crate) fn alloc_native(
        &mut self,
        mut cell: crate::aot::cell::NativeCell,
    ) -> Result<crate::aot::Value, String> {
        let address = cell.publish();
        let handle = self.alloc(Cell::Aot(cell));
        if handle == U {
            return Err(self
                .err
                .take()
                .unwrap_or_else(|| "Cannot allocate an AOT cell.".into()));
        }
        Ok(self.native_cells.insert(address, handle))
    }
    pub(crate) fn native_cell(&self, address: u64) -> Option<&crate::aot::cell::NativeCell> {
        match self.cell(self.native_cells.live_handle(address)?)? {
            Cell::Aot(cell) => Some(cell),
            _ => None,
        }
    }
    pub(crate) fn native_cell_mut(
        &mut self,
        address: u64,
    ) -> Option<&mut crate::aot::cell::NativeCell> {
        match self.cell_mut(self.native_cells.live_handle(address)?)? {
            Cell::Aot(cell) => Some(cell),
            _ => None,
        }
    }
    pub(crate) fn native_collections(&self) -> u64 {
        (self.gc.majors + self.gc.minors) as u64
    }

    pub(crate) fn native_survived_collection(&self, address: u64) -> bool {
        self.native_cells
            .handle(address)
            .is_some_and(|handle| self.gc.was_marked(handle))
    }

    pub(crate) fn native_charge(&mut self, bytes: usize) {
        self.gc.charge(bytes);
    }
    pub(crate) fn native_store(&mut self, address: u64) {
        if let Some(i) = self.native_cells.handle(address).and_then(idx) {
            self.gc.remember(i);
        }
    }
    pub(crate) fn set_weak_target(&mut self, owner: V, target: V) {
        self.gc.kept.insert(target);
        self.bridge.weak_refs.insert(owner, target);
    }
    pub(crate) fn weak_target(&mut self, owner: V) -> Option<V> {
        let target = *self.bridge.weak_refs.get(&owner)?;
        self.gc.kept.insert(target);
        Some(target)
    }
    fn finish(&mut self) -> Result<(), String> {
        self.gc.checkpoint = true;
        // SAFETY: this is the outermost checkpoint on the owning VM thread.
        unsafe {
            redjs::web::checkpoint(self.red_ctx());
        }
        self.gc.checkpoint = false;
        self.gc.kept.clear();
        if let Some(e) = self.err.take() {
            return Err(e);
        }
        if self.dirty
            && let Some(path) = &self.path
        {
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
            std::fs::write(&tmp, serde_json::to_vec(&self.storage).unwrap())
                .and_then(|_| std::fs::rename(tmp, path))
                .map_err(|e| e.to_string())?;
        }
        self.dirty = false;
        self.budget = 2000000;
        self.end_turn_gc();
        Ok(())
    }
    pub(crate) fn failed(&self) -> bool {
        self.err.is_some()
    }
    pub(crate) fn after_host_wave(&mut self) {
        if !self.simulated {
            bridge::output::advance_realtime();
        }
        self.budget = 2000000;
        self.end_turn_gc();
    }
    pub(crate) fn fail(&mut self, why: impl Into<String>) -> V {
        if self.err.is_none() {
            self.err = Some(why.into());
        }
        U
    }
    fn cell(&self, v: V) -> Option<&Cell> {
        self.heap.get(idx(v)?)?.as_ref()
    }
    // Edits that can grow backing storage go through mutate_cell.
    fn cell_mut(&mut self, v: V) -> Option<&mut Cell> {
        let i = idx(v)?;
        let cell = self.heap.get_mut(i)?.as_mut()?;
        self.gc.remember(i);
        Some(cell)
    }
    fn mutate_cell<R>(&mut self, v: V, edit: impl FnOnce(&mut Cell) -> R) -> Option<R> {
        let cell = self.cell_mut(v)?;
        let before = Collector::bytes(cell);
        let result = edit(cell);
        let growth = Collector::bytes(cell).saturating_sub(before);
        self.gc.charge(growth);
        Some(result)
    }
    pub(crate) fn string(&mut self, s: String) -> V {
        self.alloc(Cell::Str(s))
    }
    pub(crate) fn array(&mut self, xs: Vec<V>) -> V {
        self.alloc(Cell::List(xs))
    }
    fn closure(&mut self, id: usize, caps: Vec<V>) -> V {
        self.alloc(Cell::Func(id, caps, Object::default()))
    }
    fn object(&mut self, proto: Option<V>) -> V {
        self.alloc(Cell::Obj(Object {
            proto,
            ..Default::default()
        }))
    }
    pub(crate) fn items(&self, v: V) -> Option<&Vec<V>> {
        if let Cell::List(xs) | Cell::Typed(xs, _) = self.cell(v)? {
            Some(xs)
        } else {
            None
        }
    }
    pub(crate) fn mutate_items<R>(
        &mut self,
        v: V,
        edit: impl FnOnce(&mut Vec<V>) -> R,
    ) -> Option<R> {
        self.mutate_cell(v, |cell| match cell {
            Cell::List(xs) | Cell::Typed(xs, _) => Some(edit(xs)),
            _ => None,
        })?
    }
    pub(crate) fn items_mut(&mut self, v: V) -> Option<&mut [V]> {
        if let Cell::List(xs) | Cell::Typed(xs, _) = self.cell_mut(v)? {
            Some(xs)
        } else {
            None
        }
    }
    fn isstr(&self, v: V) -> bool {
        self.str_ref(v).is_some()
    }
    fn str_ref(&self, v: V) -> Option<&str> {
        if let Some(Cell::Str(s)) = self.cell(v) {
            Some(s)
        } else {
            self.atoms.get(v)
        }
    }
    pub(crate) fn callable(&self, v: V) -> bool {
        matches!(
            self.cell(v),
            Some(
                Cell::Func(..)
                    | Cell::Host(..)
                    | Cell::Aot(
                        crate::aot::cell::NativeCell::Closure(_)
                            | crate::aot::cell::NativeCell::Method(..)
                            | crate::aot::cell::NativeCell::Bound(_)
                    )
                    | Cell::Native(_)
                    | Cell::Resolver(_)
                    | Cell::Continue(..)
            )
        )
    }
    fn import(&mut self, x: &Json) -> V {
        match x {
            Json::Null => N,
            Json::Bool(b) => boolean(*b),
            Json::Number(n) => num(n.as_f64().unwrap()),
            Json::String(s) => self.string(s.clone()),
            Json::Array(xs) => {
                let v = xs.iter().map(|x| self.import(x)).collect();
                self.array(v)
            }
            Json::Object(map) => {
                let o = self.object(None);
                for (k, v) in map {
                    let v = self.import(v);
                    self.set(o, k, v);
                }
                o
            }
        }
    }
    fn export(&self, v: V, depth: u32) -> Result<Json, String> {
        if depth > 64 {
            return Err("Cyclic or deeply nested JSON value".into());
        }
        Ok(match v {
            N | U | ABS => Json::Null,
            T | F => Json::Bool(v == T),
            _ if numeric(v) => {
                let n = f64::from_bits(v);
                if n.fract() == 0. && n.abs() < 9e15 {
                    Json::from(n as i64)
                } else {
                    Json::from(n)
                }
            }
            _ if self.isstr(v) => Json::String(self.text(v)),
            _ => match self.cell(v) {
                Some(Cell::List(xs)) => Json::Array(
                    xs.iter()
                        .map(|&x| self.export(x, depth + 1))
                        .collect::<Result<_, _>>()?,
                ),
                Some(Cell::Obj(o)) => {
                    let mut map = serde_json::Map::new();
                    for (k, &v) in &o.fields {
                        if !k.starts_with('\0') && v != U && !self.callable(v) {
                            map.insert(k.clone(), self.export(v, depth + 1)?);
                        }
                    }
                    Json::Object(map)
                }
                _ => Json::Null,
            },
        })
    }
    pub(crate) fn text(&self, v: V) -> String {
        self.format(v, 0)
    }
    fn format(&self, v: V, depth: u32) -> String {
        if depth > 24 {
            return String::new();
        }
        match v {
            U | ABS => "undefined".into(),
            N => "null".into(),
            T => "true".into(),
            F => "false".into(),
            _ if numeric(v) => match f64::from_bits(v) {
                0. => "0".into(),
                n if n.is_infinite() => if n > 0. { "Infinity" } else { "-Infinity" }.into(),
                n => n.to_string(),
            },
            _ if let Some(s) = self.str_ref(v) => s.to_owned(),
            _ => match self.cell(v) {
                Some(Cell::List(xs)) => xs
                    .iter()
                    .map(|&x| {
                        if x == U || x == N {
                            String::new()
                        } else {
                            self.format(x, depth + 1)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(","),
                _ => "[object Object]".into(),
            },
        }
    }
    pub(crate) fn number(&self, v: V) -> f64 {
        match v {
            N | F => 0.,
            T => 1.,
            _ if numeric(v) => f64::from_bits(v),
            _ => crate::aot::entry::parse_number(&self.text(v)),
        }
    }
    pub(crate) fn truth(&self, v: V) -> bool {
        match v {
            N | U | ABS | F => false,
            _ if numeric(v) => {
                let x = f64::from_bits(v);
                x != 0. && !x.is_nan()
            }
            _ => self.str_ref(v) != Some(""),
        }
    }
    pub(crate) fn equal(&self, a: V, b: V) -> bool {
        if numeric(a) && numeric(b) {
            return f64::from_bits(a) == f64::from_bits(b);
        }
        if a == b {
            return true;
        }
        let (Some(left), Some(right)) = (self.str_ref(a), self.str_ref(b)) else {
            return false;
        };
        match (self.bridge.strings.get(&a), self.bridge.strings.get(&b)) {
            (Some(l), Some(r)) => l == r,
            (Some(l), None) => l.iter().copied().eq(right.encode_utf16()),
            (None, Some(r)) => r.iter().copied().eq(left.encode_utf16()),
            (None, None) => left == right,
        }
    }
    fn invoke(&mut self, id: usize, arguments: &[V], managed: bool) -> V {
        if self.failed() {
            return U;
        }
        if self.depth >= 96 {
            return self.fail("Maximum call depth exceeded");
        }
        let Some(f) = self.prog.funcs.get(&id) else {
            return self.fail(format!("Missing native entry {id}"));
        };
        let mut frame = vec![U; f.slots];
        let n = arguments.len().min(f.params.len());
        frame[..n].copy_from_slice(&arguments[..n]);
        let offset = f.offset;
        let asynchronous = f.asynchronous;
        let p = if asynchronous { self.promise_new() } else { U };
        self.execute(id, frame, p, offset, managed)
    }
    fn take_exception(&mut self) -> V {
        let message = self.err.take();
        self.pending.clear();
        if let Some(value) = self.thrown.take() {
            value
        } else if let Some(s) = message {
            self.string(s)
        } else {
            U
        }
    }
    pub(crate) fn raise(&mut self, v: V) -> V {
        if !self.failed() {
            self.thrown = Some(v);
            self.fail(self.text(v));
        }
        U
    }
    fn execute(&mut self, id: usize, mut frame: Vec<V>, p: V, offset: usize, managed: bool) -> V {
        let ptr = frame.as_mut_ptr();
        self.gc.frames.push(ActiveFrame {
            id,
            ptr,
            p,
            managed,
            map: 0,
        });
        self.depth += 1;
        let api = self.api.as_ptr();
        // SAFETY: the installed compiler emits a Win64 entry and a matching frame layout for each continuation.
        let result = unsafe {
            let entry: Entry = std::mem::transmute(self.code.0.add(offset));
            entry(self, ptr, api)
        };
        self.depth -= 1;
        let active = self.gc.frames.pop().unwrap();
        if let Some(msg) = self.err.as_mut() {
            msg.push_str(&format!(" in {}", self.prog.funcs[&id].name))
        }
        if p == U {
            return result;
        }
        if self.failed() {
            self.suspended = None;
            let error = self.take_exception();
            self.promise_settle(p, true, error)
        } else if let Some((awaited, slot, resume)) = self.suspended.take() {
            let map = active.map;
            let saved = self.prog.funcs[&id].maps[map]
                .iter()
                .map(|&i| frame[i as usize])
                .collect();
            let wait = self.promise_resolve(awaited);
            let next = std::rc::Rc::new(Continuation {
                id,
                map,
                saved,
                p,
                slot,
                resume,
            });
            let ok = self.alloc(Cell::Continue(next.clone(), false));
            let err = self.alloc(Cell::Continue(next, true));
            self.promise_then(wait, ok, err);
        } else {
            self.promise_settle(p, false, result)
        }
        p
    }
    fn resume(
        &mut self,
        next: std::rc::Rc<Continuation>,
        error: bool,
        value: V,
        managed: bool,
    ) -> V {
        let f = &self.prog.funcs[&next.id];
        self.gc.resumes += 1;
        let mut frame = vec![U; f.slots];
        for (&slot, &v) in f.maps[next.map].iter().zip(next.saved.iter()) {
            frame[slot as usize] = v;
        }
        frame[next.slot] = value;
        if error {
            self.raise(value);
        }
        self.execute(next.id, frame, next.p, next.resume, managed);
        U
    }

    pub(crate) fn call(&mut self, fun: V, this: V, args: &[V]) -> V {
        self.dispatch(fun, this, args, U)
    }
    fn dispatch(&mut self, fun: V, this: V, args: &[V], ctor: V) -> V {
        // A native caller may still have unregistered values on the Rust or redjs stack.
        self.dispatch_inner(fun, this, args, ctor, false)
    }
    fn dispatch_inner(&mut self, fun: V, this: V, args: &[V], ctor: V, managed: bool) -> V {
        if self.failed() {
            return U;
        }
        match self.cell(fun) {
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            Some(Cell::Aot(cell)) if self.callable(fun) => {
                let address = cell.address();
                if ctor == U {
                    crate::aot::entry::dispatch(self, address, this, args)
                } else {
                    crate::aot::entry::construct(self, address, args)
                }
                .unwrap_or_else(|e| self.fail(e))
            }
            Some(Cell::Resolver(r)) => self.resolve_call(*r, args),
            Some(Cell::Continue(c, error)) => self.resume(
                c.clone(),
                *error,
                args.first().copied().unwrap_or(U),
                managed,
            ),
            Some(Cell::Host(f, c, _)) => {
                self.red_call(fun, this, args, ctor, if ctor == U { *f } else { *c })
            }
            Some(Cell::Native(name)) if name == "Proxy" => self.construct_proxy(ctor, args),
            Some(Cell::Native(name)) if name == "Reflect.has" => {
                let [target, key, ..] = *args else {
                    return self.fail("Reflect.has requires an object and a key");
                };
                boolean(self.has_key(target, &self.text(key), false))
            }
            Some(Cell::Native(name)) if name == "Array" => {
                if let [v] = args
                    && numeric(*v)
                {
                    let length = self.number(*v);
                    if !(0.0..=1_000_000.0).contains(&length) || length.fract() != 0.0 {
                        return self.fail("Invalid array length");
                    }
                    self.array(vec![U; length as usize])
                } else {
                    self.array(args.to_vec())
                }
            }
            Some(Cell::Native(name)) => self.builtin(&name.clone(), this, args, managed),
            Some(Cell::Func(fid, caps, _)) => {
                let id = *fid;
                let Some(f) = self.prog.funcs.get(&id) else {
                    return self.fail("Missing closure entry");
                };
                let mut it = caps.iter();
                let mut input = vec![];
                let mut pos = 0;
                let mut rest = false;
                for ty in &f.params {
                    input.push(match ty.as_str() {
                        "Capture" => it.next().copied().unwrap_or(U),
                        "This" => this,
                        "Callee" => fun,
                        "NewTarget" => ctor,
                        "ArgumentCount" => num(args.len() as f64),
                        "Parameter" => {
                            pos += 1;
                            args.get(pos - 1).copied().unwrap_or(U)
                        }
                        "HiddenRest" => {
                            rest = true;
                            U
                        }
                        _ => U,
                    })
                }
                if rest {
                    *input.last_mut().unwrap() = self.array(args[pos.min(args.len())..].to_vec())
                }
                self.invoke(id, &input, managed)
            }
            _ => self.fail(format!("{} is not callable", self.text(fun))),
        }
    }
}

mod maps {
    use super::{boolean, num, Cell, Vm, U, V};

    impl Vm {
        pub(super) fn map_call(&mut self, name: &str, receiver: V, args: &[V]) -> V {
            self.map_method(name, receiver, args, false)
        }

        pub(super) fn map_method(
            &mut self,
            name: &str,
            receiver: V,
            args: &[V],
            managed: bool,
        ) -> V {
            let Some(Cell::Map(entries)) = self.cell(receiver) else {
                return self.fail("Map call requires a Map receiver");
            };
            let key = match args.first().copied().unwrap_or(U) {
                k if k == num(-0.) => num(0.),
                k => k,
            };
            let other = args.get(1).copied().unwrap_or(U);
            match name {
                "get" | "has" | "delete" | "set" => {
                    let at = entries.iter().position(|&(k, _)| {
                        self.equal(k, key) || (!self.equal(k, k) && !self.equal(key, key))
                    });
                    match name {
                        "get" => at.map_or(U, |i| entries[i].1),
                        "has" => boolean(at.is_some()),
                        "delete" => {
                            if let Some(i) = at
                                && let Some(Cell::Map(entries)) = self.cell_mut(receiver)
                            {
                                entries.remove(i);
                            }
                            boolean(at.is_some())
                        }
                        _ => {
                            if at.is_none() && entries.len() >= 1_000_000 {
                                return self.fail("Map exceeds the entry limit");
                            }
                            self.mutate_cell(receiver, |cell| {
                                let Cell::Map(entries) = cell else {
                                    unreachable!()
                                };
                                if let Some(i) = at {
                                    entries[i].1 = other
                                } else {
                                    entries.push((key, other))
                                }
                            });
                            receiver
                        }
                    }
                }
                "clear" => {
                    if let Some(Cell::Map(entries)) = self.cell_mut(receiver) {
                        entries.clear()
                    }
                    U
                }
                "keys" | "values" => {
                    let result = entries
                        .iter()
                        .map(|&(k, v)| if name == "keys" { k } else { v })
                        .collect();
                    self.array(result)
                }
                "entries" => {
                    let pairs = entries
                        .clone()
                        .into_iter()
                        .map(|(k, v)| self.array(vec![k, v]))
                        .collect();
                    self.array(pairs)
                }
                "forEach" => {
                    if !self.callable(key) {
                        return self.fail("Map.forEach needs a callback");
                    }
                    let mut index = 0;
                    loop {
                        let Some(Cell::Map(entries)) = self.cell(receiver) else {
                            return self.fail("Map was released while iterating");
                        };
                        let Some(&(k, v)) = entries.get(index) else {
                            break;
                        };
                        self.scoped_roots(&[key, other, v, k, receiver], |m| {
                            m.dispatch_inner(key, other, &[v, k, receiver], U, managed)
                        });
                        if self.failed() {
                            return U;
                        }
                        let Some(Cell::Map(entries)) = self.cell(receiver) else {
                            return self.fail("Map was released while iterating");
                        };
                        if entries.get(index).map(|p| p.0) != Some(k) {
                            return self.fail(
                                "Deletion of visited entries during Map.forEach is unsupported",
                            );
                        }
                        index += 1;
                    }
                    U
                }
                _ => self.fail(format!("Unsupported Map method {name}")),
            }
        }
    }
}
impl Vm {
    fn complete(&mut self) {
        if let Err(error) = self.finish() {
            eprintln!("Application error: {error}");
            std::process::exit(2)
        }
    }
    pub fn active(&self) -> bool {
        self.red_pending() || self.gc.marking
    }
    pub fn tick(&mut self, ms: f64) -> bool {
        let active = self.red_pending();
        if !self.simulated {
            self.now = ms;
            if !active && self.gc.marking {
                self.mark_slice(false);
            }
            if active {
                self.red_pump();
                self.complete();
            }
            return active;
        }
        let mut turns = 0;
        while self.now < ms && turns < 4096 {
            let deadline = redjs::web::next_work_ms(self.red_ctx()).unwrap_or(ms);
            let next = deadline.clamp(self.now + 0.01, self.now + 16.).min(ms);
            bridge::output::advance(next - self.now);
            self.now = next;
            redjs::web::test_time(Some(next));
            if self.red_pending() {
                self.red_pump();
                self.complete();
            }
            turns += 1;
        }
        active
    }
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }
}

mod inspect {
    use super::*;

    impl Vm {
        pub fn settle_web(&mut self) {
            let start = std::time::Instant::now();
            let mut checked = None;
            loop {
                self.red_pump();
                self.complete();
                if !self.red_pending()
                    && (self.gc.allocated != 0
                        || self.gc.promoted != 0
                        || self.gc.marking
                        || checked != Some(self.gc.resumes))
                {
                    self.collect(true);
                    checked = Some(self.gc.resumes);
                }
                if !self.red_pending()
                    && !self
                        .heap
                        .iter()
                        .any(|c| matches!(c, Some(Cell::Continue(..))))
                {
                    break;
                }
                if self.simulated {
                    self.now += 2.;
                    redjs::web::test_time(Some(self.now));
                }
                if start.elapsed().as_secs() > 15 {
                    panic!("Web API timeout")
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        pub fn stats(&mut self) -> Json {
            serde_json::json!({
                "peak":bridge::output::peak(),"live":self.heap.len()-self.free.len(),
                "timers":redjs::web::timer_count(self.red_ctx()),"collections":self.bridge.gc_count,
                "callbacks":self.bridge.calls,"buffers":self.bridge.buffers.byte_usage(),
                "hostObjects":self.bridge.classes.len(),"gcMicros":self.gc.total.as_micros(),
                "maxPauseMicros":self.gc.longest.as_micros(),"reclaimed":self.gc.reclaimed,
                "threshold":self.gc.threshold,"slots":self.heap.len(),"peakSlots":self.gc.peak_slots,
                "minorCollections":self.gc.minors,"fullCollections":self.gc.majors,
                "audioMajors":self.gc.audio_majors,
                "safepointCollections":self.gc.safepoints,"maxGcDepth":self.gc.max_depth,
                "scannedRoots":self.gc.scanned,"possibleRoots":self.gc.possible,
                "promoted":self.gc.promoted,"oldScans":self.gc.old_scans,
                "minorMicros":self.gc.minor_time.as_micros(),"fullMicros":self.gc.full_time.as_micros(),
                "p99PauseMicros":self.gc.percentile99(),
                "markSlices":self.gc.mark_slices,"marking":self.gc.marking,
                "incrementalCollections":self.gc.incremental,"rescanWrites":self.gc.rescans,
                "promotedBytes":self.gc.promoted_bytes,
                "staticStrings":self.atoms.len(),"staticBytes":self.atoms.byte_len(),
                "typedBytes":self.heap.iter().map(|c| match c { Some(Cell::Typed(xs,_)) => xs.len() * size_of::<V>(), _ => 0 }).sum::<usize>()
            })
        }
    }
}
