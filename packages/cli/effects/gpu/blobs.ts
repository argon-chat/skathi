// Backend blobs of a shader set: redslangc translates the set's WGSL into SPIR-V, DXIL and metallibs with the
// binding maps of the set's own pipeline layout. A backend or entry point it cannot build for gets no blob and an
// advisory: the shader runs from its WGSL there.

import { isRecord, list, sha256 } from "../common/text";
import { compilerStamp, ShaderCompilerError } from "../redslangc";
import { type Backend, BACKEND } from "./backends";
import { keptCodegen, runCodegen } from "./codegen";
import { CAPABILITY_SHADER_MODEL, DEFAULT_SHADER_MODEL, DXIL_SHADER_MODELS } from "./features";
import { codegenLayout, type NagaCheck } from "./naga";
import { EMPTY_LAYOUT, PROBE_WGSL, redslangc } from "./reflection";
import type { BlobPipeline, CompiledShader, SetBlob, SetEntryPoint, SetReflection, ShaderSource } from "./types";
import { vertexBufferLayout } from "./vertex";

type Json = Record<string, unknown>;

/**
 * Why redslangc may give an entry point no blob for what the shader does, with nothing to change about it: worth
 * saying only when the blobs were asked for.
 */
const SHADER_NO_BLOB = new Set(["workgroup-memory", "runtime-sized-array", "buffer-sizes"]);

/** The DXIL facts of the compiler and the shader model; the others must agree between shader models. */
const COMPILER_FACTS = ["arguments", "fxc-flags", "dxc"];
const MODEL_FACTS = new Set(["shader-model", ...COMPILER_FACTS]);

/**
 * Whether `compiler` builds `backend` blobs on this machine: it compiles one. A toolchain can be found and still
 * fail every compile, as Xcode does without its Metal toolchain component.
 */
export async function buildsBlobs(compiler: string, backend: Backend): Promise<boolean> {
  const request = { codegen: { wgsl: PROBE_WGSL, backends: [backend], layout: EMPTY_LAYOUT } };
  const out = (await redslangc(compiler, request).catch(() => null))?.codegen;
  if (!isRecord(out) || out.ok !== true) return false;
  return list(out["entry-points"]).some((e) => isRecord(e) && list(e[backend]).length > 0);
}

const takesShaderModels = new Map<string, Promise<boolean>>();

/** Whether `compiler` builds DXIL at a shader model it is given; redslangc 0.3.0 and older build only 6.0. */
export function takesShaderModel(compiler: string, idle = false): Promise<boolean> {
  const key = JSON.stringify([compilerStamp(compiler), process.env.REDSLANG_DXC, idle]);
  let takes = takesShaderModels.get(key);
  if (!takes) {
    const probe = { wgsl: PROBE_WGSL, backends: ["dxil"], "shader-model": "6.5", layout: EMPTY_LAYOUT };
    takes = runCodegen(compiler, probe, idle)
      .then((r) => isRecord(r.codegen) && r.codegen.ok === true)
      .catch(() => false);
    takesShaderModels.set(key, takes);
  }
  return takes;
}

/**
 * Where the interface sk read from the WGSL differs from what redslangc's naga says of the entry point: a host
 * checks pipelines against the interface before it runs a blob, so blobs of an entry point it misreads are dropped.
 */
export function interfaceDisagreement(point: SetEntryPoint | undefined, e: Json): string | null {
  if (!point) return "the compiler reports an entry point sk did not read";
  if (e.stage !== point.stage) return `the compiler reports a ${String(e.stage)} stage, and sk read ${point.stage}`;
  const size = e["workgroup-size"];
  const want = point.workgroupSize ?? null;
  if (JSON.stringify(Array.isArray(size) ? size.map(Number) : null) !== JSON.stringify(want)) {
    return "the workgroup size the compiler reports is not the one sk read";
  }
  if ("input-locations" in e) {
    const reported = list(e["input-locations"])
      .map(Number)
      .sort((a, b) => a - b);
    const read = point.interface.inputs.flatMap((v) => ("location" in v ? [v.location] : [])).sort((a, b) => a - b);
    if (JSON.stringify(reported) !== JSON.stringify(read)) {
      return "the input locations the compiler reports are not the ones sk read";
    }
  }
  return null;
}

