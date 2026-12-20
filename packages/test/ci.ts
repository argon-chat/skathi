// The specs as CI runs them: `bun ci.ts [--skip-once] [--only-once] [--parallel=2] [bun test options…]`.
// ONCE specs cannot differ by OS, GPU or window system, so one leg runs them and the others pass
// --skip-once. timings.json balances --shard.

import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { appendFileSync, mkdirSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import "./src/artifacts";

export const ONCE = [
  "css-intrinsic",
  "css-motion",
  "css-sizing",
  "dom-globals",
  "iframe",
  "perf-advice",
  "resize-observer",
];

const SERIAL = new Set([
  // Feature builds temporarily replace the dev host. Only layer-picture builds the surface example in parallel.
  "aot",
  "devtools-optout",
  "devtools-startup",
  "embed",
  "gpu-shader",
  "indexeddb-disk",
  "intl",
  "launch-packaged",
  "native-identity",
  "package",
  "startup-errors",
  "surface",
  "svelte-window",
  "text-rendering",
  // System clipboard, foreground windows and host process lifetime.
  "backdrop",
  "beforeinput",
  "clipboard",
  "color-picker",
  "context-menu",
  "context-menu-reuse",
  "editor",
  "event-order",
  "fullscreen",
  "lightbox",
  "orphan",
  "overlay",
  "popout-menu",
  "power",
  // On Wayland, a focus change can restore the old size during a resize.
  "pinch",
  "resize-offscreen-flex",
  "select",
  "selection",
  "showcase-features",
  "window-controls",
  // Measure playback against the device clock without competing hosts.
  "media",
  "sticker",
  // Already launches up to four hosts concurrently.
  "std",
]);

if (process.platform === "linux") {
  // Sway destroys the calendar's native popup when another host activates between pointer presses.
  SERIAL.add("date-input");
  // The fluid simulation can monopolize software Vulkan during the frame timing sample.
  SERIAL.add("isolator");
  // A second lavapipe host competes for the delivery budget of the awaited reads.
  SERIAL.add("indexeddb");
  // A focus change can restore the old Wayland size during resizeTo() or a pinchResize.
  SERIAL.add("window-geometry");
  SERIAL.add("touch");
}

// Keep the heavy offscreen Metal renders from competing on the macOS runner.
if (process.platform === "darwin") {
  // The frame timing sample otherwise overlaps the fluid simulation's Metal workload.
  SERIAL.add("isolator");
  SERIAL.add("shader-noise");
  SERIAL.add("shader-noise-2");
  SERIAL.add("shader-sample");
  SERIAL.add("shader-sample-2");
  SERIAL.add("text-jitter");
}

const args = process.argv.slice(2);
const skipOnce = args.includes("--skip-once");
const onlyOnce = args.includes("--only-once");
const rest: string[] = [];
let parallel: string | undefined;
for (let i = 0; i < args.length; i++) {
  const arg = args[i]!;
  if (arg === "--parallel") {
    parallel = /^\d+$/.test(args[i + 1] ?? "") ? `--parallel=${args[++i]}` : "--parallel=2";
  } else if (arg.startsWith("--parallel=")) parallel = arg;
  else if (arg !== "--skip-once" && arg !== "--only-once") rest.push(arg);
}

const specs = readdirSync(join(import.meta.dir, "specs"))
  .filter((f) => f.endsWith(".spec.ts"))
  .map((f) => f.slice(0, -".spec.ts".length));
const unknown = [...ONCE, ...SERIAL].filter((name) => !specs.includes(name));
if (unknown.length) {
  console.error(`ci.ts names specs that do not exist: ${unknown.join(", ")}`);
  process.exit(1);
}

const selected = specs
  .filter((name) => (skipOnce ? !ONCE.includes(name) : onlyOnce ? ONCE.includes(name) : true))
  .sort();

const defaults = ["test", "--timeout", "30000", "--max-concurrency", "4", "--timings", "timings.json"];
const summary = process.env.GITHUB_STEP_SUMMARY;
const failed: string[] = [];

async function run(names: string[], options: string[] = []) {
  if (!names.length) return;
  const files = names.map((name) => `./specs/${name}.spec.ts`);
  const child = spawn(process.execPath, [...defaults, ...rest, ...options, ...files], {
    windowsHide: true,
    cwd: import.meta.dir,
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, SK_TEST_ARTIFACTS_READY: "1" },
  });
  child.stdout.pipe(process.stdout, { end: false });
  // Fast-fail exceptions bypass the host's unhandled exception filter.
  const dumps = process.env.SK_TEST_WER_DIR;
  const key =
    dumps && child.pid && process.platform === "win32" && process.env.GITHUB_ACTIONS === "true"
      ? "HKLM\\SOFTWARE\\Microsoft\\Windows\\Windows Error Reporting\\LocalDumps\\sk-app-sktest-" + child.pid + ".exe"
      : null;
  if (key && dumps) {
    mkdirSync(dumps, { recursive: true });
    execFileSync("reg.exe", ["add", key, "/v", "DumpFolder", "/t", "REG_EXPAND_SZ", "/d", dumps, "/f"], {
      windowsHide: true,
    });
  }
  const failures = new Map<string, string>();
  if (child.stderr) {
    let file = "";
    createInterface({ input: child.stderr }).on("line", (line) => {
      process.stderr.write(line + "\n");
      const text = Bun.stripANSI(line);
      if (text.startsWith("::group::")) file = text.slice("::group::".length) + " ";
      if (text.startsWith("::endgroup::")) file = "";
      // Bun repeats the failures without their file names at the end of each run.
      if (text.startsWith("(fail) ") && !failures.has(text)) failures.set(text, file + text.slice(7));
    });
  }
  await once(child, "close");
  if (key) execFileSync("reg.exe", ["delete", key, "/f"], { windowsHide: true });
  if (child.exitCode !== 0) {
    process.exitCode = child.exitCode ?? 1;
    const phase = options.length ? "Parallel" : "Serial";
    if (!failures.size) failed.push(`${phase} · bun test exited with ${child.signalCode ?? child.exitCode}`);
    for (const test of failures.values()) failed.push(`${phase} · ${test}`);
  }
}

if (parallel) {
  await run(
    selected.filter((name) => !SERIAL.has(name)),
    [parallel, "--no-isolate"],
  );
  await run(selected.filter((name) => SERIAL.has(name)));
} else {
  await run(selected);
}

if (failed.length) {
  const report = `Failed E2E tests\n${failed.join("\n")}`;
  console.error(`\n${report}`);
  if (summary) appendFileSync(summary, `<pre>${Bun.escapeHTML(report)}</pre>\n`);
}
