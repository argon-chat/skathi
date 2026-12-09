// What kind of `.slang` file an app has, read from its text where no compiler runs: a CSS effect, a window.gpu
// shader or a module, with the rules every app file keeps.

import { type Problem, problemAt } from "../common/problem";
import { codeOf, topLevel, withoutStrings } from "../common/text";
import type { PassKind, SlangKind } from "./types";

const EFFECT = /\[\s*SkEffect\s*\(/;
const SHADER = /\[\s*(?:SkShader|shader)\s*\(/;
const PRELUDE_IMPORT = /\bimport\s+(sk|sk\.sample)\s*;/g;
const GPU_ATTRIBUTE =
  /\[\s*(SkShader|SkWorkgroup|SkFormat|SkUnfilterable|SkNonFiltering|SkDynamic|SkVertex|SkInstance|SkNormalized)\b/g;

export const PASS_INTERFACES: Record<string, PassKind> = { IFullscreenPass: "fullscreen", IComputeKernel: "compute" };

/** The global the build declares for a pass struct's fields. */
export const PASS_BLOCK = "sk_pass";

interface DeclaredPass {
  struct: string;
  kind: PassKind;
  /** Where its `struct` keyword is. */
  index: number;
  /** Why the build cannot write stages for it, if it cannot. */
  refused?: string;
}

/** The structs (and extensions) that conform to a pass interface, once per interface. */
function declaredPasses(code: string): DeclaredPass[] {
  const out: DeclaredPass[] = [];
  const bare = withoutStrings(code);
  const re = /\b(struct|extension)\s+([A-Za-z_]\w*)\s*(<[^{};]*>)?\s*:\s*([^{};]*)\{/g;
  for (const m of bare.matchAll(re)) {
    const [keyword, struct, generic] = [m[1]!, m[2]!, m[3]];
    const depth = [...bare.slice(0, m.index)].reduce((d, c) => d + (c === "{" ? 1 : c === "}" ? -1 : 0), 0);
    const refused =
      keyword === "extension"
        ? `an extension cannot make ${struct} a pass: declare \`struct ${struct} : …\` with the pass interface itself`
        : generic
          ? `${struct} is generic, and a pass struct is not: the build needs one concrete type to bind and run`
          : depth > 0
            ? `${struct} is declared inside a namespace or another type: declare a pass struct at the top level of the file`
            : undefined;
    for (const base of topLevel(m[4]!)) {
      const kind = PASS_INTERFACES[base.replace(/^sk\.gpu\./, "")];
      if (kind) out.push({ struct, kind, index: m.index, ...(refused ? { refused } : {}) });
    }
  }
  return out;
}

export function preludeMessage(module: string): string {
  return module === "sk"
    ? "`sk` is the prelude of CSS effects and a window.gpu shader cannot import it: import sk.gpu, and sk.math, sk.color, sk.blend, sk.ease, sk.light, sk.noise, sk.sdf or sk.tone for their functions"
    : "`sk.sample` reads the inputs of a CSS effect and a window.gpu shader cannot import it";
}

/**
 * An app's `.slang` by its content: an `[SkEffect]` struct is a CSS effect, `[SkShader]` functions or a pass
 * struct a window.gpu shader, neither a module others import. The problems are the rules every app file keeps.
 */
export function classify(file: string, source: string): { kind: SlangKind; problems: Problem[] } {
  const code = codeOf(source);
  const effect = EFFECT.exec(code);
  const shader = SHADER.exec(code);
  const passes = declaredPasses(code);
  const problems: Problem[] = [];
  const at = (index: number, message: string) => problems.push(problemAt(file, source, index, message));
  const first = passes[0];
  if (effect && (shader || first)) {
    at(
      shader?.index ?? first!.index,
      shader
        ? "this file declares a CSS effect ([SkEffect]) and window.gpu entry points ([SkShader]); put each in a file of its own"
        : `this file declares a CSS effect ([SkEffect]) and a window.gpu pass (${first!.struct}); put each in a file of its own`,
    );
  }
  for (const p of passes) if (p.refused) at(p.index, p.refused);
  for (const p of passes.slice(1)) {
    at(
      p.index,
      p.index === first!.index
        ? `${p.struct} is an IFullscreenPass and an IComputeKernel; a pass struct is one of them`
        : `${p.struct} is a second pass in this file, after ${first!.struct}: a file holds one pass struct, in every #if branch too, so move it to a file of its own`,
    );
  }
  if (!effect && !/\bimport\s+sk\.gpu\s*;/.test(code)) {
    for (const m of code.matchAll(GPU_ATTRIBUTE)) {
      at(
        m.index,
        `[${m[1]}] is declared by sk.gpu, and without \`import sk.gpu;\` in this file Slang drops it silently: add the import`,
      );
    }
  }
  const kind: SlangKind = effect ? "effect" : shader || first ? "shader" : "module";
  if (kind === "shader") for (const m of code.matchAll(PRELUDE_IMPORT)) at(m.index, preludeMessage(m[1]!));
  return { kind, problems };
}

/** Where a CSS effect declares itself, or -1. */
export const effectIndex = (source: string): number => EFFECT.exec(codeOf(source))?.index ?? -1;
