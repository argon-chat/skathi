// The specs as CI runs them: `bun ci.ts [--skip-once] [--only-once] [bun test options…]`.
// ONCE specs cannot differ by OS, GPU or window system, so one leg runs them and the others pass
// --skip-once. timings.json balances --shard.

import { spawnSync } from "node:child_process";
import { readdirSync } from "node:fs";
import { join } from "node:path";

export const ONCE = [
  "css-intrinsic",
  "css-motion",
  "css-sizing",
  "dom-globals",
  "iframe",
  "perf-advice",
  "resize-observer",
];

const args = process.argv.slice(2);
const skipOnce = args.includes("--skip-once");
const onlyOnce = args.includes("--only-once");
const rest = args.filter((a) => a !== "--skip-once" && a !== "--only-once");

const specs = readdirSync(join(import.meta.dir, "specs"))
  .filter((f) => f.endsWith(".spec.ts"))
  .map((f) => f.slice(0, -".spec.ts".length));
const unknown = ONCE.filter((name) => !specs.includes(name));
if (unknown.length) {
  console.error(`ci.ts: ONCE names specs that do not exist: ${unknown.join(", ")}`);
  process.exit(1);
}

const files = specs
  .filter((name) => (skipOnce ? !ONCE.includes(name) : onlyOnce ? ONCE.includes(name) : true))
  .sort()
  .map((name) => `./specs/${name}.spec.ts`);

const run = spawnSync(
  process.execPath,
  ["test", "--timeout", "30000", "--max-concurrency", "4", "--timings", "timings.json", ...rest, ...files],
  { cwd: import.meta.dir, stdio: "inherit" },
);
process.exit(run.status ?? 1);
