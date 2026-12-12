use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use sk_intrinsics::kernel::{Constants, Fold, Kernel, Lane, Step, MAX_STEPS};
use sk_intrinsics::Op;
use sk_runtime::redjs::api::HostArgs;
use sk_runtime::redjs::ffi::{redjs_protect, redjs_unprotect};
use sk_runtime::redjs::glue;
use sk_runtime::redjs::webapi::util::*;

use super::super::support::*;
use super::{buffers, Buffers, Element, F32, F64, I32};

#[derive(Default)]
struct Graph {
    code: Vec<Step>,
    constants: Constants,
    fold: Option<Fold>,
}

#[derive(Clone)]
struct Expr {
    lane: Lane,
    graph: Arc<Mutex<Option<Graph>>>,
    slot: usize,
}

host_state!(float_expr, new_float_expr, Expr, FLOAT_EXPR, "F32Expr");
host_state!(double_expr, new_double_expr, Expr, DOUBLE_EXPR, "F64Expr");
host_state!(int_expr, new_int_expr, Expr, INT_EXPR, "I32Expr");
host_state!(mask, new_mask, Expr, MASK, "MaskExpr");
host_state!(terminal, new_terminal, Expr, TERMINAL, "ReductionExpr");
host_state!(
    float_reduction,
    new_float_reduction,
    Arc<Kernel>,
    FLOAT_REDUCTION,
    "ReductionF32"
);
host_state!(
    double_reduction,
    new_double_reduction,
    Arc<Kernel>,
    DOUBLE_REDUCTION,
    "ReductionF64"
);
host_state!(
    int_reduction,
    new_int_reduction,
    Arc<Kernel>,
    INT_REDUCTION,
    "ReductionI32"
);
host_state!(
    float_kernel,
    new_float_kernel,
    Arc<Kernel>,
    FLOAT_KERNEL,
    "KernelF32"
);
host_state!(
    double_kernel,
    new_double_kernel,
    Arc<Kernel>,
    DOUBLE_KERNEL,
    "KernelF64"
);
host_state!(
    int_kernel,
    new_int_kernel,
    Arc<Kernel>,
    INT_KERNEL,
    "KernelI32"
);

unsafe fn value<'a>(g: *mut c_void, lane: Lane, raw: u64) -> Js<&'a Expr> {
    unsafe {
        match lane {
            Lane::F32 => Ok(float_expr(g, raw)?),
            Lane::F64 => Ok(double_expr(g, raw)?),
            Lane::I32 => Ok(int_expr(g, raw)?),
        }
    }
}

unsafe fn new_value(g: *mut c_void, expression: Expr) -> u64 {
    unsafe {
        match expression.lane {
            Lane::F32 => new_float_expr(g, expression),
            Lane::F64 => new_double_expr(g, expression),
            Lane::I32 => new_int_expr(g, expression),
        }
    }
}

unsafe fn scalar(g: *mut c_void, lane: Lane, n: f64) -> Js<u64> {
    match lane {
        Lane::F32 if (n as f32).is_finite() => Ok(u64::from((n as f32).to_bits())),
        Lane::F64 if n.is_finite() => Ok(n.to_bits()),
        Lane::F64 => unsafe { range_error(g, "SIMD kernel: pass a finite f64 number") },
        Lane::I32 if n.fract() == 0.0 && (i32::MIN as f64..=i32::MAX as f64).contains(&n) => {
            Ok(u64::from(n as i32 as u32))
        }
        Lane::F32 => unsafe {
            range_error(
                g,
                "SIMD kernel: pass a number that stays finite when rounded to f32",
            )
        },
        Lane::I32 => unsafe {
            range_error(
                g,
                "SIMD kernel: pass an integer from -2147483648 to 2147483647",
            )
        },
    }
}

