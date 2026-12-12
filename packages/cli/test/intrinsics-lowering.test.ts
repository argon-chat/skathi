import { afterAll, expect, test } from "bun:test";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runCheck } from "../check";
import { buildApp } from "../cli/build-app";
import { crossHostInfo } from "../cli/host";
import { IntrinsicsLowering, readHostCpu, type HostCpu } from "../intrinsics";

const x64: HostCpu = { arch: "x64", guaranteed: ["avx2", "sse4.1"] };
const arm: HostCpu = { arch: "arm64", guaranteed: ["neon"] };
const header = 'import { Avx2, Cpu, Neon } from "skathi:intrinsics";\n';

test("kernel plans retain ordered operands and eliminate repeated and unused operations", () => {
  const code = `import * as ns from "skathi:intrinsics";
    import { Simd as v } from "skathi:intrinsics";
    const a = ns.Simd.kernelF32((x, y) => x.mul(x).add(y.mul(y)).sqrt());
    const b = v.kernelF32((x, y, z) => {
      const unused = z.sqrt();
      const diff = x.sub(y);
      return diff.mul(x.sub(y));
    }); const after = 1;
    const c = v.kernelF32((x,y,z) => x.fma(y,z));
    const id = v.kernelF32((x,y) => y);
    const named = x => x.abs();
    const kept = v.kernelF32(named);
    function other(v) { return v.kernelF32(x => x); }
    const invalid = v.kernelF32(x => x.mul(outside));`;
  const pass = new IntrinsicsLowering(undefined, true);
  const result = pass.lower("math.ts", code)!;
  expect(pass.compiled).toBe(4);
  expect([...pass.plans]).toEqual(["6m00m11a34q5", "4s01m33", "3f012", "1"]);
  expect(pass.folded).toBe(0);
  expect(result).toContain('ns.Simd._k1("6m00m11a34q5"');
  expect(result).toContain('v._k1("4s01m33"');
  expect(result).toContain('v._k1("3f012"');
  expect(result).toContain('v._k1("1"');
  expect(result).toContain("v.kernelF32(named)");
  expect(result).toContain("return v.kernelF32(x => x)");
  expect(result).toContain("v.kernelF32(x => x.mul(outside))");
  const positions = (text: string) => text.split("\n").map((line) => line.indexOf("const after"));
  expect(positions(result)).toEqual(positions(code));
  expect(new IntrinsicsLowering(x64).lower("math.ts", code)).toBeNull();
});

test("only typed workloads receive integer plans and comparison masks", () => {
  const source = `import { Simd as v } from "skathi:intrinsics";
    const f32 = v.kernelF32((x,y) => x.sub(y));
    const i32 = v.kernelI32((x,y) => x.sub(y));
    const id = v.kernelI32(x => x);
    const larger = v.kernelI32((x,y) => x.lessThan(y).select(y,x));
    const reused = v.kernelI32((x,y) => x.equal(y).select(x.mul(y),x.mul(y)));
    const select = v.kernelF32((x,y,z) => {
      const m = x.greaterThan(y);
      return m.select(x.mul(z), y.sub(z));
    });
    const callback = (x,y) => x.equal(y).select(y,x);
    const named = v.kernelI32(callback);
    const bad = v.kernelI32((x,y) => x.div(y));
    const notValue = v.kernelF32(x => x.equal(x));
    const notMask = v.kernelI32((x,y) => x.select(y,x));`;
  const pass = new IntrinsicsLowering(undefined, 2);
  const result = pass.lower("math.ts", source)!;
  expect(pass.compiled).toBe(6);
  expect([...pass.plans]).toEqual(["3s01", "~3s01", "~0", "~4l01t310", "~5e01m01t344", "6g01m02s12t345"]);
  for (const plan of pass.plans) expect(result).toContain(`v._k1("${plan}"`);
  expect(result).toContain("v.kernelI32(callback)");
  expect(result).toContain("v.kernelI32((x,y) => x.div(y))");
  expect(result).toContain("v.kernelF32(x => x.equal(x))");
  expect(result).toContain("v.kernelI32((x,y) => x.select(y,x))");
  const legacy = new IntrinsicsLowering(undefined, true);
  const old = legacy.lower("math.ts", source)!;
  expect([...legacy.plans]).toEqual(["3s01"]);
  expect(old).toContain("v.kernelI32((x,y) => x.sub(y))");
  expect(old).toContain("v.kernelF32((x,y,z) => {");
  expect(new IntrinsicsLowering().lower("math.ts", source)).toBeNull();
});

