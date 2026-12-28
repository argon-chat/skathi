import { OK, section, type Draft } from "./shared";

const kernelDefinition =
  "Use a synchronous function with up to three plain parameters. Write an expression or a block of local `const` bindings followed by a single `return`.";
const kernelConstants =
  "Use a numeric literal as a method argument, including in comparisons, either choice of `select`, or `dot`. A leading `+` or `-` and a local `const` are allowed. Call methods on kernel expressions and return an expression or a reduction. A kernel can use up to 16 distinct constants, counted separately from its 64 operations.";
const kernelInputs =
  "The first input to `run()` is a buffer that sets the batch length. For each of the next two inputs, pass a buffer of the same byte length or a number to use for every element. You can switch between them on each call. Supply inputs in order through the last one used, even if the kernel skips an earlier parameter.";
const kernelMask =
  "Call `equal`, `greaterThan` or `lessThan` to get a mask. Use `mask.select(whenTrue, whenFalse)` to choose a value for each element. Both expressions are evaluated. The selected value keeps its exact bits.";
const floatComparisons =
  "All three comparisons are false when either operand is NaN. Positive and negative zero compare equal. For example, `x.equal(x).select(x, fallback)` replaces NaNs and preserves the sign of a zero.";
const floatCompiler =
  "The compiler removes unused results and shares identical expressions. Common expressions such as a vector length or `x.sub(y).abs()` run in a single loop. The [usual buffer rules](/std/simd-buffers/) apply, including for the final partial vector.";
const kernelReduction =
  "For one number per batch, end with `sum()`, `min()`, `max()` or `dot(rhs)`. Return the reduction directly or through a local `const`. Pass exactly the required inputs to `run()`. An extra destination is an error.";
const kernelBuild =
  "Define the kernel once and reuse it across batches. In development the host calls the callback once to build a plan. The build can compile an inline callback without calling it. Use a named function only when the checker can see its definition.";
const kernelAot =
  "[AOT builds](/guides/aot/#tight-loops) can generate a dedicated AVX2 loop on Windows x64 or a NEON loop on macOS arm64 for an inline expression. These loops broadcast scalars across vector lanes. The app and its workers share the code. Without a matching loop the host uses bounded temporary storage to process the plan in blocks.";
const kernelErrors = [
  "Call the factory directly or keep a `const` reference such as `const make = Simd.kernelF32` for reliable build checks. A property write in a loop or a `Reflect.set` that can fail may leave the factory unknown. The host validates every kernel it creates.",
  "`sk check` and the build check a call if it survives in the app or any worker. For example, an invalid call inside `if (__DEV__)` is ignored when the production bundles all remove it. If the checker cannot map a call back to its source, it keeps the diagnostic.",
  "[SK7002](/sk-check/sk7002/) stops the build for captures, invalid constants, side effects, branches, loops, an unknown callback or operation, a wrong operand count or a kernel over either limit. Use a mask only with `select`. A kernel may have one reduction and must return it. Each reduction, including `dot`, counts as one operation.",
  "[SK7003](/sk-check/sk7003/) stops the build when it can prove that `run()` has the wrong number of inputs, a scalar in a buffer slot, an invalid scalar value, incompatible types or unequal buffer sizes. Both checks run for JIT and AOT builds. Neither can be suppressed with `check.allow`.",
  "`TypeError` for an expression from another callback, an invalid return value, a missing input or an incompatible argument type. The host does not coerce strings or boxed numbers.",
  "`RangeError` for an invalid scalar value or a kernel with more than 64 operations or 16 distinct constants.",
];

