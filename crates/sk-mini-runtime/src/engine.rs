mod atoms;
mod bridge;
use crate::aot::{cell::NativeCell, entry::bigint};
pub use bridge::buffers::{retain_external, retained_array_buffer, BufferCharge};
pub use bridge::script_runtime;
use serde::Deserialize;
use serde_json::Value as Json;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashMap},
    path::PathBuf,
};
mod gc;
#[cfg_attr(unix, path = "engine/image_unix.rs")]
mod image;
mod ops;
use gc::{ActiveFrame, Collector};
pub(crate) use image::Image;
mod promises;
pub(crate) use promises::{Group, PromiseFn};
struct Continuation {
    id: usize,
    map: usize,
    saved: Box<[V]>,
    p: V,
    slot: usize,
    resume: usize,
}
mod stdlib;
#[cfg(all(test, feature = "gc-profile"))]
mod storage_bench;
pub type V = u64;
pub(crate) const SYMBOL_TO_PRIMITIVE: &str = "\0s4";
const TAG: u64 = 0x7ff9000000000000;
pub const U: V = TAG;
pub const N: V = TAG + 1;
const F: V = TAG + 2;
const T: V = TAG + 3;
const ABS: V = TAG + 4;
pub(crate) const BASE: V = TAG + 16;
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
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn VirtualAlloc(addr: *mut u8, len: usize, kind: u32, protect: u32) -> *mut u8;
    fn VirtualProtect(addr: *mut u8, len: usize, protect: u32, old: *mut u32) -> i32;
    pub(crate) fn VirtualFree(addr: *mut u8, len: usize, kind: u32) -> i32;
    fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
}

pub(crate) fn stack_limits() -> (usize, usize) {
    #[cfg(windows)]
    {
        let (mut low, mut high) = (0, 0);
        // SAFETY: both pointers are writable for the duration of the call.
        unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
        (low, high)
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: pthread_self identifies the live thread querying its own stack.
        unsafe {
            let thread = libc::pthread_self();
            let high = libc::pthread_get_stackaddr_np(thread).addr();
            (high - libc::pthread_get_stacksize_np(thread), high)
        }
    }
    #[cfg(target_os = "linux")]
    {
        thread_local! {
            static LIMITS: (usize, usize) = linux_stack_limits();
        }
        LIMITS.with(|limits| *limits)
    }
}

