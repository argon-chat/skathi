// window.gpu shaders: a `.slang` file with `[SkShader]` functions or a pass struct, imported from JS. redslangc
// compiles it to WGSL; Slang's declarations and reflection give names, attributes and where each is written, and
// the emitted WGSL gives the binding types and, by WGSL's layout rules, every offset. The result is a shader set
// (the WGSL, a reflection file and the backend blobs redslangc translates the WGSL into, all keyed by the import),
// the module the import evaluates to and its `.d.ts`.

import { basename, dirname } from "node:path";
import { fail, type Problem, problemAt } from "../common/problem";
import { readText, sha256 } from "../common/text";
import { ShaderCompilerError } from "../redslangc";
import { checkFiltering, checkStageLimits, readGroups } from "./bindings";
import { type BlobOptions, buildBlobs } from "./blobs";
import type { Compilation } from "./context";
import { declarations, descriptorOf } from "./descriptor";
import { problemsOf } from "./diagnostics";
import { readEntryPoints, setPass } from "./entry-points";
import { DXIL_SHADER_MODELS, GPU_FEATURES } from "./features";
import { layoutEntry, LAYOUT_ENTRY } from "./layout-probe";
import { libraryModules, sourceHash } from "./library";
import { Locator } from "./locate";
import { readPass, withPass, type Wrapper } from "./lower";
import { type NagaCheck, nagaCheck } from "./naga";
import { redslangc, type RunResult, type WgslReflection } from "./reflection";
import { classify, effectIndex, PASS_INTERFACES } from "./scan";
import { StructTable } from "./structs";
import {
  BINDING_SCHEME,
  type CompiledShader,
  type CompileOptions,
  SET_VERSION,
  type SetReflection,
  type ShaderSource,
} from "./types";
import { readVertexBuffers } from "./vertex";

const NO_SHADER =
  'this file has no [SkShader("…")] function and no pass struct (IFullscreenPass, IComputeKernel), so there is no shader to import: import it from a window.gpu shader (`import name;`), or mark the entry points';

/** The rules every app file keeps, and that the file is a window.gpu shader; throws what is wrong. */
function checkKind(s: ShaderSource): void {
  const { kind, problems } = classify(s.file, s.source);
  if (problems.length) fail(problems);
  if (kind === "effect") {
    fail([
      problemAt(
        s.file,
        s.source,
        effectIndex(s.source),
        "this is a CSS effect ([SkEffect]): it is applied with `--shading` in CSS, not imported from JS",
      ),
    ]);
  }
  if (kind === "module") fail([problemAt(s.file, s.source, -1, NO_SHADER)]);
}

interface Compiled {
  c: Compilation;
  warnings: Problem[];
  /** The source Slang compiled: the file as written, with a pass's block and stages. */
  text: string;
  helpers: Map<string, string>;
  modules: string[];
}

/**
 * Compiles the shader to WGSL, and again with the layout probe; throws Slang's problems. A pass struct is known
 * from the first compile, of the file as written; its block and stages go into a second.
 */
async function compileWgsl(compiler: string, s: ShaderSource, inputs: CompileOptions["inputs"]): Promise<Compiled> {
  const helpers = new Map<string, string>();
  const run = async (input: object) => {
    const compile = () => redslangc(compiler, input);
    const result = await (inputs ? inputs.run(compile) : compile());
    if (result.ok) {
      for (const file of result.dependencies) if (!helpers.has(file)) helpers.set(file, readText(file));
    }
    return result;
  };
  const request = {
    "source-name": s.sourceName,
    module: basename(s.file)
      .replace(/\.slang$/i, "")
      .replace(/[^A-Za-z0-9_]/g, "_"),
    import: libraryModules(),
    include: [dirname(s.file)],
    target: ["wgsl"],
    "matrix-layout": "column-major",
    "wgsl-reflection": true,
  };
  const written = await run({
    ...request,
    source: s.source,
    declarations: true,
    interface: Object.keys(PASS_INTERFACES),
  });
  const at = new Locator(s, written.declarations ?? [], helpers);
  if (!written.ok) fail(problemsOf(written, s, null, at));
  const { pass, problems } = readPass(at);
  if (problems.length) fail(problems);
  if (!pass && !written.reflection?.entryPoints?.length) fail([at.file(NO_SHADER)]);

  let all = written;
  let text = s.source;
  let wrapper: Wrapper | null = null;
  if (pass) {
    ({ text, wrapper } = withPass(s.source, pass));
    all = await run({ ...request, source: text });
    if (!all.ok) fail(problemsOf(all, s, wrapper, at));
  }
  const warnings = problemsOf(all, s, wrapper, at).filter((p) => p.severity !== "error");
  const reflection = all.reflection ?? {};
  const wgsl = all.wgsl ?? "";

  const probe = layoutEntry(reflection.parameters ?? []);
  const declaring = probe ? await run({ ...request, source: text + probe, entry: [`${LAYOUT_ENTRY}:fragment`] }) : null;
  const emitted = nagaReading(all, (naga) => refusedWgsl(at, naga));
  const unlaid = (why: string) =>
    at.file(
      "sk could not lay out the buffers of this shader from their declarations, though the shader compiles; " +
        `please report it with the shader: ${why}`,
    );
  if (declaring && !declaring.ok) fail([unlaid(declaring.diagnostics.trim())]);
  const declared = declaring ? nagaReading(declaring, unlaid) : NOTHING_DECLARED;
  const c: Compilation = { s, pass, at, problems: [], reflection, wgsl, emitted, declared };
  return { c, warnings, text, helpers, modules: [...helpers.keys()] };
}

