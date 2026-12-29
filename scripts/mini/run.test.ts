import { expect, test } from "bun:test";
import { runInNewContext } from "node:vm";
import { generate } from "./generate";
import { compare, generated } from "./run";
import { variants } from "./test262";

const source = (meta: string) => "/*---\n" + meta + "\n---*/\nassert(true);";
const harness = (name: string) => "// " + name;
const active = (value: string) => ({ value: "aot_active=true probe=" + value });

test("Test262 retains the harness order, test source and strictness directives", () => {
  const text = source("includes:\n  - compareArray.js\n  - propertyHelper.js");
  const body = "// assert.js\n// sta.js\n// compareArray.js\n// propertyHelper.js\n" + text;
  const cases = [...variants("a", text, harness)];
  expect(cases).toEqual([
    { id: "a sloppy", source: body + '\n;globalThis.__sk_aot_probe = "pass";\n' },
    { id: "a strict", source: '"use strict";\n' + body + '\n;globalThis.__sk_aot_probe = "pass";\n' },
  ]);
  for (const [mode, id] of [
    ["noStrict", "a sloppy"],
    ["onlyStrict", "a strict"],
  ] as const) {
    expect([...variants("a", source("flags: [" + mode + "]"), harness)].map((t) => t.id)).toEqual([id]);
  }
});

test("incompatible Test262 files are visible as skips and bad metadata fails", () => {
  for (const flag of ["async", "module", "raw", "canBlockIsTrue"]) {
    expect([...variants("a", source("flags: [" + flag + "]"), harness)]).toEqual([{ id: "a", skip: flag }]);
  }
  expect([...variants("a", source("negative:\n  phase: parse\n  type: SyntaxError"), harness)]).toEqual([
    { id: "a", skip: "negative" },
  ]);
  expect([...variants("a", source("includes: [x.js]"), () => "$262.createRealm()")]).toEqual([
    { id: "a", skip: "$262" },
  ]);
  for (const text of [
    "",
    source("includes: [../x.js]"),
    source("flags: async"),
    source("flags: [onlyStrict, noStrict]"),
  ])
    expect(() => [...variants("a", text, harness)]).toThrow();
});

test("both runtimes must finish Test262, even when they fail the same way", () => {
  const failure = { error: "assertion failed" };
  expect(compare(active("pass"), { value: "pass" }).status).toBe("pass");
  expect(compare({ value: "aot_active=false probe=pass" }, { value: "pass" }).status).toBe("jsc");
  expect(compare(active("pass"), { value: "undefined" }).status).toBe("mini");
  expect(compare(failure, failure).status).toBe("jsc+mini");
});

test("a generated trace requires every case and reports differences from uncompiled JS too", () => {
  const result = '["0","1"]';
  for (const value of ["", "[]", '["0"]', "[0,1]"]) {
    expect(compare(active(result), { value }, 2).status).toBe("mini");
  }
  expect(compare(active(result), { value: result }, 2, { value: '["0","-0"]' })).toEqual({
    status: "mismatch",
    differences: [{ index: 1, jsc: "1", mini: "1", bun: "-0" }],
  });
  expect(compare(active(result), { value: '["-0","1"]' }, 2, { value: result }).status).toBe("mismatch");
});

test("generated batches replay from the printed seed and preserve every operation family", () => {
  const batches = [...generated(0xffffffff, 268)];
  expect(batches.map((b) => b.count)).toEqual([256, 12]);
  expect(batches[1]?.source).toBe(generate(0, 12));
  expect(generate(1, 12)).not.toBe(generate(0, 12));
  const trace: unknown = JSON.parse(runInNewContext(generate(1, 256)));
  if (!Array.isArray(trace)) throw Error("missing generated trace");
  expect(trace).toHaveLength(256);
  const families = new Set(trace.map((value: string) => value.split(",")[0]));
  expect([...families]).toEqual(["copyWithin", "unicode", "views", "coerce", "map", "iterator"]);
  expect(trace.some((value: string) => value.includes("close"))).toBe(true);
  expect(trace.some((value: string) => value.includes("throw RangeError"))).toBe(true);
});
