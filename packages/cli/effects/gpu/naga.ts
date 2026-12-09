// Validation of a set's WGSL with naga, as wgpu does when a device creates its module.

import { isRecord } from "../common/text";
import { ShaderCompilerError } from "../redslangc";
import { CAPABILITY_FEATURES, DOWNLEVEL_CAPABILITIES, EXTENSION_CAPABILITY } from "./features";
import { redslangc } from "./reflection";
import type { SetReflection } from "./types";

export interface NagaCheck {
  /** The naga capabilities beyond its defaults the WGSL needs, as wgpu grants them from device features. */
  capabilities: string[];
  subgroups: boolean;
  /** The device features that grant them. */
  features: string[];
}

/**
 * Of validating a set's WGSL: what it needs; naga's report of why no device takes it (`refused`); what it needs
 * that no device Skathi makes can have (`unsupported`); or why it could not be validated (`unvalidated`), such as
 * a layout redslangc does not take, with what its `enable` directives and binding arrays need.
 */
export type NagaResult =
  NagaCheck | { refused: string } | { unsupported: string } | { unvalidated: string; needs: NagaCheck };

/** How often naga may report a missing capability before the WGSL is taken as refused. */
const CAPABILITY_ROUNDS = 8;

/** The pipeline layout of a set as redslangc's `codegen` takes it. */
export function codegenLayout(reflection: SetReflection) {
  const count = reflection.groups.reduce((n, g) => Math.max(n, g.group + 1), 0);
  const bindGroupLayouts = Array.from({ length: count }, (_, i) => {
    const g = reflection.groups.find((g) => g.group === i);
    return g
      ? {
          entries: g.entries.map((e) => ({
            binding: e.binding,
            visibility: e.visibility,
            ...e.layout,
            ...(e.count !== undefined ? { count: e.count } : {}),
          })),
        }
      : null;
  });
  return { bindGroupLayouts, immediateSize: 0 };
}

/** What the WGSL asks for before naga reports anything: its `enable` directives and binding arrays. */
function declaredNeeds(wgsl: string, reflection: SetReflection): { capabilities: Set<string>; subgroups: boolean } {
  const capabilities = new Set<string>();
  let subgroups = false;
  for (const m of wgsl.matchAll(/^\s*enable\s+([^;]+);/gm)) {
    for (const name of m[1]!.split(",").map((n) => n.trim())) {
      if (name === "subgroups") subgroups = true;
      const capability = EXTENSION_CAPABILITY[name];
      if (capability) capabilities.add(capability);
    }
  }
  for (const e of reflection.groups.flatMap((g) => g.entries)) {
    // wgpu refuses a layout with an acceleration structure without the feature, used by the WGSL or not.
    if ("accelerationStructure" in e.layout) capabilities.add("RAY_QUERY");
    if (e.count === undefined) continue;
    capabilities.add(
      "storageTexture" in e.layout ? "STORAGE_TEXTURE_BINDING_ARRAY" : "TEXTURE_AND_SAMPLER_BINDING_ARRAY",
    );
  }
  return { capabilities, subgroups };
}

/** Why no device Skathi makes can have what the WGSL needs, or null. */
function unsupported(capabilities: Set<string>): string | null {
  if (capabilities.has("RAY_HIT_VERTEX_POSITION")) {
    return (
      "it reads the vertex positions of a ray hit (wgpu_ray_query_vertex_return), and Skathi builds " +
      "acceleration structures without them"
    );
  }
  const unoffered = [...capabilities].sort().find((c) => !CAPABILITY_FEATURES[c] && !DOWNLEVEL_CAPABILITIES.has(c));
  return unoffered ? `it needs naga's ${unoffered} capability, and no WebGPU feature Skathi offers grants it` : null;
}

/** naga's own reports start so; redslangc's layout and request errors do not. */
const fromNaga = (error: string) => error.startsWith("error: ");

/** The capabilities a naga error says are missing. */
const missingCapabilities = (error: string): string[] =>
  [...error.matchAll(/Capabilities(?:\(([A-Z0-9_ |]+)\)|::([A-Z0-9_]+))/g)].flatMap((m) =>
    (m[1] ?? m[2]!).split("|").map((c) => c.trim()),
  );

/**
 * Validates the set's WGSL with the least capabilities it needs: those its `enable` directives and binding arrays
 * ask for, then each one naga reports missing. A capability that no feature Skathi offers to JS grants is refused.
 */
export async function nagaCheck(compiler: string, wgsl: string, reflection: SetReflection): Promise<NagaResult> {
  const { capabilities, subgroups } = declaredNeeds(wgsl, reflection);
  const layout = codegenLayout(reflection);
  const needs = (): NagaCheck => {
    const granted = [...capabilities].sort();
    const features = new Set(granted.flatMap((c) => CAPABILITY_FEATURES[c] ?? []));
    if (subgroups) features.add("subgroups");
    return { capabilities: granted, subgroups, features: [...features].sort() };
  };
  for (let round = 0; round < CAPABILITY_ROUNDS; round++) {
    const request = { codegen: { wgsl, backends: ["spirv"], layout, capabilities: [...capabilities], subgroups } };
    let out: unknown;
    try {
      out = (await redslangc(compiler, request)).codegen;
    } catch (e) {
      if (!(e instanceof ShaderCompilerError)) throw e;
      return { unvalidated: e.message, needs: needs() };
    }
    if (!isRecord(out)) return { unvalidated: "the compiler did not validate the WGSL", needs: needs() };
    if (out.ok === true) {
      const why = unsupported(capabilities);
      return why ? { unsupported: why } : needs();
    }
    const error = String(out.error ?? "");
    if (!fromNaga(error)) return { unvalidated: error || "the compiler could not translate the WGSL", needs: needs() };
    const missing = missingCapabilities(error);
    if (!missing.length || missing.every((c) => capabilities.has(c))) return { refused: error };
    for (const c of missing) capabilities.add(c);
  }
  return { refused: "naga asked for more capabilities than a device has" };
}
