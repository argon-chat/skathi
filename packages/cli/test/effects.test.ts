import { afterAll, describe, expect, spyOn, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { deflateRawSync, gzipSync } from "node:zlib";
import { effectFindings } from "../check";
import { buildApp, summary } from "../cli/build-app";
import { devEffectsWatch, EFFECTS_CHANGED, watchAppEffects } from "../cli/effects";
import { readPayload } from "../cli/payload";
import { KIND, NAMES } from "../cli/skpk";
import { sha256 } from "../effects/common/text";
import { compileAppEffects, EffectsError, hasAppEffects, writeEffectFiles } from "../effects/compile";
import { fetchCompiler, resolveCompiler, ShaderCompilerError, unpack } from "../effects/redslangc";
import { FIXTURES } from "./check-fixtures";
import { type Case, tableEffect } from "./shader-table";
import * as blendTable from "./sk-blend-table";
import { CSS_SAMPLES, caseEffect, cases, deltaE2000Lab, SHARMA_PAIRS, SPACES } from "./sk-color-table";
import * as easeTable from "./sk-ease-table";
import { KNOWN } from "./sk-ease-table";
import * as sdfTable from "./sk-sdf-table";
import { ellipse, roundedBox } from "./sk-sdf-table";
import * as lightTable from "./sk-light-table";
import * as noiseTable from "./sk-noise-table";
import * as sampleTable from "./sk-sample-table";
import * as toneTable from "./sk-tone-table";

const scratch = mkdtempSync(join(tmpdir(), "sk-effects-"));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

const enc = new TextEncoder();

function tar(files: Record<string, string>): Uint8Array<ArrayBuffer> {
  const blocks: Uint8Array[] = [];
  for (const [name, text] of Object.entries(files)) {
    const header = new Uint8Array(512);
    header.set(enc.encode(name), 0);
    const body = enc.encode(text);
    header.set(enc.encode(`${body.length.toString(8).padStart(11, "0")}\0`), 124);
    header[156] = "0".charCodeAt(0);
    header.set(enc.encode("ustar\0"), 257);
    blocks.push(header, body, new Uint8Array((512 - (body.length % 512)) % 512));
  }
  blocks.push(new Uint8Array(1024));
  return new Uint8Array(gzipSync(Buffer.concat(blocks)));
}

function zip(files: Record<string, string>): Uint8Array<ArrayBuffer> {
  const locals: Uint8Array[] = [];
  const central: Uint8Array[] = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const n = enc.encode(name);
    const data = new Uint8Array(deflateRawSync(enc.encode(text)));
    const local = new Uint8Array(30 + n.length);
    const lv = new DataView(local.buffer);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(8, 8, true);
    lv.setUint32(18, data.length, true);
    lv.setUint16(26, n.length, true);
    local.set(n, 30);
    const entry = new Uint8Array(46 + n.length);
    const cv = new DataView(entry.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(10, 8, true);
    cv.setUint32(20, data.length, true);
    cv.setUint16(28, n.length, true);
    cv.setUint32(42, offset, true);
    entry.set(n, 46);
    locals.push(local, data);
    central.push(entry);
    offset += local.length + data.length;
  }
  const size = central.reduce((s, c) => s + c.length, 0);
  const end = new Uint8Array(22);
  const ev = new DataView(end.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(10, central.length, true);
  ev.setUint32(12, size, true);
  ev.setUint32(16, offset, true);
  return new Uint8Array(Buffer.concat([...locals, ...central, end]));
}

describe("the release archives", () => {
  test("fetchCompiler rejects Intel macOS without a network request", async () => {
    using request = spyOn(globalThis, "fetch").mockRejectedValue(new Error("unexpected download"));
    await expect(fetchCompiler({ platform: "macos", arch: "x64" })).rejects.toThrow(ShaderCompilerError);
    expect(request).not.toHaveBeenCalled();
  });

  const files = { "redslangc-v0/redslangc": "binary", "redslangc-v0/licenses/slang.txt": "Apache", "._x": "mac" };
  test("a tar.gz unpacks to its files without the top directory", () => {
    const out = unpack(tar(files), "redslangc.tar.gz").map((f) => [f.name, new TextDecoder().decode(f.data)]);
    expect(out).toEqual([
      ["redslangc", "binary"],
      ["licenses/slang.txt", "Apache"],
    ]);
  });

  test("a zip unpacks the same way", () => {
    const out = unpack(zip({ "redslangc-v0/redslangc.exe": "exe", "redslangc-v0/../evil": "x" }), "r.zip");
    expect(out.map((f) => f.name)).toEqual(["redslangc.exe"]);
  });
});

// The compiler: cached, named by SK_REDSLANGC, or downloaded (CI runs `bun run shaders:check` first).
const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
const formats =
  process.platform === "win32"
    ? ["dxil", "dxbc", "wgsl"]
    : process.platform === "darwin"
      ? ["metallib", "wgsl"]
      : ["wgsl"];
const target = process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : "wgpu";

function app(files: Record<string, string>): string {
  const root = mkdtempSync(join(scratch, "app-"));
  mkdirSync(join(root, "shaders"));
  for (const [name, text] of Object.entries(files)) writeFileSync(join(root, "shaders", name), text);
  return root;
}

const RIPPLE = `import sk;

[SkEffect("ripple")]
struct Ripple : IEffect
{
    [SkAnimated] [SkDefault("1.5")] float speed;
    [SkColor] [SkOptional] [SkDefault("#7fd4ff")] float4 tint;

    float4 shade(EffectInput input)
    {
        return sk_premultiply(tint * input.coverage);
    }
};
`;

describe.skipIf(!compiler)("an app's effects", () => {
  const pattern = `import sk;
enum Shape { Corners = -2, Red, /* dots */ SoftDots = (1 << 3), Grid, Rings, Waves, Stripes, }
[SkEffect("pattern")]
struct Pattern : IEffect {
    float amount;
    [SkOptional] [SkSlot(3)] [SkDefault("soft-dots")] Shape shape;
    float4 shade(EffectInput input) {
        return shape == Shape.SoftDots ? float4(amount, 0, 0, 1) : 0;
    }
};`;

  test("SkColors reflects lists, packs one count each and feeds ColorRamp on all targets", async () => {
    const source = `import sk;
import sk.color;
[SkEffect("gradient")]
struct Gradient : IEffect {
    [SkDefault("#f00 #00f8")] SkColors<12> palette;
    [SkColor] float4 background;
    float4 controls;
    float4 offsets;
    float amount;
    SkColors<16> accent;
    float4 shade(EffectInput input) {
        ColorRamp<12> ramp = ColorRamp<12>.fromSrgb(palette.stops, palette.count);
        return ramp.at(input.local.x).toPremultiplied() + accent.stops[0] * amount;
    }
};`;
    const built = await compileAppEffects(app({ "gradient.slang": source }), compiler!);
    const gradient = built.compiled[0]!;
    expect(gradient.effect.params[0]).toMatchObject({
      kind: "colors",
      slot: 0,
      capacity: 12,
      default: [2, 0, 0, 0],
      stops: [
        [1, 0, 0, 1],
        [0, 0, 1, 136 / 255],
      ],
    });
    expect(gradient.effect.params.at(-1)).toMatchObject({ kind: "colors", slot: 2, capacity: 16 });
    expect(JSON.parse(built.files.at(-1)!.data.toString()).effects[0].params).toEqual(gradient.effect.params);
    const code = Object.fromEntries(gradient.outputs.map((o) => [o.target, o.code]));
    expect(code.hlsl).toContain("register(t14)");
    expect(code.wgsl).toContain("@binding(0) @group(3)");
    expect(code.metal).toContain("[[buffer(14)]]");
    const plain = await compileAppEffects(app({ "ripple.slang": RIPPLE }), compiler!);
    for (const output of plain.compiled[0]!.outputs) expect(output.code).not.toContain("sk_colors");
  });

  test("SkColors bounds the declared capacity, defaults and total storage", async () => {
    for (const field of [
      "SkColors<17> stops;",
      "SkColors<16> a; SkColors<16> b; SkColors<1> c;",
      '[SkDefault("#fff #000")] SkColors<1> stops;',
      '[SkDefault("red")] SkColors<4> stops;',
      "[SkLength] SkColors<4> stops;",
    ]) {
      const bad = RIPPLE.replace("[SkAnimated]", field + "\n    [SkAnimated]");
      await expect(compileAppEffects(app({ "ripple.slang": bad }), compiler!)).rejects.toBeInstanceOf(EffectsError);
    }
  });

  test("Slang evaluates enum values and the wrapper restores the typed field on every target", async () => {
    const root = app({ "pattern.slang": pattern });
    const built = await compileAppEffects(root, compiler!);
    const compiled = built.compiled[0]!;
    expect(compiled.outputs.map((o) => o.target)).toEqual(["hlsl", "wgsl", "metal"]);
    expect(compiled.effect.params[1]).toEqual({
      name: "shape",
      kind: "enum",
      required: false,
      slot: 3,
      range: null,
      default: [8, 0, 0, 0],
      cases: [
        { name: "Corners", css: "corners", value: -2 },
        { name: "Red", css: "red", value: -1 },
        { name: "SoftDots", css: "soft-dots", value: 8 },
        { name: "Grid", css: "grid", value: 9 },
        { name: "Rings", css: "rings", value: 10 },
        { name: "Waves", css: "waves", value: 11 },
        { name: "Stripes", css: "stripes", value: 12 },
      ],
    });
    expect(compiled.effect.signature).toContain("corners | red | soft-dots");
    expect(JSON.parse(built.files.at(-1)!.data.toString()).effects[0].params).toEqual(compiled.effect.params);
  });

  test("an imported enum takes a numeric default or defaults to its first case", async () => {
    const root = app({
      "shapes.slang": "public enum Shape : uint { Corners = 4, SoftDots = 12 }",
      "pattern.slang": pattern
        .replace(/enum Shape .*/, "import shapes;")
        .replace("float amount;", "Shape first; float amount;")
        .replace('"soft-dots"', '"12"'),
    });
    const [compiled] = (await compileAppEffects(root, compiler!)).compiled;
    expect(compiled!.effect.params.map((p) => [p.slot, p.default[0]])).toEqual([
      [0, 4],
      [1, 0],
      [3, 12],
    ]);
  });

  test("standard library and qualified enums retain their declared types", async () => {
    const root = app({
      "pattern.slang": pattern
        .replace(/enum Shape .*/, "import sk.sdf; namespace Tile { enum Shape { Corners, SoftDots }; }")
        .replace("float amount;", "StrokeAlign align; float amount;")
        .replace("Shape shape", "Tile.Shape shape")
        .replace("Shape.SoftDots", "Tile.Shape.SoftDots"),
    });
    const [compiled] = (await compileAppEffects(root, compiler!)).compiled;
    expect(compiled!.effect.params.map((p) => p.cases?.map((c) => c.name))).toEqual([
      ["Inside", "Center", "Outside"],
      undefined,
      ["Corners", "SoftDots"],
    ]);
  });

  test("invalid enum defaults, indistinguishable names and inexact slot values fail compilation", async () => {
    for (const source of [
      pattern.replace('"soft-dots"', '"soft-dot"'),
      pattern.replace('"soft-dots"', '"1"'),
      pattern.replace("Grid,", "SOFT_DOTS,"),
      pattern.replace("Grid,", "Grid = 16777217,"),
    ]) {
      const root = app({ "pattern.slang": source });
      await expect(compileAppEffects(root, compiler!)).rejects.toBeInstanceOf(EffectsError);
    }
  });

  test("host-filled pointer fields are no CSS arguments, and clock fields list their slots", async () => {
    const root = app({
      "lamp.slang": `import sk;

[SkEffect("lamp")]
struct Lamp : IEffect
{
    [SkLength] [SkDefault("40")] float radius;
    [SkPointer] float2 pointer;
    [SkPointerTimes] [SkAnimatedFor(0.5)] float3 seen;
    [SkAnimatedFor(3)] float4 starts;
    [SkQuality] float quality;

    float4 shade(EffectInput input)
    {
        float near = 1.0 - saturate(length(input.local - pointer) * radius);
        return float4(near, sk_pointer_presence(seen, input.time, 0.5), starts.x + quality, 1.0) * input.coverage;
    }
};
`,
    });
    const [lamp] = (await compileAppEffects(root, compiler!)).compiled;
    expect(lamp!.effect).toMatchObject({
      signature: "lamp(<length:radius>, <number:starts.x>, <number:starts.y>, <number:starts.z>, <number:starts.w>)",
      pointerParam: 1,
      pointerTimesParam: 4,
      pressParam: null,
      releaseParam: null,
      qualityParam: 3,
      clockSlots: [4, 5, 6, 8, 9, 10, 11],
      clockWindow: 3,
    });

    const bad = app({
      "lamp.slang": `import sk;\n[SkEffect("lamp")]\nstruct Lamp : IEffect\n{\n    [SkPointer] [SkDefault("0 0")] float2 pointer;\n    float4 shade(EffectInput input) { return float4(pointer, 0.0, 1.0); }\n};\n`,
    });
    const error = await compileAppEffects(bad, compiler!).catch((e: unknown) => e);
    expect(String((error as EffectsError).message)).toContain("not a CSS argument");
  });

  test("press inputs pack into seven slots and only their timestamps drive animation", async () => {
    const source = `import sk;
import sk.ease;
[SkEffect("tap")]
struct Tap : IEffect {
    [SkPress] [SkAnimatedFor(0.5)] float4 press;
    [SkRelease] [SkAnimatedFor(0.25)] float3 up;
    float amount;
    float4 shade(EffectInput input) {
        float a = pressed(input.time, press, up, 0.1, 0.2);
        return float4(press.xy + up.xy, sincePress(input.time, press), sinceRelease(input.time, up)) * a * amount;
    }
};`;
    const built = await compileAppEffects(app({ "tap.slang": source }), compiler!);
    const tap = built.compiled[0]!;
    expect(tap.outputs.map((o) => o.target)).toEqual(["hlsl", "wgsl", "metal"]);
    expect(tap.effect).toMatchObject({
      signature: "tap(<number:amount>)",
      pressParam: 0,
      releaseParam: 4,
      clockSlots: [2, 6],
      clockWindow: 0.5,
    });
    expect(tap.effect.params[0]!.slot).toBe(7);
    expect(JSON.parse(built.files.at(-1)!.data.toString()).effects[0]).toMatchObject({
      pressParam: 0,
      releaseParam: 4,
    });

    for (const bad of [source.replace("float3 up", "float4 up"), source.replace("[SkRelease]", "[SkPress]")]) {
      await expect(compileAppEffects(app({ "tap.slang": bad }), compiler!)).rejects.toBeInstanceOf(EffectsError);
    }
  });

  test("texture fields take two size slots and a binding each, and their misuse is refused", async () => {
    const root = app({
      "grade.slang": `import sk;

[SkEffect("grade")]
struct Grade : IEffect
{
    [SkDefault("#ff000080")] SkTexture lut;
    [SkDefault("1")] float amount;
    [SkLinear] [SkOptional] SkTexture normals;

    float4 shade(EffectInput input)
    {
        float4 n = normals.sampleRepeat(input.local * normals.size / 16.0);
        return lut.sample(float2(amount, n.x)) * input.coverage;
    }
};
`,
    });
    const [grade] = (await compileAppEffects(root, compiler!)).compiled;
    expect(grade!.effect.signature).toBe("grade(<texture:lut>, <number:amount>, <texture:normals>?)");
    expect(grade!.effect.params).toMatchObject([
      { name: "lut", kind: "texture", slot: 0, texture: 0, linear: false },
      { name: "amount", kind: "number", slot: 2 },
      { name: "normals", kind: "texture", slot: 4, texture: 1, linear: true, required: false },
    ]);
    expect(grade!.effect.params[0]!.default.map((c) => Math.round(c * 255))).toEqual([255, 0, 0, 128]);
    const code = Object.fromEntries(grade!.outputs.map((o) => [o.target, o.code]));
    expect(code.hlsl).toMatch(/sk_texture1\w* : register\(t4\)/);
    expect(code.wgsl).toMatch(/@binding\(9\) @group\(2\) var sk_repeat_sampler/);
    expect(code.metal).toMatch(/sk_texture1\w* \[\[texture\(4\)\]\]/);

    const refused = async (body: string) => {
      const bad = app({
        "bad.slang": `import sk;\n[SkEffect("bad")]\nstruct Bad : IEffect\n{\n${body}\n    float4 shade(EffectInput input) { return float4(0.0); }\n};\n`,
      });
      const error = await compileAppEffects(bad, compiler!).catch((e: unknown) => e);
      expect(error).toBeInstanceOf(EffectsError);
      return String((error as EffectsError).message);
    };
    expect(await refused("    SkTexture a; SkTexture b; SkTexture c; SkTexture d; SkTexture e;")).toContain(
      "at most 4 SkTexture",
    );
    expect(await refused("    [SkLinear] float amount;")).toContain("SkLinear");
  });

  test("a backdrop reach is one length slot that implies the backdrop", async () => {
    const lens = (fields: string) =>
      app({
        "lens.slang": `import sk;\n[SkEffect("lens")]\nstruct Lens : IEffect\n{\n${fields}\n    float4 shade(EffectInput input) { return input.backdropAtPx(input.px + depth); }\n};\n`,
      });
    const [built] = (
      await compileAppEffects(
        lens('    [SkColor] float4 tint;\n    [SkLength] [SkBackdropReach] [SkDefault("12")] float depth;'),
        compiler!,
      )
    ).compiled;
    expect(built!.effect).toMatchObject({ backdrop: true, backdropReachParam: 4, backdropRadiusParam: null });
    expect(built!.effect.params[1]).toMatchObject({ name: "depth", kind: "length", slot: 4 });

    for (const fields of [
      "    [SkBackdropReach] float depth;",
      "    [SkLength] [SkBackdropReach] float depth;\n    [SkLength] [SkBackdropReach] float rim;",
    ]) {
      expect(await compileAppEffects(lens(fields), compiler!).catch((e: unknown) => e)).toBeInstanceOf(EffectsError);
    }
  });

  test("a linear backdrop implies the backdrop and reaches the manifest", async () => {
    const root = app({
      "glass.slang": `import sk;\n[SkEffect("glass")]\n[SkBackdropLinear]\nstruct Glass : IEffect\n{\n    float4 shade(EffectInput input) { return input.backdrop; }\n};\n`,
    });
    const built = await compileAppEffects(root, compiler!);
    expect(built.compiled[0]!.effect).toMatchObject({ backdrop: true, backdropLinear: true });
    expect(JSON.parse(built.files.at(-1)!.data.toString()).effects[0]).toMatchObject({
      backdrop: true,
      backdropLinear: true,
    });
  });

  test("the app manifest hashes the exact WGSL and native binaries and carries no HLSL or MSL", async () => {
    const root = app({ "ripple.slang": RIPPLE });
    const built = await compileAppEffects(root, compiler!);
    const names = formats.map((format) => `ripple.${format}`);
    expect(built.files.map((f) => f.name)).toEqual([...names, "effects.json"]);
    const manifest = JSON.parse(built.files.at(-1)!.data.toString());
    expect(manifest).toMatchObject({ kind: "user", schema: 18, target });
    expect(manifest.effects[0]).toMatchObject({
      name: "ripple",
      source: "shaders/ripple.slang",
      signature: "ripple(<number:speed>, <color:tint>?)",
      animatedParam: 0,
    });
    expect(manifest.effects[0].hlsl).toBeUndefined();
    expect(manifest.effects[0].metal).toBeUndefined();
    expect(Object.keys(manifest.effects[0].generatedSha256)).toEqual(formats);
    for (const [i, format] of formats.entries()) {
      const { name, data } = built.files[i]!;
      expect(manifest.effects[0][format]).toBe(name);
      expect(manifest.effects[0].generatedSha256[format]).toBe(sha256(data));
      if (format === "wgsl") expect(data.toString()).toContain("fn effect_fragment");
      else expect(data.toString("utf8", 0, 4)).toBe(format === "metallib" ? "MTLB" : "DXBC");
    }
    for (const { target: language, code } of built.compiled[0]!.outputs) {
      expect(code).not.toContain("#line ");
      expect(code).not.toContain(root.replace(/\\/g, "/"));
      if (target !== "wgpu" && language === (target === "windows" ? "hlsl" : "metal")) {
        expect(manifest.effects[0].nativeSourceSha256).toBe(sha256(code));
      }
    }

    const out = join(root, "out");
    mkdirSync(out);
    const stale = ["hlsl", "metal", "dxil", "dxbc", "metallib", "wgsl"];
    for (const suffix of stale) writeFileSync(join(out, `gone.${suffix}`), "");
    writeEffectFiles(out, built.files);
    for (const file of built.files) expect(file.data).toEqual(readFileSync(join(out, file.name)));
    for (const suffix of stale) expect(() => readFileSync(join(out, `gone.${suffix}`))).toThrow();
  });

  test("sk build packages a finalColor-only app with two stages and no CSS effect IDs", async () => {
    const source = "float4 finalColor(float4 c, RenderContext ctx) { return c * ctx.params[3].w; }";
    const root = app({ "render.slang": source });
    expect(hasAppEffects(root)).toBeTrue();
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "src/main.ts"), "console.log('hello');\n");
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "output", version: "1.0.0" }));
    const result = await buildApp({ target: root, payloadOnly: true, log: () => {} });
    const payload = readPayload(readFileSync(result.skpk));
    const entries = payload.entries.filter((e) => e.kind === KIND.EFFECT);
    const files = new Map(entries.map((e) => [e.name.slice(NAMES.EFFECTS_DIR.length), Buffer.from(payload.bytes(e))]));
    const manifest = JSON.parse(files.get("effects.json")!.toString());
    expect(manifest).toMatchObject({ effects: [], finalColor: { sourceSha256: sha256(source) } });
    expect(summary(result)).toContain("finalColor");
    const expected = ["render.wgsl"];
    if (target === "windows") {
      for (const format of ["dxil", "dxbc"]) {
        for (const stage of ["vertex", "fragment"]) {
          const file = `render.${stage}.${format}`;
          const blob = files.get(file)!;
          expect(blob.toString("ascii", 0, 4)).toBe("DXBC");
          expect(blob.includes(format === "dxil" ? "DXIL" : "SHEX")).toBeTrue();
          expected.push(file);
        }
      }
    } else if (target === "macos") {
      expected.push("render.metallib");
      expect(files.get("render.metallib")!.toString("ascii", 0, 4)).toBe("MTLB");
    }
    expect(Array.from(files.keys()).sort()).toEqual([...expected, "effects.json"].sort());
    expect(manifest.finalColor.generatedSha256).toEqual(
      Object.fromEntries(expected.map((name) => [name, sha256(files.get(name)!)])),
    );
    const reuse = () => compileAppEffects(root, compiler!, target, result.effects!.dir);
    expect((await reuse()).names).toEqual(["finalColor"]);
    writeFileSync(join(root, "shaders/render.slang"), source.replace("3", "1"));
    await expect(reuse()).rejects.toThrow("--prebuilt-effects");
    writeFileSync(join(root, "shaders/render.slang"), source);
    const last = expected.at(-1)!;
    writeFileSync(join(result.effects!.dir, last), Buffer.concat([files.get(last)!, Buffer.of(1)]));
    await expect(reuse()).rejects.toThrow("--prebuilt-effects");
  }, 60_000);

  test("sk check locates bad finalColor signatures, invalid expressions and extra shader bindings", async () => {
    expect(
      hasAppEffects(app({ "render.slang": '[shader("compute")] [numthreads(1,1,1)] void main() {}' })),
    ).toBeFalse();
    expect(
      hasAppEffects(
        app({ "render.slang": "// finalColor()\npublic float helper() { float finalColor = 1; return finalColor; }" }),
      ),
    ).toBeFalse();
    for (const bad of [
      "float4 finalColor(float4 c, RenderContext ctx);",
      "float3 finalColor(float4 c, RenderContext ctx) { return c.rgb; }",
      "float4 finalColor(float4 c) { return c; }",
      "float4 finalColor(float4 c, RenderContext ctx) { return missing; }",
      "float4 finalColor(float4 c, RenderContext ctx) { return c; }\nTexture2D<float4> extra;",
    ]) {
      const root = app({ "render.slang": "// finalColor\n\n" + bad });
      const findings = await effectFindings(root, undefined, compiler!);
      expect(findings[0]).toMatchObject({
        code: "SK0005",
        file: join(root, "shaders/render.slang"),
        range: { start: { line: 2 } },
      });
    }
  }, 30_000);

  test("finalColor keeps CSS numbering and leaves no files on removal", async () => {
    const root = app({ "ripple.slang": RIPPLE });
    const plain = await compileAppEffects(root, compiler!, "wgpu");
    const hook = join(root, "shaders/render.slang");
    writeFileSync(hook, "float4 finalColor(float4 c, RenderContext ctx) { return c; }");
    const together = await compileAppEffects(root, compiler!, "wgpu");
    expect(together.names).toEqual(["ripple", "finalColor"]);
    const effects = (build: typeof plain) => JSON.parse(build.files.at(-1)!.data.toString()).effects;
    expect(effects(together)).toEqual(effects(plain));
    rmSync(hook);
    expect((await compileAppEffects(root, compiler!, "wgpu")).files).toEqual(plain.files);
  }, 30_000);

  test("sk build ships the effect files byte for byte and targets the requested OS", async () => {
    const root = app({ "ripple.slang": RIPPLE });
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "src", "main.ts"), "console.log('hello');\n");
    writeFileSync(join(root, "sk.config.json"), JSON.stringify({ name: "effect-payload", version: "1.0.0" }));
    for (const platform of [undefined, "linux"] as const) {
      const result = await buildApp({ target: root, platform, payloadOnly: true, log: () => {} });
      const expected = platform === "linux" ? ["wgsl"] : formats;
      const payload = readPayload(readFileSync(result.skpk));
      const entries = payload.entries.filter((e) => e.kind === KIND.EFFECT);
      expect(entries.map((e) => e.name).sort()).toEqual(
        ["effects.json", ...expected.map((format) => `ripple.${format}`)].map((s) => NAMES.EFFECTS_DIR + s).sort(),
      );
      for (const entry of entries) {
        expect(Buffer.from(payload.bytes(entry))).toEqual(
          readFileSync(join(result.effects!.dir, entry.name.slice(NAMES.EFFECTS_DIR.length))),
        );
      }
      expect(summary(result)).toContain(expected.join(" · "));
    }
    const foreign = process.platform === "win32" ? "macos" : "windows";
    await expect(buildApp({ target: root, platform: foreign, payloadOnly: true, log: () => {} })).rejects.toThrow(
      /sk build --payload-only.*--prebuilt-effects/,
    );
  }, 60_000);

  test("prebuilt effects must match this compiler, target, imports and native bytes", async () => {
    const sources = {
      "ripple.slang": RIPPLE.replace("import sk;", "import sk;\nimport styles;").replace(
        "tint * input.coverage",
        "tint * fade(input.coverage)",
      ),
      "styles.slang": "public float fade(float t) { return t * 0.75; }",
    };
    const root = app(sources);
    const dir = join(root, "prebuilt");
    const { files } = await compileAppEffects(app(sources), compiler!);
    writeEffectFiles(dir, files);
    const reuse = () => compileAppEffects(root, compiler!, target, dir);
    expect((await reuse()).files).toEqual(files);
    const original = JSON.parse(files.at(-1)!.data.toString());
    for (const change of [{ compiler: "redslangc 0.0.1" }, { target: "simulator" }]) {
      writeFileSync(join(dir, "effects.json"), JSON.stringify({ ...original, ...change }));
      await expect(reuse()).rejects.toThrow(/--prebuilt-effects/);
    }
    writeEffectFiles(dir, files);
    writeFileSync(join(dir, "ripple.wgsl"), "not the compiled effect");
    await expect(reuse()).rejects.toThrow(/--prebuilt-effects/);
    writeEffectFiles(dir, files);
    writeFileSync(join(root, "shaders", "styles.slang"), "public float fade(float t) { return t * 0.5; }");
    await expect(reuse()).rejects.toThrow(/--prebuilt-effects/);
    if (target !== "wgpu") {
      writeFileSync(join(root, "shaders", "styles.slang"), "public float fade(float t) { return t * 0.75; }");
      writeFileSync(join(dir, files[0]!.name), files[0]!.data.subarray(0, 20));
      await expect(reuse()).rejects.toThrow(/--prebuilt-effects/);
      rmSync(join(dir, files[0]!.name));
      await expect(reuse()).rejects.toThrow(/--prebuilt-effects/);
    }
  }, 30_000);

  test("a syntax error is reported at the author's line, every broken effect at once", async () => {
    const root = app({
      "ripple.slang": RIPPLE.replace("return sk_premultiply", "return sk_premultiply_nope"),
      "wave.slang": RIPPLE.replace('"ripple"', '"wave"').replace("float speed;", "float speed"),
    });
    const error = await compileAppEffects(root, compiler!).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(EffectsError);
    const problems = (error as EffectsError).problems.filter((p) => p.severity === "error");
    const ripple = problems.find((p) => p.file.endsWith("ripple.slang"));
    expect(ripple).toMatchObject({ line: 11 });
    expect(problems.find((p) => p.file.endsWith("wave.slang"))).toMatchObject({ line: 7 });
  });

  test("sk check reports a shader that does not compile at its line", async () => {
    const findings = await effectFindings(join(FIXTURES, "check-shaders"));
    expect(findings.map((f) => [f.code, f.range.start.line])).toEqual([["SK0005", 6]]);
  });

  test("an effect imports sk.color, and only what it calls reaches each target", async () => {
    const root = app({
      "tint.slang": RIPPLE.replace("import sk;", "import sk;\nimport sk.color;").replace(
        "return sk_premultiply(tint * input.coverage);",
        "return Color.fromSrgb(tint).mix<Oklch>(Color.fromPremultiplied(input.backdrop), 0.5).toPremultiplied();",
      ),
    });
    const [tint] = (await compileAppEffects(root, compiler!)).compiled;
    for (const { target, code } of tint!.outputs) {
      expect([target, /Color_mix_\w*\(/.test(code), /Oklch_fromLinearSrgb/.test(code)]).toEqual([target, true, true]);
      expect([target, code.match(/deltaE2000|Hwb_|Color_triadic|Color_lighten/g)]).toEqual([target, null]);
      expect(code).not.toContain(root.replace(/\\/g, "/"));
    }
  });

  test("the whole sk.color golden table compiles for every renderer", async () => {
    const all = cases();
    const per = Math.ceil(all.length / 3);
    const root = app(
      Object.fromEntries(
        [0, 1, 2].map((i) => [`table${i}.slang`, caseEffect(`table${i}`, all.slice(i * per, (i + 1) * per))]),
      ),
    );
    const built = await compileAppEffects(root, compiler!, "wgpu");
    expect(built.compiled[0]!.outputs.map((o) => o.target)).toEqual(["hlsl", "wgsl", "metal"]);
    expect(built.warnings.filter((w) => w.file.startsWith("sk/"))).toEqual([]);
  }, 30_000);
});

