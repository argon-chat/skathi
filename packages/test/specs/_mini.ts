import { cpSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { create } from "../../cli/cli/create";
import { build as buildApp } from "./_mini-app";
export { miniWorkDir } from "./_mini-app";

const fixtures = join(import.meta.dir, "../fixtures/mini");

function fixture(work: string, name: string) {
  const src = join(fixtures, name, "src");
  const template = existsSync(join(src, "App.svelte")) ? "svelte" : "minimal";
  const target = join(work, "source", name);
  create(target, { name, template, platforms: ["windows"], agents: "none" });
  cpSync(src, join(target, "src"), { recursive: true });
  return target;
}

export function build(work: string, name: string, target = fixture(work, name)) {
  return buildApp(work, name, target);
}

export function sequencer(work: string) {
  const dir = join(work, "sequencer");
  create(dir, { name: "sequencer", template: "sequencer", platforms: ["windows"], agents: "none" });
  return dir;
}

const counters = [
  "timers",
  "collections",
  "live",
  "hostObjects",
  "buffers",
  "callbacks",
  "gcMicros",
  "maxPauseMicros",
  "reclaimed",
  "slots",
  "peakSlots",
  "minorCollections",
  "fullCollections",
  "audioMajors",
  "safepointCollections",
  "scannedRoots",
  "possibleRoots",
  "minorMicros",
  "fullMicros",
  "p99PauseMicros",
  "markSlices",
  "incrementalCollections",
  "rescanWrites",
  "typedBytes",
  "staticStrings",
  "staticBytes",
] as const;

export type Snapshot = Record<(typeof counters)[number], number> & {
  labels: string[];
  marking: boolean;
  peak: number;
};

export type WindowFrame = {
  labels: string[];
  effects: number;
  rows: { classes: string[] }[];
};

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function strings(items: unknown): items is string[] {
  return Array.isArray(items) && items.every((item) => typeof item === "string");
}

function snapshot(frame: unknown): frame is Snapshot {
  return (
    record(frame) &&
    strings(frame.labels) &&
    Number.isFinite(frame.peak) &&
    typeof frame.marking === "boolean" &&
    counters.every((name) => Number.isSafeInteger(frame[name]))
  );
}

function windowFrame(frame: unknown): frame is WindowFrame {
  return (
    record(frame) &&
    strings(frame.labels) &&
    Number.isSafeInteger(frame.effects) &&
    Array.isArray(frame.rows) &&
    frame.rows.every((row: unknown) => record(row) && strings(row.classes))
  );
}

type Env = Record<string, string>;

async function run<T>(
  exe: string,
  mode: "--inspect" | "--check",
  actions: string[],
  read: (value: unknown) => value is T,
  options: Env,
) {
  const env: NodeJS.ProcessEnv = { ...process.env, SK_AUDIO_SILENT: "1" };
  for (const key of Object.keys(env)) {
    if (key.startsWith("SK_GC_") || key === "SK_REAL_CLOCK" || key === "SK_TEST_STORE") delete env[key];
  }
  const proc = Bun.spawn([exe, mode, ...actions], {
    cwd: dirname(exe),
    env: { ...env, ...options },
    windowsHide: true,
    stdout: "pipe",
    stderr: "pipe",
    timeout: 120_000,
  });
  const [exit, output, errors] = await Promise.all([
    proc.exited,
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
  ]);
  if (exit !== 0) throw new Error(`${exe} ${mode} exited ${exit}\n${errors.slice(-2200)}`);
  const frames = output
    .trim()
    .split(/\r?\n/)
    .map((line, i) => {
      const data: unknown = JSON.parse(line);
      if (!read(data)) throw new Error(`${exe} returned an invalid frame at ${i}\n${line.slice(0, 800)}`);
      return data;
    });
  if (frames.length !== actions.length + 1)
    throw new Error(`${exe} returned ${frames.length} frames for ${actions.length} actions`);
  return frames;
}

export const inspect = (exe: string, actions: string[], env: Env = {}) => run(exe, "--inspect", actions, snapshot, env);
export const check = (exe: string, actions: string[], env: Env = {}) => run(exe, "--check", actions, windowFrame, env);
