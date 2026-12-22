import { createLoader } from "../../runtime/test/loader-harness";
import * as nativeNs from "../../runtime/src/native-modules";
import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { runCheck } from "../check/index";
import { buildApp } from "../cli/build-app";
import { devHost } from "../cli/dev";
import {
  CLI_VERSION,
  crossHostInfo,
  HostError,
  hostCargoArgs,
  type HostInfo,
  REPO_ROOT,
  repoEditionExe,
} from "../cli/host";
import { currentPlatform, type Platform } from "../cli/platform";

const CLI = resolve(import.meta.dir, "..");
const root = mkdtempSync(join(tmpdir(), "sk-edition-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));
let n = 0;

function app(config: Record<string, unknown>, main: string): string {
  const dir = join(root, `app-${n++}`);
  mkdirSync(join(dir, "src"), { recursive: true });
  writeFileSync(join(dir, "sk.config.json"), JSON.stringify({ name: "edition", version: "1.0.0", ...config }));
  writeFileSync(join(dir, "src", "main.ts"), main);
  return dir;
}

const GPIO = `import { pin } from "skathi:gpio";\n(globalThis as Record<string, unknown>).__pin = pin;\n`;

function prod(dir: string, ...args: string[]) {
  const out = join(dir, "dist", "app.prod.js");
  const r = Bun.spawnSync([process.execPath, "prod.ts", join(dir, "src", "main.ts"), out, ...args], { cwd: CLI });
  return { out, status: r.exitCode, text: r.stdout.toString() + r.stderr.toString() };
}

const warnsAbout = (text: string, spec: string) =>
  text.split(/\r?\n/).some((line) => line.includes("advisory:") && line.includes(spec));

describe("skathi: modules a host serves", () => {
  test("a module the host lists is bundled as the host's and runs from it", () => {
    const dir = app({ edition: "iot" }, GPIO);
    const r = prod(dir, "--std-modules=runtime,fs,gpio");
    expect(r.status, r.text).toBe(0);
    expect(warnsAbout(r.text, "skathi:gpio")).toBe(false);
    const globals: Record<string, unknown> = {};
    const served = (name: string) => (name === "gpio" ? { pin: 7 } : undefined);
    new Function("globalThis", "__sk_std_module", readFileSync(r.out, "utf8"))(globals, served);
    expect(globals.__pin).toBe(7);
  });

  test("a module the host does not list is a warning, not an error, and loads as a stand-in", () => {
    const dir = app({ edition: "iot" }, GPIO);
    const r = prod(dir, "--std-modules=runtime,fs");
    expect(r.status, r.text).toBe(0);
    expect(warnsAbout(r.text, "skathi:gpio")).toBe(true);
    const globals: Record<string, unknown> = {};
    new Function("globalThis", readFileSync(r.out, "utf8"))(globals);
    expect(typeof globals.__pin).toBe("function");
    expect(() => (globals.__pin as () => unknown)()).toThrow();
  });

  test("Skathi's own module that an iot host leaves out is a warning; a desktop app is not warned", () => {
    const GPU = `import * as gpu from "skathi:gpu";\n(globalThis as Record<string, unknown>).__gpu = gpu;\n`;
    const iot = prod(app({ edition: "iot" }, GPU), "--std-modules=runtime,fs");
    expect(iot.status, iot.text).toBe(0);
    expect(warnsAbout(iot.text, "skathi:gpu")).toBe(true);
    const desktop = prod(app({}, GPU), "--std-modules=runtime,fs");
    expect(desktop.status, desktop.text).toBe(0);
    expect(warnsAbout(desktop.text, "skathi:gpu")).toBe(false);
  });

  test("a desktop app keeps refusing a name neither Skathi nor its host has", () => {
    const listed = prod(app({}, GPIO), "--std-modules=runtime,gpio");
    expect(listed.status, listed.text).toBe(0);
    expect(prod(app({}, GPIO), "--std-modules=runtime").status).not.toBe(0);
    expect(prod(app({}, GPIO)).status).not.toBe(0);
  });

  test("through Vite: a listed name matches whole, and a missing module warns once by name and edition", () => {
    const SENSOR = `import { read } from "skathi:sensor/temp";\n(globalThis as Record<string, unknown>).__read = read;\n`;
    const desktop = app({}, SENSOR);
    writeFileSync(join(desktop, "vite.config.mjs"), "export default {};");
    expect(prod(desktop, "--std-modules=runtime,sensor").status).not.toBe(0);
    expect(prod(desktop, "--std-modules=runtime,sensor/temp").status).toBe(0);

    const dir = app({ edition: "iot" }, `${GPIO}import "skathi:gpio";\n${SENSOR}`);
    writeFileSync(join(dir, "vite.config.mjs"), "export default {};");
    const r = prod(dir);
    expect(r.status, r.text).toBe(0);
    const warned: string[] = [];
    const console = { warn: (line: string) => warned.push(line), log() {}, error() {} };
    const globals: Record<string, unknown> = {};
    const served = (name: string) => (name === "sensor/temp" ? { read: () => 21 } : undefined);
    new Function("globalThis", "console", "__sk_std_module", readFileSync(r.out, "utf8"))(globals, console, served);
    expect((globals.__read as () => number)()).toBe(21);
    expect(() => (globals.__pin as () => unknown)()).toThrow();
    expect(warned.filter((line) => line.includes("skathi:gpio") && line.includes("iot"))).toHaveLength(1);
    expect(warned.some((line) => line.includes("sensor"))).toBe(false);
  }, 120_000);

  test("sk check, as sk build --aot runs it, bundles a module the host serves", async () => {
    const dir = app({}, GPIO);
    const failed = async (stdModules?: string[]) =>
      (await runCheck({ target: dir, toolVersion: "test", stdModules })).diagnostics.some((d) => d.code === "SK0004");
    expect(await failed(["runtime", "gpio"])).toBe(false);
    expect(await failed()).toBe(true);
  }, 60_000);

  test("a desktop app's built-in module is bundled from Skathi whatever the host lists", () => {
    const FS = `import { Path } from "skathi:fs";\n(globalThis as Record<string, unknown>).__path = Path;\n`;
    const dir = app({}, FS);
    const plain = prod(dir);
    expect(plain.status, plain.text).toBe(0);
    const bundle = readFileSync(plain.out, "utf8");
    for (const list of ["--std-modules=runtime,fs", "--std-modules=runtime"]) {
      const r = prod(dir, list);
      expect(r.status, r.text).toBe(0);
      expect(warnsAbout(r.text, "skathi:fs")).toBe(false);
      expect(readFileSync(r.out, "utf8")).toBe(bundle);
    }
  });
});

describe("skathi: modules in sk dev", () => {
  async function devRun(edition: string) {
    const dir = app({ edition }, GPIO);
    const dist = join(dir, "dev");
    const r = Bun.spawnSync([process.execPath, "build.ts", join(dir, "src", "main.ts"), dist], { cwd: CLI });
    expect(r.exitCode, r.stdout.toString() + r.stderr.toString()).toBe(0);
    const world = createLoader({ runtime: { runtime: { edition } } }, nativeNs);
    const main = readdirSync(join(dist, "modules")).find((name) => name.endsWith("main.ts.js"))!;
    new Function("__SK__", readFileSync(join(dist, "modules", main), "utf8"))(world.SK);
    const entry = (JSON.parse(readFileSync(join(dist, "manifest.json"), "utf8")) as { entry: string }).entry;
    return { world, boot: () => world.SK.boot(entry) };
  }

  test("a module an iot host lacks loads as a stand-in, with one warning", async () => {
    const { world, boot } = await devRun("iot");
    await boot();
    const pin = (world.sandbox as Record<string, unknown>).__pin;
    expect(typeof pin).toBe("function");
    expect(() => (pin as () => unknown)()).toThrow();
    expect(world.logs.filter((line) => line.includes("skathi:gpio"))).toHaveLength(1);
  });

  test("a desktop app still stops on a module neither Skathi nor its host has", async () => {
    const { boot } = await devRun("desktop");
    await expect(boot()).rejects.toThrow();
  });
});

describe.skipIf(!REPO_ROOT)("the dev host in a checkout", () => {
  test("another edition's host is its own cargo package, and a missing one is an error, not a download", async () => {
    const saved = process.env.CARGO_TARGET_DIR;
    try {
      process.env.CARGO_TARGET_DIR = join(root, "empty-target");
      const iot = repoEditionExe("iot", "debug")!;
      const desktop = repoEditionExe("desktop", "debug")!;
      expect(dirname(iot)).toBe(dirname(desktop));
      expect(iot).not.toBe(desktop);
      await expect(devHost({ edition: "iot", log: () => {} })).rejects.toThrow(HostError);
    } finally {
      if (saved === undefined) delete process.env.CARGO_TARGET_DIR;
      else process.env.CARGO_TARGET_DIR = saved;
    }
  });

  test("a prod host of another edition is built from its package with the desktop variant's features", () => {
    const desktop = hostCargoArgs("standard");
    expect(hostCargoArgs("standard", [], "iot")).toEqual(desktop.map((a) => (a === "sk-app" ? "sk-iot-host" : a)));
  });

  test("a desktop host without devtools leaves the default features out, which have the debugger", () => {
    const features = (variant: "standard" | "no-devtools", edition?: "iot") => {
      const args = hostCargoArgs(variant, ["native-aot"], edition);
      return [
        args.includes("--no-default-features"),
        args[args.indexOf("--features") + 1]!.split(",").includes("full"),
      ];
    };
    expect(features("standard")).toEqual([false, false]);
    expect(features("no-devtools")).toEqual([true, true]);
    expect(features("no-devtools", "iot")).toEqual([false, false]);
  });
});

describe("the dev host named with --exe", () => {
  // A host this OS can run that answers --sk-host-info: a script on POSIX, a compiled one on Windows.
  function answeringHost(info: HostInfo): string {
    const dir = join(root, `dev-host-${n++}`);
    mkdirSync(dir, { recursive: true });
    const line = JSON.stringify(info);
    if (process.platform !== "win32") {
      const exe = join(dir, "sk-app");
      writeFileSync(exe, `#!/bin/sh\necho '${line}'\n`, { mode: 0o755 });
      return exe;
    }
    const script = join(dir, "host.ts");
    writeFileSync(script, `console.log(${JSON.stringify(line)});\n`);
    const exe = join(dir, "sk-app.exe");
    const r = Bun.spawnSync([process.execPath, "build", "--compile", script, "--outfile", exe]);
    if (r.exitCode !== 0) throw new Error(r.stderr.toString());
    return exe;
  }

  test("a host of another edition is refused, and so is one that cannot say its edition", async () => {
    const desktop = answeringHost({
      mode: "dev",
      skathi: CLI_VERSION,
      crate: "test",
      variant: "dev",
      devtools: true,
      features: [],
      jscPin: "test",
      payloadFormat: 1,
      profile: "debug",
    });
    const log = () => {};
    expect(await devHost({ exe: desktop, edition: "desktop", log })).toBe(desktop);
    await expect(devHost({ exe: desktop, edition: "iot", log })).rejects.toThrow(HostError);
    const silent = join(root, "silent-host");
    writeFileSync(silent, "not a program");
    await expect(devHost({ exe: silent, edition: "iot", log })).rejects.toThrow(HostError);
    expect(await devHost({ exe: silent, edition: "desktop", log })).toBe(silent);
  }, 60_000);
});

// A workload for another OS is never run: what it is comes from the host.json beside it.
describe("sk build picks the host by the app's edition", () => {
  const foreign: Platform = currentPlatform() === "linux" ? "macos" : "linux";

  function foreignHost(edition: string | null, stdModules: string[]): string {
    const dir = join(root, `host-${n++}`);
    mkdirSync(dir, { recursive: true });
    const exe = join(dir, "sk-app");
    const bytes = new Uint8Array(4096);
    if (foreign === "linux") {
      bytes.set([0x7f, 0x45, 0x4c, 0x46, 2, 1, 1]);
      bytes[18] = 0xb7;
    } else {
      const dv = new DataView(bytes.buffer);
      dv.setUint32(0, 0xfeedfacf, true);
      dv.setUint32(4, 0x0100000c, true);
    }
    writeFileSync(exe, bytes);
    const { info } = crossHostInfo(exe, "standard", foreign);
    writeFileSync(join(dir, "host.json"), JSON.stringify({ ...info, ...(edition && { edition }), stdModules }));
    return exe;
  }

  const build = (dir: string, host: string, lines: string[] = []) =>
    buildApp({
      target: dir,
      out: join(dir, "dist"),
      host,
      platform: foreign,
      log: (line) => lines.push(line),
    });

  test("an iot app builds into an iot host and is warned of a module that host lacks", async () => {
    const lines: string[] = [];
    await build(app({ edition: "iot" }, GPIO), foreignHost("iot", ["runtime", "gpio"]), lines);
    expect(lines.some((l) => l.startsWith("warning") && l.includes("skathi:gpio"))).toBe(false);
    const missing: string[] = [];
    await build(app({ edition: "iot" }, GPIO), foreignHost("iot", ["runtime"]), missing);
    expect(missing.some((l) => l.startsWith("warning") && l.includes("skathi:gpio"))).toBe(true);
  });

  test("an app and a host of different editions do not build", async () => {
    await expect(build(app({ edition: "iot" }, ""), foreignHost(null, ["runtime"]))).rejects.toThrow(HostError);
    await expect(build(app({}, ""), foreignHost("iot", ["runtime"]))).rejects.toThrow(HostError);
  });
});
