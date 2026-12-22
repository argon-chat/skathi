// The app's CSS effects and finalColor hook ship as WGSL and any native shaders for the target.
// `sk build` puts them into the payload as `sk/effects/*`. `sk dev` points the host at dist/.sk-dev/effects.

import { statSync } from "node:fs";
import { isAbsolute, join, sep } from "node:path";
import {
  appEffectFiles,
  appShadersDir,
  BUILTIN_EFFECTS,
  compileAppEffects,
  effectFormats,
  effectTarget,
  EffectsError,
  formatProblems,
  hasAppEffects,
  writeEffectFiles,
  type AppEffects,
} from "../effects/compile";
import { resolveCompiler, type ShaderCompiler } from "../effects/redslangc";
import { writeAtomic } from "../atomic";
import { hasPath, hasPathIn, watchFiles, watchFolder } from "../effects/watch";
import { ConfigError } from "./config";
import type { Platform } from "./platform";
import { KIND, NAMES, type SkpkInput } from "./skpk";
import type { Progress } from "./term";

export interface BuiltEffects {
  effects: AppEffects;
  compiler: ShaderCompiler;
  /// The SKPK entries: effects.json and one file per effect and target.
  inputs: SkpkInput[];
}

const effectInputs = (effects: AppEffects): SkpkInput[] =>
  effects.files.map((f) => ({ name: `${NAMES.EFFECTS_DIR}${f.name}`, kind: KIND.EFFECT, data: f.data }));

export function effectsFailure(e: EffectsError): ConfigError {
  const errors = e.problems.filter((p) => p.severity === "error");
  return new ConfigError(
    `the app's effect shaders do not compile (${errors.length} error${errors.length === 1 ? "" : "s"}):\n` +
      formatProblems(e.problems),
  );
}

/// Compiles the app's shaders into `out` and the payload entries; null for an app without any.
export async function buildAppEffects(options: {
  appRoot: string;
  out: string;
  compiler?: string | undefined;
  platform: Platform;
  prebuilt?: string | undefined;
  progress: Progress;
}): Promise<BuiltEffects | null> {
  const { appRoot, out, progress } = options;
  if (!hasAppEffects(appRoot)) {
    if (options.prebuilt !== undefined)
      throw new ConfigError(
        "--prebuilt-effects requires matching app effects in shaders/*.slang. Remove the option or restore the sources.",
      );
    return null;
  }
  progress.step("effects");
  const compiler = await resolveCompiler({
    named: options.compiler,
    log: (line) => progress.info(line),
    onBytes: (done, total) => progress.bytes(done, total),
  });
  let effects: AppEffects;
  const target = effectTarget(options.platform);
  try {
    effects = await compileAppEffects(appRoot, compiler.path, target, options.prebuilt);
  } catch (e) {
    throw e instanceof EffectsError ? effectsFailure(e) : e;
  }
  for (const line of formatProblems(effects.warnings).split("\n").filter(Boolean)) progress.warn(line);
  writeEffectFiles(out, effects.files);
  progress.detail(`${effects.names.join(", ")} · ${effectFormats(target).join(", ")}`);
  return { effects, compiler, inputs: effectInputs(effects) };
}

/// sk.config.json "effects.prewarm" names that are not effects this app has; the host ignores them.
export function unknownPrewarmNames(effects: unknown, built: BuiltEffects | null): string[] {
  const prewarm = effects && typeof effects === "object" ? (effects as Record<string, unknown>).prewarm : undefined;
  if (!Array.isArray(prewarm)) return [];
  const known = new Set([...BUILTIN_EFFECTS, ...(built?.effects.compiled.map((c) => c.effect.name) ?? [])]);
  return prewarm
    .filter((name): name is string => typeof name === "string" && !known.has(name))
    .map(
      (name) =>
        `sk.config.json "effects.prewarm" names ${JSON.stringify(name)}, which is not one of the app's \`--shading\` ` +
        'effects — it is ignored; use the name its [SkEffect("…")] declares',
    );
}

export interface EffectsWatch {
  /// Compiles the effects as they are now.
  build(): Promise<void>;
  close(): void;
}

