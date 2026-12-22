import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve, sep } from "node:path";

/** A Windows checkout may hold CRLF; hashes and generated headers must match a Linux one. */
export const readText = (file: string): string => readFileSync(file, "utf8").replace(/\r\n/g, "\n");

export const sha256 = (data: string | Uint8Array): string => createHash("sha256").update(data).digest("hex");

export const posix = (p: string): string => p.split(sep).join("/");

/** `p` as it compares with another path to the same file: Slang writes paths its own way. */
export const samePath = (p: string): string => resolve(p).replace(/\\/g, "/").toLowerCase();

export const byText = (a: string, b: string): number => (a < b ? -1 : a > b ? 1 : 0);

export const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

export const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

export const roundUp = (to: number, n: number): number => Math.ceil(n / to) * to;

/** Splits `a, f(b, c), d` at its top-level commas. */
export function topLevel(text: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "(") depth++;
    else if (text[i] === ")") depth--;
    else if (text[i] === "," && depth === 0) {
      out.push(text.slice(start, i).trim());
      start = i + 1;
    }
  }
  out.push(text.slice(start).trim());
  return out;
}

export function position(source: string, index: number): { line: number; column: number } {
  const before = source.slice(0, Math.max(0, index));
  const line = before.split("\n").length;
  return { line, column: index - before.lastIndexOf("\n") };
}

/** `source` with its comments blanked out, every line and column where it was. */
export function codeOf(source: string): string {
  return source.replace(/"(?:[^"\\\n]|\\.)*"|\/\/[^\n]*|\/\*[\s\S]*?\*\//g, (m) =>
    m.startsWith('"') ? m : m.replace(/[^\n]/g, " "),
  );
}

/** `code` (from `codeOf`) with the text of its string literals blanked too. */
export const withoutStrings = (code: string): string =>
  code.replace(/"(?:[^"\\\n]|\\.)*"/g, (m) => `"${" ".repeat(m.length - 2)}"`);
