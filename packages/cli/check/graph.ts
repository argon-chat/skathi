import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { decodeMappings, encodeMappings, type Mapper, type Position, type RawSourceMap } from "../sourcemap";

export const EXTERNAL_MODULE_URL = /^(?:(?:https?:)?\/\/|blob:)/i;

export interface BundlePart {
  code: string;
  sources: (string | null)[];
  mappings: string;
  /** Files this bundle can run but whose positions we cannot trust. */
  unmapped?: string[];
  /** Static URL imports Vite resolved as external, before tree shaking. */
  externalImports?: { file: string; specifier: string; resolved: string }[];
}

export function bundlePart(
  code: string,
  map: Pick<RawSourceMap, "sources" | "sourcesContent" | "mappings"> | null,
  inputs: Iterable<string>,
  locate: (name: string) => string | null,
  remap?: (file: string, original: string, source: string) => Mapper<Position>,
): BundlePart {
  const unmapped = new Set(inputs);
  const rewrites = new Map<number, Mapper<Position>>();
  const sources =
    map?.sources.map((key, i) => {
      const file = key && locate(key);
      const source = map.sourcesContent?.[i];
      if (!file || source == null || !unmapped.has(file)) return null;
      const original = readFileSync(file, "utf8").replace(/^\uFEFF/, "");
      if (source !== original) {
        // Bun maps to the text returned by our onLoad hooks, including worker URLs and lowered kernels.
        if (!remap || !/\.[cm]?[jt]sx?$/i.test(file) || /\.svelte\.[jt]s$/.test(file)) return null;
        rewrites.set(i, remap(file, original, source));
      }
      unmapped.delete(file);
      return file;
    }) ?? [];
  let mappings = map?.mappings ?? "";
  if (rewrites.size) {
    const lines = decodeMappings(mappings);
    for (const line of lines)
      for (const [index, segment] of line.entries()) {
        if (segment.length === 1) continue;
        const back = rewrites.get(segment[1]);
        if (!back) continue;
        const at = back(segment[2], segment[3]);
        if (at) {
          segment[2] = at.line;
          segment[3] = at.column;
        } else line[index] = [segment[0]];
      }
    mappings = encodeMappings(lines);
  }
  return { code, sources, mappings, ...(unmapped.size && { unmapped: [...unmapped] }) };
}

/** What `bun prod.ts --graph <file>` writes: the files whose code reaches the bundle. */
export interface ModuleGraph {
  schema: "skathi.module-graph";
  version: 1;
  entry: string;
  appRoot: string;
  /** Bare module names the build maps to a file (vue, the runtime, sk.config.json "aliases"). */
  aliases: Record<string, string>;
  /** Ambient declarations the runtime contributes. */
  declarations: string[];
  /** Absolute paths of the .js/.ts/.vue/.svelte files with code in the bundle. */
  modules: string[];
  /** Absolute paths of the .css files (and index.html, for its `<style>`) whose CSS the build includes. */
  styles?: string[];
  /** Final stylesheet after the app's Vite plugins and preprocessors. */
  compiledCss?: string;
  /** The build runs Tailwind over the app's CSS. */
  tailwind?: boolean;
  /** The application and any independently bundled workers and worklets. */
  bundle?: BundlePart & { scripts?: BundlePart[] };
  viteHooks?: { plugin: string; hook: string; files: string[] }[];
  errors: GraphError[];
}

/** What `bun prod.ts` writes to styles.json beside the bundle. */
export interface BuildStyles {
  /** Absolute paths of the components, stylesheets and pages whose CSS the bundle includes. */
  files: string[];
  compiledCss?: string;
  tailwind: boolean;
}

export interface GraphError {
  code?: "SK5015" | "SK5016";
  message: string;
  file: string | null;
  /** One-based. */
  line: number | null;
  /** Zero-based. */
  column: number | null;
  specifier: string | null;
}

export class GraphFailure extends Error {}

export async function buildGraph(options: {
  prodTs: string;
  entry: string;
  appRoot: string;
  configPath: string | null;
  /** The `skathi:*` modules the target host serves; unknown without a host. */
  stdModules?: readonly string[] | undefined;
  shaderCompiler?: string | undefined;
  sourceArgs?: readonly string[] | undefined;
}): Promise<ModuleGraph> {
  const work = mkdtempSync(join(tmpdir(), "sk-check-"));
  try {
    const out = join(work, "graph.json");
    const child = Bun.spawn(
      [
        process.execPath,
        options.prodTs,
        options.entry,
        join(work, "app.prod.js"),
        `--app-root=${options.appRoot}`,
        ...(options.configPath ? [`--config=${options.configPath}`] : []),
        ...(options.stdModules ? [`--std-modules=${options.stdModules.join(",")}`] : []),
        ...(options.sourceArgs ?? []),
        `--graph=${out}`,
      ],
      {
        cwd: join(options.prodTs, ".."),
        stdout: "pipe",
        stderr: "pipe",
        ...(options.shaderCompiler ? { env: { ...process.env, SK_REDSLANGC: resolve(options.shaderCompiler) } } : {}),
      },
    );
    const [stdout, stderr, status] = await Promise.all([
      new Response(child.stdout).text(),
      new Response(child.stderr).text(),
      child.exited,
    ]);
    if (status !== 0 || !existsSync(out)) {
      const output = `${stderr}${stdout}`.trim();
      throw new GraphFailure(output || `the production build exited with ${child.signalCode ?? status}`);
    }
    const graph = JSON.parse(readFileSync(out, "utf8")) as ModuleGraph;
    if (graph.schema !== "skathi.module-graph" || graph.version !== 1)
      throw new GraphFailure("the production builder wrote a module graph this sk check does not understand");
    return graph;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}
