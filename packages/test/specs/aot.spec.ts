import { afterAll, describe, expect as bunExpect, test } from "bun:test";
import { copyFileSync, cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { REPO, WORK_DIR } from "../src/dist";
import { loadPayload } from "../../cli/cli/payload-info";
import { KIND, NAMES } from "../../cli/cli/skpk";
import { hostInfo } from "../../cli/cli/host";
import type { SymbolsManifest } from "../../cli/cli/symbols";
import { miniHost, miniPlatform } from "./_mini-app";

const T = 60_000;
const BUILD_T = 20 * 60_000;
const info = miniHost ? hostInfo(miniHost) : undefined;
const mac = miniPlatform === "macos";
const linux = miniPlatform === "linux";
const appImage = (exe: string) => (mac ? join(dirname(exe), "..", "Frameworks", "app.image.dylib") : null);
const kernelIsa = mac ? "NEON" : "AVX2";
const emitsKernels = (mac ? info?.kernelF32Neon : info?.kernelF32Avx2) === 1;
const guaranteed = info?.cpu?.guaranteed;
const runsKernels = mac || guaranteed?.includes("avx2");
const boundKernel = new RegExp(`bound ${kernelIsa} kernelF32 from the app image`);
const boundInteger = new RegExp(`bound ${kernelIsa} kernelI32 from the app image`);
const boundFloatReduction = new RegExp(`bound ${kernelIsa} reductionF32 from the app image`);
const boundIntReduction = new RegExp(`bound ${kernelIsa} reductionI32 from the app image`);
const boundDouble = new RegExp(`bound ${kernelIsa} kernelF64 from the app image`);
const boundDoubleReduction = new RegExp(`bound ${kernelIsa} reductionF64 from the app image`);
const doubles = info?.kernel32Format === 5;
const scalarOperands = info?.kernel32Format === 4 || doubles;
const reductions = info?.kernel32Format === 3 || scalarOperands;
const typedKernels = info?.kernel32Format === 2 || reductions;
const caches = join(WORK_DIR, `aot-caches-${process.pid}`);
afterAll(() => rmSync(caches, { recursive: true, force: true }));

describe.skipIf(!miniHost)("Mini AOT", () => {
  test.skipIf(!info?.devtools)(
    "the packaged hello app mounts and switches tabs on Mini",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const { launch, skExpect } = await import("../src/index");
      const built = await buildApp({
        target: join(REPO, "apps", "hello"),
        out: join(caches, "hello"),
        mode: "debug",
        aot: true,
      });
      const app = await launch({
        app: "hello",
        exe: built.exe!,
        packaged: built.config.name,
        label: "aot-hello",
        window: [1100, 820],
        env: { SK_DATA_DIR: join(caches, "hello-data") },
      });
      try {
        await skExpect(app.locator(".tab")).toHaveCount(11);
        await skExpect(app.locator(".tab").nth(0)).toHaveText("Forms");
        await app.locator(".tab").nth(2).click();
        await skExpect(app.locator(".card .title")).toContainText("Motion");
        await app.expectNoErrors();
      } finally {
        await app.close();
      }
    },
    BUILD_T,
  );

  test(
    "aot in sk.config.json packages the image, excludes source and runs without a JIT",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const root = join(caches, "config");
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "config-aot", version: "1.0.0", aot: true }));
      writeFileSync(
        join(root, "src/main.ts"),
        `
      import { Runtime } from "skathi:runtime";
      import { diagnostics } from "skathi:diagnostics";
      console.log("runtime", Runtime.isAot(), typeof __sk_fullscreen_window);
      console.log("debug", diagnostics.debugIds()["sk://app.prod.js"], diagnostics.sourceSections()[0]?.lineOffset);
      setTimeout(() => window.close(), 50);
    `,
      );
      const built = await buildApp({ target: root, mode: "release", console: true });
      const exe = built.exe!;
      bunExpect(built.host?.info.features).toContain("no-jsc");
      bunExpect(built.native?.container).toBe(appImage(exe));
      const manifest = JSON.parse(readFileSync(built.native!.manifest, "utf8")) as Record<string, unknown>;
      bunExpect(manifest.sourceLineCount).toBeGreaterThan(0);
      bunExpect(manifest.sourceLineOffset).toBeGreaterThan(0);
      if (mac) {
        bunExpect(manifest).toMatchObject({ place: "beside", image: "app.image.dylib", target: "aarch64-macos" });
        const signed = Bun.spawnSync(["codesign", "--verify", "--deep", "--strict", built.bundle!.app]);
        bunExpect(signed.exitCode, signed.stderr.toString()).toBe(0);
        bunExpect(readFileSync(built.bundle!.entitlements, "utf8")).not.toContain("allow-jit");
        const deps = Bun.spawnSync(["otool", "-L", exe, built.native!.container!]);
        bunExpect(deps.exitCode, deps.stderr.toString()).toBe(0);
        bunExpect(deps.stdout.toString()).not.toContain("JavaScriptCore");
      } else if (linux) {
        bunExpect(manifest).toMatchObject({ place: "executable", image: "", target: "x86_64-linux" });
        bunExpect(existsSync(join(dirname(exe), "app.image.so"))).toBe(false);
      } else {
        bunExpect(existsSync(join(dirname(exe), "app.image.dll"))).toBe(false);
      }
      const { payload } = loadPayload(exe);
      bunExpect(payload.find(KIND.SCRIPT, NAMES.SCRIPT)).toBeFalsy();
      bunExpect(payload.find(KIND.NATIVE_MANIFEST, NAMES.NATIVE_MANIFEST)).toBeTruthy();
      if (linux) {
        const entry = payload.find(KIND.NATIVE_IMAGE, NAMES.NATIVE_IMAGE)!;
        const offset = built.elf!.payloadOffset + entry.start;
        bunExpect(offset % 4096).toBe(0);
        bunExpect(manifest.imageBytes).toBe(entry.len);
        const { patchFile } = await import("../../cli/cli/pe");
        const copy = join(dirname(exe), "damaged");
        copyFileSync(exe, copy);
        patchFile(copy, offset, Uint8Array.of(0));
        const damaged = Bun.spawnSync([copy], { timeout: T });
        bunExpect(damaged.exitCode).not.toBe(0);
        bunExpect(damaged.stderr.toString()).toContain("imageSha256");
      }
      const app = Bun.spawnSync([exe], {
        timeout: T,
        windowsHide: true,
        env: { ...process.env, SK_DATA_DIR: join(root, "data") },
      });
      const output = app.stdout.toString() + app.stderr.toString();
      bunExpect(app.exitCode, output).toBe(0);
      bunExpect(output).toContain("runtime true function");
      const symbols = JSON.parse(readFileSync(built.symbols, "utf8")) as SymbolsManifest;
      if (mac || linux) {
        bunExpect(symbols.image).toMatchObject({
          module: mac ? "app.image.dylib" : "app.image",
          lineOffset: manifest.sourceLineOffset,
        });
        const table = readFileSync(join(dirname(built.symbols), symbols.image!.path), "utf8");
        bunExpect(table).toMatch(/^F\t\d+\t\d+\t/m);
        bunExpect(table).toMatch(/^C\t\d+\t\d+\t/m);
      }
      bunExpect(output).toContain(`debug ${symbols.files[0]!.debugId} ${manifest.sourceLineOffset}`);
      const forced = Bun.spawnSync([exe], {
        timeout: T,
        windowsHide: true,
        env: { ...process.env, SK_APP_ENGINE: "jit" },
      });
      bunExpect(forced.exitCode).not.toBe(0);
      bunExpect(forced.stderr.toString()).toContain("--no-aot");
      const jit = await buildApp({ target: root, aot: false, payloadOnly: true });
      bunExpect(jit.native).toBeNull();
      bunExpect(loadPayload(jit.skpk).payload.find(KIND.SCRIPT, NAMES.SCRIPT)).toBeTruthy();
    },
    BUILD_T,
  );

  test(
    "invalid SIMD kernels stop the AOT build at the source check",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const root = join(caches, "invalid-kernel");
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(join(root, "sk.config.json"), '{"name":"invalid-kernel","version":"1.0.0"}');
      writeFileSync(
        join(root, "src/main.ts"),
        [
          'import { Simd } from "skathi:intrinsics";',
          "const k = Simd.kernelF32(x => x.add(true));",
          "const a = new Float32Array(2);",
          "Simd.kernelF32((x, y) => x.sub(y)).run(a, a);",
          "Simd.kernelI32((x, y) => x.greaterThan(y));",
          "Simd.kernelI32(x => x.mul(x)).run(a, a);",
          "Simd.kernelF32(x => x.sum().abs());",
          "Simd.kernelI32((x, y) => x.dot(y)).run(new Int32Array(2));",
          "Simd.kernelI32(x => x.mul(1.5));",
          "Simd.kernelF32((x, y) => x.add(y)).run(a, 1, 2);",
          "Simd.kernelF64(x => x.mul(1e400));",
          "Simd.kernelF64(x => x.abs().sum()).run(a);",
          "console.log(k);",
        ].join("\n"),
      );
      const messages: string[] = [];
      const failure = await buildApp({
        target: root,
        out: join(root, "dist"),
        aot: true,
        log: (l) => messages.push(l),
      }).then(
        () => "",
        (e: unknown) => String(e),
      );
      const errors = Array.from(
        failure.matchAll(/error\[(SK700[23])\].*\n\s*--> src\/main\.ts:(\d+):\d+/g),
        ([, code, line]) => [Number(line), code],
      );
      for (const line of [2, 5, 7, 9, 11]) bunExpect(errors).toContainEqual([line, "SK7002"]);
      for (const line of [4, 6, 8, 10, 12]) bunExpect(errors).toContainEqual([line, "SK7003"]);
      bunExpect(failure).not.toContain("or build with --no-aot");
      bunExpect(messages.join("\n")).not.toContain("AOT toolchain");
    },
    BUILD_T,
  );

  test.skipIf(!emitsKernels || !typedKernels)(
    `${kernelIsa} AOT kernels match arithmetic, masks, reductions, scalar operands, 32 live temporaries and every tail`,
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const root = join(caches, "kernel-spills");
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "kernelspills", version: "1.0.0" }));
      // Consuming the chain backwards keeps all 32 values live at the last division.
      const terms = Array.from({ length: 32 }, (_, i) => `v${i}`);
      const body = terms.map((v, i) => `const ${v} = ${i ? `${terms[i - 1]}.div(z)` : "x.div(y)"};`);
      const sum = terms.reverse().reduce((s, v) => `${s}.add(${v})`, "x");
      const doubleChecks = doubles
        ? `const wide = Simd.kernelF64((x, y, z) => { ${body.join("\n")} return ${sum}; });
           const adjust64 = Simd.kernelF64((x, gain, bias) => x.mul(gain).add(bias));
           const fused64 = Simd.kernelF64((x, y, z) => x.fma(y, z).sub(x.mul(y).add(z)));
           const select64 = Simd.kernelF64((x, y) => x.lessThan(y).select(-0, x.abs().sqrt().mul(1.0000000000000002)));
           const energy64 = Simd.kernelF64((x, y, z) => x.sub(y).abs().dot(z));
           const min64 = Simd.kernelF64(x => x.mul(1e100).min());
           const max64 = Simd.kernelF64(x => x.mul(1e100).max());
           function checkDoubles(n) {
             const raw = new Float64Array(n + 2).fill(-7);
             const x = raw.subarray(1, n + 1);
             const y = new Float64Array(n).fill(3);
             const z = new Float64Array(n).fill(1.25);
             for (let i = 0; i < n; i++) x[i] = i - 11;
             wide.run(x, x, y, z);
             for (let i = 0; i < n; i++) {
               const values = [(i - 11) / 3];
               for (let j = 1; j < 32; j++) values.push(values[j - 1]! / 1.25);
               let expected = i - 11;
               for (let j = 31; j >= 0; j--) expected += values[j]!;
               if (!Object.is(x[i], expected)) throw Error("F64 spill at " + i);
             }
             for (let shape = 0; shape < 4; shape++) {
               const gain = shape & 1 ? 1.0000000000000002 : y;
               const bias = shape & 2 ? -16777216 : z;
               x.fill(16777217);
               const lanes = [0, 0, 0, 0];
               for (let i = 0; i < n; i++) {
                 const g = typeof gain === "number" ? gain : gain[i]!;
                 const b = typeof bias === "number" ? bias : bias[i]!;
                 lanes[i % 4] += Math.abs(x[i]! - g) * b;
               }
               const expected = (lanes[0] + lanes[2]) + (lanes[1] + lanes[3]);
               if (!Object.is(energy64.run(x, gain, bias), expected)) throw Error("F64 dot " + n);
               adjust64.run(x, x, gain, bias);
               if (!x.every(v => v === 16777217 * (shape & 1 ? 1.0000000000000002 : 3) + (shape & 2 ? -16777216 : 1.25)))
                 throw Error("F64 scalar shape " + shape);
             }
             fused64.run(x, x.fill(134217729), 134217729, -18014398777917440);
             if (!x.every(v => v === 1)) throw Error("F64 contraction");
             for (let i = 0; i < n; i++) x[i] = i % 2 ? -1 : 1;
             select64.run(x, x, 0);
             if (!x.every((v, i) => Object.is(v, i % 2 ? -0 : 1.0000000000000002))) throw Error("F64 selection");
             x.fill(0);
             if (n > 1) x[n - 1] = -0;
             if (!Object.is(min64.run(x), n > 1 ? -0 : n ? 0 : Infinity) ||
                 !Object.is(max64.run(x), n ? 0 : -Infinity)) throw Error("F64 zero or empty");
             if (n) {
               x[n - 1] = NaN;
               if (!Number.isNaN(min64.run(x)) || !Number.isNaN(max64.run(x))) throw Error("F64 NaN");
             }
             if (raw[0] !== -7 || raw[n + 1] !== -7) throw Error("F64 bounds");
           }`
        : "";
      const broadcastChecks = scalarOperands
        ? `const adjust = Simd.kernelF32((x, gain, bias) => x.mul(gain).add(bias));
           const fixed = Simd.kernelF32(x => x.mul(4097).add(-16785408));
           const choose = Simd.kernelF32((x, limit) => x.greaterThan(limit).select(x.mul(-2), -0));
           const weighted = Simd.kernelF32((x, y) => x.sub(y).abs().dot(0.25));
           const clamp = Simd.kernelI32((x, limit, factor) => x.greaterThan(limit).select(x.mul(factor), -2147483648));
           const signedDot = Simd.kernelI32((x, y) => x.add(-1).dot(y));
           const fill = Simd.kernelF32((x, y, z) => z);
           function checkBroadcast(n: number) {
             const raw = new Float32Array(n + 2).fill(-1);
             const x = raw.subarray(1, n + 1);
             const out = new Float32Array(n);
             const y = new Float32Array(n);
             const z = new Float32Array(n);
             for (let i = 0; i < n; i++) {
               x[i] = i - 7;
               y[i] = (i % 3) / 7;
               z[i] = (i % 19) + 1;
             }
             for (let shape = 0; shape < 4; shape++) {
               const gain = shape & 1 ? 1.1 : y;
               const bias = shape & 2 ? -0.5 : z;
               adjust.run(out, x, gain, bias);
               for (let i = 0; i < n; i++) {
                 const g = typeof gain === "number" ? Math.fround(gain) : gain[i]!;
                 const b = typeof bias === "number" ? bias : bias[i]!;
                 if (!Object.is(out[i], Math.fround(Math.fround(x[i]! * g) + b))) throw Error("shape " + shape + " at " + n);
               }
             }
             for (const limit of [-3, 5]) {
               choose.run(out, x, limit);
               if (!out.every((v, i) => Object.is(v, x[i]! > limit ? x[i]! * -2 : -0))) throw Error("select " + n);
               for (let i = 0; i < n; i++) out[i] = Math.abs(x[i]! - limit);
               if (weighted.run(x, limit) !== Simd.sumF32(out) * 0.25) throw Error("weighted " + n);
             }
             fill.run(out, x, 0, -0);
             if (!out.every(v => Object.is(v, -0))) throw Error("scalar identity " + n);
             x.fill(4097);
             fixed.run(x, x);
             if (!x.every(v => v === 0) || raw[0] !== -1 || raw[n+1] !== -1) throw Error("literal rounding " + n);
             const a = new Int32Array(x.buffer, x.byteOffset, n);
             let expected = 0;
             for (let i = 0; i < n; i++) {
               a[i] = i - 3;
               expected = (expected + Math.imul(i - 4, -2147483648)) | 0;
             }
             if (signedDot.run(a, -2147483648) !== expected) throw Error("signed dot " + n);
             clamp.run(a, a, -2, 2147483647);
             if (!a.every((v, i) => v === (i > 1 ? Math.imul(i - 3, 2147483647) : -2147483648))) throw Error("signed clamp " + n);
           }`
        : "";
      const reductionChecks = reductions
        ? `const total = Simd.kernelF32((x, y) => x.sub(y).sum());
           const product = Simd.kernelF32((x, y, z) => x.sub(y).dot(z));
           const minimum = Simd.kernelF32((x, y) => x.mul(y).min());
           const maximum = Simd.kernelF32((x, y) => x.mul(y).max());
           const signedTotal = Simd.kernelI32((x, y) => x.sub(y).sum());
           const signedProduct = Simd.kernelI32((x, y, z) => x.sub(y).dot(z));
           const signedMin = Simd.kernelI32((x, y) => x.sub(y).min());
           const signedMax = Simd.kernelI32((x, y) => x.sub(y).max());
           function checkReductions(n: number) {
             const x = new Float32Array(n + 1).subarray(1);
             const y = new Float32Array(n);
             const z = new Float32Array(n);
             const diff = new Float32Array(n);
             for (let i = 0; i < n; i++) {
               x[i] = [1e10, -1e10, 4097, 0.125, -1][i % 5]!;
               y[i] = (i % 33) / 7;
               z[i] = (i % 17) / 3 - 1;
               diff[i] = x[i]! - y[i]!;
             }
             if (!Object.is(total.run(x, y), Simd.sumF32(diff)) ||
                 !Object.is(product.run(x, y, z), Simd.dotF32(diff, z))) throw Error("float sum or dot at " + n);
             y.fill(1);
             x.fill(-0);
             for (const value of [0, -0, NaN, -Infinity, Infinity]) {
               if (n) x[n - 1] = value;
               if (!Object.is(minimum.run(x, y), Simd.minF32(x)) ||
                   !Object.is(maximum.run(x, y), Simd.maxF32(x))) throw Error("float extrema at " + n);
             }
             const a = new Int32Array(x.buffer, x.byteOffset, n);
             const b = new Int32Array(n);
             const c = new Int32Array(n);
             let sum = 0, dot = 0, low = 2147483647, high = -2147483648;
             for (let i = 0; i < n; i++) {
               a[i] = Math.imul(i + 1, 0x7fffffff);
               b[i] = i - 33;
               c[i] = Math.imul(65537, i - 1);
               const d = (a[i]! - b[i]!) | 0;
               sum = (sum + d) | 0;
               dot = (dot + Math.imul(d, c[i]!)) | 0;
               low = Math.min(low, d);
               high = Math.max(high, d);
             }
             if (signedTotal.run(a, b) !== sum || signedProduct.run(a, b, c) !== dot ||
                 signedMin.run(a, b) !== low || signedMax.run(a, b) !== high) throw Error("signed reduction at " + n);
           }`
        : "";
      writeFileSync(
        join(root, "src", "main.ts"),
        `import { createApp, h } from "@skathi-native/runtime";
         import { Simd } from "skathi:intrinsics";
         const series = Simd.kernelF32((x, y, z) => { ${body.join("\n")} return ${sum}; });
         ${reductionChecks}
         ${broadcastChecks}
         ${doubleChecks}
         const rounding = Simd.kernelF32((x, y, z) => x.fma(y, z).sub(x.mul(y).add(z)));
         const pick = Simd.kernelF32((x, y, z) => x.equal(y).select(x, x.lessThan(y).select(z, x.greaterThan(y).select(y, z))));
         const signed = Simd.kernelI32((x, y, z) => {
           const high = x.greaterThan(y);
           const product = x.mul(z);
           const sum = y.add(z);
           return high.select(product, sum).sub(high.select(sum, product));
         });
         createApp({ render: () => h("div", "Kernels") }).mount("#app");
         setTimeout(() => {
           try {
             for (let n = 0; n <= 35; n++) {
               const raw = new Float32Array(n + 2).fill(-1);
               const x = raw.subarray(1, n + 1);
               const y = new Float32Array(n).fill(3);
               const z = new Float32Array(n).fill(1.25);
               for (let i = 0; i < n; i++) x[i] = i - 11;
               series.run(x, x, y, z);
               for (let i = 0; i < n; i++) {
                 const values = [Math.fround((i - 11) / 3)];
                 for (let j = 1; j < 32; j++) values.push(Math.fround(values[j - 1]! / 1.25));
                 let expected = i - 11;
                 for (let j = 31; j >= 0; j--) expected = Math.fround(expected + values[j]!);
                 if (!Object.is(x[i], expected)) throw Error("lane " + i + " of " + n);
               }
               rounding.run(x, x.fill(4097), y.fill(4097), z.fill(-16785408));
               if (!x.every(v => v === 1) || raw[0] !== -1 || raw[n + 1] !== -1) throw Error("rounding or bounds");

               const bits = [0x80000000, 0, 0x7fffffff, 0x7fc12345, 0xffffffff, 1, 0x7f800000, 0xff800000, 0x3f800000];
               const a = new Uint32Array(x.buffer, x.byteOffset, n);
               const b = new Uint32Array(y.buffer);
               const c = new Uint32Array(z.buffer);
               const expected = new Uint32Array(n);
               for (let i = 0; i < n; i++) {
                 a[i] = bits[i % bits.length]!;
                 b[i] = bits[(i + 1) % bits.length]!;
                 c[i] = 0xffc12345;
                 expected[i] = x[i] === y[i] ? a[i]! : x[i]! > y[i]! ? b[i]! : c[i]!;
               }
               pick.run(x, x, y, z);
               if (!a.every((v, i) => v === expected[i])) throw Error("float selection changed bits");
               const u = new Int32Array(a.buffer, a.byteOffset, n);
               const v = new Int32Array(b.buffer);
               const w = new Int32Array(c.buffer);
               for (let i = 0; i < n; i++) {
                 u[i] = bits[i % bits.length]!;
                 w[i] = Math.imul(i + 1, 0x7fffffff);
                 const product = Math.imul(u[i]!, w[i]!);
                 const sum = (v[i]! + w[i]!) | 0;
                 expected[i] = u[i]! > v[i]! ? product - sum : sum - product;
               }
               signed.run(u, u, v, w);
               if (!a.every((value, i) => value === expected[i]) || raw[0] !== -1 || raw[n + 1] !== -1)
                 throw Error("integer selection, overflow or bounds");
             }
             ${reductions ? "for (let n = 0; n <= 35; n++) checkReductions(n); checkReductions(4099);" : ""}
             ${scalarOperands ? "for (let n = 0; n <= 35; n++) checkBroadcast(n); checkBroadcast(4099);" : ""}
             ${doubles ? "for (let n = 0; n <= 35; n++) checkDoubles(n); checkDoubles(4099);" : ""}
             console.log("kernel-spills passed");
           } finally {
             setTimeout(() => window.close(), 50);
           }
         }, 0);`,
      );
      const built = await buildApp({
        target: root,
        out: join(caches, "kernel-spills-exe"),
        mode: "release",
        aot: true,
        console: true,
      });
      const exe = built.exe!;
      bunExpect(built.native!.container).toBe(appImage(exe));
      async function runKernels(executable = exe) {
        const child = Bun.spawn([executable], {
          windowsHide: true,
          stdin: "ignore",
          env: {
            ...process.env,
            SK_OWNER_PID: String(process.pid),
            SK_PERF: "1",
            SK_DIALOGS: "scripted",
            SK_SINGLE_INSTANCE: "0",
            SK_WINDOW_FOCUS: "never",
            SK_LAUNCH_RAISE: "off",
          },
          stdout: "pipe",
          stderr: "pipe",
          timeout: T,
        });
        const [stdout, stderr, status] = await Promise.all([
          new Response(child.stdout).text(),
          new Response(child.stderr).text(),
          child.exited,
        ]);
        return { log: stdout + stderr, status };
      }
      const aot = await runKernels();
      bunExpect(aot.log).toContain("kernel-spills passed");
      bunExpect(aot.status).toBe(0);
      if (runsKernels) {
        bunExpect(aot.log).toMatch(boundInteger);
        if (doubles) {
          bunExpect(aot.log).toMatch(boundDouble);
          bunExpect(aot.log.match(new RegExp(boundDoubleReduction, "g"))).toHaveLength(3);
          bunExpect(aot.log).toContain(`bound ${kernelIsa} kernelF64 scalar variants from the app image`);
        }
        if (reductions) {
          bunExpect(aot.log.match(new RegExp(boundFloatReduction, "g"))).toHaveLength(scalarOperands ? 5 : 4);
          bunExpect(aot.log.match(new RegExp(boundIntReduction, "g"))).toHaveLength(scalarOperands ? 5 : 4);
        }
        if (scalarOperands)
          bunExpect(
            aot.log.match(new RegExp(`bound ${kernelIsa} kernelF32 scalar variants from the app image`, "g")),
          ).toHaveLength(2);
        if (mac || guaranteed?.includes("fma"))
          bunExpect(aot.log.match(new RegExp(boundKernel, "g"))).toHaveLength(scalarOperands ? 5 : 3);
      }
      let copy: string;
      if (mac) {
        const { AD_HOC, signBundle } = await import("../../cli/cli/macos-bundle");
        const { compileKernels } = await import("../../cli/cli/aot-build");
        const kernels = compileKernels(built.host!.exe, readFileSync(join(dirname(built.skpk), "kernels.f32")))!;
        const app = join(caches, "damaged.app");
        cpSync(built.bundle!.app, app, { recursive: true });
        copy = join(app, "Contents", "MacOS", basename(exe));
        const dylib = appImage(copy)!;
        const bytes = readFileSync(dylib);
        const at = bytes.indexOf(kernels);
        bunExpect(at).toBeGreaterThan(0);
        bytes[at] = bytes[at]! ^ 1;
        writeFileSync(dylib, bytes);
        // A valid signature lets the host check the kernel digest after dyld loads the library.
        signBundle("codesign", dylib, AD_HOC, null);
        signBundle("codesign", app, AD_HOC, null);
      } else {
        const { readPe, patchFile } = await import("../../cli/cli/pe");
        const offset = linux
          ? built.elf!.payloadOffset + loadPayload(exe).payload.find(KIND.NATIVE_IMAGE, "sk/kernels.image")!.start
          : readPe(exe).sections.find((s) => s.name === ".skf32")!.raw;
        copy = join(dirname(exe), linux ? "damaged" : "damaged.exe");
        copyFileSync(exe, copy);
        patchFile(copy, offset, Uint8Array.of(0));
      }
      const damaged = await runKernels(copy);
      bunExpect(damaged.status).not.toBe(0);
      bunExpect(damaged.log).toContain("the SIMD kernels differ");
      bunExpect(damaged.log).not.toContain("kernel-spills passed");
    },
    BUILD_T,
  );
});
