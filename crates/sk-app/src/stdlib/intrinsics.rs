//! Synchronous SIMD over native memory and fixed, non-shared typed arrays.

use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;

use sk_intrinsics::{Args, Isa, Op, Reduce};
use sk_runtime::host;
use sk_runtime::redjs::api::HostArgs;
use sk_runtime::redjs::glue::{self, brand, RjsBrandInfo, RjsTaInfo};
use sk_runtime::redjs::webapi::util::*;

use super::memory::{self, Region};
use super::support::*;

mod kernel;

const METHOD: &str = "intrinsics.method";
const SET_CTOR: &str = "intrinsics.Set";
const SET_ADD: &str = "intrinsics.Set.add";

#[derive(Clone, Copy)]
enum Element {
    U8 = 2,
    I32 = 6,
    F32 = 8,
    F64 = 9,
    I64 = 10,
}

use Element::*;

impl Element {
    fn name(self) -> &'static str {
        match self {
            U8 => "Uint8Array",
            I32 => "Int32Array",
            F32 => "Float32Array",
            F64 => "Float64Array",
            I64 => "BigInt64Array",
        }
    }
}

fn signature(op: Op) -> &'static [Element] {
    use Op::*;
    match op {
        AbsF32 | SqrtF32 => &[F32, F32],
        AddF32 | SubF32 | MulF32 | DivF32 => &[F32, F32, F32],
        EqualF32 | GreaterThanF32 | LessThanF32 => &[I32, F32, F32],
        SelectF32 => &[F32, I32, F32, F32],
        FmaF32 | MulAddF32 => &[F32, F32, F32, F32],
        AbsF64 | SqrtF64 => &[F64, F64],
        AddF64 | SubF64 | MulF64 | DivF64 => &[F64, F64, F64],
        EqualF64 | GreaterThanF64 | LessThanF64 => &[I64, F64, F64],
        SelectF64 => &[F64, I64, F64, F64],
        FmaF64 | MulAddF64 => &[F64, F64, F64, F64],
        AddI32 | SubI32 | MulI32 | EqualI32 | GreaterThanI32 | LessThanI32 => &[I32, I32, I32],
        SelectI32 => &[I32, I32, I32, I32],
        ShiftLeftI32 | ShiftRightI32 => &[I32, I32],
        AddSaturateU8 | SubSaturateU8 | AndU8 | OrU8 | XorU8 | AndNotU8 | ShuffleBytes => {
            &[U8, U8, U8]
        }
    }
}

struct Buffers {
    data: [*mut u8; 4],
    bytes: usize,
    regions: [Option<Region>; 4],
}

impl Buffers {
    fn args(&self, shift: u32) -> Args {
        let [dst, a, b, c] = self.data;
        Args {
            dst,
            a,
            b,
            c,
            bytes: self.bytes,
            shift,
        }
    }
}

unsafe fn view(g: *mut c_void, value: u64, element: Element, what: &str) -> Js<(*mut u8, usize)> {
    unsafe {
        let mut info = RjsTaInfo::default();
        if !is_cell(value)
            || glue::rjs_typedarray_info(g, value, &mut info) != glue::OK
            || info.kind != element as u32
        {
            return type_error(
                g,
                &format!("{what}: pass a NativeBuffer or a {}", element.name()),
            );
        }
        if info.detached != 0 {
            host::throw(
                g,
                "InvalidStateError",
                &format!("{what}: the buffer was detached; use a live view"),
            );
            return Err(Thrown);
        }
        let mut meta = RjsBrandInfo::default();
        glue::rjs_brand(g, value, &mut meta);
        if info.shared != 0 || meta.flags & brand::F_RESIZABLE != 0 {
            return type_error(g, &format!("{what}: use a fixed, non-shared ArrayBuffer"));
        }
        // RjsTaInfo counts bytes in u32. The view's raw element count is full-width.
        let width = match element {
            U8 => 1,
            F32 | I32 => 4,
            F64 | I64 => 8,
        };
        if meta.length.checked_mul(width) != Some(u64::from(info.byte_length)) {
            return range_error(g, &format!("{what}: use a view smaller than 4 GiB"));
        }
        Ok((info.data.cast(), info.byte_length as usize))
    }
}

