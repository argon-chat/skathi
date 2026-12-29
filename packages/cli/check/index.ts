import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { installedV4, entry as tailwindEntry, noEntry } from "../tailwind4";
import { requireAppDependencies } from "../cli/app-deps";
import { loadAppConfig, viteConfigFile, type Edition } from "../cli/config";
import { appShadersDir, compileAppEffects, EffectsError, hasAppEffects } from "../effects/compile";
import { checkAppShaders } from "../effects/gpu-shader";
import { resolveCompiler, ShaderCompilerError } from "../effects/redslangc";
import { quietProgress, type Progress } from "../cli/term";
import { Builtins } from "./builtins";
import { REGISTRY } from "./codes";
import { parseCheckConfig } from "./config";
import { cssFindings, readStyleSources } from "./css";
import { diagnosticsOf, PLATFORM, posix, rangeOf, ZERO_RANGE, type Finding } from "./finding";
import { frameworkFindings, readFrameworkSources } from "./frameworks";
import { BundleLiveness } from "./bundle";
import { buildGraph, GraphFailure, type ModuleGraph } from "./graph";
import { packageFindings } from "./package";
import { Packages } from "./packages";
import { allowedOf, PermissionRules, type Allowed } from "./permissions";
import { buildProgram, readUnits, type TypeScript } from "./program";
import { Rules } from "./rules";
import { NumericRules } from "./numeric";
import { kernelFindings } from "./kernel";
import { NUMERIC_MODULE } from "../numeric";
import { stdModuleFile } from "../runtime-path";
import type { CheckReport } from "./schema";
import { Typing } from "./typing";

export type { CheckReport, Diagnostic } from "./schema";
export { explain, formatPretty, listCodes } from "./report";

const PROD_TS = join(import.meta.dir, "..", "prod.ts");

export class CheckSetupError extends Error {}

export interface CheckOptions {
  target: string;
  mini?: boolean;
  configPath?: string | undefined;
  /** Check node_modules too (default); false: the app's own code only. */
  deps?: boolean;
  toolVersion: string;
  progress?: Progress | undefined;
  /** The `skathi:*` modules the host the app is built into serves (`sk build --aot`). */
  stdModules?: readonly string[] | undefined;
  /** The redslangc the build compiles shaders with; SK_REDSLANGC or the pinned release without one. */
  shaderCompiler?: string | undefined;
}

export interface AnalyzeInput {
  typescript: TypeScript;
  mini?: boolean;
  root: string;
  entry: string;
  modules: string[];
  aliases?: Record<string, string>;
  declarations?: string[];
  allow?: Map<string, string[]>;
  deps?: boolean;
  toolVersion: string;
  /** Findings made before the analysis (configuration problems). */
  findings?: Finding[];
  progress?: Progress | undefined;
  /** The production bundle: a rule finding in code it cannot run is not reported. */
  bundle?: ModuleGraph["bundle"];
  /** Stylesheets and pages whose CSS the build includes, besides the components in `modules`. */
  styles?: string[];
  compiledCss?: string | undefined;
  /** The build runs Tailwind over the app's CSS. */
  tailwind?: boolean;
  /** What sk.config.json "permissions" allows; nothing when left out. */
  permissions?: Allowed | undefined;
  /** The host edition; algorithm names are checked against the desktop host's Web Crypto table. */
  edition?: Edition;
}

export function loadTypeScript(appRoot: string): TypeScript {
  for (const base of [join(import.meta.dir, "..", "package.json"), join(appRoot, "package.json")]) {
    try {
      return createRequire(base)("typescript") as TypeScript;
    } catch {}
  }
  throw new CheckSetupError("sk check needs the typescript package: add it to the app (bun add -d typescript)");
}

