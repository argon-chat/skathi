import { afterAll, describe, expect, spyOn, test } from "bun:test";
import * as childProcess from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import {
  compileNative,
  compilerInfo,
  compilerMismatch,
  nativeManifest,
  repoSkAot,
  removedFeatureProblem,
  scriptsManifest,
  type NativeImage,
} from "../aot/native";
import { loadPin, pinnedCompilerInfo } from "../aot/pin";
import { closedUses } from "../aot/closed";
import { nativeInput, opaqueGlobals, opaqueHost, SCRIPT_TRANSFORM, TABLE_ID, TRANSFORM } from "../aot/transform";
import { scriptContainerName } from "../cli/image-sections";
import { moduleWorkerScript } from "../vitecompat";
import { createContext, runInContext } from "node:vm";
import { removedFeatures, type FeatureUse, type Uses } from "../aot/uses";
import {
  aotCheck,
  aotFlags,
  aotPlatformProblem,
  buildNative,
  compileKernels,
  hostAot,
  kernel32Target,
  kernelFormat,
  resolveAotCompiler,
} from "../cli/aot-build";
import { buildApp, PROD_TS } from "../cli/build-app";
import { ConfigError, loadAppConfig } from "../cli/config";
import { HostError, type HostInfo, type ResolvedHost } from "../cli/host";
import { currentPlatform } from "../cli/platform";
import { quietProgress } from "../cli/term";
import { RULES } from "./check-fixtures";

describe("strict image reachability", () => {
  const none = (): Uses => ({ features: [], unseen: [], entryModules: [1], statistics: {} });
  const inspect = (source: string, witness = "Array.isArray", closed = none()) => {
    const input = nativeInput(source, ["", ""]);
    const section = input.sections.at(-1)!;
    const at = section.byteOffset + Buffer.byteLength(source.slice(0, source.indexOf(witness)));
    const open = none();
    open.unseen.push({ cause: "EvaluatesText", builtin: "Function", module: 0, position: at });
    return closedUses(closed, open, input);
  };
  test("a locked predicate reference can be distinguished from calling a constructor after it", () => {
    const base = "/* 🪟 */ let isArray=Array.isArray; isArray([]);";
    expect(inspect(base, "isArray=").unseen).toEqual([]);
    expect(inspect(base + "new Function(window.code)", "isArray=").unseen.length).toBeGreaterThan(0);
    expect(inspect(base + "(0,eval)(window.code)", "isArray=").unseen.length).toBeGreaterThan(0);
    expect(inspect(base + "(async()=>{}).constructor(window.code)", "isArray=").unseen.length).toBeGreaterThan(0);
    expect(inspect(base + "import(window.path)", "isArray=").unseen.length).toBeGreaterThan(0);
    expect(inspect(base + "globalThis[window.key](window.code)", "isArray=").unseen.length).toBeGreaterThan(0);
    expect(
      inspect(base + "let run; run=Reflect.get(window, window.key); Reflect.apply(run,null,[])", "isArray=").unseen
        .length,
    ).toBeGreaterThan(0);
  });
  test("preserves unknown causes, shadowed globals and unresolved witness locations", () => {
    const source = "function f(Array) { let pred=Array.isArray; return pred(1) }";
    expect(inspect(source, "pred=").unseen).toHaveLength(1);
    expect(inspect("let pred=Array.isArray; pred=other", "pred=").unseen).toHaveLength(1);
    const closed = none();
    closed.unseen.push({ cause: "RunsUnseenCode", builtin: null, module: 0xffffffff, position: 0 });
    expect(inspect("let pred=Array.isArray", "pred=", closed).unseen).toEqual(closed.unseen);
    expect(inspect("let pred=Array.isArray", "Array.isArray").unseen).toHaveLength(1);
  });
  test("ignores unrelated object methods and locally scoped function names", () => {
    const source = "function f(Function) { return Function(3) } const obj={eval(x) { return x }}; obj.eval(2);";
    expect(closedUses(none(), none(), nativeInput(source, ["", ""])).unseen).toEqual([]);
    expect(closedUses(none(), none(), nativeInput('const k="setTimeout"; globalThis[k](()=>{},0)')).unseen).toEqual([]);
    expect(closedUses(none(), none(), nativeInput('Reflect.get(window,"Function")(window.text)')).unseen).not.toEqual(
      [],
    );
  });
  test("removes only unnamed Bun services from the closed Interpreter report", () => {
    const closed = none();
    const base: FeatureUse = {
      feature: "Interpreter",
      id: 1,
      kind: "Unnamed",
      builtin: "Bun.Transpiler",
      module: 0xffffffff,
      position: 0,
    };
    const named = { ...base, kind: "Named" };
    const unknown = { ...base, builtin: "AnotherBuiltin" };
    closed.features.push(base, named, unknown);
    expect(closedUses(closed, none(), nativeInput("0", ["", ""])).features).toEqual([named, unknown]);
  });
});

