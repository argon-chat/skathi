import { existsSync, readFileSync, statSync } from "node:fs";
import { extname, join, resolve } from "node:path";
import { appendedPayloadOf } from "./elf";
import { bundlePayloadPath, PAYLOAD_FILE } from "./macos-bundle";
import { readPayload, type Payload } from "./payload";
import { readPe, RT } from "./pe";
import { isSkBank, SKBANK_FORMAT } from "./skbank";
import { KIND, MAGIC, NAMES, readHeader } from "./skpk";
import { PAYLOAD_NAME } from "./stamp";

export class PayloadInfoError extends Error {}

export type PayloadSource = "file" | "bundle" | "appended" | "resource";

export interface PayloadMeta {
  format?: number;
  name?: string;
  productName?: string;
  version?: string;
  skathi?: string;
  host?: { version?: string; variant?: string };
  [key: string]: unknown;
}

export interface PayloadInfo {
  file: string;
  source: PayloadSource;
  container: "skpk" | "skbank";
  format: number;
  bytes: number;
  entries: number;
  aot: boolean;
  meta: PayloadMeta;
}

export interface LoadedPayload {
  info: PayloadInfo;
  payload: Payload;
}

const KIND_NAMES = new Map<number, string>(
  Object.entries(KIND).map(([name, kind]) => [kind, name.toLowerCase().replaceAll("_", "-")]),
);

export function kindName(kind: number): string {
  return KIND_NAMES.get(kind) ?? `kind ${kind}`;
}

function isContainer(bytes: Uint8Array): boolean {
  return isSkBank(bytes) || new TextDecoder().decode(bytes.subarray(0, 4)) === MAGIC;
}

function locate(path: string): { file: string; source: PayloadSource; bytes: Uint8Array } {
  if (!existsSync(path)) throw new PayloadInfoError(`${path} does not exist`);
  if (statSync(path).isDirectory()) {
    if (extname(path).toLowerCase() !== ".app") {
      throw new PayloadInfoError(`${path} is a folder: pass an app.skpk, a packaged executable or a macOS .app`);
    }
    const inBundle = join(path, "Contents", "Resources", PAYLOAD_FILE);
    if (!existsSync(inBundle)) throw new PayloadInfoError(`${path} carries no ${PAYLOAD_FILE}`);
    return { file: inBundle, source: "bundle", bytes: new Uint8Array(readFileSync(inBundle)) };
  }
  const inBundle = bundlePayloadPath(path);
  if (inBundle && existsSync(inBundle)) {
    return { file: inBundle, source: "bundle", bytes: new Uint8Array(readFileSync(inBundle)) };
  }
  const bytes = new Uint8Array(readFileSync(path));
  if (isContainer(bytes)) return { file: path, source: "file", bytes };
  const appended = appendedPayloadOf(path);
  if (appended) {
    return {
      file: path,
      source: "appended",
      bytes: bytes.subarray(appended.offset, appended.offset + appended.length),
    };
  }
  let resource: { fileOffset: number; size: number } | undefined;
  try {
    resource = readPe(path).resources.find((r) => r.type === RT.RCDATA && r.name === PAYLOAD_NAME);
  } catch {
    resource = undefined;
  }
  if (resource) {
    return {
      file: path,
      source: "resource",
      bytes: bytes.subarray(resource.fileOffset, resource.fileOffset + resource.size),
    };
  }
  throw new PayloadInfoError(
    `${path} is not a Skathi payload: pass an app.skpk, or an executable or .app that sk build or sk publish packaged`,
  );
}

/** Opens a payload file, or the payload a packaged Windows exe, Linux binary or macOS bundle carries. */
export function loadPayload(path: string): LoadedPayload {
  const found = locate(resolve(path));
  let payload: Payload;
  try {
    payload = readPayload(found.bytes);
  } catch (e) {
    throw new PayloadInfoError(`${found.file}: ${e instanceof Error ? e.message : String(e)}`);
  }
  const metaEntry = payload.find(KIND.META, NAMES.META);
  if (!metaEntry)
    throw new PayloadInfoError(
      `${found.file} has no ${NAMES.META}, so it is not an app payload (ICU and asset packs have none)`,
    );
  let meta: unknown;
  try {
    meta = JSON.parse(new TextDecoder().decode(payload.bytes(metaEntry)));
  } catch {
    throw new PayloadInfoError(`${found.file}: ${NAMES.META} is not valid JSON`);
  }
  if (!meta || typeof meta !== "object" || Array.isArray(meta)) {
    throw new PayloadInfoError(`${found.file}: ${NAMES.META} is not a JSON object`);
  }
  return {
    payload,
    info: {
      file: found.file,
      source: found.source,
      container: isSkBank(found.bytes) ? "skbank" : "skpk",
      format: isSkBank(found.bytes) ? SKBANK_FORMAT : readHeader(found.bytes).format,
      bytes: found.bytes.length,
      entries: payload.entries.length,
      aot: payload.entries.some((e) => e.kind === KIND.NATIVE_IMAGE),
      meta: meta as PayloadMeta,
    },
  };
}

