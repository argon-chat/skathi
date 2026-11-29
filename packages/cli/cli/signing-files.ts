import { createHash } from "node:crypto";
import { existsSync, readFileSync, statSync } from "node:fs";
import { relative, resolve } from "node:path";
import type { AppConfig } from "./config";
import type { WindowsSigningOptions } from "./windows-signing";

export function envName(value: string): string | null {
  return /^env:([A-Za-z_][A-Za-z0-9_]*)$/.exec(value)?.[1] ?? null;
}

export function signingKeyPaths(app: Pick<AppConfig, "windows" | "raw">, options?: WindowsSigningOptions): string[] {
  const pkg = app.raw.package as { macos?: { dmg?: { notarize?: { apiKey?: unknown } } } } | undefined;
  const ref = pkg?.macos?.dmg?.notarize?.apiKey;
  const variable = typeof ref === "string" ? envName(ref.trim()) : null;
  const notaryKey = variable ? process.env[variable]?.trim() : undefined;
  const files = [
    app.windows.sign?.provider === "pfx" ? app.windows.sign.file : undefined,
    options?.pfx,
    notaryKey && !notaryKey.includes("-----BEGIN") && existsSync(notaryKey) ? notaryKey : undefined,
  ];
  return [...new Set(files.filter((file): file is string => !!file).map((file) => resolve(file)))];
}

/** Check both the configured path and filesystem identity so links cannot become payload assets. */
export function signingFileFilter(paths: readonly string[]) {
  if (!paths.length) return undefined;
  const keys = paths.map((path) => ({ path, stat: statSync(path, { bigint: true, throwIfNoEntry: false }) }));
  return (path: string) => {
    if (keys.some((key) => relative(key.path, path) === "")) return false;
    const stat = statSync(path, { bigint: true, throwIfNoEntry: false });
    return !stat?.ino || !keys.some((key) => key.stat?.ino === stat.ino && key.stat.dev === stat.dev);
  };
}

export function signingSourceGuard(paths: readonly string[]) {
  const keep = signingFileFilter(paths);
  if (!keep) return undefined;
  const candidates = paths.map((file) => ({
    file,
    size: statSync(file, { throwIfNoEntry: false })?.size,
    digest: undefined as string | undefined,
  }));
  function reject(file: string): never {
    throw new Error(`A signing key is imported by the application: ${file}. Remove the import.`);
  }
  function checkBytes(bytes: string | Uint8Array) {
    const size = typeof bytes === "string" ? Buffer.byteLength(bytes) : bytes.byteLength;
    for (const candidate of candidates) {
      if (!candidate.size || candidate.size !== size) continue;
      candidate.digest ??= createHash("sha256").update(readFileSync(candidate.file)).digest("hex");
      if (candidate.digest === createHash("sha256").update(bytes).digest("hex")) reject(candidate.file);
    }
  }
  return {
    allows: keep,
    checkSource(file: string) {
      if (!keep(file)) reject(file);
    },
    checkBytes,
    checkInline(text: string) {
      // Forced-inline and numeric-limit CSS and new URL() assets can bypass source hooks.
      for (const match of text.matchAll(/data:[\w.+/;-]*;base64,([A-Za-z0-9+/]+={0,2})/gi)) {
        const encoded = match[1]!;
        if (candidates.some(({ size }) => size && Math.ceil(size / 3) * 4 === encoded.length))
          checkBytes(Buffer.from(encoded, "base64"));
      }
    },
  };
}

export type SigningSourceGuard = NonNullable<ReturnType<typeof signingSourceGuard>>;
