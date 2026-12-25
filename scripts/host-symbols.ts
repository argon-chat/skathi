// The symbols of a release host, for `sk symbolicate`: scripts/release-hosts.ts builds each host with line tables, keeps
// them as a Breakpad symbol file and ships the host without them.
//
// The tool is Mozilla's dump_syms (`cargo install --locked dump_syms@2.3.9`), on PATH or named by SK_DUMP_SYMS.

import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { readModule, trimSymbols } from "../packages/cli/cli/breakpad";
import type { Platform } from "../packages/cli/cli/platform";

export const DUMP_SYMS = "2.3.9";

/** The cargo configuration of a host whose symbols are taken after the link; the profile would strip them in it. */
export function symbolBuild(platform: Platform, bin: string): { config: string[]; env: Record<string, string> } {
  const config = [
    'profile.release.debug="line-tables-only"',
    'profile.release.strip="none"',
    `profile.release.package.${bin}.strip="none"`,
    // The dSYM is written beside the host.
    ...(platform === "macos" ? ['profile.release.split-debuginfo="packed"'] : []),
  ];
  return { config, env: platform === "windows" ? { SK_PDB: "1" } : {} };
}

function run(command: string, args: string[]): Uint8Array {
  const r = spawnSync(command, args, { maxBuffer: 2 ** 31 - 1 });
  if (r.error) throw new Error(`${command} did not start: ${r.error.message}`);
  if (r.status !== 0) throw new Error(`${command} ${args.join(" ")} failed (exit ${r.status}): ${r.stderr}`);
  return new Uint8Array(r.stdout);
}

export function requireDumpSyms(): string {
  const tool = process.env.SK_DUMP_SYMS || Bun.which("dump_syms");
  if (!tool) throw new Error(`dump_syms is not on PATH: cargo install --locked dump_syms@${DUMP_SYMS}`);
  return tool;
}

/** Where the linker left the debug information of `exe`. */
function debugFile(exe: string, platform: Platform): string {
  const name = basename(exe).replace(/\.exe$/, "");
  let path = exe;
  if (platform === "windows") path = join(dirname(exe), `${name.replaceAll("-", "_")}.pdb`);
  if (platform === "macos") {
    // Named after rustc's output, not after the executable cargo makes of it.
    const dir = join(dirname(exe), `${name}.dSYM`, "Contents", "Resources", "DWARF");
    const [file, ...more] = existsSync(dir) ? readdirSync(dir) : [];
    if (!file || more.length)
      throw new Error(`${dir} must hold one file: ${[file, ...more].join(", ") || "it has none"}`);
    path = join(dir, file);
  }
  if (!existsSync(path)) throw new Error(`the link of ${exe} left no ${path}`);
  if (statSync(path).mtimeMs + 60_000 < statSync(exe).mtimeMs) throw new Error(`${path} is older than ${exe}`);
  return path;
}

/** The id crash reports and symbol files know a host by, from the host: its PDB's GUID, ELF build id or Mach-O UUID. */
export function binaryId(exe: Uint8Array): string | null {
  const view = new DataView(exe.buffer, exe.byteOffset, exe.byteLength);
  const u16 = (at: number) => view.getUint16(at, true);
  const u32 = (at: number) => view.getUint32(at, true);
  const u64 = (at: number) => Number(view.getBigUint64(at, true));
  const id = (at: number, age: number) =>
    Buffer.from(exe.subarray(at, at + 16))
      .toString("hex")
      .toUpperCase() + age.toString(16).toUpperCase();
  // The first three fields of a GUID are little-endian, and Breakpad reads a build id as one.
  const guid = (at: number, age: number) =>
    id(at, age).replace(/^(..)(..)(..)(..)(..)(..)(..)(..)/, "$4$3$2$1$6$5$8$7");

  if (u16(0) === 0x5a4d) {
    const pe = u32(0x3c);
    const [debug, size] = [u32(pe + 184), u32(pe + 188)];
    const sections = pe + 24 + u16(pe + 20);
    for (let s = sections; s < sections + u16(pe + 6) * 40; s += 40) {
      const start = u32(s + 12);
      if (debug < start || debug >= start + u32(s + 16)) continue;
      const table = debug - start + u32(s + 20);
      for (let entry = table; entry < table + size; entry += 28) {
        const record = u32(entry + 24);
        if (u32(entry + 12) === 2 && u32(record) === 0x53445352) return guid(record + 4, u32(record + 20));
      }
    }
  } else if (u32(0) === 0x464c457f) {
    for (let i = 0; i < u16(56); i++) {
      const header = u64(32) + i * u16(54);
      if (u32(header) !== 4) continue;
      const alignment = u64(header + 48) === 8 ? 8 : 4;
      const align = (n: number) => Math.ceil(n / alignment) * alignment;
      const end = u64(header + 8) + u64(header + 32);
      for (let note = u64(header + 8); note < end;) {
        const content = note + align(12 + u32(note));
        if (u32(note + 8) === 3 && u32(note + 12) === 0x554e47) return guid(content, 0);
        note = content + align(u32(note + 4));
      }
    }
  } else if (u32(0) === 0xfeedfacf) {
    for (let i = 0, command = 32; i < u32(16); i++, command += u32(command + 4)) {
      if (u32(command) === 0x1b) return id(command + 8, 0);
    }
  }
  return null;
}

/** Reads the symbols of a {@link symbolBuild} host, then removes them from it. */
export function takeSymbols(
  tool: string,
  exe: string,
  platform: Platform,
  checkout: string,
  keepNames: boolean,
): { file: Uint8Array<ArrayBuffer>; debugId: string } {
  const arch = process.arch === "arm64" ? "arm64" : "x86_64";
  const dumped = run(tool, ["--inlines", "--arch", arch, debugFile(exe, platform)]);
  const file = trimSymbols(dumped, checkout);
  const module = readModule(file);
  if (!module || !/^[0-9A-F]{33,}$/.test(module.id)) throw new Error(`${exe} has no build id in its symbols`);
  // The symbol table of a dev host stays: its own backtraces read it.
  if (platform !== "windows") run("strip", [...(keepNames ? ["-S"] : []), exe]);
  const shipped = binaryId(new Uint8Array(readFileSync(exe)));
  if (shipped !== module.id)
    throw new Error(
      `${exe} has the id ${shipped ?? "(none)"} and its symbols ${module.id}: no crash report would find them`,
    );
  return { file, debugId: module.id };
}
