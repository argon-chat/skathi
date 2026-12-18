import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { programs, wgpuVariants } from "../crates/sk-render-shaders/schema/entries";
import { resolveCompiler, runCompiler } from "../packages/cli/effects/redslangc";
import { verifyRendererReflection } from "./renderer-layout";

const ROOT = resolve(import.meta.dir, "../crates/sk-render-shaders");
const GENERATED = join(ROOT, "generated");
const variants = {
  hlsl: { extension: ".hlsl", target: "hlsl:sm_5_1", define: ["SK_D3D12"], platform: "d3d12" },
  metal: { extension: ".metal", target: "metal", define: ["SK_METAL"], platform: "metal" },
  wgsl: { extension: ".wgsl", target: "wgsl", define: ["SK_WGPU"], platform: "wgpu" },
  webgl: { extension: "-webgl.wgsl", target: "wgsl", define: ["SK_WGPU", "SK_WEBGL"], platform: "wgpu" },
} as const;
export type Backend = keyof typeof variants;
export const primitives = [
  "quad",
  "shadow",
  "underline",
  "path_tile",
  "monochrome_sprite",
  "polychrome_sprite",
  "subpixel_sprite",
  "effects",
  "hdr_output",
  "blur",
  "blur_rect",
  "vn_layer",
  "vn_underlay",
  "surface",
  "native_view",
] as const;
export type Primitive = (typeof primitives)[number];

const webglModules = new Set(wgpuVariants.filter((v) => v.name.startsWith("webgl")).flatMap((v) => v.modules));

export function rendererStages(primitive: string, backend: Backend): { vertex: string; fragment: string }[] {
  const { platform } = variants[backend];
  return programs.flatMap((program) => {
    const stages = program[platform];
    if (!stages || (backend === "webgl" && !webglModules.has(stages.module))) return [];
    const shared =
      (primitive === "effects" && stages.module === "effects") ||
      (primitive === "blur" && (program.wgpu?.module === "blur" || program.name === "vn_light_limit")) ||
      (primitive === "blur_rect" && program.name === "blur_rect_extended");
    if (program.name !== primitive && !shared) return [];
    const { vertex, fragment } = backend === "hlsl" ? stages : (program.metal ?? program.d3d12 ?? stages);
    return [{ vertex, fragment }];
  });
}

function source(name: string): string {
  return readFileSync(join(ROOT, "shaders", name), "utf8").replaceAll("\r\n", "\n");
}

export function rendererShaderRequest(primitive: Primitive, backend: Backend, nativeClip = true) {
  const { target, define } = variants[backend];
  const name = primitive.endsWith("_sprite") ? "sprites.slang" : `${primitive}.slang`;
  // Metal's monochrome glyph pipeline clips the interpolated distance in the fragment stage.
  const softClip = !nativeClip || target === "wgsl" || (target === "metal" && primitive === "monochrome_sprite");
  const includes = [
    "common.slang",
    "layout.slang",
    "records.slang",
    "paint.slang",
    "corners.slang",
    "atlas.slang",
    "backdrop.slang",
  ];
  if (primitive === "blur" && backend === "metal") includes.push("hdr_output.slang");
  return {
    source: source(name),
    "source-name": name,
    file: Object.fromEntries(includes.map((file) => [file, source(file)])),
    target: [target],
    define: [...define, `SK_${primitive.toUpperCase()}`, ...(softClip ? ["SK_SOFT_CLIP"] : [])],
    "no-line-directives": true,
    "warnings-as-errors": true,
  };
}

function wgslLayouts(primitive: string, webgl: boolean) {
  const uniform = (binding: number, visibility = 2) => ({ binding, visibility, buffer: { type: "uniform" } });
  const texture = (binding: number, visibility = 2, sampleType = "float") => ({
    binding,
    visibility,
    texture: { sampleType },
  });
  const sampler = (visibility = 2, binding = 1) => ({ binding, visibility, sampler: { type: "filtering" } });
  if (primitive === "hdr_output") return [{ entries: [uniform(0), texture(1, 2, "unfilterable-float")] }];
  if (primitive === "blur") return [{ entries: [texture(0), sampler()] }];
  const globals = [uniform(0, 3)];
  if (primitive === "surface") {
    return [{ entries: globals }, { entries: [uniform(0, 3), texture(1), texture(2), sampler(2, 3)] }];
  }
  const instances = webgl
    ? texture(0, 3, "uint")
    : { binding: 0, visibility: 3, buffer: { type: "read-only-storage" } };
  const groups = [{ entries: globals }, { entries: [instances] }];
  if (primitive.endsWith("_sprite")) globals.push(uniform(1));
  if (primitive === "effects") return [...groups, { entries: [texture(7), sampler()] }];
  if (primitive === "blur_rect") return [...groups, { entries: [texture(0), sampler(), texture(10)] }];
  const atlas = { entries: [texture(0, 3), sampler(3)] };
  if (primitive === "vn_layer") return [...groups, atlas, { entries: [texture(0)] }];
  if (primitive === "vn_underlay" || primitive.endsWith("_sprite")) return [...groups, atlas];
  return groups;
}