test("format 3 encodes terminal reductions and shares a dot product with multiply followed by sum", () => {
  const source = `import { Simd as v } from "skathi:intrinsics";
    const sum = v.kernelF32((x,y) => x.sub(y).abs().sum());
    const min = v.kernelI32(x => x.min());
    const max = v.kernelF32((x,y) => {const r = x.lessThan(y).select(y,x).max(); return r;});
    const dot = v.kernelF32((x,y) => x.dot(y));
    const total = v.kernelF32((x,y) => x.mul(y).sum());
    const squares = v.kernelI32((x,y) => x.sub(y).dot(x.sub(y)));
    const callback = x => x.max();
    const named = v.kernelF32(callback);
    const bad = v.kernelI32(x => x.sum().max());`;
  const pass = new IntrinsicsLowering(undefined, 3);
  const result = pass.lower("math.ts", source)!;
  expect(pass.compiled).toBe(6);
  expect([...pass.plans]).toEqual(["+4s01b3", "~-0", "*4l01t310", "+3m01", "~+4s01m33"]);
  for (const plan of pass.plans) expect(result).toContain(`v._k1("${plan}"`);
  expect(result).toContain("v.kernelF32(callback)");
  expect(result).toContain("v.kernelI32(x => x.sum().max())");
  for (const legacy of [false, true, 2] as const)
    expect(new IntrinsicsLowering(undefined, legacy).lower("math.ts", source)).toBeNull();
});

test("format 3 keeps result slots 12 and 14 distinct from reduction prefixes", () => {
  const source = `import { Simd } from "skathi:intrinsics";
    const f32 = Simd.kernelF32(x => x${".abs()".repeat(10)});
    const i32 = Simd.kernelI32(x => x${".add(x)".repeat(12)});`;
  const old = new IntrinsicsLowering(undefined, 2);
  const current = new IntrinsicsLowering(undefined, 3);
  expect(current.lower("test.ts", source)).toBe(old.lower("test.ts", source));
  expect([...current.plans].map((p) => p.slice(0, p.startsWith("~") ? 2 : 1))).toEqual(["<", "~>"]);
});

test("format 4 encodes constants by lane bits, preserves signed zero and shares identical operations", () => {
  const source = `import { Simd } from "skathi:intrinsics";
    const scaled = Simd.kernelF32(x=>x.mul(2).add(0.5));
    const gain = Simd.kernelF32(x => { const factor = +2; return x.mul(factor).add(.5); });
    const sign = Simd.kernelF32(x=>x.lessThan(-0).select(1,0));
    const fused = Simd.kernelF32(x=>x.fma(-2,.5));
    const rounded = Simd.kernelF32(x => x.mul(1).add(x.mul(1.00000001)).sum());
    const signed = Simd.kernelI32(x => x.add(-0x8000_0000).dot(-1));
    const bad = Simd.kernelI32(x => x.add(0.5));
    const badFloat = Simd.kernelF32(x => x.add(1e40));`;
  const pass = new IntrinsicsLowering(undefined, 4);
  const result = pass.lower("math.ts", source)!;
  expect(pass.compiled).toBe(6);
  expect([...pass.plans]).toEqual([
    "4m0#40000000a3#3f000000",
    "4l0#80000000t3#3f800000#00000000",
    "3f0#c0000000#3f000000",
    "+4m0#3f800000a33",
    "~+4a0#80000000m3#ffffffff",
  ]);
  for (const plan of pass.plans) expect(result).toContain(`Simd._k1("${plan}"`);
  expect(result).toContain("Simd.kernelI32(x => x.add(0.5))");
  expect(result).toContain("Simd.kernelF32(x => x.add(1e40))");
  expect(result.split("\n")).toHaveLength(source.split("\n").length);
  for (const legacy of [false, true, 2, 3] as const)
    expect(new IntrinsicsLowering(undefined, legacy).lower("math.ts", source)).toBeNull();
});

