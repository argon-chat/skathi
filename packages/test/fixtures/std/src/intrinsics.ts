import {
  Avx,
  Avx2,
  Cpu,
  Fma,
  Neon,
  Simd,
  Sse,
  Sse2,
  Sse3,
  Sse41,
  Sse42,
  Ssse3,
  type F32Expr,
  type F64Expr,
  type I32Expr,
} from "skathi:intrinsics";
import { Arena, NativeBuffer } from "skathi:memory";
import { os } from "skathi:os";

function outcome(run: () => void): string {
  try {
    run();
    return "ok";
  } catch (error) {
    if (error && typeof error === "object" && "name" in error && typeof error.name === "string") return error.name;
    throw error;
  }
}

function cpu() {
  const sets = [
    ["sse", Sse],
    ["sse2", Sse2],
    ["sse3", Sse3],
    ["ssse3", Ssse3],
    ["sse4.1", Sse41],
    ["sse4.2", Sse42],
    ["avx", Avx],
    ["avx2", Avx2],
    ["fma", Fma],
    ["neon", Neon],
  ] as const;
  const snapshot = Cpu.features;
  const supported = sets.every(([feature, isa]) => {
    return (
      Object.isFrozen(isa) && isa.isSupported === Cpu.supports(feature) && isa.isSupported === snapshot.has(feature)
    );
  });
  const count = snapshot.size;
  Set.prototype.clear.call(snapshot);
  const ctor = Set;
  const add = ctor.prototype.add;
  const construct = Reflect.construct;
  const trap = () => {
    throw new Error("Cpu.features called a patched built-in");
  };
  let isolated: boolean;
  try {
    globalThis.Set = new Proxy(ctor, { construct: trap });
    Reflect.construct = trap;
    ctor.prototype.add = trap;
    const fresh = Cpu.features;
    isolated =
      fresh !== snapshot && fresh.size === count && sets.every(([name]) => fresh.has(name) === Cpu.supports(name));
  } finally {
    ctor.prototype.add = add;
    Reflect.construct = construct;
    globalThis.Set = ctor;
  }
  const denied = Cpu.arch === "x64" ? Neon : Avx;
  const dst = Float32Array.of(7);
  const unsupported = outcome(() => denied.addF32(dst, dst, dst));
  return {
    supported,
    snapshot: Cpu.features.size === count,
    isolated,
    arch: Cpu.arch === os.arch,
    widths: [Sse.vectorBytes, Sse.lanesF32, Avx.lanesF64, Avx2.lanesI32, Avx2.lanesU8],
    unsupported,
    unchanged: dst[0],
  };
}

function compute() {
  const arena = new Arena();
  const native = arena.alloc(17 * 4, 32);
  const input = new Float32Array(native.buffer).fill(4097);
  const raw = new Float32Array(19).fill(-1);
  const dst = raw.subarray(1, 18);
  const c = new Float32Array(17).fill(-16785408);
  const { mulAddF32 } = Avx.isSupported ? Avx : Simd;
  mulAddF32(dst, native, input, c);
  const separate = dst.every((n) => n === 0);
  (Fma.isSupported ? Fma : Simd).fmaF32(dst, native, input, c);
  const fused = dst.every((n) => n === 1);
  const mask = new Int32Array(17);
  Simd.greaterThanF32(mask, dst, c);
  Simd.selectF32(native, mask, dst, c);
  const sum = Simd.sumF32(native);
  const dot = Simd.dotF32(native, input);
  const data = Int32Array.of(-1, 1, 2147483647);
  Simd.addI32(data, data, data);
  Simd.shiftRightI32(data, data, 1);
  const bytes = Uint8Array.from({ length: 48 }, (_, i) => i);
  const indices = new Uint8Array(48).fill(1);
  indices[0] = 128;
  (Avx2.isSupported ? Avx2 : Simd).shuffleBytes(bytes, bytes, indices);
  const shuffled = [bytes[0], bytes[1], bytes[16], bytes[32]];
  Simd.addSaturateU8(bytes, bytes, new Uint8Array(48).fill(250));
  const empty = new Float32Array(0);
  return {
    separate,
    fused,
    sum,
    dot,
    mask: mask[16],
    edges: [raw[0], raw[18]],
    shifted: [...data],
    shuffled,
    saturated: [bytes[0], bytes[1], bytes[47]],
    limits: [
      Object.is(Simd.minF32(Float32Array.of(0, -0)), -0),
      Object.is(Simd.maxF32(Float32Array.of(-0, 0)), 0),
      Number.isNaN(Simd.sumF32(Float32Array.of(NaN))),
      Simd.minF32(empty) === Infinity,
      Simd.maxF32(empty) === -Infinity,
    ],
  };
}

