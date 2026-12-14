// The renderer targets a CSS effect compiles to, and the checks that its output fits the one pipeline layout each
// renderer builds for every effect: a resource outside it would fail at pipeline creation on the user's machine.

import { basename } from "node:path";
import { SchemaError } from "./schema";
import { ENTRY } from "./wrapper";

export type TargetName = "hlsl" | "wgsl" | "metal";

/** One renderer's shading language. `name` is the effects.json key and the file extension a renderer finds its own by. */
export interface Target {
  name: TargetName;
  /** redslangc's `--target`. */
  spec: string;
  /** The last lines of the generated header: what the renderer adds to this fragment stage. */
  note: string;
  /** Refuses code the renderer's pipeline layout cannot run. */
  check: (code: string, file: string) => void;
}

const OWN_RESOURCES =
  "an effect reads only `EffectInput` and its own parameters, it cannot declare textures, samplers or buffers of its own";

/**
 * Group 0 the globals, 1 the instance buffer, 2 the backdrop, its sampler and the snapshot, the `SkTexture` images
 * (3..6), the element's content (7) and history (8), the images' repeating sampler (9), and the snapshot without
 * underlay sources (10).
 */
const WGSL_BINDINGS = new Set(["0:0", "1:0", ...Array.from({ length: 11 }, (_, binding) => `2:${binding}`)]);

function checkWgsl(code: string, file: string): void {
  for (const m of code.matchAll(/@binding\((\d+)\)\s*@group\((\d+)\)\s*var(?:<[^>]*>)?\s+(\w+)/g)) {
    if (!(m[2] === "3" && m[1] === "0" && /^sk_colors(_\d+)?$/.test(m[3]!)) && !WGSL_BINDINGS.has(`${m[2]}:${m[1]}`)) {
      throw new SchemaError(
        `${basename(file)}: \`${m[3]}\` needs @group(${m[2]}) @binding(${m[1]}) in wgsl, which the ` +
          `engine does not provide — ${OWN_RESOURCES}`,
      );
    }
  }
}

/**
 * The prelude's resources on Metal, where Slang keeps the HLSL registers (b0, t1, t0, t2, t3..t8, t13, s1, s2).
 * One argument table for every effect, so the renderer binds these and nothing else.
 */
const METAL_BINDINGS: Array<[at: string, name: string, what: string]> = [
  ["buffer(0)", "GlobalParams", "constant, the 48-byte globals"],
  ["buffer(1)", "sk_effect_quads", "device EffectQuad[], 264 bytes each"],
  ["texture(0)", "sk_backdrop_input", "the blurred backdrop"],
  ["texture(2)", "sk_backdrop_original", "the render-target snapshot"],
  ["texture(13)", "sk_backdrop_page", "the snapshot without underlays"],
  ["texture(7)", "sk_content", "the element's content"],
  ["texture(8)", "sk_history", "the effect's history"],
  ["sampler(1)", "sk_clamp_sampler", "clamp to edge"],
  ["texture(3)", "sk_texture0", "the first SkTexture"],
  ["texture(4)", "sk_texture1", "the second SkTexture"],
  ["texture(5)", "sk_texture2", "the third SkTexture"],
  ["texture(6)", "sk_texture3", "the fourth SkTexture"],
  ["sampler(2)", "sk_repeat_sampler", "repeat"],
];

function checkMetal(code: string, file: string): void {
  const entry = new RegExp(`\\[\\[fragment\\]\\]\\s+\\w+\\s+${ENTRY}\\s*\\(([^{]*)\\)\\s*\\{`).exec(code);
  if (!entry) throw new SchemaError(`${basename(file)}: the Metal output has no \`[[fragment]] ${ENTRY}\``);
  if (!/\[\[flat\]\]\s+uint\s+sk_id_\d+\s+\[\[user\(TEXCOORD\)\]\]/.test(code)) {
    throw new SchemaError(`${basename(file)}: the Metal stage_in is not \`[[flat]] uint sk_id [[user(TEXCOORD)]]\``);
  }
  for (const m of entry[1]!.matchAll(/(\w+)\s*\[\[\s*((?:buffer|texture|sampler)\(\d+\))\s*\]\]/g)) {
    const name = m[1]!.replace(/_\d+$/, "");
    if (m[2] === "buffer(14)" && name === "sk_colors") continue;
    if (!METAL_BINDINGS.some(([at, n]) => n === name && at === m[2])) {
      throw new SchemaError(
        `${basename(file)}: \`${m[1]}\` is bound to [[${m[2]}]] in metal, which the engine does not provide — ` +
          OWN_RESOURCES,
      );
    }
  }
}

export const TARGETS: Target[] = [
  {
    name: "hlsl",
    spec: "hlsl:sm_5_0",
    note:
      `// Compiled at ps_5_0 (effects only — the core gpui shaders stay at ps_4_1).\n` +
      `// The VERTEX half lives in gpui_platform_windows/src/effects.hlsl and is shared by\n` +
      `// every effect; Slang cannot author it (SV_ClipDistance, see that file).\n`,
    check: () => {},
  },
  {
    name: "wgsl",
    spec: "wgsl",
    note:
      `// The VERTEX half lives in gpui_renderer_wgpu/src/shaders_effects.wgsl and is shared\n` +
      `// by every effect; it clips the quad to the content mask.\n`,
    check: checkWgsl,
  },
  {
    name: "metal",
    spec: "metal",
    note:
      `// Entry point \`[[fragment]] ${ENTRY}\`. Its [[stage_in]] is the vertex half's\n` +
      `// \`[[flat]] uint sk_id [[user(TEXCOORD)]]\`, beside [[position]]; it writes a\n` +
      `// premultiplied [[color(0)]]. Arguments, the same for every effect:\n` +
      METAL_BINDINGS.map(([at, name, what]) => `//   [[${at}]]`.padEnd(20) + `${name.padEnd(22)}${what}\n`).join("") +
      `// The VERTEX half is the Metal renderer's own, shared by every effect.\n`,
    check: checkMetal,
  },
];
