import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { pack, type Module } from "./renderer-shaders";

const layout = "a".repeat(64);
const source = "@vertex fn f() -> @builtin(position) vec4f { return vec4f(); }";
const module: Module = { variant: "storage", entries: ["f"], code: Buffer.from(source) };

test("identical shader modules share one blob and keep distinct lookup keys", () => {
  const packed = pack([module, { ...module, variant: "webgl" }], "1.0", layout);
  expect(packed.toString("ascii", 0, 4)).toBe("SKRS");
  expect(packed.readUInt32LE(4)).toBe(1);
  const start = 12 + packed.readUInt32LE(8);
  expect(JSON.parse(packed.toString("utf8", 12, start))).toEqual({
    layout,
    hooks: 1,
    compiler: "1.0",
    source: createHash("sha256").update(source).digest("hex"),
    blobs: [module.code.length],
    modules: [
      { variant: "storage", entries: ["f"], blob: 0 },
      { variant: "webgl", entries: ["f"], blob: 0 },
    ],
  });
  expect(packed.subarray(start)).toEqual(module.code);
});

test("a shader cannot replace another stage in the same variant", () => {
  expect(() => pack([module, module], "1.0", layout)).toThrow("Duplicate shader entry storage/f");
  expect(() => pack([{ ...module, entries: [] }], "1.0", layout)).toThrow("Empty");
  expect(() => pack([{ ...module, code: Buffer.alloc(0) }], "1.0", layout)).toThrow("Empty");
  expect(() => pack([], "1.0", layout)).toThrow("No renderer shaders");
});