function validation() {
  const arena = new Arena();
  const native = arena.alloc(12);
  const stale = new Float32Array(native.buffer);
  arena.reset();
  const dst = Float32Array.of(1, 2, 3, 4);
  const empty = new Float32Array();
  const resized = new Float32Array(new ArrayBuffer(16, { maxByteLength: 32 }));
  const transferred = new Float32Array(4);
  transferred.buffer.transfer();
  const unary = (value: unknown) => outcome(() => Reflect.apply(Simd.absF32, null, [dst, value]));
  const shared =
    typeof SharedArrayBuffer === "undefined" || unary(new Float32Array(new SharedArrayBuffer(16))) === "TypeError";
  return {
    shared,
    results: [
      outcome(() => Simd.absF32(empty, empty)),
      outcome(() => Simd.absF32(native, native)),
      outcome(() => Simd.absF32(stale, stale)),
      unary(transferred),
      unary(resized),
      unary(new Int32Array(4)),
      unary(new DataView(dst.buffer)),
      unary(new Proxy(dst, {})),
      unary(NativeBuffer.alloc(7)),
      outcome(() => Simd.sumF32(NativeBuffer.alloc(7))),
      outcome(() => Simd.addF32(dst.subarray(1), dst.subarray(0, 3), dst.subarray(1))),
      outcome(() => Simd.mulAddF32(dst, dst, dst, empty)),
      outcome(() => Simd.shiftLeftI32(new Int32Array(4), new Int32Array(4), 32)),
      outcome(() => Simd.shuffleBytes(new Uint8Array(3), new Uint8Array(3), new Uint8Array(3))),
    ],
    dst: [...dst],
  };
}

function kernels() {
  let built = 0;
  let escaped: F32Expr;
  // Reflect exercises the VM checks for calls outside the source checker's reach.
  const dynamic = (fn: (x: F32Expr) => F32Expr) => Reflect.apply(Simd.kernelF32, Simd, [fn]);
  const identity = dynamic((x) => {
    built++;
    escaped = x;
    return x;
  });
  const kernel = Simd.kernelF32((x, y) => {
    const product = x.mul(y);
    return product.abs().sub(product).sqrt();
  });
  const a = new Float32Array(137).fill(-2);
  const b = new Float32Array(137).fill(4);
  kernel.run(a, a, b);
  const first = a.every((n) => n === 4);
  kernel.run(a, a, b);
  const second = a.every((n) => n === 0);
  identity.run(a, b);
  const magnitude = Simd.kernelF32((x, y) => x.mul(x).add(y.mul(y)).sqrt());
  const lengths = new Float32Array(137).fill(3);
  magnitude.run(lengths, lengths, b);
  return {
    built,
    first,
    second,
    identity: a.every((n) => n === 4),
    magnitude: lengths.every((n) => n === 5),
    errors: [
      outcome(() => Reflect.apply(kernel.run, kernel, [a, a])),
      outcome(() => dynamic((x) => x.add(escaped))),
      outcome(() => escaped.abs()),
      outcome(() =>
        dynamic(() => {
          throw new SyntaxError("builder");
        }),
      ),
      outcome(() =>
        dynamic((x) => {
          let v = x;
          for (let i = 0; i < 65; i++) v = v.sqrt();
          return v;
        }),
      ),
    ],
  };
}

function predicates() {
  const x = Float32Array.of(NaN, -0, 0, 1, 2);
  const y = Float32Array.of(3, 0, -0, NaN, 2);
  const mask = new Int32Array(x.length);
  Simd.equalF32(mask, x, y);
  const equal = [...mask];
  const choose = Simd.kernelF32((a, b) => a.equal(b).select(a, b));
  choose.run(x, x, y);
  const a = Int32Array.of(-2147483648, -1, 0, 1, 2147483647);
  const b = Int32Array.of(2147483647, -1, 3, 1, -2147483648);
  Simd.greaterThanI32(mask, a, b);
  const greater = [...mask];
  Simd.lessThanI32(mask, a, b);
  const less = [...mask];
  mask[1] = 0xff;
  Simd.selectI32(mask, mask, a, Int32Array.of(0, 0x12340000, 0, 0, 0));
  const select = [...mask];
  const native = NativeBuffer.alloc(a.byteLength);
  const calculate = Simd.kernelI32((u, v) => {
    const high = u.greaterThan(v);
    return high.select(u.mul(v), u.add(v)).sub(high.select(v, u));
  });
  calculate.run(native, a, b);
  const integers = [...new Int32Array(native.buffer)];
  native.free();
  const identity = Simd.kernelI32((u) => u);
  const dynamic = (fn: (v: I32Expr) => unknown) => Reflect.apply(Simd.kernelI32, Simd, [fn]);
  let saved: I32Expr;
  dynamic((v) => {
    saved = v;
    return v;
  });
  return {
    equal,
    greater,
    less,
    select,
    integers,
    floats: [x[0], Object.is(x[1], -0), Object.is(x[2], 0), Number.isNaN(x[3]), x[4]],
    errors: [
      outcome(() => dynamic((v) => v.equal(v))),
      outcome(() => dynamic((v) => v.lessThan(v).select(v, saved))),
      outcome(() => dynamic((v) => Reflect.apply(v.add, v, [v.equal(v)]))),
      outcome(() => dynamic((v) => Reflect.apply(v.equal(v).select, v, [v, v]))),
      outcome(() => Reflect.apply(identity.run, identity, [a, y])),
      outcome(() => Reflect.apply(identity.run, identity, [a, a, a, a, a])),
      outcome(() => saved.mul(saved)),
    ],
    untouched: [...a],
  };
}

