import { existsSync, readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve, relative, isAbsolute, sep } from "node:path";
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
    root: Source | "none" | null;
    sources: Source[];
    build(candidates: string[]): string;
  }>;
  optimize(css: string, options: { minify: false }): { code: string };
};
type Oxide = { Scanner: new (options: { sources: Source[] }) => { scan(): string[] } };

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
    const scan = (sources: Source[]) => new tools.oxide.Scanner({ sources }).scan();
    const emit = (css: string) => rebaseCssUrls(css, join(this.root, "index.css"), this.root, assets);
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
    const compiled = await tools.node.compile(rebaseCssUrls(text, file, this.root, assets), {
      base: this.root,
      from: file,
      shouldRewriteUrls: true,
      onDependency(path) {
        dependency(path);
        if (cacheable) dependencies.set(path, modified(path) ?? NaN);
      },
      customCssResolver: async (id, base) => {
        const alias =
          aliases instanceof Map
            ? (aliases as ReadonlyMap<string, unknown>).get(id)
            : aliases && typeof aliases === "object"
              ? (aliases as Record<string, unknown>)[id]
              : undefined;
        if (typeof alias === "string") return resolve(this.root, alias);
        if (id.startsWith(".") && resolve(base) === this.root) {
          const target = resolve(dir, id);
          if (existsSync(target)) return target;
        }
        return undefined;
      },
    });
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
