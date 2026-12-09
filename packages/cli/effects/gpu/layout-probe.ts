// Slang's WGSL declares a buffer with only what the shader uses of it, and no storage texture the shader does not
// use. A second compile with an entry point that reads every buffer and storage texture declares each one with its
// full type: buffer sizes, struct layouts and texel formats then follow the declaration, not what is used.

import type { RField, RType } from "./reflection";

export const LAYOUT_ENTRY = "sk_layout_probe";

/** A read of one scalar of `e`, a value of type `t`, as a uint; null when it holds none. */
function leaf(e: string, t: RType | undefined): string | null {
  switch (t?.kind) {
    case "scalar":
      return `uint(${e})`;
    case "vector":
      return `uint(${e}.x)`;
    case "matrix":
      return `uint(${e}[0][0])`;
    case "array":
      return leaf(`${e}[0]`, t.elementType);
    case "struct":
      for (const f of t.fields ?? []) {
        const read = leaf(`${e}.${f.name}`, f.type);
        if (read) return read;
      }
      return null;
    default:
      return null;
  }
}

const TEXTURE_AXES: Record<string, number> = { texture1D: 1, texture2D: 2, texture3D: 3 };

/** The sizes of a storage texture, which name its texel format without reading it; null for another value. */
function storageSize(e: string, t: RType | undefined, sum: string, i: number): string | null {
  if (t?.kind === "array") return storageSize(`${e}[0]`, t.elementType, sum, i);
  const axes = TEXTURE_AXES[t?.baseShape ?? ""];
  if (t?.kind !== "resource" || (t.access !== "write" && t.access !== "readWrite") || !axes) return null;
  const sizes = Array.from({ length: axes + (t.array ? 1 : 0) }, (_, k) => `${sum}_t${i}_${k}`);
  return `    uint ${sizes.join(", ")};\n    ${e}.GetDimensions(${sizes.join(", ")});\n    ${sum} += ${sizes[0]};\n`;
}

/**
 * A fragment entry point that reads from every buffer the blocks declare and takes the size of every storage
 * texture; null when they declare none.
 */
export function layoutEntry(parameters: RField[]): string | null {
  const reads: string[] = [];
  const counted: string[] = [];
  const textures: string[] = [];
  const sum = `${LAYOUT_ENTRY}_sum`;
  for (const p of parameters) {
    if (p.type?.kind !== "parameterBlock") continue;
    const fields = p.type.elementType?.fields ?? [];
    const data = fields.filter((f) => f.binding?.kind === "uniform");
    const first = data.map((f) => leaf(`${p.name}.${f.name}`, f.type)).find((r) => r !== null);
    if (first) reads.push(first);
    for (const f of fields) {
      const t = f.type;
      const e = `${p.name}.${f.name}`;
      const size = storageSize(e, t, sum, textures.length);
      if (size) {
        textures.push(size);
        continue;
      }
      if (t?.baseShape === "structuredBuffer") {
        counted.push(e);
        continue;
      }
      const read =
        t?.kind === "constantBuffer"
          ? leaf(e, t.elementType)
          : t?.baseShape === "byteAddressBuffer"
            ? `uint(${e}.Load(0))`
            : null;
      if (read) reads.push(read);
    }
  }
  if (!reads.length && !counted.length && !textures.length) return null;
  // The length of a buffer names its element type without reading an element, which an Atomic does not allow.
  const lengths = counted
    .map(
      (e, i) =>
        `    uint ${sum}_n${i}, ${sum}_s${i};\n    ${e}.GetDimensions(${sum}_n${i}, ${sum}_s${i});\n    ${sum} += ${sum}_n${i};\n`,
    )
    .join("");
  const body = reads.map((r) => `    ${sum} += ${r};\n`).join("") + lengths + textures.join("");
  return `\nfloat4 ${LAYOUT_ENTRY}() : SV_Target\n{\n    uint ${sum} = 0;\n${body}    return float4(float(${sum}), 0.0, 0.0, 1.0);\n}\n`;
}
