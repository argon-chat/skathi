// `sk dev [appDir]`: the dev loop for one app, as one command: `bun build.ts <entry>
// <appRoot>/dist/.sk-dev --watch` (HMR producer) plus a dev host (`SK_DIST=… SK_APP_ROOT=… <host>`).
//
// The dev host, first hit wins: `--exe` or SK_DEV_HOST; in a checkout, its debug sk-app (`cargo build
// -p sk-app`); the cached dev host of this version; a download of it from the release (host-fetch.ts).
// An app of another edition gets that edition's host at each step; in a checkout, only the debug build of
// its cargo package (host.ts `EDITION_PACKAGES`).
// An `--exe` built with the skathi crate also writes src/native-modules.d.ts first (types.ts). On macOS
// the host runs from a dev `.app` (dev-bundle.ts), whose Info.plist carries the app's usage descriptions.
//
// An app with shaders/*.slang has them compiled into <dist>/effects, which the host reads through
// SK_EFFECTS_DIR, and recompiled on every change, the first shader of an app that had none too. A
// good rebuild reaches the running app as a message beside the HMR changes.json and replaces its
// effects in place; a host that predates that (its --sk-host-info has no `devReload: ["effects"]`)
// is restarted. A failed rebuild prints the diagnostics and keeps the last good build running.

import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { compileAppEffects, EffectsError, formatProblems, hasAppEffects, writeEffectFiles } from "../effects/compile";
import { cachedCompiler, resolveCompiler } from "../effects/redslangc";
import { requireAppDependencies } from "./app-deps";
import { DESKTOP, type Edition, loadAppConfig, requireBuildableEdition, type AppConfig } from "./config";
import { devBundle } from "./dev-bundle";
import { devEffectsWatch, type EffectsWatch } from "./effects";
import {
  cachedHost,
  checkHost,
  DEV_HOST,
  HostError,
  hostEdition,
  hostInfo,
  type HostInfo,
  inspectorContainerPath,
  PKG_DIR,
  REPO_ROOT,
  CLI_VERSION,
  repoDevBuildCommand,
  repoEditionExe,
} from "./host";
import { fetchHost, type OnBytes } from "./host-fetch";
import { currentPlatform } from "./platform";
import { protocolMismatch } from "./protocol";
import { colorEnabled, paint, progressFor } from "./term";
import { writeNativeTypes } from "./types";

export async function devHost(
  options: {
    exe?: string | undefined;
    edition?: Edition | undefined;
    log?: (line: string) => void;
    onBytes?: OnBytes;
  } = {},
): Promise<string> {
  const log = options.log ?? console.log;
  const edition = options.edition ?? DESKTOP;
  const named = options.exe ?? process.env.SK_DEV_HOST;
  if (named) {
    if (!existsSync(named)) throw new HostError(`no dev workload at ${named}`);
    let info: HostInfo | null = null;
    let stale: string | null = null;
    let failure = "";
    try {
      info = hostInfo(named);
      stale = protocolMismatch(named, info);
    } catch (e) {
      failure = e instanceof Error ? e.message : String(e);
    }
    if (!info && edition !== DESKTOP) {
      throw new HostError(
        `could not ask ${named} for its edition, and this app is built for ${edition}: ${failure}\n` +
          `pass a ${edition} dev workload of this Skathi version that answers --sk-host-info`,
      );
    }
    if (info && hostEdition(info) !== edition) {
      throw new HostError(
        `${named} is a ${hostEdition(info)} host and the app is built for the ${edition} edition — ` +
          `pass a ${edition} dev workload, or set "edition": "${hostEdition(info)}" in sk.config.json`,
      );
    }
    if (stale) log(`warning: ${stale}; the app will stop at startup if it calls what the host lacks`);
    return named;
  }
  const debug = repoEditionExe(edition, "debug");
  if (debug) {
    if (existsSync(debug)) {
      const stale = protocolMismatch(debug, hostInfo(debug));
      if (stale) throw new HostError(`${stale}: \`${repoDevBuildCommand(edition)}\``);
      return debug;
    }
    if (edition !== DESKTOP) {
      throw new HostError(
        `no ${edition} dev workload in this checkout: build it with \`${repoDevBuildCommand(edition)}\``,
      );
    }
  }
  const cached = cachedHost(CLI_VERSION, DEV_HOST, currentPlatform(), edition);
  const usable = () => {
    try {
      return existsSync(cached) && !checkHost(cached, hostInfo(cached), DEV_HOST, false, edition);
    } catch {
      return false;
    }
  };
  if (!usable()) {
    if (process.env.SK_HOST_OFFLINE === "1") {
      throw new HostError(
        `no dev workload: ${cached} is missing or unusable and SK_HOST_OFFLINE=1 forbids a download — ` +
          "pass --exe <dev workload>" +
          (REPO_ROOT ? `, or build one with \`${repoDevBuildCommand(edition)}\`` : ""),
      );
    }
    await fetchHost({ variant: DEV_HOST, edition, log, onBytes: options.onBytes });
  }
  return cached;
}

