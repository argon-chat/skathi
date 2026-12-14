// The schema of a CSS effect, read from the reflection of its struct: the CSS function name, argument order,
// packing slots, types, defaults and flags. A new effect needs no registration in Rust or JS.

import { basename } from "node:path";
import { attr, type Attribute } from "../redslangc";
import type { Problem } from "../common/problem";

/** Bumped when the prelude or generated wrapper changes codegen or schema shape; Rust refuses an unknown one. */
export const SCHEMA = 17;

/** Floats per instance (`EffectQuad::params`); raising it widens every effect quad. */
export const PARAM_SLOTS = 32;

/** `SkTexture` fields per effect: the bindings the renderers provide. */
const TEXTURE_SLOTS = 4;
export const MAX_COLOR_STOPS = 16;
export const EFFECT_COLOR_SLOTS = 32;

/** The parameter the generated wrapper declares so that reflection describes the effect's struct. */
export const REFLECT_PARAM = "sk_reflect";

export class SchemaError extends Error {}

type ParamKind = "number" | "length" | "color" | "colors" | "texture" | "enum";
export type EnumCase = { name: string; css: string; value: number };
type Rgba = [number, number, number, number];

export type ParamSchema = {
  name: string;
  kind: ParamKind;
  cases?: EnumCase[];
  capacity?: number;
  stops?: Rgba[];
  /** A texture's first slot holds its width and the next its height, which the host writes. */
  slot: number;
  required: boolean;
  /** A texture's is what it reads as while missing, straight RGBA. */
  default: Rgba;
  range: [number, number] | null;
  /** A texture's binding, 0..3 (t3..t6), in declaration order. */
  texture?: number;
  /** A texture sampled as stored, without premultiplying ([SkLinear]). */
  linear?: boolean;
};

/** The single-slot parameters the host or the renderer reads by slot. */
interface EffectSlots {
  backdropRadiusParam: number | null;
  /** `[SkBackdropReach]`: how far outside its quad the effect samples the backdrop. */
  backdropReachParam: number | null;
  bleedParam: number | null;
  animatedParam: number | null;
  /** `[SkPointer]`'s first slot: the host writes the pointer there; not a CSS argument. */
  pointerParam: number | null;
  /** `[SkPointerTimes]`'s first slot, host-filled like `pointerParam`. */
  pointerTimesParam: number | null;
  pressParam: number | null;
  releaseParam: number | null;
  /** Scalar [SkQuality] tier supplied by the painter. */
  qualityParam: number | null;
}

export type EffectSchema = EffectSlots & {
  name: string;
  struct: string;
  doc: string | null;
  backdrop: boolean;
  /** `[SkContent]`: drawn in place of its element's own painting, which it reads. */
  content: boolean;
  /** `[SkHistory]`: keeps state per element from frame to frame. */
  history: boolean;
  /** `[SkBackdropLinear]`: reads its backdrop in linear, extended light and returns linear light. */
  backdropLinear: boolean;
  params: ParamSchema[];
  /** The time slots of an `[SkAnimatedFor]` field: times on the effect clock. */
  clockSlots: number[];
  /** The longest `[SkAnimatedFor]` window, in seconds. */
  clockWindow: number | null;
  signature: string;
};

/** A field the generated wrapper unpacks from the slots. */
export type Field = {
  name: string;
  enumType?: string;
  colors?: { offset: number; capacity: number };
  components: number;
  slot: number;
  /** An `SkTexture`: its binding and the colour it reads as while missing, as `sample` returns it. */
  texture?: { index: number; fallback: Rgba };
};

interface ReflType {
  enumeration?: { type: string; cases: EnumCase[] };
  kind?: string;
  name?: string;
  scalarType?: string;
  elementType?: ReflType;
  elementCount?: number | string;
  userAttribs?: Attribute[];
  fields?: ReflField[];
}
interface ReflField {
  name?: unknown;
  type?: ReflType;
  userAttribs?: Attribute[];
}
interface ReflParam {
  name?: string;
  type?: ReflType;
  binding?: { kind?: unknown; index?: unknown };
}
export interface Reflection {
  parameters?: ReflParam[];
}

