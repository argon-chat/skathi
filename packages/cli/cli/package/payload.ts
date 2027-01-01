// What a Windows package takes from the `sk build` folder.

import { copyFileSync, mkdirSync, readdirSync } from "node:fs";
import { dirname, join, relative, sep } from "node:path";
import type { PackageContext } from "./types";

/** Every file under `dir`, `/` separated, sorted; dot-folders (`.sk`) and debug symbols stay out. */
export function payloadFiles(dir: string): string[] {
  const out: string[] = [];
  const walk = (abs: string) => {
    for (const entry of readdirSync(abs, { withFileTypes: true })) {
      if (entry.name.startsWith(".")) continue;
      const path = join(abs, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.isFile() && !/\.pdb$/i.test(entry.name)) out.push(relative(dir, path).split(sep).join("/"));
    }
  };
  walk(dir);
  return out.sort();
}

export interface Payload {
  /** The program, relative to the build folder and `/` separated. */
  exe: string;
  files: string[];
}

/** The files of the build without the signing keys; throws when the program is not one of them. */
export function buildPayload(ctx: PackageContext): Payload {
  const program = relative(ctx.buildDir, ctx.exe).split(sep).join("/");
  if (program.startsWith("..")) throw new Error(`${ctx.exe} is not inside ${ctx.buildDir}`);
  const files = payloadFiles(ctx.buildDir).filter((file) => ctx.includePayloadFile?.(join(ctx.buildDir, file)) ?? true);
  if (ctx.includePayloadFile?.(ctx.exe) === false)
    throw new Error(`The selected executable is a signing key: ${ctx.exe}`);
  const exe = files.find((file) => file.toLowerCase() === program.toLowerCase());
  if (!exe) throw new Error(`${ctx.exe} is not packaged, because a name in its path starts with ".": rename it`);
  return { exe, files };
}

/** Signed copies of the programs and libraries of a build that `sk publish` did not sign, by payload path. */
export async function signedCopies(ctx: PackageContext, files: readonly string[]): Promise<Map<string, string>> {
  const copies = new Map<string, string>();
  if (!ctx.signPayload) return copies;
  for (const path of files.filter((p) => /\.(exe|dll)$/i.test(p))) {
    const copy = join(ctx.workDir, "payload", path);
    mkdirSync(dirname(copy), { recursive: true });
    copyFileSync(join(ctx.buildDir, path), copy);
    await ctx.signPayload(copy);
    copies.set(path, copy);
  }
  return copies;
}
