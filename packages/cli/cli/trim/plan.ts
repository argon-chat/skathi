// `"trim": true` in sk.config.json: what `sk publish` cuts out of the executable, and what it says about it.

import { existsSync, readFileSync } from "node:fs";
import type { AssetFile } from "../assets";
import { type AppConfig, ConfigError, miniVariant } from "../config";
import { HostError, type ResolvedHost, trimTablePath } from "../host";
import type { Platform } from "../platform";
import { cutHost, deadRanges, type TrimPart, type TrimTable } from "./cut";
import { type AppScript, CODE_FILE, readUsage, type Usage } from "./usage";

export interface Trimmed {
  /** The host without the parts. */
  exe: Uint8Array;
  removed: { name: string; shown: string; bytes: number }[];
  kept: { name: string; shown: string; why: string }[];
  /** How much smaller the executable is. */
  saved: number;
}

/** Why nothing can be cut out of this host, or null. */
export function cannotTrim(host: ResolvedHost, platform: Platform, release: boolean): string | null {
  if (!release) return "sk build keeps every feature; sk publish trims";
  if (platform !== "windows") return "every feature stays: trimming works on Windows x64 only so far";
  if (miniVariant(host.info.variant)) return "Mini AOT workloads do not support trimming";
  if (host.info.devtools) return "every feature stays: a workload with devtools is not trimmed";
  if (!existsSync(trimTablePath(host)))
    return "every feature stays: this workload was not made for trimming (it has no trim.json beside it)";
  return null;
}

/** Refuses a name in "keep" or "remove" that the workload does not have. */
export function checkFeatureNames(config: AppConfig, host: ResolvedHost): void {
  const known = host.info.trim?.map((part) => part.name);
  if (!known) return;
  for (const key of ["keep", "remove"] as const) {
    const wrong = config[key].find((name) => !known.includes(name));
    if (wrong !== undefined) {
      throw new ConfigError(
        `sk.config.json "${key}": ${JSON.stringify(wrong)} is not a feature that can be removed — ${known.join(", ")}`,
      );
    }
  }
}

export interface Choice {
  removed: TrimPart[];
  kept: { part: TrimPart; why: string }[];
  /** Parts that go although the code names them. */
  forced: { part: TrimPart; why: string }[];
}

/** "keep" and "remove" of sk.config.json win over what the code shows. */
export function chooseParts(
  parts: readonly TrimPart[],
  usage: Usage,
  config: Pick<AppConfig, "keep" | "remove">,
): Choice {
  const choice: Choice = { removed: [], kept: [], forced: [] };
  const [doubt] = usage.doubts;
  for (const part of parts) {
    const use = usage.used.get(part.name);
    if (config.remove.includes(part.name)) {
      choice.removed.push(part);
      if (use) choice.forced.push({ part, why: use });
    } else if (config.keep.includes(part.name)) choice.kept.push({ part, why: '"keep" in sk.config.json' });
    else if (use) choice.kept.push({ part, why: use });
    else if (doubt) choice.kept.push({ part, why: `not sure, because of ${doubt}` });
    else choice.removed.push(part);
  }
  return choice;
}

/** A host with the table of its parts. */
export interface Trimmable {
  exe: Uint8Array;
  table: TrimTable;
}

export function openTrimmable(host: ResolvedHost): Trimmable {
  const path = trimTablePath(host);
  const exe = new Uint8Array(readFileSync(host.exe));
  const table = JSON.parse(readFileSync(path, "utf8")) as TrimTable;
  const digest = new Bun.CryptoHasher("sha256").update(exe).digest("hex");
  if (table.sha256 !== digest) {
    throw new HostError(
      `${path} was made for another build of ${host.exe} — reinstall the workload (sk workload install), ` +
        'or set "trim": false in sk.config.json',
    );
  }
  return { exe, table };
}

export interface TrimInput {
  config: AppConfig;
  host: Trimmable;
  embeddedScripts?: number;
  /** The app's bundle. */
  script: AppScript;
  assets: readonly AssetFile[];
  warn: (line: string) => void;
}

export function trimHost({ config, host, script, assets, warn, embeddedScripts }: TrimInput): Trimmed {
  const { exe: whole, table } = host;
  const files = assets.filter(({ key }) => CODE_FILE.test(key));
  const usage = readUsage(
    {
      root: config.appRoot,
      scripts: [script],
      files: files.map(({ key, path }) => ({
        name: key,
        code: readFileSync(path, /\.wasm$/i.test(key) ? "latin1" : "utf8"),
      })),
      known: new Set(files.map(({ key }) => key)),
    },
    table.parts,
  );
  const { removed, kept, forced } = chooseParts(table.parts, usage, config);
  for (const { part, why } of forced)
    warn(`"remove" in sk.config.json takes ${part.shown} out, but the app uses it: ${why}`);
  const exe = removed.length ? cutHost(whole, table, removed, embeddedScripts) : whole;
  return {
    exe,
    removed: removed.map(({ name, shown }) => ({
      name,
      shown,
      bytes: deadRanges(table, new Set([name])).reduce((n, { from, to }) => n + to - from, 0),
    })),
    kept: kept.map(({ part: { name, shown }, why }) => ({ name, shown, why })),
    saved: whole.length - exe.length,
  };
}

const mb = (n: number) => `${(n / 1e6).toFixed(1)} MB`;

/** What a build prints. */
export function trimLines({ removed, kept, saved }: Trimmed): string[] {
  const lines = kept.map(({ shown, why }) => `trim: kept ${shown}: ${why}`);
  if (removed.length) {
    const list = removed.map(({ shown, bytes }) => `${shown} (${mb(bytes)})`).join(", ");
    lines.unshift(`trim: removed ${list}; the executable is ${mb(saved)} smaller`);
  } else lines.unshift("trim: removed nothing");
  return lines;
}
