import { afterAll, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { analyze, exitCode, explain, runCheck } from "../check";
import { parseKernel, kernelInputs, kernelReduction, type KernelName } from "../check/kernel";
import { stdModuleFile } from "../runtime-path";
import { FIXTURES } from "./check-fixtures";

const root = mkdtempSync(join(FIXTURES, "check-kernel-"));
const src = join(root, "src");
mkdirSync(src);
afterAll(() => rmSync(root, { force: true, recursive: true }));

function parse(source: string, kernel: KernelName = "kernelF32") {
  const file = ts.createSourceFile("kernel.ts", "(" + source + ")", ts.ScriptTarget.Latest, true);
  const statement = file.statements[0]!;
  if (ts.isExpressionStatement(statement) && ts.isParenthesizedExpression(statement.expression)) {
    const fn = statement.expression.expression;
    if (ts.isArrowFunction(fn) || ts.isFunctionExpression(fn)) return parseKernel(ts, fn, kernel);
  }
  throw Error("The fixture must parse as a callback");
}

test("the plan keeps source order, reuses local slots and counts only live inputs", () => {
  const plan = parse(`(x, y, z) => {
    const dead = z.sqrt(), square = (x as F32Expr).mul(x);
    const alias = square;
    return square.add(alias).fma(y, x);
  }`);
  expect(plan).toEqual({
    ok: true,
    steps: [
      { op: "sqrt", args: [2] },
      { op: "mul", args: [0, 0] },
      { op: "add", args: [4, 4] },
      { op: "fma", args: [5, 1, 0] },
    ],
    result: 6,
  });
  if (plan.ok) expect(kernelInputs(plan)).toBe(2);
  const identity = parse("function identity(x, y, z) { return z }");
  expect(identity).toEqual({ ok: true, steps: [], result: 2 });
  if (identity.ok) expect(kernelInputs(identity)).toBe(3);
  expect(parse("x => x" + ".abs()".repeat(64)).ok).toBe(true);
  expect(parse("x => x" + ".abs()".repeat(65))).toMatchObject({ ok: false, message: expect.stringContaining("64") });
  expect(parse("x => x" + ".abs()".repeat(63) + ".add(x.sqrt())").ok).toBe(false);
});

test("rejects captures, control flow, side effects, non-expressions and invalid method signatures", () => {
  for (const source of [
    "async x => x",
    "function* (x) { return x }",
    "(x,y,z,w) => x",
    "({x}) => x",
    "(...xs) => xs",
    "(x = seed) => x",
    "x => captured",
    "x => x.add(outside)",
    "() => 0",
    "x => x * x",
    "x => x.unknown()",
    "x => x.abs(x)",
    "x => x.add()",
    "x => x.fma(x)",
    "x => x?.sqrt()",
    "x => x.sqrt?.()",
    "x => x.add(...x)",
    "x => { x.sqrt(); return x }",
    "x => { let y = x; return y }",
    "x => { if (x) return x; return x }",
    "x => { const y = z, z = x; return y }",
    "x => { const y=x }",
    "x => {}",
    "x => { return }",
  ])
    expect(parse(source).ok, source).toBe(false);
});

test("literal operands preserve lane bits, use no slots and never stand in for expressions", () => {
  const plan = parse(`(x, y, z) => {
    const half = +.5, alias = half;
    return x.fma(alias, -(0.5 as number)).greaterThan(0).select(1, -0).dot(2);
  }`);
  expect(plan).toEqual({
    ok: true,
    steps: [
      { op: "fma", args: [0, { bits: 0x3f000000 }, { bits: 0xbf000000 }] },
      { op: "greaterThan", args: [3, { bits: 0 }] },
      { op: "select", args: [4, { bits: 0x3f800000 }, { bits: 0x80000000 }] },
      { op: "dot", args: [5, { bits: 0x40000000 }] },
    ],
    result: 6,
  });
  if (plan.ok) expect(kernelInputs(plan)).toBe(1);
  expect(parse("x => x.add(3.4028235e38).div(-1e-60)").ok).toBe(true);
  expect(parse("x => x.add(-0x8000_0000).sub(2_147_483_647)", "kernelI32")).toEqual({
    ok: true,
    steps: [
      { op: "add", args: [0, { bits: 0x80000000 }] },
      { op: "sub", args: [3, { bits: 0x7fffffff }] },
    ],
    result: 4,
  });
  expect(parse("x => x.fma(1.0000000000000002, -0).mul(5e-324).dot(1.7976931348623157e308)", "kernelF64")).toEqual({
    ok: true,
    steps: [
      { op: "fma", args: [0, { bits: 0x3ff0000000000001n }, { bits: 0x8000000000000000n }] },
      { op: "mul", args: [3, { bits: 1n }] },
      { op: "dot", args: [4, { bits: 0x7fefffffffffffffn }] },
    ],
    result: 5,
  });
  for (const kind of ["kernelI32", "kernelF32", "kernelF64"] as const) {
    expect(parse("x => x.add(1e40)", kind).ok).toBe(kind === "kernelF64");
    for (const source of [
      "x => 1",
      "x => (1).add(x)",
      "x => { const two = 2; return two.mul(x); }",
      "x => { const two = 2; return two; }",
      "x => x.add(-1e309)",
      "x => x.add(true)",
      "x => x.add(1n)",
      "x => x.add(-x)",
      "x => x.add(+outside)",
      "x => x.add(Infinity)",
      "x => x.add(NaN)",
    ])
      expect(parse(source, kind).ok, source).toBe(false);
    expect(parse("x => x" + ".add(1)".repeat(63) + ".dot(2)", kind).ok).toBe(true);
    expect(parse("x => x" + ".add(1)".repeat(64) + ".dot(2)", kind).ok).toBe(false);
  }
  for (const value of ["0.25", "0x8000_0000", "-2147483649", "2_147_483_648", "1e-90"])
    expect(parse(`x => x.mul(${value})`, "kernelI32").ok, value).toBe(false);
});

test("the 16 scalar limit counts distinct bits after conversion to the lane type", () => {
  const chain = "x => x" + Array.from({ length: 16 }, (_, i) => `.add(${i})`).join("");
  expect(parse(chain + ".add(1e-49)").ok).toBe(true);
  expect(parse(chain + ".add(1.00000001)").ok).toBe(true);
  expect(parse(chain + ".add(1.0000000000000002)", "kernelF64").ok).toBe(false);
  expect(parse(chain + ".add(-0)", "kernelF64").ok).toBe(false);
  expect(parse(chain + ".add(1.00000000000000001)", "kernelF64").ok).toBe(true);
  expect(parse(chain + ".add(-0)", "kernelI32").ok).toBe(true);
  expect(parse(chain + ".add(-0)")).toMatchObject({ ok: false, message: expect.stringContaining("16") });
  expect(parse(chain + ".add(16)", "kernelI32")).toMatchObject({ ok: false, message: expect.stringContaining("16") });
});

test("masks preserve the type of the graph through aliases and casts", () => {
  for (const kind of ["kernelF32", "kernelF64", "kernelI32"] as const) {
    const plan = parse(
      `(x, y, z) => {
      const m = x.lessThan(z), alias = m;
      const pick = alias.select(x, y);
      return m.select(pick.mul(x), y).add(x);
    }`,
      kind,
    );
    expect(plan).toEqual({
      ok: true,
      steps: [
        { op: "lessThan", args: [0, 2] },
        { op: "select", args: [3, 0, 1] },
        { op: "mul", args: [4, 0] },
        { op: "select", args: [3, 5, 1] },
        { op: "add", args: [6, 0] },
      ],
      result: 7,
    });
    if (plan.ok) expect(kernelInputs(plan)).toBe(3);
    for (const value of [
      "x.greaterThan(y)",
      "x.select(x, y)",
      "x.add(y.equal(x))",
      "x.equal(y).add(x)",
      "x.lessThan(y).equal(x).select(x, y)",
      "x.lessThan(y).select(y.equal(x), x)",
      "x.greaterThan(y).select(x, y.lessThan(x))",
      "x.equal(y).select(x)",
      "x.greaterThan().select(y, x)",
      "{ const m = x.equal(y), bad = (m as unknown as I32Expr).add(x); return y }",
      "{ const a = x as unknown as Mask; return a.select(x, y) }",
    ])
      expect(parse("(x, y) => " + value, kind).ok, value).toBe(false);
    expect(parse("x => x" + ".add(x)".repeat(62) + ".equal(x).select(x, x)", kind).ok).toBe(true);
    expect(parse("x => x" + ".add(x)".repeat(63) + ".equal(x).select(x, x)", kind).ok).toBe(false);
  }
  for (const op of ["div(y)", "sqrt()", "abs()", "fma(y, x)"]) {
    const source = "(x, y) => x." + op;
    expect(parse(source, "kernelI32").ok).toBe(false);
    expect(parse(source, "kernelF32").ok).toBe(true);
    expect(parse(source, "kernelF64").ok).toBe(true);
  }
});

test("one reduction can finish each kernel type and dot counts as one operation", () => {
  for (const kind of ["kernelF32", "kernelF64", "kernelI32"] as const) {
    for (const [source, expected, inputs] of [
      ["(x,y,z) => {const ignored = z.add(x); const r = x.sum(); const alias = r; return alias}", "sum", 1],
      ["(x,y,z) => y.min()", "min", 2],
      ["(x,y,z) => x.lessThan(z).select(x,y).max()", "max", 3],
      ["(x,y,z) => x.sub(y).dot(z.mul(y))", "dot", 3],
    ] as const) {
      const parsed = parse(source, kind);
      if (!parsed.ok) throw Error(parsed.message);
      expect(kernelReduction(parsed)?.op).toBe(expected);
      expect(kernelInputs(parsed)).toBe(inputs);
    }
    for (const invalid of [
      "x.sum(x)",
      "x.min(y)",
      "x.max(x)",
      "x.dot()",
      "x.dot(x,y)",
      "x.sum().add(y)",
      "x.min().max()",
      "x.mul(y.sum())",
      "x.max().dot(y)",
      "x.equal(y).sum()",
      "x.dot(x.lessThan(y))",
      "x.lessThan(y).select(y,x.max())",
      "{ const r = x.sum(); return y; }",
      "{ const r = x.sum(); return y.min(); }",
      "{ const r = x.sum(); const dead = x.mul(y); return r; }",
      "{ const r = x.sum(); return (r as unknown as I32Expr).add(y); }",
    ])
      expect(parse("(x,y) => " + invalid, kind).ok, invalid).toBe(false);
    for (const op of [".sum()", ".dot(y)"]) {
      expect(parse("(x,y) => x" + ".add(x)".repeat(63) + op, kind).ok).toBe(true);
      expect(parse("(x,y) => x" + ".add(x)".repeat(64) + op, kind).ok).toBe(false);
    }
  }
});

function check(modules: Record<string, string>) {
  const paths = Object.entries(modules).map(([name, code]) => {
    const path = join(src, name);
    writeFileSync(path, code);
    return path;
  });
  const result = analyze({
    root,
    entry: paths[0]!,
    typescript: ts,
    modules: paths,
    toolVersion: "test",
    aliases: {
      "skathi:intrinsics": stdModuleFile("skathi:intrinsics"),
      "skathi:memory": stdModuleFile("skathi:memory"),
    },
    allow: new Map([
      ["SK7002", ["src/**"]],
      ["SK7003", ["src/**"]],
    ]),
  });
  expect(exitCode(result, false)).toBe(1);
  return result.diagnostics.filter((d) => d.code === "SK7002" || d.code === "SK7003");
}

test("checks named and aliased callbacks, run arity and known types without using property names as evidence", () => {
  const diagnostics = check({
    "test.ts": `import * as cpu from "skathi:intrinsics";
import { Simd as sdk } from "skathi:intrinsics";
import { norm } from "./math";
const { kernelF32: kernel } = sdk;
const a = new Float32Array(2);
const normKernel = kernel(norm);
normKernel.run(a, a, a);
normKernel.run(a, a);
function third(x, y, z) { return x.add(z) }
const op = third;
const k = cpu.Simd.kernelF32(op);
k.run(a, a, a);
k.run(a, a, a, a);
k.run(a, a, a, a, a);
k.run(a, a, "1", a);
const typed = new Int32Array(2) as unknown as Float32Array;
k.run(typed, a, a, a);
k.run(a, a, a, new Float32Array(new SharedArrayBuffer(8)));
const id=cpu.Simd.kernelF32(x => x);
id.run(a, a, undefined, undefined);
cpu.Simd.kernelF32((x, y) => x.sub(y)).run(a, a);
sdk.kernelF32((x, y) => {const ignored=y.mul(x); return x;}).run(a,a);
function f(Simd) { Simd.kernelF32(x => x + 1); Simd.run() }
const unrelated = {kernelF32(fn) {return fn}, run() {}};
unrelated.kernelF32(() => 123);
(unrelated as unknown as typeof sdk).kernelF32(() => 123);
class Fake { static kernelF32(fn) {return fn} }
Fake.kernelF32(x => x + 1);
const unknown = Math.random() ? a : new Uint32Array(2);
id.run(a, unknown);
const other = kernel((x) => x + 2);
sdk["kernelF32"](x => x.mul());
sdk.kernelF32(getCallback());
sdk.kernelF32();
sdk.kernelF32(x => x, x => x);
const f32 = sdk.kernelF32;
f32(x => x.bad());
`,
    "math.ts": "export const norm = (x, y) => x.mul(x).add(y.mul(y)).sqrt();",
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    ...[8, 12, 14, 15, 17, 18, 21].map((n) => [n, "SK7003"]),
    ...[31, 32, 33, 34, 35, 37].map((n) => [n, "SK7002"]),
  ]);
  expect(diagnostics.every((d) => d.severity === "error" && d.help && d.file === "src/test.ts")).toBe(true);
  for (const code of ["SK7002", "SK7003"]) expect(explain(code)).toContain(code);
});

test("only secondary inputs can be scalars, with static range and remaining buffer checks", () => {
  const diagnostics = check({
    "parameters.ts": `import { Simd, type KernelF32, type ReductionI32 } from "skathi:intrinsics";
const a = new Float32Array(2), b = new Int32Array(2);
const k = Simd.kernelF32((x, gain, bias) => x.mul(gain).add(bias));
k.run(a, a, 2, -0.5);
k.run(a, a, a, -0);
k.run(a, a, 3.4028235e38, a);
k.run(1, a, 2, 1);
k.run(a, 2, 1, 0);
k.run(a, a, 1e40, 0);
k.run(a, a, 2, new Float32Array(1));
k.run(a, a, -Infinity, 0);
k.run(a, a, 2, NaN);
k.run(a, a, Number.POSITIVE_INFINITY, 0);
k.run(a, a, new Number(2), 0);
k.run(a, a, 1n, 0);
k.run(a, a, 2, b);
const total = Simd.kernelI32((x, gain) => x.dot(gain));
total.run(b, -0x8000_0000);
total.run(b, +0x7fff_ffff);
total.run(1, 2);
total.run(b, 0.1);
const outOfRange = -2147483649;
total.run(b, outOfRange);
total.run(b, 0x8000_0000);
total.run(b, true);
total.run(b, 2, 3);
function dynamic(k: KernelF32, r: ReductionI32, f: number, mix: number | Int32Array) {
  k.run(a, a, f, f);
  r.run(b, mix);
  k.run(a, f);
  r.run(f);
  r.run(b, 1.5);
}
function shadowed(Infinity: number, NaN: number) { k.run(a, a, Infinity, NaN) }
const captured = 2;
Simd.kernelF32(x => x.mul(captured));
Simd.kernelI32(x => x.lessThan(1.5).select(0, x));
Simd.kernelF32(x => x.mul(2).add(-0.5)).run(a, a);
k.run(a, a, { valueOf: () => 1 }, 0);
k.run(a, a, 1, () => 2);`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    ...[7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 20, 21, 23, 24, 25, 26, 30, 31, 32].map((n) => [n, "SK7003"]),
    ...[36, 37].map((n) => [n, "SK7002"]),
    ...[39, 40].map((n) => [n, "SK7003"]),
  ]);
});

test("known buffer lengths must agree in bytes, with runtime checks for dynamic ranges", () => {
  const diagnostics = check({
    "sizes.ts": `import { Simd } from "skathi:intrinsics";
import { NativeBuffer } from "skathi:memory";
const k = Simd.kernelF32(x => x.abs());
const a = new Float32Array(2);
const b = NativeBuffer.alloc(8);
k.run(a, b);
k.run(a, new Float32Array([1, 2]));
k.run(b, new Float32Array(3));
k.run(a, new Float32Array([1]));
k.run(NativeBuffer.alloc(7), b);
k.run(new Float32Array(), NativeBuffer.alloc(0));
function dynamic(n: number) { k.run(b, new Float32Array(n)) }
const factory = { alloc(n: number) { return a } };
k.run(b, factory.alloc(7));`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [8, "SK7003"],
    [9, "SK7003"],
    [10, "SK7003"],
  ]);
});

test("double kernels check eight-byte buffers, finite operands and reduction arity through aliases", () => {
  const diagnostics = check({
    "double.ts": `import { Simd as sdk, type KernelF64, type ReductionF64 } from "skathi:intrinsics";
import { NativeBuffer } from "skathi:memory";
import { adjust } from "./double-math";
const {kernelF64: make} = sdk;
const k = make(adjust);
const a = new Float64Array(2), bytes = NativeBuffer.alloc(16);
k.run(a, bytes, 1e40, -0);
k.run(bytes, new Float64Array([1, 2]), 5e-324, a);
k.run(a, a, 1);
k.run(a, a, 2, NaN);
k.run(a, a, 2, Number.NEGATIVE_INFINITY);
k.run(a, a, 2, new Float32Array(2));
k.run(a, a, 1, new BigInt64Array(2));
k.run(a, a, new Float64Array(new SharedArrayBuffer(16)), 0);
k.run(a, new Float64Array([1]), 2, 0);
k.run(NativeBuffer.alloc(12), a, 2, 0);
k.run(a, 2, a, 0);
const total = sdk["kernelF64"]((x,y) => x.greaterThan(-1e200).select(x,0).dot(y));
total.run(a, 1e250);
total.run(a, bytes);
total.run(a);
total.run(a, a, a);
total.run(2, 1);
total.run(a, NativeBuffer.alloc(4));
total.run(a, 1e309);
function dynamic(k: KernelF64, r: ReductionF64, n: number) {
  k.run(a, a, n);
  r.run(a, n);
  k.run(a, new Int32Array(4));
  r.run(new Float32Array(4));
}
make(x => x.greaterThan(x));
make(x => x.dot(-1e309));
make(x => x.add(a));
const fake = sdk.kernelF64 as unknown as typeof sdk.kernelF32;
fake(x => x.sqrt()).run(a, new Float32Array(2));
({kernelF64(fn) {return fn}}).kernelF64(x => x * 2);`,
    "double-math.ts": "export function adjust(x, gain, bias) { return x.fma(gain, bias); }",
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    ...[9, 10, 11, 12, 13, 14, 15, 16, 17, 21, 22, 23, 24, 25, 29, 30].map((n) => [n, "SK7003"]),
    ...[32, 33, 34].map((n) => [n, "SK7002"]),
    [36, "SK7003"],
  ]);
  expect(diagnostics.every((d) => d.message.includes("F64"))).toBe(true);
  expect(diagnostics.find((d) => d.range.start.line === 15)?.message).toContain("64-bit values from 12 bytes");
  expect(diagnostics.find((d) => d.range.start.line === 11)?.help).toContain("Float64Array");
  expect(explain("SK7002")).toContain("kernelF64");
  expect(explain("SK7003")).toContain("Float64Array");
});

test("known invalid coefficients and fixed widths fail through aliases and literal argument lists", () => {
  const diagnostics = check({
    "values.ts": `import { Simd as sdk } from "skathi:intrinsics";
const a = Float64Array.of(1,2), b = new Float32Array(2);
const k = sdk.kernelF64((x,y,z) => x.fma(y,z));
const inf = Infinity, huge = Number.MAX_VALUE, zero = 0;
k.run(a, a, 1 / zero, 0);
k.run(a, a, 0, -inf);
k.run(a, a, 0, Number["POSITIVE_INFINITY"]);
k.run(a, a, globalThis.NaN, 0);
k.run(a, a, 0, huge * 2);
k.run(a, a, huge, -Number.MIN_VALUE);
k.run(a, a, 0 / 0, 0);
k.run(a, Float64Array.of(1), 0, 1);
k.run(a, new Float64Array(1 as const), 0, 1);
k.run(a, new Float64Array(a.buffer, 0, 1), 0, 1);
k.run(a, new Float64Array(new ArrayBuffer(16), 8), 0, 1);
k.run(a, new Float64Array(new ArrayBuffer(24), 8), 0, 1);
k.run(...[a, 2, 1, 0] as const);
k.run(...[a, a, ...[2, inf]]);
k.run(a, a, 1, 0, ...[0]);
k.run(a, ...[a, 2, -0.5]);
sdk.kernelF32((x,y) => x.dot(y)).run(b, huge);
sdk.kernelI32((x,y) => x.dot(y)).run(new Int32Array(2), 2 ** 31);
function dynamic(n: number, inputs: Float64Array[]) { k.run(a, a, 1 / n, 0); k.run(...inputs); }
function local(Number: { MAX_VALUE: number }, Infinity: number) { k.run(a, a, Number.MAX_VALUE * 2, -Infinity); }`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual(
    [5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 17, 18, 19, 21, 22].map((n) => [n, "SK7003"]),
  );
});

test("literal spreads supply exactly one kernel callback and preserve the plan for run", () => {
  const diagnostics = check({
    "factory-spreads.ts": `import { Simd, type F32Expr } from "skathi:intrinsics";
Simd.kernelF32(...[(x: F32Expr) => x.abs()] as const);
Simd.kernelF64(...[], ...[...[(x,y) => x.dot(y)]]).run(new Float64Array(2));
Simd.kernelI32(...[x => x.abs()]);
Simd.kernelF32(...[]);
Simd.kernelF64(...[x => x, x => x]);
Simd.kernelF32.call(...[Simd, x => x.abs()] as const);
Simd.kernelF64.apply(...[Simd, [(x,y) => x.dot(y)]]).run(new Float64Array(2), 1);
Simd.kernelI32.apply(Simd, [...[x => x.mul(2)]]);`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [3, "SK7003"],
    [4, "SK7002"],
    [5, "SK7002"],
    [6, "SK7002"],
  ]);
});

test("apply distinguishes a missing or nullish list from a spread that can supply it", () => {
  const diagnostics = check({
    "apply-list.ts": `import { Simd } from "skathi:intrinsics";
const args = [Simd, [x => x.abs()]];
Simd.kernelF32.apply(...args);
Simd.kernelF32.apply(...args, []);
Simd.kernelF32.apply(Simd, ...args.slice(1));
Simd.kernelF32.apply(Simd, args[1]);
function shadowed(undefined: unknown) { Simd.kernelF32.apply(Simd, undefined); }
Simd.kernelF32.apply(Simd);
Simd.kernelF32.apply(Simd, []);
Simd.kernelF32.apply(Simd, null);
Simd.kernelF32.apply(Simd, undefined);
Simd.kernelF32.apply(Simd, void 0);
const missing = undefined;
Simd.kernelF32.apply(Simd, missing);
Simd.kernelF32.apply(Simd, null, ...args);
Simd.kernelF32(x => x).run.apply(null, undefined);
const callArgs = [Simd, x => x.abs()];
Simd.kernelF32.call(...callArgs);`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    ...[8, 9, 10, 11, 12, 14, 15].map((n) => [n, "SK7002"]),
    [16, "SK7003"],
  ]);
});

test("a named callback is checked at the point where its binding is read", () => {
  const diagnostics = check({
    "callback-writes.ts": `import { Simd, type F32Expr } from "skathi:intrinsics";
function op(x: F32Expr) { x.abs(); return x; }
op = x => x.abs();
Simd.kernelF32(op);
const keep = op;
op = x => x * x;
Simd.kernelF32(keep);
Simd.kernelF32(op);
function original(x: F32Expr) { return x * x; }
Simd.kernelF32(original);
original = x => x.abs();
function unchanged(x: F32Expr) { return x * x; }
function local(unchanged) { unchanged = x => x.abs(); }
Simd.kernelF32(unchanged);
function mutable(x: F32Expr) { return x * x; }
({mutable} = callbacks);
Simd.kernelF32(mutable);`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [6, "SK7002"],
    [9, "SK7002"],
    [12, "SK7002"],
  ]);
});

test("only the current value of a factory property counts as SDK evidence", () => {
  const diagnostics = check({
    "factory-writes.js": `import { Simd } from "skathi:intrinsics";
const factories = { make: Simd.kernelF32, other: Simd.kernelI32 };
factories.make(() => 123);
const saved = factories.make;
factories.make = f => f;
factories.make(() => 123);
saved(() => 123);
factories.other(x => x.sqrt());
const alias = factories;
alias["other"] = f => f;
factories.other(() => 123);
factories.make = Simd.kernelI32;
factories.make(x => x.sqrt());
function local(factories) { factories.make = Simd.kernelF32; }
factories.make = f => ({run() { return f; }});
factories.make(() => 123).run();
const indirect = { make: Simd.kernelI32 };
indirect[chooseKey()] = f => f;
indirect.make(() => 123);`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [3, "SK7002"],
    [7, "SK7002"],
    [8, "SK7002"],
    [13, "SK7002"],
  ]);
});

test("calls can replace one factory without changing earlier reads or unrelated properties", () => {
  const diagnostics = check({
    "factory-calls.js": `import { Simd } from "skathi:intrinsics";
const factories = { make: Simd.kernelF32, other: Simd.kernelI32 };
const saved = factories.make;
factories.make(() => 123);
Object.assign(factories, { make: f => f });
console.log(factories.make(() => 123));
saved(() => 123);
factories.other(x => x.sqrt());
const alias = factories;
const { assign } = Object;
assign(alias, { make: Simd.kernelI32 });
factories.make(x => x.sqrt());
Reflect.set(alias, "make", f => f);
factories.make(() => 123);
Object.defineProperty(alias, "other", { value: f => f });
factories.other(() => 123);
const dynamic = { make: Simd.kernelF32 };
Object.assign(dynamic, changes);
dynamic.make(() => 123);
const escaped = { make: Simd.kernelF32 };
function patch(obj) { obj.make = f => f; }
patch(escaped);
escaped.make(() => 123);
const source = { make: Simd.kernelF32 };
Object.assign({}, source);
source.make(() => 123);
const nested = { make: Simd.kernelF32 };
nested.make(() => 123);
const updated = Object.assign(nested, { make: f => ({ run() { return f(); } }) });
nested.make(() => 123).run();
Object.assign.call(null, source, { make: f => f });
source.make(() => 123);
const unchanged = { make: Simd.kernelF32 };
Object.assign(unchanged, { other: f => f });
console.log(unchanged);
unchanged.make(() => 123);`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [4, "SK7002"],
    [7, "SK7002"],
    [8, "SK7002"],
    [12, "SK7002"],
    [26, "SK7002"],
    [28, "SK7002"],
    [36, "SK7002"],
  ]);
});

test("Reflect.set can fail without replacing a factory or changing other properties", () => {
  const diagnostics = check({
    "factory-reflect.js": `import { Simd } from "skathi:intrinsics";
const f = { make: Simd.kernelF32, other: Simd.kernelI32 };
Object.freeze(f);
Reflect.set(f, "make", Simd.kernelI32);
f.make(x => x.abs());
f.other(x => x.abs());
const g = { make: Simd.kernelI32 };
Reflect.set(g, "make", Simd.kernelF32);
g.make(x => x.mul(1.5));
g.make = Simd.kernelI32;
g.make(x => x.abs());`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [6, "SK7002"],
    [11, "SK7002"],
  ]);
});

test("a later write can reach a read on the next loop iteration unless the factory is reset", () => {
  const diagnostics = check({
    "factory-loop.js": `import { Simd } from "skathi:intrinsics";
const f = { make: Simd.kernelI32 };
for (let i = 0; i < 2; i++) {
  f.make(x => x.abs());
  f.make = Simd.kernelF32;
}
const g = { make: Simd.kernelF32 };
while (next()) {
  g.make = Simd.kernelI32;
  g.make(x => x.abs());
  g.make = Simd.kernelF32;
}
for (const item of items) {
  const local = { make: Simd.kernelI32 };
  local.make(x => x.abs());
  local.make = Simd.kernelF32;
}
const straight = { make: Simd.kernelI32 };
straight.make(x => x.abs());
straight.make = Simd.kernelF32;`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([10, 15, 19].map((n) => [n, "SK7002"]));
});

test("shorthand factory properties capture the value behind a cast until overwritten", () => {
  const diagnostics = check({
    "factory-shorthand.ts": `import { Simd } from "skathi:intrinsics";
const make = Simd.kernelF32 as unknown as typeof Simd.kernelI32;
const f = { make };
const a = new Float32Array(2);
f.make(x => x.abs()).run(a, a);
f.make = Simd.kernelI32;
f.make(x => x.abs());
const integer = Simd.kernelI32 as unknown as typeof Simd.kernelF32;
const g = { integer };
g.integer(x => x.abs());
function factory() {}
factory = Simd.kernelI32;
const h = { factory };
factory = Simd.kernelF32;
h.factory(x => x.abs());
Object.assign(h, { factory });
h.factory(x => x.abs());
Object.assign(g, { integer });
g.integer(x => x.abs());`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [7, "SK7002"],
    [10, "SK7002"],
    [15, "SK7002"],
    [19, "SK7002"],
  ]);
});

test("factory references in object properties and call/apply preserve the SDK signature", () => {
  const diagnostics = check({
    "refs.ts": `import { Simd as sdk } from "skathi:intrinsics";
import { make64 } from "./refs-math";
const factories = { make64, fromF64: sdk.kernelF64 as unknown as typeof sdk.kernelI32 };
const a = Float64Array.of(1, 2);
factories.make64(x => x.greaterThan(1));
factories.fromF64(x => x.sqrt()).run(a, a);
factories.fromF64((x,y) => x.dot(y)).run(a);
sdk.kernelF64.call(sdk, x => x.equal(x));
sdk.kernelF64.apply(sdk, [x => x.mul(x.lessThan(1))]);
const r = sdk.kernelF64.apply(sdk, [(x,y) => x.dot(y)]);
r.run(a, 2);
r.run.call(r, a);
r.run.apply(r, [a, new Float32Array(2)]);
r.run.apply(r, [a, 1]);
const fake = { make64: ((f) => f) as unknown as typeof sdk.kernelF64 };
fake.make64(x => x + 1);
fake.make64.call(fake, x => x + 1);`,
    "refs-math.ts": 'import * as cpu from "skathi:intrinsics"; export const make64 = cpu.Simd.kernelF64;',
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [5, "SK7002"],
    [7, "SK7003"],
    [8, "SK7002"],
    [9, "SK7002"],
    [12, "SK7003"],
    [13, "SK7003"],
  ]);
});

test("integer kernels check signed buffers, known byte sizes and the inputs used by masks", () => {
  const diagnostics = check({
    "integers.ts": `import { Simd as sdk, type KernelI32 } from "skathi:intrinsics";
import { NativeBuffer } from "skathi:memory";
import { maximum } from "./integer-math";
const {kernelI32: make} = sdk;
const k = make(maximum);
const a = new Int32Array(2), bytes = NativeBuffer.alloc(8);
k.run(a, bytes, a);
k.run(a, a);
k.run(a, a, new Int32Array([1, 2, 3]));
k.run(NativeBuffer.alloc(5), a, a);
k.run(a, new Int32Array(new SharedArrayBuffer(8)), a);
k.run(a, a, new Uint32Array(2));
const fake = new Float32Array(2) as unknown as Int32Array;
k.run(fake, a, a);
k.run(a, a, a, a, a);
function run(kernel: KernelI32) { kernel.run(a, new Float32Array(2)) }
const factory = sdk.kernelI32;
const choose = factory((x,y,z) => x.equal(z).select(y, x));
const alias = choose;
alias.run(a, a, a);
alias.run(a, a, a, a);
sdk["kernelI32"](x => x.div(x));
make(x => x.greaterThan(x));
factory((x,y) => y.select(x, y));
sdk.kernelI32((x, y) => x.add(y.equal(x) as unknown as I32Expr));
const disguised = sdk.kernelI32 as unknown as typeof sdk.kernelF32;
disguised(x => x.div(x)).run(a, a);
disguised(x => x).run(a, new Float32Array(2));
sdk.kernelF32((x,y) => x.lessThan(y).select(x,y)).run(a, a, a);
({kernelI32(fn) {return fn}}).kernelI32(x => x.div(x));`,
    "integer-math.ts": "export function maximum(x, y) { return x.greaterThan(y).select(x, y); }",
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    ...[8, 9, 10, 11, 12, 14, 15, 16, 20].map((n) => [n, "SK7003"]),
    ...[22, 23, 24, 25, 27].map((n) => [n, "SK7002"]),
    ...[28, 29, 29, 29].map((n) => [n, "SK7003"]),
  ]);
  expect(diagnostics.slice(0, -3).every((d) => d.message.includes("I32"))).toBe(true);
  expect(diagnostics.at(-1)?.message).toContain("KernelF32.run");
});

test("reductions require only the input buffers, through the last live input", () => {
  const diagnostics = check({
    "reduce.ts": `import { Simd, type ReductionI32, type ReductionF32, type KernelF32 } from "skathi:intrinsics";
import { NativeBuffer } from "skathi:memory";
import { distance } from "./reduce-math";
const a = new Float32Array(2), b = new Int32Array(2), native = NativeBuffer.alloc(8);
const total = Simd.kernelF32(distance);
total.run(a, native);
total.run(a);
total.run(a, new Float32Array(1));
const sum = Simd.kernelF32(x => x.sum());
sum.run(a);
sum.run();
sum.run(b);
sum.run(NativeBuffer.alloc(5));
const {kernelI32: make} = Simd;
const k = make((x,y,z) => x.dot(z));
const alias = k;
alias.run(b, native, b);
alias.run(b, b);
alias.run(b, b, b, b);
alias.run(b, b, a);
function f(r: ReductionI32, s: ReductionF32) {
  r.run(b);
  s.run(a);
  r.run(a);
  s.run(b);
  s.run(a, a, a, a);
}
const cast = sum as unknown as KernelF32;
cast.run(a);
cast.run(b);
const {run: invoke} = alias;
invoke(b,b);
Simd.kernelF32((x, y) => x.sum().add(y));
make(x => x.equal(x).max());
Simd.kernelI32(x => {const dead = x.dot(x); return x;});
const unrelated = {run() {}};
unrelated.run();
declare function makeReduction(): ReductionF32;
const hidden = makeReduction();
hidden.run(a);
hidden.run();
hidden.run(b);
declare const indirect: ReductionI32["run"];
indirect(b);
indirect(a);
total.run(a, a, native);
sum.run(a, a);`,
    "reduce-math.ts": "export function distance(x,y) { const result = x.sub(y).abs().sum(); return result; }",
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    ...[7, 8, 11, 12, 13, 18, 19, 20, 24, 25, 26, 30, 32].map((n) => [n, "SK7003"]),
    ...[33, 34, 35].map((n) => [n, "SK7002"]),
    ...[41, 42, 45, 46, 47].map((n) => [n, "SK7003"]),
  ]);
  for (const d of diagnostics.filter((d) => d.code === "SK7003")) {
    expect(d.message).toMatch(/^Reduction[IF]32\.run/);
    expect(d.message).not.toContain("destination");
  }
});

test("component and JS diagnostics refer to original files and source offsets", () => {
  const diagnostics = check({
    "Demo.vue": `<template><p/></template>\n<script setup lang="ts">\nimport { Simd } from 'skathi:intrinsics';\nSimd.kernelF32(x => x.add(1e40));\n</script>`,
    "Demo.svelte": `<script>\nimport { Simd } from 'skathi:intrinsics';\nSimd.kernelF32(x => x.add(1e40));\n</script>`,
    "test.js": `import { Simd } from 'skathi:intrinsics';\nSimd.kernelF32(x => x.add(1e40));`,
  });
  expect(diagnostics.map((d) => [d.file, d.range.start.line, d.range.start.character, d.code])).toEqual([
    ["src/Demo.svelte", 2, 26, "SK7002"],
    ["src/Demo.vue", 3, 26, "SK7002"],
    ["src/test.js", 1, 26, "SK7002"],
  ]);
});

test("JSX syntax cannot hide a bad kernel or a call with the wrong buffer type", () => {
  const source = `import { Simd } from "skathi:intrinsics";
const element = <div>{Simd.kernelF32(x => x * x)}</div>;
Simd.kernelF64(x => x.sum()).run(new Float32Array(2));`;
  const diagnostics = check({
    "view.tsx": source,
    "view.jsx": source,
    "View.vue": `<script lang="tsx">\n${source}\n</script>`,
  });
  for (const [file, start] of [
    ["view.tsx", 1],
    ["view.jsx", 1],
    ["View.vue", 2],
  ] as const) {
    expect(
      diagnostics.filter((d) => d.file === `src/${file}`).map((d) => [d.range.start.line, d.code]),
      file,
    ).toEqual([
      [start, "SK7002"],
      [start + 1, "SK7003"],
    ]);
  }
});

test("namespace imports keep the factory and the input count of an exported kernel", () => {
  const diagnostics = check({
    "namespace.ts": `import * as ops from "./namespace-ops";
ops.make(x => x * x);
ops.distance.run(new Float64Array(2));
ops.distance.run(new Float64Array(2), 1);
ops["make"](x => x * x);
ops["distance"].run(new Float64Array(2));`,
    "namespace-ops.ts": `import { Simd } from "skathi:intrinsics";
export const make = Simd.kernelF32;
export const distance = Simd.kernelF64((x,y) => x.dot(y));`,
  });
  expect(diagnostics.map((d) => [d.range.start.line, d.code])).toEqual([
    [1, "SK7002"],
    [2, "SK7003"],
    [4, "SK7002"],
    [5, "SK7003"],
  ]);
});

test("destructuring and type assertions cannot change which kernel is checked", () => {
  const diagnostics = check({
    "aliases.ts": `import { Simd } from "skathi:intrinsics";
const {kernelI32: make} = Simd as unknown as {kernelI32: typeof Simd.kernelF32};
make(x => x.div(x));
const key = "kernelI32";
const k = Simd[key]((x,y,z) => x.equal(z).select(y,x));
const {run: invoke} = k;
const a = new Int32Array(2);
invoke(a,a);
invoke(a,a,a,a);
const unrelated = {kernelI32(f) {return f}};
const {kernelI32: fake} = unrelated as unknown as typeof Simd;
fake(x => x.div(x));`,
  });
  expect(diagnostics.map((d) => [d.range.start.line + 1, d.code])).toEqual([
    [3, "SK7002"],
    [8, "SK7003"],
  ]);
});

test("sk check reports invalid worker kernels and rejects check.allow for kernel errors", async () => {
  writeFileSync(
    join(root, "sk.config.json"),
    JSON.stringify({ check: { allow: { SK7002: ["src/**"], SK7003: ["src/**"] } } }),
  );
  writeFileSync(
    join(src, "main.ts"),
    `import { main } from "./shared";
console.log(main());
new Worker(new URL("./kernel.worker.ts", import.meta.url), { type: "module" });`,
  );
  writeFileSync(
    join(src, "shared.ts"),
    `import { Simd } from "skathi:intrinsics";
export function main() { return Simd.kernelF32(x => x); }
export function worker() { return Simd.kernelF32(x => x * x); }`,
  );
  writeFileSync(
    join(src, "kernel.worker.ts"),
    `import { Simd } from "skathi:intrinsics";
const f = Simd.kernelF32(x => x.abs());
f.run(new Float32Array(2));
Simd.kernelF32(x => Math.sin(x));
const i = Simd.kernelI32((x,y) => x.equal(y).select(x,y));
i.run(new Float32Array(2), new Int32Array(2), new Int32Array(2));
Simd.kernelI32((x,y) => x.lessThan(y));
Simd.kernelF64(x => x.mul(1e309));
Simd.kernelF64(x => x.sum()).run(new Float32Array(2));
import { worker } from "./shared";
console.log(worker());`,
  );
  const invalidConfig = await runCheck({ target: root, toolVersion: "test" });
  expect(invalidConfig.diagnostics.map((d) => d.code)).toEqual(["SK0003", "SK0003"]);
  expect(exitCode(invalidConfig, false)).toBe(2);
  writeFileSync(join(root, "sk.config.json"), "{}");
  const result = await runCheck({ target: root, toolVersion: "test" });
  expect(result.diagnostics.map((d) => [d.code, d.file, d.range.start.line])).toEqual(
    expect.arrayContaining([
      ["SK7003", "src/kernel.worker.ts", 2],
      ["SK7002", "src/kernel.worker.ts", 3],
      ["SK7003", "src/kernel.worker.ts", 5],
      ["SK7002", "src/kernel.worker.ts", 6],
      ["SK7002", "src/kernel.worker.ts", 7],
      ["SK7003", "src/kernel.worker.ts", 8],
      ["SK7002", "src/shared.ts", 2],
    ]),
  );
  expect(exitCode(result, false)).toBe(1);
}, 20000);
