import { appendFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { loadPin, verifyCompilerInfo } from "../aot/toolchain";
import { currentPlatform, hostsFor } from "../../packages/cli/cli/platform";
import { repoSkAot } from "../../packages/cli/aot/native";
import { generate } from "./generate";
import { checkout, test262, type Variant } from "./test262";

const root = resolve(import.meta.dir, "../..");
const referenceOption =
  process.platform === "darwin" ? "references=wide" : process.platform === "linux" ? "image-form=absolute" : null;
const target = hostsFor(currentPlatform()).triple;
const compiler = resolve(process.env.SK_AOT_COMPILER ?? repoSkAot(root));
const cache = join(root, ".sk-test-artifacts");

export function buildMiniProbe(release: boolean, features: "mini" | "gc-profile" = "mini"): string {
  const cargo = Bun.spawnSync(
    [
      "cargo",
      "build",
      "--locked",
      "--target",
      target,
      "--profile",
      release ? "release" : "test",
      "-p",
      "sk-mini-runtime",
      "--features",
      features,
      "--example",
      "mini-probe",
      "--message-format=json-render-diagnostics",
    ],
    { cwd: root, stderr: "inherit", maxBuffer: 64 * 1024 * 1024 },
  );
  if (!cargo.success) throw Error("Unable to build mini-probe");
  for (const line of cargo.stdout.toString().trim().split("\n")) {
    const artifact: unknown = JSON.parse(line);
    if (
      artifact &&
      typeof artifact === "object" &&
      "executable" in artifact &&
      typeof artifact.executable === "string" &&
      artifact.executable.endsWith(process.platform === "win32" ? "mini-probe.exe" : "/mini-probe")
    )
      return artifact.executable;
  }
  throw Error("Cargo did not report the mini-probe executable");
}

type Trial = Extract<Variant, { source: string }> & { count?: number };
type Output = { value: string } | { error: string };

async function run(cwd: string, cmd: string[], timeout: number, checkRejections = false): Promise<Output> {
  const child = Bun.spawn(cmd, { cwd, stdout: "pipe", stderr: "pipe", stdin: "ignore" });
  let expired = false;
  const timer = setTimeout(() => {
    expired = true;
    child.kill("SIGKILL");
  }, timeout);
  try {
    const [exit, stdout, stderr] = await Promise.all([
      child.exited,
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
    ]);
    if (expired) return { error: "timeout after " + timeout + "ms" };
    if (exit !== 0 || child.signalCode) {
      const code = child.signalCode ?? "0x" + (exit >>> 0).toString(16);
      return { error: String(code) + " " + (stderr || stdout).trim().slice(-3000) };
    }
    // sk-aot reports unhandled rejections on stderr even when the entry succeeds.
    if (checkRejections && /^\[js:unhandled-rejection\]/m.test(stderr))
      return { error: "Test262: unhandled promise rejection\n" + stderr.trim().slice(-3000) };
    return { value: stdout.trimEnd() };
  } finally {
    clearTimeout(timer);
  }
}

function probe(output: Output, jsc: boolean, count?: number): string[] | { error: string } {
  if ("error" in output) return output;
  const prefix = jsc ? "aot_active=true probe=" : "";
  if (!output.value.startsWith(prefix)) return { error: "Missing active JSC AOT probe" };
  const text = output.value.slice(prefix.length);
  if (count === undefined) {
    if (text === "pass") return [];
    return { error: text.startsWith("Test262:") ? text : "Missing Test262 completion marker" };
  }
  try {
    const trace: unknown = JSON.parse(text);
    if (Array.isArray(trace) && trace.length === count && trace.every((v: unknown) => typeof v === "string"))
      return trace;
  } catch {
    return { error: "Invalid JSON probe" };
  }
  return { error: "Expected " + count + " string results" };
}

export function compare(jsc: Output, mini: Output, count?: number, bun?: Output) {
  const expected = probe(jsc, true, count);
  const actual = probe(mini, false, count);
  const control = bun && probe(bun, false, count);
  if ("error" in expected || "error" in actual || (control && "error" in control)) {
    const errors = {
      ...("error" in expected && { jsc: expected.error }),
      ...("error" in actual && { mini: actual.error }),
      ...(control && "error" in control && { bun: control.error }),
    };
    return { status: Object.keys(errors).join("+"), ...errors };
  }
  const differences = expected.flatMap((value, index) =>
    value === actual[index] && (!control || value === control[index])
      ? []
      : [{ index, jsc: value, mini: actual[index], bun: control?.[index] }],
  );
  return differences.length ? { status: "mismatch", differences } : { status: "pass" };
}

export async function execute(dir: string, trial: Trial, mini: string, timeout: number) {
  const entry = trial.count === undefined ? "entry.cjs" : "entry.js";
  writeFileSync(join(dir, entry), trial.source);
  const built = await run(dir, [compiler, "compile", entry, "entry.ir", "entry.image"], timeout);
  if ("error" in built) return { status: "compile", error: built.error };
  if (referenceOption) {
    // JSC requires wide references on macOS and fixed-address code on Linux.
    const reference = await run(
      dir,
      [compiler, "compile", entry, "reference.ir", "reference.image", "--option", referenceOption],
      timeout,
    );
    if ("error" in reference) return { status: "jsc", jsc: reference.error };
  }
  const [reference, candidate, control] = await Promise.all([
    run(dir, [compiler, "run", referenceOption ? "reference.image" : "entry.image"], timeout, trial.async),
    run(dir, trial.async ? [mini, "--test262-async"] : [mini], timeout),
    trial.count === undefined
      ? undefined
      : run(
          dir,
          [process.execPath, "-e", 'require("./entry.js"); process.stdout.write(globalThis.__sk_aot_probe)'],
          timeout,
        ),
  ]);
  return compare(reference, candidate, trial.count, control);
}

export function* generated(seed: number, count: number): Generator<Trial> {
  while (count > 0) {
    const n = Math.min(count, 256);
    yield { id: "generated --seed " + seed + " --cases " + n, source: generate(seed, n), count: n };
    count -= n;
    seed = (seed + 1) >>> 0;
  }
}

function integer(name: string, value: string, min: number, max: number) {
  const n = Number(value);
  if (!value.trim() || !Number.isInteger(n) || n < min || n > max) throw Error("Invalid --" + name + " " + value);
  return n;
}

async function main() {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: {
      suite: { type: "string", default: "all" },
      seed: { type: "string", default: "1" },
      cases: { type: "string", default: "1024" },
      jobs: { type: "string", default: "4" },
      timeout: { type: "string", default: "30000" },
      async: { type: "boolean" },
      release: { type: "boolean" },
      help: { type: "boolean" },
    },
  });
  if (values.help) {
    console.log(
      [
        "bun run test:mini [--suite all|generated|test262|expanded] [--async] [--seed 1] [--cases 1024] [--jobs 4] [--timeout 30000] [--release]",
        "  Windows x64, Linux x64 or macOS arm64. Set SK_AOT_COMPILER to the SDK's sk-aot or build it in tools/sk-aot. Timeout is per process in ms.",
        "  Each batch of up to 256 generated cases uses the next unsigned 32-bit seed.",
        "  Compares Mini and JSC on the same source, plus uncompiled Bun for generated cases.",
        "  The first Test262 run fetches a pinned checkout. Set TEST262_DIR to reuse a trusted local copy.",
        "  Pass globs relative to test/built-ins instead of the smoke set, e.g. --suite test262 'Array/prototype/at/*.js'.",
        "  --suite expanded runs the smoke set and 210 additional Test262 files, including language tests.",
        "  --async requires $DONE and no unhandled rejections by the end of the microtask checkpoint. Timers are unavailable.",
        "  Checks Test262 as AOT CommonJS entries. Global Script bindings differ. Skips are reported.",
      ].join("\n"),
    );
    return;
  }
  if (
    !["all", "generated", "test262", "expanded"].includes(values.suite) ||
    (positionals.length && !["all", "test262"].includes(values.suite))
  )
    throw Error("Choose --suite all, generated, test262 or expanded. Use globs with all or test262.");
  const jobs = integer("jobs", values.jobs, 1, 32);
  const timeout = integer("timeout", values.timeout, 1, 2 ** 31 - 1);
  const seed = integer("seed", values.seed, 0, 0xffffffff);
  const count = integer("cases", values.cases, 1, 0xffffffff);
  const info = Bun.spawnSync([compiler, "info"], { stderr: "inherit" });
  if (!info.success) throw Error("Set SK_AOT_COMPILER to the SDK's sk-aot");
  verifyCompilerInfo(JSON.parse(info.stdout.toString()), loadPin());
  const mini = buildMiniProbe(!!values.release);
  mkdirSync(cache, { recursive: true });
  const corpus = values.suite === "generated" ? undefined : checkout(cache);
  if (corpus) console.log("Test262 AOT " + corpus);
  const dir = mkdtempSync(join(cache, "mini-parity-"));
  const report = join(dir, "results.jsonl");
  console.log("Results " + report);

  function* trials(): Generator<Variant | Trial> {
    if (values.suite === "generated" || values.suite === "all") yield* generated(seed, count);
    if (corpus) yield* test262(corpus, positionals, values.suite === "expanded", values.async);
  }

  const queue = trials();
  const totals = new Map<string, number>();
  function add(name: string, count = 1) {
    if (count) totals.set(name, (totals.get(name) ?? 0) + count);
  }
  let serial = 0;
  let checked = 0;
  let failed = false;
  async function worker() {
    for (;;) {
      const next = queue.next();
      if (next.done) return;
      const { id } = next.value;
      if ("skip" in next.value) {
        const status = "skip " + next.value.skip;
        add("Test262 files " + status);
        appendFileSync(report, JSON.stringify({ id, status }) + "\n");
        continue;
      }
      const trial: Trial = next.value;
      const n = trial.count ?? 1;
      const work = join(dir, String(++serial));
      mkdirSync(work);
      const result = await execute(work, trial, mini, timeout);
      const status = result.status;
      if (trial.count === undefined) {
        checked++;
        add("Test262 variants " + status);
      } else {
        const mismatches = "differences" in result ? (result.differences?.length ?? 0) : 0;
        if (mismatches) add("generated pass", n - mismatches);
        add("generated " + status, mismatches || n);
      }
      if (status !== "pass") {
        failed = true;
        console.error(id, JSON.stringify(result).slice(0, 400));
      }
      const source = status === "pass" ? undefined : work + (trial.count === undefined ? ".cjs" : ".js");
      if (source) writeFileSync(source, trial.source);
      appendFileSync(report, JSON.stringify({ id, count: n, source, ...result }) + "\n");
      rmSync(work, { recursive: true });
    }
  }
  await Promise.all(Array.from({ length: jobs }, worker));
  console.log(Object.fromEntries(totals));
  if (values.suite !== "generated" && !checked) throw Error("No runnable Test262 cases selected");
  if (failed) process.exitCode = 1;
}

if (import.meta.main) await main();