/** Whether DXIL is a container DXC did not sign: its hash, bytes 4 to 20, left zero. D3D12 refuses to run it. */
export function unsignedDxil(code: Uint8Array): boolean {
  return code.length >= 20 && code.subarray(4, 20).every((b) => b === 0);
}

function blobPipeline(b: Json): BlobPipeline {
  if ("fragment-inputs" in b) {
    const inputs = b["fragment-inputs"];
    return { fragmentInputs: Array.isArray(inputs) ? inputs.map(Number) : null };
  }
  if ("multisampled" in b) return { multisampled: b.multisampled === true };
  if ("buffers" in b) return { buffers: list(b.buffers), points: b.points === true };
  return {};
}

const modelNumber = (m: string) => {
  const [major, minor] = m.split(".").map(Number);
  return major! * 10 + minor!;
};

/** The shader models a set's DXIL blobs are built for: those at which a device can have what it needs. */
function dxilShaderModels(checked: Pick<NagaCheck, "capabilities" | "subgroups">): string[] {
  const needs = checked.capabilities.flatMap((c) => (CAPABILITY_SHADER_MODEL[c] ? [CAPABILITY_SHADER_MODEL[c]!] : []));
  if (checked.subgroups) needs.push(DEFAULT_SHADER_MODEL);
  const lowest = Math.max(0, ...needs.map(modelNumber));
  return DXIL_SHADER_MODELS.filter((m) => modelNumber(m) >= lowest);
}

/** What the vertex stages need beside the layout: the DX12 trims and the Metal vertex buffers. */
function vertexOptions(
  reflection: SetReflection,
  backends: readonly Backend[],
  vertexBuffers: Map<string, string[]>,
): Record<string, Json> {
  const vertex: Record<string, Json> = {};
  if (backends.includes("dxil")) {
    // A DX12 vertex blob is trimmed to the locations its fragment stage reads, as wgpu-hal trims the HLSL:
    // redslangc builds one per distinct set the fragment entry points read, and one with every output.
    const fragments = reflection.entryPoints.filter((e) => e.stage === "fragment").map((e) => e.name);
    for (const v of reflection.entryPoints.filter((e) => e.stage === "vertex")) {
      vertex[v.name] = { fragments, "depth-only": true };
    }
  }
  if (backends.includes("metallib")) {
    for (const [entry, structs] of vertexBuffers) {
      const metal = [{ buffers: structs.map((name) => vertexBufferLayout(reflection.structs[name]!)) }];
      vertex[entry] = { ...vertex[entry], metal };
    }
  }
  return vertex;
}

interface BlobRequest {
  backends: Backend[];
  /** A DXIL shader model other than the default, which takes a request of its own. */
  model?: string;
}

interface Response extends BlobRequest {
  out: Json;
}

const dxilFacts = (out: Json): Json | undefined =>
  isRecord(out.targets) && isRecord(out.targets.dxil) ? out.targets.dxil : undefined;

const sameFacts = (a: Json, b: Json) => {
  const rest = (f: Json) =>
    JSON.stringify(
      Object.entries(f)
        .filter(([k]) => !MODEL_FACTS.has(k))
        .sort(([x], [y]) => (x < y ? -1 : 1)),
    );
  return rest(a) === rest(b);
};

export interface BlobOptions {
  backends: readonly Backend[];
  /** See {@link CompileOptions.asked}. */
  asked: boolean;
  /** The DXIL shader models to build, of those the set's features allow; all of them by default. */
  models?: readonly string[];
  /** `kept` builds nothing and takes only what an earlier run made; `idle` compiles at a low priority. */
  run?: "kept" | "idle";
}

/** A `kept` build of something no earlier run made. */
class NotKept extends Error {}

class BlobBuild {
  private readonly backends: readonly Backend[];
  private readonly asked: boolean;
  readonly advisories: string[] = [];
  readonly blobs: CompiledShader["blobs"] = [];
  readonly listed: SetBlob[] = [];
  /** Each backend's entry points without a blob, and why. */
  private readonly lacking = new Map<Backend, { entries: string[]; why: Set<string> }>();
  /** Each distinct blob's file, by sha256: keys whose blobs come out byte for byte the same share one. */
  private readonly files = new Map<string, string>();
  private readonly disagreed = new Set<string>();
  private unsigned = false;