describe("the sk.color reference", () => {
  test("reproduces CSS Color 4's worked conversions", () => {
    for (const s of CSS_SAMPLES) {
      const got = SPACES[s.to[0]].fromLinear(SPACES[s.from[0]].toLinear(s.from[1]));
      const worst = Math.max(...got.map((v, i) => Math.abs(v - s.to[1][i]!)));
      expect([s.what, worst <= s.tol]).toEqual([s.what, true]);
    }
  });

  test("reproduces Sharma's CIEDE2000 pairs", () => {
    for (const [a, b, want] of SHARMA_PAIRS) expect(deltaE2000Lab(a, b)).toBeCloseTo(want, 4);
  });
});

describe.skipIf(!compiler)("sk.blend, sk.sdf and sk.ease", () => {
  const body = "return sk_premultiply(tint * input.coverage);";
  const uses: Array<[module: string, shade: string, kept: RegExp, dropped: RegExp]> = [
    [
      "sk.blend",
      "return blend<Blend.Overlay>(input.backdrop, sk_premultiply(tint));",
      /sk_blend_hard_light/,
      /SoftLight|sk_blend_clip|sk_blend_sat|PlusDarker|Color_/,
    ],
    [
      "sk.sdf",
      "float d = Sdf.roundedBox(input.px - input.size * 0.5, input.size * 0.4, 12.0); return tint * Sdf.coverage(d);",
      /Sdf_roundedBox/,
      /ellipse|Sdf_star|Sdf_polygon|Sdf_triangle|gradient|sk_sdf_sector/,
    ],
    [
      "sk.ease",
      "return tint * CubicBezier.easeOut().at(progress(input.time, 0.0, 0.6));",
      /sk_bezier_t/,
      /Spring|LinearStops|Elastic|sk_ease_bounce|inverseSmootherstep/,
    ],
  ];

  test("importing them unused changes no target's output", async () => {
    const imports = uses.map(([m]) => `import ${m};`).join(" ");
    const out = async (source: string) => {
      const [only] = (await compileAppEffects(app({ "ripple.slang": source }), compiler!)).compiled;
      return only!.outputs.map((o) => o.code.replaceAll(/sk-effects-\w+\/app-\w+|src-sha256: \w+/g, ""));
    };
    expect(await out(RIPPLE.replace("import sk;", `import sk; ${imports}`))).toEqual(await out(RIPPLE));
  });

  for (const [module, shade, kept, dropped] of uses) {
    test(`an effect imports ${module}, and only what it calls reaches each target`, async () => {
      const root = app({
        "use.slang": RIPPLE.replace("import sk;", `import sk;\nimport ${module};`).replace(body, shade),
      });
      const [use] = (await compileAppEffects(root, compiler!)).compiled;
      for (const { target, code } of use!.outputs) {
        expect([target, kept.test(code), code.match(new RegExp(dropped, "g"))]).toEqual([target, true, null]);
      }
    });
  }

  const tables: Array<[string, { IMPORTS: string[]; DECLARATIONS?: string; cases: () => Case[] }]> = [
    ["sk.blend", blendTable],
    ["sk.sdf", sdfTable],
    ["sk.ease", easeTable],
    ["sk.tone", toneTable],
  ];
  for (const [module, table] of tables) {
    test(`the whole ${module} golden table compiles for every renderer`, async () => {
      const all = table.cases();
      const per = Math.ceil(all.length / 4);
      const root = app(
        Object.fromEntries(
          [0, 1, 2, 3].map((i) => [
            `table${i}.slang`,
            tableEffect(`table${i}`, all.slice(i * per, (i + 1) * per), table.IMPORTS, table.DECLARATIONS),
          ]),
        ),
      );
      const built = await compileAppEffects(root, compiler!, "wgpu");
      expect(built.compiled[0]!.outputs.map((o) => o.target)).toEqual(["hlsl", "wgsl", "metal"]);
      expect(built.warnings.filter((w) => w.file.startsWith("sk/"))).toEqual([]);
    }, 30_000);
  }
});

