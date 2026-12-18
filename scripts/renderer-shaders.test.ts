import { expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { checkForeignSet, pack, type Module } from "./renderer-shaders";

const layout = "a".repeat(64);
const source = "@vertex fn f() -> @builtin(position) vec4f { return vec4f(); }";
const module: Module = { variant: "storage", entries: ["f"], code: Buffer.from(source) };

test("dumping standalone or app shaders preserves unrelated files in --out", () => {
  const dir = mkdtempSync(join(tmpdir(), "sk-effects-out-"));
  const extensions = ["hlsl", "wgsl", "metal", "dxbc", "dxil", "metallib"];
  try {
    for (const ext of extensions) writeFileSync(join(dir, "custom." + ext), ext);
    for (const args of [[], ["--app", "crates/sk-effects/renderer-tests"], ["--app-blobs"]]) {
      const result = Bun.spawnSync([process.execPath, "scripts/shaders.ts", ...args, "--out", dir], {
        cwd: join(import.meta.dir, ".."),
      });
      if (!result.success) throw new Error(result.stderr.toString());
      const manifest = JSON.parse(readFileSync(join(dir, "effects.json"), "utf8"));
      expect(manifest.kind).toBe(args.length ? "user" : "builtin");
      for (const ext of extensions) expect(readFileSync(join(dir, "custom." + ext), "utf8")).toBe(ext);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}, 30_000);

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

test("foreign Apple sets track the generated Metal text, compiler and layout", () => {
  const sources = [
    { backend: "metal", code: "msl" },
    { backend: "hlsl", code: "hlsl" },
  ] as const;
  for (const target of ["macos", "ios", "simulator"] as const) {
    const packed = pack([{ variant: target, entries: ["f"], code: Buffer.from("MTLB"), source: "msl" }], "1.0", layout);
    checkForeignSet(target, packed, "1.0", layout, sources);
    const wrongTarget = target === "macos" ? "ios" : "macos";
    expect(() => checkForeignSet(wrongTarget, packed, "1.0", layout, sources)).toThrow("invalid header");
    const changed = [{ backend: "metal", code: "updated msl" }] as const;
    expect(() => checkForeignSet(target, packed, "1.0", layout, changed)).toThrow(
      /stale Metal source hash.*Mac with Xcode/,
    );
    expect(() => checkForeignSet(target, packed, "2.0", layout, sources)).toThrow(`${target}.skrs`);
    expect(() => checkForeignSet(target, packed, "1.0", "b".repeat(64), sources)).toThrow(`${target}.skrs`);
  }
});

test("foreign D3D sets hash each HLSL module once in emission order", () => {
  const shader: Module = { variant: "dxil", entries: ["f"], code: Buffer.from("DXIL"), source: "first" };
  const packed = pack(
    [
      shader,
      { ...shader, variant: "dxbc", code: Buffer.from("DXBC") },
      { ...shader, entries: ["g"], source: "second" },
    ],
    "1.0",
    layout,
  );
  const sources = [
    { backend: "hlsl", code: "first" },
    { backend: "hlsl", code: "second" },
  ] as const;
  checkForeignSet("d3d12", packed, "1.0", layout, sources);
  const dxilOnly = pack([shader], "1.0", layout);
  expect(() => checkForeignSet("d3d12", dxilOnly, "1.0", layout, sources)).toThrow("invalid header");
  expect(() => checkForeignSet("d3d12", packed, "1.0", layout, [...sources].reverse())).toThrow("Windows");
  for (const invalid of [undefined, packed.subarray(0, 9), packed.subarray(0, 15)]) {
    expect(() => checkForeignSet("d3d12", invalid, "1.0", layout, sources)).toThrow("Windows");
  }
});
