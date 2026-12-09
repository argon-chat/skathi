// The structs JS writes into buffers: their fields from Slang's reflection, every offset by WGSL's layout rules.

import { byText } from "../common/text";
import type { Compilation } from "./context";
import { fieldHint } from "./hints";
import { reflectedText, type RType, type WType } from "./reflection";
import type { FieldHint, StructSpec, TypeSpec } from "./types";

type BufferKind = "uniform" | "storage";

/** Slang's wrapper structs around an array or a matrix in a buffer, which WGSL's layout rules need. */
const WRAPPER_STRUCT = /^_(?:Array|MatrixStorage)_/;
/** Slang's WGSL suffixes a member's name with its index. */
const memberName = (wgsl: string) => wgsl.replace(/_\d+$/, "");

export class StructTable {
  readonly specs = new Map<string, StructSpec>();

  constructor(private readonly c: Compilation) {}

  private refuse(struct: string, field: string, message: string): null {
    this.c.problems.push(this.c.at.fieldAt(struct, field, message));
    return null;
  }

  /** Records the struct `r`, emitted in WGSL as `wgslName`, as a buffer of `kind` holds it. */
  register(r: RType, wgslName: string, kind: BufferKind): void {
    const name = r.name ?? wgslName;
    const placed = this.c.declared.structs[wgslName];
    if (!placed) throw new Error(`the WGSL has no struct ${wgslName}`);
    const byName = new Map(placed.members.map((m) => [memberName(m.name), m]));
    const fields: StructSpec["fields"] = [];
    const hints: Record<string, FieldHint> = {};
    for (const f of r.fields ?? []) {
      if (f.binding?.kind && f.binding.kind !== "uniform") continue;
      const m = byName.get(f.name);
      if (!m) continue;
      const type = this.typeSpec(f.type, m.type, kind, name, f.name);
      if (type === null) continue;
      fields.push([f.name, type, m.offset]);
      const hint = fieldHint(name, f, (message) => this.refuse(name, f.name, message));
      if (hint) hints[f.name] = hint;
    }
    const spec: StructSpec = {
      layout: kind,
      size: placed.size,
      align: placed.align,
      fields,
      ...(Object.keys(hints).length ? { hints } : {}),
    };
    const known = this.specs.get(name);
    if (known) {
      if (JSON.stringify({ ...known, layout: kind }) !== JSON.stringify(spec)) {
        this.c.problems.push(
          this.c.at.structAt(
            name,
            `struct ${name} is laid out one way in a uniform buffer and another in a storage buffer, so one JS struct ` +
              "cannot write both: pad its arrays and vectors to 16 bytes (float4, uint4), or use a struct of its own for each",
          ),
        );
      }
      if (known.layout === "uniform") return;
    }
    this.specs.set(name, spec);
  }

  /** Records a `[SkVertex]` struct. */
  registerVertex(name: string, spec: StructSpec): void {
    if (this.specs.has(name)) {
      this.c.problems.push(
        this.c.at.structAt(
          name,
          `struct ${name} is both a vertex buffer ([SkVertex]) and buffer data; use one struct for each`,
        ),
      );
    }
    this.specs.set(name, spec);
  }

  sorted(): Record<string, StructSpec> {
    return Object.fromEntries([...this.specs].sort(([a], [b]) => byText(a, b)));
  }

  private unwrap(t: WType): WType {
    if (t.kind !== "struct" || !WRAPPER_STRUCT.test(t.name)) return t;
    const members = this.c.declared.structs[t.name]?.members;
    return members?.length === 1 ? members[0]!.type : t;
  }

  private typeSpec(r: RType | undefined, w: WType, kind: BufferKind, struct: string, field: string): TypeSpec | null {
    const u = this.unwrap(w);
    const refuse = (message: string) => this.refuse(struct, field, message);
    const unsupported = `${struct}.${field}: this type cannot be in a buffer`;
    if (r?.kind === "scalar" && r.scalarType === "bool") {
      return refuse(`${struct}.${field} is a bool, which a GPU buffer cannot hold: make it a uint`);
    }
    if (r?.kind === "scalar" || r?.kind === "vector") return reflectedText(r) ?? refuse(unsupported);
    if (r?.kind === "matrix") return this.matrixSpec(r, w, u) ?? refuse(this.matrixProblem(w, struct, field));
    if (r?.kind === "array" && u.kind === "array") {
      const element = this.typeSpec(r.elementType, u.element, kind, struct, field);
      return element === null ? null : { array: element, count: u.count, stride: u.stride };
    }
    if (r?.kind === "struct" && u.kind === "struct") {
      this.register(r, u.name, kind);
      return { struct: r.name ?? u.name };
    }
    return refuse(unsupported);
  }

  private static rowMajor = (w: WType) =>
    w.kind === "struct" && w.name.startsWith("_MatrixStorage_") && !w.name.includes("_ColMajor");

  private matrixProblem(w: WType, struct: string, field: string): string {
    return StructTable.rowMajor(w)
      ? `${struct}.${field} is a row_major matrix, and a window.gpu buffer holds column-major ones: drop row_major, ` +
          "and write the matrix column by column from JS"
      : `${struct}.${field}: this matrix type cannot be in a buffer; use float matrices`;
  }

  /**
   * Element i is column i. A uniform buffer pads each column to 16 bytes, so a 2-row matrix there is an array of
   * vec2 columns 16 bytes apart rather than a WGSL matrix.
   */
  private matrixSpec(r: RType, w: WType, u: WType): TypeSpec | null {
    if (StructTable.rowMajor(w)) return null;
    const rows = r.rowCount ?? 0;
    if (u.kind !== "array" || u.element.kind !== "vector" || u.element.scalar !== "f32" || u.count === null)
      return null;
    if (u.element.length < rows) return null;
    const { stride } = u;
    if (stride === (rows === 2 ? 8 : 16)) return `mat${u.count}x${rows}<f32>`;
    return { array: `vec${rows}<f32>`, count: u.count, stride };
  }
}
