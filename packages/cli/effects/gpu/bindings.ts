// The bind groups of a set: one per ParameterBlock, a layout entry per resource field and one for its plain data,
// checked against the WGSL Slang emitted and WebGPU's default limits.

import type { Problem } from "../common/problem";
import { attr, type Attribute } from "../redslangc";
import type { Compilation } from "./context";
import { hintsOn } from "./hints";
import { readWriteMessage } from "./locate";
import { elementOf, type RField, type RType, type WGlobal } from "./reflection";
import { PASS_BLOCK } from "./scan";
import type { StructTable } from "./structs";
import type { BindingLayout, SetEntry, SetGroup } from "./types";
import { READ_WRITE_FORMATS, STAGE_BITS, STAGE_LIMITS, STORAGE_FORMATS, VIEW_DIMENSION, visibilityOf } from "./webgpu";

/** The attributes that shape a binding's layout, and what each is for. */
const LAYOUT_ATTRIBUTES: Record<string, string> = {
  SkDynamic: "buffers",
  SkUnfilterable: "float textures that are not depth textures",
  SkNonFiltering: "samplers (SamplerState)",
};

/** A binding, the WGSL global the shader uses it through, if any, and a problem at its declaration. */
export interface Bound {
  path: string;
  entry: SetEntry;
  used: WGlobal | undefined;
  attrs: Attribute[] | undefined;
  problem: (message: string) => Problem;
}

export interface Groups {
  groups: SetGroup[];
  bound: Bound[];
  /** The pass struct has fields, so its block binds. */
  passBound: boolean;
}

/** What a binding's layout is made from. */
interface BindingDecl {
  /** Null for a block's own plain data. */
  field: RField | null;
  attrs: Attribute[] | undefined;
  path: string;
  /** The type the field is declared with, through aliases. */
  typeName: string | null;
  /** The binding in the shader's own WGSL. */
  used: WGlobal | undefined;
  /** The binding in the layout probe's WGSL, which declares every buffer and storage texture with its full type. */
  declared: WGlobal | undefined;
}

const globalAt = (globals: WGlobal[], group: number, binding: number): WGlobal | undefined =>
  globals.find((g) => g.group === group && g.binding === binding);

