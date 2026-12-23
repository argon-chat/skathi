// The symbols of a release host, for `sk symbolicate`: scripts/release-hosts.ts builds each host with line tables, keeps
// them as a Breakpad symbol file and ships the host without them.
//
// The tool is Mozilla's dump_syms (`cargo install --locked dump_syms@2.3.9`), on PATH or named by SK_DUMP_SYMS.

import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, statSync } from "node:fs";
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
  return { file, debugId: module.id };
}
