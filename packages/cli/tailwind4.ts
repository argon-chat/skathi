import { readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, extname, join, resolve, relative, isAbsolute, sep } from "node:path";
import { packageDir } from "./runtime-path";
import { rebaseCssUrls } from "./vitecompat";

const install = "bun add -d tailwindcss @tailwindcss/postcss";
export const entry = /@import\s+(?:url\(\s*)?["']tailwindcss(?:\/[^"']*)?["']/;
const directives =
  /@(?:reference|apply|theme|utility|variant|custom-variant|source|plugin|config)\b|(?<![\w-])(?:theme|--(?:theme|spacing|alpha))\(/;

export const noEntry =
  'Tailwind CSS 4 is installed. Add @import "tailwindcss"; to the app stylesheet to generate utilities.';

export function needsV4(css: string) {
  return entry.test(css) || directives.test(css);
}

type Source = { base: string; pattern: string; negated: boolean };
type Compiler = {
  compile(
    css: string,
    options: {
      base: string;
      from: string;
      shouldRewriteUrls: boolean;
      onDependency(file: string): void;
      customCssResolver(id: string, base: string): Promise<string | undefined>;
    },
  ): Promise<{
    features: number;
    root: Source | "none" | null;
    sources: Source[];
    build(candidates: string[]): string;
  }>;
  optimize(css: string, options: { minify: false }): { code: string };
};
// Tailwind's Features.Utilities bit. The published enum is erased at runtime.
const UTILITIES = 16;
type Changed = { file: string; extension: string };
type Scanner = {
  files: string[];
  scan(): string[];
  scanFiles(files: Changed[]): string[];
  getCandidatesWithPositions(file: Changed): { candidate: string }[];
};
type Oxide = { Scanner: new (options: { sources: Source[] }) => Scanner };

function change(file: string): Changed {
  return { file, extension: extname(file).slice(1) };
}

class Candidates {
  private pending = new Set<string>();
  private owners = new Map<string, Set<string>>();
  private counts = new Map<string, number>();
  private current: string[];
  private known: Set<string>;

  constructor(
    private scanner: Scanner,
    private sources: Source[],
    watch: boolean,
  ) {
    this.current = scanner.scan();
    this.known = new Set(this.current);
    if (watch) {
      for (const file of scanner.files) this.index(change(resolve(file)));
    }
  }

  private index(input: Changed) {
    const keys = new Set(this.scanner.getCandidatesWithPositions(input).map(({ candidate }) => candidate));
    this.owners.set(input.file, keys);
    for (const key of keys) this.counts.set(key, (this.counts.get(key) ?? 0) + 1);
  }

  changed(file: string) {
    if (!this.owners.has(file)) {
      let include = false;
      for (const { base, pattern, negated } of this.sources) {
        const path = relative(base, file);
        if (!path.startsWith("..") && !isAbsolute(path) && new Bun.Glob(pattern).match(path.split(sep).join("/"))) {
          if (negated) return;
          include = true;
        }
      }
      if (!include) return;
    }
    this.pending.add(file);
  }

  read() {
    if (this.pending.size === 0) return this.current;
    const files: Changed[] = [];
    for (const file of this.pending) {
      for (const key of this.owners.get(file) ?? []) {
        const n = this.counts.get(key)!;
        if (n === 1) this.counts.delete(key);
        else this.counts.set(key, n - 1);
      }
      this.owners.delete(file);
      if (statSync(file, { throwIfNoEntry: false })?.isFile()) files.push(change(file));
    }
    this.pending.clear();
    // Oxide only returns candidates it has never seen. A removed class can reappear.
    for (const key of this.scanner.scanFiles(files)) this.known.add(key);
    for (const input of files) this.index(input);
    return (this.current = [...this.known].filter((key) => this.counts.has(key)).sort());
  }
}

export function installedV4(root: string) {
  const dir = packageDir("tailwindcss", root);
  if (!dir) return false;
  const pkg = JSON.parse(readFileSync(join(dir, "package.json"), "utf8")) as { version?: unknown };
  return String(pkg.version).startsWith("4.");
}

function integration(root: string) {
  for (const pkg of ["@tailwindcss/vite", "@tailwindcss/postcss", "@tailwindcss/cli"]) {
    const dir = packageDir(pkg, root);
    if (!dir) continue;
    const load = createRequire(join(dir, "package.json"));
    try {
      return { node: load("@tailwindcss/node") as Compiler, oxide: load("@tailwindcss/oxide") as Oxide };
    } catch {
      continue;
    }
  }
  return null;
}

export function missingIntegration(root: string) {
  return integration(root) ? null : "Tailwind CSS 4 needs a compiler and source scanner. Run " + install;
}

export class Tailwind4 {
  private scans = new Map<string, Candidates>();
  private discovered = new Set<string>();

  takeSources() {
    const files = this.discovered;
    this.discovered = new Set();
    return files;
  }

  changed(file: string) {
    for (const scan of this.scans.values()) scan.changed(resolve(file));
  }

  private hasEntry = false;
  private tools: ReturnType<typeof integration> = null;
  private warned = false;
  private entries = new Map<
    string,
    { text: string; dependencies: Map<string, number>; sources: Source[]; candidates: string; css: string }
  >();
  constructor(
    readonly root: string,
    private readonly output?: string,
    private readonly watch = false,
  ) {}
  advisory() {
    if (this.hasEntry || this.warned) return null;
    this.warned = true;
    return noEntry;
  }
  async process(
    text: string,
    from: string,
    aliases: unknown,
    assets: Map<string, string>,
    dependency: (file: string) => void,
  ) {
    this.hasEntry ||= entry.test(text);
    const tools = (this.tools ??= integration(this.root));
    if (!tools) throw new Error("Tailwind CSS 4 needs a compiler and source scanner. Run " + install);
    const file = from.replace(/\?.*$/, "");
    const dir = dirname(file);
    const cacheable = this.watch && entry.test(text);
    const cached = cacheable && this.entries.get(file);
    const modified = (path: string) => statSync(path, { throwIfNoEntry: false })?.mtimeMs;
    const scan = (sources: Source[]) => {
      const key = JSON.stringify(sources);
      let index = this.scans.get(key);
      if (!index) {
        const scanner = new tools.oxide.Scanner({ sources });
        index = new Candidates(scanner, sources, this.watch);
        if (this.watch) for (const path of scanner.files) this.discovered.add(resolve(path));
        this.scans.set(key, index);
      }
      return index.read();
    };
    const emit = (css: string) => rebaseCssUrls(css, file, this.root, assets);
    if (
      cached &&
      text === cached.text &&
      [...cached.dependencies].every(([path, t]) => modified(path) === t) &&
      scan(cached.sources).join("\0") === cached.candidates
    ) {
      for (const path of cached.dependencies.keys()) dependency(path);
      return emit(cached.css);
    }
    const dependencies = new Map<string, number>();
    const compiled = await tools.node.compile(text, {
      base: dir,
      from: file,
      shouldRewriteUrls: true,
      onDependency(path) {
        dependency(path);
        if (cacheable) dependencies.set(path, modified(path) ?? NaN);
      },
      customCssResolver: async (id) => {
        const alias =
          aliases instanceof Map
            ? (aliases as ReadonlyMap<string, unknown>).get(id)
            : aliases && typeof aliases === "object"
              ? (aliases as Record<string, unknown>)[id]
              : undefined;
        if (typeof alias === "string") return resolve(this.root, alias);
        return undefined;
      },
    });
    if (!(compiled.features & UTILITIES)) {
      return emit(tools.node.optimize(compiled.build([]), { minify: false }).code);
    }
    const sources =
      compiled.root === "none" ? [] : [compiled.root ?? { base: this.root, pattern: "**/*", negated: false }];
    sources.push(...compiled.sources);
    for (const dir of [join(this.root, "node_modules"), this.output]) {
      if (!dir) continue;
      const path = relative(this.root, dir);
      if (path && !path.startsWith("..") && !isAbsolute(path))
        sources.push({ base: this.root, pattern: path.split(sep).join("/") + "/**/*", negated: true });
    }
    const candidates = scan(sources);
    const css = tools.node.optimize(compiled.build(candidates), { minify: false }).code;
    if (cacheable) this.entries.set(file, { text, dependencies, sources, candidates: candidates.join("\0"), css });
    return emit(css);
  }
}
