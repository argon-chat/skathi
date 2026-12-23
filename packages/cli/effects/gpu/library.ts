// The modules a window.gpu shader imports: sk.gpu and the shared function modules by name, the app's own by path.

import { spawnSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { STD_MODULES } from "../compile";
import { byText, codeOf, posix, readText, sha256 } from "../common/text";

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

const IMPORT =
  /(?:\b(?:__exported\s+)?import|\b__include)\s+(?:"([^"]+)"|([A-Za-z_][\w.]*))\s*;|#\s*include\s*"([^"]+)"/g;

/**
 * The app's own modules a shader imports, directly or through each other; `also` are files its last compile read.
 * `root` is searched after the importer's folder.
 * `visit` gets every file before it is read, and every path Slang tries first that does not exist: a file created
 * there takes the import.
 */
export function shaderModules(
  file: string,
  source: string,
  {
    also = [],
    visit,
    root = dirname(file),
  }: { also?: Iterable<string>; visit?: ((file: string) => void) | undefined; root?: string } = {},
): Map<string, string> {
  const known = libraryModules();
  const helpers = new Map<string, string>();
  const queue: Array<[string, string]> = [[file, source]];
  const add = (path: string) => {
    if (path === file || helpers.has(path)) return;
    visit?.(path);
    let text: string;
    try {
      text = readText(path);
    } catch {
      return;
    }
    helpers.set(path, text);
    queue.push([path, text]);
  };
  for (const path of also) add(path);
  for (let next = queue.shift(); next; next = queue.shift()) {
    const [from, text] = next;
    const dirs = [...new Set([dirname(from), root])];
    for (const m of codeOf(text).matchAll(IMPORT)) {
      const name = m[2];
      if (name && Object.hasOwn(known, name)) continue;
      const literal = m[1] ?? m[3];
      const path = name?.replace(/\./g, "/");
      const stems = path ? [...new Set([path, path.replace(/_/g, "-")])] : [];
      // As Slang searches: each spelling through every folder before the next spelling.
      const candidates = literal
        ? dirs.map((d) => join(d, literal))
        : stems.flatMap((s) => dirs.map((d) => join(d, `${s}.slang`)));
      for (const candidate of candidates) {
        if (existsSync(candidate)) {
          add(candidate);
          break;
        }
        visit?.(candidate);
      }
    }
  }
  return helpers;
}

const compilerIds = new Map<string, string>();

export function compilerId(compiler: string): string {
  let id = compilerIds.get(compiler);
  if (id === undefined) {
    const r = spawnSync(compiler, ["--version"], { encoding: "utf8", windowsHide: true });
    id = r.status === 0 ? r.stdout.trim() : basename(compiler);
    compilerIds.set(compiler, id);
  }
  return id;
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
