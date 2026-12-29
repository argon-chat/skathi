import { existsSync, readFileSync, statSync } from "node:fs";
import { basename, extname, join, resolve } from "node:path";
import { appendedPayloadOf } from "./elf";
import { bundlePayloadPath, PAYLOAD_FILE } from "./macos-bundle";
import { readPayload, type Payload, type PayloadEntry } from "./payload";
import { readPe, RT } from "./pe";
import { crc64, isSkBank, SKBANK_FORMAT } from "./skbank";
import { crc32, KIND, MAGIC, NAMES, readHeader } from "./skpk";
import { PAYLOAD_NAME } from "./stamp";
import { seconds } from "./term";
import { panel, table, type Frame } from "./term-table";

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
      aot:
        !!payload.find(KIND.NATIVE_MANIFEST, NAMES.NATIVE_MANIFEST) ||
        payload.entries.some((e) => e.kind === KIND.NATIVE_IMAGE),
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

export function formatInfo(info: PayloadInfo, frame: Frame): string {
  const m = info.meta;
  const p = frame.paint;
  const or = (value: string | undefined) => value ?? p.dim("-");
  const rows: [string, string][] = [
    ["File", info.file],
    ["Source", SOURCE_LABEL[info.source]],
    ["Product", or(m.productName)],
    ["Version", m.version ? p.bold(m.version) : or(undefined)],
    ["Skathi", or(m.skathi)],
    ["Workload", m.host ? `${m.host.version ?? "?"} ${p.dim(m.host.variant ?? "")}`.trim() : or(undefined)],
    ["Format", `${info.container} v${info.format}`],
    ["AOT image", info.aot ? p.green("yes") : p.dim("no")],
    ["Entries", p.bold(String(info.entries))],
    ["Size", p.bold(formatSize(info.bytes))],
  ];
  return panel(`${m.name ?? "app"} · ${basename(info.file)}`, rows, frame);
}

function checksum(payload: Payload, e: PayloadEntry): { crc: string; ok: boolean } | null {
  if ("crc64" in e && typeof e.crc64 === "bigint") {
    return { crc: `0x${e.crc64.toString(16).toUpperCase()}`, ok: crc64(payload.bytes(e)) === e.crc64 };
  }
  if ("crc32" in e && typeof e.crc32 === "number") {
    return { crc: `0x${e.crc32.toString(16).toUpperCase()}`, ok: crc32(payload.bytes(e)) === e.crc32 };
  }
  return null;
}

/** `sk payload view`: the summary, a total per kind, then every entry, largest first, its checksum verified. */
export function formatView({ info, payload }: LoadedPayload, frame: Frame): { text: string; corrupt: number } {
  const p = frame.paint;
  const totals = new Map<number, { count: number; bytes: number }>();
  for (const e of payload.entries) {
    const t = totals.get(e.kind) ?? { count: 0, bytes: 0 };
    t.count++;
    t.bytes += e.len;
    totals.set(e.kind, t);
  }
  const all = payload.entries.reduce((sum, e) => sum + e.len, 0) || 1;
  const bar = (share: number) => {
    const cells = share * 10;
    const full = Math.floor(cells);
    const glyph = frame.unicode ? "█" : "#";
    return p.cyan(glyph.repeat(full) + (frame.unicode && cells - full >= 0.5 ? "▌" : ""));
  };
  const kinds = table(
    "By kind",
    [
      { title: "Kind" },
      { title: "Entries", align: "right" },
      { title: "Size", align: "right" },
      { title: "Share", align: "right" },
      { title: "" },
    ],
    [...totals]
      .sort((a, b) => b[1].bytes - a[1].bytes)
      .map(([kind, t]) => [
        kindName(kind),
        String(t.count),
        formatSize(t.bytes),
        t.bytes / all < 0.001 ? p.dim("<0.1%") : `${((t.bytes / all) * 100).toFixed(1)}%`,
        bar(t.bytes / all),
      ]),
    frame,
  );

  const started = performance.now();
  let corrupt = 0;
  const rows = [...payload.entries]
    .sort((a, b) => b.len - a.len || a.name.localeCompare(b.name))
    .map((e, i) => {
      const check = checksum(payload, e);
      if (check && !check.ok) corrupt++;
      return [
        p.dim(String(i + 1)),
        e.name,
        p.dim(kindName(e.kind)),
        formatSize(e.len),
        p.dim(check?.crc ?? "-"),
        !check ? p.dim("-") : check.ok ? p.green("OK") : p.red("CORRUPT"),
      ];
    });
  const elapsed = seconds(performance.now() - started);
  const entries = table(
    "Entries",
    [
      { title: "#", align: "right" },
      { title: "Name", shrink: true },
      { title: "Kind" },
      { title: "Size", align: "right" },
      { title: "CRC" },
      { title: "Status" },
    ],
    rows,
    frame,
  );
  const footer = [
    ...(corrupt ? [p.red(`  ${corrupt} corrupted ${corrupt === 1 ? "entry" : "entries"}`)] : []),
    p.dim(`  Verified ${payload.entries.length} entries in ${elapsed}`),
  ];
  return { text: [formatInfo(info, frame), "", kinds, "", entries, "", ...footer].join("\n"), corrupt };
}

/** `--json` of `sk payload info`: `sk/app.json` as stored, with the container under `payload`. */
export function infoJson(info: PayloadInfo): object {
  const { meta, ...container } = info;
  return { ...meta, payload: container };
}

/** `--json` of `sk payload view`: the same, with every entry and its verified checksum under `payload.list`. */
export function viewJson({ info, payload }: LoadedPayload): { json: object; corrupt: number } {
  const { meta, ...container } = info;
  let corrupt = 0;
  const list = payload.entries.map((e) => {
    const check = checksum(payload, e);
    if (check && !check.ok) corrupt++;
    return { kind: kindName(e.kind), name: e.name, bytes: e.len, crc: check?.crc ?? null, ok: check?.ok ?? null };
  });
  return { json: { ...meta, payload: { ...container, list } }, corrupt };
}
