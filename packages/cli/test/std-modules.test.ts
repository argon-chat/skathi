import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { STD_MODULES, WORKER_STD_MODULES } from "../runtime-path";

const STDLIB = join(import.meta.dir, "..", "..", "..", "crates", "sk-app", "src", "stdlib", "modules.rs");

function rustList(source: string, name: string): string[] {
  const body = new RegExp(`const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`).exec(source)?.[1];
  if (body === undefined) throw new Error(`no ${name} in ${STDLIB}`);
  return [...body.matchAll(/"([^"]+)"/g)].map((m) => m[1]!);
}

test("the builders know the same skathi: modules, and the same worker modules, as the host", () => {
  const source = readFileSync(STDLIB, "utf8");
  expect([...STD_MODULES].sort()).toEqual(rustList(source, "MODULES").sort());
  expect([...WORKER_STD_MODULES].sort()).toEqual(rustList(source, "WORKER_MODULES").sort());
});