/** The host inside a dev `.app`, so TCC finds the app's usage descriptions; the bare host when that cannot be written. */
function macDevApp(config: AppConfig, exe: string): string {
  let inspector: string | null = null;
  try {
    inspector = inspectorContainerPath({ exe, info: hostInfo(exe) });
  } catch {}
  try {
    return devBundle({
      config,
      host: exe,
      frameworks: inspector ? [inspector] : [],
      codesign: Bun.which("codesign"),
      log: (line) => console.error(line),
    }).exe;
  } catch (e) {
    console.error(`no dev app bundle (${(e as Error).message}): the camera and microphone stay unavailable in sk dev`);
    return exe;
  }
}

function reloadsEffects(exe: string): boolean {
  try {
    return hostInfo(exe).devReload?.includes("effects") ?? false;
  } catch {
    return false;
  }
}

export async function dev(
  target: string,
  options: { exe?: string | undefined; shaderCompiler?: string | undefined; color?: boolean | undefined } = {},
): Promise<number> {
  const config = loadAppConfig(target);
  requireBuildableEdition(config.edition);
  requireAppDependencies(config.appRoot, dirname(config.entry), "dev");
  const c = paint(colorEnabled(process.stdout, options.color));
  const progress = progressFor(process.stderr, colorEnabled(process.stderr, options.color));
  progress.step("dev workload");
  const exe = await devHost({
    ...options,
    edition: config.edition,
    log: (line) => progress.detail(line),
    onBytes: (done, total) => progress.bytes(done, total),
  }).catch((e: unknown) => {
    progress.fail();
    throw e;
  });
  const dist = join(config.appRoot, "dist", ".sk-dev");
  mkdirSync(dist, { recursive: true });

  const effectsDir = join(dist, "effects");
  const overridden = !!process.env.SK_EFFECTS_DIR;
  let compiler: string | null = null;
  if (hasAppEffects(config.appRoot) && !overridden) {
    progress.step("effects");
    try {
      compiler = (
        await resolveCompiler({
          named: options.shaderCompiler,
          log: (line) => progress.info(line),
          onBytes: (done, total) => progress.bytes(done, total),
        })
      ).path;
      const effects = await compileAppEffects(config.appRoot, compiler);
      writeEffectFiles(effectsDir, effects.files);
      progress.detail(effects.compiled.map((e) => e.effect.name).join(", "));
    } catch (e) {
      progress.fail();
      const text = e instanceof EffectsError ? formatProblems(e.problems) : e instanceof Error ? e.message : String(e);
      console.error(`${c.red("effects")}: ${text}`);
      if (existsSync(join(effectsDir, "effects.json"))) console.error(c.dim("the app starts with the last good build"));
    }
  }
  // The dev host compiles WebGPU's WGSL with the DXC redslangc brought; a built app does not get it.
  const beside = (exe: string) => {
    const dll = join(dirname(exe), "dxcompiler.dll");
    return existsSync(dll) ? dll : null;
  };
  const findDxc = () =>
    currentPlatform() === "windows" ? (compiler && beside(compiler)) || beside(cachedCompiler()) : null;
  let dxcompiler = findDxc();
  if (currentPlatform() === "windows" && !dxcompiler && config.windows.shaderModel) {
    progress.step("shader compiler");
    try {
      compiler ??= (
        await resolveCompiler({
          named: options.shaderCompiler,
          log: (line) => progress.info(line),
          onBytes: (done, total) => progress.bytes(done, total),
        })
      ).path;
      dxcompiler = beside(compiler);
    } catch (e) {
      progress.fail();
      console.error(`${c.red("shader compiler")}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  if (options.exe) {
    progress.step("native modules");
    try {
      const types = writeNativeTypes(exe, dirname(config.entry));
      if (types.status === "written") progress.detail(`wrote ${types.path}`);
    } catch (e) {
      progress.fail();
      console.error(`${c.red("native modules")}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  progress.end();

  const watcher = spawn(process.execPath, [join(PKG_DIR, "build.ts"), config.entry, dist, "--watch"], {
    cwd: PKG_DIR,
    stdio: "inherit",
    env: { ...process.env, SK_OWNER_PID: String(process.pid) },
  });
  const deadline = Date.now() + 120_000;
  while (!existsSync(join(dist, "manifest.json"))) {
    if (watcher.exitCode !== null) throw new Error(`bun build.ts exited with ${watcher.exitCode}`);
    if (Date.now() > deadline) throw new Error("bun build.ts produced no manifest within 2 minutes");
    await Bun.sleep(100);
  }
  const run = process.platform === "darwin" ? macDevApp(config, exe) : exe;
  console.log(`${c.green("▶")} ${c.bold(config.name)} ${c.dim(`dist ${dist}, workload ${exe}`)}`);
  let dxcArrived = false;
  const start = (): ChildProcess => {
    dxcArrived = false;
    dxcompiler ??= findDxc();
    return spawn(run, [], {
      stdio: "inherit",
      // SK_OWNER_PID: the host dies with this process however it ends (crates/sk-app/src/owner.rs).
      env: {
        ...process.env,
        SK_DIST: dist,
        SK_APP_ROOT: config.appRoot,
        SK_OWNER_PID: String(process.pid),
        ...(dxcompiler ? { SK_DXCOMPILER: dxcompiler } : {}),
        ...(!overridden && existsSync(join(effectsDir, "effects.json")) ? { SK_EFFECTS_DIR: effectsDir } : {}),
      },
    });
  };
  let host = start();
  let restarting = false;
  let effectsWatch: EffectsWatch | null = null;
  if (!overridden) {
    const shaderCompiler = async (): Promise<string> => {
      compiler ??= (await resolveCompiler({ named: options.shaderCompiler, log: (line) => console.log(c.dim(line)) }))
        .path;
      // The host reads SK_DXCOMPILER only when it starts, so the build that brought it restarts the app.
      if (!dxcompiler && (dxcompiler = findDxc())) dxcArrived = true;
      return compiler;
    };
    const inPlace = reloadsEffects(exe);
    effectsWatch = devEffectsWatch({
      appRoot: config.appRoot,
      dist,
      out: effectsDir,
      compiler: shaderCompiler,
      get inPlace() {
        return inPlace && !dxcArrived;
      },
      restart: () => {
        restarting = true;
        host.kill();
      },
      log: (line) => console.log(`${c.cyan("↻")} ${line}`),
      onError: (text) => {
        console.error(`${c.red("effects")}: ${text}`);
        console.error(c.dim("the app keeps running the last good build"));
      },
    });
  }
  const stop = () => {
    effectsWatch?.close();
    try {
      watcher.kill();
    } catch {}
    try {
      host.kill();
    } catch {}
  };
  process.on("SIGINT", () => {
    stop();
    process.exit(130);
  });
  const code: number = await new Promise((done) => {
    const exited = (status: number | null) => {
      if (!restarting) return done(status ?? 0);
      restarting = false;
      host = start();
      host.on("exit", exited);
    };
    host.on("exit", exited);
  });
  stop();
  return code;
}
