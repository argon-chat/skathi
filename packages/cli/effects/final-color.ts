import { join } from "node:path";
import { EffectsError, problemAt } from "./common/problem";
import { codeOf, isRecord, list, readText, sha256 } from "./common/text";
import type { EffectTarget } from "./compile";
import { metallib } from "./metallib";
import type { ShaderInputs } from "./inputs";
import { runCompiler, ShaderCompilerError } from "./redslangc";

const vertex = "final_color_vertex";
const fragment = "final_color_fragment";
const adapter = join(import.meta.dir, "final_color.slang");
const validation = {
  backends: ["spirv"],
  layout: {
    bindGroupLayouts: [
      {
        entries: [
          { binding: 0, visibility: 2, buffer: { type: "uniform", minBindingSize: 96 } },
          { binding: 1, visibility: 2, texture: { sampleType: "unfilterable-float" } },
        ],
      },
    ],
  },
  vertex: { [vertex]: { fragments: [fragment] } },
};

type Language = "wgsl" | "hlsl" | "metal";

export async function compileFinalColor(
  compiler: string,
  hook: string,
  target: Language | "dxil" | "dxbc",
  entry?: string,
  file = "render.slang",
  inputs?: ShaderInputs,
) {
  const at = Math.max(0, codeOf(hook).search(/\bfinalColor\b/));
  const fail = (message: string): never => {
    throw new EffectsError([problemAt(file, hook, at, `finalColor: ${message}`)]);
  };
  const request = {
    source: readText(adapter),
    "source-name": "final_color.slang",
    file: { "render.slang": hook },
    target: [target === "hlsl" ? "hlsl:sm_5_1" : target],
    entry: entry ? [entry] : undefined,
    "no-line-directives": true,
    "warnings-as-errors": true,
    codegen: target === "wgsl" ? validation : undefined,
  };
  const compile = () => runCompiler(compiler, request);
  const { ok, diagnostics, json, messages } = await (inputs ? inputs.run(compile) : compile());
  const code = json[target];
  if (!ok || typeof code !== "string") {
    const errors = messages.filter((m) => m.severity === "error" && m.file === "render.slang");
    if (errors.length) {
      throw new EffectsError(
        errors.map((m) => ({
          file,
          line: m.line ?? 1,
          column: m.column ?? 1,
          severity: m.severity,
          message: m.message,
        })),
      );
    }
    if (messages.some((m) => m.code === 45001 || m.file === "final_color.slang")) {
      return fail("define float4 finalColor(float4 color, RenderContext ctx) in shaders/render.slang");
    }
    return fail(diagnostics || String(json.error ?? "missing shader code"));
  }
  const result = json.codegen as { ok?: boolean; error?: string } | undefined;
  if (target === "wgsl" && !result?.ok) return fail(result?.error ?? "WGSL validation failed");
  if (!entry) {
    const reflection = isRecord(json.reflection) ? json.reflection : {};
    const names = (values: unknown) => list(values).map((v) => (isRecord(v) ? v.name : null));
    if (
      names(reflection.parameters).join() !== "OutputParams,window_image" ||
      names(reflection.entryPoints).join() !== `${vertex},${fragment}`
    ) {
      return fail(
        "use only the supplied color and RenderContext. Extra shader resources and entry points are unsupported.",
      );
    }
  }
  return { code, reflection: json.reflection };
}

export async function finalColorBlobs(
  compiler: string,
  file: string,
  target: EffectTarget,
  readPrebuilt?: (name: string) => Buffer,
  inputs?: ShaderInputs,
) {
  const hook = readText(file);
  const compile = async (target: Parameters<typeof compileFinalColor>[2], entry?: string) =>
    (await compileFinalColor(compiler, hook, target, entry, file, inputs)).code;
  const wgsl = Buffer.from(await compile("wgsl"));
  if (readPrebuilt && !readPrebuilt("render.wgsl").equals(wgsl)) {
    throw new ShaderCompilerError(
      "--prebuilt-effects has a stale render.wgsl. Rebuild the app shaders on the target platform.",
    );
  }
  const files: { name: string; data: Buffer }[] = [{ name: "render.wgsl", data: wgsl }];
  const native = async (name: string, build: () => Promise<Buffer>) => {
    const data = readPrebuilt ? readPrebuilt(name) : await build();
    if (data.toString("ascii", 0, 4) !== (target === "windows" ? "DXBC" : "MTLB")) {
      throw new ShaderCompilerError(`Invalid ${name}. Rebuild the app shaders on the target platform.`);
    }
    files.push({ name, data });
  };
  let source: string | undefined;
  if (target === "windows") {
    source = await compile("hlsl");
    for (const variant of ["dxil", "dxbc"] as const) {
      for (const stage of ["vertex", "fragment"]) {
        await native(`render.${stage}.${variant}`, async () =>
          Buffer.from(await compile(variant, `final_color_${stage}`), "base64"),
        );
      }
    }
  } else if (target !== "wgpu") {
    const metal = await compile("metal");
    source = metal;
    await native("render.metallib", async () => metallib(target, metal));
  }
  return {
    files,
    manifest: {
      sourceSha256: sha256(hook),
      ...(source !== undefined && { nativeSourceSha256: sha256(source) }),
      generatedSha256: Object.fromEntries(files.map(({ name, data }) => [name, sha256(data)])),
    },
  };
}
