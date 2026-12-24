// The modules a window.gpu shader imports: sk.gpu and the shared function modules by name, the app's own by path.

import { readdirSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { STD_MODULES } from "../compile";
import { compilerVersion } from "../redslangc";
import { byText, posix, readText, sha256 } from "../common/text";

const EFFECTS_DIR = dirname(import.meta.dir);

export const GPU_PRELUDE = join(EFFECTS_DIR, "sk.gpu.slang");

/** The modules only window.gpu shaders import: `sk/gpu/pack.slang` is `import sk.gpu.pack;`. */
export const GPU_MODULES: Array<[name: string, file: string]> = readdirSync(join(EFFECTS_DIR, "sk", "gpu"))
  .filter((f) => f.endsWith(".slang"))
  .sort()
  .map((f) => [`sk.gpu.${f.slice(0, -".slang".length)}`, join(EFFECTS_DIR, "sk", "gpu", f)]);

/** Stand-ins that refuse the CSS effect prelude by name. */
const STUBS: Record<string, string> = {
  sk: '#error "sk is the CSS effect prelude"\nmodule sk;\n',
  "sk.sample": '#error "sk.sample is part of the CSS effect prelude"\nmodule "sk.sample";\n',
};

let library: Record<string, string> | null = null;

/** What `import` finds by name: sk.gpu and its modules, the shared function modules, and the stubs. */
export function libraryModules(): Record<string, string> {
  if (library) return library;
  library = { ...STUBS, "sk.gpu": readText(GPU_PRELUDE) };
  for (const [name, file] of [...STD_MODULES, ...GPU_MODULES]) if (name !== "sk.sample") library[name] = readText(file);
  return library;
}

export function compilerId(compiler: string): string {
  const { version, slang } = compilerVersion(compiler);
  return `redslangc ${version} (Slang ${slang})`;
}

/** Everything the output depends on: the compiler, the source as compiled, the app's modules and the library. */
export function sourceHash(compiler: string, file: string, compiled: string, helpers: Map<string, string>): string {
  const parts = [compilerId(compiler), compiled];
  for (const [path, text] of [...helpers].sort(([a], [b]) => byText(a, b))) {
    parts.push(posix(relative(dirname(file), path)), text);
  }
  const known = libraryModules();
  for (const name of Object.keys(known).sort(byText)) parts.push(name, known[name]!);
  return sha256(JSON.stringify(parts));
}
