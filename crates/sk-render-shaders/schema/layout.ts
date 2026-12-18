import type { RunResult } from "../../../packages/cli/effects/gpu/reflection";
import type { Attribute } from "../../../packages/cli/effects/redslangc";

export interface Field {
  name: string;
  type: string;
  count: number;
  offset: number;
  size: number;
}

export interface RecordLayout {
  name: string;
  fields: Field[];
  stride: number;
}

interface Binding {
  kind?: string;
  offset?: number;
  size?: number;
  elementStride?: number;
  index?: number;
  space?: number;
}

interface SlangType {
  kind?: string;
  name?: string;
  fields?: Parameter[];
  scalarType?: string;
  elementType?: SlangType;
  elementCount?: number;
  uniformStride?: number;
  baseShape?: string;
  resultType?: SlangType;
  sizes?: { kind?: string; value?: number; alignment?: number }[];
}

interface Parameter {
  name: string;
  userAttribs?: Attribute[];
  binding?: Binding;
  bindings?: Binding[];
  type?: SlangType;
}

export type Target = "hlsl" | "metal" | "wgsl";

export function parameters(json: Record<string, unknown>, target: Target): Parameter[] {
  const targets = json.reflections as Partial<Record<Target, { parameters?: Parameter[] }>> | undefined;
  const params = targets?.[target]?.parameters;
  if (!Array.isArray(params))
    throw new Error(`Missing ${target} reflection. Use a redslangc build with per-target reflection.`);
  return params;
}

function fieldType(type: SlangType, path: string): string {
  if (type.kind === "struct" && type.name) return type.name;
  if (type.kind === "scalar") {
    switch (type.scalarType) {
      case "float32":
        return "f32";
      case "uint32":
        return "u32";
      case "int32":
        return "i32";
    }
  }
  if (type.kind === "vector" && type.elementType && type.elementCount) {
    return `vec${type.elementCount}${fieldType(type.elementType, path).charAt(0)}`;
  }
  throw new Error(`${path}: unsupported field type ${type.kind}`);
}

function sizeOf(type: SlangType, path: string) {
  const layout = type.sizes?.find((s) => s.kind === "uniform");
  if (!layout?.value || layout.value % 4) throw new Error(`${path}: expected a whole number of 32-bit words`);
  return { size: layout.value, alignment: layout.alignment };
}

export function recordLayout(type: SlangType, name: string, packed: boolean): RecordLayout {
  if (type.kind !== "struct" || !type.fields?.length) throw new Error(`${name}: expected a reflected struct`);
  const { size: stride, alignment } = sizeOf(type, name);
  if (packed && alignment !== 4) throw new Error(`${name}: expected alignment 4, got ${alignment}`);
  const fields = type.fields.map((field): Field => {
    const path = `${name}.${field.name}`;
    const { type, binding } = field;
    if (!type || binding?.kind !== "uniform" || binding.offset === undefined || !binding.size) {
      throw new Error(`${path}: missing offset or size`);
    }
    const { offset, size } = binding;
    if (offset % 4 || offset < 0 || offset + size > stride || size !== sizeOf(type, path).size) {
      throw new Error(`${path}: invalid offset ${offset} or size ${size} in ${stride} bytes`);
    }
    const array = type.kind === "array";
    const member = array ? type.elementType : type;
    const count = array ? type.elementCount : 1;
    if (!member || !count) throw new Error(`${path}: expected a fixed length array`);
    if (array) {
      const unit = sizeOf(member, path).size;
      if (binding.elementStride !== unit || type.uniformStride !== unit || size !== unit * count) {
        throw new Error(`${path}: expected ${count} packed elements of stride ${unit}`);
      }
    }
    return { name: field.name, type: fieldType(member, path), count, offset, size };
  });
  return { name, fields, stride };
}

export function compareRecord(expected: RecordLayout, actual: RecordLayout, target: Target): void {
  const name = `${target} ${expected.name}`;
  if (actual.stride !== expected.stride)
    throw new Error(`${name}: stride ${actual.stride}, expected ${expected.stride}`);
  if (actual.fields.length !== expected.fields.length) throw new Error(`${name}: wrong number of fields`);
  for (const [i, field] of expected.fields.entries()) {
    const other = actual.fields[i]!;
    if (
      field.name !== other.name ||
      field.type !== other.type ||
      field.count !== other.count ||
      field.offset !== other.offset ||
      field.size !== other.size
    ) {
      throw new Error(`${name}.${field.name}: expected ${JSON.stringify(field)}, got ${JSON.stringify(other)}`);
    }
  }
}

export function structuredRecords(json: Record<string, unknown>, target: Target): RecordLayout[] {
  const layouts = new Map<string, RecordLayout>();
  function visit(type: SlangType): void {
    if (type.kind !== "struct") return;
    if (!type.name) throw new Error(`${target}: unnamed record in StructuredBuffer`);
    const record = recordLayout(type, type.name, true);
    const previous = layouts.get(record.name);
    if (previous) compareRecord(previous, record, target);
    layouts.set(record.name, record);
    for (const { type: field } of type.fields ?? []) {
      const member = field?.kind === "array" ? field.elementType : field;
      if (member) visit(member);
    }
  }
  for (const p of parameters(json, target)) {
    if (p.type?.baseShape !== "structuredBuffer") continue;
    if (!p.type.resultType) throw new Error(`${target} ${p.name}: missing StructuredBuffer element type`);
    visit(p.type.resultType);
  }
  return [...layouts.values()];
}

// Slang reports std140 tail padding even with ScalarDataLayout. Naga reads the emitted uniform.
export function wgslUniforms(json: Record<string, unknown>, group: number, binding: number): RecordLayout[] {
  const reflection = json["wgsl-reflection"] as RunResult["wgslReflection"];
  if (!reflection?.ok) throw new Error(`WGSL reflection failed: ${reflection?.error ?? "request wgsl-reflection"}`);
  const uniform = reflection.globals.find((g) => g.group === group && g.binding === binding && g.space === "uniform");
  if (uniform?.type.kind !== "struct") throw new Error(`Missing WGSL uniform at group ${group} binding ${binding}`);
  const { structs } = reflection;
  const records = new Map<string, RecordLayout>();
  function visit(key: string): RecordLayout {
    const known = records.get(key);
    if (known) return known;
    const layout = structs[key];
    if (!layout) throw new Error(`Missing WGSL ${key} struct layout`);
    const name = key.replace(/(?:_std140)?_\d+$/, "");
    const fields = layout.members.map(({ name: member, type, offset }): Field => {
      const field = { name: member.replace(/_\d+$/, ""), count: 1, offset };
      if (type.kind === "struct") {
        const nested = visit(type.name);
        return { ...field, type: nested.name, size: nested.stride };
      }
      if ((type.kind !== "scalar" && type.kind !== "vector") || !["f32", "u32", "i32"].includes(type.scalar)) {
        throw new Error(`Unsupported WGSL uniform field ${name}.${member}`);
      }
      const length = type.kind === "vector" ? type.length : 1;
      return {
        ...field,
        type: length === 1 ? type.scalar : `vec${length}${type.scalar.charAt(0)}`,
        size: length * 4,
      };
    });
    const record = { name, fields, stride: layout.size };
    records.set(key, record);
    return record;
  }
  const main = visit(uniform.type.name);
  if (main.stride !== uniform.size) throw new Error(`Invalid WGSL ${main.name} uniform size`);
  return [...records.values()];
}