describe("the sk.ease and sk.sdf references", () => {
  test("reproduce published easing values", () => {
    for (const k of KNOWN) expect([k.what, Math.abs(k.got() - k.want) <= k.tol]).toEqual([k.what, true]);
  });

  test("reproduce published PQ, HLG and tone curve values", () => {
    for (const k of toneTable.KNOWN) expect([k.what, Math.abs(k.got() - k.want) <= k.tol]).toEqual([k.what, true]);
  });

  test("measure an ellipse with equal axes and a fully rounded square as circles", () => {
    for (const p of [
      [0, 0],
      [7, -3],
      [40, 25],
      [-18, 12],
    ] as Array<[number, number]>) {
      expect(ellipse(p, [20, 20])).toBeCloseTo(Math.hypot(...p) - 20, 9);
      expect(roundedBox(p, [20, 20], [20, 20, 20, 20])).toBeCloseTo(Math.hypot(...p) - 20, 9);
    }
  });
});

describe.skipIf(!compiler)("sk.noise, sk.sample and sk.light", () => {
  const body = "return sk_premultiply(tint * input.coverage);";
  const uses: Array<[module: string, shade: string, kept: RegExp, dropped: RegExp]> = [
    [
      "sk.noise",
      "return tint * fbm<Simplex>(input.px * 0.05);",
      /Simplex_at/,
      /Perlin|ValueNoise|worley|sk_grad3|bayer|curl/,
    ],
    [
      "sk.sample",
      "return gaussian<Gaussian9>(Backdrop(input), input.px) * tint.a;",
      /Gaussian9_weight/,
      /Gaussian13|Gaussian5|catmullRom|bspline|disc|kaleidoscope|chromatic|\bHistory_/,
    ],
    [
      "sk.light",
      "float3 n = bevelNormal(input.sd, screenGradient(input.sd), 12.0); return tint * blinnPhong(n, normalize(float3(-0.5, -0.7, 0.6)), 40.0);",
      /bevelNormal/,
      /ggx|sk_erf|anisotropic|fresnelDielectric|\bSurface_|\bLight_|Oklch/,
    ],
    [
      "sk.tone",
      "return tint * float4(byLuminance(AcesFitted(), input.local.xyx * 4.0), 1.0);",
      /AcesFitted/,
      /Hable|Reinhard|pqEncode|pqDecode|hlg|SoftClip/,
    ],
  ];

  test("importing them unused changes no target's output", async () => {
    const imports = uses.map(([m]) => `import ${m};`).join(" ");
    const out = async (source: string) => {
      const [only] = (await compileAppEffects(app({ "ripple.slang": source }), compiler!)).compiled;
      return only!.outputs.map((o) => o.code.replaceAll(/sk-effects-\w+\/app-\w+|src-sha256: \w+/g, ""));
    };
    expect(await out(RIPPLE.replace("import sk;", `import sk; ${imports}`))).toEqual(await out(RIPPLE));
  });

  for (const [module, shade, kept, dropped] of uses) {
    test(`an effect imports ${module}, and only what it calls reaches each target`, async () => {
      const root = app({
        "use.slang": RIPPLE.replace("import sk;", `import sk;\nimport ${module};`).replace(body, shade),
      });
      const [use] = (await compileAppEffects(root, compiler!)).compiled;
      for (const { target, code } of use!.outputs) {
        expect([target, kept.test(code), code.match(new RegExp(dropped, "g"))]).toEqual([target, true, null]);
      }
    });
  }

  const tables: Array<[string, { caseEffect: (name: string, chunk: Case[]) => string; cases: () => Case[] }]> = [
    ["sk.noise", noiseTable],
    ["sk.sample", sampleTable],
    ["sk.light", lightTable],
  ];
  for (const [module, table] of tables) {
    test(`the whole ${module} golden table compiles for every renderer`, async () => {
      const all = table.cases();
      const per = Math.ceil(all.length / 4);
      const root = app(
        Object.fromEntries(
          [0, 1, 2, 3].map((i) => [
            `table${i}.slang`,
            table.caseEffect(`table${i}`, all.slice(i * per, (i + 1) * per)),
          ]),
        ),
      );
      const built = await compileAppEffects(root, compiler!, "wgpu");
      expect(built.compiled[0]!.outputs.map((o) => o.target)).toEqual(["hlsl", "wgsl", "metal"]);
      expect(built.warnings.filter((w) => w.file.startsWith("sk/"))).toEqual([]);
    }, 60_000);
  }
});

