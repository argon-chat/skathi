import { afterAll, describe, expect, test } from "bun:test";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runCheck, shaderFindings } from "../check";
import { EffectsError } from "../effects/compile";
import {
  appSlangFiles,
  buildsBlobs,
  classify,
  compileGpuShader,
  GPU_FEATURES,
  interfaceDisagreement,
  nagaCheck,
  type SetReflection,
  shaderKey,
  slangImport,
  takesShaderModel,
  unsignedDxil,
  vertexBufferLayout,
} from "../effects/gpu-shader";
import { prune } from "../effects/gpu/codegen";
import { ShaderInputs } from "../effects/inputs";
import { resolveCompiler, ShaderCompilerError } from "../effects/redslangc";
import { defineShader } from "../../runtime/src/std/gpu";

const FIXTURES = join(import.meta.dir, "fixtures", "gpu-shader");
const compiler = (await resolveCompiler().catch(() => null))?.path ?? null;
const scratch = mkdtempSync(join(tmpdir(), "sk-gpu-shader-"));
afterAll(() => rmSync(scratch, { recursive: true, force: true }));

const lf = (text: string) => text.replace(/\r\n/g, "\n");
const dxilBuilds = compiler !== null && (await buildsBlobs(compiler, "dxil"));
const metalBuilds = compiler !== null && (await buildsBlobs(compiler, "metallib"));
const shaderModels = compiler !== null && (await takesShaderModel(compiler));

async function compile(file: string, source = readFileSync(file, "utf8")) {
  const key = shaderKey(join(file, ".."), file);
  return compileGpuShader(compiler!, { file, source: lf(source), sourceName: `${key}.slang`, key });
}

function write(file: string, text: string): string {
  mkdirSync(join(file, ".."), { recursive: true });
  writeFileSync(file, text);
  return file;
}

/** The problems a shader that does not compile reports, as [line, column]. */
async function refusal(source: string): Promise<Array<[number, number]>> {
  const file = write(join(scratch, "refused.slang"), source);
  try {
    await compile(file);
  } catch (e) {
    if (!(e instanceof EffectsError)) throw e;
    return e.problems.filter((p) => p.severity === "error").map((p) => [p.line, p.column]);
  }
  throw new Error("the shader compiled");
}

describe("classifying an app's .slang", () => {
  test("by content: an effect, a window.gpu shader or a module", () => {
    expect(classify("a.slang", 'import sk;\n[SkEffect("x")] struct X : IEffect {}').kind).toBe("effect");
    expect(classify("a.slang", 'import sk.gpu;\n[SkShader("compute")] void f() {}').kind).toBe("shader");
    expect(classify("a.slang", "float twice(float x) { return x * 2; }").kind).toBe("module");
    expect(classify("a.slang", '// [SkShader("compute")]\nfloat twice(float x) { return x * 2; }').kind).toBe("module");
    expect(classify("a.slang", '[SkDoc("https://x.y")] [SkShader("compute")] void f() {}').kind).toBe("shader");
  });

  test("a pass struct makes a window.gpu shader; a file holds one, and never beside an effect", () => {
    const pass = (name: string, kind = "IFullscreenPass") =>
      `struct ${name} : ${kind} { float4 shade(PassInput i) { return 0; } };`;
    expect(classify("a.slang", `import sk.gpu;\n${pass("Blur")}`)).toEqual({ kind: "shader", problems: [] });
    expect(classify("a.slang", `import sk.gpu;\n[SkWorkgroup(8)] ${pass("Step", "IComputeKernel")}`).kind).toBe(
      "shader",
    );
    const at = (source: string) => classify("a.slang", source).problems.map((p) => p.line);
    expect(at(`import sk.gpu;\n${pass("A")}\n${pass("B", "IComputeKernel")}`)).toEqual([3]);
    expect(at(`import sk.gpu;\n${pass("A", "IFullscreenPass, IComputeKernel")}`)).toEqual([2]);
    expect(at(`import sk;\n[SkEffect("x")] struct X : IEffect {};\n${pass("A")}`)).toEqual([3]);
    // Where the build cannot write stages for one, and text that only looks like one.
    expect(at(`import sk.gpu;\nnamespace n {\n${pass("A")}\n}`)).toEqual([3]);
    expect(at(`import sk.gpu;\n${pass("A<T>")}`)).toEqual([2]);
    expect(at(`import sk.gpu;\nstruct A {};\nextension A : IFullscreenPass {}`)).toEqual([3]);
    expect(classify("a.slang", `[SkDoc("struct Z : IComputeKernel {")]\nfloat f() { return 1; }`).kind).toBe("module");
  });

  test("the rules every file keeps, each at the line that breaks it", () => {
    const at = (source: string) => classify("a.slang", source).problems.map((p) => p.line);
    expect(at('[SkEffect("x")] struct X {}\n[SkShader("vertex")] float4 f() { return 0; }')).toEqual([2]);
    expect(at('import sk.gpu;\n[shader("compute")]\n[numthreads(8, 1, 1)]\nvoid f() {}')).toEqual([]);
    expect(at('struct F {\n[SkFormat("r32float")] WTexture2D<float> t;\n};')).toEqual([2]);
    expect(at('import sk.gpu;\nimport sk;\nimport sk.sample;\n[SkShader("compute")] void f() {}')).toEqual([2, 3]);
    expect(at('import sk;\n[SkEffect("x")] struct X {}')).toEqual([]);
    expect(at("import sk.noise;\nstruct F {\n[SkUnfilterable] Texture2D<float> d;\n};")).toEqual([3]);
  });

  test("every folder of the app is searched but hidden ones, node_modules and dist", () => {
    const app = join(scratch, "walk");
    for (const dir of ["src/shaders.v2", ".cache", "node_modules/x", "dist"]) write(join(app, dir, "a.slang"), "");
    expect(appSlangFiles(app)).toEqual([join(app, "src", "shaders.v2", "a.slang")]);
  });

  test("a shader outside the app is keyed by where it is from the app, not on this machine", () => {
    const key = (root: string) => shaderKey(join(root, "app"), join(root, "shared", "fx.slang"));
    expect(key(join(scratch, "one"))).toBe(key(join(scratch, "two")));
    expect(key(join(scratch, "one"))).toStartWith("external/");
  });
});