/** The attributes that make a field a CSS argument, which a host-filled field or a texture cannot take. */
const CSS_ARGUMENT_ATTRIBUTES = [
  "SkDefault",
  "SkRange",
  "SkLength",
  "SkColor",
  "SkOptional",
  "SkAnimated",
  "SkBleed",
  "SkBackdropRadius",
  "SkBackdropReach",
];

/** The fields the host fills rather than CSS, with the width each takes. */
const HOST_FILLED = {
  SkPointer: { components: 2, slot: "pointerParam" },
  SkPointerTimes: { components: 3, slot: "pointerTimesParam" },
  SkPress: { components: 4, slot: "pressParam" },
  SkRelease: { components: 3, slot: "releaseParam" },
  SkQuality: { components: 1, slot: "qualityParam" },
} as const satisfies Record<string, { components: number; slot: keyof EffectSlots }>;

/** Scalar markers on a CSS argument, and whether each needs `[SkLength]` beside it. */
const MARKERS: Array<[attribute: string, slot: keyof EffectSlots, length: boolean]> = [
  ["SkBackdropRadius", "backdropRadiusParam", true],
  ["SkBackdropReach", "backdropReachParam", true],
  ["SkBleed", "bleedParam", true],
  ["SkAnimated", "animatedParam", false],
];

const COMPONENT_SUFFIX = ["x", "y", "z", "w"];

export function parseDefault(text: string, components: number, where: string): Rgba {
  const out: Rgba = [0, 0, 0, 0];
  const raw = text.trim();
  if (raw.startsWith("#")) {
    const hex = raw.slice(1);
    const wide = hex.length > 4;
    const step = wide ? 2 : 1;
    const groups = hex.length / step;
    if (![3, 4].includes(groups) || !/^[0-9a-fA-F]+$/.test(hex)) {
      throw new SchemaError(`${where}: \`${raw}\` is not a #rgb/#rgba/#rrggbb/#rrggbbaa colour`);
    }
    for (let c = 0; c < 4; c += 1) {
      if (c >= groups) {
        out[c] = 1;
        continue;
      }
      const piece = hex.slice(c * step, c * step + step);
      out[c] = parseInt(wide ? piece : piece + piece, 16) / 255;
    }
    return out;
  }
  const numbers = raw
    .split(/[\s,]+/)
    .filter(Boolean)
    .map((n) => {
      const v = Number(n);
      if (!Number.isFinite(v)) throw new SchemaError(`${where}: \`${n}\` is not a number`);
      return v;
    });
  if (numbers.length === 0) throw new SchemaError(`${where}: empty [SkDefault]`);
  if (numbers.length === 1) {
    for (let c = 0; c < components; c += 1) out[c] = numbers[0]!;
    return out;
  }
  if (numbers.length !== components) {
    throw new SchemaError(
      `${where}: [SkDefault] has ${numbers.length} values but the field has ${components} component(s)`,
    );
  }
  for (let c = 0; c < components; c += 1) out[c] = numbers[c]!;
  return out;
}

/**
 * The float slots of the parameter block. A field may start at a slot that is free, in range, and does not
 * straddle a 16-byte (four-slot) boundary (HLSL's rule).
 */
class SlotMap {
  private readonly used: boolean[] = new Array(PARAM_SLOTS).fill(false);

  fits(slot: number, components: number): boolean {
    if (slot < 0 || slot + components > PARAM_SLOTS) return false;
    if (components > 1 && Math.floor(slot / 4) !== Math.floor((slot + components - 1) / 4)) return false;
    for (let c = 0; c < components; c += 1) if (this.used[slot + c]) return false;
    return true;
  }

  take(slot: number, components: number): void {
    for (let c = 0; c < components; c += 1) this.used[slot + c] = true;
  }

  /** The first slot a field fits at, taken; -1 when none is left. */
  allocate(components: number): number {
    for (let slot = 0; slot + components <= PARAM_SLOTS; slot += 1) {
      if (this.fits(slot, components)) {
        this.take(slot, components);
        return slot;
      }
    }
    return -1;
  }
}

const isTexture = (type: ReflType | undefined): boolean => type?.kind === "struct" && type.name === "SkTexture";