const dirs: string[] = [];
afterAll(() => dirs.forEach((d) => rmSync(d, { recursive: true, force: true })));
function app(config: Record<string, unknown>, main = "console.log('hi');\n"): string {
  const root = mkdtempSync(join(tmpdir(), "sk-aot-"));
  dirs.push(root);
  mkdirSync(join(root, "src"));
  writeFileSync(join(root, "src", "main.ts"), main);
  writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "aot-test", version: "1.0.0", ...config }));
  return root;
}

const pin = loadPin();
const preludes = ["globalThis.first = 1;", "globalThis.second = 2;"] as const;
const aot = {
  ...pinnedCompilerInfo(pin),
  transform: TRANSFORM,
  preludeScripts: preludes,
  preludeSha256: createHash("sha256").update(preludes.join("\0")).digest("hex"),
};
function host(info: Partial<HostInfo>): ResolvedHost {
  return {
    exe: "C:/hosts/sk-host.exe",
    source: "--workload",
    info: {
      mode: "prod",
      skathi: "0.0.0",
      crate: "0.1.0",
      variant: "mini",
      devtools: true,
      features: ["native-aot", "no-jsc"],
      jscPin: pin.engine.revision,
      payloadFormat: 3,
      profile: "release",
      aot,
      ...info,
    },
  };
}

describe("flags and config", () => {
  test('"aot" in sk.config.json is a boolean, off by default', () => {
    expect(loadAppConfig(app({ aot: true })).aot).toBe(true);
    expect(loadAppConfig(app({})).aot).toBe(false);
    expect(() => loadAppConfig(app({ aot: "yes" }))).toThrow(ConfigError);
  });

  test("--aot and --no-aot override the config; both is an error", () => {
    expect(aotFlags({}).aot).toBeUndefined();
    expect(aotFlags({ aot: true }).aot).toBe(true);
    expect(aotFlags({ "no-aot": true }).aot).toBe(false);
    expect(() => aotFlags({ aot: true, "no-aot": true })).toThrow();
    expect(aotFlags({ "aot-compiler": "tools/sk-aot.exe" }).aotCompiler).toBe(resolve("tools/sk-aot.exe"));
    expect(() => aotFlags({ "aot-compiler": " " })).toThrow();
    expect(() => aotFlags({ "aot-compiler": true })).toThrow();
  });

  test("AOT requires a compiler on the matching architecture and OS", () => {
    expect(aotPlatformProblem("windows", { platform: "win32", arch: "x64" })).toBeNull();
    expect(aotPlatformProblem("linux", { platform: "linux", arch: "x64" })).toBeNull();
    expect(aotPlatformProblem("macos", { platform: "darwin", arch: "arm64" })).toBeNull();
    for (const [target, here] of [
      ["macos", { platform: "darwin", arch: "x64" }],
      ["macos", { platform: "win32", arch: "x64" }],
      ["windows", { platform: "darwin", arch: "arm64" }],
      ["linux", { platform: "win32", arch: "x64" }],
      ["linux", { platform: "linux", arch: "arm64" }],
      ["windows", { platform: "win32", arch: "arm64" }],
      ["windows", { platform: "linux", arch: "x64" }],
    ] as const)
      expect(aotPlatformProblem(target, here)).toContain("--no-aot");
  });

  test("neither a variant override nor a payload can select another AOT engine", async () => {
    const target = app({ aot: true });
    const options = { target, host: "missing.exe", log: () => {} };
    await expect(buildApp({ ...options, variant: "mini", aot: false })).rejects.toThrow("requires --aot");
    if (aotPlatformProblem(currentPlatform())) return;
    await expect(buildApp({ ...options, variant: "standard" })).rejects.toThrow("Mini AOT");
    await expect(buildApp({ ...options, payloadOnly: true })).rejects.toThrow("--payload-only");
    await expect(buildApp({ ...options, target: app({ aot: true, edition: "iot" }) })).rejects.toThrow("desktop");
  });

  test("an unsupported AOT build fails before a host is looked for", async () => {
    const root = app({ aot: true });
    const platform = currentPlatform() === "linux" ? "windows" : "linux";
    const error = await buildApp({ target: root, platform, log: () => {} }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ConfigError);
    const payloadOnly = await buildApp({ target: root, payloadOnly: true, log: () => {} }).catch((e: unknown) => e);
    expect(payloadOnly).toBeInstanceOf(ConfigError);
  });
});