  constructor(
    private readonly compiler: string,
    private readonly s: ShaderSource,
    private readonly reflection: SetReflection,
    private readonly options: BlobOptions,
  ) {
    this.backends = options.backends;
    this.asked = options.asked;
  }

  private advise(line: string): void {
    this.advisories.push(line);
  }

  /** The requests that build the blobs: one with every backend, and one more per other DXIL shader model. */
  async requests(checked: NagaCheck): Promise<BlobRequest[]> {
    const dxil = this.backends.includes("dxil");
    const { models: wanted, run } = this.options;
    const models = !dxil
      ? []
      : run === "kept" || (await takesShaderModel(this.compiler, run === "idle"))
        ? dxilShaderModels(checked).filter((m) => !wanted || wanted.includes(m))
        : [DEFAULT_SHADER_MODEL];
    const requests: BlobRequest[] = [];
    const main = this.backends.filter((b) => b !== "dxil" || models.includes(DEFAULT_SHADER_MODEL));
    if (main.length) requests.push({ backends: main });
    for (const model of models) if (model !== DEFAULT_SHADER_MODEL) requests.push({ backends: ["dxil"], model });
    if (dxil && !models.length && this.asked) {
      this.advise(
        `${this.s.sourceName} has no DXIL blobs and runs from its WGSL on DX12: it uses a feature of a shader model ` +
          `above ${DXIL_SHADER_MODELS.at(-1)}, the highest sk builds DXIL for`,
      );
    }
    return requests;
  }

  /** A request's output, or why it has none. */
  async run(codegen: Json, request: BlobRequest): Promise<Json | string> {
    const asked = {
      ...codegen,
      backends: request.backends,
      ...(request.model ? { "shader-model": request.model } : {}),
    };
    if (this.options.run === "kept") {
      const kept = keptCodegen(this.compiler, asked);
      if (!kept) throw new NotKept();
      return kept;
    }
    let result: Awaited<ReturnType<typeof runCodegen>>;
    try {
      result = await runCodegen(this.compiler, asked, this.options.run === "idle");
    } catch (e) {
      if (!(e instanceof ShaderCompilerError)) throw e;
      return e.message;
    }
    const out = result.codegen;
    if (!isRecord(out)) return result.diagnostics.trim() || "the compiler returned none";
    if (out.ok !== true) return String(out.error ?? "the compiler could not translate the WGSL");
    return out;
  }

  /**
   * The responses whose blobs are used: a redslangc without the shader-model key refuses the request, and one
   * that built another model, or translated it with other options, is not used.
   */
  accept(
    requests: BlobRequest[],
    ran: Array<Json | string>,
  ): { responses: Response[]; base: Json | undefined } | string {
    const { sourceName } = this.s;
    const responses: Response[] = [];
    let base: Json | undefined;
    let mainFailed: { backends: Backend[]; why: string } | undefined;
    for (const [i, request] of requests.entries()) {
      const out = ran[i]!;
      if (typeof out === "string") {
        if (!request.model) mainFailed = { backends: request.backends, why: out };
        else if (this.asked) this.advise(`${sourceName} has no DXIL blobs for shader model ${request.model}: ${out}`);
        continue;
      }
      const facts = dxilFacts(out);
      if (request.model) {
        const why =
          !facts || facts["shader-model"] !== request.model
            ? `the compiler built shader model ${String(facts?.["shader-model"])}`
            : base && !sameFacts(base, facts)
              ? "the compiler translated it with other options"
              : undefined;
        if (why) {
          if (this.asked) this.advise(`${sourceName} has no DXIL blobs for shader model ${request.model}: ${why}`);
          continue;
        }
      }
      base ??= facts;
      responses.push({ ...request, out });
    }
    if (!responses.length) {
      return mainFailed?.why ?? ran.find((r): r is string => typeof r === "string") ?? "the compiler returned none";
    }
    if (mainFailed) {
      const lost = mainFailed.backends.map((b) =>
        b === "dxil" ? `DXIL for shader model ${DEFAULT_SHADER_MODEL}` : BACKEND[b].name,
      );
      this.advise(
        `${sourceName} has no ${lost.join(", ")} blobs, and runs from its WGSL where no other blob fits the device: ` +
          mainFailed.why,
      );
    }
    return { responses, base };
  }