describe.skipIf(!compiler)("compiling a window.gpu shader", () => {
  for (const name of ["scene", "layout", "pass", "kernel", "rays", "atlas"]) {
    test(`${name}.slang compiles to the WGSL and the reflection it did`, async () => {
      const c = await compile(join(FIXTURES, `${name}.slang`));
      const json = `${JSON.stringify(c.reflection, null, 2)}\n`;
      const wgslFile = join(FIXTURES, `${name}.wgsl`);
      const jsonFile = join(FIXTURES, `${name}.json`);
      if (process.env.SK_UPDATE_GOLDEN === "1") {
        writeFileSync(wgslFile, c.wgsl);
        writeFileSync(jsonFile, json);
      }
      expect(c.wgsl).toBe(lf(readFileSync(wgslFile, "utf8")));
      expect(json).toBe(lf(readFileSync(jsonFile, "utf8")));
    });
  }

  test("a set built for SPIR-V lists a blob per entry point, with its key, file and the header it was built to", async () => {
    const file = join(FIXTURES, "scene.slang");
    const key = shaderKey(join(file, ".."), file);
    const c = await compileGpuShader(
      compiler!,
      { file, source: lf(readFileSync(file, "utf8")), sourceName: `${key}.slang`, key },
      { backends: ["spirv"] },
    );
    expect(c.advisories).toEqual([]);
    const { header, blobs, entryPoints } = c.reflection;
    expect(header.targets).toEqual(["spirv"]);
    expect(typeof header.naga).toBe("string");
    expect(header.layoutHash).toMatch(/^[0-9a-f]{64}$/);
    expect(Object.keys(header.facts ?? {})).toEqual(["spirv"]);
    expect(blobs.map((b) => [b.entryPoint, b.backend, b.pipeline, b.file])).toEqual(
      entryPoints.map((e) => [e.name, "spirv", {}, `${key}.${e.name}.spv`]),
    );
    for (const b of blobs) {
      const code = c.blobs.find((f) => f.file === b.file)!.code;
      expect(new Bun.CryptoHasher("sha256").update(code).digest("hex")).toBe(b.sha256);
      expect(new DataView(code.buffer, code.byteOffset).getUint32(0, true)).toBe(0x07230203);
    }
    const vertex = entryPoints.find((e) => e.stage === "vertex")!;
    expect(vertex.interface.outputs).toContainEqual({ builtin: "position", type: "vec4<f32>" });
    expect(vertex.interface.inputs.map((v) => ("location" in v ? v.location : -1))).toEqual([0, 1, 2, 3]);
  });

  test("without the Metal toolchain a set has no metallib blobs, says so when asked or on a Mac, and still builds", async () => {
    const file = join(FIXTURES, "scene.slang");
    const key = shaderKey(join(file, ".."), file);
    const build = (asked: boolean) =>
      compileGpuShader(
        compiler!,
        { file, source: lf(readFileSync(file, "utf8")), sourceName: `${key}.slang`, key },
        { backends: ["metallib"], asked },
      );
    const mac = process.platform === "darwin";
    const before = process.env.DEVELOPER_DIR;
    // A developer directory without Xcode: `xcrun` finds no metal there.
    if (mac) process.env.DEVELOPER_DIR = join(scratch, "no-xcode");
    try {
      for (const asked of [true, false]) {
        const c = await build(asked);
        expect(c.blobs).toEqual([]);
        expect(c.reflection.blobs).toEqual([]);
        expect(c.reflection.header).toMatchObject({ naga: null, targets: [] });
        expect(c.advisories).toHaveLength(asked || mac ? 1 : 0);
        expect(c.wgsl).toBe(lf(readFileSync(join(FIXTURES, "scene.wgsl"), "utf8")));
      }
    } finally {
      if (before === undefined) delete process.env.DEVELOPER_DIR;
      else process.env.DEVELOPER_DIR = before;
    }
  });

  test("a Metal vertex blob is built for the layouts the import's [SkVertex] structs give", async () => {
    const c = await compile(join(FIXTURES, "scene.slang"));
    const { structs } = defineShader(c.descriptor);
    for (const name of ["Vertex", "Instance"]) {
      expect(vertexBufferLayout(c.reflection.structs[name]!)).toEqual(structs[name]!.vertexLayout());
    }
  });

  test.skipIf(!metalBuilds)(
    "a set built for Metal has a vertex blob for the buffers its [SkVertex] parameters give, and none for workgroup memory",
    async () => {
      const metal = (file: string, asked = false) => {
        const key = shaderKey(join(file, ".."), file);
        return compileGpuShader(
          compiler!,
          { file, source: lf(readFileSync(file, "utf8")), sourceName: `${key}.slang`, key },
          { backends: ["metallib"], asked },
        );
      };
      const c = await metal(join(FIXTURES, "scene.slang"));
      expect(c.advisories).toEqual([]);
      expect(c.reflection.header.targets).toEqual(["metallib"]);
      expect(Object.keys(c.reflection.header.facts ?? {})).toEqual(["metallib"]);
      // The layouts an app passes: what the import's structs give.
      const { structs } = defineShader(c.descriptor);
      const buffers = [structs.Vertex!.vertexLayout(), structs.Instance!.vertexLayout()];
      expect(c.reflection.blobs.map((b) => [b.entryPoint, b.pipeline, b.function, b.file])).toEqual([
        ["vertexMain", { buffers, points: false }, "vertexMain", "scene.vertexMain.metallib"],
        ["fragmentMain", {}, "fragmentMain", "scene.fragmentMain.metallib"],
      ]);
      for (const b of c.blobs) expect(new TextDecoder().decode(b.code.slice(0, 4))).toBe("MTLB");

      // Workgroup memory is the shader's own business: said only when metallibs were asked for.
      for (const asked of [false, true]) {
        const compute = await metal(join(FIXTURES, "layout.slang"), asked);
        expect(compute.reflection.blobs).toEqual([]);
        expect(compute.advisories).toHaveLength(asked ? 1 : 0);
      }

      const named = await metal(
        write(
          join(scratch, "main.slang"),
          'import sk.gpu;\n[SkShader("fragment")] float4 main(float4 p : SV_Position) : SV_Target { return p; }\n',
        ),
      );
      const [blob] = named.reflection.blobs;
      expect(blob?.entryPoint).toBe("main");
      expect(blob?.function).not.toBe("main");
    },
  );

  /** A vertex stage writing two varyings, and fragment stages that read both, the first and the position (twice), or only the first. */
  const paired = () =>
    write(
      join(scratch, "paired.slang"),
      [
        "import sk.gpu;",
        "struct VOut { float4 position : SV_Position; float4 color; float2 uv; };",
        "struct Shaded { float4 position : SV_Position; float4 color; };",
        '[SkShader("vertex")] VOut v(float4 p : POSITION) { VOut o; o.position = p; o.color = p; o.uv = p.xy; return o; }',
        '[SkShader("fragment")] float4 full(VOut i) : SV_Target { return i.color * i.uv.x; }',
        '[SkShader("fragment")] float4 shaded(Shaded i) : SV_Target { return i.color * i.position.x; }',
        '[SkShader("fragment")] float4 first(float4 color) : SV_Target { return color; }',
        '[SkShader("fragment")] float4 shadedToo(Shaded i) : SV_Target { return i.color.bgra * i.position.y; }',
      ].join("\n"),
    );
  const dxil = (file: string, asked = false) => {
    const key = shaderKey(join(file, ".."), file);
    return compileGpuShader(
      compiler!,
      { file, source: lf(readFileSync(file, "utf8")), sourceName: `${key}.slang`, key },
      { backends: ["dxil"], asked },
    );
  };

  test.skipIf(!dxilBuilds)(
    "a set built for DXIL has a vertex blob for each set of locations a fragment stage reads, each distinct blob stored once",
    async () => {
      const c = await dxil(paired());
      expect(c.advisories).toEqual([]);
      expect(c.reflection.header.targets).toEqual(["dxil"]);
      const listed = c.reflection.blobs.map((b) => [b.entryPoint, b.pipeline, b.file]);
      const at60 = c.reflection.blobs.filter((b) => b.shaderModel === "6.0");
      expect(at60.map((b) => [b.entryPoint, b.pipeline, b.file])).toEqual([
        ["v", { fragmentInputs: [0, 1] }, "paired.v.dxil"],
        ["v", { fragmentInputs: [0] }, "paired.v.1.dxil"],
        ["v", { fragmentInputs: null }, "paired.v.dxil"],
        ["full", {}, "paired.full.dxil"],
        ["shaded", {}, "paired.shaded.dxil"],
        ["first", {}, "paired.first.dxil"],
        ["shadedToo", {}, "paired.shadedToo.dxil"],
      ]);
      expect(c.blobs.map((b) => b.file)).toEqual([...new Set(listed.map(([, , file]) => file as string))]);
      for (const b of c.blobs) {
        expect(new TextDecoder().decode(b.code.slice(0, 4))).toBe("DXBC");
        expect(unsignedDxil(b.code)).toBe(false);
      }
      const zeroed = c.blobs[0]!.code.slice();
      zeroed.fill(0, 4, 20);
      expect(unsignedDxil(zeroed)).toBe(true);
    },
  );

  test.skipIf(!dxilBuilds || !shaderModels)(
    "DXIL comes at shader models 5.1, 6.0 and 6.5, and only at those a device with the set's features can run",
    async () => {
      const fxc = process.platform === "win32";
      const c = await dxil(paired());
      const models = (entry: string) =>
        c.reflection.blobs.filter((b) => b.entryPoint === entry).map((b) => [b.shaderModel, b.file]);
      expect(models("full")).toEqual([
        ["6.0", "paired.full.dxil"],
        ...(fxc ? [["5.1", "paired.full.sm51.dxil"]] : []),
        ["6.5", "paired.full.sm65.dxil"],
      ]);
      expect(c.reflection.blobs.every((b) => b.shaderModel)).toBe(true);
      const facts = c.reflection.header.facts!.dxil!;
      expect(facts["shader-model"]).toBeUndefined();
      expect(facts.arguments).toBeArray();
      if (fxc) expect(facts["fxc-flags"]).toBeArray();

      const waves = write(
        join(scratch, "waves.slang"),
        "import sk.gpu;\nstruct Out { RWStructuredBuffer<uint> values; };\nParameterBlock<Out> o;\n" +
          '[SkShader("compute")] [SkWorkgroup(64)]\n' +
          "void main(uint3 id : SV_DispatchThreadID) { o.values[id.x] = WaveActiveSum(id.x); }\n",
      );
      const w = await dxil(waves);
      expect(w.reflection.blobs.map((b) => b.shaderModel)).toEqual(["6.0", "6.5"]);
    },
  );

  test.skipIf(process.platform === "darwin")(
    "without DXC a Windows build has only FXC's 5.1 blobs, an advisory only when DXIL was asked for, and still builds",
    async () => {
      const fxc = shaderModels && process.platform === "win32";
      const before = process.env.REDSLANG_DXC;
      process.env.REDSLANG_DXC = join(scratch, "no-dxcompiler");
      try {
        for (const asked of [false, true]) {
          const c = await dxil(paired(), asked);
          expect(c.reflection.blobs.length > 0).toBe(fxc);
          expect(c.reflection.blobs.every((b) => b.shaderModel === "5.1")).toBe(true);
          expect(c.advisories).toHaveLength(asked ? (fxc ? 2 : 1) : 0);
          expect(c.wgsl).toContain("@vertex");
        }
      } finally {
        if (before === undefined) delete process.env.REDSLANG_DXC;
        else process.env.REDSLANG_DXC = before;
      }
    },
  );

  test.skipIf(!dxilBuilds || !shaderModels)(
    "background blobs join a set after it is written, and the next run has them at once",
    async () => {
      const names = ["LOCALAPPDATA", "XDG_CACHE_HOME"] as const;
      const before = names.map((n) => process.env[n]);
      for (const n of names) process.env[n] = join(scratch, "cache");
      try {
        const appRoot = join(scratch, "background");
        const file = write(join(appRoot, "tint.slang"), readFileSync(paired(), "utf8"));
        const run = async (out: string) => {
          const outDir = join(appRoot, out);
          await slangImport({ appRoot, outDir, compiler: compiler!, background: ["dxil"] }, file);
          return () => JSON.parse(readFileSync(join(outDir, "tint.json"), "utf8")) as SetReflection;
        };
        const built = async (set: () => SetReflection) => {
          expect(set().blobs).toEqual([]);
          for (let i = 0; i < 300 && !set().blobs.length; i++) await Bun.sleep(50);
        };
        const first = await run("first");
        await built(first);
        const { blobs } = first();
        expect(new Set(blobs.map((b) => b.entryPoint))).toEqual(new Set(["v", "full", "shaded", "first", "shadedToo"]));
        for (const b of blobs) {
          const code = readFileSync(join(appRoot, "first", b.file));
          expect(new Bun.CryptoHasher("sha256").update(code).digest("hex")).toBe(b.sha256);
        }
        const second = await run("second");
        expect(second()).toEqual(first());

        // An edit is a new shader: it runs from its WGSL until its own blobs are built.
        write(file, readFileSync(file, "utf8").replace("i.color * i.uv.x", "i.color * i.uv.y"));
        const edited = await run("second");
        await built(edited);
        expect(edited().blobs.find((b) => b.entryPoint === "full")!.sha256).not.toBe(
          blobs.find((b) => b.entryPoint === "full")!.sha256,
        );
      } finally {
        for (const [i, n] of names.entries()) {
          const value = before[i];
          if (value === undefined) delete process.env[n];
          else process.env[n] = value;
        }
      }
    },
    30_000,
  );

  test("a full cache drops the translations unused for longest", () => {
    const dir = join(scratch, "full-cache");
    for (const [i, name] of ["old", "older", "new"].entries()) {
      const path = write(join(dir, name), "x".repeat(100));
      const used = new Date(Date.UTC(2020, 0, [2, 1, 3][i]!));
      utimesSync(path, used, used);
    }
    prune(dir, 250);
    expect(readdirSync(dir).sort()).toEqual(["new", "old"]);
  });

  test("an entry point whose interface sk misreads against what redslangc reports gets no blobs", async () => {
    const c = await compile(join(FIXTURES, "scene.slang"));
    const fragment = c.reflection.entryPoints.find((e) => e.stage === "fragment")!;
    const reported = (over: Record<string, unknown>) => ({
      name: fragment.name,
      stage: "fragment",
      "workgroup-size": null,
      "input-locations": fragment.interface.inputs.flatMap((v) => ("location" in v ? [v.location] : [])).reverse(),
      ...over,
    });
    expect(interfaceDisagreement(fragment, reported({}))).toBeNull();
    expect(interfaceDisagreement(fragment, reported({ "input-locations": [0, 7] }))).not.toBeNull();
    expect(interfaceDisagreement(fragment, reported({ stage: "vertex" }))).not.toBeNull();
    expect(interfaceDisagreement(fragment, reported({ "workgroup-size": [1, 1, 1] }))).not.toBeNull();
    expect(interfaceDisagreement(undefined, reported({}))).not.toBeNull();
    const layout = await compile(join(FIXTURES, "layout.slang"));
    const compute = layout.reflection.entryPoints[0]!;
    const size = { name: compute.name, stage: "compute", "workgroup-size": compute.workgroupSize };
    expect(interfaceDisagreement(compute, size)).toBeNull();
    expect(interfaceDisagreement(compute, { ...size, "workgroup-size": [4, 4, 2] })).not.toBeNull();
  });

  test("Slang compiles the workgroup size and the texel format the attributes name", async () => {
    const c = await compile(join(FIXTURES, "layout.slang"));
    expect(c.reflection.entryPoints[0]!.workgroupSize).toEqual([4, 4, 1]);
    expect(c.wgsl).toContain("@workgroup_size(4, 4, 1)");
    const sim = c.reflection.groups.find((g) => g.name === "sim")!;
    const formats = sim.entries.flatMap((e) => ("storageTexture" in e.layout ? [e.layout.storageTexture] : []));
    expect(formats.map((f) => [f.format, f.access])).toEqual([
      ["rgba8unorm", "write-only"],
      ["r32float", "read-write"],
    ]);
    expect(c.wgsl).toContain("texture_storage_2d<rgba8unorm, write>");
    expect(c.wgsl).toContain("texture_storage_2d<r32float, read_write>");
  });

  test("a vertex struct's shader locations follow the parameters before it", async () => {
    const c = await compile(join(FIXTURES, "scene.slang"));
    expect(c.reflection.structs.Vertex!.locations).toEqual({ position: 0, color: 1 });
    expect(c.reflection.structs.Instance!.locations).toEqual({ offset: 2, scale: 3 });
  });

  test("a texture's sample type and a sampler's type follow the declaration", async () => {
    const file = write(
      join(scratch, "sampling.slang"),
      [
        "import sk.gpu;",
        "struct Maps { [SkUnfilterable] Texture2D<float> heights; Texture2D<float4> albedo; SamplerState linear;",
        "  DepthTexture2D shadow; SamplerComparisonState compare; Texture2D<uint> ids; RWStructuredBuffer<float> out;",
        "  [SkNonFiltering] SamplerState nearest; Texture2D<float4> unused; DepthTexture2D depth; };",
        "ParameterBlock<Maps> maps;",
        '[SkShader("compute")] [SkWorkgroup(1)] void read(uint3 id : SV_DispatchThreadID) {',
        "  maps.out[0] = maps.heights.Load(int3(0, 0, 0)) + float(maps.ids.Load(int3(0, 0, 0))) +",
        "    maps.depth.Load(int3(0, 0, 0));",
        "}",
        '[SkShader("fragment")] float4 shade(float4 p : SV_Position) : SV_Target {',
        "  return maps.albedo.Sample(maps.linear, p.xy) * maps.shadow.SampleCmp(maps.compare, p.xy, 0.5);",
        "}",
      ].join("\n"),
    );
    const c = await compile(file);
    const layouts = Object.fromEntries(c.reflection.groups[0]!.entries.map((e) => [e.name, e.layout]));
    expect(layouts.heights).toEqual({
      texture: { sampleType: "unfilterable-float", viewDimension: "2d", multisampled: false },
    });
    expect(layouts.albedo).toEqual({ texture: { sampleType: "float", viewDimension: "2d", multisampled: false } });
    expect(layouts.linear).toEqual({ sampler: { type: "filtering" } });
    expect(layouts.shadow).toEqual({ texture: { sampleType: "depth", viewDimension: "2d", multisampled: false } });
    expect(layouts.compare).toEqual({ sampler: { type: "comparison" } });
    expect(layouts.ids).toEqual({ texture: { sampleType: "uint", viewDimension: "2d", multisampled: false } });
    expect(layouts.nearest).toEqual({ sampler: { type: "non-filtering" } });
    expect(layouts.unused).toEqual({ texture: { sampleType: "float", viewDimension: "2d", multisampled: false } });
    expect(layouts.depth).toEqual({ texture: { sampleType: "depth", viewDimension: "2d", multisampled: false } });
  });

  test("a field declared through an alias binds as the type it names, used or not", async () => {
    const shader = (body: string) =>
      "import sk.gpu;\ntypedef SamplerComparisonState Compare;\ntypealias Shadow = DepthTexture2D;\n" +
      "struct M { Compare c; Shadow d; RWStructuredBuffer<float> out; };\nParameterBlock<M> m;\n" +
      `[SkShader("fragment")] float4 f(float4 p : SV_Position) : SV_Target { ${body} }\n`;
    const used = await compile(
      write(join(scratch, "alias-used.slang"), shader("return m.d.SampleCmp(m.c, p.xy, 0.5);")),
    );
    const unused = await compile(write(join(scratch, "alias-unused.slang"), shader("m.out[0] = 1; return 0;")));
    expect(unused.reflection.groups).toEqual(used.reflection.groups);
    expect(used.reflection.groups[0]!.entries[0]!.layout).toEqual({ sampler: { type: "comparison" } });
  });

  test("an entry point the preprocessor leaves out is not compiled", async () => {
    const c = await compile(
      write(
        join(scratch, "disabled.slang"),
        "import sk.gpu;\nstruct S { RWStructuredBuffer<float> out; };\nParameterBlock<S> s;\n" +
          '[SkShader("compute")] [SkWorkgroup(1)] void a() { s.out[0] = 1; }\n#if 0\n' +
          '[SkShader("compute")] [SkWorkgroup(1)] void b() { s.out[0] = 2; }\n#else\n' +
          '[SkShader("compute")] [SkWorkgroup(2)] void b() { s.out[0] = 3; }\n#endif\n' +
          '[shader("compute")] [numthreads(4, 2)] void c() { s.out[0] = 4; }\n' +
          '[SkShader("compute")] void d() { s.out[0] = 5; }\n',
      ),
    );
    // Slang's own attributes are sk's; a compute function without a workgroup size runs one invocation a workgroup.
    expect(c.reflection.entryPoints.map((e) => [e.name, e.workgroupSize])).toEqual([
      ["a", [1, 1, 1]],
      ["b", [2, 1, 1]],
      ["c", [4, 2, 1]],
      ["d", [1, 1, 1]],
    ]);
  });

  test("a vertex struct puts each field at an offset WebGPU takes", async () => {
    const c = await compile(
      write(
        join(scratch, "vertex.slang"),
        "import sk.gpu;\n[SkVertex] struct V { [SkNormalized] float2 uv; [SkNormalized] float4 color; half2 h; };\n" +
          '[SkShader("vertex")] float4 v(V i) : SV_Position { return i.color * i.uv.x * float(i.h.x); }\n',
      ),
    );
    const v = c.reflection.structs.V!;
    expect(v.fields.map(([name, , offset]) => [name, offset])).toEqual([
      ["uv", 0],
      ["color", 4],
      ["h", 8],
    ]);
    expect(v.size).toBe(12);
  });

  test("a binding used against its declaration is refused at the field", async () => {
    const shader = (fields: string[], body: string) =>
      `import sk.gpu;\nstruct M {\n${fields.join("\n")}\n};\nParameterBlock<M> m;\n` +
      `[SkShader("fragment")] float4 f(float4 p : SV_Position) : SV_Target { ${body} }\n`;
    const lines = async (fields: string[], body: string) => (await refusal(shader(fields, body))).map(([line]) => line);
    expect(
      await lines(["SamplerState s;", "[SkUnfilterable] DepthTexture2D d;"], "return m.d.Load(int3(0, 0, 0));"),
    ).toEqual([4]);
    expect(
      await lines(["SamplerComparisonState c;", "Texture2D<float> d;"], "return m.d.SampleCmp(m.c, p.xy, 0.5);"),
    ).toEqual([4]);
    expect(
      await lines(["SamplerState s;", "[SkUnfilterable] Texture2D<float> h;"], "return m.h.Sample(m.s, p.xy);"),
    ).toEqual([4]);
    expect(await lines(["float4 tint;", "RWTexture2D<float4> image;"], "return m.tint;")).toEqual([4]);
    expect(
      await lines(
        ["float4 tint;", '[SkFormat("rgba16float")] RWTexture2D<float4> image;'],
        "return m.image[uint2(0)];",
      ),
    ).toEqual([4]);
  });

  test("a buffer of atomics is laid out, wherever the atomic stands in its element", async () => {
    const file =
      "import sk.gpu;\nstruct Node { Atomic<int> mass; int stamp; };\n" +
      "struct M { RWStructuredBuffer<Node> cells; RWStructuredBuffer<Atomic<uint>> counts; };\nParameterBlock<M> m;\n" +
      '[SkShader("compute")] [SkWorkgroup(64)] void f(uint3 id : SV_DispatchThreadID) { m.cells[id.x].mass.add(1); m.counts[id.x].add(1); }\n';
    const built = await compile(write(join(scratch, "atomics.slang"), file));
    expect(built.reflection.structs.Node?.size).toBe(8);
  });

  test("an Interlocked call, which WGSL cannot express, is refused at the call", async () => {
    const file =
      "import sk.gpu;\nstruct M { RWStructuredBuffer<uint> counts; };\nParameterBlock<M> m;\n" +
      '[SkShader("compute")] [SkWorkgroup(64)]\nvoid f(uint3 id : SV_DispatchThreadID)\n{\n  uint before;\n' +
      "  InterlockedAdd(m.counts[0], 1, before);\n}\n";
    expect(await refusal(file)).toEqual([[8, 3]]);
    await expect(compile(join(scratch, "refused.slang"), file)).rejects.toThrow(/Atomic<uint>.*\.add\(/s);
  });

  test("an acceleration structure and arrays of textures and samplers bind with the features they need", async () => {
    const rays = await compile(join(FIXTURES, "rays.slang"));
    expect(rays.reflection.groups[0]!.entries[0]).toMatchObject({
      name: "world",
      layout: { accelerationStructure: {} },
    });
    expect(rays.reflection.features).toEqual(["wgpu-ray-query"]);
    expect(rays.dts).toContain('readonly "scene": { readonly "world": "tlas" }');
    const atlas = await compile(join(FIXTURES, "atlas.slang"));
    expect(atlas.reflection.groups[0]!.entries.map((e) => [e.name, e.count])).toEqual([
      ["pages", 3],
      ["samplers", 2],
      ["red", undefined],
    ]);
    expect(atlas.reflection.features).toEqual([
      "wgpu-sampled-texture-and-storage-buffer-array-non-uniform-indexing",
      "wgpu-texture-binding-array",
    ]);
    const uniform = await compile(
      write(
        join(scratch, "uniform-array.slang"),
        readFileSync(join(FIXTURES, "atlas.slang"), "utf8").replace("[2 - id.x]", "[1]").replace("[id.x % 2]", "[0]"),
      ),
    );
    expect(uniform.reflection.features).toEqual(["wgpu-texture-binding-array"]);
    const unused = await compile(
      write(
        join(scratch, "unused-tlas.slang"),
        "import sk.gpu;\nstruct S { RaytracingAccelerationStructure world; RWStructuredBuffer<float> out; };\n" +
          'ParameterBlock<S> s;\n[SkShader("compute")] [SkWorkgroup(1)] void f() { s.out[0] = 1; }\n',
      ),
    );
    expect(unused.reflection.features).toEqual(["wgpu-ray-query"]);
  });

  test("a binding array beside uniform data in one group, which wgpu refuses, is refused at the array", async () => {
    const shared =
      "import sk.gpu;\nstruct M {\n  Texture2D<float4> pages[2];\n  float gain;\n  RWStructuredBuffer<float4> out; };\n" +
      "ParameterBlock<M> m;\n" +
      '[SkShader("compute")] [SkWorkgroup(1)] void f() { m.out[0] = m.pages[1].Load(int3(0)) * m.gain; }\n';
    expect((await refusal(shared)).map(([line]) => line)).toEqual([3]);
    const apart =
      "import sk.gpu;\nstruct M {\n  Texture2D<float4> pages[2];\n  RWStructuredBuffer<float4> out; };\n" +
      "struct P { float gain; };\nParameterBlock<M> m;\nParameterBlock<P> p;\n" +
      '[SkShader("compute")] [SkWorkgroup(1)] void f() { m.out[0] = m.pages[1].Load(int3(0)) * p.gain; }\n';
    expect(await compile(write(join(scratch, "apart.slang"), apart))).toBeDefined();
  });

  test("[SkFeature] adds a feature the build cannot tell, and an array without a size is refused", async () => {
    const featured = await compile(
      write(
        join(scratch, "featured.slang"),
        "import sk.gpu;\nstruct M { RWStructuredBuffer<float> out; };\nParameterBlock<M> m;\n" +
          '[SkFeature("float32-filterable")] [SkShader("compute")] [SkWorkgroup(1)] void f() { m.out[0] = 1; }\n',
      ),
    );
    expect(featured.reflection.features).toEqual(["float32-filterable"]);
    const misspelt =
      "import sk.gpu;\nstruct M { RWStructuredBuffer<float> out; };\nParameterBlock<M> m;\n" +
      '[SkFeature("float32-filtrable")] [SkShader("compute")] [SkWorkgroup(1)] void f() { m.out[0] = 1; }\n';
    expect((await refusal(misspelt)).map(([line]) => line)).toEqual([4]);
    const unsized =
      "import sk.gpu;\nstruct M {\n  Texture2D<float4> pages[];\n  RWStructuredBuffer<float4> out; };\nParameterBlock<M> m;\n" +
      '[SkShader("compute")] [SkWorkgroup(1)] void f() { m.out[0] = m.pages[0].Load(int3(0)); }\n';
    expect((await refusal(unsized)).map(([line]) => line)).toEqual([3]);
  });

  test("WGSL that naga refuses fails the compile", async () => {
    const file =
      "import sk.gpu;\nstruct M { RWStructuredBuffer<float> out; };\nParameterBlock<M> m;\n" +
      'float missing(float x) { __target_switch { case wgsl: __intrinsic_asm "doesNotExist($0)"; } }\n' +
      '[SkShader("compute")] [SkWorkgroup(1)] void f() { m.out[0] = missing(1.0); }\n';
    expect(await refusal(file)).toHaveLength(1);
  });

  test("naga's refusals, capabilities no offered feature grants and other codegen errors are told apart", async () => {
    const check = (wgsl: string) => nagaCheck(compiler!, wgsl, { groups: [] } as unknown as SetReflection);
    const main = "@compute @workgroup_size(1) fn main() { var x: f64 = 1.0lf; }";
    expect(await check(main)).toContainKey("refused");
    expect(await check(`enable wgpu_f64;\n${main}`)).toContainKey("unsupported");
    const unbound = await check(
      "enable subgroups;\n@group(0) @binding(0) var<storage, read_write> o: array<u32>;\n" +
        "@compute @workgroup_size(1) fn main() { o[0] = 1u; }",
    );
    expect(unbound).toContainKey("unvalidated");
    expect("needs" in unbound && unbound.needs.features).toEqual(["subgroups"]);
  });

  test("the features [SkFeature] takes are those the host offers to JS", () => {
    const lib = readFileSync(join(import.meta.dir, "../../../vendor/redjs/redjs/webgpu/src/lib.rs"), "utf8");
    const table = lib.slice(lib.indexOf("const WEB_FEATURES"), lib.indexOf("];", lib.indexOf("const WEB_FEATURES")));
    expect(new Set([...table.matchAll(/"([a-z0-9-]+)"/g)].map((m) => m[1]!))).toEqual(new Set(GPU_FEATURES));
  });

  test("bind groups over WebGPU's default per-stage limits are refused at the binding that goes over", async () => {
    const textures = Array.from({ length: 17 }, (_, i) => `Texture2D<float4> t${i};`);
    const file = `import sk.gpu;\nstruct M {\n${textures.join("\n")}\n};\nParameterBlock<M> m;\n[SkShader("fragment")] float4 f() : SV_Target { return 0; }\n`;
    expect((await refusal(file)).map(([line]) => line)).toEqual([19]);
    const sixteen = file.replace("Texture2D<float4> t16;\n", "");
    expect(await compile(write(join(scratch, "sixteen.slang"), sixteen))).toBeDefined();
  });

  test("a block shared through a module gets the same layout in every shader, used or not", async () => {
    const dir = join(scratch, "shared");
    write(
      join(dir, "lib", "frame.slang"),
      [
        "import sk.gpu;",
        "struct Light { float3 direction; float power; };",
        "struct Frame { float4 tint; Texture2D<float4> pattern; SamplerState linear; ConstantBuffer<Light> light;",
        "  SamplerComparisonState compare; DepthTexture2D depth; RWStructuredBuffer<float> out; };",
      ].join("\n"),
    );
    const head = "import sk.gpu;\nimport lib.frame;\nParameterBlock<Frame> frame;\n";
    const both = write(
      join(dir, "both.slang"),
      head +
        '[SkShader("vertex")] float4 v(float4 p : POSITION) : SV_Position { return p * frame.tint; }\n' +
        '[SkShader("fragment")] float4 f(float4 p : SV_Position) : SV_Target {\n' +
        "  frame.out[0] = frame.depth.SampleCmp(frame.compare, p.xy, 0.5);\n" +
        "  return frame.pattern.Sample(frame.linear, p.xy) * frame.tint; }\n",
    );
    const one = write(
      join(dir, "one.slang"),
      head + '[SkShader("fragment")] float4 f(float4 p : SV_Position) : SV_Target { return frame.tint; }\n',
    );
    const loads = write(
      join(dir, "loads.slang"),
      head + '[SkShader("fragment")] float4 f() : SV_Target { return frame.pattern.Load(int3(0, 0, 0)); }\n',
    );
    const a = await compile(both);
    const b = await compile(one);
    const c = await compile(loads);
    expect(b.reflection.groups).toEqual(a.reflection.groups);
    expect(c.reflection.groups).toEqual(a.reflection.groups);
    expect(b.reflection.structs).toEqual(a.reflection.structs);
    expect(b.descriptor.bindGroups).toEqual(a.descriptor.bindGroups);
    expect(b.reflection.entryPoints[0]!.bindings).toEqual([{ group: 0, binding: 0 }]);
    const sizes = Object.fromEntries(
      b.reflection.groups[0]!.entries.flatMap((e) =>
        "buffer" in e.layout ? [[e.name, e.layout.buffer.minBindingSize]] : [],
      ),
    );
    expect(sizes).toEqual({ frame: 16, light: 16, out: 4 });
    expect(b.reflection.structs.Light!.fields.map(([name]) => name)).toEqual(["direction", "power"]);
  });

  test("the uniform data of a block binds by the block's name, however many fields it has", async () => {
    const shader = (fields: string) =>
      `import sk.gpu;\nstruct Frame { ${fields} };\nParameterBlock<Frame> frame;\n` +
      '[SkShader("fragment")] float4 f() : SV_Target { return frame.tint; }\n';
    const one = await compile(write(join(scratch, "data1.slang"), shader("float4 tint;")));
    const two = await compile(write(join(scratch, "data2.slang"), shader("float4 tint; float scale;")));
    expect(one.descriptor.bindGroups).toEqual({ frame: ["frame"] });
    expect(two.descriptor.bindGroups).toEqual({ frame: ["frame"] });
  });

  test("[SkDynamic] on plain data makes the block's uniform buffer dynamic", async () => {
    const shader = (fields: string) =>
      `import sk.gpu;\nstruct Frame { ${fields} };\nParameterBlock<Frame> frame;\n` +
      '[SkShader("fragment")] float4 f() : SV_Target { return frame.tint; }\n';
    const c = await compile(write(join(scratch, "dynamic.slang"), shader("[SkDynamic] float4 tint;")));
    expect(c.reflection.groups[0]!.entries[0]!.layout).toEqual({
      buffer: { type: "uniform", hasDynamicOffset: true, minBindingSize: 16 },
    });
    expect(await refusal(shader("float4 tint;\n[SkDynamic] float scale;"))).toEqual([[3, 19]]);
  });

  test("a diagnostic beside sk's attributes points at the column as written", async () => {
    const line = '[SkShader("compute")] [SkWorkgroup(8)] void simulate() { nothing(); }';
    expect(await refusal(`import sk.gpu;\n${line}\n`)).toEqual([[2, line.indexOf("nothing") + 1]]);
  });

  test("what a window.gpu shader cannot declare is refused at its line", async () => {
    const entry = '[SkShader("compute")] [SkWorkgroup(1)] void f() { g[0].x += 1; }';
    expect((await refusal(`import sk.gpu;\nstruct G { uint x; };\nRWStructuredBuffer<G> g;\n${entry}\n`))[0]?.[0]).toBe(
      3,
    );
    expect(
      (
        await refusal(
          `import sk.gpu;\nuniform float4 tint;\n[SkShader("fragment")] float4 f() : SV_Target { return tint; }\n`,
        )
      )[0]?.[0],
    ).toBe(2);
    const flags =
      "import sk.gpu;\nstruct A { uint on; };\nstruct S { float a;\n bool on; };\nParameterBlock<A> a;\nParameterBlock<S> s;\n" +
      '[SkShader("fragment")] float4 f() : SV_Target { return s.on ? s.a + a.on : 0; }\n';
    expect((await refusal(flags))[0]?.[0]).toBe(4);
    const rowMajor =
      "import sk.gpu;\nstruct F {\n  row_major float4x4 m; };\nParameterBlock<F> f;\n" +
      '[SkShader("vertex")] float4 v(float4 p : POSITION) : SV_Position { return mul(f.m, p); }\n';
    expect((await refusal(rowMajor))[0]?.[0]).toBe(3);
    const uniformParameter =
      'import sk.gpu;\n[SkShader("fragment")]\nfloat4 f(float4 p : SV_Position,\n  uniform float4 tint) : SV_Target { return tint; }\n';
    expect((await refusal(uniformParameter))[0]?.[0]).toBe(4);
  });

  test("a pass's fields are bind group 0, named after it, before the blocks the file declares", async () => {
    const pass = await compile(join(FIXTURES, "pass.slang"));
    expect(pass.reflection.groups.map((g) => [g.name, g.group])).toEqual([
      ["bloom", 0],
      ["frame", 1],
    ]);
    expect(pass.descriptor.pass).toEqual({
      kind: "fullscreen",
      group: "bloom",
      vertex: "bloomVertex",
      fragment: "bloomFragment",
    });
  });

  test("a compute pass exposes the kernel and its buffer writers", async () => {
    const kernel = await compile(join(FIXTURES, "kernel.slang"));
    expect(kernel.descriptor.pass).toEqual({
      kind: "compute",
      group: "life",
      entryPoint: "lifeKernel",
      workgroupSize: [8, 8, 1],
    });
    // The buffers that hold a struct, where bindGroup takes a writer of it; arrays of numbers take none.
    expect(kernel.descriptor.bufferStructs).toEqual({ life: { life: "Life", rule: "Rule" } });
    // What a dev host compares with the set it reads, so an older import does not load a newer set.
    expect(kernel.descriptor.revision).toBe(kernel.reflection.header.sourceSha256);
    expect(kernel.dts).toContain('readonly "life": { readonly "life": "Life"; readonly "rule": "Rule" };');
  });

  test("a struct bound as both uniform and storage needs both usages", async () => {
    const twice = await compile(
      write(
        join(scratch, "twice.slang"),
        "import sk.gpu;\nstruct Data { float4 v; };\nstruct S { ConstantBuffer<Data> u; StructuredBuffer<Data> s; };\n" +
          'ParameterBlock<S> b;\n[SkShader("fragment")] float4 f() : SV_Target { return b.u.v + b.s[0].v; }\n',
      ),
    );
    expect(twice.descriptor.structs.Data?.bound).toEqual(["storage", "uniform"]);
  });

  test("a pass without fields leaves group zero to the first block", async () => {
    const bare = await compile(
      write(
        join(scratch, "bare.slang"),
        "import sk.gpu;\nstruct F { float4 tint; };\nParameterBlock<F> bare;\n" +
          "struct Bare : IFullscreenPass { float4 shade(PassInput i) { return bare.tint; } };\n",
      ),
    );
    expect(bare.reflection.groups.map((g) => [g.name, g.group])).toEqual([["bare", 0]]);
    expect(bare.descriptor.pass).toMatchObject({ group: null });
  });

  test("fields and locals can share names with generated entry points", async () => {
    const fields = await compile(
      write(
        join(scratch, "fields.slang"),
        "import sk.gpu;\nstruct P : IFullscreenPass\n{\n  float4 pFragment;\n" +
          "  float4 shade(PassInput i) { float4 pVertex = pFragment; return pVertex; }\n};\n",
      ),
    );
    expect(fields.descriptor.pass).toMatchObject({ vertex: "pVertex", fragment: "pFragment" });
  });

  test("the hints of a field become the defaults its struct's writer starts from", async () => {
    const shader = defineShader((await compile(join(FIXTURES, "pass.slang"))).descriptor);
    const bloom = new DataView(shader.structs.Bloom!.writer().buffer);
    const glow = [0, 1, 2, 3].map((i) => bloom.getFloat32(16 + 4 * i, true));
    expect([bloom.getFloat32(0, true), ...glow, bloom.getInt32(32, true), bloom.getInt32(36, true)]).toEqual([
      1.5,
      Math.fround(0x7f / 255),
      Math.fround(0xd4 / 255),
      1,
      1,
      2,
      3,
    ]);
    expect(shader.structs.Bloom!.hints.radius).toEqual({ range: [0, 4], default: [1.5] });
    const rule = new Uint32Array(
      defineShader((await compile(join(FIXTURES, "kernel.slang"))).descriptor).structs.Rule!.writer().buffer,
    );
    expect([...rule.slice(0, 2)]).toEqual([3, 2]);
  });

  const lines = async (source: string) => (await refusal(`import sk.gpu;\n${source}`)).map(([line]) => line);

  test("a kernel needs a workgroup and a fullscreen pass cannot have one", async () => {
    expect(await lines("struct K : IComputeKernel\n{\n  uint w;\n  void run(uint3 id) {}\n};\n")).toEqual([2]);
    expect(
      await lines("[SkWorkgroup(8)]\nstruct P : IFullscreenPass\n{\n  float4 shade(PassInput i) { return 0; }\n};\n"),
    ).toEqual([3]);
  });

  test("pass methods must match their interface", async () => {
    expect(
      await lines("struct P : IFullscreenPass\n{\n  float4 tint;\n  float3 shade(PassInput i) { return 0; }\n};\n"),
    ).toEqual([5]);
    expect(
      await lines("[SkWorkgroup(8)]\nstruct K : IComputeKernel\n{\n  uint w;\n  void run(uint2 id) {}\n};\n"),
    ).toEqual([6]);
  });

  test("a workgroup cannot have a zero dimension", async () => {
    expect(
      await lines("[SkWorkgroup(0)]\nstruct K : IComputeKernel\n{\n  uint w;\n  void run(uint3 id) {}\n};\n"),
    ).toEqual([3]);
  });

  test("pass names must not clash with module declarations", async () => {
    expect(
      await lines(
        "float pVertex() { return 1; }\nstruct P : IFullscreenPass\n{\n  float4 shade(PassInput i) { return pVertex(); }\n};\n",
      ),
    ).toEqual([2]);
    expect(
      await lines(
        "struct F { float4 x; };\nParameterBlock<F> p;\nstruct P : IFullscreenPass\n{\n  float4 tint;\n  float4 shade(PassInput i) { return tint * p.x; }\n};\n",
      ),
    ).toEqual([4]);
  });

  test("a kernel or compute function must fit WebGPU workgroup limits", async () => {
    expect(
      await lines("[SkWorkgroup(64, 64)]\nstruct K : IComputeKernel\n{\n  uint w;\n  void run(uint3 id) {}\n};\n"),
    ).toEqual([3]);
    expect(
      await lines(
        'struct F { uint w; };\nParameterBlock<F> f;\n[SkShader("compute")] [SkWorkgroup(1, 1, 65)]\nvoid g(uint3 id : SV_DispatchThreadID) {}\n',
      ),
    ).toEqual([5]);
  });

  test("generated names and source errors are reported at their original lines", async () => {
    expect(
      await lines(
        "struct FullscreenVarying { float4 p; };\nstruct P : IFullscreenPass\n{\n  float4 shade(PassInput i) { return 0; }\n};\n",
      ),
    ).toEqual([2]);
    expect(
      await lines(
        "#if 0\nstatic const float k = 1;\n#endif\nstruct P : IFullscreenPass\n{\n  float4 t;\n  float4 shade(PassInput i) { return t * nope; }\n};\n",
      ),
    ).toEqual([8]);
  });

  test("a hint that cannot hold for its field is refused at the field", async () => {
    const fields = [
      "[SkColor] float2 a;",
      '[SkDefault("1 2")] float4 b;',
      "[SkRange(2, 1)] float c;",
      '[SkDefault("1.5")] uint d;',
      '[SkDefault("9")] [SkRange(0, 1)] float e;',
      '[SkDefault("1")] Texture2D<float4> t;',
      '[SkDefault("1")] float4x4 m;',
      '[SkDefault("#ff0000")] float4 n;',
      '[SkColor] [SkDefault("#ff000080")] float3 o;',
      "[SkRange(0.5, 4)] int q;",
      '[SkDefault("4294967296")] uint r;',
      '[SkDefault("70000")] half s;',
    ];
    const source =
      `import sk.gpu;\nstruct P : IFullscreenPass\n{\n${fields.join("\n")}\n` +
      "  float4 shade(PassInput i) { return a.x + b + c + d + e + m[0] + n + o.x + q + r + s; }\n};\n";
    expect((await refusal(source)).map(([line]) => line).sort((a, b) => a - b)).toEqual(fields.map((_, i) => i + 4));
  });

  test.skipIf(!dxilBuilds)("a fullscreen pass gets a DX12 vertex blob for what its fragment stage reads", async () => {
    const c = await dxil(join(FIXTURES, "pass.slang"));
    expect(c.advisories).toEqual([]);
    const at60 = c.reflection.blobs.filter((b) => b.shaderModel === "6.0");
    expect(at60.map((b) => [b.entryPoint, b.pipeline])).toEqual([
      ["bloomVertex", { fragmentInputs: [0] }],
      ["bloomVertex", { fragmentInputs: null }],
      ["bloomFragment", {}],
    ]);
  });

  test.skipIf(!metalBuilds)("a fullscreen pass gets a Metal vertex blob for no vertex buffers", async () => {
    const file = join(FIXTURES, "pass.slang");
    const key = shaderKey(join(file, ".."), file);
    const c = await compileGpuShader(
      compiler!,
      { file, source: lf(readFileSync(file, "utf8")), sourceName: `${key}.slang`, key },
      { backends: ["metallib"] },
    );
    expect(c.reflection.blobs.map((b) => [b.entryPoint, b.pipeline])).toEqual([
      ["bloomVertex", { buffers: [], points: false }],
      ["bloomFragment", {}],
    ]);
  });
});

test("a first read is checked even when the importer has no watcher", async () => {
  const part = write(join(scratch, "first-read.h"), "one");
  const inputs = new ShaderInputs(undefined);
  const out = await inputs.run(async () => {
    const text = readFileSync(part, "utf8");
    if (text === "one") write(part, "two");
    return { text, dependencies: [part], probed: [] };
  });
  expect(out.text).toBe("two");
  expect(new ShaderInputs(inputs).unchanged).toBe(true);
  write(part, "three");
  expect(new ShaderInputs(inputs).unchanged).toBe(false);
});

describe.skipIf(!compiler)("importing a .slang file", () => {
  test("watches the files Slang selected and earlier missing paths", async () => {
    const dir = join(scratch, "lookup");
    const header = write(join(dir, "lib", "k.h"), "#define K 2.0\n");
    const src = write(
      join(dir, "lib", "mid.slang"),
      '#include "k.h"\nimport pal_x;\npublic float shade(){return K * tint();}\n',
    );
    const root = write(join(dir, "pal_x.slang"), "public float tint(){return 1.0;}");
    const file = write(
      join(dir, "s.slang"),
      'import sk.gpu;\nimport lib.mid;\n[SkShader("compute")] [SkWorkgroup(1)] void f() { float a = shade(); }\n',
    );
    const watched = new Set<string>();
    await slangImport(
      { appRoot: dir, outDir: join(dir, "out"), compiler: compiler!, depends: (p) => watched.add(p) },
      file,
    );
    for (const path of [src, root, header, join(dir, "lib", "pal_x.slang")]) expect(watched.has(path)).toBe(true);
  });

  test("rebuilds when a module it imports changes, and names that module to the watcher", async () => {
    const dir = join(scratch, "import");
    const helper = write(join(dir, "lib", "palette.slang"), "float4 tint() { return 1; }\n");
    const file = write(
      join(dir, "fill.slang"),
      'import sk.gpu;\nimport lib.palette;\nstruct S { RWStructuredBuffer<float4> out; };\nParameterBlock<S> s;\n[SkShader("compute")] [SkWorkgroup(1)] void f() { s.out[0] = tint(); }\n',
    );
    const depends: string[] = [];
    const options = {
      appRoot: dir,
      outDir: join(dir, "out"),
      compiler: compiler!,
      depends: (f: string) => depends.push(f),
    };
    await slangImport(options, file);
    const set = () => JSON.parse(readFileSync(join(dir, "out", "fill.json"), "utf8")).header.sourceSha256 as string;
    const before = set();
    expect(depends).toContain(helper);
    expect(depends).toContain(file);
    write(helper, "float4 tint() { return 2; }\n");
    await slangImport(options, file);
    expect(set()).not.toBe(before);
    expect(readFileSync(join(dir, "out", "fill.wgsl"), "utf8")).toContain("i32(2)");
  });

  test("the same file under another app root is compiled to that root's key", async () => {
    const dir = join(scratch, "rooted");
    const file = write(join(dir, "app", "fill.slang"), readFileSync(join(FIXTURES, "layout.slang"), "utf8"));
    const outDir = join(dir, "out");
    await slangImport({ appRoot: join(dir, "app"), outDir, compiler: compiler! }, file);
    const module = await slangImport({ appRoot: dir, outDir, compiler: compiler! }, file);
    expect(module).toContain('"key":"app/fill"');
    expect(existsSync(join(outDir, "app", "fill.json"))).toBe(true);
  });
});

describe("a lenient import (the module graph of sk check)", () => {
  const dir = join(scratch, "lenient");
  const shader = (path: string) => write(join(dir, path), 'import sk.gpu;\n[SkShader("compute")] void f() {}\n');
  // Bun is no redslangc: what it prints is no compiler's JSON.
  const options = { appRoot: join(dir, "app"), outDir: join(dir, "out"), compiler: process.execPath, lenient: true };

  test("is empty when the compiler fails on a shader sk check compiles itself", async () => {
    expect(await slangImport(options, shader("app/src/a.slang"))).toBe("export default {};\n");
  });

  test("fails for a shader outside what sk check compiles", async () => {
    for (const path of ["shared/b.slang", "app/node_modules/x/c.slang"]) {
      await expect(slangImport(options, shader(path))).rejects.toBeInstanceOf(ShaderCompilerError);
    }
    const ruled = write(join(dir, "shared", "d.slang"), '\n[SkShader("compute")]\nvoid f() {}\n');
    await expect(slangImport(options, ruled)).rejects.toThrow();
  });
});

describe.skipIf(!compiler)("sk check", () => {
  test("reports a broken window.gpu shader and passes a good one", async () => {
    const app = join(scratch, "app");
    mkdirSync(join(app, "src", "shaders"), { recursive: true });
    writeFileSync(join(app, "src", "shaders", "good.slang"), readFileSync(join(FIXTURES, "layout.slang")));
    writeFileSync(join(app, "src", "shaders", "pass.slang"), readFileSync(join(FIXTURES, "kernel.slang")));
    expect(await shaderFindings(app)).toEqual([]);
    expect(readFileSync(join(app, "src", "shaders", "pass.slang.d.ts"), "utf8")).toContain(
      'readonly entryPoint: "lifeKernel"',
    );
    writeFileSync(join(app, "src", "shaders", "bad.slang"), '\n[SkShader("compute")]\nvoid f() {}\n');
    const findings = await shaderFindings(app);
    expect(findings.map((f) => [f.code, f.file, f.range.start.line])).toEqual([
      ["SK0007", join(app, "src", "shaders", "bad.slang"), 1],
    ]);
    expect(existsSync(join(app, "src", "shaders", "good.slang.d.ts"))).toBe(true);
  });
});

test("without a shader compiler, sk check says so once and the app's import of a shader still bundles", async () => {
  const app = mkdtempSync(join(import.meta.dir, "fixtures", "check-gpu-"));
  try {
    write(join(app, "sk.config.json"), '{ "name": "check-gpu", "version": "1.0.0" }');
    write(join(app, "src", "main.ts"), 'import fill from "./fill.slang";\nconsole.log(fill);\n');
    write(join(app, "src", "fill.slang"), readFileSync(join(FIXTURES, "layout.slang"), "utf8"));
    write(join(app, "src", "fill.slang.d.ts"), "declare const shader: object;\nexport default shader;\n");
    write(join(app, "shaders", "glow.slang"), 'import sk;\n[SkEffect("glow")] struct Glow : IEffect {};\n');
    const report = await runCheck({ target: app, toolVersion: "test", shaderCompiler: join(app, "no-redslangc") });
    const codes = report.diagnostics.map((d) => d.code);
    expect(codes.filter((c) => c === "SK0006")).toHaveLength(1);
    expect(codes).not.toContain("SK0004");
  } finally {
    rmSync(app, { recursive: true, force: true });
  }
}, 120_000);

test("without a shader compiler, sk check still reports the rules every .slang keeps", async () => {
  const app = join(scratch, "rules");
  write(join(app, "src", "good.slang"), readFileSync(join(FIXTURES, "layout.slang"), "utf8"));
  write(join(app, "src", "bad.slang"), '\n[SkShader("compute")]\nvoid f() {}\n');
  const findings = await shaderFindings(app, undefined, join(app, "no-redslangc"));
  expect(findings.map((f) => [f.code, f.file])).toEqual([
    ["SK0006", app],
    ["SK0007", join(app, "src", "bad.slang")],
  ]);
});