unsafe fn append(
    g: *mut c_void,
    args: HostArgs,
    first: Expr,
    op: Option<Op>,
    fold: Option<Fold>,
) -> Js<u64> {
    unsafe {
        let arity = op.map_or(1, Op::inputs);
        if args.argc() as usize != arity - 1 {
            return type_error(
                g,
                "SIMD kernel: check the number of operands for this operation",
            );
        }
        let mut operands = [first.slot, 0, 0];
        let mut literals = [None; 2];
        for (i, slot) in operands[1..arity].iter_mut().enumerate() {
            let raw = args.arg(i as u32).0;
            if let Some(n) = dec_f64(raw) {
                literals[i] = Some(scalar(g, first.lane, n)?);
                continue;
            }
            let other = value(g, first.lane, raw)?;
            if !Arc::ptr_eq(&first.graph, &other.graph) {
                return type_error(g, "SIMD kernel: use expressions from the same kernel");
            }
            *slot = other.slot;
        }

        let mut graph = first.graph.lock().unwrap();
        let Some(active) = graph.as_mut() else {
            drop(graph);
            return type_error(
                g,
                "SIMD kernel: build expressions inside the kernel callback",
            );
        };
        if active.fold.is_some() {
            drop(graph);
            return type_error(
                g,
                "SIMD kernel: return the reduction as the final operation",
            );
        }
        if active.code.len() == MAX_STEPS {
            drop(graph);
            return range_error(g, "SIMD kernel: use at most 64 operations in one kernel");
        }
        let mut slot = first.slot;
        if let Some(op) = op {
            for (operand, literal) in operands[1..].iter_mut().zip(literals) {
                if let Some(bits) = literal {
                    let Some(id) = active.constants.intern(bits) else {
                        drop(graph);
                        return range_error(g, "SIMD kernel: use at most 16 distinct constants");
                    };
                    *operand = id;
                }
            }
            slot = 3 + active.code.len();
            active.code.push(Step { op, args: operands });
        }
        active.fold = fold;
        drop(graph);
        let expression = Expr { slot, ..first };
        Ok(if fold.is_some() {
            new_terminal(g, expression)
        } else if op.is_some_and(Op::is_comparison) {
            new_mask(g, expression)
        } else {
            new_value(g, expression)
        })
    }
}

macro_rules! operation {
    ($name:ident, $receiver:ident, $op:ident) => {
        std_fn!(fn $name(g, args) {
            let first = $receiver(g, args.this().0)?.clone();
            append(g, args, first, Some(Op::$op), None)
        });
    };
}

operation!(add, float_expr, AddF32);
operation!(sub, float_expr, SubF32);
operation!(mul, float_expr, MulF32);
operation!(div, float_expr, DivF32);
operation!(abs, float_expr, AbsF32);
operation!(sqrt, float_expr, SqrtF32);
operation!(fma, float_expr, FmaF32);
operation!(equal, float_expr, EqualF32);
operation!(greater, float_expr, GreaterThanF32);
operation!(less, float_expr, LessThanF32);
operation!(add_double, double_expr, AddF64);
operation!(sub_double, double_expr, SubF64);
operation!(mul_double, double_expr, MulF64);
operation!(div_double, double_expr, DivF64);
operation!(abs_double, double_expr, AbsF64);
operation!(sqrt_double, double_expr, SqrtF64);
operation!(fma_double, double_expr, FmaF64);
operation!(equal_double, double_expr, EqualF64);
operation!(greater_double, double_expr, GreaterThanF64);
operation!(less_double, double_expr, LessThanF64);
operation!(add_int, int_expr, AddI32);
operation!(sub_int, int_expr, SubI32);
operation!(mul_int, int_expr, MulI32);
operation!(equal_int, int_expr, EqualI32);
operation!(greater_int, int_expr, GreaterThanI32);
operation!(less_int, int_expr, LessThanI32);

macro_rules! terminal_operation {
    ($name:ident, $receiver:ident, $fold:ident, $product:expr) => {
        std_fn!(fn $name(g, args) {
            let first = $receiver(g, args.this().0)?.clone();
            append(g, args, first, $product, Some(Fold::$fold))
        });
    };
}

terminal_operation!(sum, float_expr, SumF32, None);
terminal_operation!(min, float_expr, MinF32, None);
terminal_operation!(max, float_expr, MaxF32, None);
terminal_operation!(dot, float_expr, SumF32, Some(Op::MulF32));
terminal_operation!(sum_double, double_expr, SumF64, None);
terminal_operation!(min_double, double_expr, MinF64, None);
terminal_operation!(max_double, double_expr, MaxF64, None);
terminal_operation!(dot_double, double_expr, SumF64, Some(Op::MulF64));
terminal_operation!(sum_int, int_expr, SumI32, None);
terminal_operation!(min_int, int_expr, MinI32, None);
terminal_operation!(max_int, int_expr, MaxI32, None);
terminal_operation!(dot_int, int_expr, SumI32, Some(Op::MulI32));

std_fn!(fn select(g, args) {
    let first = mask(g, args.this().0)?.clone();
    let op = match first.lane {
        Lane::F32 => Op::SelectF32,
        Lane::F64 => Op::SelectF64,
        Lane::I32 => Op::SelectI32,
    };
    append(g, args, first, Some(op), None)
});