  /** Lists the blobs of one response's entry point. */
  private addEntryPoint(r: Response, model: string, e: Json & { name: string }): void {
    const { name } = e;
    if (this.disagreed.has(name)) return;
    const disagreement = interfaceDisagreement(
      this.reflection.entryPoints.find((p) => p.name === name),
      e,
    );
    if (disagreement) {
      this.disagreed.add(name);
      this.advise(
        `${this.s.sourceName}: ${name} has no precompiled blobs and runs from its WGSL: ${disagreement}. ` +
          "This is a Skathi bug; please report it with the shader",
      );
      return;
    }
    for (const backend of r.backends) {
      const shaderModel = backend === "dxil" ? model : undefined;
      const variant = shaderModel && shaderModel !== DEFAULT_SHADER_MODEL ? `.sm${shaderModel.replace(".", "")}` : "";
      let n = 0;
      for (const b of list(e[backend])) {
        if (!isRecord(b) || typeof b.code !== "string" || typeof b.function !== "string") continue;
        const code = new Uint8Array(Buffer.from(b.code, "base64"));
        if (backend === "dxil" && unsignedDxil(code)) {
          this.unsigned = true;
          continue;
        }
        const hash = sha256(code);
        let file = this.files.get(hash);
        if (file === undefined) {
          file = `${this.s.key}.${name}${variant}${n ? `.${n}` : ""}.${BACKEND[backend].ext}`;
          n++;
          this.files.set(hash, file);
          this.blobs.push({ file, code });
        }
        this.listed.push({
          entryPoint: name,
          backend,
          pipeline: blobPipeline(b),
          function: b.function,
          file,
          sha256: hash,
          ...(shaderModel ? { shaderModel } : {}),
        });
      }
    }
    for (const n of list(e["no-blob"])) {
      if (!isRecord(n) || !r.backends.includes(n.backend as Backend)) continue;
      if (!this.asked && SHADER_NO_BLOB.has(String(n.reason))) continue;
      const backend = n.backend as Backend;
      const missing = this.lacking.get(backend) ?? { entries: [], why: new Set<string>() };
      if (!missing.entries.includes(name)) missing.entries.push(name);
      missing.why.add(String(n.message ?? n.reason));
      this.lacking.set(backend, missing);
    }
  }

  collect(responses: Response[]): void {
    for (const r of responses) {
      const model = r.model ?? String(dxilFacts(r.out)?.["shader-model"] ?? DEFAULT_SHADER_MODEL);
      for (const e of list(r.out["entry-points"])) {
        if (isRecord(e) && typeof e.name === "string") this.addEntryPoint(r, model, { ...e, name: e.name });
      }
    }
    // An entry point with DXIL of one shader model runs it where a device covers that model.
    const dxil = this.lacking.get("dxil");
    if (dxil) {
      dxil.entries = dxil.entries.filter((name) => !this.has("dxil", name));
      if (!dxil.entries.length) this.lacking.delete("dxil");
    }
  }

  private has(backend: Backend, entryPoint?: string): boolean {
    return this.listed.some((b) => b.backend === backend && (entryPoint === undefined || b.entryPoint === entryPoint));
  }