export async function runCheck(options: CheckOptions): Promise<CheckReport> {
  const progress = options.progress ?? quietProgress;
  const config = loadAppConfig(options.target, { configPath: options.configPath });
  requireAppDependencies(config.appRoot, dirname(config.entry));
  const configFile = config.configPath ?? join(config.appRoot, "sk.config.json");
  const checkConfig = parseCheckConfig(config.raw.check);
  const configText =
    checkConfig.problems.length || config.raw.package !== undefined
      ? readFileSync(configFile, "utf8").replace(/^﻿/, "")
      : "";
  const findings: Finding[] = checkConfig.problems.map(({ message, key }) => {
    const at = configText.indexOf(JSON.stringify(key));
    const before = configText.slice(0, Math.max(0, at)).split("\n");
    const line = before.length - 1;
    const character = before[line]!.length;
    return {
      code: "SK0003",
      message: `sk.config.json ${message}`,
      file: configFile,
      range:
        at < 0
          ? ZERO_RANGE
          : { start: { line, character }, end: { line, character: character + JSON.stringify(key).length } },
      related: [],
    };
  });
  const typescript = loadTypeScript(config.appRoot);
  const base = { typescript, root: config.appRoot, entry: config.entry, toolVersion: options.toolVersion, progress };
  if (findings.length) return analyze({ ...base, modules: [], findings });
  findings.push(...packageFindings(config, configFile, configText));
  const effects = await effectFindings(config.appRoot, progress, options.shaderCompiler);
  const noCompiler = effects.some((f) => f.code === "SK0006");
  findings.push(...effects);
  const shaders = await shaderFindings(config.appRoot, progress, options.shaderCompiler);
  // One warning for a compiler that cannot be had; a shader the compiler could not validate keeps its own.
  findings.push(...shaders.filter((f) => !noCompiler || f.code !== "SK0006" || f.file !== config.appRoot));

  progress.step("module graph");
  let graph: ModuleGraph;
  try {
    graph = await buildGraph({
      prodTs: PROD_TS,
      entry: config.entry,
      appRoot: config.appRoot,
      configPath: config.configPath,
      stdModules: options.stdModules,
      shaderCompiler: options.shaderCompiler,
    });
  } catch (e) {
    if (!(e instanceof GraphFailure)) throw e;
    findings.push({
      code: "SK0004",
      message: `the production build fails: ${e.message.split(/\r?\n/).find((l) => l.trim()) ?? e.message}`,
      file: config.entry,
      range: ZERO_RANGE,
      help: e.message.includes("\n") ? e.message : undefined,
      related: [],
    });
    return analyze({ ...base, modules: [], findings });
  }
  for (const { plugin, hook, files } of graph.viteHooks ?? []) {
    const limit =
      hook === "configureServer"
        ? "only serves static GETs for literal fetch and new URL paths in sk dev"
        : "does not run in Skathi" + (files.length ? " (" + files.join(", ") + ")" : "");
    findings.push({
      code: "SK0008",
      message: `Vite plugin ${plugin} — ${hook} ${limit}.`,
      file: viteConfigFile(config.appRoot) ?? config.entry,
      range: ZERO_RANGE,
      related: [],
    });
  }
  if (graph.errors.length) {
    for (const error of graph.errors) {
      const line = Math.max(0, (error.line ?? 1) - 1);
      const character = Math.max(0, error.column ?? 0);
      findings.push({
        code: error.code ?? "SK0004",
        message: error.code
          ? error.message
          : error.specifier
            ? `\`${error.specifier}\` does not resolve, so the bundle cannot be built: ${error.message}`
            : `the production build fails: ${error.message}`,
        file: error.file ?? config.entry,
        range: { start: { line, character }, end: { line, character } },
        related: [],
      });
    }
    return analyze({ ...base, modules: [], findings });
  }
  if (
    installedV4(config.appRoot) &&
    !readStyleSources([
      ...graph.modules.filter((f) => /\.(?:vue|svelte|html?|css)$/i.test(f)),
      ...(graph.styles ?? []),
    ]).some(({ text }) => tailwindEntry.test(text))
  ) {
    findings.push({ file: config.entry, range: ZERO_RANGE, code: "SK4004", message: noEntry, related: [] });
  }
  progress.detail(`${graph.modules.length} files`);
  return analyze({
    ...base,
    mini: options.mini ?? false,
    modules: graph.modules,
    aliases: graph.aliases,
    declarations: graph.declarations,
    bundle: graph.bundle,
    styles: graph.styles ?? [],
    compiledCss: graph.compiledCss,
    tailwind: graph.tailwind ?? false,
    allow: checkConfig.allow,
    permissions: allowedOf(config.raw.permissions),
    deps: options.deps ?? true,
    edition: config.edition,
    findings,
  });
}