const drafts: Draft[] = [
  {
    slug: "simd",
    name: "Simd",
    kind: "namespace",
    summary:
      "Processes a whole range of numbers in a single native call. The host chooses SIMD instructions for the current processor and can fall back to scalar arithmetic.",
    declaration: true,
    notes: [
      "For element-wise operations, pass the destination first. The call writes into it and returns `void`. You can reuse an input as the destination. See [buffer types and range rules](/std/simd-buffers/).",
      "The call finishes before JavaScript continues, in the window or in a [worker](/guides/workers/). The same native operations run with the JIT and [AOT](/guides/aot/).",
      "Pass a whole batch in one call. For a few elements, the cost of crossing into the host and checking the ranges can exceed the cost of a JavaScript loop. Measure with the batch sizes your app uses.",
      "To combine operations in one call, define a [single-precision](/std/simd-kernel-f32/), [double-precision](/std/simd-kernel-f64/) or [signed integer](/std/simd-kernel-i32/) kernel. It can write one value per element or reduce the batch to one number. For a fixed gain, use `x.mul(2)`. For a gain that varies between calls, pass a number as the second input to `run()`.",
      "`F32` operations round to single precision and `F64` operations to double precision. `mulAddF32` and `mulAddF64` round the product before the addition. `fmaF32` and `fmaF64` compute the fused result with a single rounding.",
      "`I32` arithmetic wraps at 32 bits. Right shifts copy the sign bit. Both shifts take an integer from 0 to 31. `addSaturateU8` and `subSaturateU8` clamp to 0 through 255. `andNotU8` computes `(~a) & b`.",
      "Comparisons set every bit of a matching lane and clear every bit otherwise. For `F32` and `I32`, pass an `I32Buffer` for the mask. For `F64`, pass an `I64Buffer`. Integer comparisons are signed. Float comparisons with NaN are false, and positive and negative zero compare equal.",
      "`selectF32`, `selectF64` and `selectI32` take each bit from the first value where the mask bit is set and from the second value elsewhere. A comparison mask selects whole values. You can also supply your own mask to combine bits.",
      "`shuffleBytes` treats the source as independent 16-byte blocks. Each mask byte selects an index from 0 to 15 with its low four bits. A set high bit writes zero. This also applies to the two halves of an AVX2 vector.",
      "For a single number from a whole range, see [sums, dot products and extrema](/std/simd-reductions/).",
    ],
    examples: [
      {
        title: "Increase brightness without wrapping past white",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const gray = new Uint8Array([0, 100, 240, 255]);
const lift = new Uint8Array(gray.length).fill(20);
Simd.addSaturateU8(gray, gray, lift);
// gray holds [20, 120, 255, 255]`,
      },
      {
        title: "Keep positive samples and replace the rest with zero",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const samples = new Float32Array([-1, 0.25, 0, 0.75]);
const zeros = new Float32Array(samples.length);
const mask = new Int32Array(samples.length);
Simd.greaterThanF32(mask, samples, zeros);
Simd.selectF32(samples, mask, samples, zeros);
// samples holds [0, 0.25, 0, 0.75]`,
      },
      {
        title: "Replace missing readings with a fallback for each sensor",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const readings = Float64Array.of(3.75, NaN, 0);
const fallback = Float64Array.of(4, 2.5, 1);
const valid = new BigInt64Array(readings.length);
Simd.equalF64(valid, readings, readings); // [-1n, 0n, -1n]
Simd.selectF64(readings, valid, readings, fallback); // [3.75, 2.5, 0]`,
      },
      {
        title: "Swap red and blue in four RGBA pixels",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const rgba = new Uint8Array([
  10, 20, 30, 255, 40, 50, 60, 255,
  70, 80, 90, 255, 100, 110, 120, 255,
]);
const order = new Uint8Array([
  2, 1, 0, 3, 6, 5, 4, 7,
  10, 9, 8, 11, 14, 13, 12, 15,
]);
Simd.shuffleBytes(rgba, rgba, order);
// The first pixel is now [30, 20, 10, 255].`,
      },
    ],
    related: [
      "simd-buffers",
      "simd-kernel-f32",
      "simd-kernel-f64",
      "simd-kernel-i32",
      "simd-reductions",
      "instruction-sets",
    ],
    aliases: [
      "skathi:intrinsics",
      "SIMD",
      "Simd.addF32",
      "Simd.mulAddF32",
      "Simd.fmaF32",
      "Simd.equalF32",
      "Simd.addF64",
      "Simd.subF64",
      "Simd.mulF64",
      "Simd.divF64",
      "Simd.sqrtF64",
      "Simd.absF64",
      "Simd.mulAddF64",
      "Simd.fmaF64",
      "Simd.equalF64",
      "Simd.greaterThanF64",
      "Simd.lessThanF64",
      "Simd.selectF64",
      "Simd.greaterThanI32",
      "Simd.lessThanI32",
      "Simd.selectF32",
      "Simd.selectI32",
      "Simd.shuffleBytes",
    ],
  },
  {
    slug: "simd-buffers",
    name: "F32Buffer, F64Buffer, I32Buffer, I64Buffer, U8Buffer",
    kind: "type",
    summary: "The typed arrays and native memory accepted by SIMD operations and kernels.",
    declaration: ["F32Buffer", "F64Buffer", "I32Buffer", "I64Buffer", "U8Buffer"],
    notes: [
      "The suffix tells how the operation reads a [`NativeBuffer`](/std/native-buffer/). For example, `addF32` reads four bytes per float and `addF64` reads eight. You can mix native buffers and typed arrays in the same call.",
      "For a comparison mask, use an `Int32Array` for 32-bit values or a `BigInt64Array` for double precision. The latter holds `-1n` for true and `0n` for false. You can also use native memory with the same number of bytes as the values. The `I64Buffer` type is for masks.",
      "If you allocate a buffer with `zeroed: false`, initialize every byte you use as input. An output buffer can start uninitialized when it is separate from all inputs.",
      "All ranges must have the same byte length. Use `subarray()` or a typed array over `native.buffer` to choose a range. Both use the same memory without copying it. No special SIMD alignment is needed.",
      "In an [F32](/std/simd-kernel-f32/), [F64](/std/simd-kernel-f64/) or [I32](/std/simd-kernel-i32/) kernel, the second and third inputs to `run()` can also be numbers. The destination and first input must always be buffers.",
      "The destination may cover exactly the same bytes as an input or be disjoint from it. Inputs may overlap one another. The host checks the ranges before writing.",
      "An empty live range is valid. The host handles any elements left over after the last full vector. `shuffleBytes` requires complete 16-byte blocks.",
    ],
    edgeCases: [
      "`TypeError` for the wrong typed array kind or a view over shared or resizable memory. Pass a fixed, unshared typed array or a native buffer.",
      "`RangeError` for mismatched byte lengths, a typed array view of 4 GiB or more, a partial element or shuffle block, a destination that partly overlaps an input, or a shift count that is not an integer from 0 to 31.",
      "`InvalidStateError` for a detached view, a freed native buffer or a buffer lent to an asynchronous native call. Wait for the call to finish and create fresh views.",
    ],
    examples: [
      {
        title: "Apply a gain to a range of native samples",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";
import { NativeBuffer } from "skathi:memory";

const audio = NativeBuffer.alloc(4 * Float32Array.BYTES_PER_ELEMENT);
try {
  const samples = new Float32Array(audio.buffer);
  samples.set([1, 0.5, 0.25, 1]);
  const middle = samples.subarray(1, 3);
  const double = Simd.kernelF32((x) => x.mul(2));
  double.run(middle, middle);
  Simd.sumF32(audio); // 3.5
} finally {
  audio.free();
}`,
      },
    ],
    related: ["simd", "simd-kernel-f32", "simd-kernel-f64", "simd-kernel-i32", "native-buffer", "arena"],
  },
  {
    slug: "simd-kernel-f32",
    name: "Simd.kernelF32()",
    kind: "function",
    summary:
      "Describe a single-precision expression once and apply it to successive batches without allocating an array for each intermediate result.",
    declaration: ["Simd.kernelF32", "KernelF32", "ReductionF32", "F32Expr", "MaskExpr"],
    returns:
      "A reusable `KernelF32` whose `run(dst, ...inputs)` writes to the destination, or a `ReductionF32` whose `run(...inputs)` returns a number.",
    notes: [
      kernelDefinition,
      kernelConstants,
      kernelInputs,
      "Both literals and scalar inputs to `run()` are rounded to single precision, preserving the sign of zero. They must be finite after rounding. For example, `1e40` is too large for f32. These restrictions apply only to scalars. Buffers can contain infinities and NaNs.",
      "Use `add`, `sub`, `mul`, `div`, `abs`, `sqrt` and `fma` for arithmetic. `x.mul(y).add(z)` rounds the product to single precision before adding. Use `x.fma(y, z)` for one rounding at the end. On x64 a generated loop with `fma` also needs FMA support.",
      kernelMask,
      floatComparisons,
      kernelReduction,
      "The [float reduction rules](/std/simd-reductions/) apply. Sums use eight accumulators. `x.dot(y)` rounds each product to f32 before summing. The extrema propagate NaN and choose −0 for the minimum of mixed zeros or +0 for the maximum. Empty inputs give +0 for `sum` and `dot`, `Infinity` for `min` and `-Infinity` for `max`.",
      kernelBuild,
      floatCompiler,
      kernelAot,
    ],
    edgeCases: kernelErrors,
    examples: [
      {
        title: "Compute 2D lengths in place",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const magnitude = Simd.kernelF32((x, y) => {
  const squared = x.mul(x).add(y.mul(y));
  return squared.sqrt();
});
const xs = new Float32Array([3, 5, 8]);
const ys = new Float32Array([4, 12, 15]);
magnitude.run(xs, xs, ys); // xs holds [5, 13, 17]`,
      },
      {
        title: "Apply a fixed gain and offset",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const scale = Simd.kernelF32((x) => {
  const offset = -0.5;
  return x.mul(2).add(offset);
});
const data = Float32Array.of(3, 8);
scale.run(data, data); // [5.5, 15.5]`,
      },
      {
        title: "Switch between one gain per batch and one gain per sample",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const calibrate = Simd.kernelF32((x, gain, offset) => x.mul(gain).add(offset));
const data = Float32Array.of(3, 8);
const dst = new Float32Array(2);
calibrate.run(dst, data, 2, 0.5); // [6.5, 16.5]
calibrate.run(dst, data, Float32Array.of(2, 0.5), 1); // [7, 5]`,
      },
      {
        title: "Weight the absolute errors and sum them in one call",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const weightedError = Simd.kernelF32((x, target, weight) => x.sub(target).abs().dot(weight));
const samples = Float32Array.of(5, -1, 6);
const targets = Float32Array.of(2, 1, 6);
const weights = Float32Array.of(0.5, 2, 4);
weightedError.run(samples, targets, weights); // 5.5
weightedError.run(samples, targets, 2); // 10`,
      },
    ],
    related: ["simd", "simd-kernel-f64", "simd-kernel-i32", "simd-buffers", "simd-reductions"],
    aliases: ["KernelF32.run", "F32Expr", "ReductionF32.run", "F32ReductionExpr", "SIMD kernel"],
  },
  {
    slug: "simd-kernel-f64",
    name: "Simd.kernelF64()",
    kind: "function",
    summary: "Apply a reusable expression to a batch with the same double precision as JavaScript numbers.",
    declaration: ["Simd.kernelF64", "KernelF64", "ReductionF64", "F64Expr", "MaskExpr"],
    returns:
      "A reusable `KernelF64` whose `run(dst, ...inputs)` writes to the destination, or a `ReductionF64` whose `run(...inputs)` returns a number.",
    notes: [
      kernelDefinition,
      kernelConstants,
      kernelInputs,
      "Use a `Float64Array` or a [`NativeBuffer`](/std/native-buffer/) with eight bytes per element. Both numeric literals and scalar inputs to `run()` must be finite JavaScript numbers. They keep their full precision and the sign of zero. Buffers can also contain infinities and NaNs.",
      "Use `add`, `sub`, `mul`, `div`, `abs`, `sqrt` and `fma` for arithmetic. In `x.mul(y).add(z)` the product rounds to double precision before the addition. In `x.fma(y, z)` the result rounds once at the end. On x64 a generated loop with `fma` also needs FMA support.",
      kernelMask,
      floatComparisons,
      kernelReduction,
      "The [double-precision reduction rules](/std/simd-reductions/) use four accumulators. `x.dot(y)` rounds each product to f64 before summing. The extrema propagate NaN and choose −0 for the minimum of mixed zeros or +0 for the maximum. Empty inputs give +0 for `sum` and `dot`, `Infinity` for `min` and `-Infinity` for `max`.",
      kernelBuild,
      floatCompiler,
      kernelAot,
      "Each AVX2 vector holds four doubles and each NEON vector holds two. Use [`kernelF32`](/std/simd-kernel-f32/) when single precision is sufficient and you want to halve the buffer size.",
    ],
    edgeCases: kernelErrors,
    examples: [
      {
        title: "Convert timestamps in milliseconds to elapsed microseconds",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const elapsed = Simd.kernelF64((t, origin) => t.sub(origin).mul(1_000));
const start = 1_700_000_000_000;
const times = Float64Array.of(start, start + 0.125, start + 1.5);
elapsed.run(times, times, start); // [0, 125, 1500]`,
      },
      {
        title: "Sum positive readings with individual or shared weights",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const weighted = Simd.kernelF64((value, weight) => {
  const positive = value.greaterThan(0).select(value, 0);
  return positive.dot(weight);
});
const values = Float64Array.of(1.25, NaN, -2, 4.5);
weighted.run(values, Float64Array.of(0.5, 1, 1, 2)); // 9.625
weighted.run(values, 2); // 11.5`,
      },
      {
        title: "Recover the rounding error of a product",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const residual = Simd.kernelF64((x) => {
  const rounded = x.mul(x);
  return x.fma(x, rounded.mul(-1));
});
const x = Float64Array.of(134_217_729);
residual.run(x, x); // [1]`,
      },
    ],
    related: ["simd", "simd-kernel-f32", "simd-kernel-i32", "simd-buffers", "simd-reductions"],
    aliases: ["KernelF64.run", "F64Expr", "ReductionF64.run", "F64ReductionExpr", "double precision"],
  },
  {
    slug: "simd-kernel-i32",
    name: "Simd.kernelI32()",
    kind: "function",
    summary: "Transform a batch of signed 32-bit integers or reduce it to one integer.",
    declaration: ["Simd.kernelI32", "KernelI32", "ReductionI32", "I32Expr", "MaskExpr"],
    returns:
      "A reusable `KernelI32` whose `run(dst, ...inputs)` writes to the destination, or a `ReductionI32` whose `run(...inputs)` returns a signed 32-bit integer.",
    notes: [
      kernelDefinition,
      kernelConstants,
      kernelInputs,
      "Literals and scalar inputs to `run()` must be integers from −2147483648 through 2147483647. The host checks this range before any arithmetic.",
      "Each `add`, `sub` and `mul` keeps the low 32 bits of the result. Multiplication has the same behavior as `Math.imul`. Comparisons use signed values, including after an overflow.",
      kernelMask,
      kernelReduction,
      "Every sum and product in `sum` and `dot` wraps to 32 bits. The extrema compare signed values. On empty inputs, `sum` and `dot` return 0, `min` returns 2147483647 and `max` returns −2147483648.",
      "Pass an `Int32Array` or a [`NativeBuffer`](/std/native-buffer/) for each range. The [buffer rules](/std/simd-buffers/) allow an input to double as the destination.",
      kernelBuild,
      kernelAot,
    ],
    edgeCases: kernelErrors,
    examples: [
      {
        title: "Clamp readings to individual lower and upper limits",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const clamp = Simd.kernelI32((x, low, high) => {
  const raised = x.lessThan(low).select(low, x);
  return raised.greaterThan(high).select(high, raised);
});
const readings = Int32Array.of(-12, 4, 25);
const low = Int32Array.of(-10, 0, 5);
const high = Int32Array.of(10, 12, 20);
clamp.run(readings, readings, low, high); // [-10, 4, 20]
clamp.run(readings, readings, -5, 5); // [-5, 4, 5]`,
      },
      {
        title: "Compare a product after 32-bit wrapping",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const positiveProduct = Simd.kernelI32((x, y) => {
  const product = x.mul(y);
  return product.greaterThan(0).select(product, 0);
});
const x = Int32Array.of(7, 0x7fff_ffff);
const y = Int32Array.of(3, 2);
positiveProduct.run(x, x, y); // [21, 0] because the second product wraps to -2`,
      },
      {
        title: "Find the highest adjusted score",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const best = Simd.kernelI32((score, bonus) => score.add(bonus).max());
const scores = Int32Array.of(-8, 0x7fff_ffff, 4);
const bonuses = Int32Array.of(4, 1, 3);
best.run(scores, bonuses); // 7 because the second sum wraps to -2147483648`,
      },
    ],
    related: ["simd", "simd-kernel-f32", "simd-kernel-f64", "simd-buffers"],
    aliases: ["KernelI32.run", "I32Expr", "ReductionI32.run", "I32ReductionExpr", "MaskExpr.select"],
  },
  {
    slug: "simd-reductions",
    name: "Simd reductions for F32 and F64",
    kind: "function",
    summary:
      "Compute a sum, dot product, minimum or maximum over a whole range of single- or double-precision numbers.",
    declaration: [
      "Simd.sumF32",
      "Simd.dotF32",
      "Simd.minF32",
      "Simd.maxF32",
      "Simd.sumF64",
      "Simd.dotF64",
      "Simd.minF64",
      "Simd.maxF64",
    ],
    returns: "A single `number` with the precision of the input elements.",
    notes: [
      "`sumF32` uses eight accumulators, adding element `i` to accumulator `i % 8`. It combines pairs first four positions apart, then two, then one.",
      "`sumF64` adds element `i` to accumulator `i % 4`. Given four partial sums `a`, `b`, `c` and `d`, the result is `(a + c) + (b + d)`. Each precision has a fixed order across instruction sets and can give a different result from adding left to right.",
      "`dotF32` and `dotF64` round each product to the input precision before summing in the same order as `sumF32` and `sumF64`, respectively.",
      "The minimum and maximum return NaN if any input is NaN. For mixed zeros the minimum is −0 and the maximum is +0.",
      "To reduce the result of an expression, finish an [F32](/std/simd-kernel-f32/) or [F64](/std/simd-kernel-f64/) kernel with `sum()`, `min()`, `max()` or `dot(rhs)`. For example, `Simd.kernelF32((x, y) => x.sub(y).abs().sum())` totals the absolute differences without allocating an output array.",
    ],
    edgeCases: [
      "For empty ranges, the sum and dot product are +0, the minimum is `Infinity` and the maximum is `-Infinity`.",
    ],
    examples: [
      {
        title: "Compute the length of a vector",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const v = new Float32Array([3, 4]);
Math.sqrt(Simd.dotF32(v, v)); // 5`,
      },
      {
        title: "See how the order of addition affects the sum",
        lang: "ts",
        code: `import { Simd } from "skathi:intrinsics";

const values = Float64Array.of(1e20, 1, -1e20, 2);
Simd.sumF64(values); // 3
values.reduce((sum, value) => sum + value, 0); // 2`,
      },
    ],
    related: ["simd", "simd-buffers", "simd-kernel-f32", "simd-kernel-f64", "simd-kernel-i32"],
    aliases: [
      "Simd.sumF32",
      "Simd.dotF32",
      "Simd.minF32",
      "Simd.maxF32",
      "Simd.sumF64",
      "Simd.dotF64",
      "Simd.minF64",
      "Simd.maxF64",
      "dot product",
    ],
  },
  {
    slug: "cpu",
    name: "Cpu",
    kind: "object",
    summary: "Reports the architecture and instruction sets available to this process.",
    declaration: true,
    notes: [
      "`Cpu.arch` is the process architecture, as in [`os.arch`](/std/os/). Under emulation the physical machine can have a different architecture.",
      'Each read of `Cpu.features` returns a fresh snapshot. To check a single feature, use `Cpu.supports("avx2")` or `Avx2.isSupported`. Both give the same answer for the life of the process.',
      "The official Windows and Linux x64 hosts [require x86-64-v3](/guides/system-requirements/#cpu-requirements), which includes AVX2 and FMA. Check capabilities when targeting multiple architectures or custom hosts.",
    ],
    edgeCases: ["`Cpu.supports()` returns false for an unknown feature name and throws `TypeError` for a non-string."],
    examples: [
      {
        title: "Record the available instruction sets",
        lang: "ts",
        code: `import { Cpu } from "skathi:intrinsics";

console.log(Cpu.arch, [...Cpu.features]);
console.log(Cpu.supports("sse4.1"));`,
      },
    ],
    related: ["instruction-sets", "simd", "os"],
    aliases: ["Cpu.supports", "Cpu.features", "CPU features"],
  },
  {
    slug: "instruction-sets",
    name: "Instruction sets",
    kind: "namespace",
    summary: "Choose an explicit SSE, AVX, FMA or NEON implementation for an operation.",
    declaration: [
      "Avx2.isSupported",
      "Avx2.vectorBytes",
      "Avx2.lanesF32",
      "Avx2.lanesF64",
      "Avx2.lanesI32",
      "Avx2.lanesU8",
      "Avx2.addI32",
    ],
    values: [
      { value: "Sse, Avx", status: OK, note: "F32 arithmetic, comparisons, mulAddF32 and reductions." },
      { value: "Sse2, Avx", status: OK, note: "F64 arithmetic, comparisons, selectF64, mulAddF64 and reductions." },
      {
        value: "Sse2, Avx2",
        status: OK,
        note: "Integer addition, subtraction, comparisons and shifts, byte arithmetic and bitwise operations, selectF32 and selectI32.",
      },
      { value: "Sse41, Avx2", status: OK, note: "mulI32." },
      { value: "Ssse3, Avx2", status: OK, note: "shuffleBytes." },
      { value: "Fma", status: OK, note: "fmaF32 and fmaF64." },
      { value: "Sse3, Sse42", status: OK, note: "Capability and vector width only." },
      { value: "Neon", status: OK, note: "All buffer operations and reductions on ARM64." },
    ],
    notes: [
      "Import any instruction set on any platform. Read `isSupported` before using its methods. Use [`Simd`](/std/simd/) for automatic selection, including a scalar fallback.",
      "Every set has the properties shown for `Avx2`. The lane counts give the number of elements per vector. AVX, AVX2 and FMA use 32-byte vectors, the other sets 16. One call processes the entire range.",
      'In apps and workers, `sk build` can replace a direct check such as `Avx2.isSupported` or `Cpu.supports("avx2")` with a constant before [AOT compilation](/guides/aot/). Use a named import, an aliased import or a module namespace, and a string literal for `Cpu.supports()`.',
      "The build uses the target host’s CPU requirements. It can fold guaranteed features to true and features of a different architecture to false. Optional features and builds without that host information keep runtime checks. `sk dev` checks the current process.",
    ],
    edgeCases: ["Calling a method of an unavailable set throws `NotSupportedError`."],
    examples: [
      {
        title: "Run an AVX2 implementation when supported",
        lang: "ts",
        code: `import { Avx2, Simd } from "skathi:intrinsics";

const counters = new Int32Array(1024);
const increments = new Int32Array(1024).fill(1);
if (Avx2.isSupported) {
  Avx2.addI32(counters, counters, increments);
} else {
  Simd.addI32(counters, counters, increments);
}`,
      },
    ],
    related: ["simd", "cpu", "simd-buffers"],
    aliases: [
      "Sse",
      "Sse2",
      "Sse3",
      "Ssse3",
      "Sse41",
      "Sse42",
      "Avx",
      "Avx2",
      "Fma",
      "Neon",
      "isSupported",
      "Avx2.isSupported",
    ],
  },
];

export const intrinsics = section(
  "skathi:intrinsics",
  { worker: true },
  drafts.map((d): Draft => ({ since: "0.13.0", ...d })),
);
