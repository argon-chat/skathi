// The declarations of the WGSL Slang emits, and their memory layout by the rules of WGSL (the ones naga's
// layouter applies, which every backend then follows): sizes, alignments, array strides and member offsets.

export type Scalar = "f32" | "i32" | "u32" | "f16" | "bool";

export type WType =
  | { kind: "scalar"; scalar: Scalar }
  | { kind: "vector"; scalar: Scalar; length: number }
  | { kind: "matrix"; columns: number; rows: number; scalar: Scalar }
  | { kind: "atomic"; scalar: Scalar }
  | { kind: "array"; element: WType; count: number | null }
  | { kind: "struct"; name: string }
  | { kind: "opaque"; name: string; params: string[] };

export interface WMember {
  name: string;
  type: WType;
  align: number | null;
  size: number | null;
  /** Its other attributes by name, with their arguments as written (`location` → `0`). */
  attributes: Record<string, string>;
}

export interface WGlobal {
  group: number;
  binding: number;
  name: string;
  /** `uniform`, `storage` or null for a texture or sampler. */
  space: string | null;
  access: string | null;
  type: WType;
}

export interface Wgsl {
  structs: Map<string, WMember[]>;
  globals: WGlobal[];
}

const SCALARS = new Set(["f32", "i32", "u32", "f16", "bool"]);
const SHORT: Record<string, string> = { f: "f32", i: "i32", u: "u32", h: "f16" };

/** Splits `a, b<c, d>, e` at its top-level commas. */
function splitTop(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "<" || c === "(") depth++;
    else if (c === ">" || c === ")") depth--;
    else if (c === "," && depth === 0) {
      out.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  const last = text.slice(start).trim();
  if (last) out.push(last);
  return out;
}

function count(text: string): number {
  const m = /^(?:[iu]32\()?\s*(\d+)[iu]?\s*\)?$/.exec(text.trim());
  if (!m) throw new Error(`the WGSL array count \`${text}\` is not a constant`);
  return Number(m[1]);
}

function scalarOf(text: string): Scalar {
  if (!SCALARS.has(text)) throw new Error(`\`${text}\` is not a WGSL scalar type`);
  return text as Scalar;
}

export function parseType(text: string): WType {
  const t = text.trim();
  const open = t.indexOf("<");
  const head = open < 0 ? t : t.slice(0, open).trim();
  const params = open < 0 ? [] : splitTop(t.slice(open + 1, t.lastIndexOf(">")));
  if (SCALARS.has(head)) return { kind: "scalar", scalar: head as Scalar };
  const vec = /^vec([234])([fiuh]?)$/.exec(head);
  if (vec) {
    const scalar = vec[2] ? SHORT[vec[2]]! : params[0]!;
    return { kind: "vector", length: Number(vec[1]), scalar: scalarOf(scalar) };
  }
  const mat = /^mat([234])x([234])([fh]?)$/.exec(head);
  if (mat) {
    const scalar = mat[3] ? SHORT[mat[3]]! : params[0]!;
    return { kind: "matrix", columns: Number(mat[1]), rows: Number(mat[2]), scalar: scalarOf(scalar) };
  }
  if (head === "atomic") return { kind: "atomic", scalar: scalarOf(params[0]!) };
  if (head === "array") {
    return { kind: "array", element: parseType(params[0]!), count: params[1] === undefined ? null : count(params[1]) };
  }
  if (/^(texture_|sampler|binding_array$|acceleration_structure$|ray_query$)/.test(head)) {
    return { kind: "opaque", name: head, params };
  }
  return { kind: "struct", name: head };
}

/** The type of one element of a `binding_array`, or the type itself. */
export function elementOf(t: WType): WType {
  return t.kind === "opaque" && t.name === "binding_array" && t.params[0] ? parseType(t.params[0]) : t;
}

const ATTRIBUTE = /@(\w+)(?:\(([^)]*)\))?/g;

function parseMember(text: string): WMember {
  let align: number | null = null;
  let size: number | null = null;
  const attributes: Record<string, string> = {};
  const bare = text.replace(ATTRIBUTE, (_m, name: string, arg: string | undefined) => {
    if (name === "align") align = Number(arg);
    else if (name === "size") size = Number(arg);
    else attributes[name] = (arg ?? "").replace(/\s+/g, "");
    return "";
  });
  const colon = bare.indexOf(":");
  return { name: bare.slice(0, colon).trim(), type: parseType(bare.slice(colon + 1)), align, size, attributes };
}

