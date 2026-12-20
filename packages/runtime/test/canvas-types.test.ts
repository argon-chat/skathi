import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";

const runtime = join(import.meta.dir, "..");
const web = join(runtime, "../../vendor/redjs/redjs/src/webapi");
const context = readFileSync(join(web, "canvas2d/context.rs"), "utf8");
const env = join(runtime, "env.d.ts");
const program = ts.createProgram([env], { noLib: true, noResolve: true, types: [] });
const checker = program.getTypeChecker();

function members(name: string) {
  const symbol = checker.resolveName(name, program.getSourceFile(env), ts.SymbolFlags.Interface, false);
  if (!symbol) throw new Error(`Missing interface ${name}`);
  return checker
    .getDeclaredTypeOfSymbol(symbol)
    .getProperties()
    .map((p) => p.name)
    .sort();
}

function names(source: string) {
  return Array.from(source.matchAll(/\(\s*"(\w+)"\s*,/g), (m) => m[1]!);
}

function table(source: string, name: string) {
  const body = source.split(`name: "${name}"`)[1]?.split("},")[0];
  if (!body) throw new Error(`Missing redjs class ${name}`);
  return names(body);
}

test("canvas context declarations match the redjs method and property tables", () => {
  const common = names(context.slice(context.indexOf("let accessors:"), context.indexOf("let mut element_methods")));
  const element = names(context.slice(context.indexOf("let mut element_methods"), context.indexOf("let ctx2d =")));
  for (const name of ["CanvasRenderingContext2D", "OffscreenCanvasRenderingContext2D"]) {
    const extra = name === "CanvasRenderingContext2D" ? element : [];
    expect(members(name)).toEqual([...common, ...extra, ...table(context, name)].sort());
  }
});

test("canvas value types match redjs", () => {
  for (const name of ["CanvasGradient", "CanvasPattern"]) {
    expect(members(name)).toEqual(table(context, name).sort());
  }
  expect(members("Path2D")).toEqual(table(readFileSync(join(web, "path2d.rs"), "utf8"), "Path2D").sort());
  expect(members("ImageData")).toEqual(table(readFileSync(join(web, "platform.rs"), "utf8"), "ImageData").sort());
  const metrics = context.slice(
    context.indexOf("let m = new_object(g, c.metrics.proto)"),
    context.indexOf("unsafe fn m_noop"),
  );
  expect(members("TextMetrics")).toEqual(names(metrics).sort());
});
