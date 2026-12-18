import { expect, test } from "bun:test";
import { resolveCompiler } from "../packages/cli/effects/redslangc";
import { compileFinalColor } from "../packages/cli/effects/final-color";

const { path } = await resolveCompiler();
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