unsafe fn new_kernel(g: *mut c_void, plan: Kernel) -> u64 {
    unsafe {
        match (plan.lane(), plan.fold()) {
            (Lane::F32, None) => new_float_kernel(g, Arc::new(plan)),
            (Lane::F64, None) => new_double_kernel(g, Arc::new(plan)),
            (Lane::I32, None) => new_int_kernel(g, Arc::new(plan)),
            (Lane::F32, Some(_)) => new_float_reduction(g, Arc::new(plan)),
            (Lane::F64, Some(_)) => new_double_reduction(g, Arc::new(plan)),
            (Lane::I32, Some(_)) => new_int_reduction(g, Arc::new(plan)),
        }
    }
}

unsafe fn build(g: *mut c_void, args: HostArgs, lane: Lane) -> Js<u64> {
    unsafe {
        let callback = args.arg(0).0;
        if args.argc() != 1 || kind(g, callback) != KIND_FUNCTION {
            return type_error(
                g,
                "SIMD kernel: pass a function returning a numeric expression",
            );
        }
        let graph = Arc::new(Mutex::new(Some(Graph::default())));
        let inputs = [0, 1, 2].map(|slot| {
            let value = new_value(
                g,
                Expr {
                    lane,
                    graph: graph.clone(),
                    slot,
                },
            );
            redjs_protect(g, value);
            value
        });
        let result = call(g, callback, UNDEF, &inputs);
        let Graph {
            code,
            fold,
            constants,
        } = graph.lock().unwrap().take().unwrap();
        for input in inputs {
            redjs_unprotect(g, input);
        }
        let raw = result.map_err(|exception| {
            glue::rjs_throw(g, exception);
            Thrown
        })?;
        let expression = if fold.is_some() {
            &*terminal(g, raw)?
        } else {
            value(g, lane, raw)?
        };
        if !Arc::ptr_eq(&graph, &expression.graph) {
            return type_error(
                g,
                "SIMD kernel: return an expression made from this kernel's inputs",
            );
        }
        let plan = Kernel::compile_plan(lane, fold, code, expression.slot, constants);
        let Some(plan) = plan else {
            return type_error(
                g,
                "SIMD kernel: return a numeric expression built from the inputs",
            );
        };
        Ok(new_kernel(g, plan))
    }
}

std_fn!(fn build_float(g, args) { build(g, args, Lane::F32) });
std_fn!(fn build_double(g, args) { build(g, args, Lane::F64) });
std_fn!(fn build_int(g, args) { build(g, args, Lane::I32) });

std_fn!(fn from_plan(g, args) {
    let encoded = string(g, args.arg(0).0, "SIMD kernel plan")?;
    #[cfg(sk_aot_kernels)]
    if let Some(plan) = crate::native_aot::kernels::lookup(&encoded) {
        return Ok(new_kernel(g, plan));
    }
    let Some(plan) = Kernel::decode(&encoded) else {
        return type_error(g, "Invalid SIMD kernel plan. Rebuild the app for this host.");
    };
    Ok(new_kernel(g, plan))
});

unsafe fn arguments(
    g: *mut c_void,
    args: &HostArgs,
    what: &str,
    element: Element,
    plan: &Kernel,
) -> Js<(Buffers, [Option<u64>; 2])> {
    let writes = plan.fold().is_none();
    let first = usize::from(writes);
    let required = first + plan.inputs();
    let mut scalars = [None; 2];
    let mut skip = 0;
    unsafe {
        for at in first + 1..args.argc() as usize {
            if let Some(n) = dec_f64(args.arg(at as u32).0) {
                let bits = scalar(g, plan.lane(), n)?;
                if at < required {
                    scalars[at - first - 1] = Some(bits);
                    skip |= 1 << at;
                }
            }
        }
        let values = buffers(
            g,
            args,
            what,
            &[element; 4][..required],
            plan.lane().unit(),
            writes,
            skip,
        )?;
        Ok((values, scalars))
    }
}

unsafe fn run(g: *mut c_void, args: HostArgs, plan: Arc<Kernel>) -> Js<u64> {
    let (what, element) = match plan.lane() {
        Lane::F32 => ("KernelF32.run", F32),
        Lane::F64 => ("KernelF64.run", F64),
        Lane::I32 => ("KernelI32.run", I32),
    };
    if args.argc() > 4 {
        return unsafe {
            type_error(
                g,
                "SIMD kernel: pass a destination and at most three inputs",
            )
        };
    }
    let (values, scalars) = unsafe { arguments(g, &args, what, element, &plan)? };
    // SAFETY: all input and output ranges were checked before the first write.
    unsafe { plan.run_with(values.args(0), scalars) };
    Ok(UNDEF)
}

