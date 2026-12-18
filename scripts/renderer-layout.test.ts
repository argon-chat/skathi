import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { programs, wgpuVariants } from "../crates/sk-render-shaders/schema/entries";
import { BUILTIN_EFFECTS } from "../packages/cli/effects/compile";
import { resolveCompiler, runCompiler } from "../packages/cli/effects/redslangc";
import { generateRendererLayout, verifyRendererReflection } from "./renderer-layout";
import { rendererShaderRequest } from "./renderer-sources";

const { path } = await resolveCompiler();
const crates = join(import.meta.dir, "../vendor/gpui/crates");

test("the checked-in Rust layouts, binding slots and word decoders match HLSL and Metal reflection", async () => {
  const hash = await generateRendererLayout(true, path);
  const rust = readFileSync(join(crates, "gpui/src/scene/shader_layout.rs"), "utf8");
  expect(rust).toContain(`"${hash}"`);
});

for (const platform of ["d3d12", "metal"] as const) {
  test(`the ${platform} registry covers the native shader entry points`, () => {
    const metal = platform === "metal";
    const root = join(crates, metal ? "gpui_platform_apple" : "gpui_platform_windows");
    const files = metal
      ? ["shaders.metal"]
      : ["shaders.hlsl", "hdr_output.hlsl", "effects.hlsl", "directx12/pipelines.rs"];
    const source = files.map((name) => readFileSync(join(root, "src", name), "utf8")).join("\n");
    const actual = metal
      ? Array.from(
          source.matchAll(
            /^(?:(?:vertex|fragment)\s+\w+\s+|(?:BACKDROP_PASS|BLUR_RECT_FRAGMENT)\()(\w+_(?:vertex|fragment))[(,]/gm,
          ),
          (m) => m[1],
        )
      : [...source.matchAll(/^\w+ (\w+_(?:vertex|fragment))\([^)]*\)[^{]*\{/gm)]
          .filter(([declaration]) => declaration.includes("SV_") || /^\w+FragmentOutput /.test(declaration))
          .map((m) => m[1]);
    const expected = new Set<string>();
    for (const program of programs) {
      const stages = program[platform];
      if (!stages) continue;
      expected.add(stages.vertex);
      if (BUILTIN_EFFECTS.includes(stages.module)) {
        const path = join(root, "effects", `${stages.module}.${metal ? "metal" : "hlsl"}`);
        expect(readFileSync(path, "utf8")).toContain(`${stages.fragment}(`);
      } else {
        expected.add(stages.fragment);
      }
    }
    expect(actual.sort()).toEqual([...expected].sort());
  });
}

for (const variant of wgpuVariants) {
  test(`WGSL ${variant.name} declares the registered stages`, () => {
    const source =
      variant.preamble +
      variant.files.map((file) => readFileSync(join(crates, "gpui_renderer_wgpu/src", file), "utf8")).join("\n");
    const actual = Array.from(
      source.matchAll(/@(vertex|fragment)\s+fn\s+(\w+)/g),
      (match) => `${match[1]} ${match[2]}`,
    );
    const expected = new Set<string>();
    for (const { wgpu } of programs) {
      if (!wgpu || !variant.modules.includes(wgpu.module)) continue;
      if (!BUILTIN_EFFECTS.includes(wgpu.module)) expected.add(`vertex ${wgpu.vertex}`);
      expected.add(`fragment ${wgpu.fragment}`);
    }
    expect(actual.sort()).toEqual([...expected].sort());
  });
}

async function compile(request: ReturnType<typeof rendererShaderRequest>) {
  const { ok, json, diagnostics } = await runCompiler(
    path,
    ["--request", "-"],
    JSON.stringify({
      ...request,
      "wgsl-reflection": request.target.includes("wgsl"),
    }),
  );
  if (!ok) throw new Error(diagnostics || String(json.error));
  return json;
}

test("a Metal shader reordering nested fields is rejected even when the stride stays constant", async () => {
  const request = rendererShaderRequest("quad", "metal");
  request.file["layout.slang"] = request.file["layout.slang"]!.replace(
    "float h;\n    float s;",
    "float s;\n    float h;",
  );
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "metal", json, "quad")).rejects.toThrow("Hsla.h");
});

test("a shader cannot silently bind a structured buffer to another D3D register", async () => {
  const request = rendererShaderRequest("quad", "hlsl");
  request.source = request.source.replace("register(t1)", "register(t9)");
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "hlsl", json, "quad")).rejects.toThrow("D3dResource.Instances");
});

test("a WGSL instance buffer cannot move to another bind group", async () => {
  const request = rendererShaderRequest("quad", "wgsl");
  request.file["common.slang"] = request.file["common.slang"]!.replace(
    "binding(0, 1)]] StructuredBuffer<uint> words",
    "binding(0, 2)]] StructuredBuffer<uint> words",
  );
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "wgsl", json, "quad")).rejects.toThrow(
    "WgpuGroup.Instances/WgpuInstance.Data",
  );
});

test("Naga catches implicit std140 tail padding on the 24-byte frame uniform", async () => {
  const request = rendererShaderRequest("quad", "wgsl");
  request.file["common.slang"] = request.file["common.slang"]!.replace("WgpuGlobals, ScalarDataLayout", "WgpuGlobals");
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "wgsl", json, "quad")).rejects.toThrow("stride 32, expected 24");
});