test("format 5 preserves every f64 bit and leaves older workloads alone", () => {
  const source = `import { Simd as v } from "skathi:intrinsics";
    const adjust = v.kernelF64((x,y,z) => x.fma(y,z));
    const sign = v.kernelF64(x => x.greaterThan(0).select(1,-0));
    const fine = v.kernelF64(x => x.mul(1).add(x.mul(1.0000000000000002)).sum());
    const min = v.kernelF64(x => x.min());
    const max = v.kernelF64(x => x.abs().max());
    const tiny = v.kernelF64(x => x.dot(5e-324));
    const same = v.kernelF64(x => x.mul(5e-324).sum());
    const named = v.kernelF64(callback);
    const invalid = v.kernelF64(x => x.mul(1e309));`;
  const pass = new IntrinsicsLowering(undefined, 5);
  const result = pass.lower("math.ts", source)!;
  expect(pass.compiled).toBe(7);
  expect([...pass.plans]).toEqual([
    "$3f012",
    "$4g0#0000000000000000t3#3ff0000000000000#8000000000000000",
    "$+5m0#3ff0000000000000m0#3ff0000000000001a34",
    "$-0",
    "$*3b0",
    "$+3m0#0000000000000001",
  ]);
  for (const plan of pass.plans) expect(result).toContain(`v._k1("${plan}"`);
  expect(result).toContain("v.kernelF64(callback)");
  expect(result).toContain("v.kernelF64(x => x.mul(1e309))");
  expect(result.split("\n")).toHaveLength(source.split("\n").length);
  for (const legacy of [false, true, 2, 3, 4] as const)
    expect(new IntrinsicsLowering(undefined, legacy).lower("math.ts", source)).toBeNull();
});

test("format 5 keeps the complete f32 result slot alphabet distinct from f64 plans", () => {
  const lines = ['import { Simd } from "skathi:intrinsics";'];
  for (let count = 0; count <= 64; count++) {
    const body = "x => x" + ".abs()".repeat(count);
    lines.push(`Simd.kernelF32(${body});`, `Simd.kernelF64(${body});`);
  }
  const pass = new IntrinsicsLowering(undefined, 5);
  const output = pass.lower("many.ts", lines.join("\n"))!;
  const plans = [...pass.plans];
  expect(plans).toHaveLength(130);
  for (let count = 0; count <= 64; count++) {
    const f32 = plans[2 * count]!;
    expect(f32[0]).toBe(count === 0 ? "0" : String.fromCharCode(0x30 + 2 + count));
    expect(plans[2 * count + 1]).toBe("$" + f32);
    expect(output).toContain(`Simd._k1(${JSON.stringify("$" + f32)}`);
  }
});

test("the selected workload determines constants, even on a different build machine", () => {
  const source = `import * as ns from "skathi:intrinsics";
    import { Sse41 as s, Avx2 as avx } from "skathi:intrinsics";
    export const result = [ns.Neon.isSupported, s.isSupported, avx.isSupported, ns.Cpu.supports("avx2")];`;
  for (const [cpu, values] of [
    [x64, "[false,true,true,true]"],
    [arm, "[true,false,false,false]"],
  ] as const) {
    const pass = new IntrinsicsLowering(cpu);
    expect(pass.lower("main.ts", source)?.replace(/\s/g, "")).toContain(values);
    expect(pass.folded).toBe(4);
  }
});

test("optional instructions, dynamic calls and unrelated bindings stay dynamic", () => {
  const source =
    header +
    `
    import { Avx } from "skathi:intrinsics";
    import { Neon as Fake } from "unrelated";
    import type { Sse41 } from "skathi:intrinsics";
    function f(Avx2, name, extra) {
      return [Avx2.isSupported, Fake.isSupported, Avx.isSupported, Cpu.supports("avx"),
        Cpu.supports(name), Cpu.supports("avx2", extra()), Cpu.supports?.("neon"),
        Cpu.supports("future"), Sse41.isSupported, (extra(), Neon).isSupported]
    }
    function g(Cpu) { return Cpu.supports("avx2") }
  `;
  expect(new IntrinsicsLowering(x64).lower("main.ts", source)).toBeNull();
  for (const metadata of [undefined, {}, { arch: "mips", guaranteed: [] }, { arch: "arm64", guaranteed: "neon" }])
    expect(readHostCpu(metadata)).toBeUndefined();
});

test("read-only flags used as assignment targets still fail at run time", () => {
  const source =
    header +
    `
    Avx2.isSupported = true;
    (Neon.isSupported as boolean) ||= false;
    delete (Avx2.isSupported);
    ++Avx2.isSupported;
    Neon.isSupported--;
    for (Avx2.isSupported of xs) {}
    [Neon.isSupported] = xs;
    ({ a: Avx2.isSupported } = value);
  `;
  expect(new IntrinsicsLowering(x64).lower("main.ts", source)).toBeNull();
});

