import { relative } from "node:path";
import { position } from "./text";

/** One compiler message, at the author's line numbers. */
export interface Problem {
  severity: "error" | "warning" | "note";
  /** The source's path; `sk.slang` for the prelude, `<engine wrapper>` for the generated tail. */
  file: string;
  line: number;
  column: number;
  message: string;
}

export class EffectsError extends Error {
  constructor(readonly problems: Problem[]) {
    super(formatProblems(problems.filter((p) => p.severity === "error")));
  }
}

export function formatProblems(problems: Problem[], cwd: string = process.cwd()): string {
  return problems
    .map((p) => {
      const file = p.file.startsWith("<") || p.file === "sk.slang" ? p.file : relative(cwd, p.file) || p.file;
      const at = p.line ? `:${p.line}${p.column ? `:${p.column}` : ""}` : "";
      return `${file.replace(/\\/g, "/")}${at}: ${p.severity}: ${p.message}`;
    })
    .join("\n");
}

export function fail(problems: Problem[]): never {
  throw new EffectsError(problems);
}

/** An error at `index` of `source`; a negative index is the whole file. */
export const problemAt = (file: string, source: string, index: number, message: string): Problem => ({
  severity: "error",
  file,
  ...(index < 0 ? { line: 0, column: 0 } : position(source, index)),
  message,
});
