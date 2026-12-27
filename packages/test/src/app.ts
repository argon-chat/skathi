// So the kill happens from three places — `close()`, a `process.exit` hook, and the signal
// handlers — and all three are idempotent.

import { spawn, type ChildProcess } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  appendFileSync,
  writeFileSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { Locator, type LocatorOptions } from "./locator";
import { Wire, readHandshake, pingOnce, SkCommandError } from "./wire";
import {
  allocateSlot,
  cacheDistFor,
  devHostExe,
  ensureBuild,
  ensureWorkDir,
  releaseStagedExe,
  resolveEntry,
  stagedExe,
  REPO,
  WORK_DIR,
} from "./dist";
import { artifactPath } from "./artifacts";
import { killsOf, killTree } from "./reap";

export interface KeyOptions {
  code?: string;
  action?: "press" | "down" | "up";
  repeat?: boolean;
}

export interface LaunchOptions {
  /**
   * The app under test: its directory (`"."`), a path to its entry module, or in a Skathi checkout a
   * name under `apps/` (`"hello"`). Paths are relative to the directory `bun test` runs in, or the checkout's root.
   */
  app: string;
  /** Start this executable as a native inspector: on the running app's slot, or without an app. */
  inspector?: SkApp | "standalone";
  /** `[width, height]` in CSS px — becomes `SK_WINDOW`. */
  window?: [number, number];
  /** The window's scale factor in place of the monitor's (Windows only), e.g. `1.25`. */
  scale?: number;
  /** Extra environment for the host process. */
  env?: Record<string, string>;
  /** Default timeout for auto-waiting locators and assertions (ms). */
  timeout?: number;
  /** How long to wait for the host to boot and mount (ms). */
  launchTimeout?: number;
  /** Skip the build and use whatever is in the cache dist. */
  noBuild?: boolean;
  /** Run this prebuilt dev dist instead of building `app`. */
  dist?: string;
  /** Wait for JS to have mounted a tree before returning. */
  waitForMount?: boolean;
  /** Print build/launch progress to stdout. */
  verbose?: boolean;
  /** A name for slot directories and artifacts. */
  label?: string;
  /** Use this executable instead of a staged copy of the dev host. */
  exe?: string;
  /** `exe` is a PACKAGED app (`sk build`) whose `sk.config.json` name is this. */
  packaged?: string;
  /** Leave the process running at teardown — for debugging a red test by hand. */
  keepAlive?: boolean;
  args?: string[];
}

export type LogEntry = {
  seq: number;
  at: number;
  kind: string;
  text: string;
  source?: string;
  styles?: { at: number; css: string }[] | null;
  time?: number;
  stack?: string;
  table?: {
    columns: string[];
    rows: { index: string; cells: ({ kind: string; text: string } | null)[] }[];
    total: number;
  };
  group?: "open" | "collapsed";
  depth?: number;
};
export type Bounds = { x: number; y: number; w: number; h: number };
export type NodeInfo = {
  id: number;
  tag?: string;
  classes?: string[];
  text?: string;
  bounds: Bounds | null;
  scopes?: string[];
  groupAnchor?: boolean;
  gone?: boolean;
};
export type PendingDialog = {
  id: number;
  /** The owner window's key. */
  window: number;
  what: "picker" | "download";
  kind: "open" | "folder" | "save";
  multiple: boolean;
  filters: { name: string; spec: string }[];
  allowAll: boolean;
  startIn: string | null;
  suggestedName: string | null;
  [more: string]: unknown;
};
/** A question waiting for a button: the app's permission prompt (`dialog list`, kind "ask"). */
export type PendingQuestion = {
  id: number;
  window: number;
  what: "permission";
  kind: "ask";
  title: string;
  instruction: string;
  content: string;
  /** Labels, access-key `&` removed: "Allow", "Block". */
  buttons: string[];
  default: string | null;
};
/** `permissions list` (crates/sk-permissions `describe_json`). */
export type PermissionsInfo = {
  states: {
    name: string;
    state: "granted" | "denied" | "prompt" | "unsupported";
    prompts: boolean;
  }[];
  decisions: { name: string; decision: "allow" | "block"; at: number }[];
  file: string | null;
};

