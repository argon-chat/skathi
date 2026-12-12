import type { NativeBuffer } from "./memory";

export type CpuFeature = "sse" | "sse2" | "sse3" | "ssse3" | "sse4.1" | "sse4.2" | "avx" | "avx2" | "fma" | "neon";

export interface CpuInfo {
  /** The architecture of this process, including when it runs under emulation. */
  readonly arch: "x64" | "arm64";
  readonly features: ReadonlySet<CpuFeature>;
  supports(feature: CpuFeature): boolean;
}

export type F32Buffer = NativeBuffer | Float32Array<ArrayBuffer>;
export type F64Buffer = NativeBuffer | Float64Array<ArrayBuffer>;
export type I32Buffer = NativeBuffer | Int32Array<ArrayBuffer>;
export type I64Buffer = NativeBuffer | BigInt64Array<ArrayBuffer>;
export type U8Buffer = NativeBuffer | Uint8Array<ArrayBuffer>;

interface InstructionSet<Bytes extends 16 | 32> {
  /** A call on this instruction set throws NotSupportedError when false. */
  readonly isSupported: boolean;
  readonly vectorBytes: Bytes;
  readonly lanesF32: Bytes extends 16 ? 4 : 8;
  readonly lanesF64: Bytes extends 16 ? 2 : 4;
  readonly lanesI32: Bytes extends 16 ? 4 : 8;
  readonly lanesU8: Bytes;
}

interface FloatOps {
  addF32(dst: F32Buffer, a: F32Buffer, b: F32Buffer): void;
  subF32(dst: F32Buffer, a: F32Buffer, b: F32Buffer): void;
  mulF32(dst: F32Buffer, a: F32Buffer, b: F32Buffer): void;
  divF32(dst: F32Buffer, a: F32Buffer, b: F32Buffer): void;
  sqrtF32(dst: F32Buffer, a: F32Buffer): void;
  absF32(dst: F32Buffer, a: F32Buffer): void;
  /** Equal lanes give -1, including opposite signed zeros. NaN gives 0. */
  equalF32(dst: I32Buffer, a: F32Buffer, b: F32Buffer): void;
  /** Writes -1 for each true comparison and 0 otherwise. */
  greaterThanF32(dst: I32Buffer, a: F32Buffer, b: F32Buffer): void;
  lessThanF32(dst: I32Buffer, a: F32Buffer, b: F32Buffer): void;
  /** Rounds a × b to f32, then adds c and rounds again. */
  mulAddF32(dst: F32Buffer, a: F32Buffer, b: F32Buffer, c: F32Buffer): void;
  sumF32(source: F32Buffer): number;
  dotF32(a: F32Buffer, b: F32Buffer): number;
  minF32(source: F32Buffer): number;
  maxF32(source: F32Buffer): number;
}

interface DoubleOps {
  addF64(dst: F64Buffer, a: F64Buffer, b: F64Buffer): void;
  subF64(dst: F64Buffer, a: F64Buffer, b: F64Buffer): void;
  mulF64(dst: F64Buffer, a: F64Buffer, b: F64Buffer): void;
  divF64(dst: F64Buffer, a: F64Buffer, b: F64Buffer): void;
  sqrtF64(dst: F64Buffer, a: F64Buffer): void;
  absF64(dst: F64Buffer, a: F64Buffer): void;
  /** Equal lanes give -1n, including opposite signed zeros. NaN gives 0n. */
  equalF64(dst: I64Buffer, a: F64Buffer, b: F64Buffer): void;
  greaterThanF64(dst: I64Buffer, a: F64Buffer, b: F64Buffer): void;
  lessThanF64(dst: I64Buffer, a: F64Buffer, b: F64Buffer): void;
  /** Each bit set in mask selects the corresponding bit of a, each clear bit that of b. */
  selectF64(dst: F64Buffer, mask: I64Buffer, a: F64Buffer, b: F64Buffer): void;
  /** Rounds a × b to f64, then adds c and rounds again. */
  mulAddF64(dst: F64Buffer, a: F64Buffer, b: F64Buffer, c: F64Buffer): void;
  sumF64(source: F64Buffer): number;
  dotF64(a: F64Buffer, b: F64Buffer): number;
  minF64(source: F64Buffer): number;
  maxF64(source: F64Buffer): number;
}

interface FusedOps {
  /** Rounds a × b + c to f32 once, at the end. */
  fmaF32(dst: F32Buffer, a: F32Buffer, b: F32Buffer, c: F32Buffer): void;
  /** Rounds a × b + c to f64 once, at the end. */
  fmaF64(dst: F64Buffer, a: F64Buffer, b: F64Buffer, c: F64Buffer): void;
}

