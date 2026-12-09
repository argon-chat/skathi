// `[SkVertex]` structs: the vertex buffers of vertex entry points, packed as WebGPU's vertex formats want.

import { roundUp } from "../common/text";
import { attr } from "../redslangc";
import type { Compilation } from "./context";
import { structHints } from "./hints";
import { reflectedText, type RType } from "./reflection";
import type { StructTable } from "./structs";
import type { StructSpec } from "./types";
import { NORMALIZED_VERTEX_FORMATS, VERTEX_FORMATS } from "./webgpu";

/** The vertex buffer layout a `[SkVertex]` struct's `vertexLayout()` gives. */
export function vertexBufferLayout(spec: StructSpec) {
  const attributes = spec.fields
    .flatMap(([name, type, offset]) => {
      const location = spec.locations?.[name];
      const format =
        typeof type === "string" ? (NORMALIZED_VERTEX_FORMATS.has(type) ? type : VERTEX_FORMATS[type]) : undefined;
      return location === undefined || !format ? [] : [{ format, offset, shaderLocation: location }];
    })
    .sort((a, b) => a.shaderLocation - b.shaderLocation);
  return { arrayStride: spec.size, stepMode: spec.stepMode ?? "vertex", attributes };
}

const VERTEX_SCALARS = new Set(["f32", "i32", "u32"]);

/**
 * A vertex struct packs its fields one after another, each at a multiple of its size up to 4 as WebGPU wants; the
 * stride is a multiple of 4.
 */
function vertexStruct(
  struct: RType,
  locations: Record<string, number>,
  refuse: (field: string, message: string) => void,
): StructSpec {
  const fields: StructSpec["fields"] = [];
  let end = 0;
  for (const f of struct.fields ?? []) {
    const text = reflectedText(f.type);
    const normalized = attr(f.userAttribs, "SkNormalized");
    const length = f.type?.kind === "vector" ? (f.type.elementCount ?? 1) : 1;
    let type: string;
    let unit: number;
    if (normalized) {
      const format = String(normalized.arguments[0] ?? "") || `unorm8x${length}`;
      if (text !== `vec${length}<f32>` || !NORMALIZED_VERTEX_FORMATS.has(format) || !format.endsWith(`x${length}`)) {
        refuse(
          f.name,
          `${struct.name}.${f.name}: [SkNormalized] goes on a float2 or float4 and names unorm8, snorm8, unorm16 or snorm16 ` +
            `formats of that width (${[...NORMALIZED_VERTEX_FORMATS].join(", ")})`,
        );
        continue;
      }
      type = format;
      unit = format.includes("16") ? 2 : 1;
    } else {
      const scalar = text?.replace(/^vec\d<(\w+)>$/, "$1") ?? "";
      const f16 = scalar === "f16" && (length === 2 || length === 4);
      if (!text || (!VERTEX_SCALARS.has(scalar) && !f16)) {
        refuse(
          f.name,
          `${struct.name}.${f.name}: a vertex field is a float, int or uint scalar or vector, or a half2 or half4`,
        );
        continue;
      }
      type = text;
      unit = f16 ? 2 : 4;
    }
    const size = unit * length;
    const offset = roundUp(Math.min(4, size), end);
    fields.push([f.name, type, offset]);
    end = offset + size;
  }
  return {
    layout: "vertex",
    size: roundUp(4, end),
    align: 1,
    fields,
    locations,
    stepMode: attr(struct.userAttribs, "SkInstance") ? "instance" : "vertex",
  };
}

/**
 * Records each vertex entry point's `[SkVertex]` structs, one vertex buffer each in parameter order, and returns
 * their names by entry point.
 */
export function readVertexBuffers(c: Compilation, structs: StructTable): Map<string, string[]> {
  const inputs = new Map<string, { struct: RType; locations: Record<string, number> }>();
  const buffers = new Map<string, string[]>();
  for (const e of c.reflection.entryPoints ?? []) {
    if (e.stage !== "vertex") continue;
    const names: string[] = [];
    buffers.set(e.name, names);
    for (const p of e.parameters ?? []) {
      const t = p.type;
      if (t?.kind !== "struct" || !t.name || !attr(t.userAttribs, "SkVertex")) continue;
      names.push(t.name);
      // A field's index counts from its own parameter's first location.
      const base = p.binding?.kind === "varyingInput" ? (p.binding.index ?? 0) : 0;
      const locations: Record<string, number> = {};
      for (const f of t.fields ?? []) {
        if (f.binding?.kind === "varyingInput" && f.binding.index !== undefined)
          locations[f.name] = base + f.binding.index;
      }
      const seen = inputs.get(t.name);
      if (seen && JSON.stringify(seen.locations) !== JSON.stringify(locations)) {
        c.problems.push(
          c.at.structAt(
            t.name,
            `[SkVertex] struct ${t.name} is at other shader locations in \`${e.name}\` than in another vertex entry ` +
              "point; take it at the same parameter position in each",
          ),
        );
      }
      inputs.set(t.name, { struct: t, locations });
    }
  }
  for (const [name, { struct, locations }] of inputs) {
    const refuse = (field: string, message: string) => c.problems.push(c.at.fieldAt(name, field, message));
    const spec = vertexStruct(struct, locations, refuse);
    const hints = structHints(name, struct.fields ?? [], refuse);
    if (hints) spec.hints = hints;
    structs.registerVertex(name, spec);
  }
  return buffers;
}
