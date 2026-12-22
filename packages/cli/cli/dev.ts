// `sk dev [appDir]`: the dev loop for one app, as one command: `bun build.ts <entry>
// <appRoot>/dist/.sk-dev --watch` (HMR producer) plus a dev host (`SK_DIST=… SK_APP_ROOT=… <host>`).
//
// The dev host, first hit wins: `--exe` or SK_DEV_HOST; in a checkout, its debug sk-app (`cargo build
// -p sk-app`); the cached dev host of this version; a download of it from the release (host-fetch.ts).
// An app of another edition gets that edition's host at each step; in a checkout, only the debug build of
// its cargo package (host.ts `EDITION_PACKAGES`).
// A Rust or .NET embedder also writes src/native-modules.d.ts first (types.ts). On macOS
// the host runs from a dev `.app` (dev-bundle.ts), whose Info.plist carries the app's usage descriptions.
//
// An app with shaders/*.slang has them compiled into <dist>/effects, which the host reads through
// SK_EFFECTS_DIR, and recompiled on every change, the first shader of an app that had none too.
//
// The host starts when both builds of this run are complete, never on a previous run's output: a build that fails
// says so, and the app starts once an edit fixes it. Without a shader compiler it starts without its effects.
//
// A good rebuild reaches the running app as a message beside the HMR changes.json and replaces its
// effects in place; a host that predates that (its --sk-host-info has no `devReload: ["effects"]`)
// is restarted. A failed rebuild prints the diagnostics and keeps the last good build running.

