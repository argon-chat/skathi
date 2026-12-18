// The engine's tail of a CSS effect, appended (never prepended, so diagnostics keep the author's line numbers).
// The probe makes the author's struct a reflectable parameter without reading a field, so Slang strips the cbuffer
// from the HLSL while reflection still describes it. The real one unpacks the slots into the named fields.

import { type EffectSchema, type Field, REFLECT_PARAM, SCHEMA } from "./schema";

/** The fragment entry point of every effect, in every target. */
export const ENTRY = "effect_fragment";
export const PROBE_ENTRY = "sk_reflect_probe";

const BANNER = `
// ===========================================================================
//  engine-generated wrapper — DO NOT EDIT, DO NOT COPY INTO AN EFFECT
//  (appended by the effect compiler, schema ${SCHEMA})
//  Appended, never prepended, so diagnostics keep YOUR line numbers.
// ===========================================================================
`;

export function probeWrapper(structName: string): string {
  return `${BANNER}
// b3 is unused by gpui (b0 = globals, b1 = batch params). This declaration is
// never read, so it does not reach the HLSL; it exists solely so that the
// reflection describes \`${structName}\` and its user-defined attributes.
[[vk::binding(0, 3)]]
ConstantBuffer<${structName}> ${REFLECT_PARAM} : register(b3);

[shader("fragment")]
float4 ${PROBE_ENTRY}(float4 sk_position : SV_Position) : SV_Target
{
    return float4(0.0, 0.0, 0.0, 0.0);
}
`;
}

const slotExpr = (slot: number): string => `sk_in.param(${slot}u)`;

function loadExpr(field: Field): string {
  if (field.enumType) return `${field.enumType}(${slotExpr(field.slot)})`;
  if (field.texture) {
    const { index, fallback } = field.texture;
    return (
      `sk_texture(${index}u, float2(${slotExpr(field.slot)}, ${slotExpr(field.slot + 1)}), ` +
      `float4(${fallback.join(", ")}))`
    );
  }
  if (field.components === 1) return slotExpr(field.slot);
  const parts = Array.from({ length: field.components }, (_, c) => slotExpr(field.slot + c));
  return `float${field.components}(${parts.join(", ")})`;
}

export function realWrapper(effect: EffectSchema, fields: Field[], entry = ENTRY): string {
  const palette = fields.some((field) => field.colors)
    ? "[[vk::binding(0, 3)]]\nStructuredBuffer<float4> sk_colors : register(t14);\n"
    : "";
  const assignments = fields
    .map((field) => {
      const target = `sk_material.${field.name}`;
      if (!field.colors) return `    ${target} = ${loadExpr(field)};`;
      const { capacity, offset } = field.colors;
      return `    ${target}.count = int(${slotExpr(field.slot)});
    [ForceUnroll]
    for (int i = 0; i < ${capacity}; i++)
        ${target}.stops[i] = sk_colors[sk_effect_quads[sk_id].pad + ${offset}u + uint(i)];`;
    })
    .join("\n");
  return `${BANNER}
// Kept for the record: reflection reads this declaration, every backend
// strips it (nothing references it), and the renderer never binds it.
[[vk::binding(1, 3)]]
ConstantBuffer<${effect.struct}> ${REFLECT_PARAM} : register(b3);

${palette}// The varyings of the engine-owned vertex stage (gpui_platform_windows/src/effects.hlsl,
// gpui_renderer_wgpu/src/shaders_effects.wgsl), in their order. Separate parameters:
// Slang's WGSL keeps \`nointerpolation\` on a struct it copies them into, and
// naga rejects an interpolated member without a location.
[shader("fragment")]
float4 ${entry}(nointerpolation uint sk_id : TEXCOORD0, float4 sk_position : SV_Position) : SV_Target
{
    EffectInput sk_in = sk_begin(sk_id, sk_position, ${effect.backdropLinear});

    // Parameter unpacking, generated from the reflection of
    // \`${effect.struct}\`: field order IS slot order IS CSS argument order.
    ${effect.struct} sk_material;
${assignments || "    // (this effect declares no parameters)"}

    return sk_finish(sk_material, sk_in);
}
`;
}
