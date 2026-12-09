// The set's entry points, from Slang's reflection of them and naga's of the WGSL compiled for them.

import type { Compilation } from "./context";
import type { Pass } from "./lower";
import { type Declaration, reflectedText, type REntry, type RField } from "./reflection";
import type { SetEntryPoint, SetPass, Stage, Varying, WorkgroupSize } from "./types";
import { WORKGROUP_LIMITS } from "./webgpu";

const STAGES: readonly string[] = ["vertex", "fragment", "compute"] satisfies Stage[];

/** An entry point Slang compiled, where it is written: its function, or the pass struct it is written for. */
interface Entry {
  name: string;
  stage: Stage;
  declaration: Declaration | undefined;
  pass: Pass | null;
}

/** An entry point takes its uniforms from a ParameterBlock, not as uniform parameters. */
function checkUniformParameters(c: Compilation, r: REntry, e: Entry): void {
  for (const p of r.parameters ?? []) {
    if (p.binding?.kind !== "uniform") continue;
    c.problems.push(
      c.at.of(
        e.declaration?.children?.find((d) => d.name === p.name) ?? e.declaration,
        `\`${p.name}\` is a uniform parameter of \`${e.name}\`; an entry point takes its uniforms from a ParameterBlock: ` +
          "make it a field of a struct T declared as `ParameterBlock<T> name;`",
      ),
    );
  }
}

/** A compute entry point's workgroup size, or null with the problem said. */
function workgroupSize(c: Compilation, r: REntry, e: Entry): WorkgroupSize | null {
  const size = r.threadGroupSize ?? [];
  if (size.length !== 3 || !size.every((n) => Number.isInteger(n) && n >= 1)) {
    c.problems.push(
      c.at.of(
        e.declaration,
        `the compute entry point \`${e.name}\` needs [SkWorkgroup(x, y, z)], whole numbers of 1 or more (y and z default to 1)`,
      ),
    );
    return null;
  }
  const [x, y, z] = [size[0]!, size[1]!, size[2]!];
  const max = WORKGROUP_LIMITS;
  if (x > max.x || y > max.y || z > max.z || x * y * z > max.invocations) {
    c.problems.push(
      c.at.of(
        e.declaration,
        `[SkWorkgroup(${x}, ${y}, ${z})] is ${x * y * z} invocations, past WebGPU's default limits of ${max.invocations} a ` +
          `workgroup and ${max.x}, ${max.y} and ${max.z} along x, y and z, which a device need not raise: use a smaller ` +
          "workgroup and more of them",
      ),
    );
    return null;
  }
  return [x, y, z];
}

/** Where Slang's entry point is written; null with the problem said when its stage is not one of WebGPU's. */
function entryOf(c: Compilation, r: REntry): Entry | null {
  const pass = c.pass?.entries.some((e) => e.name === r.name) ? c.pass : null;
  const declaration = pass ? pass.declaration : c.at.functions().find((d) => d.name === r.name);
  if (!STAGES.includes(r.stage)) {
    c.problems.push(
      c.at.of(declaration, `\`${r.name}\` is a ${r.stage} entry point; the stage is "vertex", "fragment" or "compute"`),
    );
    return null;
  }
  return { name: r.name, stage: r.stage as Stage, declaration, pass };
}

export function readEntryPoints(c: Compilation): SetEntryPoint[] {
  const io = new Map(c.emitted["entry-points"].map((e) => [e.name, e]));
  const out: SetEntryPoint[] = [];
  for (const r of c.reflection.entryPoints ?? []) {
    const e = entryOf(c, r);
    if (!e) continue;
    checkUniformParameters(c, r, e);
    const wgsl = io.get(e.name);
    const storage = wgsl?.["workgroup-storage"] ?? null;
    const point: SetEntryPoint = {
      name: e.name,
      stage: e.stage,
      names: { wgsl: e.name },
      inputs: varyings(r.parameters ?? [], "varyingInput"),
      outputs: r.result ? varyings([r.result], "varyingOutput") : [],
      bindings: wgsl?.bindings ?? [],
      interface: {
        inputs: wgsl?.inputs ?? [],
        outputs: wgsl?.outputs ?? [],
        ...(e.stage === "compute" && storage !== null ? { workgroupStorage: storage } : {}),
      },
    };
    if (e.stage === "compute") {
      const size = workgroupSize(c, r, e);
      if (!size) continue;
      point.workgroupSize = size;
    }
    out.push(point);
  }
  return out;
}

/** What JS gets of the file's pass struct. */
export function setPass(pass: Pass, bound: boolean, entryPoints: SetEntryPoint[]): SetPass {
  const group = bound ? pass.group : null;
  const [first, second] = pass.entries;
  if (pass.kind === "fullscreen") return { kind: "fullscreen", group, vertex: first!.name, fragment: second!.name };
  const size = entryPoints.find((e) => e.name === first!.name)?.workgroupSize ?? [1, 1, 1];
  return { kind: "compute", group, entryPoint: first!.name, workgroupSize: size };
}

function varyings(fields: RField[], kind: "varyingInput" | "varyingOutput"): Varying[] {
  const out: Varying[] = [];
  const one = (f: RField, name: string, base: number) => {
    const type = reflectedText(f.type) ?? f.type?.name ?? f.type?.kind ?? "?";
    if (f.semanticName?.startsWith("SV_") && f.semanticName !== "SV_TARGET") {
      out.push({ name, builtin: f.semanticName.toLowerCase(), type });
    } else if (f.binding?.kind === kind || f.semanticName === "SV_TARGET") {
      out.push({ name, location: base + (f.binding?.index ?? 0), type });
    }
  };
  for (const f of fields) {
    if (f.type?.kind === "struct") {
      const base = f.binding?.kind === kind ? (f.binding.index ?? 0) : 0;
      const prefix = f.name ? `${f.name}.` : "";
      for (const inner of f.type.fields ?? []) one(inner, `${prefix}${inner.name}`, base);
    } else one(f, f.name ?? "", 0);
  }
  return out;
}
