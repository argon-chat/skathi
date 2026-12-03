#!/usr/bin/env bun
// skathi-sentry upload: sends the bundle and source map `sk publish` wrote to symbols/ to Sentry, by debug ID.

import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { parseArgs } from "node:util";

const USAGE = `Usage: skathi-sentry upload [symbols-dir] [--release <name>] [--dist <dist>]

Uploads app.prod.js and its source map from the symbols folder sk publish writes (default:
dist/release/.sk/symbols beside sk.config.json), creates the release and finalizes it. The
distribution defaults to the build the app reports, from the manifest.

sk.config.json:  "sentry": { "url": "https://sentry.io/", "org": "<org>", "project": "<project>" }
Environment:     SENTRY_AUTH_TOKEN (required); SENTRY_ORG, SENTRY_PROJECT, SENTRY_URL override the config.
Needs @sentry/cli in the app's devDependencies, or sentry-cli on PATH.`;

class UsageError extends Error {}

interface SymbolsFile {
  path: string;
  url: string;
  debugId: string;
  sourceMap: string | null;
}

interface Manifest {
  app: { name: string; version: string; build: string | undefined };
  files: SymbolsFile[];
}

function readJson(path: string): unknown {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch (e) {
    throw new UsageError(`${path} is not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
  }
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): string | undefined => (typeof v === "string" && v ? v : undefined);

function readManifest(dir: string): Manifest {
  const path = join(dir, "manifest.json");
  if (!existsSync(path))
    throw new UsageError(`${dir} has no manifest.json. Run sk publish first, or pass the symbols folder it wrote.`);
  const raw = readJson(path);
  if (!isObject(raw) || raw["schema"] !== "skathi.symbols" || raw["version"] !== 1)
    throw new UsageError(`${path} is not a Skathi symbols manifest this tool reads; update @skathi-native/sentry.`);
  const app = raw["app"];
  const files = raw["files"];
  if (!isObject(app) || !str(app["name"]) || !str(app["version"]) || !Array.isArray(files))
    throw new UsageError(`${path} has no app name, version or files.`);
  return {
    app: { name: String(app["name"]), version: String(app["version"]), build: str(app["build"]) },
    files: files.filter(isObject).flatMap((f) => {
      const path = str(f["path"]);
      const url = str(f["url"]);
      const debugId = str(f["debugId"]);
      return path && url && debugId ? [{ path, url, debugId, sourceMap: str(f["sourceMap"]) ?? null }] : [];
    }),
  };
}

function findAppRoot(from: string): string | undefined {
  for (let dir = resolve(from); ; dir = dirname(dir)) {
    if (existsSync(join(dir, "sk.config.json"))) return dir;
    if (dirname(dir) === dir) return undefined;
  }
}

function sentryCli(appRoot: string): string {
  try {
    const mod: unknown = createRequire(join(appRoot, "package.json"))("@sentry/cli");
    const cli = isObject(mod) ? mod["SentryCli"] : undefined;
    const getPath = typeof cli === "function" && "getPath" in cli ? cli.getPath : undefined;
    if (typeof getPath === "function") {
      const path: unknown = getPath.call(cli);
      if (typeof path === "string" && existsSync(path)) return path;
    }
  } catch {}
  return "sentry-cli";
}

function upload(argv: string[]): void {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: { release: { type: "string" }, dist: { type: "string" }, help: { type: "boolean", short: "h" } },
  });
  if (values.help) {
    console.log(USAGE);
    return;
  }
  if (positionals.length > 1) throw new UsageError(`upload takes one symbols folder, not ${positionals.length}.`);
  const appRoot = findAppRoot(process.cwd()) ?? process.cwd();
  const dir = positionals[0] ? resolve(positionals[0]) : join(appRoot, "dist", "release", ".sk", "symbols");
  const manifest = readManifest(dir);

  const config = existsSync(join(appRoot, "sk.config.json")) ? readJson(join(appRoot, "sk.config.json")) : {};
  const sentry = isObject(config) && isObject(config["sentry"]) ? config["sentry"] : {};
  const org = process.env["SENTRY_ORG"] || str(sentry["org"]);
  const project = process.env["SENTRY_PROJECT"] || str(sentry["project"]);
  const url = process.env["SENTRY_URL"] || str(sentry["url"]);
  if (!process.env["SENTRY_AUTH_TOKEN"])
    throw new UsageError("SENTRY_AUTH_TOKEN is not set. Create an auth token in Sentry and export it.");
  if (!org || !project)
    throw new UsageError('Set "sentry": { "org", "project" } in sk.config.json, or SENTRY_ORG and SENTRY_PROJECT.');

  const files = manifest.files.filter((f) => f.sourceMap !== null);
  if (!files.length)
    throw new UsageError(`${dir} has no source map. Build with sk publish, which writes one beside app.prod.js.`);
  for (const f of files)
    for (const name of [f.path, f.sourceMap!])
      if (!existsSync(join(dir, name))) throw new UsageError(`${join(dir, name)} is missing; run sk publish again.`);

  const release = values.release ?? manifest.app.version;
  const dist = values.dist ?? manifest.app.build;
  const exe = sentryCli(appRoot);
  const env = { ...process.env, ...(url && { SENTRY_URL: url }) };
  const run = (args: string[]) => {
    console.log(`$ sentry-cli ${args.join(" ")}`);
    const r = spawnSync(exe, args, { stdio: "inherit", env });
    if (r.error)
      throw new UsageError(`Could not run sentry-cli (${r.error.message}). Add @sentry/cli to devDependencies.`);
    if (r.status !== 0) throw new UsageError(`sentry-cli ${args[0]} ${args[1]} exited with ${r.status ?? r.signal}.`);
  };
  const scope = ["--org", org, "--project", project];
  run(["releases", "new", ...scope, release]);
  // The debug ID is only in the map: sk publish keeps the shipped bytes as they are.
  run([
    "sourcemaps",
    "upload",
    ...scope,
    "--release",
    release,
    ...(dist ? ["--dist", dist] : []),
    "--debug-id-reference",
    ...files.flatMap((f) => [join(dir, f.path), join(dir, f.sourceMap!)]),
  ]);
  run(["releases", "finalize", ...scope, release]);
}

const [command, ...rest] = process.argv.slice(2);
try {
  if (command === "upload") upload(rest);
  else if (command === undefined || command === "--help" || command === "-h" || command === "help") console.log(USAGE);
  else throw new UsageError(`Unknown command "${command}".\n\n${USAGE}`);
} catch (e) {
  if (!(e instanceof UsageError)) throw e;
  console.error(`skathi-sentry: ${e.message}`);
  process.exit(1);
}
