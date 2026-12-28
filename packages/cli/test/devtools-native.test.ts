import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dir, "../../..");
const allowed = new Map([
  ["crates/sk-app/src/devtools/eval.rs", 'context.eval_named(source, "sk://devtools-eval.js")'],
  ["crates/sk-app/src/devtools/mod.rs", "eval::evaluate(runtime.ctx(), src, node)"],
  ["crates/sk-app/src/devtools/sources.rs", "eval::answer(&unsafe { Context::from_raw(g) }, &js, node, settle, self)"],
  [
    "crates/sk-app/src/stdlib/isolator/mod.rs",
    '.eval_named(include_str!("../../isolate.prelude.js"),"sk://isolate.prelude.js",)',
  ],
  ["crates/sk-app/src/stdlib/isolator/protocol.rs", ".eval_named(&src.text, &src.url)"],
  ["crates/sk-runtime/src/runtime.rs", "self.ctx.eval_named(src, url)"],
]);

test("only the user's REPL input may enter the inspector's source evaluator", () => {
  const paths = ["sk-app/src/devtools", "sk-runtime/src", "sk-devtools-*/src"].flatMap((dir) => [
    ...new Bun.Glob("crates/" + dir + "/**/*.rs").scanSync({ cwd: root }),
  ]);
  paths.push("crates/sk-app/src/stdlib/isolator/mod.rs", "crates/sk-app/src/stdlib/isolator/protocol.rs");
  const violations: string[] = [];
  const seen = new Set<string>();
  for (const path of paths) {
    const file = path.replaceAll("\\", "/");
    const production = readFileSync(resolve(root, file), "utf8")
      .replaceAll("\r\n", "\n")
      .replace(/^#\[(?:cfg\(test\)|test)\]\n(?:mod|fn) [^\n]*\{[\s\S]*?^\}/gm, "")
      .replace(/\s+/g, "");
    const call = allowed.get(file)?.replace(/\s+/g, "");
    if (call && production.includes(call)) seen.add(file);
    const rest = call ? production.replace(call, "") : production;
    const forbidden =
      /(?:\.\s*eval(?:_named)?|eval::(?:evaluate|answer)|Function|\b(?:redjs|rjs)_eval\w*|include_str!)\s*\(|"Function"/g;
    for (const match of rest.matchAll(forbidden)) violations.push(file + " " + match[0]);
  }
  expect(violations).toEqual([]);
  expect(seen).toEqual(new Set(allowed.keys()));
});
