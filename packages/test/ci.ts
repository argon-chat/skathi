// The specs as CI runs them: `bun ci.ts [--skip-once] [--only-once] [--parallel=2] [bun test options…]`.
// ONCE specs cannot differ by OS, GPU or window system, so one leg runs them and the others pass
// --skip-once. timings.json balances --shard.

import { spawnSync } from "node:child_process";
import { readdirSync } from "node:fs";
import { join } from "node:path";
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
  "select",
  "selection",
  "showcase-features",
  "window-controls",
  // Already launches up to four hosts concurrently.
  "std",
]);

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
function run(names: string[], options: string[] = []) {
  if (!names.length) return;
  const files = names.map((name) => `./specs/${name}.spec.ts`);
  const result = spawnSync(process.execPath, [...defaults, ...rest, ...options, ...files], {
    cwd: import.meta.dir,
    stdio: "inherit",
    env: { ...process.env, SK_TEST_ARTIFACTS_READY: "1" },
  });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exitCode = result.status ?? 1;
}

if (parallel) {
  run(
    selected.filter((name) => !SERIAL.has(name)),
    [parallel, "--no-isolate"],
  );
  run(selected.filter((name) => SERIAL.has(name)));
} else {
  run(selected);
}