interface IntegerOps {
  addI32(dst: I32Buffer, a: I32Buffer, b: I32Buffer): void;
  subI32(dst: I32Buffer, a: I32Buffer, b: I32Buffer): void;
  equalI32(dst: I32Buffer, a: I32Buffer, b: I32Buffer): void;
  greaterThanI32(dst: I32Buffer, a: I32Buffer, b: I32Buffer): void;
  lessThanI32(dst: I32Buffer, a: I32Buffer, b: I32Buffer): void;
  /** Each bit set in mask selects the corresponding bit of a, each clear bit that of b. */
  selectI32(dst: I32Buffer, mask: I32Buffer, a: I32Buffer, b: I32Buffer): void;
  shiftLeftI32(dst: I32Buffer, a: I32Buffer, bits: number): void;
  /** Arithmetic right shift by 0 to 31 bits. */
  shiftRightI32(dst: I32Buffer, a: I32Buffer, bits: number): void;
  addSaturateU8(dst: U8Buffer, a: U8Buffer, b: U8Buffer): void;
  subSaturateU8(dst: U8Buffer, a: U8Buffer, b: U8Buffer): void;
  andU8(dst: U8Buffer, a: U8Buffer, b: U8Buffer): void;
  orU8(dst: U8Buffer, a: U8Buffer, b: U8Buffer): void;
  xorU8(dst: U8Buffer, a: U8Buffer, b: U8Buffer): void;
  /** (~a) & b. */
  andNotU8(dst: U8Buffer, a: U8Buffer, b: U8Buffer): void;
  /** Each bit set in mask selects the corresponding bit of a, each clear bit that of b. */
  selectF32(dst: F32Buffer, mask: I32Buffer, a: F32Buffer, b: F32Buffer): void;
}

interface MultiplyOps {
  mulI32(dst: I32Buffer, a: I32Buffer, b: I32Buffer): void;
}

interface ShuffleOps {
  /** In each 16-byte block, the mask's low nibble selects a byte. A set high bit writes zero. */
  shuffleBytes(dst: U8Buffer, source: U8Buffer, mask: U8Buffer): void;
}

declare const expression: unique symbol;

/** A comparison within a kernel. Both alternatives are evaluated before selection. */
export interface MaskExpr<T extends F32Expr | F64Expr | I32Expr> {
  /** @internal */
  readonly [expression]: "mask";
  select(whenTrue: T | number, whenFalse: T | number): T;
}

/** A float expression in one kernel. Numeric operands are literals that must stay finite when rounded to f32. */
export interface F32Expr {
  /** @internal */
  readonly [expression]: "f32";
  add(rhs: F32Expr | number): F32Expr;
  sub(rhs: F32Expr | number): F32Expr;
  mul(rhs: F32Expr | number): F32Expr;
  div(rhs: F32Expr | number): F32Expr;
  abs(): F32Expr;
  sqrt(): F32Expr;
  /** Rounds this × b + c once. */
  fma(b: F32Expr | number, c: F32Expr | number): F32Expr;
  equal(rhs: F32Expr | number): MaskExpr<F32Expr>;
  lessThan(rhs: F32Expr | number): MaskExpr<F32Expr>;
  greaterThan(rhs: F32Expr | number): MaskExpr<F32Expr>;
  sum(): F32ReductionExpr;
  min(): F32ReductionExpr;
  max(): F32ReductionExpr;
  /** Rounds each product to f32 before summing. */
  dot(rhs: F32Expr | number): F32ReductionExpr;
}

/** A double-precision expression in one kernel. Numeric operands must be finite literals. */
export interface F64Expr {
  /** @internal */
  readonly [expression]: "f64";
  add(rhs: F64Expr | number): F64Expr;
  sub(rhs: F64Expr | number): F64Expr;
  mul(rhs: F64Expr | number): F64Expr;
  div(rhs: F64Expr | number): F64Expr;
  abs(): F64Expr;
  sqrt(): F64Expr;
  /** Rounds this × b + c once. */
  fma(b: F64Expr | number, c: F64Expr | number): F64Expr;
  equal(rhs: F64Expr | number): MaskExpr<F64Expr>;
  lessThan(rhs: F64Expr | number): MaskExpr<F64Expr>;
  greaterThan(rhs: F64Expr | number): MaskExpr<F64Expr>;
  sum(): F64ReductionExpr;
  min(): F64ReductionExpr;
  max(): F64ReductionExpr;
  /** Rounds each product to f64 before summing. */
  dot(rhs: F64Expr | number): F64ReductionExpr;
}

/** An integer expression in one kernel. Literals must fit a signed i32. Arithmetic wraps modulo 2³². */
export interface I32Expr {
  /** @internal */
  readonly [expression]: "i32";
  add(rhs: I32Expr | number): I32Expr;
  sub(rhs: I32Expr | number): I32Expr;
  mul(rhs: I32Expr | number): I32Expr;
  equal(rhs: I32Expr | number): MaskExpr<I32Expr>;
  lessThan(rhs: I32Expr | number): MaskExpr<I32Expr>;
  greaterThan(rhs: I32Expr | number): MaskExpr<I32Expr>;
  sum(): I32ReductionExpr;
  min(): I32ReductionExpr;
  max(): I32ReductionExpr;
  /** Products and sums wrap to signed 32 bits. */
  dot(rhs: I32Expr | number): I32ReductionExpr;
}