function reductions() {
  function squaredDistance(x: F32Expr, y: F32Expr) {
    const d = x.sub(y);
    return d.dot(d);
  }
  const distance = Simd.kernelF32(squaredDistance);
  const min = Simd.kernelF32((x) => x.min());
  const max = Simd.kernelF32((x) => x.max());
  const arena = new Arena();
  const native = arena.alloc(12);
  const data = Float32Array.of(1, 3, 6, 10);
  const a = data.subarray(0, 3);
  const b = data.subarray(1);
  new Float32Array(native.buffer).set(b);
  const results = [distance.run(a, b), distance.run(a, native), distance.run(b, b)];
  arena.reset();
  const empty = new Float32Array();
  const zeros = Float32Array.of(0, -0);
  const ints = Int32Array.of(2147483647, 1);
  const none = new Int32Array();
  const dynamic = (fn: (v: F32Expr) => unknown) => Reflect.apply(Simd.kernelF32, Simd, [fn]);
  return {
    results,
    untouched: [...data],
    limits: [
      Object.is(distance.run(empty, empty), 0),
      min.run(empty) === Infinity,
      max.run(empty) === -Infinity,
      Object.is(min.run(zeros), -0),
      Object.is(max.run(zeros), 0),
      Number.isNaN(distance.run(Float32Array.of(NaN), Float32Array.of(2))),
    ],
    integers: [
      Simd.kernelI32((x) => x.sum()).run(ints),
      Simd.kernelI32((x) => x.dot(x)).run(ints),
      Simd.kernelI32((x) => x.min()).run(none),
      Simd.kernelI32((x) => x.max()).run(none),
    ],
    errors: [
      outcome(() =>
        dynamic((v) => {
          v.sum();
          return v;
        }),
      ),
      outcome(() =>
        dynamic((v) => {
          v.min();
          return v.max();
        }),
      ),
      outcome(() =>
        dynamic((v) => {
          const result = v.sum();
          v.abs();
          return result;
        }),
      ),
      outcome(() => dynamic((v) => Reflect.apply(v.dot, v, [v.equal(v)]))),
      outcome(() => Reflect.apply(distance.run, distance, [a])),
      outcome(() => Reflect.apply(distance.run, distance, [a, ints])),
      outcome(() => Reflect.apply(distance.run, distance, [a, a, b])),
      outcome(() => Reflect.apply(distance.run, distance, [a, a, a, a])),
      outcome(() => distance.run(a, empty)),
      outcome(() => distance.run(a, native)),
    ],
  };
}

function scalars() {
  const adjust = Simd.kernelF32((x, gain, bias) => x.mul(gain).add(bias));
  const x = Float32Array.of(1, -3, 5);
  const dst = NativeBuffer.alloc(x.byteLength);
  const view = new Float32Array(dst.buffer);
  const snapshot = () => [...view];
  adjust.run(dst, x, 2, 0.5);
  const first = snapshot();
  adjust.run(dst, x, x, -1);
  const second = snapshot();
  adjust.run(dst, x, -0.5, x);
  const third = snapshot();
  adjust.run(dst, x, x, x);
  const fourth = snapshot();
  const identity = Simd.kernelF32((v) => v);
  identity.run(dst, x, 2, 3);
  const extra = snapshot();
  const named = (v: F32Expr) => v.greaterThan(0).select(v.mul(2).add(0.5), -0);
  Simd.kernelF32(named).run(dst, x);
  const literals = [view[0], Object.is(view[1], -0), view[2]];
  const sum = Simd.kernelF32((a, b) => a.dot(b));
  const wrap = Simd.kernelI32((v, scale) => v.mul(scale).add(-1).sum());
  const dynamic = (fn: (v: F32Expr) => F32Expr) => Reflect.apply(Simd.kernelF32, Simd, [fn]);
  const bad = (...values: unknown[]) => outcome(() => Reflect.apply(adjust.run, adjust, [dst, ...values]));
  const errors = [
    bad(1, 2, 3),
    bad(x, "2", 3),
    bad(x, true, 3),
    bad(x, 2, { valueOf: () => 3 }),
    bad(x, Infinity, 1),
    bad(x, 1, NaN),
    bad(x, 1, 3.5e38),
    bad(x, 2, new Float32Array(2)),
    outcome(() => Reflect.apply(identity.run, identity, [dst, x, NaN])),
    outcome(() => Reflect.apply(identity.run, identity, [dst, x, 1, 3.5e38])),
    outcome(() => Reflect.apply(wrap.run, wrap, [Int32Array.of(1), 0.5])),
    outcome(() => Reflect.apply(wrap.run, wrap, [Int32Array.of(1), 2147483648])),
    outcome(() => dynamic((v) => v.mul(Infinity))),
    outcome(() =>
      dynamic((v) => {
        for (let i = 0; i < 17; i++) v = v.add(i);
        return v;
      }),
    ),
  ];
  const unchanged = view[0] === 2.5 && Object.is(view[1], -0) && view[2] === 10.5;
  const total = sum.run(dst, -2);
  dst.free();
  return {
    first,
    second,
    third,
    fourth,
    extra,
    literals,
    total,
    unchanged,
    errors,
    empty: sum.run(new Float32Array(), 3),
    wrapped: wrap.run(Int32Array.of(2147483647, -2147483648, 1), -2147483648),
    stale: outcome(() => sum.run(dst, 3)),
  };
}