/** Check all shader languages without requiring a target SDK. */
export async function effectFindings(
  appRoot: string,
  progress: Progress = quietProgress,
  shaderCompiler?: string,
): Promise<Finding[]> {
  if (!hasAppEffects(appRoot)) return [];
  const dir = appShadersDir(appRoot);
  progress.step("effect shaders");
  let compiler: string;
  try {
    compiler = (
      await resolveCompiler({
        named: shaderCompiler,
        log: (line) => progress.info(line),
        onBytes: (done, total) => progress.bytes(done, total),
      })
    ).path;
  } catch (e) {
    const message = `the effect shaders were not compiled: ${e instanceof Error ? e.message : String(e)}`;
    return [{ code: "SK0006", message, file: dir, range: ZERO_RANGE, related: [] }];
  }
  try {
    await compileAppEffects(appRoot, compiler, "wgpu");
    return [];
  } catch (e) {
    if (!(e instanceof EffectsError)) throw e;
    return e.problems
      .filter((p) => p.severity === "error")
      .map((p): Finding => {
        const own = isAbsolute(p.file);
        const line = own ? Math.max(0, p.line - 1) : 0;
        const character = own ? Math.max(0, p.column - 1) : 0;
        return {
          code: "SK0005",
          message: own ? p.message : `${p.file}${p.line ? `:${p.line}` : ""}: ${p.message}`,
          file: own ? p.file : dir,
          range: { start: { line, character }, end: { line, character } },
          related: [],
        };
      });
  }
}

/** Every `.slang` of the app by the rules sk build keeps, and each window.gpu shader compiled: one SK0007 per error. */
export async function shaderFindings(
  appRoot: string,
  progress: Progress = quietProgress,
  shaderCompiler?: string,
): Promise<Finding[]> {
  const compiler = async () => {
    progress.step("window.gpu shaders");
    try {
      const resolved = await resolveCompiler({
        named: shaderCompiler,
        log: (line) => progress.info(line),
        onBytes: (done, total) => progress.bytes(done, total),
      });
      return resolved.path;
    } catch (e) {
      throw e instanceof ShaderCompilerError ? e : new ShaderCompilerError(e instanceof Error ? e.message : String(e));
    }
  };
  const { problems, unavailable, unvalidated } = await checkAppShaders(appRoot, compiler);
  const findings: Finding[] = unavailable
    ? [
        {
          code: "SK0006",
          message: `the window.gpu shaders were not compiled: ${unavailable.message}`,
          file: appRoot,
          range: ZERO_RANGE,
          related: [],
        },
      ]
    : [];
  for (const { file, reason } of unvalidated) {
    findings.push({
      code: "SK0006",
      message: `the shader compiled, but its WGSL could not be validated, so a device may still refuse it: ${reason}`,
      help: "Update sk, or report it with the shader if it persists.",
      file,
      range: ZERO_RANGE,
      related: [],
    });
  }
  return findings.concat(
    problems.map((p): Finding => {
      const own = isAbsolute(p.file);
      const line = own ? Math.max(0, p.line - 1) : 0;
      const character = own ? Math.max(0, p.column - 1) : 0;
      return {
        code: "SK0007",
        message: own ? p.message : `${p.file}${p.line ? `:${p.line}` : ""}: ${p.message}`,
        file: own ? p.file : appRoot,
        range: { start: { line, character }, end: { line, character } },
        related: [],
      };
    }),
  );
}

