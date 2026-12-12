import { createApp, h } from "@skathi-native/runtime";
import { Avx, Cpu, Neon, Simd, Sse, type F32Expr, type F64Expr, type I32Expr } from "skathi:intrinsics";
import { NativeBuffer } from "skathi:memory";
import { Runtime } from "skathi:runtime";

declare const __BENCH_KERNEL__: string;
const scenario = typeof __BENCH_KERNEL__ === "undefined" ? "mulAddF32" : __BENCH_KERNEL__;
const results: Record<string, number> = {};
let sink = 0;

function relativeDifference(x: F32Expr, y: F32Expr) {
  return x.sub(y).abs().div(x.abs().add(y.abs()));
}

function scaleAbove(x: I32Expr, limit: I32Expr, factor: I32Expr) {
  return x.greaterThan(limit).select(x.mul(factor), x);
}

function measureSelection(x: NativeBuffer, y: NativeBuffer, z: NativeBuffer, out: NativeBuffer) {
  const a = new Int32Array(x.buffer);
  const b = new Int32Array(y.buffer);
  const c = new Int32Array(z.buffer);
  const dst = new Int32Array(out.buffer);
  const mask = new Int32Array(a.length);
  let state = 0x12345678;
  const next = () => (state = (Math.imul(state, 1664525) + 1013904223) | 0);
  for (let i = 0; i < a.length; i++) {
    a[i] = next();
    b[i] = next();
    c[i] = next();
  }
  const named = Simd.kernelI32(scaleAbove);
  const inline = Simd.kernelI32((v, limit, factor) => v.greaterThan(limit).select(v.mul(factor), v));
  const reference = () => {
    for (let i = 0; i < dst.length; i++) dst[i] = a[i]! > b[i]! ? Math.imul(a[i]!, c[i]!) : a[i]!;
  };
  const chain = () => {
    Simd.greaterThanI32(mask, a, b);
    Simd.mulI32(dst, a, c);
    Simd.selectI32(dst, mask, dst, a);
  };
  time(dst, reference, [
    ["Simd-chain", chain],
    ["kernelI32-plan", () => named.run(dst, a, b, c)],
    ["kernelI32", () => inline.run(dst, a, b, c)],
    ["kernelI32-NativeBuffer", () => inline.run(out, x, y, z)],
  ]);
}

function sumAbsDifference(x: F32Expr, y: F32Expr) {
  return x.sub(y).abs().sum();
}

function measureReduction(x: NativeBuffer, y: NativeBuffer, scratch: Float32Array<ArrayBuffer>) {
  const a = new Float32Array(x.buffer);
  const b = new Float32Array(y.buffer);
  const lanes = new Float32Array(8);
  const reference = () => {
    lanes.fill(0);
    for (let i = 0; i < a.length; i++) {
      const lane = i & 7;
      lanes[lane] = lanes[lane]! + Math.abs(Math.fround(a[i]! - b[i]!));
    }
    for (let half = 4; half > 0; half >>= 1) {
      for (let i = 0; i < half; i++) lanes[i] = lanes[i]! + lanes[i + half]!;
    }
    return lanes[0]!;
  };
  const chain = () => {
    Simd.subF32(scratch, a, b);
    Simd.absF32(scratch, scratch);
    return Simd.sumF32(scratch);
  };
  const map = Simd.kernelF32((x, y) => x.sub(y).abs());
  const materialized = () => {
    map.run(scratch, a, b);
    return Simd.sumF32(scratch);
  };
  const plan = Simd.kernelF32(sumAbsDifference);
  const kernel = Simd.kernelF32((x, y) => x.sub(y).abs().sum());
  const methods: [string, () => number][] = [
    ["JS", reference],
    ["Simd-chain", chain],
    ["kernelF32-sumF32", materialized],
    ["kernelF32-plan", () => plan.run(a, b)],
    ["kernelF32", () => kernel.run(a, b)],
    ["kernelF32-NativeBuffer", () => kernel.run(x, y)],
  ];
  timeReduction(a.length, methods, reference());
}

function squaredDistance(x: F64Expr, y: F64Expr) {
  const delta = x.sub(y);
  return delta.dot(delta);
}