function doubles() {
  const raw = new Float64Array(21).fill(-9);
  const x = raw.subarray(1, 20).fill(134217729);
  const bias = new Float64Array(x.length).fill(-18014398777917440);
  const dst = NativeBuffer.alloc(x.byteLength);
  const values = new Float64Array(dst.buffer);
  const sets = [Simd, ...[Sse2, Avx, Neon].filter((set) => set.isSupported)];
  const mask = new BigInt64Array(x.length);
  for (const set of sets) {
    set.mulAddF64(dst, x, x, bias);
    if (!values.every((v) => v === 0)) throw new Error("mulAddF64 contracted");
    set.greaterThanF64(mask, x, bias);
    set.selectF64(dst, mask, x, bias);
    if (!mask.every((v) => v === -1n) || set.dotF64(dst, values) !== Simd.dotF64(x, x))
      throw new Error("F64 mask or dot product");
  }
  (Fma.isSupported ? Fma : Simd).fmaF64(dst, x, x, bias);
  const fused = values.every((v) => v === 1);
  const exact = (a: F64Expr, b: F64Expr) => a.sub(b).mul(1.0000000000000002).add(0.25);
  const adjust = Simd.kernelF64(exact);
  adjust.run(dst, x, 134217728);
  const precise = values.every((v) => v === 1.2500000000000002);
  const compare = Simd.kernelF64((a, b) => a.greaterThan(b).select(a, -0));
  x[1] = NaN;
  compare.run(x, x, dst);
  const selected = Object.is(x[1], -0) && x[0] === 134217729 && raw[0] === -9 && raw[20] === -9;
  const norm = Simd.kernelF64((v, center) => {
    const delta = v.sub(center);
    return delta.dot(delta);
  });
  const cost = norm.run(dst, 0.2500000000000002);
  const extreme = Simd.kernelF64((v) => v.mul(1e100).max());
  const limits = [
    extreme.run(Float64Array.of(1, 2)) === 2e100,
    extreme.run(new Float64Array()) === -Infinity,
    Number.isNaN(extreme.run(Float64Array.of(2, NaN))),
    Object.is(Simd.minF64(Float64Array.of(0, -0)), -0),
    Object.is(Simd.maxF64(Float64Array.of(-0, 0)), 0),
  ];
  const bad = (...args: unknown[]) => outcome(() => Reflect.apply(adjust.run, adjust, args));
  const errors = [
    bad(dst, new Float32Array(2 * x.length), 2),
    bad(dst, x, Infinity),
    bad(dst, x, NaN),
    bad(raw.subarray(0, 19), x, 2),
    outcome(() => Simd.sumF64(NativeBuffer.alloc(12))),
    outcome(() => Reflect.apply(Simd.selectF64, Simd, [dst, new Int32Array(2 * x.length), x, bias])),
    outcome(() => Reflect.apply(Simd.kernelF64, Simd, [(v: F64Expr) => v.add(Infinity)])),
  ];
  const unchanged = values.every((v) => v === 1.2500000000000002) && raw[0] === -9;
  dst.free();
  return { fused, precise, selected, cost, limits, errors, unchanged, stale: outcome(() => norm.run(dst, 0)) };
}

export function intrinsics() {
  return {
    cpu: cpu(),
    compute: compute(),
    validation: validation(),
    kernels: kernels(),
    predicates: predicates(),
    reductions: reductions(),
    scalars: scalars(),
    doubles: doubles(),
  };
}
