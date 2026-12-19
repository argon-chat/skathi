import { existsSync, readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, isAbsolute, join, resolve } from "node:path";
import ts from "typescript";
import { packageDir } from "./runtime-path";

type Fields = Record<string, unknown>;

function object(value: unknown): value is Fields {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function manifest(root: string): Fields | undefined {
  const file = join(root, "package.json");
  if (!existsSync(file)) return;
  const value: unknown = JSON.parse(readFileSync(file, "utf8"));
  return object(value) ? value : undefined;
}

function scope(from: string) {
  for (let root = resolve(from); basename(root) !== "node_modules"; root = dirname(root)) {
    const pkg = manifest(root);
    if (pkg) return { root, pkg };
    if (dirname(root) === root) break;
  }
  return undefined;
}

export class PackageMapError extends Error {
  constructor(
    readonly packageName: string,
    readonly field: "exports" | "imports",
    readonly subpath: string,
    readonly keys: string[],
  ) {
    super(
      `Package ${packageName} does not expose ${subpath} through ${field}. Available keys: ${keys.join(", ") || "(none)"}.`,
    );
  }
}

function match(map: Fields, key: string) {
  if (!key.includes("*") && Object.hasOwn(map, key)) return { target: map[key], capture: "" };
  let best = "";
  let prefix = -1;
  for (const pattern of Object.keys(map)) {
    const star = pattern.indexOf("*");
    if (star < 0 || star !== pattern.lastIndexOf("*") || key.length < pattern.length) continue;
    if (star < prefix || (star === prefix && pattern.length <= best.length)) continue;
    if (!key.startsWith(pattern.slice(0, star)) || !key.endsWith(pattern.slice(star + 1))) continue;
    best = pattern;
    prefix = star;
  }
  if (best) return { target: map[best], capture: key.slice(prefix, key.length - best.length + prefix + 1) };
  return undefined;
}

const configs = new Map<string, ts.CompilerOptions>();

function tsPath(spec: string, from: string) {
  if (/(?:^|[/\\])node_modules(?:[/\\]|$)/.test(from)) return;
  const file = ts.findConfigFile(from, existsSync);
  if (!file) return;
  let options = configs.get(file);
  if (!options) {
    options =
      ts.getParsedCommandLineOfConfigFile(
        file,
        {},
        {
          ...ts.sys,
          readDirectory: () => [],
          onUnRecoverableConfigFileDiagnostic() {},
        },
      )?.options ?? {};
    configs.set(file, options);
  }
  if (!options.paths) return;
  const hit = match(options.paths, spec);
  if (!hit || !Array.isArray(hit.target)) return;
  const base = options.baseUrl ?? (typeof options.pathsBasePath === "string" ? options.pathsBasePath : dirname(file));
  const req = createRequire(file);
  for (const target of hit.target) {
    if (typeof target !== "string") continue;
    try {
      const path = target.replace("*", () => hit.capture);
      return req.resolve(resolve(base, path));
    } catch {}
  }
  return;
}

const invalid = Symbol("invalid package target");

function validate(target: string, internal: boolean, capture: string) {
  const path = capture ? target.replaceAll("*", () => capture) : target;
  const local = path.startsWith("./");
  if (!local && (!internal || isAbsolute(path) || path.startsWith("."))) return invalid;
  for (const part of (local ? path.slice(2) : path).split("/")) {
    if (!part || /^(?:\.{1,2}|node_modules)$|\\|%2f|%5c/i.test(part)) return invalid;
  }
  return path;
}

// An inactive condition lets its parent continue. Only an array can skip an invalid target.
function select(
  value: unknown,
  conditions: readonly string[],
  internal: boolean,
  capture: string,
): string | null | undefined | typeof invalid {
  if (value === null) return null;
  if (typeof value === "string") return validate(value, internal, capture);
  if (Array.isArray(value)) {
    let result: typeof invalid | undefined | null = value.length ? undefined : null;
    for (const item of value) {
      const target = select(item, conditions, internal, capture);
      if (target === invalid) result = invalid;
      else if (target !== undefined) return target;
    }
    return result;
  }
  if (object(value)) {
    for (const [condition, item] of Object.entries(value)) {
      if (condition !== "default" && !conditions.includes(condition)) continue;
      const target = select(item, conditions, internal, capture);
      if (target !== undefined) return target;
    }
    return undefined;
  }
  return invalid;
}

/** A tsconfig path can shadow an installed package's exports. Legacy packages stay with the bundler. */
export function packageSubpath(
  spec: string,
  from: string,
  conditions: readonly string[] = [],
  kind = "import",
  seen = new Set<string>(),
): string | undefined {
  if (/^[./\\]|[:?\0]/.test(spec) || !spec) return;
  const internal = spec.startsWith("#");
  const name = spec
    .split("/")
    .slice(0, spec.startsWith("@") ? 2 : 1)
    .join("/");
  if (!internal && name === spec && !seen.size) return;
  const owner = scope(from);
  const self = owner?.pkg.name === name && owner.pkg.exports != null;
  const root = internal || self ? owner?.root : packageDir(name, from);
  if (!root) return;
  const pkg = root === owner?.root ? owner.pkg : manifest(root);
  if (!pkg) return;
  const field = internal ? "imports" : "exports";
  const raw = pkg[field];
  if (raw == null) return;
  if (!seen.size) {
    const alias = tsPath(spec, from);
    if (alias) return alias;
  }
  const key = internal ? spec : "." + spec.slice(name.length);
  const map = object(raw) && (internal || Object.keys(raw).some((k) => k.startsWith("."))) ? raw : { ".": raw };
  const hit = match(map, key);
  const condition = kind === "require-call" || kind === "require-resolve" || kind === "require" ? "require" : "import";
  const path = select(hit?.target, [condition, "module", "browser", ...conditions], internal, hit?.capture ?? "");
  const fail = () => new PackageMapError(internal ? String(pkg.name ?? root) : name, field, key, Object.keys(map));
  if (!hit || !path || path === invalid || seen.has(spec)) throw fail();
  if (internal && !path.startsWith("./")) {
    seen.add(spec);
    return (
      packageSubpath(path, root, conditions, kind, seen) ?? createRequire(join(root, "package.json")).resolve(path)
    );
  }
  const file = resolve(root, path);
  return existsSync(file) ? realpathSync(file) : file;
}

export function packageMaps(conditions: string[]) {
  return {
    name: "sk-package-maps",
    setup(build: Bun.PluginBuilder) {
      build.onResolve({ filter: /^[^./\\]/ }, (args: Bun.OnResolveArgs) => {
        if (!args.importer || !isAbsolute(args.importer)) return;
        const path = packageSubpath(args.path, dirname(args.importer), conditions, args.kind);
        return path ? { path } : undefined;
      });
    },
  };
}