/** A type as WGSL spells it in full: `vec4<f32>`, `array<u32, 4>`, a struct's name. */
export function typeText(t: WType): string {
  switch (t.kind) {
    case "scalar":
      return t.scalar;
    case "vector":
      return `vec${t.length}<${t.scalar}>`;
    case "matrix":
      return `mat${t.columns}x${t.rows}<${t.scalar}>`;
    case "atomic":
      return `atomic<${t.scalar}>`;
    case "array":
      return t.count === null ? `array<${typeText(t.element)}>` : `array<${typeText(t.element)}, ${t.count}>`;
    case "struct":
      return t.name;
    case "opaque":
      return t.params.length ? `${t.name}<${t.params.join(", ")}>` : t.name;
  }
}

/** A value an entry point takes or returns: a user-defined one at a location, or a builtin. */
export type IoVar =
  { location: number; type: string; interpolate?: string; blendSrc?: number } | { builtin: string; type: string };

export interface WEntryPoint {
  name: string;
  stage: "vertex" | "fragment" | "compute";
  inputs: IoVar[];
  outputs: IoVar[];
}

/** The entry points of a WGSL module and what they take and return, structs flattened. */
export function parseEntryPoints(code: string, structs: Map<string, WMember[]>): WEntryPoint[] {
  const out: WEntryPoint[] = [];
  const io = (member: WMember, into: IoVar[]) => {
    if (member.type.kind === "struct") {
      for (const inner of structs.get(member.type.name) ?? []) io(inner, into);
      return;
    }
    const a = member.attributes;
    const type = typeText(member.type);
    if (a.builtin !== undefined) into.push({ builtin: a.builtin, type });
    else if (a.location !== undefined) {
      into.push({
        location: Number(a.location),
        type,
        ...(a.interpolate ? { interpolate: a.interpolate } : {}),
        ...(a.blend_src !== undefined ? { blendSrc: Number(a.blend_src) } : {}),
      });
    }
  };
  for (const m of code.matchAll(/@(vertex|fragment|compute)\b[^{;]*?\bfn\s+(\w+)\s*\(/g)) {
    const open = m.index + m[0].length - 1;
    const close = closing(code, open);
    const inputs: IoVar[] = [];
    for (const param of splitTop(code.slice(open + 1, close - 1))) io(parseMember(param), inputs);
    const outputs: IoVar[] = [];
    const result = /^\s*->\s*([^{]*)\{/.exec(code.slice(close));
    if (result) io(parseMember(`result: ${result[1]!}`), outputs);
    out.push({ name: m[2]!, stage: m[1] as WEntryPoint["stage"], inputs, outputs });
  }
  return out;
}

export function parseWgsl(code: string): Wgsl {
  const structs = new Map<string, WMember[]>();
  for (const m of code.matchAll(/\bstruct\s+(\w+)\s*\{([^}]*)\}/g)) {
    structs.set(m[1]!, splitTop(m[2]!).map(parseMember));
  }
  const globals: WGlobal[] = [];
  for (const m of code.matchAll(/((?:@\w+\(\s*\d+\s*\)\s*)+)var(?:<([^>]*)>)?\s+(\w+)\s*:\s*([^;]+);/g)) {
    const group = /@group\(\s*(\d+)\s*\)/.exec(m[1]!);
    const binding = /@binding\(\s*(\d+)\s*\)/.exec(m[1]!);
    if (!group || !binding) continue;
    const [space, access] = (m[2] ?? "").split(",").map((s) => s.trim());
    globals.push({
      group: Number(group[1]),
      binding: Number(binding[1]),
      name: m[3]!,
      space: space || null,
      access: access || (space === "storage" ? "read" : null),
      type: parseType(m[4]!),
    });
  }
  return { structs, globals };
}

export interface WFunction {
  name: string;
  stage: "vertex" | "fragment" | "compute" | null;
  body: string;
}

/** The index just past the bracket that closes the one at `open`. */
function closing(code: string, open: number): number {
  const pair = code[open] === "(" ? ")" : "}";
  let depth = 0;
  for (let i = open; i < code.length; i++) {
    if (code[i] === code[open]) depth++;
    else if (code[i] === pair && --depth === 0) return i + 1;
  }
  return code.length;
}

export function parseFunctions(code: string): WFunction[] {
  const out: WFunction[] = [];
  for (const m of code.matchAll(/\bfn\s+(\w+)\s*\(/g)) {
    const params = m.index + m[0].length - 1;
    const open = code.indexOf("{", closing(code, params));
    if (open < 0) continue;
    const head = code.slice(Math.max(code.lastIndexOf("}", m.index), code.lastIndexOf(";", m.index)) + 1, m.index);
    const stage = /@(vertex|fragment|compute)\b/.exec(head)?.[1] as WFunction["stage"] | undefined;
    out.push({ name: m[1]!, stage: stage ?? null, body: code.slice(open, closing(code, open)) });
  }
  return out;
}

/** The names a function body mentions, other than as a member after `.`. */
export function namesIn(body: string): string[] {
  return [...body.matchAll(/(?<![.\w])[A-Za-z_]\w*/g)].map((m) => m[0]);
}

/** Every call of a builtin whose name matches `name`, with its arguments as written. */
export function callsOf(body: string, name: RegExp): Array<{ name: string; args: string[] }> {
  const out: Array<{ name: string; args: string[] }> = [];
  for (const m of body.matchAll(new RegExp(`(?<![.\\w])(${name.source})\\s*\\(`, "g"))) {
    const open = m.index + m[0].length - 1;
    out.push({ name: m[1]!, args: splitTop(body.slice(open + 1, closing(body, open) - 1)) });
  }
  return out;
}

const roundUp = (to: number, n: number) => Math.ceil(n / to) * to;

export interface Placed {
  name: string;
  type: WType;
  offset: number;
  size: number;
}

/** Sizes and alignments of the types of one WGSL module. */
export class Layout {
  readonly #structs: Map<string, WMember[]>;
  readonly #cache = new Map<string, { size: number; align: number; members: Placed[] }>();

  constructor(structs: Map<string, WMember[]>) {
    this.#structs = structs;
  }

  align(t: WType): number {
    switch (t.kind) {
      case "scalar":
      case "atomic":
        return t.scalar === "f16" ? 2 : 4;
      case "vector":
        return (t.length === 3 ? 4 : t.length) * (t.scalar === "f16" ? 2 : 4);
      case "matrix":
        return this.align({ kind: "vector", length: t.rows, scalar: t.scalar });
      case "array":
        return this.align(t.element);
      case "struct":
        return this.struct(t.name).align;
      case "opaque":
        throw new Error(`${t.name} has no memory layout`);
    }
  }

  /** The size; a runtime-sized array counts one element, the least a binding of it can hold. */
  size(t: WType): number {
    switch (t.kind) {
      case "scalar":
      case "atomic":
        return t.scalar === "f16" ? 2 : 4;
      case "vector":
        return t.length * (t.scalar === "f16" ? 2 : 4);
      case "matrix": {
        const column: WType = { kind: "vector", length: t.rows, scalar: t.scalar };
        return t.columns * roundUp(this.align(column), this.size(column));
      }
      case "array":
        return (t.count ?? 1) * this.stride(t);
      case "struct":
        return this.struct(t.name).size;
      case "opaque":
        throw new Error(`${t.name} has no memory layout`);
    }
  }

  stride(t: Extract<WType, { kind: "array" }>): number {
    return roundUp(this.align(t.element), this.size(t.element));
  }

  struct(name: string): { size: number; align: number; members: Placed[] } {
    const known = this.#cache.get(name);
    if (known) return known;
    const members = this.#structs.get(name);
    if (!members) throw new Error(`the WGSL has no struct ${name}`);
    let end = 0;
    let align = 1;
    const placed: Placed[] = [];
    for (const m of members) {
      const a = m.align ?? this.align(m.type);
      const size = m.size ?? this.size(m.type);
      const offset = roundUp(a, end);
      placed.push({ name: m.name, type: m.type, offset, size });
      end = offset + size;
      align = Math.max(align, a);
    }
    const out = { size: roundUp(align, end), align, members: placed };
    this.#cache.set(name, out);
    return out;
  }
}
