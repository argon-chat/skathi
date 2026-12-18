import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { resolveCompiler, runCompiler } from "../packages/cli/effects/redslangc";
import { generateRendererLayout, reflectRendererLayout, verifyRendererReflection } from "./renderer-layout";
import { rendererShaderRequest } from "./renderer-sources";

const { path } = await resolveCompiler();
const crates = join(import.meta.dir, "../vendor/gpui/crates");

test("the checked-in Rust layouts and binding slots match HLSL and Metal reflection", async () => {
  const hash = await generateRendererLayout(true, path);
  const rust = readFileSync(join(crates, "gpui/src/scene/shader_layout.rs"), "utf8");
  expect(rust).toContain(`"${hash}"`);
});

test("texture decoders use the reflected word for every field without reading past a record", async () => {
  const { records, decoders } = await reflectRendererLayout(path);
  const layouts = new Map(records.map((record) => [record.name, record]));
  const loaders = decoders.matchAll(/(\w+) load_\w+\(uint index\) \{\n#if defined\(SK_WEBGL\)([\s\S]*?)#else/g);
  const seen: string[] = [];
  for (const [, name, body] of loaders) {
    const record = layouts.get(name!)!;
    seen.push(record.name);
    const expected = new Map<string, number[]>();
    function walk(type: string, prefix: string, base: number) {
      for (const field of layouts.get(type)!.fields) {
        const offset = base + field.offset / 4;
        if (type === "Background" && field.name === "colors") {
          expect(body).toContain(`${prefix}.stop_base = base + ${offset}u;`);
          continue;
        }
        const words = field.size / field.count / 4;
        for (let i = 0; i < field.count; i++) {
          const member = `${prefix}.${field.name}${field.count > 1 ? `[${i}]` : ""}`;
          const start = offset + i * words;
          if (layouts.has(field.type)) walk(field.type, member, start);
          else
            expected.set(
              member,
              Array.from({ length: words }, (_, j) => start + j),
            );
        }
      }
    }
    walk(record.name, "value", 0);
    const actual = new Map<string, number[]>();
    for (const [, member, expr] of body!.matchAll(/(value\.[\w.\[\]]+) = (.*);/g)) {
      if (member!.endsWith(".stop_base")) continue;
      const indices = Array.from(
        expr!.matchAll(/block(\d+)\.([xyzw])/g),
        ([, block, lane]) => 4 * Number(block) + "xyzw".indexOf(lane!),
      );
      actual.set(member!, indices);
    }
    expect(actual).toEqual(expected);
    const loads = Array.from(body!.matchAll(/read_texel\(address \+ (\d+)u/g), (m) => Number(m[1]));
    expect(loads.length).toBeGreaterThan(0);
    expect(new Set(loads).size).toBe(loads.length);
    expect(Math.max(...loads)).toBeLessThan(Math.ceil(record.stride / 16));
  }
  expect(seen.sort()).toEqual([
    "MonochromeSprite",
    "PolychromeSprite",
    "Quad",
    "Shadow",
    "SubpixelSprite",
    "Underline",
  ]);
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

test("Naga catches implicit std140 tail padding on the 24-byte frame uniform", async () => {
  const request = await rendererShaderRequest(path, "quad", "wgsl");
  request.file["common.slang"] = request.file["common.slang"]!.replace("WgpuGlobals, ScalarDataLayout", "WgpuGlobals");
  const json = await compile(request);
  await expect(verifyRendererReflection(path, "wgsl", json, "quad")).rejects.toThrow("stride 32, expected 24");
});