export function analyze(input: AnalyzeInput): CheckReport {
  const { typescript } = input;
  const progress = input.progress ?? quietProgress;
  const deps = input.deps ?? true;
  const root = resolve(input.root);
  const packages = new Packages(root);
  const findings: Finding[] = [...(input.findings ?? [])];
  const { units, unreadable } = readUnits(input.modules, packages);
  for (const u of unreadable)
    findings.push({
      code: "SK0001",
      message: `cannot read this file: ${u.message}`,
      file: u.path,
      range: ZERO_RANGE,
      related: [],
    });

  const analysed = deps ? units : units.filter((u) => !u.owner);
  const styled = [...input.modules.filter((m) => /\.(vue|svelte)$/i.test(m)), ...(input.styles ?? [])];
  if (styled.length || input.compiledCss) {
    progress.step("CSS");
    findings.push(
      ...cssFindings({
        sources: readStyleSources(styled),
        packages,
        deps,
        tailwind: input.tailwind ?? false,
        compiled: input.compiledCss === undefined ? undefined : { css: input.compiledCss, entry: input.entry },
      }),
    );
  }
  if (input.modules.length) {
    progress.step("Vue and Svelte features");
    findings.push(
      ...frameworkFindings({
        sources: readFrameworkSources(input.modules),
        packages,
        deps,
        typescript,
        viteStyles: input.compiledCss !== undefined,
      }),
    );
  }
  if (units.length) {
    progress.step("TypeScript program", units.length);
    const built = buildProgram({
      typescript,
      appRoot: root,
      entry: input.entry,
      units,
      aliases: input.aliases ?? {},
      declarations: input.declarations ?? [],
      onFile: () => progress.tick(),
    });
    if (built.configNote) progress.warn(built.configNote);
    const { program, checker } = built;
    const rules = new Rules(
      typescript,
      checker,
      new Builtins(typescript, program, checker),
      (input.edition ?? "desktop") === "desktop",
      input.edition === "iot",
    );
    const permissions = new PermissionRules(typescript, checker, input.permissions ?? allowedOf(undefined));
    const numericFile = stdModuleFile(NUMERIC_MODULE);
    const numeric = program.getSourceFile(numericFile) ? new NumericRules(typescript, checker, numericFile) : null;
    const liveness = input.bundle ? new BundleLiveness(typescript, input.bundle) : null;
    progress.step("AOT rules", units.length);
    for (const unit of units) {
      progress.tick();
      const file = unit.sourceFile ?? program.getSourceFile(unit.programPath);
      if (!file) {
        findings.push({
          code: "SK0001",
          message: "the TypeScript program could not load this file",
          file: unit.path,
          range: ZERO_RANGE,
          related: [],
        });
        continue;
      }
      unit.sourceFile = file;
      const syntax = program.getSyntacticDiagnostics(file);
      const first = syntax[0];
      if (first) {
        const start = first.start ?? 0;
        findings.push({
          code: "SK0002",
          message: `this file does not parse, so it was not checked: ${typescript.flattenDiagnosticMessageText(first.messageText, " ")}`,
          file: unit.path,
          range: rangeOf(file, start, start + (first.length ?? 0)),
          related: [],
        });
        delete unit.sourceFile;
        continue;
      }
      if (deps || !unit.owner) {
        const found: Finding[] = [];
        rules.run(unit, file, found);
        permissions.run(unit, file, found);
        numeric?.run(unit, file, found);
        for (const f of found) {
          if (!liveness || liveness.live(f.file, f.expression ?? f.range, f.expression ? "write" : "location"))
            findings.push(f);
        }
      }
    }
    findings.push(...kernelFindings(typescript, program, analysed, liveness));
    progress.step("typing quality");
    const typing = new Typing(
      typescript,
      program,
      checker,
      packages,
      units.filter((u) => u.sourceFile),
    );
    const typingFindings: Finding[] = [];
    if (deps) typing.untypedPackages(typingFindings);
    typing.imports(typingFindings);
    typing.appCode(typingFindings);
    typing.compilerOptions(typingFindings);
    findings.push(...(deps ? typingFindings : typingFindings.filter((f) => !packages.ownerOf(f.file))));
    return report(
      input,
      root,
      packages,
      findings,
      analysed.length + unreadable.length,
      deps ? typing.results() : typing.results().filter((s) => !s.owner),
    );
  }
  return report(input, root, packages, findings, unreadable.length, []);
}

function report(
  input: AnalyzeInput,
  root: string,
  packages: Packages,
  findings: Finding[],
  files: number,
  scores: ReturnType<Typing["results"]>,
): CheckReport {
  const allow = new Map(input.allow);
  if (input.mini) allow.delete("SK2011");
  const { diagnostics, suppressed } = diagnosticsOf(findings, root, packages, allow);
  if (input.mini) {
    for (const diagnostic of diagnostics) {
      if (diagnostic.code !== "SK2011") continue;
      diagnostic.severity = "error";
      diagnostic.message =
        "The mini host only runs bundled script images. Use a static new URL with import.meta.url or a ?worker or ?worklet import.";
    }
  }
  const owners = new Set<string>();
  for (const u of input.modules) {
    const owner = packages.ownerOf(u);
    if (owner && !PLATFORM.has(owner.name) && (input.deps ?? true)) owners.add(`${owner.name}@${owner.version}`);
  }
  const typing = scores
    .filter((s) => !(s.owner && PLATFORM.has(s.owner.name)))
    .map((s) => ({
      package: s.owner?.name ?? null,
      version: s.owner?.version ?? null,
      declarations: s.declarations,
      any: s.any,
    }))
    .sort(
      (a, b) => (a.package ?? "").localeCompare(b.package ?? "") || (a.version ?? "").localeCompare(b.version ?? ""),
    );
  return {
    schema: "skathi.check",
    version: 1,
    tool: { name: "sk", version: input.toolVersion },
    root: posix(root),
    diagnostics,
    summary: {
      errors: diagnostics.filter((d) => d.severity === "error").length,
      warnings: diagnostics.filter((d) => d.severity === "warning").length,
      suppressed,
      files,
      packages: owners.size,
      typing,
    },
  };
}

export function exitCode(report: CheckReport, denyWarnings: boolean): number {
  if (report.diagnostics.some((d) => REGISTRY.get(d.code)?.fatal)) return 2;
  if (report.summary.errors) return 1;
  if (denyWarnings && report.summary.warnings) return 1;
  return 0;
}