#[cfg(target_os = "linux")]
fn linux_stack_limits() -> (usize, usize) {
    let mut attr = std::mem::MaybeUninit::uninit();
    let (mut base, mut len) = (std::ptr::null_mut(), 0);
    // SAFETY: query this thread's live stack and destroy only initialized attributes.
    unsafe {
        if libc::pthread_getattr_np(libc::pthread_self(), attr.as_mut_ptr()) != 0 {
            return (0, 0);
        }
        let result = libc::pthread_attr_getstack(attr.as_ptr(), &mut base, &mut len);
        libc::pthread_attr_destroy(attr.as_mut_ptr());
        if result != 0 {
            return (0, 0);
        }
    }
    (base.addr(), base.addr() + len)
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

struct HostProperties {
    name: V,
    arity: u32,
    object: OnceCell<Box<Object>>,
}

impl HostProperties {
    fn get(&self) -> &Object {
        self.object.get_or_init(|| {
            let mut object = Box::<Object>::default();
            for (key, value) in [("name", self.name), ("length", num(self.arity.into()))] {
                object.fields.insert(key.into(), value);
                object.attrs.insert(key.into(), 3);
            }
            object
        })
    }

    fn get_mut(&mut self) -> &mut Object {
        self.get();
        self.object.get_mut().unwrap()
    }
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
    Host(usize, usize, HostProperties),
    Promise(promises::PromiseState),
    PromiseFn(PromiseFn),
    Continue(std::rc::Rc<Continuation>, bool),
    Str(String),
    Obj(Box<Object>),
    List(Vec<V>),
    Func(usize, Vec<V>, Box<Object>),
    Native(String),
    Iter(V, usize, IterMode),
    Map(Vec<(V, V)>),
    Typed,
}
const _: () = assert!(size_of::<Option<Cell>>() <= 72);

impl Cell {
    fn host(call: usize, ctor: usize, name: V, arity: u32) -> Self {
        Self::Host(
            call,
            ctor,
            HostProperties {
                name,
                arity,
                object: OnceCell::new(),
            },
        )
    }

    fn object(&self) -> Option<&Object> {
        match self {
            Self::Obj(o) | Self::Func(_, _, o) => Some(o),
            Self::Host(_, _, props) => Some(props.get()),
            _ => None,
        }
    }
    fn object_mut(&mut self) -> Option<&mut Object> {
        match self {
            Self::Obj(o) | Self::Func(_, _, o) => Some(o),
            Self::Host(_, _, props) => Some(props.get_mut()),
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
    #[cfg_attr(feature = "gc-profile", track_caller)]
    pub(crate) fn alloc_native(
        &mut self,
        cell: crate::aot::cell::NativeCell,
    ) -> Result<crate::aot::Value, String> {
        // Generated string truth tests compare the cell address with the realm's empty string.
        let empty = cell.is_empty_string();
        if empty && let Some(value) = &self.native_cells.empty_string {
            return Ok(value.clone());
        }
        let (address, handle) = self.publish_native(cell)?;
        let value = self.native_cells.insert(address, handle);
        if empty {
            self.native_cells.empty_string = Some(value.clone());
        }
        Ok(value)
    }
    #[cfg_attr(feature = "gc-profile", track_caller)]
    pub(crate) fn alloc_image_cell(&mut self, cell: NativeCell) -> Result<u64, String> {
        if cell.is_empty_string() {
            return self.alloc_native(cell).map(|value| value.bits);
        }
        // A temporary in image code needs a handle. Only values exported to Rust need root tokens.
        let (address, handle) = self.publish_native(cell)?;
        self.native_cells.insert_unrooted(address, handle);
        Ok(address)
    }
    #[cfg_attr(feature = "gc-profile", track_caller)]
    fn publish_native(
        &mut self,
        mut cell: crate::aot::cell::NativeCell,
    ) -> Result<(u64, V), String> {
        let address = cell.publish();
        let handle = self.alloc(Cell::Aot(cell));
        if handle == U {
            return Err(self
                .err
                .take()
                .unwrap_or_else(|| "Cannot allocate an AOT cell.".into()));
        }
        Ok((address, handle))
    }
    pub(crate) fn native_cell(&self, address: u64) -> Option<&crate::aot::cell::NativeCell> {
        let index = self.native_cells.live_index(address)?;
        match self.heap.get(index)?.as_ref()? {
            Cell::Aot(cell) => Some(cell),
            _ => None,
        }
    }
    pub(crate) fn native_cell_mut(
        &mut self,
        address: u64,
    ) -> Option<&mut crate::aot::cell::NativeCell> {
        let index = self.native_cells.live_index(address)?;
        match self.cell_mut_at(index)? {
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
        self.cell_mut_at(idx(v)?)
    }
    fn cell_mut_at(&mut self, i: usize) -> Option<&mut Cell> {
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
    #[cfg_attr(feature = "gc-profile", track_caller)]
    pub(crate) fn string(&mut self, s: String) -> V {
        self.alloc(Cell::Str(s))
    }
    #[cfg_attr(feature = "gc-profile", track_caller)]
    pub(crate) fn array(&mut self, xs: Vec<V>) -> V {
        self.alloc(Cell::List(xs))
    }
    fn closure(&mut self, id: usize, caps: Vec<V>) -> V {
        self.alloc(Cell::Func(id, caps, Box::default()))
    }
    #[cfg_attr(feature = "gc-profile", track_caller)]
    fn object(&mut self, proto: Option<V>) -> V {
        self.alloc(Cell::Obj(Box::new(Object {
            proto,
            ..Default::default()
        })))
    }
    pub(crate) fn items(&self, v: V) -> Option<&Vec<V>> {
        if let Cell::List(xs) = self.cell(v)? {
            Some(xs)
        } else {
            None
        }
    }
    pub(crate) fn sequence_len(&self, v: V) -> Option<usize> {
        match self.cell(v)? {
            Cell::List(xs) => Some(xs.len()),
            Cell::Typed => self.typed_len(v),
            _ => None,
        }
    }
    pub(crate) fn sequence_item(&mut self, v: V, i: usize) -> Option<V> {
        match self.cell(v)? {
            Cell::List(xs) => xs.get(i).copied(),
            Cell::Typed => self.typed_get(v, i),
            _ => None,
        }
    }
    pub(crate) fn sequence_snapshot(&mut self, v: V) -> Option<Vec<V>> {
        match self.cell(v)? {
            Cell::List(xs) => Some(xs.clone()),
            Cell::Typed => (0..self.typed_len(v)?)
                .map(|i| self.typed_get(v, i))
                .collect(),
            _ => None,
        }
    }
    pub(crate) fn mutate_items<R>(
        &mut self,
        v: V,
        edit: impl FnOnce(&mut Vec<V>) -> R,
    ) -> Option<R> {
        self.mutate_cell(v, |cell| match cell {
            Cell::List(xs) => Some(edit(xs)),
            _ => None,
        })?
    }
    pub(crate) fn items_mut(&mut self, v: V) -> Option<&mut [V]> {
        if let Cell::List(xs) = self.cell_mut(v)? {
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
        match self.cell(v) {
            Some(Cell::Aot(cell)) => cell.callable(),
            Some(
                Cell::Func(..)
                | Cell::Host(..)
                | Cell::Native(_)
                | Cell::PromiseFn(_)
                | Cell::Continue(..),
            ) => true,
            _ => false,
        }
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
                Some(Cell::Aot(NativeCell::BigInt(words))) => bigint::read(words).to_string(),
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
            _ if let Some(Cell::Aot(NativeCell::BigInt(words))) = self.cell(v) => {
                !bigint::is_zero(words)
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
        if let (Some(Cell::Aot(NativeCell::BigInt(x))), Some(Cell::Aot(NativeCell::BigInt(y)))) =
            (self.cell(a), self.cell(b))
        {
            return bigint::equal(x, y);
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
            Some(Cell::Aot(cell)) if self.callable(fun) => {
                let address = cell.address();
                if ctor == U {
                    crate::aot::entry::dispatch(self, address, this, args)
                } else {
                    crate::aot::entry::construct(self, address, args)
                }
                .unwrap_or_else(|e| self.fail(e))
            }
            Some(Cell::PromiseFn(f)) => self.promise_fn_call(fun, *f, args),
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

mod maps;
impl Vm {
    fn complete(&mut self) {
        if let Err(error) = self.finish() {
            eprintln!("Application error: {error}");
            std::process::exit(2)
        }
    }
    pub fn active(&self) -> bool {
        self.red_pending() || self.gc_in_progress()
    }
    pub fn tick(&mut self, ms: f64) -> bool {
        let active = self.red_pending();
        if !active && self.gc_in_progress() {
            self.end_turn_gc();
        }
        if !self.simulated {
            self.now = ms;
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

mod inspect;