std_fn!(fn run_float(g, args) {
    let plan = Arc::clone(float_kernel(g, args.this().0)?);
    run(g, args, plan)
});
std_fn!(fn run_double(g, args) {
    let plan = Arc::clone(double_kernel(g, args.this().0)?);
    run(g, args, plan)
});
std_fn!(fn run_int(g, args) {
    let plan = Arc::clone(int_kernel(g, args.this().0)?);
    run(g, args, plan)
});

unsafe fn reduce(g: *mut c_void, args: HostArgs, plan: Arc<Kernel>) -> Js<u64> {
    let (what, element) = match plan.lane() {
        Lane::F32 => ("ReductionF32.run", F32),
        Lane::F64 => ("ReductionF64.run", F64),
        Lane::I32 => ("ReductionI32.run", I32),
    };
    if args.argc() as usize != plan.inputs() {
        return unsafe {
            type_error(
                g,
                &format!(
                    "{what}: pass exactly {} and omit the destination",
                    match plan.inputs() {
                        1 => "one input",
                        2 => "two inputs",
                        _ => "three inputs",
                    }
                ),
            )
        };
    }
    let (values, scalars) = unsafe { arguments(g, &args, what, element, &plan)? };
    let [a, b, c, _] = values.data;
    // SAFETY: the live read-only ranges have equal lengths and whole elements.
    let result = unsafe { plan.reduce_with([a, b, c], values.bytes, scalars) };
    Ok(enc_f64(if result.is_nan() { f64::NAN } else { result }))
}

std_fn!(fn reduce_float(g, args) {
    let plan = Arc::clone(float_reduction(g, args.this().0)?);
    reduce(g, args, plan)
});
std_fn!(fn reduce_double(g, args) {
    let plan = Arc::clone(double_reduction(g, args.this().0)?);
    reduce(g, args, plan)
});
std_fn!(fn reduce_int(g, args) {
    let plan = Arc::clone(int_reduction(g, args.this().0)?);
    reduce(g, args, plan)
});

pub(super) unsafe fn install(g: *mut c_void, simd: u64) {
    type Methods = &'static [(&'static str, u32, HostFn)];
    const CLASSES: &[(&str, Methods)] = &[
        (
            "F32Expr",
            &[
                ("add", 1, add),
                ("sub", 1, sub),
                ("mul", 1, mul),
                ("div", 1, div),
                ("abs", 0, abs),
                ("sqrt", 0, sqrt),
                ("fma", 2, fma),
                ("equal", 1, equal),
                ("greaterThan", 1, greater),
                ("lessThan", 1, less),
                ("sum", 0, sum),
                ("min", 0, min),
                ("max", 0, max),
                ("dot", 1, dot),
            ],
        ),
        (
            "F64Expr",
            &[
                ("add", 1, add_double),
                ("sub", 1, sub_double),
                ("mul", 1, mul_double),
                ("div", 1, div_double),
                ("abs", 0, abs_double),
                ("sqrt", 0, sqrt_double),
                ("fma", 2, fma_double),
                ("equal", 1, equal_double),
                ("greaterThan", 1, greater_double),
                ("lessThan", 1, less_double),
                ("sum", 0, sum_double),
                ("min", 0, min_double),
                ("max", 0, max_double),
                ("dot", 1, dot_double),
            ],
        ),
        (
            "I32Expr",
            &[
                ("add", 1, add_int),
                ("sub", 1, sub_int),
                ("mul", 1, mul_int),
                ("equal", 1, equal_int),
                ("greaterThan", 1, greater_int),
                ("lessThan", 1, less_int),
                ("sum", 0, sum_int),
                ("min", 0, min_int),
                ("max", 0, max_int),
                ("dot", 1, dot_int),
            ],
        ),
        ("MaskExpr", &[("select", 2, select)]),
        ("ReductionExpr", &[]),
        ("ReductionF32", &[("run", 1, reduce_float)]),
        ("ReductionF64", &[("run", 1, reduce_double)]),
        ("ReductionI32", &[("run", 1, reduce_int)]),
        ("KernelF32", &[("run", 2, run_float)]),
        ("KernelF64", &[("run", 2, run_double)]),
        ("KernelI32", &[("run", 2, run_int)]),
    ];
    unsafe {
        for &(name, methods) in CLASSES {
            class(
                g,
                &ClassSpec {
                    name,
                    arity: 0,
                    construct: None,
                    parent_proto: 0,
                    methods,
                    getters: &[],
                    accessors: &[],
                },
            );
        }
        static_fn(g, simd, "kernelF32", 1, build_float);
        static_fn(g, simd, "kernelF64", 1, build_double);
        static_fn(g, simd, "kernelI32", 1, build_int);
        static_fn(g, simd, "_k1", 1, from_plan);
    }
}