/** A binding's layout from its declaration, checked against the WGSL; null with the problem refused. */
function bindingLayout(c: Compilation, d: BindingDecl, refuse: (message: string) => null): BindingLayout | null {
  const { field, attrs, path, typeName, used, declared } = d;
  const only = (...allowed: string[]) => {
    const wrong = (attrs ?? []).find((a) => LAYOUT_ATTRIBUTES[a.name] && !allowed.includes(a.name));
    return wrong ? refuse(`${path}: [${wrong.name}] is for ${LAYOUT_ATTRIBUTES[wrong.name]}`) : undefined;
  };
  const t = field?.type;
  if (
    !field ||
    t?.kind === "constantBuffer" ||
    t?.baseShape === "structuredBuffer" ||
    t?.baseShape === "byteAddressBuffer"
  ) {
    if (only("SkDynamic") === null) return null;
    if (!declared) return refuse(`${path}: this buffer holds no data, so it has no size; give its type a field`);
    const type =
      !field || t?.kind === "constantBuffer" ? "uniform" : t?.access === "readWrite" ? "storage" : "read-only-storage";
    const hasDynamicOffset = attr(attrs, "SkDynamic") !== undefined;
    return { buffer: { type, hasDynamicOffset, minBindingSize: declared.size ?? 0 } };
  }
  if (t?.kind === "samplerState") {
    if (only("SkNonFiltering") === null) return null;
    const nonFiltering = attr(attrs, "SkNonFiltering") !== undefined;
    const comparison =
      typeName === "SamplerComparisonState" ||
      (used?.type.kind === "opaque" && used.type.name === "sampler_comparison");
    if (comparison && nonFiltering) {
      return refuse(`${path}: [SkNonFiltering] is for a SamplerState, and this is a SamplerComparisonState`);
    }
    return { sampler: { type: comparison ? "comparison" : nonFiltering ? "non-filtering" : "filtering" } };
  }
  if (used?.type.kind === "opaque" && used.type.name === "texture_external") {
    return only() === null ? null : { externalTexture: {} };
  }
  if (t?.kind === "resource" && t.baseShape === "accelerationStructure") {
    return only() === null ? null : { accelerationStructure: {} };
  }
  const shape = t?.kind === "resource" ? VIEW_DIMENSION[t.baseShape ?? ""] : undefined;
  if (!t || !shape) return refuse(`${path}: this binding has no WebGPU layout`);
  const viewDimension = t.array ? `${shape}-array` : shape;
  const emitted = used?.type.kind === "opaque" ? used.type : null;

  if (t.access === "write" || t.access === "readWrite") {
    if (only() === null) return null;
    const probed = declared?.type.kind === "opaque" ? declared.type : null;
    const format = probed?.params[0] ?? emitted?.params[0] ?? null;
    if (!format) return refuse(`${path}: Slang declared no texel format for this storage texture`);
    if (!STORAGE_FORMATS.has(format)) {
      return refuse(`${path}: ${format} is not a storage texture format of WebGPU; name one with [SkFormat]`);
    }
    const access = t.access === "write" ? "write-only" : "read-write";
    if (access === "read-write" && !READ_WRITE_FORMATS.has(format)) {
      const writeOnly = t.baseShape === "texture3D" ? "WTexture3D" : "WTexture2D";
      return refuse(`${path}: ${readWriteMessage(format, writeOnly)}`);
    }
    return { storageTexture: { access, format, viewDimension } };
  }

  if (only("SkUnfilterable") === null) return null;
  const unfilterable = attr(attrs, "SkUnfilterable") !== undefined;
  const multisampled = !!t.multisample;
  const result = t.resultType;
  const scalar = result?.kind === "vector" ? result.elementType?.scalarType : result?.scalarType;
  const integer = scalar === "uint32" ? "uint" : scalar === "int32" ? "sint" : null;
  // Slang types a texture as depth in WGSL only when it is declared as a DepthTexture type.
  const depth = t.shadow === true || (emitted?.name.startsWith("texture_depth") ?? false);
  if (integer || depth) {
    if (unfilterable) {
      const what = depth ? "a depth texture, which binds as depth" : `a texture of ${scalar}`;
      return refuse(`${path}: [SkUnfilterable] is for float textures, and this is ${what}; drop it`);
    }
    return { texture: { sampleType: integer ?? "depth", viewDimension, multisampled } };
  }
  if (used && c.emitted.samples.some((u) => u.compare && u.texture === used.name)) {
    return refuse(
      `${path} is sampled with a comparison sampler, which takes a depth texture: declare it as DepthTexture2D ` +
        "(or another DepthTexture type)",
    );
  }
  const sampleType = unfilterable || multisampled ? "unfilterable-float" : "float";
  return { texture: { sampleType, viewDimension, multisampled } };
}

/** A field a bind group cannot hold, or a binding array without a size; null when it can be bound. */
function unbindable(f: RField, ownName: string): string | null {
  const element = f.type?.kind === "array" ? f.type.elementType : undefined;
  const arrayable =
    element?.kind === "samplerState" ||
    (element?.kind === "resource" && VIEW_DIMENSION[element.baseShape ?? ""] !== undefined && !element.multisample);
  if (f.binding?.kind !== "descriptorTableSlot" || (element && !arrayable) || f.type?.kind === "struct") {
    return (
      `${ownName}.${f.name}: a bind group holds buffers, textures, samplers and acceleration structures ` +
      "directly, and arrays of textures or samplers; arrays of buffers and structs of resources are not supported"
    );
  }
  if (element && !f.type?.elementCount) {
    return (
      `${ownName}.${f.name}: give the array a size, such as \`${f.name}[8]\`: a bind group layout counts the ` +
      "elements of a binding array"
    );
  }
  return null;
}

/** wgpu refuses a bind group with a binding array and a uniform buffer or one with a dynamic offset. */
function checkBindingArray(c: Compilation, block: string | undefined, ownName: string, entries: SetEntry[]): void {
  const array = entries.find((e) => e.count !== undefined);
  const refused = entries.find(
    (e) => "buffer" in e.layout && (e.layout.buffer.type === "uniform" || e.layout.buffer.hasDynamicOffset),
  );
  if (!array || !refused || !("buffer" in refused.layout)) return;
  const other =
    refused.name === ownName
      ? `the plain-data fields of ${ownName}, which bind as one uniform buffer`
      : `${ownName}.${refused.name}, a ${refused.layout.buffer.type === "uniform" ? "uniform buffer" : "buffer with a dynamic offset"}`;
  c.problems.push(
    c.at.fieldAt(
      block,
      array.name,
      `${ownName}.${array.name} is a binding array, and wgpu refuses a bind group that also holds ${other}: ` +
        `move ${refused.name === ownName ? "that data" : refused.name} into a ParameterBlock of its own`,
    ),
  );
}