import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { hasAppEffects } from "../effects/compile";
import { cachedCompiler, resolveCompiler } from "../effects/redslangc";
import { requireAppDependencies } from "./app-deps";
import { DESKTOP, type Edition, loadAppConfig, requireBuildableEdition, type AppConfig } from "./config";
import { devBundle } from "./dev-bundle";
import { STARTUP_BUILT, STARTUP_FAILED, STARTUP_NO_COMPILER } from "./dev-messages";
import { devEffectsWatch, EFFECTS_CHANGED } from "./effects";
import {
  cachedHost,
  checkHost,
  DEV_HOST,
  HostError,
  hostEdition,
  hostInfo,
  type HostInfo,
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
import { SKBANK_FORMAT } from "./skbank";
import { managedTypes, writeNativeTypes } from "./types";

interface DevHostOptions {
  exe?: string | undefined;
  edition?: Edition | undefined;
  log?: (line: string) => void;
  onBytes?: OnBytes;
}

interface DevWorkload {
  exe: string;
  managed?: { types: string; info: HostInfo };
}

export async function devHost(options: DevHostOptions = {}): Promise<string> {
  return (await resolveWorkload(options)).exe;
}

export function checkDevEngine(library: string, info: HostInfo, edition: Edition): void {
  const mismatch = checkHost(library, info, DEV_HOST, false, edition);
  if (mismatch) throw new HostError(`${mismatch}. Rebuild the .NET host with a matching dev engine.`);
  if (info.payloadFormat !== SKBANK_FORMAT)
    throw new HostError(
      `${library} supports payload format ${info.payloadFormat}, this CLI uses ${SKBANK_FORMAT}. Replace the Skathi engine kit and rebuild the .NET host.`,
    );
}

async function resolveWorkload(options: DevHostOptions): Promise<DevWorkload> {
  const log = options.log ?? console.log;
  const edition = options.edition ?? DESKTOP;
  const named = options.exe ?? process.env.SK_DEV_HOST;
  if (named) {
    if (!existsSync(named)) throw new HostError(`no dev workload at ${named}`);
    const types = managedTypes(named);
    if (types !== null) {
      const extension = { windows: "dll", macos: "dylib", linux: "so" }[currentPlatform()];
      const library = join(dirname(named), "dev", `libskathi_0.${extension}`);
      if (!existsSync(library))
        throw new HostError(
          `Missing ${library}. Run dotnet build with a complete Skathi engine kit and pass the build output to sk dev --exe.`,
        );
      const info = hostInfo(named, { ...process.env, SK_DOTNET_DEV: "1" });
      checkDevEngine(library, info, edition);
      return { exe: resolve(named), managed: { types, info } };
    }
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
    return { exe: named };
  }
  const debug = repoEditionExe(edition, "debug");
  if (debug) {
    if (existsSync(debug)) {
      const stale = protocolMismatch(debug, hostInfo(debug));
      if (stale) throw new HostError(`${stale}: \`${repoDevBuildCommand(edition)}\``);
      return { exe: debug };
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
  return { exe: cached };
}

/** The host inside a dev `.app`, so TCC finds the app's usage descriptions; the bare host when that cannot be written. */
function macDevApp(config: AppConfig, exe: string, managed: boolean): string {
  try {
    return devBundle({
      config,
      host: exe,
      managed,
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
  const { exe, managed } = await resolveWorkload({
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
  const hasEffects = !overridden && hasAppEffects(config.appRoot);
  /** This run compiled the effects in `effectsDir`. */
  let effectsBuilt = false;
  let compiler: string | null = null;
  if (hasEffects) {
    progress.step("effect compiler");
    try {
      compiler = (
        await resolveCompiler({
          named: options.shaderCompiler,
          log: (line) => progress.info(line),
          onBytes: (done, total) => progress.bytes(done, total),
        })
      ).path;
    } catch {
      // The build below asks for it again and reports why there is none.
      progress.fail();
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
  if (options.exe || managed) {
    progress.step("native modules");
    try {
      const types = writeNativeTypes(exe, dirname(config.entry), managed?.types ?? null);
      if (types.status === "written") progress.detail(`wrote ${types.path}`);
    } catch (e) {
      progress.fail();
      if (managed) throw e;
      console.error(`${c.red("native modules")}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  progress.end();

  // The last message of a previous run.
  rmSync(join(dist, EFFECTS_CHANGED), { force: true });
  let host: ChildProcess | null = null;
  let restarting = false;
  let dxcArrived = false;
  let inPlace: boolean | null = null;
  let effectsSettled = () => {};
  const effectsReady = new Promise<void>((done) => (effectsSettled = done));
  const effects = overridden
    ? null
    : devEffectsWatch({
        appRoot: config.appRoot,
        dist,
        out: effectsDir,
        compiler: async () => {
          compiler ??= (
            await resolveCompiler({ named: options.shaderCompiler, log: (line) => console.log(c.dim(line)) })
          ).path;
          // The host reads SK_DXCOMPILER only when it starts, so the build that brought it restarts the app.
          if (!dxcompiler && (dxcompiler = findDxc())) dxcArrived = true;
          return compiler;
        },
        get started() {
          return host !== null;
        },
        get inPlace() {
          inPlace ??= managed ? !!managed.info.devReload?.includes("effects") : reloadsEffects(exe);
          return inPlace && !dxcArrived;
        },
        restart: () => {
          restarting = true;
          host?.kill();
        },
        log: (line) => console.log(`${c.cyan("↻")} ${line}`),
        onBuilt: () => {
          effectsBuilt = true;
          effectsSettled();
        },
        onError: (text, broken) => {
          console.error(`${c.red("effects")}: ${text}`);
          if (host || effectsBuilt) console.error(c.dim("the app keeps running the last good build"));
          else if (broken) console.error(c.dim("the app starts once its effects compile"));
          else {
            console.error(c.dim("the app starts without its effects"));
            effectsSettled();
          }
        },
      });

  const watcher = spawn(process.execPath, [join(PKG_DIR, "build.ts"), config.entry, dist, "--watch"], {
    cwd: PKG_DIR,
    stdio: ["inherit", "inherit", "inherit", "ipc"],
    env: { ...process.env, SK_OWNER_PID: String(process.pid) },
  });
  let stopping = false;
  const built = new Promise<void>((done, failed) => {
    watcher.on("message", (message) => {
      if (message === STARTUP_BUILT) done();
      else if (message === STARTUP_FAILED)
        console.error(`${c.red("the start-up build failed")}${c.dim(": the app starts once it succeeds")}`);
      else if (message === STARTUP_NO_COMPILER)
        console.error(
          c.red("the start-up build has no shader compiler") +
            c.dim(
              process.env.SK_REDSLANGC
                ? ": set SK_REDSLANGC to a redslangc that runs, then start sk dev again"
                : ": it is downloaded once; when that is possible, save a file to try again, or set SK_REDSLANGC to a " +
                    "redslangc and start sk dev again",
            ),
        );
    });
    watcher.on("error", failed);
    watcher.on("exit", (code, signal) => {
      failed(new Error(`bun build.ts exited with ${code}`));
      if (host && !stopping)
        console.error(
          c.red(`the builder stopped (${signal ?? `exit code ${code}`})`) +
            c.dim(": edits no longer reach the app; start sk dev again"),
        );
    });
  });
  const stop = () => {
    stopping = true;
    effects?.close();
    try {
      watcher.kill();
    } catch {}
    try {
      host?.kill();
    } catch {}
  };
  process.on("SIGINT", () => {
    stop();
    process.exit(130);
  });

  const ready = Promise.all([built, hasEffects ? Promise.all([effects?.build(), effectsReady]) : null]);
  let run = exe;
  try {
    if (process.platform === "darwin") run = macDevApp(config, exe, !!managed);
    await ready;
  } catch (e) {
    stop();
    throw e;
  }
  console.log(`${c.green("▶")} ${c.bold(config.name)} ${c.dim(`dist ${dist}, workload ${exe}`)}`);
  const start = (): ChildProcess => {
    dxcArrived = false;
    dxcompiler ??= findDxc();
    return spawn(run, [], {
      stdio: "inherit",
      // SK_OWNER_PID: the host dies with this process however it ends (crates/sk-app/src/owner.rs).
      env: {
        ...process.env,
        SK_DIST: dist,
        ...(managed ? { SK_DOTNET_DEV: "1" } : {}),
        SK_APP_ROOT: config.appRoot,
        SK_OWNER_PID: String(process.pid),
        ...(dxcompiler ? { SK_DXCOMPILER: dxcompiler } : {}),
        ...(effectsBuilt ? { SK_EFFECTS_DIR: effectsDir } : {}),
      },
    });
  };
  const code: number = await new Promise((done) => {
    const launch = () => {
      restarting = false;
      host = start();
      host.on("exit", (status) => (restarting ? launch() : done(status ?? 0)));
    };
    launch();
  });
  stop();
  return code;
}