function validateWgsl(primitive: string, webgl: boolean) {
  const stages = rendererStages(primitive, webgl ? "webgl" : "wgsl");
  const vertex: Record<string, { fragments: string[] }> = {};
  for (const stage of stages) {
    (vertex[stage.vertex] ??= { fragments: [] }).fragments.push(stage.fragment);
  }
  return {
    backends: ["spirv"],
    capabilities: primitive === "subpixel_sprite" ? ["DUAL_SOURCE_BLENDING"] : [],
    layout: { bindGroupLayouts: wgslLayouts(primitive, webgl) },
    vertex,
  };
}

export async function compileRendererSource(
  compiler: string,
  primitive: Primitive,
  backend: Backend,
  nativeClip = true,
) {
  const { extension, target } = variants[backend];
  const file = primitive + extension;
  const stages = rendererStages(primitive, backend);
  if (!stages.length) throw new Error(`No renderer entry points for ${file}`);
  const key = backend === "webgl" ? "wgsl" : backend;
  const request = {
    ...rendererShaderRequest(primitive, backend, nativeClip),
    "wgsl-reflection": target === "wgsl",
    codegen: target === "wgsl" ? validateWgsl(primitive, backend === "webgl") : undefined,
  };
  const { json, ok, diagnostics } = await runCompiler(compiler, ["--request", "-"], JSON.stringify(request));
  const code = json[key];
  if (!ok || typeof code !== "string") {
    throw new Error(`${file} failed to compile\n${diagnostics || json.error || "missing shader code"}`);
  }
  await verifyRendererReflection(compiler, key, json, primitive);
  for (const { vertex, fragment } of stages) {
    for (const entry of [vertex, fragment]) {
      if (!code.includes(`${entry}(`)) throw new Error(`${file} is missing the ${entry} entry point`);
    }
  }
  if (target === "wgsl") {
    const validation = json.codegen as { ok?: boolean; error?: string } | undefined;
    if (!validation?.ok) throw new Error(`${file} failed WGSL validation\n${validation?.error ?? diagnostics}`);
  } else if (backend === "metal" && primitive === "monochrome_sprite") {
    if (code.includes("[[clip_distance]]") || !/float4\s+clip_distance\w*\s+\[\[user\(/.test(code)) {
      throw new Error(`${file} must pass the clip distances to the fragment stage.`);
    }
  } else if (
    nativeClip &&
    (["quad", "shadow", "underline", "surface"].includes(primitive) || primitive.endsWith("_sprite")) &&
    !code.includes(backend === "metal" ? "[[clip_distance]]" : "SV_ClipDistance")
  ) {
    throw new Error(`${file} is missing the clip planes. Rebuild redslangc with clip distance support.`);
  }
  return { file, backend, primitive, code: code.replaceAll("\r\n", "\n").trimEnd() + "\n" };
}

export function readRendererSources() {
  const sources: Awaited<ReturnType<typeof compileRendererSource>>[] = [];
  for (const primitive of primitives) {
    for (const backend of Object.keys(variants) as Backend[]) {
      if (!rendererStages(primitive, backend).length) continue;
      const file = primitive + variants[backend].extension;
      sources.push({ primitive, backend, file, code: readFileSync(join(GENERATED, file), "utf8") });
    }
  }
  return sources;
}

export async function rendererSources(compiler: string, check: boolean, nativeClip = true, directory = GENERATED) {
  const sources: Awaited<ReturnType<typeof compileRendererSource>>[] = [];
  if (!check) mkdirSync(directory, { recursive: true });
  for (const primitive of primitives) {
    const backends = (Object.keys(variants) as Backend[]).filter(
      (backend) => rendererStages(primitive, backend).length,
    );
    const outputs = await Promise.all(
      backends.map((backend) => compileRendererSource(compiler, primitive, backend, nativeClip)),
    );
    sources.push(...outputs);
    for (const { file, code } of outputs) {
      const path = join(directory, file);
      if (!check) writeFileSync(path, code);
      else if (!existsSync(path) || readFileSync(path, "utf8") !== code) {
        throw new Error(`${file} is stale. Run bun run renderer-shaders.`);
      }
    }
  }
  return sources;
}

if (import.meta.main) {
  const option = process.argv.indexOf("--compiler");
  const { path } = await resolveCompiler({ named: option < 0 ? undefined : process.argv[option + 1] });
  await rendererSources(path, process.argv.includes("--check"), !process.argv.includes("--soft-clip"));
}
