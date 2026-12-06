import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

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
  /** The production bundle and its sourcemap; a source is null when its positions are not the file's own. */
  bundle?: { code: string; sources: (string | null)[]; mappings: string };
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