  /** What is missing, said once each: backends this machine cannot build, unsigned DXIL and entry points without blobs. */
  adviseMissing(responses: Response[]): void {
    for (const backend of this.backends) {
      const whys = responses.flatMap((r) => {
        const why = isRecord(r.out.unavailable) ? r.out.unavailable[backend] : undefined;
        return typeof why === "string" ? [{ model: r.model ?? DEFAULT_SHADER_MODEL, why }] : [];
      });
      if (!whys.length) continue;
      if (this.has(backend)) {
        if (this.asked) {
          for (const { model, why } of whys) {
            this.advise(`window.gpu shaders get no DXIL blobs for shader model ${model} on this machine: ${why}`);
          }
        }
        continue;
      }
      // A Mac without the Metal toolchain is worth saying even in a default build.
      if (this.asked || (backend === "metallib" && process.platform === "darwin")) {
        const { name, api } = BACKEND[backend];
        this.advise(
          `window.gpu shaders get no ${name} blobs on this machine and run from their WGSL on ${api}: ${whys[0]!.why}`,
        );
      }
    }
    const dxc = process.env.REDSLANG_DXC;
    if (this.unsigned && (this.asked || dxc)) {
      this.advise(
        `window.gpu shaders get no DXIL blobs and run from their WGSL on DX12: the DXC that ${this.compiler} loaded` +
          `${dxc ? ` (REDSLANG_DXC=${dxc})` : ""} did not sign them, and D3D12 runs only signed DXIL; ` +
          "use the dxcompiler that comes with redslangc",
      );
    }
    for (const [backend, missing] of this.lacking) {
      const one = missing.entries.length === 1;
      const { name, api } = BACKEND[backend];
      this.advise(
        `${this.s.sourceName}: ${missing.entries.join(", ")} ${one ? "has" : "have"} no ${name} blob and ` +
          `${one ? "runs" : "run"} from its WGSL on ${api} (${[...missing.why].join("; ")})`,
      );
    }
  }

  /** The backends with blobs. */
  targets(): Backend[] {
    return this.backends.filter((b) => this.has(b));
  }

  /** The fixed translation targets a backend's blobs were built for. */
  facts(backend: Backend, responses: Response[], base: Json | undefined): Json {
    if (backend !== "dxil") {
      const of = responses.find((r) => r.backends.includes(backend))!.out.targets;
      return isRecord(of) && isRecord(of[backend]) ? of[backend] : {};
    }
    // Each DXIL blob names its shader model; the facts hold how each compiler was run.
    const merged: Json = { ...base };
    delete merged["shader-model"];
    for (const r of responses) {
      const f = dxilFacts(r.out);
      if (!f || !this.listed.some((b) => b.backend === "dxil" && b.shaderModel === f["shader-model"])) continue;
      for (const k of COMPILER_FACTS) if (k in f) merged[k] = f[k];
    }
    return merged;
  }
}

/**
 * Builds a blob per entry point for each of the backends and lists them in the reflection. DXIL comes at each of
 * `DXIL_SHADER_MODELS` the set's features allow. Null when a `kept` build misses one.
 */
export async function buildBlobs(
  compiler: string,
  s: ShaderSource,
  wgsl: string,
  reflection: SetReflection,
  checked: NagaCheck,
  vertexBuffers: Map<string, string[]>,
  options: BlobOptions,
): Promise<{ blobs: CompiledShader["blobs"]; advisories: string[] } | null> {
  const build = new BlobBuild(compiler, s, reflection, options);
  const none = () => ({ blobs: [], advisories: build.advisories });
  const vertex = vertexOptions(reflection, options.backends, vertexBuffers);
  const codegen = {
    wgsl,
    layout: codegenLayout(reflection),
    capabilities: checked.capabilities,
    subgroups: checked.subgroups,
    ...(Object.keys(vertex).length ? { vertex } : {}),
  };
  const requests = await build.requests(checked);
  if (!requests.length) return none();
  let ran: Array<Json | string>;
  try {
    ran = await Promise.all(requests.map((r) => build.run(codegen, r)));
  } catch (e) {
    if (e instanceof NotKept) return null;
    throw e;
  }
  const accepted = build.accept(requests, ran);
  if (typeof accepted === "string") {
    build.advisories.push(`${s.sourceName} has no precompiled blobs and runs from its WGSL: ${accepted}`);
    return none();
  }
  const { responses, base } = accepted;
  build.collect(responses);
  build.adviseMissing(responses);
  const targets = build.targets();
  if (!targets.length) return none();
  const first = responses[0]!.out;
  reflection.header = {
    ...reflection.header,
    naga: String(first.naga),
    bindingScheme: Number(first["binding-scheme"]),
    targets,
    layoutHash: String(first["layout-hash"]),
    capabilities: list(first.capabilities).map(String),
    facts: Object.fromEntries(targets.map((b) => [b, build.facts(b, responses, base)])),
  };
  reflection.blobs = build.listed;
  return { blobs: build.blobs, advisories: build.advisories };
}
