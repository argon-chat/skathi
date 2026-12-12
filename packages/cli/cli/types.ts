// .NET publishes declarations alongside the program. Rust embedders answer --sk-host-types.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { closeSync, existsSync, openSync, readFileSync, readSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { loadAppConfig } from "./config";
import { isStamped } from "./host";

export const NATIVE_TYPES_FILE = "native-modules.d.ts";
const FLAG = "--sk-host-types";

export class TypesError extends Error {}

function digest(file: string): string {
  const hash = createHash("sha256");
  const buffer = Buffer.allocUnsafe(256 * 1024);
  const fd = openSync(file, "r");
  try {
    for (;;) {
      const count = readSync(fd, buffer, 0, buffer.length, null);
      if (!count) return hash.digest("hex");
      hash.update(buffer.subarray(0, count));
    }
  } finally {
    closeSync(fd);
  }
}

/** Returns null only when this isn't a managed Skathi host. Never fall back to executing a broken one. */
export function managedTypes(exe: string): string | null {
  const base = exe.replace(/\.exe$/i, "");
  const manifest = base + ".skathi.json";
  const types = base + ".skathi.d.ts";
  if (
    !existsSync(manifest) &&
    !existsSync(types) &&
    !(existsSync(base + ".runtimeconfig.json") && existsSync(join(dirname(exe), "Skathi.Hosting.dll")))
  )
    return null;
  const problem = (detail: string) =>
    new TypesError(
      `${exe}: ${detail}. Rebuild or publish the .NET host and keep its .skathi.json and .skathi.d.ts beside it.`,
    );
  if (!existsSync(manifest)) throw problem(`missing ${manifest}`);
  let data: unknown;
  try {
    data = JSON.parse(readFileSync(manifest, "utf8"));
  } catch {
    throw problem(`cannot read ${manifest}`);
  }
  if (
    !data ||
    typeof data !== "object" ||
    !("kind" in data) ||
    data.kind !== "skathi-dotnet" ||
    !("executable" in data) ||
    typeof data.executable !== "string" ||
    !("assembly" in data) ||
    (data.assembly !== null && typeof data.assembly !== "string") ||
    !("types" in data) ||
    typeof data.types !== "string"
  )
    throw problem(`invalid metadata in ${manifest}`);
  const check = (path: string, expected: string) => {
    if (!existsSync(path)) throw problem(`missing ${path}`);
    if (digest(path) !== expected) throw problem(`stale metadata for ${path}`);
  };
  check(exe, data.executable);
  if (data.assembly !== null) check(base + ".dll", data.assembly);
  if (!existsSync(types)) throw problem(`missing ${types}`);
  const bytes = readFileSync(types);
  if (createHash("sha256").update(bytes).digest("hex") !== data.types) throw problem(`stale declarations in ${types}`);
  return bytes.toString("utf8");
}

/** A program built with an older skathi has no such flag and would start its app instead, so look before running it. */
export function answersHostTypes(exe: string): boolean {
  if (managedTypes(exe) !== null) return true;
  return isRustHost(exe);
}

function isRustHost(exe: string): boolean {
  // Both flags also appear in CLI tools and wrappers. A Rust host embeds the JSC pin in its info response.
  const markers = [FLAG, "--sk-host-info", "jscPin"];
  const overlap = Math.max(...markers.map((s) => s.length)) - 1;
  const chunk = Buffer.allocUnsafe(4 << 20);
  const fd = openSync(exe, "r");
  try {
    let carry = 0;
    for (;;) {
      const n = readSync(fd, chunk, carry, chunk.length - carry, null);
      if (n <= 0) return false;
      const window = chunk.subarray(0, carry + n);
      for (let i = markers.length - 1; i >= 0; i--) {
        if (window.includes(markers[i]!)) markers.splice(i, 1);
      }
      if (!markers.length) return !isStamped(exe);
      carry = Math.min(overlap, window.length);
      window.copy(chunk, 0, window.length - carry);
    }
  } finally {
    closeSync(fd);
  }
}

export type NativeTypes = { status: "written" | "unchanged"; path: string } | { status: "none" | "unsupported" };

/** Writes the declarations beside the app's entry, only when they changed. */
export function writeNativeTypes(exe: string, srcDir: string, managed = managedTypes(exe)): NativeTypes {
  if (!existsSync(exe)) throw new TypesError(`${exe}: no such program`);
  if (managed !== null) return writeDeclarations(srcDir, managed);
  if (!isRustHost(exe)) return { status: "unsupported" };
  const ran = spawnSync(resolve(exe), [FLAG], {
    encoding: "utf8",
    timeout: 60_000,
    windowsHide: true,
    // The program dies with this process however it ends.
    env: { ...process.env, SK_OWNER_PID: String(process.pid) },
  });
  if (ran.status !== 0) {
    throw new TypesError(
      `${exe} ${FLAG} failed (${ran.status ?? ran.signal ?? ran.error?.message}): ${(ran.stderr ?? "").trim()}`,
    );
  }
  return writeDeclarations(srcDir, ran.stdout);
}

function writeDeclarations(srcDir: string, declarations: string): NativeTypes {
  const text = declarations.replace(/\r\n/g, "\n");
  const path = join(srcDir, NATIVE_TYPES_FILE);
  const previous = existsSync(path) ? readFileSync(path, "utf8") : null;
  if (!/declare\s+module\s+["']native:/.test(text)) {
    if (!text && previous?.startsWith("// Generated by Skathi for the .NET host.")) writeFileSync(path, "");
    return { status: "none" };
  }
  if (previous === text) return { status: "unchanged", path };
  writeFileSync(path, text);
  return { status: "written", path };
}

export function typesCommand(target: string, exe: string): number {
  const config = loadAppConfig(target);
  const result = writeNativeTypes(exe, dirname(config.entry));
  switch (result.status) {
    case "unsupported":
      throw new TypesError(
        `${exe} does not answer ${FLAG}. Rebuild the Rust embedder or supply the .NET host's .skathi.json and .skathi.d.ts.`,
      );
    case "none":
      console.log(`${exe} registers no native modules`);
      return 0;
    default:
      console.log(`${result.status === "written" ? "wrote" : "unchanged"} ${result.path}`);
      return 0;
  }
}