/// Recompiles into `out` when a `.slang` under shaders/ changes or a file one of them imports, debounced;
/// an app without shaders/ is watched for one. A failed compile keeps the last good files and reports through
/// `onError`, `broken` when the shaders themselves are wrong and an edit can fix it.
/// `compiler` may be resolved on the first rebuild, so an app without shaders never fetches one.
export function watchAppEffects(options: {
  appRoot: string;
  out: string;
  compiler: string | (() => Promise<string>);
  onBuilt: (effects: AppEffects) => void;
  onError: (message: string, broken: boolean) => void;
  debounceMs?: number;
}): EffectsWatch {
  const dir = appShadersDir(options.appRoot);
  const cannotWatch = (what: string) => (e: unknown) =>
    options.onError(`cannot watch ${what}: ${e instanceof Error ? e.message : String(e)}`, false);
  let files = new Set<string>();
  /// What the last compiles read that the `import` lines do not show.
  const unscanned = new Set<string>();
  let timer: ReturnType<typeof setTimeout> | null = null;
  let running = false;
  let again = false;
  const track = (read: string[]) => {
    const missed = read.filter((file) => !hasPath(files, file));
    for (const file of missed) unscanned.add(file);
    files = appEffectFiles(options.appRoot, unscanned);
    for (const file of files) imports.add(file);
    return missed.length > 0;
  };
  const rebuild = async (): Promise<void> => {
    if (running) {
      again = true;
      return;
    }
    running = true;
    try {
      track([]);
      const compiler = typeof options.compiler === "string" ? options.compiler : await options.compiler();
      const effects = await compileAppEffects(options.appRoot, compiler);
      // A file seen only now may have changed since the compiler read it.
      if (track(effects.compiled.flatMap((c) => c.modules))) again = true;
      else {
        writeEffectFiles(options.out, effects.files);
        options.onBuilt(effects);
      }
    } catch (e) {
      const broken = e instanceof EffectsError;
      if (broken) track(e.problems.map((p) => p.file).filter((file) => isAbsolute(file)));
      options.onError(broken ? formatProblems(e.problems) : e instanceof Error ? e.message : String(e), broken);
    } finally {
      running = false;
    }
    shaders.refresh();
    imports.refresh();
    if (again) {
      again = false;
      await rebuild();
    }
  };
  const schedule = () => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      void rebuild();
    }, options.debounceMs ?? 120);
  };
  const shaders = watchFolder(
    dir,
    (name, renamed) => {
      if (name === null || name.endsWith(".slang")) return schedule();
      const path = join(dir, name);
      // A folder renamed on Windows is one event for all it holds.
      const folder = renamed && (hasPathIn(files, path) || statSync(path, { throwIfNoEntry: false })?.isDirectory());
      if (folder || hasPath(files, path)) schedule();
    },
    { recursive: true, onError: cannotWatch(dir) },
  );
  const imports = watchFiles(schedule, {
    covered: (folder) => folder === dir || folder.startsWith(dir + sep),
    onError: cannotWatch("the files the effects import"),
  });
  track([]);
  return {
    build: rebuild,
    close() {
      if (timer) clearTimeout(timer);
      shaders.close();
      imports.close();
    },
  };
}

/// The dev host watches this beside the HMR changes.json: `{"dir": "<compiled effects>"}`.
export const EFFECTS_CHANGED = "effects-changed.json";

/// `sk dev`'s shader watch. A good build of a `started` app goes to a host that reloads effects in place as the
/// [`EFFECTS_CHANGED`] message, written after the files; a host older than that is restarted.
export function devEffectsWatch(options: {
  appRoot: string;
  dist: string;
  out: string;
  compiler: string | (() => Promise<string>);
  started: boolean;
  inPlace: boolean;
  restart: () => void;
  log: (line: string) => void;
  onError: (message: string, broken: boolean) => void;
  onBuilt?: () => void;
  debounceMs?: number;
}): EffectsWatch {
  return watchAppEffects({
    appRoot: options.appRoot,
    out: options.out,
    compiler: options.compiler,
    ...(options.debounceMs === undefined ? {} : { debounceMs: options.debounceMs }),
    onBuilt: (effects) => {
      const names = effects.names.join(", ");
      options.onBuilt?.();
      if (!options.started) options.log(`effects built (${names})`);
      else if (options.inPlace) {
        writeAtomic(join(options.dist, EFFECTS_CHANGED), `${JSON.stringify({ dir: options.out })}\n`);
        options.log(`effects rebuilt (${names}) — reloaded in the running app`);
      } else {
        options.log(`effects rebuilt (${names}) — restarting the app`);
        options.restart();
      }
    },
    onError: options.onError,
  });
}