test.skipIf(!compiler)(
  "CSS watches an include after failure and a higher-priority file created outside shaders",
  async () => {
    const root = app({
      "ripple.slang": RIPPLE.replace("import sk;", 'import sk;\nimport "../shared/tint.slang";').replace(
        "input.coverage",
        "fade(input.coverage)",
      ),
    });
    const dir = join(root, "shared");
    mkdirSync(dir);
    writeFileSync(join(dir, "tint.slang"), '#include "amount.h"\npublic float fade(float t) { return t * AMOUNT; }');
    let done = () => {};
    let status = "";
    const watch = watchAppEffects({
      appRoot: root,
      out: join(root, "out"),
      compiler: compiler!,
      debounceMs: 30,
      onBuilt: (effects) => {
        status = effects.files.find((f) => f.name === "ripple.wgsl")!.data.toString();
        done();
      },
      onError: (message) => {
        status = message;
        done();
      },
    });
    const change = async (path: string, value: string) => {
      const next = new Promise<void>((resolve) => (done = resolve));
      writeFileSync(path, "#define AMOUNT " + value + "\n");
      await next;
    };
    try {
      await watch.build();
      expect(status).toContain("amount.h");
      await change(join(root, "shaders", "amount.h"), "0.375");
      expect(status).toContain("0.375");
      const nearer = join(dir, "amount.h");
      await change(nearer, "0.625");
      expect(status).toContain("0.625");
      await change(nearer, "badValue");
      expect(status).toContain("badValue");
      await change(nearer, "0.875");
      expect(status).toContain("0.875");
    } finally {
      watch.close();
    }
  },
  30_000,
);