describe("the host decides what an image is compiled against", () => {
  test("kernel code requires a matching workload, architecture and graph version", () => {
    const avx2 = host({ kernelF32Format: 1, kernelF32Avx2: 1 }).info;
    expect(kernel32Target("windows", avx2, "x64")).toBe("AVX2");
    expect(kernelFormat(undefined)).toBeUndefined();
    for (const version of [2, 3, 4, 5] as const) {
      const info = { ...avx2, kernel32Format: version };
      expect(kernelFormat(info)).toBe(version);
      expect(kernel32Target("windows", info, "x64")).toBe("AVX2");
    }
    expect(kernelFormat({ ...avx2, kernel32Format: 6 })).toBe(1);
    expect(kernel32Target("linux", avx2, "x64")).toBe("AVX2");
    expect(kernel32Target("linux", avx2, "arm64")).toBeUndefined();
    expect(kernel32Target("windows", avx2, "arm64")).toBeUndefined();
    expect(kernel32Target("macos", avx2, "arm64")).toBeUndefined();
    const neon = host({ kernel32Format: 5, kernelF32Neon: 1 }).info;
    expect(kernel32Target("macos", neon, "arm64")).toBe("NEON");
    expect(kernel32Target("macos", neon, "x64")).toBeUndefined();
    expect(kernel32Target("windows", neon, "x64")).toBeUndefined();
  });

  test("kernel compilation skips empty input, enforces the request limit and reports workload failures", () => {
    const missing = join(tmpdir(), `sk-missing-workload-${process.pid}.exe`);
    expect(compileKernels(missing, new Uint8Array())).toBeUndefined();
    expect(() => compileKernels(missing, new Uint8Array((4 << 20) + 1))).toThrow("4 MiB");
    expect(() => compileKernels(missing, Buffer.from("3q0\n"))).toThrow(
      /--sk-compile-kernels[\s\S]*Check the workload path or reinstall the workload/,
    );
  });

  test("kernel compilation reports the workload output and time limits and how to recover", () => {
    const plans = Buffer.from("3q0\n");
    const empty = Buffer.alloc(0);
    const reply = { pid: 123, status: 0, signal: null, stdout: empty, stderr: empty, output: [] };
    using spawn = spyOn(childProcess, "spawnSync");
    const failure = (code: string) => {
      const error = Object.assign(new Error(code), { code });
      spawn.mockReturnValueOnce({ ...reply, status: null, error });
      return () => compileKernels("sk-host", plans);
    };
    expect(failure("ENOBUFS")).toThrow(/32 MiB output limit.*Reduce the number of kernels.*diagnostics/);
    expect(failure("ETIMEDOUT")).toThrow(/timed out after 30 seconds.*Reduce the number of kernels.*workload/);
    spawn.mockReturnValueOnce(reply);
    expect(compileKernels("sk-host", plans)).toBeUndefined();
    const code = Buffer.from([1, 2, 3]);
    spawn.mockReturnValueOnce({ ...reply, stdout: code });
    expect(compileKernels("sk-host", plans)).toEqual(code);
  });

  test("a host without the AOT loader is refused, saying what to use instead", () => {
    expect(hostAot(host({}))).toEqual(aot);
    expect(() => hostAot(host({ variant: "standard", features: ["prod", "native-aot"] }))).toThrow("Mini");
    expect(() => hostAot(host({ features: ["native-aot"] }))).toThrow("Mini");
    expect(() => hostAot(host({ features: ["prod"], aot: null }))).toThrow(HostError);
    expect(() => hostAot(host({ features: ["prod"] }))).toThrow(HostError);
    expect(() => hostAot(host({ aot: { ...aot, transform: "opaque-host-v0" } }))).toThrow(HostError);
  });

  test("a compiler must agree with the host on every field", () => {
    expect(compilerMismatch(pinnedCompilerInfo(pin), aot)).toBeNull();
    const foreign = aot.target === "aarch64-macos" ? "x86_64-windows" : "aarch64-macos";
    expect(() => hostAot(host({ aot: { ...aot, ...pinnedCompilerInfo(pin, foreign) } }))).toThrow("target");
    for (const name of ["target", "frontend", "engine", "tableId", "compileOptions"] as const)
      expect(compilerMismatch({ ...pinnedCompilerInfo(pin), [name]: "stale" }, aot)).not.toBeNull();
  });

  test("the exact pair of host preludes is bound to its digest", () => {
    const preludeScripts = ["globalThis.first = 1;", "globalThis.second = 2;"] as const;
    const preludeSha256 = createHash("sha256").update(preludeScripts.join("\0")).digest("hex");
    expect(hostAot(host({ aot: { ...aot, preludeScripts, preludeSha256 } })).preludeScripts).toEqual(preludeScripts);
    expect(() => hostAot(host({ aot: { ...aot, preludeScripts, preludeSha256: "bad" } }))).toThrow("preludeSha256");
  });

  test("a named sk-aot wins and must exist; SK_AOT_COMPILER names one too", async () => {
    const missing = join(tmpdir(), `sk-aot-missing-${process.pid}.exe`);
    await expect(resolveAotCompiler(aot, missing, () => {})).rejects.toThrow(missing);
    const before = process.env.SK_AOT_COMPILER;
    process.env.SK_AOT_COMPILER = missing;
    try {
      await expect(resolveAotCompiler(aot, undefined, () => {})).rejects.toThrow(missing);
    } finally {
      if (before === undefined) delete process.env.SK_AOT_COMPILER;
      else process.env.SK_AOT_COMPILER = before;
    }
  });

  const built = repoSkAot(resolve(import.meta.dir, "../../.."));
  test.skipIf(!existsSync(built))("the checkout's sk-aot build reports the pinned toolchain", async () => {
    expect(await compilerInfo(built)).toEqual(pinnedCompilerInfo(pin));
  });

  test.skipIf(!existsSync(built))(
    "the checkout's sk-aot builds an app inside a package with the same kernel digest on disk and in its payload",
    async () => {
      const root = app({});
      writeFileSync(join(root, "package.json"), '{"name":"aot-test","type":"module"}\n');
      const kernels = Uint8Array.of(0xff, 0, 0x80, 3);
      const native = await buildNative({
        aot,
        container: currentPlatform() === "macos" ? "app.image.dylib" : null,
        compilerPath: built,
        source: Buffer.from("globalThis.answer = 6 * 7;\n"),
        kernels,
        work: join(root, "dist", ".sk", "aot"),
        removed: [],
        workload: "mini",
        progress: quietProgress,
        log: () => {},
      });
      expect(native.entry).toBe(1);
      expect(native.image.length).toBeGreaterThan(0);
      const input = native.writeManifest(null);
      const manifest = readFileSync(native.manifestPath, "utf8");
      expect(new TextDecoder().decode(input.data)).toBe(manifest);
      expect(JSON.parse(manifest)).toMatchObject({
        kernelF32Sha256: createHash("sha256").update(kernels).digest("hex"),
        imageSha256: createHash("sha256").update(native.image).digest("hex"),
      });
    },
    60_000,
  );

  test("the application manifest names everything the host checks", () => {
    const native: NativeImage = {
      image: new Uint8Array(10),
      entry: 1,
      identity: "00".repeat(16),
      imageSha256: "i".repeat(64),
      sourceBundleSha256: "s".repeat(64),
      nativeInputSha256: "n".repeat(64),
      irSha256: "r".repeat(64),
      diagnostics: "",
      uses: null,
    };
    const manifest = nativeManifest(pinnedCompilerInfo(pin), native, {
      image: "sk/app.image",
      preludeSha256: aot.preludeSha256,
    });
    expect(manifest).toMatchObject({
      schema: "skathi.native-aot",
      version: 1,
      stage: "native-image",
      kind: "application",
      ...pinnedCompilerInfo(pin),
      transform: TRANSFORM,
      imageBytes: 10,
      entry: 1,
      preludeSha256: aot.preludeSha256,
      sourceBundleSha256: native.sourceBundleSha256,
    });
  });
});