/// Keep native allocations alive and acquire view pointers last. No JS or VM allocations
/// may run between returning these pointers and finishing the operation.
unsafe fn buffers(
    g: *mut c_void,
    args: &HostArgs,
    what: &str,
    types: &[Element],
    unit: usize,
    writes: bool,
    scalars: u8,
) -> Js<Buffers> {
    let mut result = Buffers {
        data: [ptr::null_mut(); 4],
        bytes: 0,
        regions: [const { None }; 4],
    };
    unsafe {
        for (i, region) in result.regions[..types.len()].iter_mut().enumerate() {
            if scalars & (1 << i) == 0 {
                *region = memory::region_of(g, args.arg(i as u32).0, &what)?;
            }
        }
        for (i, &ty) in types.iter().enumerate() {
            if scalars & (1 << i) != 0 {
                continue;
            }
            let (at, len) = match &result.regions[i] {
                Some(region) => (region.ptr(), region.len()),
                None => view(g, args.arg(i as u32).0, ty, what)?,
            };
            if i == 0 {
                if !len.is_multiple_of(unit) {
                    return range_error(
                        g,
                        &format!("{what}: byte lengths must be multiples of {unit}"),
                    );
                }
                result.bytes = len;
            } else if len != result.bytes {
                return range_error(
                    g,
                    &format!("{what}: all buffers must have the same byte length"),
                );
            } else if writes
                && at != result.data[0]
                && at.addr().abs_diff(result.data[0].addr()) < len
            {
                return range_error(
                    g,
                    &format!("{what}: the destination must match an input exactly or be disjoint"),
                );
            }
            result.data[i] = at;
        }
    }
    Ok(result)
}

#[derive(Clone, Copy)]
enum Method {
    Map(Op),
    Fold(Reduce),
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Self::Map(op) => op.name(),
            Self::Fold(Reduce::SumF32) => "sumF32",
            Self::Fold(Reduce::DotF32) => "dotF32",
            Self::Fold(Reduce::MinF32) => "minF32",
            Self::Fold(Reduce::MaxF32) => "maxF32",
            Self::Fold(Reduce::SumF64) => "sumF64",
            Self::Fold(Reduce::DotF64) => "dotF64",
            Self::Fold(Reduce::MinF64) => "minF64",
            Self::Fold(Reduce::MaxF64) => "maxF64",
        }
    }

    fn arity(self) -> u32 {
        match self {
            Self::Map(Op::ShiftLeftI32 | Op::ShiftRightI32) => 3,
            Self::Map(op) => 1 + op.inputs() as u32,
            Self::Fold(Reduce::DotF32 | Reduce::DotF64) => 2,
            Self::Fold(_) => 1,
        }
    }
}

fn methods() -> &'static [(Isa, Method)] {
    static METHODS: OnceLock<Vec<(Isa, Method)>> = OnceLock::new();
    METHODS.get_or_init(|| {
        let mut list = Vec::new();
        for isa in [Isa::Auto].into_iter().chain(Isa::ALL) {
            for op in Op::ALL.into_iter().filter(|&op| isa.supports(op)) {
                list.push((isa, Method::Map(op)));
            }
            for (addition, folds) in [
                (
                    Op::AddF32,
                    [
                        Reduce::SumF32,
                        Reduce::DotF32,
                        Reduce::MinF32,
                        Reduce::MaxF32,
                    ],
                ),
                (
                    Op::AddF64,
                    [
                        Reduce::SumF64,
                        Reduce::DotF64,
                        Reduce::MinF64,
                        Reduce::MaxF64,
                    ],
                ),
            ] {
                if isa.supports(addition) {
                    list.extend(folds.map(|op| (isa, Method::Fold(op))));
                }
            }
        }
        list
    })
}