test("multiline checks preserve subsequent line and column numbers", () => {
  const source = header + "if (!Avx2\n.isSupported || Cpu.supports(\n'neon')) throw new Error();";
  const code = new IntrinsicsLowering(x64).lower("main.js", source)!;
  expect(code).toContain("!true");
  expect(code).toContain("|| false");
  expect(code.indexOf("throw")).toBe(source.indexOf("throw"));
  expect(code.split("\n").map((line) => line.length)).toEqual(source.split("\n").map((line) => line.length));
});

const root = mkdtempSync(join(tmpdir(), "sk-intrinsics-"));
afterAll(() => rmSync(root, { force: true, recursive: true }));

test.each(["Bun", "Vite"])(
  "%s checks kernel calls that survive in the app or any worker",
  async (builder) => {
    const target = join(root, builder + "-liveness");
    const src = join(target, "src");
    const out = join(target, "out");
    mkdirSync(src, { recursive: true });
    writeFileSync(join(target, "sk.config.json"), '{"name":"kernels","version":"1.0.0"}');
    if (builder === "Vite") writeFileSync(join(target, "vite.config.mjs"), "export default {}");
    const build = () => buildApp({ target, out, payloadOnly: true, aot: false, log: () => {} });
    const findings = async () => {
      const report = await runCheck({ target, toolVersion: "test" });
      return report.diagnostics
        .filter((d) => d.code === "SK7002" || d.code === "SK7003")
        .map((d) => [d.file, d.range.start.line + 1, d.code]);
    };
    const worker = join(src, "probe.worker.ts");
    const main = join(src, "main.ts");
    writeFileSync(
      main,
      `import { Simd } from "skathi:intrinsics";
import { shared } from "./shared";
new Worker(new URL("./probe.worker.ts", import.meta.url), { type: "module" });
console.log(shared(), Simd.kernelF32(x => x.abs()));
if (__DEV__) Simd.kernelF32(x => x.mul(1e40));`,
    );
    writeFileSync(
      join(src, "shared.ts"),
      `import { Simd } from "skathi:intrinsics";
export function shared() {
  if (__DEV__) Simd.kernelF32(x => x.mul(1e40));
  return Simd.kernelI32(x => x);
}
export function bad() { return Simd.kernelF32(x => x.mul(1e40)); }`,
    );
    writeFileSync(
      worker,
      `import { shared } from "./shared";
console.log(shared());
if (__DEV__) shared().run();`,
    );
    expect(await findings()).toEqual([]);
    expect(existsSync((await build()).skpk)).toBe(true);

    writeFileSync(worker, 'import { shared, bad } from "./shared"; console.log(shared(), bad());');
    expect(await findings()).toEqual([["src/shared.ts", 6, "SK7002"]]);
    await expect(build()).rejects.toThrow(/src\/shared.ts:6:\d+ SK7002/);

    const lowered = () =>
      Bun.spawnSync([process.execPath, "prod.ts", main, join(out, "app.js"), "--kernel-32=5"], {
        cwd: join(import.meta.dir, ".."),
      });
    const source = (guard: string) => `import { Simd } from "skathi:intrinsics";
console.log(Simd.kernelF32(x => x.abs()));
${guard}console.log(Simd.kernelF32(x => x.mul(1e40)));`;
    writeFileSync(main, source("if (__DEV__) "));
    const removed = lowered();
    expect(removed.exitCode, removed.stderr.toString()).toBe(0);
    writeFileSync(main, source(""));
    const live = lowered();
    expect(live.exitCode).not.toBe(0);
    expect(live.stderr.toString()).toMatch(/src\/main.ts:3:\d+ SK7002/);
  },
  30_000,
);

