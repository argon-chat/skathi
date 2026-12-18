import { readFileSync } from "node:fs";
import { join } from "node:path";
import { runCompiler } from "../packages/cli/effects/redslangc";
import { metallib } from "../packages/cli/effects/metallib";
import type { Module } from "./renderer-shaders";

const vertex = "final_color_vertex";
const fragment = "final_color_fragment";
const adapter = join(import.meta.dir, "../crates/sk-render-shaders/shaders/final_color.slang");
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
type Platform = "wgpu" | "d3d12" | Parameters<typeof metallib>[0];

export async function compileFinalColor(
  compiler: string,
  hook: string,
  target: Language | "dxil" | "dxbc",
  entry?: string,
) {
  const request = {
    source: readFileSync(adapter, "utf8"),
    "source-name": "final_color.slang",
    file: { "render.slang": hook },
    target: [target === "hlsl" ? "hlsl:sm_5_1" : target],
    entry: entry ? [entry] : undefined,
    "no-line-directives": true,
    "warnings-as-errors": true,
    codegen: target === "wgsl" ? validation : undefined,
  };
  const { ok, diagnostics, json } = await runCompiler(compiler, ["--request", "-"], JSON.stringify(request));
  const code = json[target];
  if (!ok || typeof code !== "string") {
    throw new Error(`finalColor (${target}) failed to compile\n${diagnostics || json.error || "missing shader code"}`);
  }
  const result = json.codegen as { ok?: boolean; error?: string } | undefined;
  if (target === "wgsl" && !result?.ok) throw new Error(result?.error ?? "WGSL validation failed");
  return { code, reflection: json.reflection };
}

export async function withFinalColor(
  compiler: string,
  modules: Module[],
  platform: Platform,
  hook: string | undefined,
): Promise<Module[]> {
  if (hook === undefined) return modules;
  const entries = [vertex, fragment];
  if (platform === "d3d12") {
    const outputs: Module[] = [];
    const { code: source } = await compileFinalColor(compiler, hook, "hlsl");
    for (const variant of ["dxil", "dxbc"] as const) {
      if (variant === "dxbc" && process.platform !== "win32") continue;
      for (const entry of entries) {
        const { code } = await compileFinalColor(compiler, hook, variant, entry);
        outputs.push({ variant, entries: [entry], source, code: Buffer.from(code, "base64") });
      }
    }
    return [...modules, ...outputs];
  }
  if (platform === "wgpu") {
    const { code } = await compileFinalColor(compiler, hook, "wgsl");
    return [...modules, { variant: "storage", entries, code: Buffer.from(code) }];
  }
  const { code } = await compileFinalColor(compiler, hook, "metal");
  return [...modules, { variant: platform, entries, source: code, code: metallib(platform, code) }];
}
