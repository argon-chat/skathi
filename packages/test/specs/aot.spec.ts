// `sk build --aot`: apps/hello compiled to a native image, stamped into an AOT-capable host and run
// through the devtools protocol. Proves the app mounted from the image, not from app.prod.js, and
// compares startup with the same exe told to run its JavaScript (SK_APP_ENGINE=jit).
//
// Needs a standard host with the native AOT loader (a release host, or `cargo build --release -p sk-app
// --features prod,native-aot` with REDJS_AOT_BUILTIN_TABLE_DIR) and a matching sk-aot (SK_AOT_COMPILER, the
// checkout's tools/sk-aot build, or the release's). Without them it skips and says why.

import { afterAll, describe, expect as bunExpect, test } from "bun:test";
import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { bareHost, EDITION, expect, launch, refuseStaleBareHost, REPO, WORK_DIR, type SkApp } from "../src/index";
import { readPayload } from "../../cli/cli/payload";
import { KIND, NAMES } from "../../cli/cli/skpk";
import { hostInfo, type HostInfo } from "../../cli/cli/host";
import type { BuildResult } from "../../cli/cli/build-app";
import { Client } from "./_debug-client";
import { controls } from "./_native-inspector";

const T = 60_000;
const BUILD_T = 20 * 60_000;

const WINDOWS = process.platform === "win32";
const LIBRARY = WINDOWS ? "dll" : "dylib";
/** Where `sk build` puts the containers of an app whose executable is `exe`. */
const imageDirectory = (exe: string) => (WINDOWS ? dirname(exe) : join(dirname(dirname(exe)), "Frameworks"));
const ranFromImage = (kind: "worker" | "worklet") =>
  new RegExp(`\\.js runs from its image in \\S+\\.${kind}\\.image\\.${LIBRARY}`);

async function setup(): Promise<{ host: string; info: HostInfo } | { skip: string }> {
  if (!(WINDOWS && process.arch === "x64") && !(process.platform === "darwin" && process.arch === "arm64"))
    return { skip: "AOT builds run on Windows x64 and macOS arm64" };
  if (EDITION !== "desktop") return { skip: "it packages a desktop app" };
  await refuseStaleBareHost("standard");
  const host = await bareHost("standard").catch((e: Error) => e.message);
  if (!existsSync(host)) return { skip: `no standard host: ${host}` };
  const info = hostInfo(host);
  if (!info.aot) return { skip: `${host} was built without the native AOT loader (native-aot)` };
  return { host, info };
}

const ready = await setup();
if ("skip" in ready) console.warn(`[aot.spec] skipped: ${ready.skip}`);
const info = "info" in ready ? ready.info : undefined;
const kernelIsa = WINDOWS ? "AVX2" : "NEON";
const emitsKernels = (WINDOWS ? info?.kernelF32Avx2 : info?.kernelF32Neon) === 1;
const guaranteed = info?.cpu?.guaranteed;
const runsKernels = !WINDOWS || guaranteed?.includes("avx2");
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
const opened: SkApp[] = [];
const caches = join(WORK_DIR, `aot-caches-${process.pid}`);
afterAll(async () => {
  for (const app of opened) await app.close();
  rmSync(caches, { recursive: true, force: true });
});

const lines = (app: SkApp, pattern: RegExp) =>
  readFileSync(app.hostLog, "utf8")
    .split(/\r?\n/)
    .filter((l) => pattern.test(l))
    .map((l) => l.trim());

async function run(build: BuildResult, label: string, env: Record<string, string>) {
  const t0 = performance.now();
  const app = await launch({
    app: label,
    exe: build.exe!,
    packaged: build.config.name,
    label,
    window: [1100, 820],
    env: { SK_PERF: "1", ...env },
  });
  opened.push(app);
  await expect(app.locator(".tab").nth(0)).toHaveText("Forms");
  const mounted = Math.round(performance.now() - t0);
  return { app, mounted };
}

function report(app: SkApp, title: string, mounted: number) {
  console.log(`[aot.spec] ${title}: mounted ${mounted} ms after spawn`);
  for (const l of lines(app, /\[native-aot\]|\[bytecode\]|boot->first-frame|boot js/)) console.log(`[aot.spec]   ${l}`);
}