test.each(["Bun", "Vite"])(
  "%s refuses invalid kernel definitions and invocations in ordinary builds",
  async (builder) => {
    const target = join(root, builder + "-invalid");
    const src = join(target, "src");
    const out = join(target, "out");
    const payload = join(out, ".sk", "app.skpk");
    mkdirSync(src, { recursive: true });
    writeFileSync(join(target, "sk.config.json"), '{"name":"kernels","version":"1.0.0"}');
    if (builder === "Vite") writeFileSync(join(target, "vite.config.mjs"), "export default {}");
    const prelude = 'import { Simd as sdk } from "skathi:intrinsics";\n';
    const build = () => buildApp({ target, out, payloadOnly: true, aot: false, log: () => {} });
    writeFileSync(join(src, "main.ts"), prelude + "console.log(sdk.kernelF32(x => x.mul(1e40)));");
    await expect(build()).rejects.toThrow(/src\/main.ts:2:\d+ SK7002/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(join(src, "main.ts"), prelude + "console.log(sdk.kernelI32(x => x.equal(x)));");
    await expect(build()).rejects.toThrow(/src\/main.ts:2:\d+ SK7002/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(join(src, "main.ts"), prelude + "console.log(sdk.kernelF32(x => x.sum().min()));");
    await expect(build()).rejects.toThrow(/src\/main.ts:2:\d+ SK7002/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(join(src, "main.ts"), prelude + "console.log(sdk.kernelF64(x => x.fma(1e309, 0)));");
    await expect(build()).rejects.toThrow(/src\/main.ts:2:\d+ SK7002/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(join(src, "main.ts"), 'import "./view";');
    writeFileSync(join(src, "jsx-runtime.ts"), "export const jsx = (tag, props) => ({ tag, props });");
    writeFileSync(
      join(src, "view.tsx"),
      "/** @jsxImportSource . */\n" + prelude + "console.log(<div>{sdk.kernelF32(x => x * x)}</div>);",
    );
    await expect(build()).rejects.toThrow(/src\/view.tsx:3:\d+ SK7002/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(join(src, "ops.ts"), prelude + "export const dot = sdk.kernelF64((x,y) => x.dot(y));");
    writeFileSync(join(src, "view.tsx"), 'import * as ops from "./ops";\nops.dot.run(new Float64Array(2));');
    await expect(build()).rejects.toThrow(/src\/view.tsx:2:\d+ SK7003/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(
      join(src, "main.ts"),
      'new Worker(new URL("./probe.worker.ts", import.meta.url), { type: "module" });',
    );
    writeFileSync(
      join(src, "probe.worker.ts"),
      prelude + "const a = new Float32Array(2); sdk.kernelF32((x,y) => x.sub(y)).run(a, a);",
    );
    await expect(build()).rejects.toThrow(/src\/probe.worker.ts:2:\d+ SK7003/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(
      join(src, "probe.worker.ts"),
      prelude + "const a = new Float32Array(2); sdk.kernelI32((x,y) => x.greaterThan(y).select(x,y)).run(a, a, a);",
    );
    await expect(build()).rejects.toThrow(/src\/probe.worker.ts:2:\d+ SK7003/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(
      join(src, "probe.worker.ts"),
      prelude + "const a = new Int32Array(2); sdk.kernelI32((x,y) => x.dot(y)).run(a);",
    );
    await expect(build()).rejects.toThrow(/src\/probe.worker.ts:2:\d+ SK7003/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(
      join(src, "probe.worker.ts"),
      prelude + "const a = new Int32Array(2); sdk.kernelI32((x,y) => x.dot(y)).run(a, 0.25);",
    );
    await expect(build()).rejects.toThrow(/src\/probe.worker.ts:2:\d+ SK7003/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(
      join(src, "probe.worker.ts"),
      prelude + "const a = new Float32Array(2); sdk.kernelF64((x,y) => x.sub(y).abs().sum()).run(a, 1e40);",
    );
    await expect(build()).rejects.toThrow(/src\/probe.worker.ts:2:\d+ SK7003/);
    expect(existsSync(payload)).toBe(false);
    writeFileSync(
      join(src, "probe.worker.ts"),
      prelude + "const a = new Float32Array(2); sdk.kernelF32((x,y) => x.mul(2).sub(y)).run(a, a, 0.5);",
    );
    const stale = join(out, ".sk", "kernels.f32");
    writeFileSync(stale, "4s01b3\n");
    const result = await build();
    expect(result.skpk).toBe(payload);
    expect(existsSync(payload)).toBe(true);
    expect(existsSync(stale)).toBe(false);
  },
  60_000,
);

test.skipIf(process.platform === "darwin")(
  "sk build trusts a macOS workload's CPU only for a matching single slice",
  async () => {
    const target = join(root, "mac");
    const host = join(target, "sk-app");
    const out = join(target, "dist");
    mkdirSync(join(target, "src"), { recursive: true });
    writeFileSync(join(target, "sk.config.json"), '{"name":"mac","version":"1.0.0"}');
    writeFileSync(join(target, "src/main.ts"), header + 'if (Avx2.isSupported) console.log("x86-only");');
    const bytes = new Uint8Array(4096);
    const view = new DataView(bytes.buffer);
    view.setUint32(0, 0xfeedfacf, true);
    view.setUint32(4, 0x0100000c, true);
    writeFileSync(host, bytes);
    const { info } = crossHostInfo(host, "standard", "macos");
    writeFileSync(join(target, "host.json"), JSON.stringify({ ...info, cpu: arm }));
    const build = async () => {
      await buildApp({ target, out, platform: "macos", host, payloadOnly: true, log: () => {} });
      return readFileSync(join(out, ".sk/app.prod.js"), "utf8");
    };
    expect(await build()).not.toContain("x86-only");
    view.setUint32(4, 0x01000007, true);
    writeFileSync(host, bytes);
    expect(await build()).toContain("x86-only");
    view.setUint32(0, 0xcafebabe);
    view.setUint32(4, 2);
    view.setUint32(8, 0x01000007);
    view.setUint32(28, 0x0100000c);
    writeFileSync(host, bytes);
    expect(await build()).toContain("x86-only");
  },
  30_000,
);

test.each(["Bun", "Vite"])(
  "%s folds checks and collects unique kernel plans from the app and its worker",
  (builder) => {
    const app = join(root, builder);
    const out = join(app, "dist");
    const main = join(app, "src/main.ts");
    mkdirSync(join(app, "src"), { recursive: true });
    writeFileSync(join(app, "sk.config.json"), "{}");
    if (builder === "Vite") writeFileSync(join(app, "vite.config.mjs"), "export default {}");
    const checks =
      header +
      `
    import { i32 } from "skathi:numeric";
    import { Simd } from "skathi:intrinsics";
    console.log(Simd.kernelF32((x,y) => x.sub(y).abs()));
    console.log(Simd.kernelI32((x,y) => x.greaterThan(y).select(x,y)));
    console.log(Simd.kernelF32((x,y) => x.lessThan(y).select(y,x)));
    if (Neon.isSupported) console.log("dead-arm");
    if (Cpu.supports("avx2")) console.log("live-x64", i32(1));
    if (!Avx2.isSupported) console.log("dead-fallback");
  `;
    writeFileSync(
      main,
      checks +
        'console.log(Simd.kernelF32(x => x.sqrt())); new Worker(new URL("./probe.worker.ts", import.meta.url), { type: "module" });',
    );
    writeFileSync(join(app, "src/probe.worker.ts"), checks + "console.log(Simd.kernelF32(x => x.mul(x)));");
    const bundle = join(out, "app.prod.js");
    const kernels = join(out, "plans.f32");
    const run = (...args: string[]) =>
      Bun.spawnSync([process.execPath, "prod.ts", main, bundle, ...args], { cwd: join(import.meta.dir, "..") });
    const targeted = run(`--host-cpu=${JSON.stringify(x64)}`, "--kernel-32=2", `--kernel-f32-out=${kernels}`);
    expect(targeted.exitCode, targeted.stderr.toString()).toBe(0);
    expect(targeted.stdout.toString()).toContain("skathi:intrinsics checks folded: 6");
    expect(targeted.stdout.toString()).toContain("skathi:intrinsics kernels compiled: 8");
    expect(readFileSync(kernels, "utf8")).toBe("3m00\n3q0\n4l01t310\n4s01b3\n~4g01t301\n");
    const assets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { path: string }[];
    expect(assets).toHaveLength(1);
    for (const path of [bundle, assets[0]!.path]) {
      const code = readFileSync(path, "utf8");
      expect(code).toContain("live-x64");
      expect(code).toContain("4s01b3");
      expect(code).toContain("4l01t310");
      expect(code).toContain("~4g01t301");
      expect(code).not.toContain("kernelF32");
      expect(code).not.toContain("kernelI32");
      expect(code).not.toContain("dead-arm");
      expect(code).not.toContain("dead-fallback");
    }
    const worker = join(app, "src/probe.worker.ts");
    writeFileSync(
      main,
      readFileSync(main, "utf8") +
        "\nconsole.log(Simd.kernelF32((x,y) => x.dot(y)), Simd.kernelF32(x => x.mul(2).add(-0.5)));" +
        "\nconsole.log(Simd.kernelF64(x => x.mul(1.0000000000000002).add(-0.5)));",
    );
    writeFileSync(
      worker,
      readFileSync(worker, "utf8") +
        "\nconsole.log(Simd.kernelI32(x => x.min()), Simd.kernelI32(x => x.dot(-2)));" +
        "\nconsole.log(Simd.kernelF64((x,y) => x.sub(y).abs().sum()));",
    );
    const legacy = run("--kernel-f32=1", `--kernel-f32-out=${kernels}`);
    expect(legacy.exitCode, legacy.stderr.toString()).toBe(0);
    expect(readFileSync(kernels, "utf8")).toBe("3m00\n3q0\n4s01b3\n");
    const old = readFileSync(bundle, "utf8");
    expect(old).toContain("kernelI32");
    expect(old).toContain("lessThan");
    expect(old).toContain(".dot(");
    const v2 = run("--kernel-32=2", `--kernel-f32-out=${kernels}`);
    expect(v2.exitCode, v2.stderr.toString()).toBe(0);
    expect(readFileSync(kernels, "utf8")).toBe("3m00\n3q0\n4l01t310\n4s01b3\n~4g01t301\n");
    expect(readFileSync(bundle, "utf8")).toContain(".dot(");
    const v3 = run("--kernel-32=3", `--kernel-f32-out=${kernels}`);
    expect(v3.exitCode, v3.stderr.toString()).toBe(0);
    expect(v3.stdout.toString()).toContain("skathi:intrinsics kernels compiled: 10");
    expect(readFileSync(kernels, "utf8")).toBe("+3m01\n3m00\n3q0\n4l01t310\n4s01b3\n~-0\n~4g01t301\n");
    const updatedAssets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { path: string }[];
    expect(readFileSync(bundle, "utf8")).toContain("+3m01");
    expect(readFileSync(updatedAssets[0]!.path, "utf8")).toContain("~-0");
    expect(readFileSync(bundle, "utf8")).toContain("kernelF32");
    const v4 = run("--kernel-32=4", `--kernel-f32-out=${kernels}`);
    expect(v4.exitCode, v4.stderr.toString()).toBe(0);
    expect(v4.stdout.toString()).toContain("skathi:intrinsics kernels compiled: 12");
    const plans = readFileSync(kernels, "utf8");
    expect(plans).toContain("4m0#40000000a3#bf000000\n");
    expect(plans).toContain("~+3m0#fffffffe\n");
    const scalarAssets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { path: string }[];
    expect(readFileSync(bundle, "utf8")).toContain("4m0#40000000a3#bf000000");
    expect(readFileSync(scalarAssets[0]!.path, "utf8")).toContain("~+3m0#fffffffe");
    expect(readFileSync(bundle, "utf8")).toContain("kernelF64");
    expect(readFileSync(scalarAssets[0]!.path, "utf8")).toContain("kernelF64");
    const v5 = run("--kernel-32=5", `--kernel-f32-out=${kernels}`);
    expect(v5.exitCode, v5.stderr.toString()).toBe(0);
    expect(v5.stdout.toString()).toContain("skathi:intrinsics kernels compiled: 14");
    const double = "$4m0#3ff0000000000001a3#bfe0000000000000";
    const reduction = "$+4s01b3";
    expect(readFileSync(kernels, "utf8").trim().split("\n")).toEqual(
      [...plans.trim().split("\n"), double, reduction].sort(),
    );
    const doubleAssets = JSON.parse(readFileSync(join(out, "assets.json"), "utf8")) as { path: string }[];
    expect(readFileSync(bundle, "utf8")).toContain(double);
    expect(readFileSync(doubleAssets[0]!.path, "utf8")).toContain(reduction);
    const portable = run(`--kernel-f32-out=${kernels}`);
    expect(portable.exitCode, portable.stderr.toString()).toBe(0);
    expect(existsSync(kernels)).toBe(false);
    expect(readFileSync(bundle, "utf8")).toContain("dead-arm");
    expect(readFileSync(bundle, "utf8")).toContain("kernelF32");
    expect(readFileSync(bundle, "utf8")).toContain("kernelI32");
    expect(readFileSync(bundle, "utf8")).toContain("kernelF64");
  },
  30_000,
);