/** The bind groups, one per ParameterBlock with something to bind. */
export function readGroups(c: Compilation, structs: StructTable): Groups {
  const { pass } = c;
  const groups: SetGroup[] = [];
  const bound: Bound[] = [];
  const expected = new Set<string>();
  let passBound = false;
  for (const p of c.reflection.parameters ?? []) {
    if (p.type?.kind !== "parameterBlock") {
      c.problems.push(
        c.at.declaredAt(
          p.name,
          `\`${p.name}\` is declared at global scope: the resources and uniforms of a window.gpu shader are fields of a ` +
            "struct T declared as `ParameterBlock<T> name;`, one per bind group",
        ),
      );
      continue;
    }
    // A block of a struct with no fields binds nothing and takes no group.
    if (!p.binding) continue;
    const isPass = p.name === PASS_BLOCK && pass !== null;
    if (p.name === PASS_BLOCK) passBound = true;
    const group = p.binding.index ?? 0;
    const element = p.type.elementType;
    const block = element?.name;
    const ownName = isPass ? pass.group : p.name;
    const blockAt = (message: string) =>
      isPass ? c.at.of(pass.declaration, message) : c.at.declaredAt(p.name, message);
    const entries: SetEntry[] = [];
    const container = [p.type.containerVarLayout?.binding, ...(p.type.containerVarLayout?.bindings ?? [])].find(
      (b) => b?.kind === "descriptorTableSlot",
    );
    const data = (element?.fields ?? []).filter((f) => f.binding?.kind === "uniform");
    const dynamicData = data.filter((f) => attr(f.userAttribs, "SkDynamic"));
    if (dynamicData.length && dynamicData.length < data.length) {
      const plain = data.filter((f) => !attr(f.userAttribs, "SkDynamic")).map((f) => f.name);
      c.problems.push(
        c.at.fieldAt(
          block,
          dynamicData[0]!.name,
          `${block}.${dynamicData[0]!.name}: the plain-data fields of ${ownName} share one uniform buffer, so [SkDynamic] on one ` +
            `makes all of it dynamic, and ${plain.join(", ")} ${plain.length > 1 ? "are" : "is"} not marked: mark every ` +
            "plain-data field [SkDynamic], or move the dynamic data into a field `[SkDynamic] ConstantBuffer<T> name;`",
        ),
      );
    }
    const add = (
      name: string,
      binding: number,
      field: RField | null,
      attrs: Attribute[] | undefined,
      held: RType | undefined,
      count?: number,
    ) => {
      expected.add(`${group}:${binding}`);
      const global = globalAt(c.emitted.globals, group, binding);
      const used = global && count !== undefined ? { ...global, type: elementOf(global.type) } : global;
      const probed = globalAt(c.declared.globals, group, binding);
      const buffer = probed && count !== undefined ? { ...probed, type: elementOf(probed.type) } : probed;
      const path = `${ownName}.${name}`;
      const problem = (message: string) => (field ? c.at.fieldAt(block, field.name, message) : blockAt(message));
      const refuse = (message: string) => {
        c.problems.push(problem(message));
        return null;
      };
      const typeName = field ? c.at.fieldType(block, field.name) : null;
      const layout = bindingLayout(c, { field, attrs, path, typeName, used, declared: buffer }, refuse);
      if (!layout) return;
      const entry: SetEntry = {
        name,
        binding,
        visibility: visibilityOf(layout),
        layout,
        ...(count !== undefined ? { count } : {}),
      };
      if (buffer && "buffer" in layout) {
        const inner = buffer.type.kind === "array" ? buffer.type.element : buffer.type;
        if (held?.kind === "struct" && inner.kind === "struct") {
          structs.register(held, inner.name, buffer.space === "uniform" ? "uniform" : "storage");
          entry.struct = held.name ?? inner.name;
        }
      }
      entries.push(entry);
      bound.push({ path, entry, used, attrs, problem });
    };
    if (container && data.length) {
      add(ownName, container.index ?? 0, null, dynamicData.length ? dynamicData[0]!.userAttribs : undefined, element);
    }
    for (const f of element?.fields ?? []) {
      if (f.binding?.kind === "uniform") continue;
      const refused = unbindable(f, ownName);
      if (refused) {
        c.problems.push(c.at.fieldAt(block, f.name, refused));
        continue;
      }
      const hinted = hintsOn(f);
      if (hinted.length) {
        c.problems.push(
          c.at.fieldAt(
            block,
            f.name,
            `${ownName}.${f.name}: [${hinted.join("], [")}] ${hinted.length > 1 ? "go" : "goes"} on a field of data, and ` +
              `${f.name} is a resource`,
          ),
        );
      }
      const held = f.type?.kind === "constantBuffer" ? f.type.elementType : f.type?.resultType;
      const arrayOf = f.type?.kind === "array" ? f.type.elementType : undefined;
      if (arrayOf)
        add(f.name, f.binding?.index ?? 0, { ...f, type: arrayOf }, f.userAttribs, held, f.type?.elementCount);
      else add(f.name, f.binding?.index ?? 0, f, f.userAttribs, held);
    }
    for (const name of new Set(entries.map((e) => e.name))) {
      if (entries.filter((e) => e.name === name).length > 1) {
        c.problems.push(
          blockAt(
            `${ownName}: \`${name}\` names a field and the block's own uniform data, which binds as \`${ownName}\`; rename the field`,
          ),
        );
      }
    }
    checkBindingArray(c, block, ownName, entries);
    groups.push({ name: ownName, group, entries: entries.sort((a, b) => a.binding - b.binding) });
  }
  if (pass && groups.filter((g) => g.name === pass.group).length > 1) {
    c.problems.push(
      c.at.of(
        pass.declaration,
        `the bind group of ${pass.struct} is named \`${pass.group}\`, and so is a ParameterBlock of this shader: rename one`,
      ),
    );
  }
  for (const g of c.problems.length ? [] : c.emitted.globals.filter((g) => g.group !== null)) {
    if (!expected.has(`${g.group}:${g.binding}`)) {
      c.problems.push(
        c.at.file(
          `the WGSL binds ${g.name} at @group(${g.group}) @binding(${g.binding}), which no ParameterBlock field explains`,
        ),
      );
    }
  }
  return { groups, bound, passBound };
}