test.skipIf(!compiler)(
  "sk dev's watcher rebuilds on a change and keeps the last good build on an error",
  async () => {
    const root = app({ "ripple.slang": RIPPLE });
    const out = join(root, "out");
    const events: string[] = [];
    let wake = () => {};
    const next = () => new Promise<void>((resolve) => (wake = resolve));
    const watch = watchAppEffects({
      appRoot: root,
      out,
      compiler: compiler!,
      debounceMs: 30,
      onBuilt: (effects) => {
        events.push(`built ${effects.compiled.map((c) => c.effect.signature).join()}`);
        wake();
      },
      onError: (text) => {
        events.push(`error ${text}`);
        wake();
      },
    });
    try {
      let step = next();
      writeFileSync(join(root, "shaders", "ripple.slang"), RIPPLE.replace("float speed;", "float speed; float depth;"));
      await step;
      expect(events.at(-1)).toBe("built ripple(<number:speed>, <number:depth>, <color:tint>?)");
      const good = readFileSync(join(out, "effects.json"), "utf8");
      step = next();
      writeFileSync(join(root, "shaders", "ripple.slang"), RIPPLE.replace("float4 shade", "float4 shade("));
      await step;
      expect(events.at(-1)).toMatch(/^error \S*shaders[\\/]ripple\.slang:9:18: error: /);
      expect(readFileSync(join(out, "effects.json"), "utf8")).toBe(good);
    } finally {
      watch.close();
    }
  },
  20_000,
);

