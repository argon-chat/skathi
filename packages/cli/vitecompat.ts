// Vite parity for the builders (prod.ts and build.ts), so an import means the same in both:
// ?raw (text), ?url / assets (URL; `sk build` packs the file), .svg (a component with
// vite-svg-loader, else a URL), import.meta.glob (expanded at load time), ?worker and
// `new Worker(new URL(…))` (the worker bundled into one script), ?worklet (the URL of the module bundled
// into one classic script), ?sharedworker (a constructor throwing a named NotSupportedError), .wasm (a stub
// with an advisory), .toml (`TOML.parse` of the text). Unsupported shapes fail by name.

import ts from "typescript";
import { packageMaps, packageSubpath } from "./package-maps";
import { normalizeModuleThis, preserveDevHot } from "./esm";
import { createHash } from "crypto";
import { existsSync, mkdirSync, readFileSync, realpathSync, statSync } from "fs";
import type { SFCTemplateBlock } from "vue/compiler-sfc";
import { VUE_RANGE, sfcCompiler, workerModuleFile } from "./runtime-path";
import { basename, dirname, extname, isAbsolute, join, relative, resolve, sep } from "path";
import type { Edit, RawSourceMap } from "./sourcemap";
import { writeAtomic } from "./atomic";
import type { ShaderImports } from "./effects/gpu-shader";
import type { IntrinsicsLowering } from "./intrinsics";

const J = (v: unknown) => JSON.stringify(v);
const posix = (p: string) => p.split(sep).join("/");

/** The `fs` compileScript resolves imported types through; `fileExists` is files only (`from "."` must land on ./index.ts). */
export const SFC_FS = {
  fileExists: (file: string) => {
    try {
      return statSync(file).isFile();
    } catch {
      return false;
    }
  },
  readFile: (file: string) => {
    try {
      return readFileSync(file, "utf-8");
    } catch {
      return undefined;
    }
  },
  realpath: (file: string) => {
    try {
      return realpathSync.native(file);
    } catch {
      return file;
    }
  },
};

/** Keys the builders own; an app may not redefine them. */
const RESERVED_DEFINES = new Set([
  "__DEV__",
  "process.env.NODE_ENV",
  "import.meta",
  "import.meta.url",
  "import.meta.hot",
  "import.meta.env",
  "import.meta.glob",
]);
const DEFINE_KEY = /^[A-Za-z_$][\w$]*(\.[A-Za-z_$][\w$]*)*$/;
const IDENT_PATH = DEFINE_KEY;

/** Is `code` a value Bun's `define` inserts as code? Anything but JSON or an identifier path becomes a string literal, so it is refused. */
function isDefineCode(code: string): boolean {
  if (IDENT_PATH.test(code)) return true;
  try {
    JSON.parse(code);
    return true;
  } catch {
    return false;
  }
}

export interface AppDefines {
  defines: Record<string, string>;
  errors: string[];
}

/** Vite's `define` from `sk.config.json` and the command line; `--define K=V` wins over the file. */
export function appDefines(configDefine: unknown, cli: string[], where = "sk.config.json"): AppDefines {
  const defines: Record<string, string> = {};
  const errors: string[] = [];
  const put = (key: string, code: string, from: string) => {
    if (!DEFINE_KEY.test(key)) {
      errors.push(`${from}: define key ${J(key)} is not an identifier or a dotted path`);
      return;
    }
    if (RESERVED_DEFINES.has(key)) {
      errors.push(`${from}: define ${J(key)} is set by the builder and cannot be overridden`);
      return;
    }
    if (!isDefineCode(code)) {
      errors.push(
        `${from}: define ${key} = ${J(code)} is neither JSON nor an identifier — Bun would insert it as a ` +
          `string. A string value must carry its own quotes (Vite's rule): ${J(J(code))}`,
      );
      return;
    }
    defines[key] = code;
  };
  if (configDefine !== undefined) {
    if (!configDefine || typeof configDefine !== "object" || Array.isArray(configDefine)) {
      errors.push(`${where}: "define" must be an object`);
    } else {
      for (const [k, v] of Object.entries(configDefine as Record<string, unknown>)) {
        if (k.startsWith("$")) continue;
        put(k, typeof v === "string" ? v : J(v), `${where} "define"`);
      }
    }
  }
  for (const arg of cli) {
    const i = arg.indexOf("=");
    if (i <= 0) {
      errors.push(`--define ${J(arg)}: expected KEY=VALUE`);
      continue;
    }
    put(arg.slice(0, i).trim(), arg.slice(i + 1), "--define");
  }
  return { defines, errors };
}

export function takeDefineArgs(argv: string[]): { defines: string[]; rest: string[] } {
  const defines: string[] = [];
  const rest: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i]!;
    if (a === "--define") {
      if (i + 1 < argv.length) defines.push(argv[++i]!);
    } else if (a.startsWith("--define=")) defines.push(a.slice("--define=".length));
    else rest.push(a);
  }
  return { defines, rest };
}

export const ASSET_EXT =
  /\.(apng|bmp|png|jpe?g|jfif|pjpeg|pjp|gif|ico|webp|avif|cur|jxl|mp4|webm|ogg|mp3|wav|flac|aac|opus|mov|m4a|vtt|woff2?|eot|ttf|otf|webmanifest|pdf|txt|tgs|lottie)$/i;

/**
 * The template attributes compiled to imports (Vue's defaults plus `<lottie src>`), so a relative
 * file there is packed like an imported one.
 */
export const TEMPLATE_ASSET_URLS = {
  tags: {
    video: ["src", "poster"],
    source: ["src"],
    img: ["src"],
    image: ["xlink:href", "href"],
    use: ["xlink:href", "href"],
    lottie: ["src"],
  },
};

const TOML_INTEGER = /(?<![\w.])[+-]?(?:0x[\da-fA-F_]+|0o[0-7_]+|0b[01_]+|\d[\d_]*)(?![\w.:-])/g;

/**
 * Bun's TOML parser rejects an integer beyond ±(2^53 - 1), which `skathi:toml` reads as a `bigint`:
 * each such literal becomes `0` padded to its length, so positions in the result are the file's own.
 */
export function maskWideTomlIntegers(text: string): string {
  return text.replace(TOML_INTEGER, (token) => {
    let value: bigint;
    try {
      const digits = token.replace(/^[+-]/, "").replace(/_/g, "");
      value = token.startsWith("-") ? -BigInt(digits) : BigInt(digits);
    } catch {
      return token;
    }
    const wide = value > 2n ** 53n - 1n || value < -(2n ** 53n - 1n);
    const fits = value >= -(2n ** 63n) && value < 2n ** 63n;
    return wide && fits ? "0".padEnd(token.length) : token;
  });
}

/**
 * `import config from "./a.toml"`: the default export is `TOML.parse` of the text at run time, so it
 * is exactly what `skathi:toml` gives. Invalid TOML goes to Bun's TOML loader, whose error has the
 * file, line and column. Under Node (a Vite config run by Node) there is no parser to check with,
 * and the run-time `SyntaxError` reports the position instead.
 */
export function tomlModule(text: string): { contents: string; loader: "js" | "toml" } {
  if (typeof Bun !== "undefined") {
    const checked = maskWideTomlIntegers(text);
    try {
      Bun.TOML.parse(checked);
    } catch {
      return { contents: checked, loader: "toml" };
    }
  }
  return {
    contents: `import { TOML as __sk_toml } from "skathi:toml";\nexport default __sk_toml.parse(${J(text)});\n`,
    loader: "js",
  };
}

/** Where Bun's TOML parser stops on `text`, for a builder that is not Bun's own. */
export async function tomlError(
  file: string,
  text: string,
): Promise<{ message: string; line: number; column: number } | null> {
  if (typeof Bun === "undefined") return null;
  const result = await Bun.build({
    entrypoints: [file],
    files: { [file]: maskWideTomlIntegers(text) },
    throw: false,
  });
  const log = result.logs.find((l) => l.level === "error");
  if (!log) return null;
  return { message: log.message, line: log.position?.line ?? 1, column: log.position?.column ?? 1 };
}