describe("the opaque-host transform", () => {
  test("a bundled app reads the observers and style API installed by its runtime", () => {
    const root = app(
      {},
      `
      Object.assign(globalThis, {
        ResizeObserver: class { value = "resize" },
        MutationObserver: class { value = "mutation" },
        IntersectionObserver: class { value = "intersection" },
        getComputedStyle: () => "style"
      });
      function local(ResizeObserver) { return new ResizeObserver().value; }
      globalThis.readObservers = () => [
        new ResizeObserver().value, new MutationObserver().value, new IntersectionObserver().value,
        getComputedStyle(), local(class { value = "local" })
      ];
    `,
    );
    const output = join(root, "app.prod.js");
    const result = Bun.spawnSync([process.execPath, PROD_TS, join(root, "src", "main.ts"), output]);
    expect(result.exitCode).toBe(0);
    const browser = { Object, readObservers: undefined as (() => string[]) | undefined };
    new Function("__SK_AOT_HOST__", opaqueHost(readFileSync(output, "utf8")))(browser);
    expect(browser.readObservers?.()).toEqual(["resize", "mutation", "intersection", "style", "local"]);
  });

  test("a top-level var named like a host global is renamed in the bundle", () => {
    const root = app({}, `var gc = ["own"]; globalThis.readOwn = () => gc;`);
    const output = join(root, "app.prod.js");
    const result = Bun.spawnSync([process.execPath, PROD_TS, join(root, "src", "main.ts"), output, "--no-minify"]);
    expect(result.exitCode).toBe(0);
    const browser = { Object, readOwn: undefined as (() => string[]) | undefined };
    new Function("__SK_AOT_HOST__", opaqueHost(readFileSync(output, "utf8")))(browser);
    expect(browser.readOwn?.()).toEqual(["own"]);
  });

  test("a var the bundle keeps under a host global's name shadows it", () => {
    const app = `var gc = "own", Loader; { var Bun = "block"; } globalThis.readOwn = () => [gc, Bun, Loader];`;
    const browser = { Object, gc: "host", readOwn: undefined as (() => unknown[]) | undefined };
    new Function("__SK_AOT_HOST__", nativeInput(app).code)(browser);
    expect(browser.readOwn?.()).toEqual(["own", "block", undefined]);
  });

  test("browser bundles resolve CommonJS from their embedding realm", async () => {
    const root = app(
      {},
      `
      import answer from "./answer.cjs";
      globalThis.answer = answer;
      globalThis.lookup = () => require("host-extension");
    `,
    );
    writeFileSync(join(root, "src", "answer.cjs"), "module.exports = 42;");
    const build = await Bun.build({
      entrypoints: [join(root, "src", "main.ts")],
      target: "browser",
      format: "iife",
      minify: true,
      external: ["host-extension"],
    });
    expect(build.success).toBe(true);
    const prelude = "globalThis.commonjs = [typeof require, typeof module, typeof exports];";
    const { code } = nativeInput(await build.outputs[0]!.text(), [prelude, ""]);
    const evaluate = new Function("__SK_AOT_HOST__", "require", "module", "exports", code);
    const browser: { Object: ObjectConstructor; commonjs?: string[]; answer?: number; lookup?: () => string } = {
      Object,
    };
    const ambientRequire = () => "outer module loader";
    evaluate(browser, ambientRequire, {}, {});
    expect(browser.commonjs).toEqual(["undefined", "undefined", "undefined"]);
    expect(browser.answer).toBe(42);
    expect(() => browser.lookup?.()).toThrow("Dynamic require");

    const provided = { ...browser, require: (name: string) => name, module: {}, exports: {} };
    evaluate(provided, ambientRequire, {}, {});
    expect(provided.commonjs).toEqual(["function", "object", "object"]);
    expect(provided.lookup?.()).toBe("host-extension");
  });

  test("each script sees the globals installed by the preceding one", () => {
    const preludes = ["globalThis.matchMedia = () => 21;", "globalThis.answer = matchMedia() * 2;"] as const;
    const app = "globalThis.result = globalThis.answer;";
    const { code, sections } = nativeInput(app, preludes);
    const runtime: Record<string, unknown> = {};
    new Function("__SK_AOT_HOST__", code)(runtime);
    expect(runtime.result).toBe(42);
    const input = Buffer.from(code);
    expect(
      sections.map((s) => input.toString("utf8", s.byteOffset, s.byteOffset + Buffer.byteLength(s.source))),
    ).toEqual([...preludes, app]);
    expect(nativeInput(app, undefined, true).code).toBe(opaqueHost(app));
  });
  test("prelude variables keep their own scope beside a module with top-level await", async () => {
    const { SourceTextModule, createContext } = await import("node:vm");
    const host: Record<string, unknown> = {};
    const preludes = ["var value = 1; globalThis.first = () => value;", "var value = 2;"] as const;
    const { code } = nativeInput(
      "var value = await Promise.resolve(40); globalThis.sum = globalThis.first() + value;",
      preludes,
    );
    const entry = new SourceTextModule(code, { context: createContext({ __SK_AOT_HOST__: host }) });
    await entry.link(() => {
      throw Error("unexpected import");
    });
    await entry.evaluate();
    expect(host.sum).toBe(41);
  });
  test("its host globals come from the pinned table", () => {
    expect(TABLE_ID).toBe(pin.table.id);
    const names = opaqueGlobals();
    expect(names).toContain("fetch");
    expect(names).toContain("document");
    expect([...names].sort()).toEqual(names);
  });
});

