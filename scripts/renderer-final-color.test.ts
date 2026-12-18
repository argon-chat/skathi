import { expect, test } from "bun:test";
import { resolveCompiler } from "../packages/cli/effects/redslangc";
import { compileFinalColor, withFinalColor } from "./renderer-final-color";
import { pack, type Module } from "./renderer-shaders";
import { compileRendererSource } from "./renderer-sources";

const { path, version } = await resolveCompiler();
const layout = "0".repeat(64);
const vertex = "final_color_vertex";
const fragment = "final_color_fragment";
const hook = `
float4 finalColor(float4 color, RenderContext ctx) {
    float x = ctx.position.x / ctx.windowSize.x * ctx.scaleFactor;
    float strength = ctx.hdr ? ctx.params[3].w : ctx.params[0].x;
    return float4(color.rgb * (1.0 + strength * sin(ctx.time + x)), color.a);
}
`;

for (const target of ["hlsl", "metal", "wgsl"] as const) {
  test(`finalColor on ${target} has one output pass and a separate parameter block`, async () => {
    const { code, reflection } = await compileFinalColor(path, hook, target);
    expect(code).toContain(`${vertex}(`);
    expect(code).toContain(`${fragment}(`);
    expect(reflection).toMatchObject({
      entryPoints: [
        { name: vertex, stage: "vertex" },
        { name: fragment, stage: "fragment" },
      ],
      parameters: [
        {
          name: "OutputParams",
          binding: { index: 0 },
          type: {
            elementType: {
              fields: [
                { name: "window_size", binding: { offset: 0, size: 8 } },
                { name: "scale_factor", binding: { offset: 8, size: 4 } },
                { name: "hdr", binding: { offset: 12, size: 4 } },
                { name: "time", binding: { offset: 16, size: 4 } },
                { name: "pad0", binding: { offset: 20, size: 4 } },
                { name: "pad1", binding: { offset: 24, size: 8 } },
                { name: "params", binding: { offset: 32, size: 64, elementStride: 16 } },
              ],
            },
          },
        },
        { name: "window_image", binding: { index: target === "wgsl" ? 1 : 0 } },
      ],
    });
  });
}

test("a missing hook leaves the default set byte-for-byte unchanged", async () => {
  const { code } = await compileRendererSource(path, "hdr_output", "wgsl");
  const modules: Module[] = [
    { variant: "storage", entries: ["hdr_output_vertex", "hdr_output_fragment"], code: Buffer.from(code) },
  ];
  const before = pack(modules, version, layout);
  const defaults = await withFinalColor(path, modules, "wgpu", undefined);
  expect(pack(defaults, version, layout)).toEqual(before);
  const custom = await withFinalColor(path, modules, "wgpu", hook);
  expect(custom).toHaveLength(2);
  expect(custom[0]).toBe(modules[0]);
  expect(custom[1]?.entries).toEqual([vertex, fragment]);
  expect(pack(custom, version, layout)).not.toEqual(before);
  expect(pack(modules, version, layout)).toEqual(before);
});

test("finalColor produces one D3D container per stage and format", async () => {
  const modules = await withFinalColor(path, [], "d3d12", hook);
  const variants = process.platform === "win32" ? ["dxil", "dxbc"] : ["dxil"];
  expect(modules).toHaveLength(variants.length * 2);
  for (const variant of variants) {
    const outputs = modules.filter((m) => m.variant === variant);
    expect(outputs.flatMap((m) => m.entries)).toEqual([vertex, fragment]);
    for (const { code } of outputs) {
      expect(code.toString("ascii", 0, 4)).toBe("DXBC");
      expect(code.subarray(4, 20).some((b) => b !== 0)).toBeTrue();
      expect(code.includes(variant === "dxil" ? "DXIL" : "SHEX")).toBeTrue();
    }
  }
});

test.if(process.platform === "darwin")("finalColor builds a macOS Metal library", async () => {
  const [output] = await withFinalColor(path, [], "macos", hook);
  expect(output?.code.toString("ascii", 0, 4)).toBe("MTLB");
});

test("an absent or incompatible finalColor declaration fails the app build", async () => {
  for (const bad of ["", "float3 finalColor(float4 c, RenderContext ctx) { return c.rgb; }"]) {
    await expect(withFinalColor(path, [], "wgpu", bad)).rejects.toThrow("finalColor");
  }
});