/** A template's `<lottie src="./a.json">` import must be the file's URL, not the parsed JSON. */
export function templateJsonUrls(code: string): string {
  return code.replace(
    /(\bimport\s+_imports_\d+\s+from\s+)(["'])([^"'\n]+\.json)\2/g,
    (_m, head: string, q: string, spec: string) => `${head}${q}${spec}?url${q}`,
  );
}

/**
 * `new URL("./a.tgs", import.meta.url)`: Vite's asset reference. The file becomes a packed asset and
 * the URL its root-relative one on the page's origin, which is how the host resolves app files.
 */
export function rewriteAssetUrls(
  code: string,
  file: string,
  docRoot: string,
  assets: Map<string, string> | undefined,
  viteAssets = false,
): { code: string; count: number } | null {
  if (!/\bnew\s+URL\s*\(/.test(code)) return null;
  let count = 0;
  const out = code.replace(
    /\bnew\s+URL\s*\(\s*(['"`])([^'"`$\n]+)\1\s*,\s*import\.meta\.url\s*\)/g,
    (whole: string, _q: string, spec: string) => {
      if (viteAssets && !/^[a-z][\w+.-]*:|^\/\//i.test(spec)) {
        const url = new URL(spec, "app://redjs/");
        if (!existsSync(resolve(dirname(file), spec.replace(/[?#].*$/, "")))) {
          count++;
          return `new URL(${J(url.href)})`;
        }
      }
      if (/^[a-z][\w+.-]*:|^[/#?]|\.(?:[cm]?[jt]sx?|wasm)(?:[?#]|$)/i.test(spec)) return whole;
      const abs = resolve(dirname(file), spec.replace(/[?#].*$/, ""));
      if (!existsSync(abs) || !statSync(abs).isFile()) return whole;
      const { key, url } = assetKey(abs, docRoot);
      assets?.set(key, realpathSync(abs));
      count++;
      return `new URL(${J(url + spec.slice(spec.replace(/[?#].*$/, "").length))}, location.href)`;
    },
  );
  return count ? { code: out, count } : null;
}

/**
 * The payload key and URL of an imported file: root-relative inside the document root (one URL
 * works dev and packaged), else a content-addressed `_vn/fs/` key.
 */
export function assetKey(absPath: string, docRoot: string): { key: string; url: string } {
  const rel = relative(docRoot, absPath);
  let key: string;
  if (!rel || rel.startsWith("..") || isAbsolute(rel)) {
    const h = Bun.hash(posix(resolve(absPath)).toLowerCase())
      .toString(16)
      .slice(0, 8);
    key = `_vn/fs/${h}/${basename(absPath)}`;
  } else {
    key = posix(rel);
  }
  const url = "/" + key.split("/").map(encodeURIComponent).join("/");
  return { key, url };
}

type Lit = string | number | boolean | null | Lit[] | { [k: string]: Lit };

class LitParser {
  i = 0;
  constructor(readonly s: string) {}
  ws() {
    for (;;) {
      while (this.i < this.s.length && /\s/.test(this.s[this.i]!)) this.i++;
      if (this.s.startsWith("//", this.i)) {
        const nl = this.s.indexOf("\n", this.i);
        this.i = nl < 0 ? this.s.length : nl + 1;
      } else if (this.s.startsWith("/*", this.i)) {
        const end = this.s.indexOf("*/", this.i + 2);
        this.i = end < 0 ? this.s.length : end + 2;
      } else return;
    }
  }
  fail(what: string): never {
    throw new Error(`${what} at offset ${this.i}`);
  }
  value(): Lit {
    this.ws();
    const c = this.s[this.i];
    if (c === "'" || c === '"' || c === "`") return this.str();
    if (c === "[") {
      this.i++;
      const out: Lit[] = [];
      for (;;) {
        this.ws();
        if (this.s[this.i] === "]") {
          this.i++;
          return out;
        }
        out.push(this.value());
        this.ws();
        if (this.s[this.i] === ",") this.i++;
        else if (this.s[this.i] !== "]") this.fail("expected , or ]");
      }
    }
    if (c === "{") {
      this.i++;
      const out: { [k: string]: Lit } = {};
      for (;;) {
        this.ws();
        if (this.s[this.i] === "}") {
          this.i++;
          return out;
        }
        let key: string;
        const q = this.s[this.i];
        if (q === "'" || q === '"') key = this.str();
        else {
          const m = /^[A-Za-z_$][\w$]*/.exec(this.s.slice(this.i));
          if (!m) this.fail("expected a property name");
          key = m[0];
          this.i += key.length;
        }
        this.ws();
        if (this.s[this.i] !== ":") this.fail(`expected : after ${key}`);
        this.i++;
        out[key] = this.value();
        this.ws();
        if (this.s[this.i] === ",") this.i++;
        else if (this.s[this.i] !== "}") this.fail("expected , or }");
      }
    }
    const m = /^(true|false|null|-?\d+(\.\d+)?)/.exec(this.s.slice(this.i));
    if (m) {
      this.i += m[0].length;
      return JSON.parse(m[0]);
    }
    this.fail("not a literal (import.meta.glob arguments must be literals — Vite's rule too)");
  }
  str(): string {
    const q = this.s[this.i++]!;
    let out = "";
    while (this.i < this.s.length && this.s[this.i] !== q) {
      const ch = this.s[this.i]!;
      if (q === "`" && ch === "$" && this.s[this.i + 1] === "{") this.fail("template interpolation in a glob argument");
      if (ch === "\\") {
        out += this.s[this.i + 1] ?? "";
        this.i += 2;
      } else {
        out += ch;
        this.i++;
      }
    }
    if (this.s[this.i] !== q) this.fail("unterminated string");
    this.i++;
    return out;
  }
}

function closingParen(s: string, open: number): number {
  let depth = 0;
  for (let i = open; i < s.length; i++) {
    const c = s[i]!;
    if (c === "'" || c === '"' || c === "`") {
      for (i++; i < s.length && s[i] !== c; i++) if (s[i] === "\\") i++;
    } else if (c === "/" && s[i + 1] === "/") {
      const nl = s.indexOf("\n", i);
      i = nl < 0 ? s.length : nl;
    } else if (c === "/" && s[i + 1] === "*") {
      const end = s.indexOf("*/", i + 2);
      i = end < 0 ? s.length : end + 1;
    } else if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") {
      depth--;
      if (depth === 0) return i + 1;
    }
  }
  return -1;
}

/** Whether an offset of `s` is inside a string, a template or a comment. */
function inText(s: string): (at: number) => boolean {
  const spans: [number, number][] = [];
  for (let i = 0; i < s.length; i++) {
    const c = s[i]!;
    const start = i;
    if (c === "'" || c === '"') {
      for (i++; i < s.length && s[i] !== c && s[i] !== "\n"; i++) if (s[i] === "\\") i++;
    } else if (c === "`") {
      for (i++; i < s.length && s[i] !== c; i++) if (s[i] === "\\") i++;
    } else if (c === "/" && s[i + 1] === "/") {
      const nl = s.indexOf("\n", i);
      i = nl < 0 ? s.length : nl;
    } else if (c === "/" && s[i + 1] === "*") {
      const end = s.indexOf("*/", i + 2);
      i = end < 0 ? s.length : end + 1;
    } else continue;
    spans.push([start, i]);
  }
  return (at) => spans.some(([from, to]) => at > from && at <= to);
}

const GLOB_OPTIONS = new Set(["eager", "import", "query", "as", "exhaustive", "base"]);
const GLOB_CHAR = /[*?[\]{}!]/;

export interface GlobContext {
  file: string;
  docRoot: string;
  /** Dev form: import each match by importer-relative path (prod imports by absolute path). */
  relativeSpecs?: boolean | undefined;
}

function splitGlob(pattern: string): [string, string] {
  const segs = pattern.split("/");
  const at = segs.findIndex((s) => GLOB_CHAR.test(s));
  if (at < 0) return [segs.slice(0, -1).join("/") || ".", segs[segs.length - 1]!];
  return [segs.slice(0, at).join("/") || ".", segs.slice(at).join("/")];
}

function globBase(pattern: string, ctx: GlobContext): string {
  if (pattern.startsWith("./") || pattern.startsWith("../")) return dirname(ctx.file);
  if (pattern.startsWith("/")) return ctx.docRoot;
  throw new Error(
    `import.meta.glob(${J(pattern)}): only relative ("./", "../") and root ("/") patterns are supported — ` +
      `an alias pattern needs resolving first, which Skathi's builder does not do yet`,
  );
}

function globFiles(pattern: string, ctx: GlobContext, exhaustive: boolean): string[] {
  const base = globBase(pattern, ctx);
  const [dir, glob] = splitGlob(pattern.startsWith("/") ? "." + pattern : pattern);
  const cwd = resolve(base, dir);
  if (!existsSync(cwd)) return [];
  const out: string[] = [];
  const throughModules = exhaustive || pattern.includes("node_modules");
  for (const rel of new Bun.Glob(glob).scanSync({ cwd, onlyFiles: true, dot: exhaustive })) {
    const p = posix(rel);
    if (!throughModules && p.split("/").includes("node_modules")) continue;
    out.push(resolve(cwd, rel));
  }
  return out;
}

function queryString(q: Lit | undefined): string {
  if (q === undefined || q === null || q === "") return "";
  if (typeof q === "string") return q.startsWith("?") ? q : `?${q}`;
  if (typeof q === "object" && !Array.isArray(q)) {
    const parts = Object.entries(q).map(([k, v]) => (v === true || v === "" ? k : `${k}=${String(v)}`));
    return parts.length ? `?${parts.join("&")}` : "";
  }
  throw new Error(`import.meta.glob: "query" must be a string or an object`);
}

/**
 * Expands every `import.meta.glob(...)` in `src` as Vite does; `null` when there is nothing to
 * expand. `base` rebases the keys; `node_modules` is skipped unless named or `exhaustive`.
 */
export function expandGlobs(src: string, ctx: GlobContext): { code: string; count: number; files: number } | null {
  if (!src.includes("import.meta.glob")) return null;
  const re = /\bimport\.meta\.glob\b/g;
  const header: string[] = [];
  let out = "";
  let last = 0;
  let call = 0;
  let files = 0;
  const lineOf = (i: number) => src.slice(0, i).split("\n").length;
  for (let m = re.exec(src); m; m = re.exec(src)) {
    const start = m.index;
    let i = start + m[0].length;
    while (/\s/.test(src[i] ?? "")) i++;
    if (src[i] === "<") {
      let depth = 0;
      for (; i < src.length; i++) {
        if (src[i] === "<") depth++;
        else if (src[i] === ">" && --depth === 0) {
          i++;
          break;
        }
      }
      while (/\s/.test(src[i] ?? "")) i++;
    }
    if (src[i] !== "(") continue; // a mention, not a call (`typeof import.meta.glob`)
    const end = closingParen(src, i);
    const where = `${ctx.file}:${lineOf(start)}`;
    if (end < 0) throw new Error(`${where}: unterminated import.meta.glob(`);
    const p = new LitParser(src.slice(i + 1, end - 1));
    let patterns: Lit;
    let options: Lit = {};
    try {
      patterns = p.value();
      p.ws();
      if (p.s[p.i] === ",") {
        p.i++;
        p.ws();
        if (p.i < p.s.length) options = p.value();
      }
      p.ws();
      if (p.s[p.i] === ",") p.i++;
      p.ws();
      if (p.i < p.s.length) p.fail("unexpected trailing argument");
    } catch (e) {
      throw new Error(`${where}: import.meta.glob: ${(e as Error).message}`);
    }
    const list = typeof patterns === "string" ? [patterns] : patterns;
    if (!Array.isArray(list) || !list.every((x) => typeof x === "string") || !list.length) {
      throw new Error(`${where}: import.meta.glob: the first argument must be a string or an array of strings`);
    }
    if (!options || typeof options !== "object" || Array.isArray(options)) {
      throw new Error(`${where}: import.meta.glob: the options must be an object literal`);
    }
    const opts = options as Record<string, Lit>;
    for (const k of Object.keys(opts)) {
      if (!GLOB_OPTIONS.has(k)) throw new Error(`${where}: import.meta.glob: unknown option ${J(k)}`);
    }
    let importName = opts.import as string | undefined;
    let query = opts.query;
    if (opts.as !== undefined) {
      // Vite 4's `as`, deprecated in Vite 5: `as: "raw" | "url"` == query + default.
      if (opts.as !== "raw" && opts.as !== "url") {
        throw new Error(`${where}: import.meta.glob: "as" must be "raw" or "url"`);
      }
      query = `?${opts.as}`;
      importName ??= "default";
    }
    const qs = (() => {
      try {
        return queryString(query);
      } catch (e) {
        throw new Error(`${where}: ${(e as Error).message}`);
      }
    })();
    const eager = opts.eager === true;
    const exhaustive = opts.exhaustive === true;
    const positive = (list as string[]).filter((x) => !x.startsWith("!"));
    const negative = (list as string[]).filter((x) => x.startsWith("!")).map((x) => x.slice(1));
    const matched = new Set<string>();
    try {
      for (const pat of positive) for (const f of globFiles(pat, ctx, exhaustive)) matched.add(f);
      for (const pat of negative) for (const f of globFiles(pat, ctx, true)) matched.delete(f);
    } catch (e) {
      throw new Error(`${where}: ${(e as Error).message}`);
    }
    matched.delete(resolve(ctx.file));
    const rooted = positive[0]!.startsWith("/");
    const keyBase =
      typeof opts.base === "string"
        ? resolve(opts.base.startsWith("/") ? ctx.docRoot : dirname(ctx.file), opts.base.replace(/^\//, "./"))
        : rooted
          ? ctx.docRoot
          : dirname(ctx.file);
    const keyed = [...matched].map((f) => {
      const rel = posix(relative(keyBase, f));
      const key = rooted && opts.base === undefined ? `/${rel}` : rel.startsWith("../") ? rel : `./${rel}`;
      if (!ctx.relativeSpecs) return { key, spec: posix(f) + qs };
      const near = posix(relative(dirname(ctx.file), f));
      return { key, spec: (near.startsWith("../") ? near : `./${near}`) + qs };
    });
    keyed.sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
    const entries = keyed.map(({ key, spec }, n) => {
      if (eager) {
        const v = `__sk_glob_${call}_${n}`;
        header.push(
          importName && importName !== "*"
            ? `import { ${importName === "default" ? "default" : importName} as ${v} } from ${J(spec)};`
            : `import * as ${v} from ${J(spec)};`,
        );
        return `${J(key)}: ${v}`;
      }
      const load = `() => import(${J(spec)})`;
      return `${J(key)}: ${importName && importName !== "*" ? `${load}.then((m) => m[${J(importName)}])` : load}`;
    });
    files += keyed.length;
    out += src.slice(last, start) + `({ ${entries.join(", ")} })`;
    last = end;
    re.lastIndex = end;
    call++;
  }
  if (!call) return null;
  out += src.slice(last);
  // A shebang has to stay on line 1.
  const bang = out.startsWith("#!") ? out.indexOf("\n") + 1 : 0;
  const code = out.slice(0, bang) + header.join("\n") + (header.length ? "\n" : "") + out.slice(bang);
  return { code, count: call, files };
}

/** The advisory prefix runtime.ts's `warnCompat` uses — one grep finds both. */
const ADVISE = "[skathi compat]";

function notSupportedError(what: string, why: string): string {
  const msg = `${what}: ${why}`;
  return (
    `(() => { const m = ${J(msg)}; console.warn(${J(ADVISE + " ")} + m); ` +
    `return typeof DOMException === "function" ? new DOMException(m, "NotSupportedError") ` +
    `: Object.assign(new Error(m), { name: "NotSupportedError" }); })()`
  );
}

const SHARED_WORKER_WHY = "SharedWorker is not available in Skathi — use a Worker";

export function sharedWorkerStubModule(id: string, url = false): string {
  if (url) {
    return `console.warn(${J(`${ADVISE} ${id}?sharedworker&url: ${SHARED_WORKER_WHY}`)});\nexport default ${J(`sk-unsupported:sharedworker/${id}`)};\n`;
  }
  return (
    `export default class SkSharedWorkerUnavailable {\n` +
    `  constructor() { throw ${notSupportedError(`new SharedWorker(${id}?sharedworker)`, SHARED_WORKER_WHY)}; }\n` +
    `}\n`
  );
}

/** `new SharedWorker(new URL("./w.ts", import.meta.url))` becomes the same named-error class as `?sharedworker`. */
export function stubSharedWorkerUrls(
  src: string,
  file: string,
  keepUrl = true,
): { code: string; count: number } | null {
  if (!/\bnew\s+SharedWorker\s*(?:<[\s\S]{0,400}?>\s*)?\(\s*new\s+URL\s*\(/.test(src)) return null;
  let count = 0;
  const text = inText(src);
  const code = src.replace(
    /\bnew\s+SharedWorker\s*(?:<[\s\S]{0,400}?>\s*)?\(\s*(new\s+URL\s*\(\s*(['"`])([^'"`]+)\2\s*,\s*import\.meta\.url\s*\))/g,
    (m, urlExpr: string, _q: string, spec: string, at: number) => {
      if (text(at)) return m;
      count++;
      const what = `new SharedWorker(new URL(${J(spec)}, import.meta.url)) in ${file}`;
      return `new (class SkSharedWorkerUnavailable { constructor() { throw ${notSupportedError(what, SHARED_WORKER_WHY)}; } })(${keepUrl ? urlExpr : J(spec)}`;
    },
  );
  return count ? { code, count } : null;
}

/** A worker or audio worklet module bundled apart from the app; a worker is a module worker or a classic one. */
export type ScriptKind = "worklet" | "worker" | "module-worker";

/**
 * The payload key and URL of a worker's or worklet module's bundle. The source never ships, so the key
 * is addressed by the source's place in the app (and, for a worker, by its kind: one file can be both a
 * classic and a module worker), under the prefix dev maps to files outside the document root.
 */
export function scriptAsset(absPath: string, docRoot: string, kind: ScriptKind): { key: string; url: string } {
  const place = posix(relative(docRoot, absPath));
  const h = createHash("sha256")
    .update(kind === "worklet" ? place : `${kind}:${place}`)
    .digest("hex")
    .slice(0, 8);
  const key = `_vn/fs/${h}/${basename(absPath).replace(/\.[cm]?[jt]sx?$/i, "")}.js`;
  return { key, url: "/" + key.split("/").map(encodeURIComponent).join("/") };
}

export const SCRIPT_LABEL: Record<ScriptKind, string> = {
  worklet: "audio worklet module",
  worker: "worker",
  "module-worker": "module worker",
};

/** "a worker", "an audio worklet module"; "A"/"An" at the start of a sentence. */
export const withArticle = (label: string, capital = false): string =>
  `${/^[aeiou]/i.test(label) ? "an" : "a"} ${label}`.replace(/^a/, (a) => (capital ? "A" : a));

/** `?worker`: Vite's constructor, which makes a module worker (`new W({ name })`). */
export function workerConstructorModule(url: string): string {
  return (
    `const url = ${J(url)};\n` +
    `export default function WorkerWrapper(options) {\n` +
    `  return new Worker(url, { type: "module", name: options?.name });\n` +
    `}\n`
  );
}

/**
 * A module worker's bundle as the one classic script a worker evaluates, with module semantics: strict,
 * `this` undefined, its declarations local, top-level await, and a failure reported as the worker's error.
 */
export function moduleWorkerScript(body: string): string {
  return `(async function () {\n"use strict";\n${body}\n}).call(undefined).catch((e) => reportError(e));\n`;
}

/** A worker's `import.meta.url` is its own URL; the rest of `import.meta` stays the app's. */
export function workerDefines(define: Record<string, string> | undefined): Record<string, string> {
  const out: Record<string, string> = { ...define, "import.meta.url": "self.location.href" };
  const meta = out["import.meta"];
  if (meta !== undefined) {
    try {
      const value = JSON.parse(meta) as unknown;
      if (value && typeof value === "object" && !Array.isArray(value)) {
        const { url: _url, ...rest } = value as Record<string, unknown>;
        out["import.meta"] = J(rest);
      }
    } catch {}
  }
  return out;
}

const WORKER_URL =
  /\bnew\s+Worker\s*(?:<[\s\S]{0,400}?>\s*)?\(\s*(new\s+URL\s*\(\s*(['"`])([^'"`$\n]+\.[cm]?[jt]sx?)\2\s*,\s*import\.meta\.url\s*\)(?:\s*\.\s*(?:href|toString\s*\(\s*\)))?)/g;

/** Whether the arguments of `new Worker(…)` after its URL ask for a module worker. */
function workerOptionsModule(text: string, where: string): boolean {
  const unclear = () =>
    new Error(
      `${where}: the options of new Worker(…) are not an object literal with "type" written out, so the build ` +
        `cannot tell a module worker from a classic one — write { type: "module", … } in the call ` +
        `(or leave "type" out for a classic worker)`,
    );
  const file = ts.createSourceFile("options.ts", `[${text}\n]`, ts.ScriptTarget.Latest, false, ts.ScriptKind.TS);
  const statement = file.statements[0];
  if (file.statements.length !== 1 || !statement || !ts.isExpressionStatement(statement)) throw unclear();
  if (!ts.isArrayLiteralExpression(statement.expression)) throw unclear();
  let options: ts.Expression | undefined = statement.expression.elements[0];
  if (!options) return false;
  while (ts.isParenthesizedExpression(options) || ts.isAsExpression(options) || ts.isSatisfiesExpression(options))
    options = options.expression;
  if (!ts.isObjectLiteralExpression(options)) throw unclear();
  let type: string | undefined;
  for (const property of options.properties) {
    const name = property.name;
    if (!name || ts.isComputedPropertyName(name)) throw unclear();
    if (name.text !== "type") continue;
    if (!ts.isPropertyAssignment(property) || !ts.isStringLiteralLike(property.initializer)) throw unclear();
    type = property.initializer.text;
  }
  if (type === undefined || type === "classic") return false;
  if (type === "module") return true;
  throw new Error(`${where}: new Worker(…): "type" must be "module" or "classic"`);
}

/** The offset after the whitespace and comments at `i`. */
function skipTrivia(s: string, i: number): number {
  for (;;) {
    while (i < s.length && /\s/.test(s[i]!)) i++;
    if (s.startsWith("//", i)) {
      const nl = s.indexOf("\n", i);
      i = nl < 0 ? s.length : nl + 1;
    } else if (s.startsWith("/*", i)) {
      const end = s.indexOf("*/", i + 2);
      i = end < 0 ? s.length : end + 2;
    } else return i;
  }
}

/**
 * `new Worker(new URL("./w.ts", import.meta.url), options)`: the URL argument, with a trailing `.href`,
 * becomes `expr(…)`, an expression for the URL of the worker's bundle (null leaves it as written). The
 * options stay as written; a literal `type: "module"` makes it a module worker. `module()` reads them,
 * and throws when they do not say: only a worker that gets a bundle needs to ask.
 */
export function rewriteWorkerUrls(
  code: string,
  file: string,
  expr: (spec: string, module: () => boolean) => string | null,
): { code: string; count: number } | null {
  if (!/\bnew\s+Worker\s*(?:<[\s\S]{0,400}?>\s*)?\(\s*new\s+URL\s*\(/.test(code)) return null;
  let out = "";
  let last = 0;
  let count = 0;
  const text = inText(code);
  for (const m of code.matchAll(WORKER_URL)) {
    const start = m.index;
    if (text(start)) continue;
    const urlAt = start + m[0].length - m[1]!.length;
    const urlEnd = start + m[0].length;
    const close = closingParen(code, code.lastIndexOf("(", urlAt - 1));
    const after = close < 0 ? "" : code.slice(urlEnd, close - 1);
    const comma = skipTrivia(after, 0);
    const where = `${file}:${code.slice(0, start).split("\n").length}`;
    const replacement = expr(m[3]!, () => after[comma] === "," && workerOptionsModule(after.slice(comma + 1), where));
    if (replacement === null) continue;
    out += code.slice(last, urlAt) + replacement;
    last = urlEnd;
    count++;
  }
  return count ? { code: out + code.slice(last), count } : null;
}

const ADD_MODULE_URL =
  /(\.addModule\s*\(\s*)new\s+URL\s*\(\s*(['"`])([^'"`$\n]+\.[cm]?[jt]sx?)\2\s*,\s*import\.meta\.url\s*\)(?:\s*\.\s*(?:href|toString\s*\(\s*\)))?/g;

/**
 * `audioWorklet.addModule(new URL("./m.ts", import.meta.url))`: the URL argument, with a trailing
 * `.href`, becomes `expr(spec)`, an expression for the URL as a string. A script URL anywhere else
 * is left alone.
 */
export function rewriteWorkletUrls(
  code: string,
  expr: (spec: string) => string,
): { code: string; count: number } | null {
  if (!code.includes("addModule")) return null;
  let count = 0;
  const out = code.replace(ADD_MODULE_URL, (_m, head: string, _q: string, spec: string) => {
    count++;
    return head + expr(spec);
  });
  return count ? { code: out, count } : null;
}

export interface ScriptOptions {
  /** The build's output directory: worklet bundles go to `worklets/` in it, worker bundles to `workers/`. */
  outDir: string;
  minify: boolean;
  checkBundle?: boolean;
  define?: Record<string, string> | undefined;
  /** The file the app's build maps a bare module name to, for every importer; a script's bundle resolves it the same way. */
  alias?: ((spec: string) => string | undefined) | undefined;
  /** Keeps the source map of a worker's bundle and returns the script with the name of it. */
  mapped?: (key: string, script: string, bundle: { code: string; map: RawSourceMap }) => string;
  /** Of the files of a bundle, for its map. */
  sourceLoaded?: ShapesOptions["sourceLoaded"];
  /** By asset key: the scripts a build imported and `bundleScripts` has yet to build. */
  pending: Map<string, { file: string; kind: ScriptKind }>;
}

/** What `bundleScripts` built: the bundle at `path` is packed under `key`; `inputs` are the modules in it. */
export interface BuiltScript {
  kind: ScriptKind;
  key: string;
  /** The entry's source file. */
  file: string;
  path: string;
  inputs: string[];
  mapped?: { code: string; map: RawSourceMap };
}

/** What a builder lists beside assets.json (`scripts.json`): the worker and worklet bundles among the assets. */
export interface ScriptRecord {
  kind: ScriptKind;
  key: string;
  source: string;
}

export const scriptRecords = (built: Iterable<{ kind: ScriptKind; key: string; file: string }>): ScriptRecord[] =>
  [...built]
    .map(({ kind, key, file }) => ({ kind, key, source: file }))
    .sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));

const SCRIPT_ENTRY = "sk-script-entry";

async function bundleScript(
  o: ShapesOptions,
  file: string,
  kind: ScriptKind,
  loaded: ((absPath: string, kind: ScriptKind) => void) | undefined,
): Promise<Pick<BuiltScript, "inputs" | "mapped"> & { code: string }> {
  const label = SCRIPT_LABEL[kind];
  const inputs = new Set<string>();
  const shapes: ShapesOptions = {
    ...o,
    intrinsics: kind === "worklet" ? undefined : o.intrinsics,
    dev: false,
    sourceLoaded: o.scripts.sourceLoaded,
    svgDefault: "url",
    compileSfc: () => {
      throw new Error(`${withArticle(label)} cannot import a component`);
    },
    inlined: (abs) => loaded?.(abs, kind),
    classicScript: kind === "worker" ? file : undefined,
    shaders:
      kind === "worklet"
        ? {
            load: (shader) =>
              Promise.reject(
                new Error(
                  `${posix(relative(o.wsRoot, shader))}: ${withArticle(label)} cannot import a window.gpu shader: it has no WebGPU, so import the .slang file on the page or in a worker and load it there`,
                ),
              ),
          }
        : o.shaders && { load: (shader) => o.shaders!.load(shader, (abs) => loaded?.(abs, kind)) },
  };
  const module = kind === "module-worker";
  const alias = o.scripts.alias;
  const result = await Bun.build({
    entrypoints: [module ? SCRIPT_ENTRY : file],
    format: module ? "esm" : "iife",
    target: "browser",
    sourcemap: o.scripts.checkBundle || o.scripts.mapped ? "external" : "none",
    minify: o.scripts.minify ? { whitespace: true, identifiers: true, syntax: true } : false,
    define: kind === "worklet" ? (o.scripts.define ?? {}) : workerDefines(o.scripts.define),
    plugins: [
      {
        name: "sk-script-inputs",
        setup(build: Bun.PluginBuilder) {
          // The entry only imports the module, so the bundle exports nothing.
          build.onResolve({ filter: /^sk-script-entry$/ }, (args: Bun.OnResolveArgs) => ({
            path: args.path,
            namespace: "sk-script",
          }));
          build.onLoad({ filter: /.*/, namespace: "sk-script" }, () => ({
            contents: `import ${J(posix(file))};\n`,
            loader: "js",
          }));
          if (kind !== "worklet") {
            build.onResolve({ filter: /^(?:skathi|native):/ }, (args: Bun.OnResolveArgs) => ({
              path: workerModuleFile(args.path, args.importer ? posix(relative(o.docRoot, args.importer)) : ""),
            }));
          }
          if (alias) {
            build.onResolve({ filter: /^[^./]/ }, (args: Bun.OnResolveArgs) => {
              const path = alias(args.path);
              return path === undefined ? undefined : { path };
            });
          }
          build.onLoad({ filter: /.*/ }, (args: Bun.OnLoadArgs) => {
            inputs.add(resolve(args.path));
            loaded?.(args.path, kind);
            return undefined;
          });
        },
      },
      viteShapesPlugin(shapes),
      packageMaps(o.conditions ?? []),
    ],
    throw: false,
  });
  const fail = (why: string) =>
    new Error(
      `${posix(relative(o.wsRoot, file))}: the ${label} did not bundle: ${why}\n` +
        `${withArticle(label, true)} is built into one self-contained script, so everything it imports must be inlinable.`,
    );
  if (!result.success) throw fail(result.logs.map(String).join("\n"));
  const entry = result.outputs.find((out) => out.kind === "entry-point");
  const map = result.outputs.find((out) => out.kind === "sourcemap");
  const extra = result.outputs.filter((out) => out !== entry && out !== map);
  if (extra.length || !entry) {
    throw fail(
      `it imports a file that is not script, JSON or a packed asset (${extra.map((out) => basename(out.path)).join(", ")}), ` +
        `and a script built apart from the app has nowhere to load one from`,
    );
  }
  const text = (await entry.text()).replace(/\n\/\/# debugId=[0-9A-Fa-f]+\n$/, "");
  const code = module ? moduleWorkerScript(text) : text;
  if (module) {
    try {
      new Function(code);
    } catch (e) {
      throw fail(`its bundle is not a script a worker can evaluate: ${(e as Error).message}`);
    }
  }
  return {
    code,
    inputs: [...inputs],
    ...(map && { mapped: { code: text, map: JSON.parse(await map.text()) as RawSourceMap } }),
  };
}

/**
 * Builds each worker and worklet module the last build imported, and the ones they import in turn,
 * into the one script its scope evaluates (imports inlined, TypeScript transpiled), and lists it as
 * an asset. A build inside a plugin's hook never settles in Bun, so the builders call this once
 * theirs has returned. `loaded` sees every file a bundle reads.
 */
export async function bundleScripts(
  o: ShapesOptions,
  loaded?: (absPath: string, kind: ScriptKind) => void,
): Promise<BuiltScript[]> {
  const built: BuiltScript[] = [];
  const done = new Set<string>();
  while (o.scripts.pending.size) {
    const batch = [...o.scripts.pending];
    o.scripts.pending.clear();
    for (const [key, { file, kind }] of batch) {
      if (done.has(key)) continue;
      done.add(key);
      const { code, ...script } = await bundleScript(o, file, kind, loaded);
      const path = join(o.scripts.outDir, kind === "worklet" ? "worklets" : "workers", ...key.split("/").slice(2));
      mkdirSync(dirname(path), { recursive: true });
      const mapped = kind !== "worklet" && script.mapped && o.scripts.mapped?.(key, code, script.mapped);
      writeAtomic(path, mapped || code);
      o.assets.set(key, path);
      built.push({ kind, key, file, path, ...script });
    }
  }
  return built;
}

const WASM_WHY = "WebAssembly is out of scope for Skathi; " + "the native replacement is a host binding";

export function wasmStubModule(id: string, query: Set<string>): string {
  const advise = `console.warn(${J(`${ADVISE} ${id}: not bundled — ${WASM_WHY}`)});\n`;
  if (query.has("url")) return advise + `export default ${J(`sk-unsupported:wasm/${id}`)};\n`;
  return advise + `export default function init() { return Promise.reject(${notSupportedError(id, WASM_WHY)}); }\n`;
}

export function svgDefaultOf(appPkg: Record<string, unknown> | null): "component" | "url" {
  if (!appPkg) return "url";
  for (const k of ["dependencies", "devDependencies"]) {
    const deps = appPkg[k];
    if (deps && typeof deps === "object" && "vite-svg-loader" in (deps as object)) return "component";
  }
  return "url";
}

export function svgAsSfc(svg: string): string {
  const body = svg
    .replace(/<\?xml[\s\S]*?\?>/g, "")
    .replace(/<!DOCTYPE[^>]*>/gi, "")
    .replace(/<!--[\s\S]*?-->/g, "")
    // vite-svg-loader's rewrite: a `<style>` inside the SVG must survive the template compiler.
    .replace(/<style/g, '<component is="style"')
    .replace(/<\/style>/g, "</component>")
    .trim();
  return `<template>${body}</template>`;
}

export interface ShapesOptions {
  viteAssets?: boolean;
  conditions?: string[];
  intrinsics?: IntrinsicsLowering | undefined;
  lowered?: (file: string, before: string, after: string, edits: Edit[]) => void;
  sourceLoaded?: ((file: string, source: string, transformed: string) => void) | undefined;
  /** The document root: where `sk.config.json` / `index.html` live. URLs and `/` globs start here. */
  docRoot: string;
  wsRoot: string;
  svgDefault: "component" | "url";
  compileSfc: (
    absPath: string,
    source: string,
  ) => { contents: string; loader: "js" | "ts" } | Promise<{ contents: string; loader: "js" | "ts" }>;
  assets: Map<string, string>;
  notes: Map<string, number>;
  scripts: ScriptOptions;
  /** The dev builder: one module per file, imports left to its registry. */
  dev?: boolean | undefined;
  /** Called with each file a `?query` import builds into its importer, so a watcher can rebuild the importer. */
  inlined?: ((absPath: string) => void) | undefined;
  /** The entry of a classic worker's bundle: its top-level `this` is the worker's global, not a module's `undefined`. */
  classicScript?: string | undefined;
  /** Where `.slang` imports compile to; without it a `.slang` import fails the build. */
  shaders?: ShaderImports | undefined;
}

/**
 * Resolves an import specifier as the bundler does (tsconfig `paths`, package `exports`, browser
 * field). build.ts calls it directly because its per-module builds leave imports external.
 */
export function resolveImport(
  spec: string,
  fromDir: string,
  conditions?: string[],
  kind?: Bun.ImportKind,
): string | null {
  const mapped = packageSubpath(spec, fromDir, conditions, kind);
  if (mapped) return mapped;
  try {
    return Bun.resolveSync(spec, fromDir);
  } catch {
    return null;
  }
}

export const importerDir = (args: { resolveDir?: string; importer?: string }, fallback: string) =>
  args.resolveDir || (args.importer ? dirname(args.importer) : fallback);

const NS = "sk-vite";
const KINDS = ["raw", "url", "inline", "worker", "sharedworker", "worklet", "component", "init", "sk-worker"];

function note(o: ShapesOptions, what: string) {
  o.notes.set(what, (o.notes.get(what) ?? 0) + 1);
}

export function loaderOf(path: string): "ts" | "tsx" | "js" | "jsx" {
  const ext = extname(path).toLowerCase();
  if (ext === ".tsx") return "tsx";
  if (ext === ".jsx") return "jsx";
  if (ext === ".ts" || ext === ".mts" || ext === ".cts") return "ts";
  return "js";
}

export function transformSource(
  code: string,
  file: string,
  o: Pick<
    ShapesOptions,
    "docRoot" | "wsRoot" | "notes" | "dev" | "viteAssets" | "classicScript" | "intrinsics" | "lowered"
  > & {
    assets?: Map<string, string> | undefined;
  },
): string | null {
  const classic = o.classicScript !== undefined && resolve(file) === resolve(o.classicScript);
  const esm = normalizeModuleThis(code, file, classic ? "globalThis" : undefined);
  const edits: Edit[] = [];
  const lowered = o.intrinsics?.lower(file, esm ?? code, edits);
  if (lowered != null) o.lowered?.(file, esm ?? code, lowered, edits);
  let changed = esm !== null || lowered != null;
  code = lowered ?? esm ?? code;
  const hot = o.dev ? preserveDevHot(code, file) : null;
  if (hot !== null) {
    changed = true;
    code = hot;
  }
  const add = (what: string, n: number) => o.notes.set(what, (o.notes.get(what) ?? 0) + n);
  const g = expandGlobs(code, { file, docRoot: o.docRoot, relativeSpecs: o.dev });
  if (g) {
    code = g.code;
    changed = true;
    add("import.meta.glob calls expanded", g.count);
    add("import.meta.glob files matched", g.files);
  }
  const s = stubSharedWorkerUrls(code, posix(relative(o.wsRoot, file)));
  if (s) {
    code = s.code;
    changed = true;
    add("new SharedWorker(new URL(…)) stubbed (SharedWorker is not available)", s.count);
  }
  const imports: string[] = [];
  const w = rewriteWorkerUrls(code, posix(relative(o.wsRoot, file)), (spec, module) => {
    const abs = resolve(dirname(file), spec);
    if (!existsSync(abs) || !statSync(abs).isFile()) return null;
    const name = `__sk_worker_${imports.length}`;
    imports.push(`import ${name} from ${J(`${posix(abs)}?sk-worker=${module() ? "module" : "classic"}`)};`);
    return name;
  });
  if (w) {
    code = w.code;
    add("new Worker(new URL(…)) (bundled as a worker asset)", w.count);
  }
  const a = rewriteWorkletUrls(code, (spec) => {
    const name = `__sk_worklet_${imports.length}`;
    imports.push(`import ${name} from ${J(posix(resolve(dirname(file), spec)) + "?worklet")};`);
    return name;
  });
  if (a) {
    code = a.code;
    add("addModule(new URL(…)) (bundled as a worklet asset)", a.count);
  }
  if (imports.length) {
    // A shebang has to stay on line 1.
    const bang = code.startsWith("#!") ? code.indexOf("\n") + 1 : 0;
    code = code.slice(0, bang) + imports.join("\n") + "\n" + code.slice(bang);
    changed = true;
  }
  const u = rewriteAssetUrls(code, file, o.docRoot, o.assets, o.viteAssets);
  if (u) {
    code = u.code;
    changed = true;
    add("new URL(…, import.meta.url) (packed as an asset)", u.count);
  }
  return changed ? code : null;
}

/** Bun plugin for the import shapes above. Register it BEFORE the SFC plugin. */
export function viteShapesPlugin(o: ShapesOptions) {
  const idOf = (abs: string) => posix(relative(o.wsRoot, abs));
  const urlModule = (abs: string) => {
    const { key, url } = assetKey(abs, o.docRoot);
    o.assets.set(key, realpathSync(abs));
    return `export default ${J(url)};\n`;
  };
  return {
    name: "sk-vite-shapes",
    setup(build: Bun.PluginBuilder) {
      // A `?query` specifier: the query stays in the path of our own namespace, since Bun keys modules
      // by path (`a.svg?raw` and `a.svg` would collapse) and pluginData does not reach onLoad in Bun 1.4.
      build.onResolve({ filter: /\?[\w&=.-]+$/ }, (args: Bun.OnResolveArgs) => {
        const q = args.path.lastIndexOf("?");
        const bare = args.path.slice(0, q);
        const params = new Set(
          args.path
            .slice(q + 1)
            .split("&")
            .map((p: string) => p.split("=")[0]),
        );
        if (![...params].some((p) => KINDS.includes(p as string))) return undefined;
        const real = resolveImport(bare, importerDir(args, o.docRoot), o.conditions, args.kind);
        if (real === null) return undefined; // let Bun report the unresolvable import itself
        o.inlined?.(real);
        return { path: `${real}?${args.path.slice(q + 1)}`, namespace: NS };
      });
      build.onLoad({ filter: /.*/, namespace: NS }, async (args: Bun.OnLoadArgs) => {
        const q = args.path.lastIndexOf("?");
        const file = args.path.slice(0, q);
        const params = new Set<string>(
          args.path
            .slice(q + 1)
            .split("&")
            .map((p: string) => p.split("=")[0]!),
        );
        const id = idOf(file);
        const isWasm = /\.wasm$/i.test(file);
        if (params.has("sharedworker")) {
          note(o, `?sharedworker stubbed (SharedWorker is not available)`);
          return { contents: sharedWorkerStubModule(id, params.has("url")), loader: "js" };
        }
        const queued = params.has("worker")
          ? "module-worker"
          : params.has("worklet")
            ? "worklet"
            : params.has("sk-worker")
              ? new URLSearchParams(args.path.slice(q + 1)).get("sk-worker") === "module"
                ? "module-worker"
                : "worker"
              : null;
        if (queued) {
          const { key, url } = scriptAsset(file, o.docRoot, queued);
          o.scripts.pending.set(key, { file, kind: queued });
          if (params.has("worker") && !params.has("url")) {
            note(o, `?worker (bundled as a module worker)`);
            return { contents: workerConstructorModule(url), loader: "js" };
          }
          if (params.has("worker")) note(o, `?worker&url (bundled as a module worker)`);
          else if (queued === "worklet") note(o, `?worklet (bundled and packed as an asset)`);
          return { contents: `export default ${J(url)};\n`, loader: "js" };
        }
        if (isWasm) {
          note(o, `.wasm stubbed (WebAssembly out of scope)`);
          return { contents: wasmStubModule(id, params), loader: "js" };
        }
        if (params.has("raw")) {
          note(o, `?raw`);
          return { contents: `export default ${J(await Bun.file(file).text())};\n`, loader: "js" };
        }
        if (params.has("component") && /\.svg$/i.test(file)) {
          note(o, `.svg as a component`);
          return o.compileSfc(file + ".vue", svgAsSfc(await Bun.file(file).text()));
        }
        if (params.has("inline")) {
          note(o, `?inline`);
          if (/\.css$/i.test(file))
            return { contents: `export default ${J(await Bun.file(file).text())};\n`, loader: "js" };
          const bytes = Buffer.from(await Bun.file(file).arrayBuffer());
          const mime = Bun.file(file).type.split(";")[0] || "application/octet-stream";
          return {
            contents: `export default ${J(`data:${mime};base64,${bytes.toString("base64")}`)};\n`,
            loader: "js",
          };
        }
        note(o, `?url (packed as an asset)`);
        return { contents: urlModule(file), loader: "js" };
      });
      build.onLoad({ filter: /\.svg$/i }, async (args: Bun.OnLoadArgs) => {
        if (o.svgDefault === "component") {
          note(o, `.svg as a component`);
          return o.compileSfc(args.path + ".vue", svgAsSfc(await Bun.file(args.path).text()));
        }
        note(o, `asset URL (packed as an asset)`);
        return { contents: urlModule(args.path), loader: "js" };
      });
      build.onLoad({ filter: /\.slang$/i }, async (args: Bun.OnLoadArgs) => {
        if (!o.shaders)
          throw new Error(
            `${idOf(args.path)}: this build has no window.gpu shader compiler, so a .slang file cannot be imported here: build the app with sk dev or sk build`,
          );
        o.inlined?.(args.path);
        return { contents: await o.shaders.load(args.path), loader: "js" };
      });
      // Any other asset: its URL (Bun's file loader would emit a hashed copy nothing packs).
      build.onLoad({ filter: ASSET_EXT }, (args: Bun.OnLoadArgs) => {
        note(o, `asset URL (packed as an asset)`);
        return { contents: urlModule(args.path), loader: "js" };
      });
      build.onLoad({ filter: /\.toml$/i }, async (args: Bun.OnLoadArgs) =>
        tomlModule(await Bun.file(args.path).text()),
      );
      build.onLoad({ filter: /\.wasm$/i }, (args: Bun.OnLoadArgs) => {
        note(o, `.wasm stubbed (WebAssembly out of scope)`);
        return { contents: wasmStubModule(idOf(args.path), new Set()), loader: "js" };
      });
      build.onLoad({ filter: /\.[cm]?[jt]sx?$/ }, async (args: Bun.OnLoadArgs) => {
        // A Svelte rune module is the Svelte plugin's to compile.
        if (/\.svelte\.[jt]s$/.test(args.path)) return undefined;
        const src = await Bun.file(args.path).text();
        const code =
          src.includes("import.meta.glob") ||
          src.includes("new URL") ||
          src.includes("this") ||
          (o.intrinsics && src.includes("skathi:intrinsics")) ||
          (o.dev && src.includes("hot"))
            ? transformSource(src, args.path, o)
            : null;
        o.sourceLoaded?.(args.path, src, code ?? src);
        return code === null ? undefined : { contents: code, loader: loaderOf(args.path) };
      });
    },
  };
}

export const LEAF_IMPORT = new RegExp(`\\.(?:json|toml|svg|wasm|slang)$|${ASSET_EXT.source}`, "i");

export interface DevImportsOptions {
  conditions?: string[];
  srcDir: string;
  preseeded: (spec: string) => boolean;
  inlined?: (absPath: string) => void;
  /** Registry id of the npm module a bare import outside the source root loads; undefined leaves the specifier as written. */
  npmId?: (spec: string, absPath: string, fromDir: string, kind: Bun.ImportKind) => string | undefined;
}

/**
 * The dev builder's resolution: each file is built with every import external, so this does what
 * prod's bundle does. A tsconfig `paths` alias into the source root becomes the importer-relative
 * path (one graph edge, one instance); data and asset files are built into the importer (register
 * `viteShapesPlugin` first); an npm import gets the id `npmId` gives it.
 */
export function devImportsPlugin(o: DevImportsOptions) {
  const inSrc = (abs: string) => {
    const rel = relative(o.srcDir, abs);
    return !!rel && !rel.startsWith("..") && !isAbsolute(rel) && !rel.split(sep).includes("node_modules");
  };
  return {
    name: "sk-dev-imports",
    setup(build: Bun.PluginBuilder) {
      build.onResolve({ filter: LEAF_IMPORT }, (args: Bun.OnResolveArgs) => {
        if (args.kind === "entry-point-build") return undefined;
        const abs = resolveImport(args.path, importerDir(args, o.srcDir), o.conditions, args.kind);
        if (abs === null || !isAbsolute(abs)) return undefined; // external: build.ts reports the miss
        o.inlined?.(abs);
        return { path: abs };
      });
      // Bare specifiers only: an absolute path is the entry point (Windows `C:\…` starts with a letter).
      // `node:` stays out of the filter: a plugin that sees Bun's own `node:module` import makes it a real require.
      build.onResolve({ filter: /^(?!node:)[^./\\]/ }, (args: Bun.OnResolveArgs) => {
        if (args.kind === "entry-point-build" || isAbsolute(args.path) || o.preseeded(args.path)) return undefined;
        const from = importerDir(args, o.srcDir);
        const abs = resolveImport(args.path, from, o.conditions, args.kind);
        if (abs === null || !isAbsolute(abs)) return undefined;
        if (!inSrc(abs)) {
          if (/\.css$/i.test(abs)) return undefined;
          const id = o.npmId?.(args.path, abs, from, args.kind);
          return id === undefined ? undefined : { path: id, external: true };
        }
        const rel = posix(relative(from, abs));
        return { path: rel.startsWith("../") ? rel : `./${rel}`, external: true };
      });
    },
  };
}

export const GLOB_TRIPWIRE = "__sk_import_meta_glob_unexpanded";

// Bun builds each `import * as ns` / `import()` namespace as a plain `{}` without `__esModule` or
// toStringTag "Module", so Vue's defineAsyncComponent mounts the namespace itself. Mark them as modules.

const BUN_EXPORT_HELPER =
  /(\(\s*([\w$]+)\s*,\s*([\w$]+)\s*\)\s*=>\s*\{)(\s*for\s*\(\s*var\s+([\w$]+)\s+in\s+\3\s*\)\s*[\w$]+\(\s*\2\s*,\s*\5\s*,\s*\{\s*get\s*:\s*\3\[\5\]\s*,\s*enumerable\s*:\s*(?:!0|true)\s*,\s*configurable\s*:\s*(?:!0|true))/g;
const BUN_EXPORT_SIGNATURE =
  /get\s*:\s*([\w$]+)\[([\w$]+)\]\s*,\s*enumerable\s*:\s*(?:!0|true)\s*,\s*configurable\s*:\s*(?:!0|true)\s*,\s*set\s*:\s*[\w$]+\.bind\(\s*\1\s*,\s*\2\s*\)/;

/** Makes every namespace object a bundle builds look like a module namespace. Throws on an unrecognised `__export` helper shape, so a Bun upgrade fails the build. */
export function tagModuleNamespaces(bundle: string, edits?: Edit[]): { code: string; count: number } {
  let count = 0;
  const code = bundle.replace(
    BUN_EXPORT_HELPER,
    (_m, head: string, target: string, _all: string, loop: string, _key: string, offset: number) => {
      count++;
      const tag =
        `Object.setPrototypeOf(${target},null),` +
        `Object.defineProperty(${target},Symbol.toStringTag,{value:"Module"});`;
      edits?.push({ start: offset + head.length, end: offset + head.length, text: tag });
      return head + tag + loop;
    },
  );
  if (count === 0 && BUN_EXPORT_SIGNATURE.test(bundle)) {
    throw new Error(
      "the bundle's __export helper is not in the shape vitecompat.ts tagModuleNamespaces knows: " +
        'namespace objects would lack Symbol.toStringTag "Module", and defineAsyncComponent(() => import(…)) ' +
        "would render nothing — update BUN_EXPORT_HELPER for this Bun version",
    );
  }
  return { code, count };
}

const IMPORT_RULE = /@import\s+(?:url\(\s*(['"]?)([^'")]+)\1\s*\)|(['"])([^'"]+)\3)\s*([^;]*);/g;

const CSS_URL = /\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\burl\(\s*(['"]?)([^'")]*)\1\s*\)/gi;

/**
 * Rewrites a sheet's relative `url()`s as Vite does: resolved against the sheet's file and made
 * root-relative. Absolute, rooted, `data:`, `#fragment`, aliased URLs and `@import url(...)` are left alone.
 */
export function rebaseCssUrls(css: string, from: string, docRoot: string, assets?: Map<string, string>): string {
  if (!/url\(/i.test(css)) return css;
  const dir = dirname(from.replace(/\?.*$/, ""));
  return css.replace(CSS_URL, (whole, q: string, url: string, at: number, all: string) => {
    if (url === undefined) return whole;
    const u = url.trim();
    if (!u || u.includes("(") || u.startsWith("//") || /^([a-z][a-z0-9+.-]*:|[#~@]|%23)/i.test(u)) return whole;
    if (/@import\s*$/i.test(all.slice(Math.max(0, at - 16), at))) return whole;
    const [path, tail] = (() => {
      const i = u.search(/[?#]/);
      return i < 0 ? [u, ""] : [u.slice(0, i), u.slice(i)];
    })();
    let decoded: string;
    try {
      decoded = decodeURIComponent(path);
    } catch {
      return whole;
    }
    const abs = u.startsWith("/") ? resolve(docRoot, "." + decoded) : resolve(dir, decoded);
    if (assets && existsSync(abs) && statSync(abs).isFile()) {
      const { key, url: packedUrl } = assetKey(abs, docRoot);
      assets.set(key, abs);
      return `url(${q || '"'}${packedUrl}${tail}${q || '"'})`;
    }
    if (u.startsWith("/")) return whole;
    const rel = relative(resolve(docRoot), abs);
    const out =
      rel && !rel.startsWith("..") && !isAbsolute(rel)
        ? `/${rel.split(sep).join("/")}`
        : `file:///${abs.split(sep).join("/").replace(/^\/+/, "")}`;
    return `url(${q || '"'}${out}${tail}${q || '"'})`;
  });
}

/** Inlines every local `@import` in `css` recursively, as postcss-import does (sk-css would drop it as an unknown at-rule). */
export function inlineCssImports(
  css: string,
  from: string,
  docRoot: string,
  warn: (m: string) => void,
  seen: Set<string> = new Set([resolve(from)]),
  assets?: Map<string, string>,
  checkSource?: ((file: string) => void) | undefined,
  stack = new Set([resolve(from)]),
): string {
  css = rebaseCssUrls(css, from, docRoot, assets);
  if (!css.includes("@import")) return css;
  return css.replace(
    IMPORT_RULE,
    (whole, _q1, urlSpec: string | undefined, _q2, strSpec: string | undefined, media: string) => {
      const spec = (urlSpec ?? strSpec ?? "").trim();
      if (/^(https?:)?\/\//i.test(spec) || spec.startsWith("data:")) return whole;
      let target: string | null = null;
      const clean = spec.replace(/^~/, "").replace(/[?#].*$/, "");
      try {
        if (clean.startsWith("/")) target = join(docRoot, clean);
        else if (clean.startsWith(".")) target = resolve(dirname(from), clean);
        else target = resolveImport(clean, dirname(from));
      } catch {
        target = null;
      }
      if (!target || !existsSync(target)) {
        warn(`${from}: @import ${J(spec)} does not resolve to a file — dropped`);
        return "";
      }
      const abs = resolve(target);
      if (stack.has(abs)) return "";
      stack.add(abs);
      seen.add(abs);
      checkSource?.(abs);
      let inner = inlineCssImports(readFileSync(abs, "utf8"), abs, docRoot, warn, seen, assets, checkSource, stack);
      stack.delete(abs);
      let rest = media
        .replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\/\*[\s\S]*?\*\//g, (token) =>
          token.startsWith("/*") ? " " : token,
        )
        .trim();
      const layer = /^layer\b(?:\(([^)]*)\))?\s*/i.exec(rest);
      if (layer) rest = rest.slice(layer[0].length);
      let condition = "";
      if (/^supports\(/i.test(rest)) {
        const end = closingParen(rest, 8);
        if (end < 0) return whole;
        const test = rest.slice(9, end - 1).trim();
        condition = /^[\w-]+\s*:/.test(test) ? `(${test})` : test;
        rest = rest.slice(end).trim();
      }
      if (rest) inner = `@media ${rest} {\n${inner}\n}`;
      if (condition) inner = `@supports ${condition} {\n${inner}\n}`;
      return layer ? `@layer${layer[1] ? " " + layer[1] : ""} {\n${inner}\n}` : inner;
    },
  );
}

export interface CssPiece {
  text: string;
  from: string;
}
export interface LiftedHtml {
  /** `<style>` and local `<link rel=stylesheet>` in `<head>`, document order, AHEAD of the bundle's CSS. */
  headCss: CssPiece[];
  /** The same in `<body>`: AFTER it. */
  bodyCss: CssPiece[];
  /** Inline classic `<script>`s, document order, run before the entry module. */
  scripts: { text: string; label: string }[];
  rootClasses: string[];
  rootAttrs: Record<string, string>;
  mountElement?: { tag: string; attrs: Record<string, string> };
  svgDefinitions?: string[];
  advisories: string[];
}

function attrsOf(tag: string): Record<string, string> {
  const out: Record<string, string> = {};
  const re = /([^\s=<>"'/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
  const inner = tag.replace(/^<\s*[\w-]+/, "").replace(/\/?>$/, "");
  for (let m = re.exec(inner); m; m = re.exec(inner)) out[m[1]!.toLowerCase()] = m[2] ?? m[3] ?? m[4] ?? "";
  return out;
}

/** What a Vite app's `index.html` contributes; the rest is named in `advisories`. */
export function liftIndexHtml(htmlPath: string, docRoot: string, checkSource?: (file: string) => void): LiftedHtml {
  checkSource?.(htmlPath);
  const raw = readFileSync(htmlPath, "utf8");
  const html = raw.replace(/<!--[\s\S]*?-->/g, (c) => " ".repeat(c.length));
  const out: LiftedHtml = { headCss: [], bodyCss: [], scripts: [], rootClasses: [], rootAttrs: {}, advisories: [] };
  const bodyAt = (() => {
    const m = /<body\b[^>]*>/i.exec(html);
    return m ? m.index : html.search(/<\/head>/i);
  })();
  const inBody = (i: number) => bodyAt >= 0 && i >= bodyAt;
  const label = (i: number) => `index.html:${raw.slice(0, i).split("\n").length}`;

  const htmlTag = /<html\b[^>]*>/i.exec(html);
  if (htmlTag) {
    const a = attrsOf(htmlTag[0]);
    if (a.class) out.rootClasses.push(...a.class.split(/\s+/).filter(Boolean));
    if (a.lang) out.rootAttrs.lang = a.lang;
  }
  const bodyTag = /<body\b[^>]*>/i.exec(html);
  if (bodyTag) {
    const a = attrsOf(bodyTag[0]);
    if (a.class) out.rootClasses.push(...a.class.split(/\s+/).filter(Boolean));
    if (a.lang) out.rootAttrs.lang = a.lang;
    const other = Object.keys(a).filter((k) => k !== "class" && k !== "lang");
    if (other.length) out.advisories.push(`<body ${other.join(" ")}>: only "class" and "lang" are carried to the root`);
  }

  const re = /<style\b([^>]*)>([\s\S]*?)<\/style\s*>|<link\b[^>]*>|<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi;
  for (let m = re.exec(html); m; m = re.exec(html)) {
    const at = m.index;
    const sink = inBody(at) ? out.bodyCss : out.headCss;
    if (m[0].toLowerCase().startsWith("<style")) {
      const a = attrsOf(`<style${m[1]}>`);
      const text = raw
        .slice(at, at + m[0].length)
        .replace(/^<style\b[^>]*>/i, "")
        .replace(/<\/style\s*>$/i, "");
      sink.push({ text: a.media ? `@media ${a.media} {\n${text}\n}` : text, from: `${htmlPath}?style@${label(at)}` });
    } else if (m[0].toLowerCase().startsWith("<link")) {
      const a = attrsOf(m[0]);
      const rel = (a.rel ?? "").toLowerCase().split(/\s+/);
      if (!rel.includes("stylesheet")) continue; // icons, manifest, preconnect: nothing to lift
      const href = a.href ?? "";
      if (/^(https?:)?\/\//i.test(href)) {
        out.advisories.push(
          `${label(at)}: remote stylesheet ${href} is not loaded — Skathi has no network stylesheets`,
        );
        continue;
      }
      const clean = href.replace(/[?#].*$/, "");
      const abs = clean.startsWith("/") ? join(docRoot, clean) : resolve(dirname(htmlPath), clean);
      if (!existsSync(abs)) {
        out.advisories.push(`${label(at)}: <link rel=stylesheet href=${J(href)}> names no file — skipped`);
        continue;
      }
      checkSource?.(abs);
      const text = readFileSync(abs, "utf8");
      sink.push({ text: a.media ? `@media ${a.media} {\n${text}\n}` : text, from: abs });
    } else {
      const a = attrsOf(`<script${m[3]}>`);
      const type = (a.type ?? "").toLowerCase();
      if (a.src !== undefined) {
        if (type !== "module")
          out.advisories.push(`${label(at)}: <script src=${J(a.src)}> is not run — only the entry module is`);
        continue; // the module entry: Skathi already knows its entry
      }
      const text = raw
        .slice(at, at + m[0].length)
        .replace(/^<script\b[^>]*>/i, "")
        .replace(/<\/script\s*>$/i, "");
      if (!text.trim()) continue;
      if (type === "" || type === "text/javascript" || type === "application/javascript") {
        out.scripts.push({ text, label: label(at) });
      } else if (type === "module") {
        out.advisories.push(
          `${label(at)}: an inline <script type="module"> is not run — move it into the entry module`,
        );
      }
    }
  }

  const appTag = /<([\w-]+)\b[^>]*\bid\s*=\s*["']app["'][^>]*>/i.exec(html);
  if (appTag) out.mountElement = { tag: appTag[1]!.toLowerCase(), attrs: attrsOf(appTag[0]) };
  out.svgDefinitions = [...html.matchAll(/<svg\b[^>]*>[\s\S]*?<\/svg\s*>/gi)]
    .filter((match) => inBody(match.index ?? 0) && /<(?:defs|filter)\b/i.test(match[0]))
    .map((match) => raw.slice(match.index!, match.index! + match[0].length));
  if (bodyTag) {
    const body = html
      .slice(bodyTag.index + bodyTag[0].length)
      .replace(re, "")
      .replace(/<svg\b[^>]*>[\s\S]*?<\/svg\s*>/gi, (svg) => (/<(?:defs|filter)\b/i.test(svg) ? "" : svg));
    const tags = new Set<string>();
    for (const t of body.matchAll(/<([a-zA-Z][\w-]*)\b([^>]*)>/g)) {
      if (/\bid\s*=\s*["']app["']/i.test(t[2] ?? "")) continue;
      tags.add(t[1]!.toLowerCase());
    }
    if (tags.size) {
      const named = [...tags].slice(0, 6).map((t) => `<${t}>`);
      out.advisories.push(
        `<body> markup is not rendered — the window is the root (${named.join(", ")}${tags.size > 6 ? ", …" : ""})`,
      );
    }
  }
  return out;
}

type StaticSvgNode = NonNullable<SFCTemplateBlock["ast"]>["children"][number];

/**
 * Static SVG definitions become real DOM nodes: the runtime has no innerHTML parser. They are parsed by the app's Vue
 * template compiler (`root`'s); v-pre makes Vue syntax literal.
 */
function staticSvgDom(svg: string, root: string): string {
  let parseSfc: ReturnType<typeof sfcCompiler>["parse"];
  try {
    parseSfc = sfcCompiler(root).parse;
  } catch {
    throw new Error(
      `index.html: the <svg> definitions are read with Vue's template parser, and "vue" is not installed: ` +
        `bun add -d vue@${VUE_RANGE}, or move the definitions into a component`,
    );
  }
  const { descriptor, errors } = parseSfc(`<template><div v-pre>${svg}</div></template>`, {
    templateParseOptions: { whitespace: "preserve", comments: true },
  });
  if (errors.length) {
    throw new Error(`index.html: SVG definitions did not parse: ${errors.map(String).join("; ")}`);
  }
  const wrapper = descriptor.template?.ast?.children.find((node) => node.type === 1);
  if (!wrapper || wrapper.type !== 1) throw new Error("index.html: SVG definitions have no root");
  const namespaces = [
    "http://www.w3.org/1999/xhtml",
    "http://www.w3.org/2000/svg",
    "http://www.w3.org/1998/Math/MathML",
  ];
  const lines = ["{"];
  let next = 0;
  const append = (node: StaticSvgNode, parent: string): void => {
    if (node.type === 1) {
      const name = `svg${next++}`;
      lines.push(`const ${name} = document.createElementNS(${J(namespaces[node.ns])}, ${J(node.tag)});`);
      for (const prop of node.props) {
        if (prop.type !== 6) continue;
        const key = prop.name;
        const value = prop.value?.content ?? "";
        const namespace =
          key === "xmlns" || key.startsWith("xmlns:")
            ? "http://www.w3.org/2000/xmlns/"
            : key.startsWith("xlink:")
              ? "http://www.w3.org/1999/xlink"
              : key.startsWith("xml:")
                ? "http://www.w3.org/XML/1998/namespace"
                : null;
        lines.push(
          namespace
            ? `${name}.setAttributeNS(${J(namespace)}, ${J(key)}, ${J(value)});`
            : `${name}.setAttribute(${J(key)}, ${J(value)});`,
        );
      }
      for (const child of node.children) append(child, name);
      lines.push(`${parent}.appendChild(${name});`);
    } else if (node.type === 2) {
      lines.push(`${parent}.appendChild(document.createTextNode(${J(node.content)}));`);
    }
  };
  for (const child of wrapper.children) append(child, "document.body");
  lines.push("}");
  return lines.join("\n");
}

/** `root`: the app root, where the parser for `<svg>` definitions is resolved from. */
export function htmlPreludeModule(lifted: LiftedHtml, root: string): string {
  const lines: string[] = [
    // The runtime first: it installs `document.documentElement`, which buffers classes until the window root exists.
    `import "@skathi-native/runtime";`,
  ];
  if (lifted.rootClasses.length) lines.push(`document.documentElement.classList.add(...${J(lifted.rootClasses)});`);
  for (const [k, v] of Object.entries(lifted.rootAttrs)) {
    lines.push(`document.documentElement.setAttribute(${J(k)}, ${J(v)});`);
  }
  if (lifted.mountElement) {
    const mount = lifted.mountElement;
    lines.push(`{ const mount = document.getElementById("app") || document.createElement(${J(mount.tag)});`);
    for (const [k, v] of Object.entries(mount.attrs)) lines.push(`mount.setAttribute(${J(k)}, ${J(v)});`);
    lines.push(`if (!mount.parentNode) document.body.appendChild(mount); }`);
  }
  for (const svg of lifted.svgDefinitions ?? []) lines.push(staticSvgDom(svg, root));
  for (const s of lifted.scripts) {
    // Global scope, as a classic <script> has (indirect eval); a throw is reported, the next script still runs.
    lines.push(
      `try { (0, eval)(${J(s.text)}); } catch (e) { console.error(${J(`[index.html] ${s.label}: `)} + ((e && e.stack) || e)); }`,
    );
  }
  return lines.join("\n") + "\n";
}

function versionAt(pkgJson: string): string | undefined {
  try {
    return JSON.parse(readFileSync(pkgJson, "utf8")).version;
  } catch {
    return undefined;
  }
}

function pkgJsonOf(entry: string, name: string): string | undefined {
  let dir = dirname(entry);
  for (;;) {
    const candidate = join(dir, "package.json");
    if (existsSync(candidate)) {
      try {
        if (JSON.parse(readFileSync(candidate, "utf8")).name === name) return candidate;
      } catch {}
    }
    const up = dirname(dir);
    if (up === dir) return undefined;
    dir = up;
  }
}

export interface FrameworkDep {
  path: string;
  version?: string | undefined;
}

/** The app's installed `name` (pinia / vue-router), the one copy the builders give the app and its libraries; null when it is not installed. */
export function frameworkDep(name: string, appResolve: (spec: string) => string): FrameworkDep | null {
  let path: string;
  try {
    path = appResolve(name);
  } catch {
    return null;
  }
  return { path, version: versionAt(pkgJsonOf(path, name) ?? "") };
}

export function readPackageJson(dir: string): Record<string, unknown> | null {
  try {
    const v = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
    return v && typeof v === "object" ? v : null;
  } catch {
    return null;
  }
}