const isColors = (type: ReflType | undefined): boolean => type?.kind === "struct" && type.name === "SkColors";

function fieldComponents(type: ReflType | undefined, where: string): number {
  if (isColors(type)) return 1;
  if (isTexture(type)) return 2;
  if (type?.enumeration) return 1;
  if (type?.kind === "scalar") {
    if (type.scalarType !== "float32") {
      throw new SchemaError(
        `${where}: parameters are floats in the instance buffer, so \`${type.scalarType}\` ` +
          "is not a legal parameter type — declare a `float` or an enum",
      );
    }
    return 1;
  }
  if (type?.kind === "vector") {
    if (type.elementType?.scalarType !== "float32") {
      throw new SchemaError(`${where}: only float vectors may be parameters`);
    }
    const n = Number(type.elementCount);
    if (![2, 3, 4].includes(n)) throw new SchemaError(`${where}: unsupported vector width ${n}`);
    return n;
  }
  throw new SchemaError(
    `${where}: unsupported parameter type \`${type?.name ?? type?.kind ?? "?"}\` — a parameter must be ` +
      "`float`, `float2`, `float3`, `float4`, an enum, `SkColors<N>` or `SkTexture` (an image: matrices, arrays, raw " +
      "textures and samplers cannot ride in the 32-float parameter block)",
  );
}

const defaultOf = (attrs: Attribute[], components: number, where: string): Rgba => {
  const given = attr(attrs, "SkDefault");
  return given ? parseDefault(String(given.arguments?.[0] ?? ""), components, where) : [0, 0, 0, 0];
};

/** `[SkSlot]` runs are reserved first; the other fields then pack in declaration order. */
function pinnedSlots(fields: ReflField[], slots: SlotMap, prefix: string): Map<string, number> {
  const pinned = new Map<string, number>();
  for (const field of fields) {
    const slotAttr = attr(field.userAttribs, "SkSlot");
    if (!slotAttr) continue;
    const where = `${prefix}.${String(field.name)}\``;
    const components = fieldComponents(field.type, where);
    const slot = Number(slotAttr.arguments?.[0]);
    if (!Number.isInteger(slot) || !slots.fits(slot, components)) {
      throw new SchemaError(
        `${where}: [SkSlot(${slotAttr.arguments?.[0]})] is not a legal home for a ` +
          `${components}-component parameter — it must be free, inside 0..${PARAM_SLOTS - 1}, ` +
          "and must not straddle a four-slot boundary",
      );
    }
    slots.take(slot, components);
    pinned.set(String(field.name), slot);
  }
  return pinned;
}

/** Type-directed matching needs a skippable parameter's kind to differ from the next one's, else `ripple(1)` is ambiguous. */
function checkOptionalOrder(params: ParamSchema[], source: string, name: string): void {
  for (let i = 0; i < params.length; i += 1) {
    const cur = params[i]!;
    const next = params[i + 1];
    if (cur.required || !next || next.kind !== cur.kind) continue;
    throw new SchemaError(
      `${source}: \`${name}\` — optional parameter \`${cur.name}\` has the same CSS ` +
        `type (${cur.kind}) as the parameter after it (\`${next.name}\`), so an ` +
        "argument in that position would be ambiguous. Make it required, reorder, or change " +
        "its type.",
    );
  }
}

function effectName(structAttrs: Attribute[], source: string, structName: string): string {
  const effectAttr = attr(structAttrs, "SkEffect");
  if (!effectAttr) {
    throw new SchemaError(
      `${source}: \`struct ${structName}\` has no [SkEffect("<name>")] attribute — that ` +
        "attribute is what gives the effect its CSS function name",
    );
  }
  const name = String(effectAttr.arguments?.[0] ?? "");
  if (!/^[a-z][a-z0-9-]*$/.test(name)) {
    throw new SchemaError(
      `${source}: [SkEffect("${name}")] — an effect name must be a lowercase CSS ident ` +
        "(`[a-z][a-z0-9-]*`), because it becomes a CSS function name",
    );
  }
  return name;
}

