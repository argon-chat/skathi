// The specs as CI runs them: `bun ci.ts [--skip-once] [--only-once] [--skip-templates] [--parallel=2]
// [bun test options…]`.
// ONCE specs cannot differ by OS, GPU or window system, so one leg runs them and the others pass
// --skip-once. TEMPLATES specs run when the gallery's pin changed. timings/ balances --shard.

import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { appendFileSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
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

/** They drive the gallery apps in `templates/`. */
const TEMPLATES = [
  "chip8-template",
  "draw-export",
  "draw-journal",
  "draw-template",
  "fluidsim-template",
  "git-template",
  "player-template",
  "rv32-template",
  "sequencer-template",
  "weather-template",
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
  "menu-level",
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
const skipTemplates = args.includes("--skip-templates");
const rest: string[] = [];
let parallel: string | undefined;
for (let i = 0; i < args.length; i++) {
  const arg = args[i]!;
  if (arg === "--parallel") {
    parallel = /^\d+$/.test(args[i + 1] ?? "") ? `--parallel=${args[++i]}` : "--parallel=2";
  } else if (arg.startsWith("--parallel=")) parallel = arg;
  else if (!["--skip-once", "--only-once", "--skip-templates"].includes(arg)) rest.push(arg);
}

const specs = readdirSync(join(import.meta.dir, "specs"))
  .filter((f) => f.endsWith(".spec.ts"))
  .map((f) => f.slice(0, -".spec.ts".length));
const unknown = [...ONCE, ...TEMPLATES, ...SERIAL].filter((name) => !specs.includes(name));
if (unknown.length) {
  console.error(`ci.ts names specs that do not exist: ${unknown.join(", ")}`);
  process.exit(1);
}

const selected = specs
  .filter((name) => (skipOnce ? !ONCE.includes(name) : onlyOnce ? ONCE.includes(name) : true))
  .filter((name) => !skipTemplates || !TEMPLATES.includes(name))
  .sort();

const defaults = [
  "test",
  "--timeout",
  "30000",
  "--max-concurrency",
  "4",
  "--timings",
  `timings/${process.platform}.json`,
];
const summary = process.env.GITHUB_STEP_SUMMARY;
const failed: string[] = [];
const flaky: { spec: string; tests: string[]; log: string[] }[] = [];

interface Outcome {
  ok: boolean;
  /** Spec name to the failing tests bun named, or the annotations it left when it named none. */
  failing: Map<string, string[]>;
  logs: Map<string, string[]>;
  exit: string;
}

const specOf = (text: string) => /([\w.-]+)\.spec\.ts/.exec(text)?.[1];

async function run(names: string[], options: string[] = []): Promise<Outcome> {
  const outcome: Outcome = { ok: true, failing: new Map(), logs: new Map(), exit: "0" };
  if (!names.length) return outcome;
  const files = names.map((name) => `./specs/${name}.spec.ts`);
  const child = spawn(process.execPath, [...defaults, ...options, ...files], {
    windowsHide: true,
    cwd: import.meta.dir,
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, SK_TEST_ARTIFACTS_READY: "1" },
  });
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
  const named = new Set<string>();
  const annotated = new Map<string, string[]>();
  const watch = (stream: NodeJS.ReadableStream, out: NodeJS.WritableStream) => {
    let spec = "";
    createInterface({ input: stream }).on("line", (line) => {
      out.write(line + "\n");
      const text = Bun.stripANSI(line);
      if (text.startsWith("::group::") || /^\S+\.spec\.ts:$/.test(text)) spec = specOf(text) ?? "";
      else if (text.startsWith("::endgroup::")) spec = "";
      else if (spec) {
        const log = outcome.logs.get(spec) ?? [];
        log.push(text);
        outcome.logs.set(spec, log);
      }
      // Bun repeats the failures without their file names at the end of each run.
      if (text.startsWith("(fail) ") && spec && !named.has(text)) {
        named.add(text);
        outcome.failing.set(spec, [...(outcome.failing.get(spec) ?? []), text.slice(7)]);
      }
      // A parallel run can exit 1 reporting 0 fail; its `::error` annotation still names the file.
      const error = /^::error file=([^,]+),line=(\d+)[^:]*::(.*)$/.exec(text);
      const from = error && specOf(error[1]!);
      if (error && from) annotated.set(from, [...(annotated.get(from) ?? []), `line ${error[2]}: ${error[3]}`]);
    });
  };
  watch(child.stdout, process.stdout);
  watch(child.stderr, process.stderr);
  await once(child, "close");
  if (key) execFileSync("reg.exe", ["delete", key, "/f"], { windowsHide: true });
  if (child.exitCode !== 0) {
    outcome.ok = false;
    outcome.exit = String(child.signalCode ?? child.exitCode);
    for (const [spec, notes] of annotated) if (!outcome.failing.has(spec)) outcome.failing.set(spec, notes);
  }
  return outcome;
}

/** A failed file runs once more without the parallel run: passing then marks it flaky, failing again fails the run. */
async function phase(label: string, names: string[], options: string[]) {
  const first = await run(names, [...rest, ...options]);
  if (first.ok) return;
  if (!first.failing.size) {
    process.exitCode = 1;
    failed.push(`${label} · bun test exited with ${first.exit} and named no failing spec`);
    return;
  }
  const again = [...first.failing.keys()];
  console.error(`\nRetrying ${again.length} failed spec file(s): ${again.join(", ")}`);
  const retry = await run(
    again,
    rest.filter((arg) => !arg.startsWith("--shard")),
  );
  for (const spec of again) {
    const still = retry.failing.get(spec);
    if (!retry.ok && (still || !retry.failing.size)) {
      process.exitCode = 1;
      for (const test of still ?? first.failing.get(spec)!) failed.push(`${label} · ${spec}: ${test}`);
    } else {
      flaky.push({ spec, tests: first.failing.get(spec)!, log: (first.logs.get(spec) ?? []).slice(-80) });
    }
  }
}

if (parallel) {
  await phase(
    "Parallel",
    selected.filter((name) => !SERIAL.has(name)),
    [parallel, "--no-isolate"],
  );
  await phase(
    "Serial",
    selected.filter((name) => SERIAL.has(name)),
    [],
  );
} else {
  await phase("Serial", selected, []);
}

const leg = process.env.SK_CI_LEG ?? `${process.platform} ${process.arch}`;
if (flaky.length) {
  const lines = flaky.flatMap((f) => f.tests.map((t) => `${f.spec}: ${t}`));
  console.error(`\nFlaky (failed, then passed on a retry)\n${lines.join("\n")}`);
  for (const line of lines) console.log(`::warning title=Flaky spec::${line}`);
  if (summary)
    appendFileSync(
      summary,
      `<pre>${Bun.escapeHTML(`Flaky (failed, then passed on a retry)\n${lines.join("\n")}`)}</pre>\n`,
    );
  reportFlaky(lines);
}
if (failed.length) {
  const report = `Failed E2E tests\n${failed.join("\n")}`;
  console.error(`\n${report}`);
  if (summary) appendFileSync(summary, `<pre>${Bun.escapeHTML(report)}</pre>\n`);
}

/** Adds a comment to the open "Flaky specs" issue, creating it first if there is none. */
function reportFlaky(lines: string[]) {
  const repo = process.env.GITHUB_REPOSITORY;
  if (!repo || !process.env.GH_TOKEN) return;
  const gh = (...args: string[]) => execFileSync("gh", ["-R", repo, ...args], { encoding: "utf8", windowsHide: true });
  const url = `${process.env.GITHUB_SERVER_URL}/${repo}/actions/runs/${process.env.GITHUB_RUN_ID}`;
  const body = [
    `**${leg}** · [run](${url}) · \`${process.env.GITHUB_HEAD_REF || process.env.GITHUB_REF_NAME}\``,
    "",
    ...lines.map((line) => `- ${line}`),
    ...flaky.map(
      (f) =>
        `\n<details><summary>${f.spec}: first failure</summary>\n\n\`\`\`\`\n${f.log.join("\n")}\n\`\`\`\`\n</details>`,
    ),
  ].join("\n");
  const file = join(import.meta.dir, ".sk-test", "flaky-comment.md");
  try {
    mkdirSync(join(import.meta.dir, ".sk-test"), { recursive: true });
    writeFileSync(file, body);
    const title = "Flaky specs";
    const open = JSON.parse(
      gh("issue", "list", "--state", "open", "--search", `"${title}" in:title`, "--json", "number,title"),
    ) as {
      number: number;
      title: string;
    }[];
    const issue =
      open.find((i) => i.title === title)?.number ??
      Number(
        /\/issues\/(\d+)/.exec(
          gh(
            "issue",
            "create",
            "--title",
            title,
            "--body",
            "Specs that failed in CI and passed when their file ran again. Each comment is one CI run.",
          ),
        )?.[1],
      );
    gh("issue", "comment", String(issue), "--body-file", file);
  } catch (e) {
    console.error(
      `Could not report the flaky specs to the "Flaky specs" issue: ${e instanceof Error ? e.message : String(e)}`,
    );
  }
}