const NOTHING_DECLARED: WgslReflection = { structs: {}, globals: [], "entry-points": [], samples: [] };

function nagaReading(run: RunResult, refused: (naga: string) => Problem): WgslReflection {
  const r = run.wgslReflection;
  if (!r) throw new ShaderCompilerError("redslangc compiled the shader and left out its WGSL reflection");
  if (!r.ok) fail([refused(r.error)]);
  return r;
}

const refusedWgsl = (at: Locator, naga: string): Problem =>
  at.file(
    "Slang compiled this shader to WGSL that wgpu refuses, so no device can create it. Where the shader writes " +
      `WGSL itself (__intrinsic_asm), fix that code; otherwise please report it with the shader. naga says: ${naga}`,
  );

/** What naga says of the WGSL, as what it needs; throws when no device can create it. */
async function validate(compiler: string, wgsl: string, reflection: SetReflection, at: Locator) {
  const result = await nagaCheck(compiler, wgsl, reflection);
  if ("refused" in result) fail([refusedWgsl(at, result.refused)]);
  if ("unsupported" in result) fail([at.file(`No WebGPU device in Skathi can run this shader: ${result.unsupported}`)]);
  // What redslangc could not validate for another reason than the WGSL, `sk build` reports with the blobs.
  const checked: NagaCheck = "unvalidated" in result ? result.needs : result;
  return { checked, unvalidated: "unvalidated" in result ? result.unvalidated : undefined };
}

/** The device features the set needs: those naga's capabilities need, and each `[SkFeature]` the shader names. */
function features(c: Compilation, checked: NagaCheck): string[] {
  const out = new Set(checked.features);
  for (const f of c.at.functions()) {
    for (const a of f.userAttribs ?? []) {
      if (a.name !== "SkFeature") continue;
      const name = String(a.arguments[0] ?? "");
      if (GPU_FEATURES.has(name)) out.add(name);
      else {
        c.problems.push(
          c.at.of(
            f,
            `[SkFeature] takes a feature as requiredFeatures names it, such as "float32-filterable"; "${name}" is not one`,
          ),
        );
      }
    }
  }
  return [...out].sort();
}

export async function compileGpuShader(
  compiler: string,
  s: ShaderSource,
  options: CompileOptions = {},
): Promise<CompiledShader> {
  checkKind(s);
  const { c, warnings, text, helpers, modules } = await compileWgsl(compiler, s, options.inputs);

  const entryPoints = readEntryPoints(c);
  const structs = new StructTable(c);
  const { groups, bound, passBound } = readGroups(c, structs);
  checkFiltering(c, bound);
  checkStageLimits(c, bound);
  const vertexBuffers = readVertexBuffers(c, structs);
  // A struct registered for several buffers is checked once for each.
  if (c.problems.length) fail([...new Map(c.problems.map((p) => [JSON.stringify(p), p])).values()]);

  const output = `// Generated by sk from ${s.sourceName}. Do not edit.\n${c.wgsl}`;
  const pass = c.pass ? setPass(c.pass, passBound, entryPoints) : null;
  const reflection: SetReflection = {
    version: SET_VERSION,
    header: {
      sourceSha256: sourceHash(compiler, s.file, text, helpers),
      wgslSha256: sha256(output),
      naga: null,
      bindingScheme: BINDING_SCHEME,
      targets: [],
    },
    key: s.key,
    entryPoints,
    groups,
    structs: structs.sorted(),
    ...(pass ? { pass } : {}),
    blobs: [],
  };
  const { checked, unvalidated } = await validate(compiler, output, reflection, c.at);
  const needed = features(c, checked);
  if (c.problems.length) fail(c.problems);
  if (needed.length) reflection.features = needed;
  const descriptor = descriptorOf(reflection);
  const blobs = (target: SetReflection, how: BlobOptions) =>
    buildBlobs(compiler, s, output, target, checked, vertexBuffers, how);
  const none = { blobs: [], advisories: [] };
  const { backends = [], background = [] } = options;
  const compiled: CompiledShader = {
    file: s.file,
    key: s.key,
    wgsl: output,
    reflection,
    descriptor,
    dts: declarations(s.sourceName, descriptor, groups),
    modules,
    warnings,
    ...none,
    ...(unvalidated !== undefined ? { unvalidated } : {}),
  };
  if (backends.length) {
    return { ...compiled, ...(await blobs(reflection, { backends, asked: options.asked === true })) };
  }
  if (!background.length) return compiled;
  // What has no blob runs from its WGSL, as under any sk dev, so its advisories are left to sk build.
  const how = { backends: background, asked: false, models: DXIL_SHADER_MODELS.slice(-1) };
  const kept = await blobs(reflection, { ...how, run: "kept" });
  if (kept) return { ...compiled, blobs: kept.blobs };
  const later = async () => {
    const target = structuredClone(reflection);
    const built = await blobs(target, { ...how, run: "idle" });
    return { ...compiled, reflection: target, blobs: built?.blobs ?? [] };
  };
  return { ...compiled, later };
}
