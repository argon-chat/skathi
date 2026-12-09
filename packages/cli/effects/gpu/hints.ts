// `[SkDefault]`, `[SkRange]` and `[SkColor]` on a field of data: what a JS editor of the struct shows for it.

import { parseDefault } from "../css/schema";
import { attr } from "../redslangc";
import type { RField } from "./reflection";
import type { FieldHint } from "./types";

export const HINTS = ["SkDefault", "SkRange", "SkColor"];

/** The numbers each scalar type holds, and how a message says so. */
const HINT_RANGE: Record<string, { low: number; high: number; integer: boolean; what: string }> = {
  float32: {
    low: -3.4028234663852886e38,
    high: 3.4028234663852886e38,
    integer: false,
    what: "finite numbers a float holds",
  },
  float16: { low: -65504, high: 65504, integer: false, what: "finite numbers a half holds, within ±65504" },
  int32: { low: -(2 ** 31), high: 2 ** 31 - 1, integer: true, what: "whole numbers an int holds" },
  uint32: { low: 0, high: 2 ** 32 - 1, integer: true, what: "whole numbers a uint holds, 0 or more" },
};

/** The hint attributes on a field, to say they go on data when the field is a resource. */
export const hintsOn = (f: RField): string[] => HINTS.filter((h) => attr(f.userAttribs, h));

/** What the hint attributes on `f`, a field of `struct`, say of it; null without any. */
export function fieldHint(struct: string, f: RField, refuse: (message: string) => void): FieldHint | null {
  const named = hintsOn(f);
  if (!named.length) return null;
  const where = `${struct}.${f.name}`;
  const t = f.type;
  const scalar = t?.kind === "scalar" ? t.scalarType : t?.kind === "vector" ? t.elementType?.scalarType : undefined;
  const components = t?.kind === "scalar" ? 1 : t?.kind === "vector" ? (t.elementCount ?? 0) : 0;
  const holds = scalar ? HINT_RANGE[scalar] : undefined;
  if (!holds || !components) {
    refuse(`${where}: [${named.join("], [")}] ${named.length > 1 ? "go" : "goes"} on a number or a vector of numbers`);
    return null;
  }
  const hint: FieldHint = {};
  if (attr(f.userAttribs, "SkColor")) {
    if (scalar !== "float32" || components < 3) {
      refuse(`${where}: [SkColor] goes on a float3 or float4, straight-alpha RGB(A) in 0..1`);
      return null;
    }
    hint.color = true;
  }
  const fits = (v: number) =>
    Number.isFinite(v) && v >= holds.low && v <= holds.high && (!holds.integer || Number.isInteger(v));
  const range = attr(f.userAttribs, "SkRange");
  if (range) {
    const [lo, hi] = [Number(range.arguments[0]), Number(range.arguments[1])];
    if (!fits(lo) || !fits(hi)) {
      refuse(`${where}: [SkRange(${range.arguments.join(", ")})] takes ${holds.what}`);
      return null;
    }
    if (!(lo < hi)) {
      refuse(`${where}: [SkRange(${lo}, ${hi})] needs its low end below its high end`);
      return null;
    }
    hint.range = [lo, hi];
  }
  const given = attr(f.userAttribs, "SkDefault");
  if (given) {
    const text = String(given.arguments[0] ?? "").trim();
    if (text.startsWith("#")) {
      if (!hint.color) {
        refuse(`${where}: [SkDefault("${text}")] is a colour, and only an [SkColor] field takes one: give numbers`);
        return null;
      }
      if (components === 3 && (text.length === 5 || text.length === 9)) {
        refuse(`${where}: [SkDefault("${text}")] has an alpha, and a float3 colour holds none: write #rgb or #rrggbb`);
        return null;
      }
    }
    let values: number[];
    try {
      values = parseDefault(text, components, where).slice(0, components);
    } catch (e) {
      refuse(e instanceof Error ? e.message : String(e));
      return null;
    }
    if (!values.every(fits)) {
      refuse(`${where}: [SkDefault("${text}")] takes ${holds.what}`);
      return null;
    }
    const bounds = hint.range;
    if (bounds && values.some((v) => v < bounds[0] || v > bounds[1])) {
      refuse(`${where}: [SkDefault("${String(given.arguments[0])}")] is outside its [SkRange]`);
      return null;
    }
    hint.default = values;
  }
  return hint;
}

/** The hints of every field of a struct that has any, or undefined. */
export function structHints(
  struct: string,
  fields: readonly RField[],
  refuse: (field: string, message: string) => void,
): Record<string, FieldHint> | undefined {
  const hints: Record<string, FieldHint> = {};
  for (const f of fields) {
    const hint = fieldHint(struct, f, (message) => refuse(f.name, message));
    if (hint) hints[f.name] = hint;
  }
  return Object.keys(hints).length ? hints : undefined;
}
