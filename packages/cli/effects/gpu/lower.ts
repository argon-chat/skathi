// A pass struct's block and stages around the file as written, from what Slang read of the file without them.

import { attr } from "../redslangc";
import type { Problem } from "../common/problem";
import type { Locator } from "./locate";
import type { Declaration } from "./reflection";
import { PASS_BLOCK, PASS_INTERFACES } from "./scan";
import type { PassKind, Stage, WorkgroupSize } from "./types";

export interface Pass {
  struct: string;
  kind: PassKind;
  declaration: Declaration;
  /** Its bind group's name in JS. */
  group: string;
  entries: Array<{ name: string; stage: Stage }>;
  /** A kernel's `[SkWorkgroup]`. */
  workgroup: WorkgroupSize | null;
}

/** The pass's stages start on `line` of the source Slang compiles; what is wrong there is said at the struct. */
export interface Wrapper {
  line: number;
  struct: Declaration;
}

/** `HDRTone` → `hdrTone`. */
const lowerCamel = (name: string): string => {
  const head = /^[A-Z]+(?=[A-Z][a-z]|[^A-Za-z]|$)|^[A-Z]/.exec(name)?.[0] ?? "";
  return head.toLowerCase() + name.slice(head.length);
};

/** The global names the build declares or imports for a pass, which the shader must leave to it. */
const injectedNames = (pass: Pass): string[] =>
  pass.kind === "fullscreen" ? [PASS_BLOCK, "FullscreenVarying", "fullscreenVertex"] : [PASS_BLOCK];

/** The file's pass struct, if it declares one, with the problems that keep the build from writing its stages. */
export function readPass(at: Locator): { pass: Pass | null; problems: Problem[] } {
  const problems: Problem[] = [];
  const declared = at.main.flatMap((d) =>
    d.kind === "struct" ? (d.conforms ?? []).map((i) => ({ d, kind: PASS_INTERFACES[i]! })) : [],
  );
  const first = declared[0];
  if (!first) return { pass: null, problems };
  const { d, kind } = first;
  const size = attr(d.userAttribs, "SkWorkgroup")?.arguments;
  let workgroup: WorkgroupSize | null = null;
  if (size && kind === "fullscreen") {
    problems.push(at.of(d, `[SkWorkgroup] is for compute, and ${d.name} is an IFullscreenPass`));
  } else if (size) {
    if (size.length === 3 && size.every((n) => typeof n === "number" && Number.isInteger(n) && n >= 1)) {
      workgroup = size as WorkgroupSize;
    } else {
      problems.push(
        at.of(
          d,
          `[SkWorkgroup] on ${d.name} takes whole numbers of 1 or more known when the shader compiles, written as ` +
            "literals or static const ints",
        ),
      );
    }
  } else if (kind === "compute") {
    problems.push(
      at.of(
        d,
        `${d.name} is an IComputeKernel and needs [SkWorkgroup(x, y, z)] on the struct: whole numbers of 1 or more (y and z default to 1)`,
      ),
    );
  }
  const group = lowerCamel(d.name);
  const entries: Pass["entries"] =
    kind === "fullscreen"
      ? [
          { name: `${group}Vertex`, stage: "vertex" },
          { name: `${group}Fragment`, stage: "fragment" },
        ]
      : [{ name: `${group}Kernel`, stage: "compute" }];
  const pass: Pass = { struct: d.name, kind, declaration: d, group, entries, workgroup };
  const taken = entries.find((e) => at.declaration(e.name));
  if (taken) {
    problems.push(
      at.declaredAt(
        taken.name,
        `the build names the entry points of ${d.name} ${entries.map((e) => e.name).join(" and ")}, ` +
          `and this shader has a \`${taken.name}\` already: rename it`,
      ),
    );
  }
  for (const name of injectedNames(pass)) {
    if (!at.declaration(name)) continue;
    problems.push(
      at.declaredAt(
        name,
        `the build declares \`${name}\` for the pass ${d.name}, and this shader declares one too: rename yours`,
      ),
    );
  }
  return { pass, problems };
}

/** The stages the build writes for a pass, appended to the file after its last line. */
function passStages(pass: Pass): string {
  if (pass.kind === "fullscreen") {
    const [vertex, fragment] = pass.entries;
    return (
      "\nimport sk.gpu.fullscreen;\n" +
      `[shader("vertex")]\nFullscreenVarying ${vertex!.name}(uint sk_vertex : SV_VertexID)\n{\n` +
      "    return fullscreenVertex(sk_vertex);\n}\n" +
      `[shader("fragment")]\nfloat4 ${fragment!.name}(FullscreenVarying sk_v) : SV_Target\n{\n` +
      `    PassInput sk_in;\n    sk_in.uv = sk_v.uv;\n    sk_in.px = sk_v.position.xy;\n    return ${PASS_BLOCK}.shade(sk_in);\n}\n`
    );
  }
  return (
    `\n[shader("compute")]\n[numthreads(${(pass.workgroup ?? [1, 1, 1]).join(", ")})]\n` +
    `void ${pass.entries[0]!.name}(uint3 sk_id : SV_DispatchThreadID)\n{\n    ${PASS_BLOCK}.run(sk_id);\n}\n`
  );
}

/**
 * The file with the pass's block before it, so the block is bind group 0 and no `#if` or macro of the file takes
 * it in, and its stages after the last line; `#line 1` gives the file its own line numbers back.
 */
export function withPass(source: string, pass: Pass): { text: string; wrapper: Wrapper } {
  const wrapper = { line: source.split("\n").length + 1, struct: pass.declaration };
  const text = `ParameterBlock<${pass.struct}> ${PASS_BLOCK};\n#line 1\n${source}${passStages(pass)}`;
  return { text, wrapper };
}