function measureDistance(size: number) {
  const x = NativeBuffer.alloc(size * 8, { alignment: 32 });
  const y = NativeBuffer.alloc(size * 8, { alignment: 32 });
  try {
    const a = new Float64Array(x.buffer);
    const b = new Float64Array(y.buffer);
    const scratch = new Float64Array(size);
    for (let i = 0; i < a.length; i++) {
      a[i] = 16777216 + (i % 53) / 17;
      b[i] = 16777216 + (i % 61) / 43;
    }
    const reference = () => {
      let s0 = 0,
        s1 = 0,
        s2 = 0,
        s3 = 0;
      let i = 0;
      for (; i + 3 < a.length; i += 4) {
        const d0 = a[i]! - b[i]!;
        const d1 = a[i + 1]! - b[i + 1]!;
        const d2 = a[i + 2]! - b[i + 2]!;
        const d3 = a[i + 3]! - b[i + 3]!;
        s0 += d0 * d0;
        s1 += d1 * d1;
        s2 += d2 * d2;
        s3 += d3 * d3;
      }
      if (i < a.length) s0 += (a[i]! - b[i]!) ** 2;
      if (i + 1 < a.length) s1 += (a[i + 1]! - b[i + 1]!) ** 2;
      if (i + 2 < a.length) s2 += (a[i + 2]! - b[i + 2]!) ** 2;
      return s0 + s2 + (s1 + s3);
    };
    const chain = () => {
      Simd.subF64(scratch, a, b);
      return Simd.dotF64(scratch, scratch);
    };
    const named = Simd.kernelF64(squaredDistance);
    const inline = Simd.kernelF64((x, y) => {
      const d = x.sub(y);
      return d.dot(d);
    });
    timeReduction(
      size,
      [
        ["JS", reference],
        ["Simd-chain", chain],
        ["kernelF64-plan", () => named.run(a, b)],
        ["kernelF64", () => inline.run(a, b)],
        ["kernelF64-NativeBuffer", () => inline.run(x, y)],
      ],
      reference(),
    );
  } finally {
    x.free();
    y.free();
  }
}

function timeReduction(size: number, methods: [string, () => number][], expected: number) {
  for (const [name, run] of methods) {
    if (!Object.is(run(), expected)) throw Error(`${name} differs from JS for ${size} elements`);
  }
  rounds(size, methods, (run, calls) => {
    let sum = 0;
    for (let pass = 0; pass < calls; pass++) sum += run();
    return sum;
  });
}

function measure(size: number): void {
  if (scenario === "squaredDistanceF64") return measureDistance(size);
  const alloc = () => NativeBuffer.alloc(size * 4, { alignment: 32 });
  const x = alloc();
  const y = alloc();
  const z = alloc();
  const out = alloc();
  try {
    if (scenario === "selectI32") measureSelection(x, y, z, out);
    else measureFloat(size, x, y, z, out);
  } finally {
    for (const buffer of [out, x, y, z]) buffer.free();
  }
}

function scaleBias(x: F32Expr, gain: F32Expr, bias: F32Expr) {
  return x.mul(gain).add(bias);
}

