// Where a problem the build finds is written, from the declarations Slang read in the shader and the modules of
// the app it imports.

import { resolve } from "node:path";
import type { Problem } from "../common/problem";
import { codeOf } from "../common/text";
import type { Declaration, DeclaredModule } from "./reflection";
import { READ_WRITE_FORMATS } from "./webgpu";
import type { ShaderSource } from "./types";

const samePath = (p: string): string => resolve(p).replace(/\\/g, "/").toLowerCase();

/** The struct a type names: `ParameterBlock<Scene>`, `ConstantBuffer<Rule, DefaultDataLayout>` or `Scene`. */
const heldStruct = (type: string): string =>
  /^(?:ParameterBlock|ConstantBuffer)<\s*([\w.]+)/.exec(type)?.[1] ?? type.replace(/<.*$/, "");

export class Locator {
  /** The shader's own module first, then the app's modules it imports, each with its file as written. */
  private readonly own: Array<{ file: string; declarations: Declaration[] }> = [];

  constructor(
    private readonly s: ShaderSource,
    modules: DeclaredModule[],
    helpers: ReadonlyMap<string, string>,
  ) {
    const files = new Map([...helpers.keys()].map((f) => [samePath(f), f]));
    for (const m of modules) {
      const file = m.file === s.sourceName ? s.file : files.get(samePath(m.file));
      if (file === undefined) continue;
      const entry = { file, declarations: m.declarations };
      if (file === s.file) this.own.unshift(entry);
      else this.own.push(entry);
    }
  }

  /** The whole file. */
  file(message: string): Problem {
    return { severity: "error", file: this.s.file, line: 0, column: 0, message };
  }

  /** Where `d` is written, or the whole file. */
  of(d: Declaration | undefined, message: string): Problem {
    const file = d?.file === this.s.sourceName ? this.s.file : this.fileOf(d?.file);
    if (!d || file === undefined || !d.line) return this.file(message);
    return { severity: "error", file, line: d.line, column: d.column ?? 0, message };
  }

  private fileOf(name: string | undefined): string | undefined {
    if (name === undefined) return undefined;
    const wanted = samePath(name);
    return this.own.find((m) => samePath(m.file) === wanted)?.file;
  }

  /** The declarations at module scope of the shader's own file. */
  get main(): Declaration[] {
    return this.own[0]?.file === this.s.file ? this.own[0].declarations : [];
  }

  /** The first declaration of `name` at module scope in the shader or the app's modules it imports. */
  declaration(name: string): Declaration | undefined {
    for (const m of this.own) {
      const d = m.declarations.find((d) => d.name === name);
      if (d) return d;
    }
    return undefined;
  }

  /** Every function the shader's own file declares, methods included. */
  functions(): Declaration[] {
    const out: Declaration[] = [];
    const walk = (ds: Declaration[]) => {
      for (const d of ds) {
        if (d.kind === "func") out.push(d);
        else walk(d.children ?? []);
      }
    };
    walk(this.main);
    return out;
  }

  private struct(name: string | undefined): Declaration | undefined {
    if (name === undefined) return undefined;
    const bare = name.split(".").at(-1)!;
    const find = (ds: Declaration[]): Declaration | undefined => {
      for (const d of ds) {
        if (d.kind === "struct" && d.name === bare) return d;
        const inner = d.kind === "namespace" ? find(d.children ?? []) : undefined;
        if (inner) return inner;
      }
      return undefined;
    };
    for (const m of this.own) {
      const found = find(m.declarations);
      if (found) return found;
    }
    return undefined;
  }

  private field(struct: string | undefined, field: string): Declaration | undefined {
    return this.struct(struct)?.children?.find((d) => d.kind === "variable" && d.name === field);
  }

  declaredAt(name: string, message: string): Problem {
    return this.of(this.declaration(name), message);
  }

  /** Where `field` of `struct` is declared, or the struct when the field cannot be found. */
  fieldAt(struct: string | undefined, field: string, message: string): Problem {
    const s = this.struct(struct);
    return this.of(this.field(struct, field) ?? s ?? this.declaration(field), message);
  }

  structAt(struct: string, message: string): Problem {
    return this.of(this.struct(struct) ?? this.declaration(struct), message);
  }

  /** The type a field is declared with, through aliases: `SamplerComparisonState`. */
  fieldType(struct: string | undefined, field: string): string | null {
    return this.field(struct, field)?.type ?? null;
  }

  /** The read-write storage texture of the block declared at a position of the shader, when it has one. */
  readWriteField = (line: number, column: number, message: string): Problem | null => {
    const block = this.main.find((d) => d.kind === "variable" && d.line === line && d.column === column);
    const fields = block?.type ? (this.struct(heldStruct(block.type))?.children ?? []) : [];
    const textures = fields.filter((d) => d.kind === "variable" && /^RWTexture/.test(d.type ?? ""));
    return textures.length === 1 ? this.of(textures[0], message) : null;
  };

  /** The field a method is called on at a position of the shader: `block.field.method(…)`. */
  receiverField = (line: number, column: number, message: string): Problem | null => {
    const text = codeOf(this.s.source).split("\n")[line - 1] ?? "";
    for (const call of text.matchAll(/\b(\w+(?:\s*\.\s*\w+)+)\s*\.\s*\w+\s*\(/g)) {
      const start = call.index + 1;
      if (column < start || column > start + call[0].length) continue;
      const [root, ...path] = call[1]!.split(".").map((p) => p.trim());
      const global = this.declaration(root!);
      let struct = global?.kind === "variable" && global.type ? heldStruct(global.type) : null;
      for (const field of path.slice(0, -1)) {
        const type = struct ? this.fieldType(struct, field) : null;
        struct = type ? heldStruct(type) : null;
      }
      const field = struct ? this.field(struct, path.at(-1)!) : undefined;
      return field ? this.of(field, message) : null;
    }
    return null;
  };
}

/** A read-write storage texture in a format WebGPU only reads or writes, with the write-only type to declare instead. */
export const readWriteMessage = (format: string, writeOnly: string): string =>
  `WebGPU reads and writes a storage texture only in ${[...READ_WRITE_FORMATS].join(", ")}, and this is ` +
  `${format}: declare it ${writeOnly} and write with .Store() if the shader only writes it, or read it ` +
  "through a second, sampled binding";