const live = new Set<SkApp>();
let hooked = false;

/** Kills every host this process started. */
function killAllSync() {
  for (const app of [...live]) app.killSync();
  releaseStagedExe();
}

function hookExit() {
  if (hooked) return;
  hooked = true;
  // It has to be synchronous, which is why the kill path is `spawnSync` all the way down.
  process.on("exit", killAllSync);
  // …and the braces, for the Ctrl-C that never reaches `exit`.
  for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
    process.on(sig, () => {
      killAllSync();
      process.exit(130);
    });
  }
}

/**
 * Where this harness last put the pointer: a node (resolved fresh every time, because a re-render
 * moves boxes) or a window coordinate.
 */
export type PointerIntent = { kind: "node"; selector: string; index: number } | { kind: "point"; x: number; y: number };

export class SkApp {
  readonly locatorDefaults: LocatorOptions;
  #closed = false;
  #promises = 0;
  #pointer: PointerIntent | null = null;

  constructor(
    readonly wire: Wire,
    readonly child: ChildProcess,
    readonly pid: number,
    /** The ephemeral port this host bound. */
    readonly port: number,
    readonly slotDir: string,
    readonly label: string,
    readonly hostLog: string,
    readonly timeout: number,
    private readonly keepAlive: boolean,
    readonly startedAt: number,
  ) {
    this.locatorDefaults = { timeout };
  }

  /** A handle on whatever `selector` matches, resolved fresh on every use. */
  locator(selector: string, options: LocatorOptions = {}): Locator {
    return new Locator(this, selector, { ...this.locatorDefaults, ...options });
  }

  /** Records where a gesture just put the pointer. */
  notePointer(intent: PointerIntent): void {
    this.#pointer = intent;
  }