export function buildSchema(
  reflection: Reflection | null,
  structName: string,
  source: string,
): { effect: EffectSchema; fields: Field[] } {
  const param = (reflection?.parameters ?? []).find((p) => p?.name === REFLECT_PARAM);
  const element = param?.type?.elementType;
  if (!element || element.kind !== "struct") {
    throw new SchemaError(
      `${source}: the compiler reflected no struct for \`${structName}\` — this is an internal ` +
        "error in the effect toolchain, not in your shader",
    );
  }
  const structAttrs = element.userAttribs ?? [];
  const name = effectName(structAttrs, source, structName);
  const has = (attrs: Attribute[], a: string) => attr(attrs, a) !== undefined;

  const params: ParamSchema[] = [];
  const fields: Field[] = [];
  const marked: EffectSlots = {
    backdropRadiusParam: null,
    backdropReachParam: null,
    bleedParam: null,
    animatedParam: null,
    pointerParam: null,
    pointerTimesParam: null,
    pressParam: null,
    releaseParam: null,
    qualityParam: null,
  };
  const clockSlots: number[] = [];
  let clockWindow: number | null = null;
  let textures = 0;
  let colorSlots = 0;
  const slots = new SlotMap();
  const pinned = pinnedSlots(element.fields ?? [], slots, `${source}: \`${structName}`);

  for (const field of element.fields ?? []) {
    const fieldName = String(field.name);
    const where = `${source}: \`${structName}.${fieldName}\``;
    const attrs = field.userAttribs ?? [];
    const components = fieldComponents(field.type, where);
    const isColor = has(attrs, "SkColor");
    const isLength = has(attrs, "SkLength");
    const optional = has(attrs, "SkOptional");

    if (isColor && components !== 4) throw new SchemaError(`${where}: [SkColor] is only legal on a float4 (RGBA)`);
    if (isColor && isLength) throw new SchemaError(`${where}: [SkColor] and [SkLength] are mutually exclusive`);
    if (optional && components > 1 && !isColor && !isTexture(field.type)) {
      // A bare vector expands to one CSS argument per component and optional parameters are
      // skipped one argument at a time, so half a `float2` could be filled in.
      throw new SchemaError(
        `${where}: [SkOptional] is not allowed on a float${components} — it expands to ` +
          `${components} CSS arguments and only some of them could be omitted. Split it into ` +
          "scalar fields, or drop [SkOptional].",
      );
    }

    const slot = pinned.get(fieldName) ?? slots.allocate(components);
    if (slot < 0) {
      throw new SchemaError(
        `${where}: no room left in the parameter block. An effect quad carries ` +
          `${PARAM_SLOTS} floats (EffectQuad::params) and a <color> costs 4; ` +
          "drop or merge a parameter.",
      );
    }

    const linear = has(attrs, "SkLinear");
    const enumeration = field.type?.enumeration;
    if (isTexture(field.type) || isColors(field.type) || enumeration) {
      const refused = [
        ...CSS_ARGUMENT_ATTRIBUTES.filter((a) => a !== "SkDefault" && a !== "SkOptional"),
        "SkAnimatedFor",
        ...Object.keys(HOST_FILLED),
      ].find((a) => has(attrs, a));
      if (refused)
        throw new SchemaError(`${where}: [${refused}] cannot go on an ${enumeration ? "enum" : field.type?.name}`);
    }
    if (isTexture(field.type)) {
      if (textures === TEXTURE_SLOTS) {
        throw new SchemaError(`${where}: an effect samples at most ${TEXTURE_SLOTS} SkTexture images`);
      }
      const fallback = defaultOf(attrs, 4, where);
      const [r, g, b, a] = fallback;
      fields.push({
        name: fieldName,
        components,
        slot,
        texture: { index: textures, fallback: linear ? fallback : [r * a, g * a, b * a, a] },
      });
      params.push({
        name: fieldName,
        kind: "texture",
        slot,
        required: !optional,
        default: fallback,
        range: null,
        texture: textures,
        linear,
      });
      textures += 1;
      continue;
    }
    if (linear) throw new SchemaError(`${where}: [SkLinear] is only legal on an SkTexture`);
    if (isColors(field.type)) {
      const capacity = Number(field.type?.fields?.find((f) => f.name === "stops")?.type?.elementCount);
      if (!Number.isInteger(capacity) || capacity < 1 || capacity > MAX_COLOR_STOPS)
        throw new SchemaError(`${where}: SkColors capacity must be 1..${MAX_COLOR_STOPS}`);
      if (colorSlots + capacity > EFFECT_COLOR_SLOTS)
        throw new SchemaError(`${where}: at most ${EFFECT_COLOR_SLOTS} colour stops across all SkColors fields`);
      const given = attr(attrs, "SkDefault");
      const stops = given
        ? String(given.arguments?.[0] ?? "")
            .trim()
            .split(/\s+/)
            .map((text) => {
              if (!text.startsWith("#"))
                throw new SchemaError(`${where}: use space-separated hex colours in [SkDefault]`);
              return parseDefault(text, 4, where);
            })
        : [[0, 0, 0, 0] as Rgba];
      if (stops.length > capacity) throw new SchemaError(`${where}: [SkDefault] takes at most ${capacity} colours`);
      fields.push({ name: fieldName, components, slot, colors: { offset: colorSlots, capacity } });
      params.push({
        name: fieldName,
        kind: "colors",
        slot,
        required: !optional,
        capacity,
        stops,
        default: [stops.length, 0, 0, 0],
        range: null,
      });
      colorSlots += capacity;
      continue;
    }
    if (enumeration) {
      const { type, cases } = enumeration;
      const given = attr(attrs, "SkDefault");
      const raw = String(given?.arguments?.[0] ?? "")
        .trim()
        .toLowerCase();
      const choice = given
        ? cases.find((c) => c.css === raw || c.name.toLowerCase() === raw || (raw !== "" && c.value === Number(raw)))
        : cases[0];
      if (!choice) {
        throw new SchemaError(`${where}: choose a [SkDefault] from ${cases.map((c) => c.css).join(", ")}`);
      }
      fields.push({ name: fieldName, components, slot, enumType: type });
      params.push({
        name: fieldName,
        kind: "enum",
        cases,
        slot,
        required: !optional,
        default: [choice.value, 0, 0, 0],
        range: null,
      });
      continue;
    }
    fields.push({ name: fieldName, components, slot });

    const animatedFor = attr(attrs, "SkAnimatedFor");
    if (animatedFor) {
      const seconds = Number(animatedFor.arguments?.[0]);
      if (!Number.isFinite(seconds) || seconds <= 0) {
        throw new SchemaError(
          `${where}: [SkAnimatedFor(${animatedFor.arguments?.[0]})] needs a positive number of seconds`,
        );
      }
      clockWindow = Math.max(clockWindow ?? 0, seconds);
      if (has(attrs, "SkPress") || has(attrs, "SkRelease")) clockSlots.push(slot + 2);
      else for (let c = 0; c < components; c += 1) clockSlots.push(slot + c);
    }

    const host = (Object.keys(HOST_FILLED) as Array<keyof typeof HOST_FILLED>).filter((a) => has(attrs, a));
    if (host.length > 1) throw new SchemaError(`${where}: host attributes ${host.join(", ")} are mutually exclusive`);
    if (host[0]) {
      const kind = host[0];
      const wanted = HOST_FILLED[kind].components;
      if (components !== wanted) {
        throw new SchemaError(`${where}: [${kind}] requires float${wanted === 1 ? "" : wanted}`);
      }
      if (kind === "SkQuality" && animatedFor) {
        throw new SchemaError(`${where}: [SkQuality] cannot be an animation clock`);
      }
      const css = CSS_ARGUMENT_ATTRIBUTES.find((a) => has(attrs, a));
      if (css) {
        throw new SchemaError(
          `${where}: [${css}] cannot go on a [${kind}] parameter — the host fills it, it is not a CSS argument`,
        );
      }
      const key = HOST_FILLED[kind].slot;
      if (marked[key] !== null)
        throw new SchemaError(`${where}: [${kind}] appears more than once in \`${structName}\``);
      marked[key] = slot;
      continue;
    }

    const defaults = defaultOf(attrs, components, where);
    const rangeAttr = attr(attrs, "SkRange");
    const range: [number, number] | null = rangeAttr
      ? [Number(rangeAttr.arguments?.[0]), Number(rangeAttr.arguments?.[1])]
      : null;
    if (isColor) {
      params.push({ name: fieldName, kind: "color", slot, required: !optional, default: defaults, range: null });
    } else {
      for (let c = 0; c < components; c += 1) {
        params.push({
          name: components === 1 ? fieldName : `${fieldName}.${COMPONENT_SUFFIX[c]}`,
          kind: isLength ? "length" : "number",
          slot: slot + c,
          required: !optional,
          default: [defaults[c]!, 0, 0, 0],
          range,
        });
      }
    }

    for (const [marker, key, needsLength] of MARKERS) {
      if (!has(attrs, marker)) continue;
      if (marked[key] !== null) {
        throw new SchemaError(`${where}: [${marker}] appears more than once in \`${structName}\``);
      }
      if (components !== 1) throw new SchemaError(`${where}: [${marker}] is only legal on a scalar \`float\``);
      if (needsLength && !isLength) {
        throw new SchemaError(`${where}: [${marker}] requires [SkLength] on the same field`);
      }
      marked[key] = slot;
    }
  }

  const backdropLinear = has(structAttrs, "SkBackdropLinear");
  const backdrop =
    has(structAttrs, "SkBackdrop") ||
    marked.backdropRadiusParam !== null ||
    marked.backdropReachParam !== null ||
    backdropLinear;
  checkOptionalOrder(params, source, name);
  const signature = `${name}(${params
    .map((p) => {
      const kind = p.cases?.map((c) => c.css).join(" | ") ?? p.kind;
      return `<${p.name === kind ? kind : `${kind}:${p.name}`}>${p.required ? "" : "?"}`;
    })
    .join(", ")})`;
  const doc = attr(structAttrs, "SkDoc");

  return {
    effect: {
      name,
      struct: structName,
      doc: doc ? String(doc.arguments?.[0] ?? "") : null,
      backdrop,
      content: has(structAttrs, "SkContent"),
      history: has(structAttrs, "SkHistory"),
      backdropLinear,
      params,
      ...marked,
      clockSlots,
      clockWindow,
      signature,
    },
    fields,
  };
}

