// redslangc's WGSL translations, kept between runs: DXC takes seconds for what never changes until the shader,
// the pipeline layout or the compiler does.

import { mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { gunzipSync, gzipSync } from "node:zlib";
import { cacheRoot } from "../../cli/host";
import { isRecord, sha256 } from "../common/text";
import { compilerStamp } from "../redslangc";
import { compilerId } from "./library";
import { redslangc, type RunResult } from "./reflection";

/** What the kept translations may take on disk; the ones unused for longest go first. */
const LIMIT = 256 * 1024 * 1024;

/** `<cache>/skathi/shaders`, beside the workloads. */
export const codegenCacheRoot = (): string => join(dirname(cacheRoot()), "shaders");

function entryPath(compiler: string, codegen: object): string {
  const id = [compilerId(compiler), compilerStamp(compiler), process.env.REDSLANG_DXC ?? "", JSON.stringify(codegen)];
  return join(codegenCacheRoot(), `${sha256(JSON.stringify(id))}.gz`);
}

/** What `codegen` came to when it was last run, or null. */
export function keptCodegen(compiler: string, codegen: object): Record<string, unknown> | null {
  return readEntry(entryPath(compiler, codegen));
}

function readEntry(path: string): Record<string, unknown> | null {
  try {
    const out: unknown = JSON.parse(gunzipSync(readFileSync(path)).toString());
    const now = new Date();
    utimesSync(path, now, now);
    return isRecord(out) ? out : null;
  } catch {
    return null;
  }
}

let pruned = false;

function keep(path: string, out: Record<string, unknown>): void {
  try {
    mkdirSync(dirname(path), { recursive: true });
    if (!pruned) prune(dirname(path));
    pruned = true;
    const partial = `${path}.${process.pid}`;
    writeFileSync(partial, gzipSync(JSON.stringify(out), { level: 1 }));
    renameSync(partial, path);
  } catch {
    // A full or read-only disk only costs the next run its time.
  }
}

export function prune(dir: string, limit = LIMIT): void {
  const entries = readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    const s = statSync(path, { throwIfNoEntry: false });
    return s?.isFile() ? [{ path, size: s.size, used: s.mtimeMs }] : [];
  });
  let total = entries.reduce((sum, e) => sum + e.size, 0);
  for (const e of entries.sort((a, b) => a.used - b.used)) {
    if (total <= limit) break;
    rmSync(e.path, { force: true });
    total -= e.size;
  }
}

/** Runs a `codegen` request, or answers it from the last run. `idle` leaves the processor to the app being developed. */
export async function runCodegen(
  compiler: string,
  codegen: object,
  idle = false,
): Promise<Pick<RunResult, "codegen" | "diagnostics">> {
  const path = entryPath(compiler, codegen);
  const kept = readEntry(path);
  if (kept) return { codegen: kept, diagnostics: "" };
  const result = await redslangc(compiler, { codegen }, idle);
  const out = result.codegen;
  // A backend that is unavailable now, such as DXIL without a DXC, may be there on the next run.
  if (isRecord(out) && out.ok === true && !Object.keys(isRecord(out.unavailable) ? out.unavailable : {}).length) {
    keep(path, out);
  }
  return result;
}