describe.skipIf("skip" in ready)("sk build --aot", () => {
  let build: BuildResult;

  test(
    "apps/hello compiles to a native image in a container beside the exe, its manifest in the payload",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      build = await buildApp({
        target: join(REPO, "apps", "hello"),
        out: join(WORK_DIR, "packaged", `aot-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => console.log(`[aot.spec] ${l}`),
      });
      bunExpect(build.native).not.toBeNull();
      bunExpect(basename(build.native!.compiler)).toBe(WINDOWS ? "sk-aot.exe" : "sk-aot");
      const native = build.native!;
      const payload = readPayload(new Uint8Array(readFileSync(build.skpk)));
      const kinds = payload.entries.map((e) => [e.kind, e.name]);
      bunExpect(kinds).toContainEqual([KIND.NATIVE_MANIFEST, NAMES.NATIVE_MANIFEST]);
      bunExpect(kinds).not.toContainEqual([KIND.NATIVE_IMAGE, NAMES.NATIVE_IMAGE]);
      bunExpect(native.container).toBe(join(imageDirectory(build.exe!), `app.image.${LIBRARY}`));
      bunExpect(existsSync(native.container!)).toBe(true);
      bunExpect(kinds).toContainEqual([KIND.SCRIPT, NAMES.SCRIPT]);
      const manifest = JSON.parse(readFileSync(native.manifest, "utf8")) as Record<string, unknown>;
      bunExpect(manifest.kind).toBe("application");
      bunExpect(manifest.imageBytes).toBe(native.imageBytes);
      console.log(
        `[aot.spec] bundle ${(build.bundleBytes / 1024).toFixed(0)} KiB -> image ${(native.imageBytes / 2 ** 20).toFixed(1)} MiB ` +
          `in ${native.container ?? "the exe"}, sk-aot ${native.ms} ms`,
      );
    },
    BUILD_T,
  );

  test(
    "the exe mounts hello from the image where it lies, and expands nothing",
    async () => {
      const { app, mounted } = await run(build, "aot-hello", { SK_AOT_CACHE_DIR: join(caches, "native") });
      await app.locator(".tab").nth(2).click();
      await expect(app.locator(".card .title")).toContainText("Motion");
      bunExpect(await app.eval("typeof globalThis.__SK_AOT_HOST__")).toBe("object");
      await app.eval(
        "void Promise.allKeyed({ a: 1, b: Promise.resolve(2) }).then((r) => (globalThis.__keyed = JSON.stringify(r)))",
      );
      bunExpect(await app.eval("globalThis.__keyed ?? null")).toBe('{"a":1,"b":2}');
      bunExpect(
        lines(app, new RegExp(`\\[native-aot\\] selected application image .*app\\.image\\.${LIBRARY}`)),
      ).toHaveLength(1);
      bunExpect(existsSync(join(caches, "native"))).toBe(false);
      bunExpect(lines(app, /\[native-aot\] application native entry completed/)).toHaveLength(1);
      bunExpect(lines(app, /\[bytecode\]/)).toEqual([]);
      report(app, "AOT", mounted);
      await app.close();
    },
    T,
  );

  test(
    "location.reload() runs app.prod.js, since the native entry evaluates once per process",
    async () => {
      const { app } = await run(build, "aot-hello-reload", { SK_AOT_CACHE_DIR: join(caches, "native") });
      bunExpect(await app.eval(`(() => { location.reload(); return "asked"; })()`)).toBe("asked");
      const deadline = Date.now() + 20_000;
      while (!lines(app, /\[native-aot\] reload: running app\.prod\.js/).length && Date.now() < deadline)
        await new Promise((r) => setTimeout(r, 100));
      bunExpect(lines(app, /\[native-aot\] reload: running app\.prod\.js/)).toHaveLength(1);
      await expect(app.locator(".tab").nth(0)).toHaveText("Forms");
      await app.locator(".tab").nth(2).click();
      await expect(app.locator(".card .title")).toContainText("Motion");
      await app.close();
    },
    T,
  );

  test.each(["cold", "warm"])(
    "SK_APP_ENGINE=jit runs app.prod.js from the same exe (%s bytecode cache)",
    async (cache) => {
      const { app, mounted } = await run(build, `aot-hello-jit-${cache}`, {
        SK_APP_ENGINE: "jit",
        SK_BYTECODE_CACHE_DIR: join(caches, "jsc"),
      });
      bunExpect(await app.eval("typeof globalThis.__SK_AOT_HOST__")).toBe("undefined");
      bunExpect(lines(app, /SK_APP_ENGINE=jit/)).toHaveLength(1);
      bunExpect(lines(app, /selected application image/)).toEqual([]);
      report(app, `JIT (${cache} bytecode cache)`, mounted);
      await app.close();
    },
    T,
  );

  test(
    "the debugger refuses the image and says so in Sources, and stops in the sources with SK_APP_ENGINE=jit",
    async () => {
      const { app } = await run(build, "aot-hello-debug", { SK_AOT_CACHE_DIR: join(caches, "native") });
      const image = new Client(app);
      const { noDebugger, features } = (await image.ask("ping")).data;
      bunExpect(noDebugger).toContain("SK_APP_ENGINE=jit");
      bunExpect(features).not.toContain("debug");
      for (const op of ["enable", "break", "pause"])
        bunExpect(await image.ask("debug", { op, url: "Counter.vue", line: 13 })).toMatchObject({
          ok: false,
          error: noDebugger,
        });
      image.close();
      const inspector = await launch({ app: "devtools", inspector: app });
      opened.push(inspector);
      const ui = controls(inspector);
      await ui.wait((s) => s.rows.length > 0);
      await ui.action("panel", { panel: "Sources" });
      const { sources } = await ui.wait((s) => !!s.sources.unavailable);
      bunExpect(sources.unavailable).toContain("SK_APP_ENGINE=jit");
      await inspector.close();
      await app.close();

      const { app: jit } = await run(build, "aot-hello-debug-jit", { SK_APP_ENGINE: "jit" });
      const c = new Client(jit);
      const { places } = await c.debug("break", { url: "Counter.vue", line: 13 });
      bunExpect(places).toHaveLength(1);
      await jit.locator(".tab").nth(2).click();
      const { place } = await c.pause();
      bunExpect(place).toMatchObject({
        line: 13,
        file: bunExpect.stringMatching(/hello\/src\/components\/Counter\.vue$/),
      });
      await c.debug("detach");
      c.close();
      await jit.close();
    },
    T,
  );

  // The runtime wires these by `typeof` of host functions that the preludes and the host bind before
  // the entry, outside the image.
  test(
    "host functions bound outside the image wire focus() and the native locale",
    async () => {
      const root = join(WORK_DIR, `aot-probe-${process.pid}`);
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(
        join(root, "sk.config.json"),
        JSON.stringify({ name: "aotprobe", productName: "AotProbe", version: "0.1.0" }),
      );
      writeFileSync(
        join(root, "src", "main.ts"),
        [
          'import { appLocale, createApp, h } from "vue";',
          'appLocale.define({ en: { "aot.probe": "from the host catalog" } });',
          'createApp({ render: () => h("input", { class: "probe" }) }).mount();',
        ].join("\n"),
      );
      const { buildApp } = await import("../../cli/cli/build-app");
      const probe = await buildApp({
        target: root,
        out: join(WORK_DIR, "packaged", `aot-probe-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => console.log(`[aot.spec] ${l}`),
      });
      const app = await launch({
        app: "aot-probe",
        exe: probe.exe!,
        packaged: probe.config.name,
        label: "aot-probe",
        window: [600, 400],
        env: { SK_AOT_CACHE_DIR: join(caches, "native") },
      });
      opened.push(app);
      await expect(app.locator(".probe")).toHaveCount(1);
      bunExpect(lines(app, /\[native-aot\] application native entry completed/)).toHaveLength(1);
      bunExpect(await app.eval(`__sk_appLocale.t("aot.probe")`)).toBe("from the host catalog");
      bunExpect(
        await app.eval(
          `(() => { const input = document.querySelector(".probe"); input.focus(); return document.activeElement === input; })()`,
        ),
      ).toBe(true);
      bunExpect(lines(app, /no programmatic focus/)).toEqual([]);
      await app.close();
    },
    BUILD_T,
  );

  test(
    "Low is unavailable in the native image and works from source in the same exe",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const built = await buildApp({
        target: join(REPO, "packages", "test", "apps", "isolator"),
        out: join(WORK_DIR, "packaged", `aot-isolator-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => console.log(`[aot.spec] ${l}`),
      });
      for (const engine of ["native", "jit"]) {
        const native = engine === "native";
        const app = await launch({
          app: "aot-isolator",
          exe: built.exe!,
          packaged: built.config.name,
          label: `aot-isolator-${engine}`,
          window: [360, 200],
          env: native ? { SK_AOT_CACHE_DIR: join(caches, "native") } : { SK_APP_ENGINE: "jit" },
        });
        opened.push(app);
        const result = app.locator("#ready");
        await expect(result).toHaveText("Isolates");
        bunExpect(lines(app, /\[native-aot\] application native entry completed/)).toHaveLength(native ? 1 : 0);
        const support: unknown = await app.eval(`(() => {
          const { isolator, IsolateLevel } = __SK_TEST_ISOLATION__;
          const level = IsolateLevel.Low;
          const { available, reason } = isolator.supports(level);
          const result = document.getElementById("ready");
          isolator.create({ level }).then(
            async plugin => { await plugin.terminate(); result.textContent = plugin.level; },
            error => { result.textContent = error.code; },
          );
          return { available, hasReason: Boolean(reason) };
        })()`);
        bunExpect(support).toEqual({ available: !native, hasReason: native });
        await expect(result).toHaveText(native ? "unsupported" : "realm");
        await app.close();
      }
    },
    BUILD_T,
  );

  test(
    "an audio worklet's first module runs from an image of its own, in a VM of its own",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const built = await buildApp({
        target: join(REPO, "packages", "test", "fixtures", "audio-worklet"),
        out: join(WORK_DIR, "packaged", `aot-worklet-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => console.log(`[aot.spec] ${l}`),
      });
      const app = await launch({
        app: "aot-worklet",
        exe: built.exe!,
        packaged: built.config.name,
        label: "aot-worklet",
        window: [360, 200],
        env: { SK_AOT_CACHE_DIR: join(caches, "native") },
      });
      opened.push(app);
      await expect(app.locator("#root")).toHaveText("audio worklet");
      bunExpect(lines(app, /\[native-aot\] application native entry completed/)).toHaveLength(1);
      await app.eval(
        `globalThis.__awl = ""; (async () => {
          const fixture = globalThis.__SK_TEST_WORKLET__;
          const ctx = new AudioContext();
          await fixture.load(ctx);
          const tone = new AudioWorkletNode(ctx, "tone", { numberOfInputs: 0 });
          const echo = new AudioWorkletNode(ctx, "echo", { numberOfInputs: 0 });
          const meter = ctx.createAnalyser();
          tone.connect(meter);
          const answers = [await fixture.ask(tone, "ping"), await fixture.ask(echo, "pong")];
          await new Promise((r) => setTimeout(r, 500));
          const b = new Float32Array(1024);
          meter.getFloatTimeDomainData(b);
          const rms = Math.sqrt(b.reduce((a, v) => a + v * v, 0) / b.length);
          const moved = ctx.currentTime > 0;
          await ctx.close();
          return { answers: answers.map((a) => a.answer), heard: moved ? Math.abs(rms - 0.25) < 1e-3 : true };
        })().then((v) => { globalThis.__awl = JSON.stringify(v); }, (e) => { globalThis.__awl = JSON.stringify(String(e)); }); "started"`,
      );
      let raw = "";
      for (const until = Date.now() + 20_000; !raw && Date.now() < until; await Bun.sleep(50))
        raw = String(await app.eval("globalThis.__awl"));
      bunExpect(JSON.parse(raw)).toEqual({ answers: ["tone:ping", "echo:pong"], heard: true });
      bunExpect(lines(app, ranFromImage("worklet"))).toHaveLength(1);
      await app.close();
    },
    BUILD_T,
  );

  test(
    "each worker runs from an image of its own, on a thread of its own",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const built = await buildApp({
        target: join(REPO, "packages", "test", "fixtures", "workers"),
        out: join(WORK_DIR, "packaged", `aot-workers-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => console.log(`[aot.spec] ${l}`),
      });
      const app = await launch({
        app: "aot-workers",
        exe: built.exe!,
        packaged: built.config.name,
        label: "aot-workers",
        window: [360, 200],
        env: { SK_AOT_CACHE_DIR: join(caches, "native") },
      });
      opened.push(app);
      await expect(app.locator("#root")).toHaveText("workers");
      let raw = "";
      for (const until = Date.now() + 20_000; !raw && Date.now() < until; await Bun.sleep(50))
        raw = String(
          await app.eval(
            `(() => { const f = globalThis.__SK_TEST_WORKERS__; return f.done || f.error ? JSON.stringify(f) : ""; })()`,
          ),
        );
      const fixture = JSON.parse(raw) as { error: string | null; results: Record<string, { sum: number }> };
      bunExpect(fixture.error).toBeNull();
      bunExpect(Object.entries(fixture.results).map(([name, answer]) => [name, answer.sum])).toEqual([
        ["classic", 6],
        ["module", 106],
        ["imported", 12],
      ]);
      bunExpect(lines(app, ranFromImage("worker"))).toHaveLength(3);
      bunExpect(lines(app, /runs from its source/)).toEqual([]);
      await app.close();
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
        host: "host" in ready ? ready.host : undefined,
        aot: true,
        variant: "standard",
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
      if (!("host" in ready)) return;
      const { buildApp } = await import("../../cli/cli/build-app");
      const root = join(caches, "kernel-spills");
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(
        join(root, "sk.config.json"),
        JSON.stringify({ name: "kernelspills", version: "1.0.0", publishSingleFile: WINDOWS }),
      );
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
        host: ready.host,
        mode: "release",
        variant: "standard",
        aot: true,
        console: true,
      });
      const exe = built.exe!;
      bunExpect(built.native!.container).toBe(WINDOWS ? null : join(imageDirectory(exe), "app.image.dylib"));
      async function runKernels(engine: "auto" | "jit", executable = exe) {
        const child = Bun.spawn([executable], {
          windowsHide: true,
          stdin: "ignore",
          env: {
            ...process.env,
            SK_OWNER_PID: String(process.pid),
            SK_PERF: "1",
            SK_APP_ENGINE: engine,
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
      const aot = await runKernels("auto");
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
        if (!WINDOWS || guaranteed?.includes("fma"))
          bunExpect(aot.log.match(new RegExp(boundKernel, "g"))).toHaveLength(scalarOperands ? 5 : 3);
      }
      const jit = await runKernels("jit");
      bunExpect(jit.log).toContain("kernel-spills passed");
      bunExpect(jit.log).not.toMatch(new RegExp(`bound ${kernelIsa} .* from the app image`));
      bunExpect(jit.status).toBe(0);

      if (!WINDOWS) return;
      const { readPe, patchFile } = await import("../../cli/cli/pe");
      const section = readPe(exe).sections.find((s) => s.name === ".skf32")!;
      const copy = join(dirname(exe), "damaged.exe");
      copyFileSync(exe, copy);
      patchFile(copy, section.raw, Uint8Array.of(0));
      const damaged = await runKernels("auto", copy);
      bunExpect(damaged.status).toBe(3);
      bunExpect(damaged.log).toContain("the SIMD kernels differ");
      bunExpect(damaged.log).not.toContain("kernel-spills passed");
    },
    BUILD_T,
  );

  test(
    "a worker that imports std modules and a .toml file runs from its image",
    async () => {
      const { buildApp } = await import("../../cli/cli/build-app");
      const log: string[] = [];
      const built = await buildApp({
        target: join(REPO, "packages", "test", "fixtures", "workers-std"),
        out: join(WORK_DIR, "packaged", `aot-workers-std-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => {
          log.push(l);
          console.log(`[aot.spec] ${l}`);
        },
      });
      if (typedKernels || info?.kernelF32Format === 1)
        bunExpect(log.join("\n")).toContain(
          `skathi:intrinsics kernels compiled: ${doubles ? 9 : scalarOperands ? 7 : reductions ? 6 : typedKernels ? 4 : 3}`,
        );
      if (emitsKernels) {
        bunExpect(log.join("\n")).toContain(
          doubles ? `SIMD kernel code · ${kernelIsa}` : `${typedKernels ? "kernel32" : "kernelF32"} ${kernelIsa} code`,
        );
        const manifest = JSON.parse(readFileSync(built.native!.manifest, "utf8")) as Record<string, unknown>;
        bunExpect(manifest.kernelF32Sha256).toMatch(/^[a-f0-9]{64}$/);
      }
      const app = await launch({
        app: "aot-workers-std",
        exe: built.exe!,
        packaged: built.config.name,
        label: "aot-workers-std",
        window: [360, 200],
        env: { SK_PERF: "1", SK_AOT_CACHE_DIR: join(caches, "native") },
      });
      opened.push(app);
      await expect(app.locator("#root")).toHaveText("workers-std");
      let raw = "";
      for (const until = Date.now() + 20_000; !raw && Date.now() < until; await Bun.sleep(50))
        raw = String(
          await app.eval(
            `(() => { const f = globalThis.__SK_TEST_WORKERS_STD__; return f.report || f.error ? JSON.stringify(f) : ""; })()`,
          ),
        );
      const fixture = JSON.parse(raw) as { error: string | null; report: Record<string, unknown> | null };
      bunExpect(fixture.error).toBeNull();
      bunExpect(fixture.report).toMatchObject({
        binary: 0xcbf43926,
        intrinsics: 15,
        text: [1],
        toml: 7,
        settings: "from a worker",
      });
      bunExpect(lines(app, ranFromImage("worker"))).toHaveLength(1);
      if (emitsKernels && runsKernels) bunExpect(lines(app, boundKernel)).toHaveLength(scalarOperands ? 2 : 1);
      if (typedKernels && emitsKernels && runsKernels) bunExpect(lines(app, boundInteger)).toHaveLength(1);
      if (doubles && emitsKernels && runsKernels) {
        bunExpect(lines(app, boundDouble)).toHaveLength(1);
        bunExpect(lines(app, boundDoubleReduction)).toHaveLength(1);
      }
      if (reductions && emitsKernels && runsKernels) {
        bunExpect(lines(app, boundFloatReduction)).toHaveLength(1);
        bunExpect(lines(app, boundIntReduction)).toHaveLength(1);
      }
      bunExpect(lines(app, /runs from its source/)).toEqual([]);
      await app.close();
    },
    BUILD_T,
  );

  test(
    "an app that imports nothing runs from its image and sees the host's functions",
    async () => {
      const root = join(WORK_DIR, `aot-bare-${process.pid}`);
      mkdirSync(join(root, "src"), { recursive: true });
      writeFileSync(
        join(root, "sk.config.json"),
        JSON.stringify({ name: "aotbare", productName: "AotBare", version: "0.1.0" }),
      );
      writeFileSync(
        join(root, "src", "main.ts"),
        [
          "declare const __sk_fullscreen_window: unknown;",
          'console.log("aot-bare", typeof __sk_fullscreen_window);',
        ].join("\n"),
      );
      const { buildApp } = await import("../../cli/cli/build-app");
      const bare = await buildApp({
        target: root,
        out: join(WORK_DIR, "packaged", `aot-bare-${process.pid}`),
        host: "host" in ready ? ready.host : undefined,
        variant: "standard",
        aot: true,
        log: (l) => console.log(`[aot.spec] ${l}`),
      });
      const app = await launch({
        app: "aot-bare",
        exe: bare.exe!,
        packaged: bare.config.name,
        label: "aot-bare",
        window: [400, 300],
        waitForMount: false,
        env: { SK_AOT_CACHE_DIR: join(caches, "native") },
      });
      opened.push(app);
      const deadline = Date.now() + 20_000;
      while (!lines(app, /aot-bare function/).length && Date.now() < deadline)
        await new Promise((r) => setTimeout(r, 100));
      bunExpect(lines(app, /aot-bare function/)).toHaveLength(1);
      bunExpect(lines(app, /\[native-aot\] application native entry completed/)).toHaveLength(1);
      await app.close();
    },
    BUILD_T,
  );
});