/** The struct name must be known before compiling (the probe wrapper names it): one `struct <Name> : IEffect` per file. */
export function findStruct(file: string, source: string): string {
  const stripped = source.replace(/\/\/[^\n]*/g, "").replace(/\/\*[\s\S]*?\*\//g, "");
  const matches = [...stripped.matchAll(/\bstruct\s+([A-Za-z_]\w*)\s*:\s*(?:sk\.)?IEffect\b/g)];
  if (matches.length === 0) {
    throw new SchemaError(
      `${basename(file)}: no \`struct <Name> : IEffect\` found. An effect is a struct that ` +
        "conforms to the `IEffect` interface from the `sk` prelude (`import sk;`).",
    );
  }
  if (matches.length > 1) {
    throw new SchemaError(
      `${basename(file)}: ${matches.length} effect structs in one file ` +
        `(${matches.map((m) => m[1]).join(", ")}) — one effect per file`,
    );
  }
  return matches[0]![1]!;
}

/** Where a schema complaint about `Struct.field` points: the field's declaration. */
function locate(source: string, message: string): { line: number; column: number } {
  const field = /`\w+\.(\w+)`/.exec(message)?.[1];
  const struct = /`(?:struct )?(\w+)`/.exec(message)?.[1];
  const lines = source.split("\n");
  const find = (re: RegExp) => lines.findIndex((l) => re.test(l.replace(/\/\/.*$/, "")));
  let at = field ? find(new RegExp(`\\b${field}\\s*;`)) : -1;
  if (at < 0 && struct) at = find(new RegExp(`\\bstruct\\s+${struct}\\b`));
  if (at < 0) return { line: 0, column: 0 };
  const column = (field ? lines[at]!.search(new RegExp(`\\b${field}\\b`)) : lines[at]!.indexOf("struct")) + 1;
  return { line: at + 1, column: Math.max(column, 1) };
}

export function schemaProblem(file: string, source: string | null, error: SchemaError): Problem {
  const message = error.message.replace(/^[^:`]+\.slang: /, "");
  const where = source === null ? { line: 0, column: 0 } : locate(source, message);
  return { severity: "error", file, ...where, message };
}