  /**
   * Puts the pointer back where this harness last put it, and waits for the host to have processed
   * the move.
   */
  async settlePointer(force = false): Promise<void> {
    if (this.#closed) return;
    let intent = this.#pointer;
    if (!intent) {
      if (!force) return;
      intent = { kind: "point", x: 1, y: 1 };
      this.#pointer = intent;
    }
    const args =
      intent.kind === "node"
        ? { selector: intent.selector, index: intent.index, kind: "move" }
        : { x: intent.x, y: intent.y, kind: "move" };
    await this.send("mouse", args).catch(() => {});
  }

  /** One devtools command, unwrapped to its `data`. */
  async send(cmd: string, args: Record<string, unknown> = {}, timeoutMs?: number): Promise<any> {
    try {
      return await this.wire.send(cmd, args, timeoutMs);
    } catch (e) {
      if (e instanceof SkCommandError || this.#closed) throw e;
      const deadline = Date.now() + 1_000;
      while (this.child.exitCode === null && this.child.signalCode === null && Date.now() < deadline) await sleep(25);
      const report = this.exitReport();
      if (!report) throw e;
      throw new Error(`${(e as Error).message}\n${report}`);
    }
  }

  /** Why the host ended while this run still had it open, or `null` while it runs. */
  exitReport(): string | null {
    const { exitCode: code, signalCode: signal } = this.child;
    if (code === null && signal === null) return null;
    let log = "";
    try {
      log = readFileSync(this.hostLog, "utf8");
    } catch {}
    const kills = killsOf(this.pid, this.startedAt);
    const lines = [`${this.label}: the host (pid ${this.pid}) exited with ${code ?? signal} in the middle of the run.`];
    if (kills.length) lines.push(`  another test run killed it:\n${kills.map((k) => `    ${k}`).join("\n")}`);
    else if (signal !== null && CRASH_SIGNALS[signal]) {
      lines.push(`  it crashed: ${signal} is ${CRASH_SIGNALS[signal]}.`);
      const reports = crashReports(this.child.spawnfile, this.startedAt);
      if (reports.length) lines.push(`  crash report:\n${reports.map((r) => `    ${r}`).join("\n")}`);
      else if (process.platform === "darwin")
        lines.push(
          `  macOS writes its crash report (${basename(this.child.spawnfile)}-*.ips) to ~/Library/Logs/DiagnosticReports a few seconds later`,
        );
      else if (process.platform === "linux") lines.push("  a core dump, if the system keeps them: `coredumpctl list`");
    } else if (signal !== null)
      lines.push(
        "  This process killed it: `bun test` ends every process spawned inside a test or hook when a\n" +
          "  test or hook times out. Launch a host that later tests share at the top level of the file.",
      );
    else if (code !== null && code >= 0xc0000000)
      lines.push(`  it crashed: unhandled exception 0x${code.toString(16).toUpperCase()}.`);
    else if (code === 1 && !/^\[(shutdown|crash)\]/m.test(log)) {
      lines.push(
        "  The host logs a reason before every exit of its own, and there is none: it was ended from outside\n" +
          "  (TerminateProcess; `taskkill /F` exits a process with code 1) by a script, another run or a person.",
      );
    }
    lines.push(hostLogTail(this.hostLog, 12), `  host log: ${this.hostLog}`);
    return lines.join("\n");
  }

  query(selector: string): Promise<{ count: number; nodes: NodeInfo[]; warnings?: string[] }> {
    return this.send("query", { selector });
  }

  tree(selector?: string, depth?: number): Promise<any> {
    return this.send("tree", {
      ...(selector ? { selector } : {}),
      ...(depth ? { depth } : {}),
    });
  }

  /** Evaluates `js` in the app's JSC, in global scope. */
  async eval(js: string): Promise<any> {
    const data = await this.send("eval", { js });
    if (data?.exception) {
      const e = new Error(`app.eval threw: ${data.exception}`);
      e.stack = `${e.message}\n${data.stack ?? ""}`;
      throw e;
    }
    return data?.value;
  }

  /** What the promise `js` makes resolves to; {@link eval} returns before it settles. */
  async evalAsync(js: string, timeoutMs = 15_000): Promise<any> {
    const slot = `globalThis.__skTest${++this.#promises}`;
    await this.eval(`(() => {
      const slot = (${slot} = {});
      Promise.resolve(${js}).then(
        (value) => (slot.done = { value }),
        (error) => (slot.done = { error: String(error?.stack ?? error) }),
      );
      return 0;
    })()`);
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const done = await this.eval(`${slot}.done`);
      if (!done && Date.now() < deadline) {
        await sleep(10);
        continue;
      }
      await this.eval(`delete ${slot}`);
      if (!done) throw new Error(`app.evalAsync: the promise did not settle in ${timeoutMs} ms`);
      if (done.error) throw new Error(`app.evalAsync rejected: ${done.error}`);
      return done.value;
    }
  }

  /**
   * The host's log ring since `since` (a cursor from a previous call). 500 entries deep; `next` is
   * the cursor to pass next time.
   */
  logs(since = 0): Promise<{
    entries: LogEntry[];
    next: number;
    status: string | null;
    dropped?: number;
  }> {
    return this.send("logs", { since });
  }

  /** The main window's HWND, from a screenshot's metadata; 0 off Windows. */
  async hwnd(): Promise<bigint> {
    if (process.platform !== "win32") return 0n;
    const shot = await this.send("screenshot", {
      path: join(tmpdir(), `sk-hwnd-${process.pid}-${this.pid}.png`),
      backend: "render_to_image",
    });
    rmSync(shot.path, { force: true });
    return BigInt(shot.hwnd);
  }

  /** Client-area readback (never raises the window). */
  async screenshot(path?: string, backend?: "auto" | "render_to_image" | "print_window"): Promise<string> {
    const target = path ? resolve(path) : artifactPath(`${this.label}-screenshot`, "png");
    mkdirSync(dirname(target), { recursive: true });
    const data = await this.send("screenshot", {
      path: target,
      ...(backend ? { backend } : {}),
    });
    return data.path as string;
  }

  /** A real keystroke to whatever currently has focus. */
  press(key: string, options: KeyOptions = {}): Promise<{ delivered: number }> {
    return this.send("key", { key, ...options });
  }

  /** The file dialogs waiting for an answer, oldest first (questions are `questions()`). */
  async dialogs(): Promise<PendingDialog[]> {
    const all: (PendingDialog | PendingQuestion)[] = await this.send("dialog", {
      op: "list",
    });
    return all.filter((d): d is PendingDialog => d.kind !== "ask");
  }

  /** The questions waiting for a button, oldest first: the permission prompt. */
  async questions(): Promise<PendingQuestion[]> {
    const all: (PendingDialog | PendingQuestion)[] = await this.send("dialog", {
      op: "list",
    });
    return all.filter((d): d is PendingQuestion => d.kind === "ask");
  }

  /** Waits until a question is pending and returns the oldest one. */
  async waitForQuestion(timeoutMs = 5000): Promise<PendingQuestion> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const [first] = await this.questions();
      if (first) return first;
      if (Date.now() > deadline) throw new Error(`no question (permission prompt) opened within ${timeoutMs} ms`);
      await new Promise((r) => setTimeout(r, 25));
    }
  }

  /** Presses `button` (its label, `"Allow"` / `"Block"`, or its index) in question `id`. */
  chooseDialog(id: number, button: string | number): Promise<{ id: number; chose: string }> {
    return this.send("dialog", { op: "choose", id, button: String(button) });
  }

  /** The app's permission states, its stored prompt answers and their file (`permissions`). */
  permissions(): Promise<PermissionsInfo> {
    return this.send("permissions", { op: "list" });
  }

  /**
   * Forgets the stored prompt answer for `name` (every one without), so the next request asks
   * again.
   */
  resetPermissions(name?: string): Promise<{ reset: string[]; now: PermissionsInfo }> {
    return this.send("permissions", name ? { op: "reset", name } : { op: "reset" });
  }

  /**
   * Waits until a file dialog is pending and returns the oldest one: the dialog thread parks it a
   * moment after the click that opened it.
   */
  async waitForDialog(timeoutMs = 5000): Promise<PendingDialog> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const [first] = await this.dialogs();
      if (first) return first;
      if (Date.now() > deadline) throw new Error(`no file dialog opened within ${timeoutMs} ms`);
      await new Promise((r) => setTimeout(r, 25));
    }
  }

  /** Finishes dialog `id` with absolute paths, as the user picking them would. */
  answerDialog(id: number, paths: string | string[]): Promise<{ id: number; answered: number }> {
    return this.send("dialog", {
      op: "answer",
      id,
      paths: Array.isArray(paths) ? paths : [paths],
    });
  }

  /** Dismisses dialog `id`, as Esc would. */
  cancelDialog(id: number): Promise<{ id: number; cancelled: true }> {
    return this.send("dialog", { op: "cancel", id });
  }

  /** Fails if the app logged anything that is genuinely broken. */
  async expectNoErrors(options: { advisories?: boolean; ignore?: RegExp[] } = {}) {
    const { entries } = await this.logs(0);
    const ignore = options.ignore ?? [];
    const bad = entries.filter((e) => {
      if (ignore.some((re) => re.test(e.text))) return false;
      if (e.kind === "error") return true;
      if (e.text.includes("[js uncaught]")) return true;
      if (options.advisories && (e.kind === "advisory" || e.kind === "css")) return true;
      return false;
    });
    if (!bad.length) return;
    const shot = await this.screenshot(artifactPath(`${this.label}-errors`, "png")).catch(() => "(no screenshot)");
    const listing = bad.map((e) => `  [${e.kind}] ${e.text}`).join("\n");
    throw new Error(
      `${this.label}: the app logged ${bad.length} error(s)\n${listing}\n` +
        `  screenshot: ${shot}\n  host log:   ${this.hostLog}`,
    );
  }

  /** The tail of the log ring, for a failure message. */
  async tailLogs(n = 12): Promise<string> {
    try {
      const { entries } = await this.logs(0);
      return entries
        .slice(-n)
        .map((e) => `  [${e.kind}] ${e.text}`)
        .join("\n");
    } catch (e) {
      return `  (logs unavailable: ${(e as Error).message})`;
    }
  }

  get closed() {
    return this.#closed;
  }

  /** Kill the host and drop the connection. */
  async close() {
    if (this.#closed) return;
    this.killSync();
  }

  /** The synchronous kill. */
  killSync() {
    if (this.#closed) return;
    this.#closed = true;
    live.delete(this);
    try {
      this.wire.close();
    } catch {}
    if (!this.keepAlive) {
      try {
        killTree(this.child);
      } catch {}
    }
    if (!this.keepAlive) {
      // Leaving it behind would grow without bound across runs.
      try {
        rmSync(this.slotDir, { recursive: true, force: true });
      } catch {
        // Windows can still hold the exe's view of the dist for a beat.
      }
    }
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** Signals a process gets from its own fault, not from whoever ended it. */
const CRASH_SIGNALS: Record<string, string> = {
  SIGTRAP: "a trap instruction: a failed release assertion (JavaScriptCore, WTF) or a Rust/C abort intrinsic",
  SIGABRT: "an abort: a Rust panic that could not unwind, or abort() in native code",
  SIGSEGV: "an invalid memory access",
  SIGBUS: "an invalid memory access",
  SIGILL: "an illegal instruction, often a trap compiled as one",
  SIGFPE: "an arithmetic fault",
};

/** The crash reports macOS wrote for `exe` since `since`. */
function crashReports(exe: string, since: number): string[] {
  if (process.platform !== "darwin") return [];
  const dir = join(homedir(), "Library", "Logs", "DiagnosticReports");
  const name = basename(exe);
  try {
    return readdirSync(dir)
      .filter((f) => f.startsWith(`${name}-`) && f.endsWith(".ips"))
      .map((f) => join(dir, f))
      .filter((p) => statSync(p).mtimeMs >= since);
  } catch {
    return [];
  }
}

function hostLogTail(path: string, lines = 25): string {
  try {
    const kept: string[] = [];
    let frames = 0;
    for (const line of readFileSync(path, "utf8").trimEnd().split(/\r?\n/)) {
      const frame = /^\S*@\S+:\d+:\d+$/.test(line);
      frames = frame ? frames + 1 : 0;
      if (frames === 6) kept.push("(more stack frames)");
      if (frames < 6) kept.push(line);
    }
    return kept
      .slice(-lines)
      .map((l) => `  | ${l}`)
      .join("\n");
  } catch (e) {
    return `  (host log unreadable: ${(e as Error).message})`;
  }
}

/** `%TEMP%\skathi\apps\<name>\<pid>` — where a packaged app publishes its handshake. */
export function packagedSlot(name: string, pid: number): string {
  const cleaned = [...name]
    .map((c) => (/[A-Za-z0-9._-]/.test(c) ? c : "-"))
    .slice(0, 64)
    .join("")
    .replace(/^[-.]+|[-.]+$/g, "");
  return join(tmpdir(), "skathi", "apps", cleaned || "sk-host", String(pid));
}

export const MIN_BUN = "1.5.0";

/** `1.5.0` -> `[1, 5, 0]`, ignoring any `-canary.…` suffix. */
function semver(v: string): number[] {
  return v
    .split("-")[0]!
    .split(".")
    .map((n) => Number.parseInt(n, 10) || 0);
}

function olderThan(have: string, want: string): boolean {
  const a = semver(have);
  const b = semver(want);
  for (let i = 0; i < 3; i++) {
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) < (b[i] ?? 0);
  }
  return false;
}

let bunChecked = false;

/** Fails the run before the first host starts, with the reason spelled out. */
function requireBun() {
  if (bunChecked) return;
  bunChecked = true;
  const have = typeof Bun !== "undefined" ? Bun.version : "";
  if (!have) {
    throw new Error("sk-test runs on bun (`bun test packages/test/specs`) — this process is not bun.");
  }
  if (olderThan(have, MIN_BUN)) {
    throw new Error(
      `sk-test needs bun >= ${MIN_BUN}; this is ${have}.\n` +
        "  Upgrade with `bun upgrade` (or `npm i -g bun`), then re-run.",
    );
  }
}

/** Builds if stale, allocates a private slot, starts a host on it, and waits until it answers. */
export async function launch(options: LaunchOptions): Promise<SkApp> {
  requireBun();
  ensureWorkDir();
  hookExit();

  const log = options.verbose ? (l: string) => console.log(l) : () => {};
  const label = options.label ?? options.app.replace(/[\\/:]+/g, "-");
  const timeout = options.timeout ?? 10_000;
  const launchTimeout = options.launchTimeout ?? 60_000;

  if (options.packaged !== undefined && !options.exe) {
    throw new Error(`${label}: \`packaged\` needs \`exe\` — the packaged app to run`);
  }
  // A packaged app's slot is per process, so it is only known once the pid is; a dev host's is
  // allocated (and its handshake deleted) up front.
  let slotDir = "";
  if (options.inspector) {
    if (options.packaged !== undefined) throw new Error("Inspector mode needs its own control slot");
    slotDir = mkdtempSync(join(WORK_DIR, "inspector-"));
  } else if (options.packaged === undefined) {
    const entry = options.dist ? "" : resolveEntry(options.app);
    const cache = options.dist ?? (options.noBuild ? cacheDistFor(entry) : await ensureBuild(entry, log));
    if (!existsSync(join(cache, "manifest.json"))) {
      throw new Error(`${cache} has no manifest.json — drop \`noBuild\` or run the builder first`);
    }
    slotDir = allocateSlot(cache, label);
  }
  const exe = options.exe ? resolve(options.exe) : stagedExe(await devHostExe(log));

  const logsDir = join(WORK_DIR, "logs");
  mkdirSync(logsDir, { recursive: true });
  const hostLog = join(logsDir, `${label}-${process.pid}-${Date.now()}.log`);
  writeFileSync(hostLog, "");

  const env: Record<string, string> = {
    ...(process.env as Record<string, string>),
    SK_DIST: slotDir,
  };
  if (options.packaged !== undefined) {
    for (const name of ["SK_DIST", "SK_APP_ROOT", "SK_PAYLOAD", "SK_APP_NAME"]) delete env[name];
  }
  if (options.window) env.SK_WINDOW = `${options.window[0]}x${options.window[1]}`;
  if (options.scale !== undefined) env.GPUI_SCALE_FACTOR = String(options.scale);
  if (options.keepAlive) delete env.SK_OWNER_PID;
  else env.SK_OWNER_PID = String(process.pid);
  // A dev host's instance key includes its slot, so parallel slots never collide anyway — but a
  // spec that relaunches one slot must get a second host, not a forwarded launch.
  if (env.SK_SINGLE_INSTANCE === undefined) env.SK_SINGLE_INSTANCE = "0";
  if (env.SK_LAUNCH_RAISE === undefined) env.SK_LAUNCH_RAISE = "off";
  // A real dialog would block the run on a window nobody is there to answer, and steal the
  // foreground from whoever is.
  if (env.SK_DIALOGS === undefined) env.SK_DIALOGS = "scripted";
  // A test window opens BEHIND the person's windows and never takes the foreground: no activation
  // at open, no `window.focus()` raise or taskbar flash (crates/sk-app/src/quiet.rs).
  if (env.SK_WINDOW_FOCUS === undefined) env.SK_WINDOW_FOCUS = "never";
  if (env.SK_CRASH_DUMPS === undefined) env.SK_CRASH_DUMPS = join(WORK_DIR, "crashdumps");
  // An inspector under test keeps its settings in its slot, never in the person's own.
  if (options.inspector) env.SK_DEVTOOLS_SETTINGS = join(slotDir, "devtools-settings.json");
  Object.assign(env, options.env ?? {});
  // A spec's own SK_LOG keeps the run's per-target directives (CI's `gpui_renderer_wgpu=info` names the GPU).
  const runTargets = (process.env.SK_LOG ?? "").split(",").filter((part) => part.includes("="));
  if (options.env?.SK_LOG !== undefined && runTargets.length) {
    env.SK_LOG = [options.env.SK_LOG, ...runTargets].filter(Boolean).join(",");
  }
  if (env.SK_MEDIA_CAPTURE?.trim().toLowerCase() !== "fake") env.SK_MEDIA_CAPTURE = "deny";
  // Never the real cursor: the person at the machine keeps it. `fake` simulates the lock in gpui.
  if (env.SK_POINTER_LOCK?.trim().toLowerCase() !== "fake") env.SK_POINTER_LOCK = "deny";

  log(`[sk-test] ${label}: launching ${exe} on ${slotDir || "its own %TEMP% slot"}`);
  const startedAt = Date.now();
  const args = options.args ?? [];
  const { inspector } = options;
  const mode = inspector ? ["--devtools", ...(inspector === "standalone" ? [] : ["--target", inspector.slotDir])] : [];
  const child = spawn(exe, [...mode, ...args], {
    windowsHide: true,
    cwd: REPO,
    // A Windows child in Bun's job dies with the runner even without SK_OWNER_PID.
    detached: process.platform !== "win32" || !!options.keepAlive,
    stdio: ["ignore", "pipe", "pipe"],
    env,
  });
  // Bun needs pipes, even for file logging, to set CREATE_NO_WINDOW on Windows.
  for (const stream of [child.stdout, child.stderr]) {
    stream.on("data", (chunk: Buffer) => appendFileSync(hostLog, chunk));
    if (options.keepAlive && "unref" in stream && typeof stream.unref === "function") stream.unref();
  }
  child.unref();
  const pid = child.pid;
  if (!pid) {
    throw new Error(`could not start ${exe}`);
  }

  let exited: number | null = null;
  let app: SkApp | null = null;
  child.on("exit", (code) => {
    exited = code ?? -1;
    // Not every exit: plenty of specs make the app quit on purpose.
    if (app && !app.closed && (code === null || code === 1 || code >= 0xc0000000)) {
      const report = app.exitReport();
      if (report) console.error(`[sk-test] ${report}`);
    }
  });

  if (options.packaged !== undefined) slotDir = packagedSlot(options.packaged, pid);
  const handshakePath = join(slotDir, "devtools.json");
  const deadline = Date.now() + launchTimeout;
  const fail = (why: string) => {
    try {
      killTree(child);
    } catch {}
    return new Error(
      `${label}: ${why}\n${hostLogTail(hostLog)}\n  exe:      ${exe}\n  dist:     ${slotDir}\n  host log: ${hostLog}`,
    );
  };

  // It was deleted from the slot before the spawn (see `allocateSlot`), so its reappearance is a
  // real edge, not a guess.
  while (!existsSync(handshakePath)) {
    if (exited !== null) throw fail(`the host exited with code ${exited} before writing devtools.json`);
    if (Date.now() > deadline) throw fail(`no devtools.json after ${launchTimeout} ms`);
    await sleep(25);
  }

  // The listener starts before the JS runtime, so this only proves the process is alive and
  // pumping frames.
  // The host may not have finished writing it.
  let handshake: ReturnType<typeof readHandshake> | null = null;
  while (!handshake) {
    try {
      handshake = readHandshake(slotDir);
    } catch (e) {
      if (Date.now() > deadline) throw fail(`devtools.json is unreadable: ${(e as Error).message}`);
      await sleep(25);
    }
  }
  let ping: any = null;
  for (;;) {
    try {
      ping = await pingOnce(handshake.port, handshake.token, 5_000);
      break;
    } catch (e) {
      if (exited !== null) throw fail(`the host exited with code ${exited} during startup`);
      if (Date.now() > deadline) throw fail(`ping never answered: ${(e as Error).message}`);
      await sleep(50);
    }
  }

  const wire = new Wire(handshake, Math.max(timeout, 15_000));
  app = new SkApp(
    wire,
    child,
    pid,
    handshake.port,
    slotDir,
    label,
    hostLog,
    timeout,
    options.keepAlive ?? false,
    startedAt,
  );
  live.add(app);

  for (;;) {
    if (ping?.entryError) {
      app.killSync();
      throw new Error(
        `${label}: the app's entry threw at startup:\n${ping.entryError}\n  exe:      ${exe}\n  host log: ${hostLog}`,
      );
    }
    if (ping?.root || options.waitForMount === false) break;
    if (exited !== null) {
      app.killSync();
      throw fail(`the host exited with code ${exited} before mounting`);
    }
    if (Date.now() > deadline) {
      const tail = await app.tailLogs(20);
      app.killSync();
      throw new Error(
        `${label}: nothing mounted within ${launchTimeout} ms (ping still reports root 0)\n` +
          `${tail}\n  host log: ${hostLog}`,
      );
    }
    await sleep(50);
    ping = await app.send("ping").catch(() => null);
  }

  log(`[sk-test] ${label}: ready (pid ${pid}, root ${ping?.root})`);
  return app;
}

export { SkCommandError };