describe("worker and worklet images", () => {
  const key = "_vn/fs/0123abcd/w.js";
  const fake = (source: string): NativeImage => ({
    image: new Uint8Array(7),
    entry: 1,
    identity: "00".repeat(16),
    imageSha256: "i".repeat(64),
    sourceBundleSha256: createHash("sha256").update(source).digest("hex"),
    nativeInputSha256: "n".repeat(64),
    sourceLineOffset: nativeInput(source, undefined, false, key).sections[0]!.lineOffset,
    irSha256: "r".repeat(64),
    diagnostics: "",
    uses: null,
  });

  test("a module worker keeps module semantics inside the host scope its image is compiled from", async () => {
    const body = [
      "var hidden = 1;",
      "const offset = await Promise.resolve(40);",
      "self.onmessage = (e) => self.postMessage({ sum: e.data + offset, self: this, strict: (function () { return this; })() });",
      "await Promise.resolve();",
      'throw new Error("late");',
    ].join("\n");
    const posted: unknown[] = [];
    const errors: unknown[] = [];
    const host: Record<string, unknown> = {
      Object,
      Promise,
      Error,
      self: { postMessage: (m: unknown) => posted.push(m) },
      reportError: (e: unknown) => errors.push(e),
    };
    host.__SK_AOT_HOST__ = host;
    runInContext(nativeInput(moduleWorkerScript(body), undefined, false, key).code, createContext(host));
    await Bun.sleep(10);
    (host.self as { onmessage: (e: { data: number }) => void }).onmessage({ data: 2 });
    expect(posted).toEqual([{ sum: 42, self: undefined, strict: undefined }]);
    expect(errors.map((e) => (e as Error).message)).toEqual(["late"]);
    expect(host.hidden).toBeUndefined();
  });

  test("a handler a worker assigns as a bare global is the one its global holds", () => {
    const posted: unknown[] = [];
    const host: Record<string, unknown> = { Object, onmessage: null, onerror: null };
    host.self = host;
    host.postMessage = (m: unknown) => posted.push(m);
    host.__SK_AOT_HOST__ = host;
    const source = "onmessage = (e) => postMessage(e.data);\nself.onerror = () => 7;\nself.read = () => onerror();\n";
    runInContext(nativeInput(source, undefined, false, key).code, createContext(host));
    (host.onmessage as (e: { data: number }) => void)({ data: 42 });
    expect(posted).toEqual([42]);
    expect((host.read as () => number)()).toBe(7);
  });

  test("the manifest names each image's container and the bundle it was compiled from", () => {
    const source = moduleWorkerScript("self.onmessage = null;");
    const image = scriptContainerName("worker", key, "windows");
    const manifest = scriptsManifest(pinnedCompilerInfo(pin), [
      { kind: "worker", script: key, image, native: fake(source) },
    ]);
    expect(image).toBe("w.worker.image.dll");
    expect(scriptContainerName("worker", "_vn/fs/0123abcd/primes.worker.js", "windows")).toBe(
      "primes.worker.image.dll",
    );
    expect(scriptContainerName("worker", "_vn/fs/0123abcd/primes.worker.js", "macos")).toBe(
      "primes.worker.image.dylib",
    );
    expect(scriptContainerName("worklet", key, "macos")).toBe("w.worklet.image.dylib");
    expect(scriptContainerName("worker", key, "linux")).toBe("w.worker.image.so");
    expect(scriptContainerName("worklet", key, "linux")).toBe("w.worklet.image.so");
    expect(manifest).toEqual({
      schema: "skathi.native-aot.scripts",
      version: 1,
      ...pinnedCompilerInfo(pin),
      scripts: [
        {
          kind: "worker",
          script: key,
          image,
          imageSha256: "i".repeat(64),
          imageBytes: 7,
          entry: 1,
          identity: "00".repeat(16),
          transform: SCRIPT_TRANSFORM,
          sourceBundleSha256: createHash("sha256").update(source).digest("hex"),
          nativeInputSha256: "n".repeat(64),
          sourceLineOffset: fake(source).sourceLineOffset,
          irSha256: "r".repeat(64),
        },
      ],
    });
    expect(() => scriptContainerName("worklet", "src/w.js", "macos")).toThrow();
  });

  test("a feature the workload leaves out is placed in the script, not the app", () => {
    const source = "const { Module } = globalThis.WebAssembly;\n";
    const native = fake(source);
    const at = nativeInput(source, undefined, false, key).code.indexOf("WebAssembly;");
    native.uses = {
      entryModules: [1],
      unseen: [],
      statistics: {},
      features: [
        { feature: "WebAssembly", id: 4, kind: "FoundByName", builtin: "WebAssembly", module: 0, position: at },
      ],
    };
    const problem = removedFeatureProblem(native, source, ["WebAssembly"], "mini", undefined, {
      file: key,
      label: "the worker src/w.ts",
    });
    expect(problem).toContain(`${key} 1:${source.indexOf("WebAssembly;") + 1}`);
    expect(problem).toContain("src/w.ts");
  });

  const built = repoSkAot(resolve(import.meta.dir, "../../.."));
  test.skipIf(!existsSync(built))(
    "the checkout's sk-aot compiles a module worker's bundle into an image of its own",
    async () => {
      const work = mkdtempSync(join(tmpdir(), "sk-aot-script-"));
      dirs.push(work);
      const source = moduleWorkerScript(
        "const n = await Promise.resolve(6);\nself.onmessage = () => self.postMessage(n * 7);",
      );
      const native = await compileNative({
        compiler: built,
        source,
        work,
        script: { file: key, label: "the worker w.ts" },
      });
      expect(native.entry).toBe(1);
      expect(native.image.length).toBeGreaterThan(0);
      expect(native.sourceBundleSha256).toBe(createHash("sha256").update(source).digest("hex"));
      expect(native.sourceLineOffset).toBe(nativeInput(source, undefined, false, key).sections[0]!.lineOffset);
    },
    60_000,
  );

  test.skipIf(!existsSync(built))(
    "a worker's image for a workload without the interpreter reaches it from nothing in its input",
    async () => {
      const work = mkdtempSync(join(tmpdir(), "sk-aot-script-"));
      dirs.push(work);
      const native = await compileNative({
        compiler: built,
        source: "self.onmessage = () => self.postMessage(42);\n",
        work,
        script: { file: key, label: "the worker w.ts" },
        closed: true,
      });
      const uses = native.uses!;
      const reached = [...uses.features.filter((use) => use.feature === "Interpreter"), ...uses.unseen];
      expect(reached.filter((use) => use.module === 0)).toEqual([]);
    },
    60_000,
  );
});

