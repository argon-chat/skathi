import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { resolveCompiler, runCompiler } from "../packages/cli/effects/redslangc";
import { generateRendererLayout, verifyRendererReflection } from "./renderer-layout";
import { rendererShaderRequest } from "./renderer-sources";

const { path } = await resolveCompiler();
const crates = join(import.meta.dir, "../vendor/gpui/crates");

test("the checked-in Rust layouts and binding slots match HLSL and Metal reflection", async () => {
  const hash = await generateRendererLayout(true, path);
  const rust = readFileSync(join(crates, "gpui/src/scene/shader_layout.rs"), "utf8");
  expect(rust).toContain(`"${hash}"`);
});

async function compile(request: Awaited<ReturnType<typeof rendererShaderRequest>>) {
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
  const request = await rendererShaderRequest(path, "quad", "metal");
  request.file["layout.slang"] = request.file["layout.slang"]!.replace(
    "float h;\n    float s;",
    "float s;\n    float h;",
  );
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "metal", json, "quad")).rejects.toThrow("Hsla.h");
});

test("a shader cannot silently bind a structured buffer to another D3D register", async () => {
  const request = await rendererShaderRequest(path, "quad", "hlsl");
  request.source = request.source.replace("register(t1)", "register(t9)");
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "hlsl", json, "quad")).rejects.toThrow("D3dResource.Instances");
});

test("a WGSL instance buffer cannot move to another bind group", async () => {
  const request = await rendererShaderRequest(path, "quad", "wgsl");
  request.file["common.slang"] = request.file["common.slang"]!.replace(
    "binding(0, 1)]] StructuredBuffer<uint> words",
    "binding(0, 2)]] StructuredBuffer<uint> words",
  );
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "wgsl", json, "quad")).rejects.toThrow(
    "WgpuGroup.Instances/WgpuInstance.Data",
  );
});

test("Naga catches implicit std140 tail padding on a 36-byte frame uniform", async () => {
  const request = await rendererShaderRequest(path, "quad", "wgsl");
  request.file["common.slang"] = request.file["common.slang"]!.replace("WgpuGlobals, ScalarDataLayout", "WgpuGlobals");
  request.file["layout.slang"] = request.file["layout.slang"]!.replace("uint pad;", "uint pad;\n    uint tail;");
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "wgsl", json, "quad")).rejects.toThrow("stride 48, expected 32");
});