function measureFloat(size: number, x: NativeBuffer, y: NativeBuffer, z: NativeBuffer, out: NativeBuffer) {
  const a = new Float32Array(x.buffer);
  const b = new Float32Array(y.buffer);
  const c = new Float32Array(z.buffer);
  const dst = new Float32Array(out.buffer);
  for (let i = 0; i < a.length; i++) {
    a[i] = (i % 53) / 17;
    b[i] = 1 - (i % 61) / 43;
    c[i] = (i % 37) / 11;
  }
  const methods: [string, () => void][] = [];
  let reference: () => void;
  if (scenario === "sumAbsDifference") return measureReduction(x, y, dst);
  if (scenario === "scaleBias") {
    b.fill(2);
    c.fill(0.5);
    const named = Simd.kernelF32(scaleBias);
    const adjustable = Simd.kernelF32((x, gain, bias) => x.mul(gain).add(bias));
    const fixed = Simd.kernelF32((x) => x.mul(2).add(0.5));
    reference = () => {
      for (let i = 0; i < dst.length; i++) dst[i] = Math.fround(a[i]! * 2) + 0.5;
    };
    methods.push(
      ["kernelF32-buffers", () => adjustable.run(dst, a, b, c)],
      ["kernelF32-plan", () => named.run(dst, a, 2, 0.5)],
      ["kernelF32-params", () => adjustable.run(dst, a, 2, 0.5)],
      ["kernelF32-literals", () => fixed.run(dst, a)],
      ["kernelF32-NativeBuffer", () => adjustable.run(out, x, 2, 0.5)],
    );
  } else if (scenario === "relativeDifference") {
    const kernel = Simd.kernelF32((x, y) => x.sub(y).abs().div(x.abs().add(y.abs())));
    const plan = Simd.kernelF32(relativeDifference);
    const scratch = new Float32Array(size);
    reference = () => {
      for (let i = 0; i < dst.length; i++) {
        const distance = Math.abs(Math.fround(a[i]! - b[i]!));
        dst[i] = distance / Math.fround(Math.abs(a[i]!) + Math.abs(b[i]!));
      }
    };
    const chain = () => {
      Simd.subF32(dst, a, b);
      Simd.absF32(dst, dst);
      Simd.absF32(c, a);
      Simd.absF32(scratch, b);
      Simd.addF32(c, c, scratch);
      Simd.divF32(dst, dst, c);
    };
    methods.push(
      ["Simd-chain", chain],
      ["kernelF32-plan", () => plan.run(dst, a, b)],
      ["kernelF32", () => kernel.run(dst, a, b)],
      ["kernelF32-NativeBuffer", () => kernel.run(out, x, y)],
    );
  } else if (scenario === "magnitude") {
    const kernel = Simd.kernelF32((x, y) => x.mul(x).add(y.mul(y)).sqrt());
    reference = () => {
      for (let i = 0; i < dst.length; i++) {
        const xx = Math.fround(a[i]! * a[i]!);
        const yy = Math.fround(b[i]! * b[i]!);
        dst[i] = Math.fround(Math.sqrt(Math.fround(xx + yy)));
      }
    };
    const chain = () => {
      Simd.mulF32(dst, a, a);
      Simd.mulF32(c, b, b);
      Simd.addF32(dst, dst, c);
      Simd.sqrtF32(dst, dst);
    };
    methods.push(
      ["Simd-chain", chain],
      ["kernelF32", () => kernel.run(dst, a, b)],
      ["kernelF32-NativeBuffer", () => kernel.run(out, x, y)],
    );
  } else {
    const kernel = Simd.kernelF32((a, b, c) => a.mul(b).add(c));
    reference = () => {
      for (let i = 0; i < dst.length; i++) dst[i] = Math.fround(a[i]! * b[i]!) + c[i]!;
    };
    methods.push(
      ["Simd", () => Simd.mulAddF32(dst, a, b, c)],
      ["Simd-NativeBuffer", () => Simd.mulAddF32(out, x, y, z)],
      ["kernelF32", () => kernel.run(dst, a, b, c)],
    );
    if (Sse.isSupported) methods.push(["Sse", () => Sse.mulAddF32(dst, a, b, c)]);
    if (Avx.isSupported) methods.push(["Avx", () => Avx.mulAddF32(dst, a, b, c)]);
    if (Neon.isSupported) methods.push(["Neon", () => Neon.mulAddF32(dst, a, b, c)]);
  }

  time(dst, reference, methods);
}

function time(dst: Float32Array | Int32Array, reference: () => void, methods: [string, () => void][]) {
  const size = dst.length;
  methods.unshift(["JS", reference]);
  reference();
  const expected = dst.slice();
  for (const [name, run] of methods) {
    if (dst instanceof Int32Array) {
      for (let i = 0; i < size; i++) dst[i] = ~expected[i]!;
    } else {
      for (let i = 0; i < size; i++) dst[i] = Number.isNaN(expected[i]) ? 0 : NaN;
    }
    run();
    for (let i = 0; i < dst.length; i++) {
      if (!Object.is(dst[i], expected[i])) throw Error(`${name} differs from JS at index ${i} of ${size}`);
    }
  }
  rounds(size, methods, (run, calls) => {
    let sum = 0;
    for (let pass = 0; pass < calls; pass++) {
      run();
      sum += dst[pass % size]!;
    }
    return sum;
  });
}

function rounds<T>(size: number, methods: [string, () => T][], batch: (run: () => T, calls: number) => number) {
  const times: Record<string, number[]> = {};
  for (const [name] of methods) times[name] = [];
  const calls = Math.max(4, Math.min(16384, Math.ceil(2 ** 21 / size)));
  // Rotate the order across rounds and discard the first full round for each method.
  for (let round = 0; round <= 5; round++) {
    for (let i = 0; i < methods.length; i++) {
      const [name, run] = methods[(i + round) % methods.length]!;
      const start = performance.now();
      const sum = batch(run, calls);
      const ns = ((performance.now() - start) * 1e6) / calls;
      sink += sum;
      if (round) times[name]!.push(ns);
    }
  }
  for (const [name, samples] of Object.entries(times)) {
    results[`${size}/${name}`] = samples.sort((l, r) => l - r)[2]!;
  }
}

createApp({ render: () => h("div", "Measuring SIMD operations…") }).mount("#app");
requestAnimationFrame(() => {
  try {
    for (const size of [8, 1024, 1_048_579]) measure(size);
    const engine = Runtime.isAot() ? "aot" : "jit";
    const kernel = scenario === "mulAddF32" ? undefined : scenario;
    console.log(`SIMDBENCH ${JSON.stringify({ engine, arch: Cpu.arch, kernel, results, sink })}`);
  } catch (error) {
    console.log(`SIMDBENCH ${JSON.stringify({ error: String(error) })}`);
  }
  setTimeout(() => window.close(), 50);
});