std_fn!(fn execute(g, args) {
    let id = slot_get(g, args.callee().0, METHOD);
    let Some(&(isa, method)) = dec_f64(id).and_then(|i| methods().get(i as usize)) else {
        return type_error(g, "Use a method from skathi:intrinsics");
    };
    if !isa.is_supported() {
        host::throw(g, "NotSupportedError", &format!("{} is unavailable on this processor; use Simd.{} instead", isa.export(), method.name()));
        return Err(Thrown);
    }
    let what = method.name();
    match method {
        Method::Map(op) => {
            let mut shift = 0;
            if matches!(op, Op::ShiftLeftI32 | Op::ShiftRightI32) {
                let Some(n) = dec_f64(args.arg(2).0) else {
                    return type_error(g, &format!("{what}: pass a numeric shift count"));
                };
                if n.fract() != 0.0 || !(0.0..=31.0).contains(&n) {
                    return range_error(g, &format!("{what}: the shift count must be an integer from 0 to 31"));
                }
                shift = n as u32;
            }
            let values = buffers(g, &args, what, signature(op), op.unit(), true, 0)?;
            // SAFETY: all operands are live, equally long and overlap only for in-place operations.
            sk_intrinsics::run(isa, op, values.args(shift));
            Ok(UNDEF)
        }
        Method::Fold(op) => {
            let element = if op.unit() == 8 { F64 } else { F32 };
            let values = buffers(g, &args, what, &[element; 2][..method.arity() as usize], op.unit(), false, 0)?;
            // SAFETY: both sources are held and checked, with a second required only for a dot product.
            let value = sk_intrinsics::reduce(isa, op, values.data[0], values.data[1], values.bytes);
            Ok(enc_f64(if value.is_nan() { f64::NAN } else { value }))
        }
    }
});

std_fn!(fn supports(g, args) {
    let name = string(g, args.arg(0).0, "Cpu.supports: feature")?;
    Ok(enc_bool(Isa::ALL.into_iter().any(|isa| name == isa.name() && isa.is_supported())))
});

// Freezing a Set leaves its contents mutable. Hand each reader its own snapshot.
std_fn!(fn features(g, args) {
    let getter = args.callee().0;
    let ctor = slot_get(g, getter, SET_CTOR);
    let add = slot_get(g, getter, SET_ADD);
    let mut set = UNDEF;
    match glue::rjs_construct(g, ctor, ptr::null(), 0, &mut set) {
        glue::OK => {}
        glue::EXCEPTION => {
            glue::rjs_throw(g, set);
            return Err(Thrown);
        }
        _ => return type_error(g, "Cpu.features: cannot create a Set; use Cpu.supports instead"),
    }
    for isa in Isa::ALL.into_iter().filter(|isa| isa.is_supported()) {
        call(g, add, set, &[js_string(g, isa.name())]).map_err(|error| {
            glue::rjs_throw(g, error);
            Thrown
        })?;
    }
    Ok(set)
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        let cpu = namespace(g, "Cpu", &[("supports", 1, supports)]);
        define(g, cpu, "arch", js_string(g, super::ARCH), 0);
        let getter = make_fn(g, "get features", 0, features);
        let set = get(g, host::global(g), "Set");
        slot_set(g, getter, SET_CTOR, set);
        slot_set(g, getter, SET_ADD, get(g, get(g, set, "prototype"), "add"));
        glue::rjs_define_accessor(g, cpu, key(g, "features"), getter, UNDEF, 0);
        define(g, module, "Cpu", super::frozen(g, cpu), 0);
        for isa in [Isa::Auto].into_iter().chain(Isa::ALL) {
            let object = namespace(g, isa.export(), &[]);
            if isa == Isa::Auto {
                kernel::install(g, object);
            } else {
                let bytes = if matches!(isa, Isa::Avx | Isa::Avx2 | Isa::Fma) {
                    32
                } else {
                    16
                };
                define(g, object, "isSupported", enc_bool(isa.is_supported()), 0);
                for (key, width) in [
                    ("vectorBytes", 1),
                    ("lanesU8", 1),
                    ("lanesI32", 4),
                    ("lanesF32", 4),
                    ("lanesF64", 8),
                ] {
                    define(g, object, key, enc_i32(bytes / width), 0);
                }
            }
            for (index, &(level, method)) in methods().iter().enumerate() {
                if isa == level {
                    let f = make_fn(g, method.name(), method.arity(), execute);
                    slot_set(g, f, METHOD, enc_i32(index as i32));
                    define(g, object, method.name(), f, 2);
                }
            }
            define(g, module, isa.export(), super::frozen(g, object), 0);
        }
        define(g, std, "intrinsics", super::frozen(g, module), 1 | 4);
    }
}