/** Where `sk publish` leaves the payload of the app in `appRoot`, or `sk build` when there is no release. */
export function defaultPayloadPath(appRoot: string): string {
  for (const mode of ["release", "debug"]) {
    const candidate = join(appRoot, "dist", mode, ".sk", PAYLOAD_FILE);
    if (existsSync(candidate)) return candidate;
  }
  throw new PayloadInfoError(
    `no payload under ${join(appRoot, "dist")}: run sk publish (or sk build) first, or pass the file to read`,
  );
}

/** What fails `--expect-version` / `--workload`, one line each. */
export function payloadMismatches(info: PayloadInfo, expect: { version?: string; skathi?: string }): string[] {
  const problems: string[] = [];
  if (expect.version !== undefined && info.meta.version !== expect.version) {
    problems.push(`the payload's version is ${info.meta.version ?? "(none)"}, expected ${expect.version}`);
  }
  if (expect.skathi !== undefined && info.meta.skathi !== expect.skathi) {
    problems.push(
      `the payload was built by Skathi ${info.meta.skathi ?? "(unknown)"} and the workload is ${expect.skathi}: ` +
        "rebuild it with the sk that matches the workload",
    );
  }
  return problems;
}

export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(value >= 100 ? 0 : 1)} ${units[unit]}`;
}

const SOURCE_LABEL: Record<PayloadSource, string> = {
  file: "payload file",
  bundle: "macOS bundle",
  appended: "appended to the executable",
  resource: "executable resource",
};

export function formatInfo(info: PayloadInfo): string {
  const m = info.meta;
  const rows: [string, string][] = [
    ["file", `${info.file} (${SOURCE_LABEL[info.source]})`],
    ["name", m.name ?? "-"],
    ["product", m.productName ?? "-"],
    ["version", m.version ?? "-"],
    ["skathi", m.skathi ?? "-"],
    ["host", m.host ? `${m.host.version ?? "?"} ${m.host.variant ?? ""}`.trim() : "-"],
    ["format", `${info.container} ${info.format}`],
    ["aot", info.aot ? "yes" : "no"],
    ["entries", `${info.entries}, ${formatSize(info.bytes)}`],
  ];
  const width = Math.max(...rows.map(([k]) => k.length));
  return rows.map(([k, v]) => `${k.padEnd(width)}  ${v}`).join("\n");
}

/** The entry table of `sk payload view`: a total per kind, then every entry, largest first. */
export function formatView({ info, payload }: LoadedPayload): string {
  const totals = new Map<number, { count: number; bytes: number }>();
  for (const e of payload.entries) {
    const t = totals.get(e.kind) ?? { count: 0, bytes: 0 };
    t.count++;
    t.bytes += e.len;
    totals.set(e.kind, t);
  }
  const byKind = [...totals].sort((a, b) => b[1].bytes - a[1].bytes);
  const kindWidth = Math.max(4, ...byKind.map(([k]) => kindName(k).length));
  const lines = [formatInfo(info), "", `${"kind".padEnd(kindWidth)}  ${"count".padStart(5)}  ${"size".padStart(9)}`];
  for (const [kind, t] of byKind) {
    lines.push(
      `${kindName(kind).padEnd(kindWidth)}  ${String(t.count).padStart(5)}  ${formatSize(t.bytes).padStart(9)}`,
    );
  }
  lines.push("", `${"size".padStart(9)}  ${"kind".padEnd(kindWidth)}  name`);
  for (const e of [...payload.entries].sort((a, b) => b.len - a.len || a.name.localeCompare(b.name))) {
    lines.push(`${formatSize(e.len).padStart(9)}  ${kindName(e.kind).padEnd(kindWidth)}  ${e.name}`);
  }
  return lines.join("\n");
}

/** `--json` of `sk payload info`: `sk/app.json` as stored, with the container under `payload`. */
export function infoJson(info: PayloadInfo): object {
  const { meta, ...container } = info;
  return { ...meta, payload: container };
}

/** `--json` of `sk payload view`: the same, with every entry under `payload.list`. */
export function viewJson({ info, payload }: LoadedPayload): object {
  const { meta, ...container } = info;
  return {
    ...meta,
    payload: {
      ...container,
      list: payload.entries.map((e) => ({ kind: kindName(e.kind), name: e.name, bytes: e.len })),
    },
  };
}