describe("sk check gates an AOT build", () => {
  test("errors refuse the build and print the report", async () => {
    const error = await aotCheck(RULES, undefined, quietProgress, false).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ConfigError);
    const message = (error as Error).message;
    expect(message).toMatch(/SK\d{4}/);
  }, 60_000);

  test("dynamic source compilation and WebAssembly cannot run in Mini", async () => {
    const target = app({}, 'eval("1"); new Function("return 2"); WebAssembly.compile(new Uint8Array());');
    const error = await aotCheck(target, undefined, quietProgress, false).catch((e: unknown) => String(e));
    for (const code of ["SK2001", "SK2002", "SK2009"]) expect(error).toContain(`error[${code}]`);
  }, 60000);

  test("Mini rejects dynamic code at the original call sites in the app and dependencies", async () => {
    const root = app(
      {},
      `import { run } from "codegen";
const key = "eval" as const;
const evaluate = globalThis[key];
const build = Reflect.get(window, "Function");
const Async = Object.getPrototypeOf(async () => {}).constructor;
evaluate("1");
build("return 2");
new Async("return 3");
setTimeout("tick()", 10);
document.location.reload();
const bound = eval.bind(null, "4");
bound();
run();`,
    );
    const pkg = join(root, "node_modules", "codegen");
    mkdirSync(pkg, { recursive: true });
    writeFileSync(join(pkg, "package.json"), JSON.stringify({ name: "codegen", version: "1.2.3", main: "index.js" }));
    writeFileSync(
      join(pkg, "index.js"),
      `export function run() {
  const { eval: execute } = globalThis;
  Reflect.apply(execute, null, ["4"]);
  new WebAssembly.Memory({ initial: 1 });
  Function.call(null, "return 5");
}`,
    );
    const error = await aotCheck(root, undefined, quietProgress, false).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ConfigError);
    const message = (error as Error).message;
    const errors = [...message.matchAll(/^error\[(SK\d{4})\]: .*\n +--> (\S+)/gm)];
    expect(errors.map((match) => match.slice(1))).toEqual([
      ["SK2001", "node_modules/codegen/index.js:3:3"],
      ["SK2009", "node_modules/codegen/index.js:4:7"],
      ["SK2002", "node_modules/codegen/index.js:5:3"],
      ["SK2001", "src/main.ts:6:1"],
      ["SK2002", "src/main.ts:7:1"],
      ["SK2002", "src/main.ts:8:1"],
      ["SK2003", "src/main.ts:9:12"],
      ["SK2010", "src/main.ts:10:1"],
      ["SK2001", "src/main.ts:12:1"],
    ]);
    expect(message).toContain("9 errors");
    expect(message).toContain("JSON.parse");
    expect(message).toContain("codegen@1.2.3");
  }, 60_000);

  test("Mini accepts value inspection, shadowed names, and bundled resumable code", async () => {
    const root = app(
      {},
      `import { values } from "stream-values";
const read = eval;
const factory = (async function* () {}).constructor;
const value = 42;
console.log(typeof eval, eval.name, read(value), read(null), factory.name, Promise.resolve.call(eval, 1));
if (false) new Function("return 1")();
if (ENABLE_RELOAD) location.reload();
function local(Function: (s: string) => string, key: string) {
  return [Function("local"), globalThis[key]("input")];
}
async function consume() {
  try { for await (const value of values()) console.log(await value); }
  catch (e) { console.log(e); }
  finally { setTimeout(() => console.log("done"), 0); }
}
console.log(local, consume());`,
    );
    const pkg = join(root, "node_modules", "stream-values");
    mkdirSync(pkg, { recursive: true });
    writeFileSync(join(pkg, "package.json"), JSON.stringify({ name: "stream-values", version: "1.0.0" }));
    writeFileSync(
      join(pkg, "index.js"),
      `export async function* values() {
  yield* [1, 2][Symbol.iterator]();
  yield await Promise.resolve(3);
  throw new Error("end");
}`,
    );
    const report = await aotCheck(root, undefined, quietProgress, false, undefined, undefined, [
      "--define=ENABLE_RELOAD=false",
    ]);
    expect(report.summary.errors).toBe(0);
  }, 60_000);

  test("a clean app passes, its warnings printed", async () => {
    const warned: string[] = [];
    const progress = { ...quietProgress, warn: (text: string) => warned.push(text) };
    const report = await aotCheck(app({}), undefined, progress, false);
    expect(report.summary.errors).toBe(0);
    expect(warned).toHaveLength(report.summary.warnings);
  }, 60_000);

  test("unbundled workers and worklets stop every AOT build", async () => {
    const main = 'new Worker("/worker.js");\nnew AudioContext().audioWorklet.addModule("/processor.js");\n';
    const root = app({}, main);
    const error = await aotCheck(root, undefined, quietProgress, false).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ConfigError);
    const message = (error as Error).message;
    expect(message.match(/error\[SK2011\]/g)).toHaveLength(2);
    expect(message).toContain("Mini AOT requires a bundled script image");
    expect(message).toContain("2 errors, 0 warnings");

    const allowed = app({ check: { allow: { SK2011: ["src/**"] } } }, main);
    await expect(aotCheck(allowed, undefined, quietProgress, false)).rejects.toThrow("2 errors, 0 warnings");
  }, 60_000);
});