test.skipIf(!compiler)(
  "sk dev builds the first shader of an app that started without any",
  async () => {
    const root = mkdtempSync(join(scratch, "app-"));
    const dist = join(root, "dist");
    const out = join(dist, "effects");
    mkdirSync(dist);
    let errors = "";
    let wake = () => {};
    const rebuilt = new Promise<void>((resolve) => (wake = resolve));
    const watch = devEffectsWatch({
      appRoot: root,
      dist,
      out,
      compiler: () => Promise.resolve(compiler!),
      started: true,
      inPlace: true,
      restart: () => {},
      log: () => wake(),
      onError: (text) => {
        errors += text;
        wake();
      },
      debounceMs: 30,
    });
    try {
      mkdirSync(join(root, "shaders"));
      writeFileSync(join(root, "shaders", "ripple.slang"), RIPPLE);
      await rebuilt;
      expect(errors).toBe("");
      const message = JSON.parse(readFileSync(join(dist, EFFECTS_CHANGED), "utf8"));
      const manifest = JSON.parse(readFileSync(join(message.dir, "effects.json"), "utf8"));
      expect(manifest.effects.map((e: { name: string }) => e.name)).toEqual(["ripple"]);
    } finally {
      watch.close();
    }
  },
  20_000,
);

test.skipIf(!compiler)(
  "sk dev sends a shader edit to a host that reloads effects instead of restarting it",
  async () => {
    const root = app({ "ripple.slang": RIPPLE });
    const dist = join(root, "dist");
    const out = join(dist, "effects");
    mkdirSync(dist);
    let restarts = 0;
    let errors = "";
    let wake = () => {};
    const rebuilt = new Promise<void>((resolve) => (wake = resolve));
    const watch = devEffectsWatch({
      appRoot: root,
      dist,
      out,
      compiler: compiler!,
      started: true,
      inPlace: true,
      restart: () => restarts++,
      log: () => wake(),
      onError: (text) => {
        errors += text;
        wake();
      },
      debounceMs: 30,
    });
    try {
      writeFileSync(join(root, "shaders", "ripple.slang"), RIPPLE.replace("float speed;", "float speed; float depth;"));
      await rebuilt;
      expect(errors).toBe("");
      expect(restarts).toBe(0);
      const message = JSON.parse(readFileSync(join(dist, EFFECTS_CHANGED), "utf8"));
      expect(message.dir).toBe(out);
      const manifest = JSON.parse(readFileSync(join(message.dir, "effects.json"), "utf8"));
      expect(manifest.effects[0].params.map((p: { name: string }) => p.name)).toContain("depth");
      expect(manifest).toMatchObject({ schema: 18, target });
      for (const format of formats) {
        const file = readFileSync(join(message.dir, manifest.effects[0][format]));
        expect(sha256(file)).toBe(manifest.effects[0].generatedSha256[format]);
      }
    } finally {
      watch.close();
    }
  },
  20_000,
);