/** WebGPU refuses an `[SkUnfilterable]` texture sampled with a filtering sampler. */
export function checkFiltering(c: Compilation, bound: Bound[]): void {
  const byWgsl = new Map(bound.flatMap((b) => (b.used ? [[b.used.name, b] as const] : [])));
  const paired = new Set<string>();
  for (const { texture, sampler, function: call, compare } of c.emitted.samples) {
    if (compare || !sampler || !/^texture(?:Sample|Gather)/.test(call)) continue;
    const t = byWgsl.get(texture);
    const by = byWgsl.get(sampler);
    if (!t || !by || !attr(t.attrs, "SkUnfilterable") || paired.has(`${texture} ${sampler}`)) continue;
    if (!("sampler" in by.entry.layout) || by.entry.layout.sampler.type !== "filtering") continue;
    paired.add(`${texture} ${sampler}`);
    c.problems.push(
      t.problem(
        `${t.path} is [SkUnfilterable], and \`${call}\` uses it with ${by.path}, a filtering sampler, which WebGPU ` +
          `refuses: mark ${by.path} [SkNonFiltering], or drop [SkUnfilterable] if the texture's format can be filtered`,
      ),
    );
  }
}

/** A device with default limits refuses a layout past them; the first binding over each limit is said, once. */
export function checkStageLimits(c: Compilation, bound: Bound[]): void {
  for (const { what, limit, max, count } of STAGE_LIMITS) {
    for (const [bit, stage] of STAGE_BITS) {
      // Binding arrays count against the native limits of their features instead.
      const seen = bound.filter((b) => b.entry.visibility & bit && b.entry.count === undefined);
      const total = seen.reduce((n, b) => n + count(b.entry.layout), 0);
      if (total <= max) continue;
      let n = 0;
      const over = seen.find((b) => (n += count(b.entry.layout)) > max)!;
      c.problems.push(
        over.problem(
          `${over.path} brings this shader's bind groups to ${total} ${what} in the ${stage} stage, over WebGPU's ` +
            `default ${limit} of ${max}, so a device with default limits refuses the layout (every binding ` +
            "counts in each stage, used there or not; only writable storage is left out of the vertex stage): " +
            "split the bindings across shaders, or combine them (array textures, fewer and larger buffers)",
        ),
      );
      break;
    }
  }
}