test("the CLI package carries the pin and the transform's table", () => {
  const pkg = JSON.parse(readFileSync(resolve(import.meta.dir, "../package.json"), "utf8")) as { files: string[] };
  expect(pkg.files).toContain("aot");
});

describe("images for reduced workloads", () => {
  const source = "const o = {}; for (const k in o) o[k](); const { Module } = globalThis.WebAssembly;\n";
  const at = (text: string) => nativeInput(source).code.indexOf(text);
  const use = (kind: string, builtin: string, position: number): FeatureUse => ({
    feature: "WebAssembly",
    id: 4,
    kind,
    builtin,
    module: 0,
    position,
  });
  const image = (features: FeatureUse[]): NativeImage => ({
    image: new Uint8Array(1),
    entry: 1,
    identity: "00".repeat(16),
    imageSha256: "",
    sourceBundleSha256: "",
    nativeInputSha256: "",
    irSha256: "",
    diagnostics: "",
    uses: { entryModules: [1], features, unseen: [], statistics: {} } satisfies Uses,
  });
  const dynamicCall = [use("Unnamed", "WebAssembly", at("o[k]")), use("FoundByName", "WebAssembly.Module", at("o[k]"))];

  test("what a dynamic call might reach does not refuse the image", () => {
    expect(removedFeatureProblem(image(dynamicCall), source, ["WebAssembly"], "mini")).toBeNull();
  });

  test("a read of WebAssembly refuses it and names the place", () => {
    const problem = removedFeatureProblem(
      image([...dynamicCall, use("FoundByName", "WebAssembly", at("WebAssembly;"))]),
      source,
      ["WebAssembly"],
      "mini",
    );
    expect(problem).toContain("app.prod.js 1:" + (source.indexOf("WebAssembly;") + 1));
  });

  test("an sk-aot that records nothing refuses it", () => {
    expect(removedFeatureProblem({ ...image([]), uses: null }, source, ["WebAssembly"], "mini")).not.toBeNull();
  });

  test("a use in the host's window prelude points at its own source", () => {
    const preludes = ["/* 中文 */", "'🦀Я'; WebAssembly.Module"] as const;
    const atWindow = nativeInput(source, preludes).sections[1]!.byteOffset + Buffer.byteLength("'🦀Я'; ");
    expect(
      removedFeatureProblem(image([use("Named", "WebAssembly", atWindow)]), source, ["WebAssembly"], "mini", preludes),
    ).toContain("at sk://window.js 1:8");
  });

  test("a host without the interpreter refuses unseen code even without a named feature use", () => {
    const removed = removedFeatures(["native-aot", "no-interpreter"]);
    expect(removed).toEqual(["Interpreter"]);
    for (const cause of ["EvaluatesText", "LoadsModuleByName"]) {
      const native = image([]);
      native.uses!.unseen.push({ cause, builtin: null, module: 0, position: at("o[k]") });
      expect(removedFeatureProblem(native, source, removed, "strict-aot")).toContain(
        cause + " (code outside the image) at app.prod.js 1:",
      );
      expect(removedFeatureProblem(native, source, ["WebAssembly"], "mini")).toBeNull();
    }
  });

  test("a possible interpreter entry refuses only a workload without it", () => {
    const native = image([{ ...use("Unnamed", "Function", at("o[k]")), feature: "Interpreter", id: 1 }]);
    expect(removedFeatureProblem(native, source, ["Interpreter"], "strict-aot")).toContain("Function at app.prod.js");
    expect(removedFeatureProblem(image([]), source, ["Interpreter"], "strict-aot")).toBeNull();
  });
});