/** Return this expression from the float kernel callback to reduce the batch to one number. */
export interface F32ReductionExpr {
  /** @internal */
  readonly [expression]: "f32-reduction";
}

/** Return this expression from the double-precision kernel callback to reduce the batch to one number. */
export interface F64ReductionExpr {
  /** @internal */
  readonly [expression]: "f64-reduction";
}

/** Return this expression from the integer kernel callback to reduce the batch to one number. */
export interface I32ReductionExpr {
  /** @internal */
  readonly [expression]: "i32-reduction";
}

export interface ReductionF32 {
  /** Pass only the inputs through the last one used. A scalar in b or c applies to every element of a. */
  run(a: F32Buffer, b?: F32Buffer | number, c?: F32Buffer | number): number;
}

export interface ReductionF64 {
  /** Pass only the inputs through the last one used. A scalar in b or c applies to every element of a. */
  run(a: F64Buffer, b?: F64Buffer | number, c?: F64Buffer | number): number;
}

export interface ReductionI32 {
  /** Pass only the inputs through the last one used. A scalar in b or c applies to every element of a. */
  run(a: I32Buffer, b?: I32Buffer | number, c?: I32Buffer | number): number;
}

export interface KernelF32 {
  /** Pass inputs through the last one used. A scalar in b or c applies to every element of a. */
  run(dst: F32Buffer, a: F32Buffer, b?: F32Buffer | number, c?: F32Buffer | number): void;
}

export interface KernelF64 {
  /** Pass inputs through the last one used. A scalar in b or c applies to every element of a. */
  run(dst: F64Buffer, a: F64Buffer, b?: F64Buffer | number, c?: F64Buffer | number): void;
}

export interface KernelI32 {
  /** Pass inputs through the last one used. A scalar in b or c applies to every element of a. */
  run(dst: I32Buffer, a: I32Buffer, b?: I32Buffer | number, c?: I32Buffer | number): void;
}

interface BufferOps extends FloatOps, DoubleOps, FusedOps, IntegerOps, MultiplyOps, ShuffleOps {}

/** Synchronous operations over equal byte ranges. The destination may coincide exactly with an input. */
export interface SimdOps extends BufferOps {
  /** End the expression with sum, min, max or dot to return one number from run(). */
  kernelF32(build: (a: F32Expr, b: F32Expr, c: F32Expr) => F32ReductionExpr): ReductionF32;
  /** Describes a pure f32 expression with up to 64 operations and 16 distinct constants. */
  kernelF32(build: (a: F32Expr, b: F32Expr, c: F32Expr) => F32Expr): KernelF32;
  /** End the expression with sum, min, max or dot to return one number from run(). */
  kernelF64(build: (a: F64Expr, b: F64Expr, c: F64Expr) => F64ReductionExpr): ReductionF64;
  /** Describes a pure f64 expression with up to 64 operations and 16 distinct constants. */
  kernelF64(build: (a: F64Expr, b: F64Expr, c: F64Expr) => F64Expr): KernelF64;
  /** End the expression with sum, min, max or dot to return one signed integer from run(). */
  kernelI32(build: (a: I32Expr, b: I32Expr, c: I32Expr) => I32ReductionExpr): ReductionI32;
  /** Describes a pure signed i32 expression with up to 64 operations and 16 distinct constants. */
  kernelI32(build: (a: I32Expr, b: I32Expr, c: I32Expr) => I32Expr): KernelI32;
}

declare const __sk_std: {
  intrinsics: {
    Cpu: CpuInfo;
    Simd: SimdOps;
    Sse: InstructionSet<16> & FloatOps;
    Sse2: InstructionSet<16> & IntegerOps & DoubleOps;
    Sse3: InstructionSet<16>;
    Ssse3: InstructionSet<16> & ShuffleOps;
    Sse41: InstructionSet<16> & MultiplyOps;
    Sse42: InstructionSet<16>;
    Avx: InstructionSet<32> & FloatOps & DoubleOps;
    Avx2: InstructionSet<32> & IntegerOps & MultiplyOps & ShuffleOps;
    Fma: InstructionSet<32> & FusedOps;
    Neon: InstructionSet<16> & BufferOps;
  };
};

// The dev loader imports the whole registry even when using a host that predates this module.
export const Cpu = __sk_std.intrinsics?.Cpu;
/** Picks a native implementation for the current processor, with a scalar fallback. */
export const Simd = __sk_std.intrinsics?.Simd;
export const Sse = __sk_std.intrinsics?.Sse;
export const Sse2 = __sk_std.intrinsics?.Sse2;
export const Sse3 = __sk_std.intrinsics?.Sse3;
export const Ssse3 = __sk_std.intrinsics?.Ssse3;
export const Sse41 = __sk_std.intrinsics?.Sse41;
export const Sse42 = __sk_std.intrinsics?.Sse42;
export const Avx = __sk_std.intrinsics?.Avx;
export const Avx2 = __sk_std.intrinsics?.Avx2;
export const Fma = __sk_std.intrinsics?.Fma;
export const Neon = __sk_std.intrinsics?.Neon;
