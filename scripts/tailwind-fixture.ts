import { createRequire } from "node:module";
import { join } from "node:path";
import { mkdirSync, writeFileSync } from "node:fs";

const base = join(import.meta.dir, "../apps/tailwind4");
const out = join(import.meta.dir, "../crates/sk-css/tests/tailwind");
const load = createRequire(join(base, "package.json"));
const tw = load("@tailwindcss/node") as {
  __unstable__loadDesignSystem(
    css: string,
    options: { base: string },
  ): Promise<{
    getClassList(): [string, unknown][];
    getVariants(): { name: string; values: string[]; hasDash: boolean }[];
  }>;
  compile(
    css: string,
    options: { base: string; onDependency(): void },
  ): Promise<{ build(candidates: string[]): string }>;
  optimize(css: string, options: { minify: boolean }): { code: string };
};
const css = '@import "tailwindcss";';
const design = await tw.__unstable__loadDesignSystem(css, { base });
const classes = design.getClassList().map(([name]) => name);
const variants = new Set<string>();
for (const { name, values, hasDash } of design.getVariants()) {
  variants.add(name);
  for (const value of values) variants.add(name + (hasDash ? "-" : "") + value);
}
for (const name of [...variants]) {
  for (const prefix of ["group", "peer", "not", "has", "in"]) variants.add(prefix + "-" + name);
}
for (const name of [
  "aria-[expanded=true]",
  "data-[state=open]",
  "nth-[2n+1]",
  "nth-last-2",
  "nth-of-type-2",
  "nth-last-of-type-2",
  "supports-[display:grid]",
  "min-[30rem]",
  "max-[80rem]",
])
  variants.add(name);
const candidates = [...classes, ...Array.from(variants, (v) => v + ":opacity-50")];
const compiler = await tw.compile(css, { base, onDependency() {} });
const nested = compiler.build(candidates);
mkdirSync(out, { recursive: true });
writeFileSync(join(out, "nested.css"), nested);
writeFileSync(join(out, "flat.css"), tw.optimize(nested, { minify: false }).code);
writeFileSync(join(out, "candidates.txt"), candidates.join("\n") + "\n");
console.log(classes.length, variants.size);
