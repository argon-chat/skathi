import { describe, expect, test } from "bun:test";
import { defineShader, struct, wgsl } from "../src/std/gpu";

const f32s = (buffer: ArrayBufferLike) => [...new Float32Array(buffer)];

describe("skathi:gpu", () => {
  // The worked example of the WGSL specification, "Alignment and Size".
  test("a storage struct is laid out as the WGSL specification's example", () => {
    const A = struct("A", { u: wgsl.f32, v: wgsl.f32, w: wgsl.vec2(wgsl.f32), x: wgsl.f32 }, { layout: "storage" });
    expect([A.align, A.size, A.offsets]).toEqual([8, 24, { u: 0, v: 4, w: 8, x: 16 }]);
    const B = struct(
      "B",
      {
        a: wgsl.vec2(wgsl.f32),
        b: wgsl.vec3(wgsl.f32),
        c: wgsl.f32,
        d: wgsl.f32,
        e: A,
        f: wgsl.vec3(wgsl.f32),
        g: wgsl.array(A, 3),
        h: wgsl.i32,
      },
      { layout: "storage" },
    );
    expect([B.align, B.size]).toEqual([16, 160]);
    expect(B.offsets).toEqual({ a: 0, b: 16, c: 28, d: 32, e: 40, f: 64, g: 80, h: 152 });
    expect(B.toWGSL()).toStartWith("struct A {\n  u: f32,");
    expect(B.toWGSL()).toContain("  g: array<A, 3>,\n  h: i32,\n}");
  });

  // The same example in the uniform address space, as the specification rewrites it.
  test("a uniform struct aligns its structs and arrays to 16 and says so in the WGSL", () => {
    const A = struct("A", { u: wgsl.f32, v: wgsl.f32, w: wgsl.vec2(wgsl.f32), x: wgsl.f32, pad: wgsl.vec2(wgsl.f32) });
    expect(A.size).toBe(32);
    const B = struct("B", {
      a: wgsl.vec2(wgsl.f32),
      b: wgsl.vec3(wgsl.f32),
      c: wgsl.f32,
      d: wgsl.f32,
      e: A,
      f: wgsl.vec3(wgsl.f32),
      g: wgsl.array(A, 3),
      h: wgsl.i32,
    });
    expect(B.offsets).toEqual({ a: 0, b: 16, c: 28, d: 32, e: 48, f: 80, g: 96, h: 192 });
    expect([B.align, B.size]).toEqual([16, 208]);
    expect(B.toWGSL()).toContain("  @align(16) e: A,");
    expect(B.toWGSL()).toContain("  @align(16) g: array<A, 3>,");

    const Small = struct("Small", { v: wgsl.f32 });
    const Holder = struct("Holder", { s: Small, after: wgsl.f32 });
    expect(Holder.offsets).toEqual({ s: 0, after: 16 });
    expect(Holder.toWGSL()).toContain("  @align(16) @size(16) s: Small,");
  });

  test("what a uniform buffer cannot hold is refused with the way out", () => {
    expect(() => struct("U", { weights: wgsl.array(wgsl.f32, 4) })).toThrow(/multiple of 16 bytes.*layout: "storage"/s);
    expect(() => struct("U", { tail: wgsl.array(wgsl.f32) })).toThrow(/runtime-sized array needs layout: "storage"/);
    expect(() => struct("U", { on: "bool" as never })).toThrow(/use wgsl\.u32/);
    const S = struct("S", { v: wgsl.f32 }, { layout: "storage" });
    expect(() => struct("U", { s: S })).toThrow(/Declare it with layout: "uniform"/);
    expect(() => struct("T", { a: wgsl.array(wgsl.f32), b: wgsl.f32 }, { layout: "storage" })).toThrow(/last field/);
  });

  test("a writer pads matrix columns, takes vectors as arrays or objects and checks integers", () => {
    const U = struct("U", {
      normal: wgsl.mat3x3f,
      tint: wgsl.vec3(wgsl.f32),
      frame: wgsl.u32,
      offsets: wgsl.array(wgsl.vec4(wgsl.f32), 2),
    });
    expect(U.offsets).toEqual({ normal: 0, tint: 48, frame: 60, offsets: 64 });
    const w = U.writer();
    w.setAll({ normal: [1, 2, 3, 4, 5, 6, 7, 8, 9], tint: { x: 0.5, y: 0.25, z: 1 }, frame: 7 });
    w.set("offsets", [1, 2, 3, 4, 5, 6, 7, 8]);
    const f = f32s(w.buffer);
    expect(f.slice(0, 12)).toEqual([1, 2, 3, 0, 4, 5, 6, 0, 7, 8, 9, 0]);
    expect(f.slice(12, 15)).toEqual([0.5, 0.25, 1]);
    expect(new Uint32Array(w.buffer)[15]).toBe(7);
    expect(f.slice(16, 24)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    expect(() => w.set("frame", -1)).toThrow(RangeError);
    expect(() => w.set("frame", 1.5)).toThrow(RangeError);
    expect(() => w.set("tint", [1, 2])).toThrow(RangeError);
    expect(() => w.set("nope" as never, 1)).toThrow(/has no field/);
    expect(f32s(w.clear().buffer).every((v) => v === 0)).toBe(true);
  });

  test("a writer walks an array of structs in someone else's buffer, and views a nested struct", () => {
    const Light = struct("Light", { position: wgsl.vec3(wgsl.f32), power: wgsl.f32 });
    const Scene = struct("Scene", { count: wgsl.u32, lights: wgsl.array(Light, 2) });
    expect(Scene.offsets).toEqual({ count: 0, lights: 16 });

    const backing = new Float32Array(2 + 4 * 3);
    const lights = Light.writer(backing, { byteOffset: 8 });
    expect([lights.count, lights.byteOffset, lights.byteLength]).toEqual([3, 8, 48]);
    lights.at(2).set("power", 9);
    lights.at(0).set("position", [1, 2, 3]);
    expect([...backing.slice(2, 6)]).toEqual([1, 2, 3, 0]);
    expect(backing[2 + 8 + 3]).toBe(9);
    expect(() => lights.at(3)).toThrow(RangeError);

    const scene = Scene.writer();
    scene.set("lights", [{ power: 1 }, { position: [4, 5, 6], power: 2 }]);
    scene.view("lights", 0).set("position", { x: 7, y: 8, z: 9 });
    expect(f32s(scene.buffer).slice(4, 12)).toEqual([7, 8, 9, 1, 4, 5, 6, 2]);
  });

  test("a runtime-sized array takes its length from the buffer", () => {
    const Particles = struct(
      "Particles",
      { alive: wgsl.u32, items: wgsl.array(wgsl.vec4(wgsl.f32)) },
      { layout: "storage" },
    );
    expect([Particles.size, Particles.sizeOf(3)]).toEqual([16, 64]);
    const own = Particles.writer(undefined, { elements: 3 });
    expect([own.elements, own.byteLength]).toEqual([3, 64]);
    own.set("items", [1, 2, 3, 4, 5, 6, 7, 8]);
    expect(f32s(own.buffer).slice(4, 12)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    expect(Particles.writer(new ArrayBuffer(48)).elements).toBe(2);
  });

  test("a vertex struct packs its fields and gives the pipeline its layout", () => {
    const Vertex = struct(
      "Vertex",
      { position: wgsl.vec3(wgsl.f32), uv: wgsl.vec2(wgsl.f16), color: wgsl.vec4(wgsl.f16), layer: wgsl.u32 },
      { layout: "vertex" },
    );
    expect(Vertex.offsets).toEqual({ position: 0, uv: 12, color: 16, layer: 24 });
    expect(Vertex.size).toBe(28);
    expect(Vertex.vertexLayout({ color: 2, position: 0, uv: 1 }, "instance")).toEqual({
      arrayStride: 28,
      stepMode: "instance",
      attributes: [
        { format: "float32x3", offset: 0, shaderLocation: 0 },
        { format: "float16x2", offset: 12, shaderLocation: 1 },
        { format: "float16x4", offset: 16, shaderLocation: 2 },
      ],
    });
    const w = Vertex.writer().set("uv", [0.5, 1]).set("layer", 3);
    expect([...new Float16Array(w.buffer, 12, 2)]).toEqual([0.5, 1]);
    expect(() => struct("V", { m: wgsl.mat4x4f }, { layout: "vertex" })).toThrow(/scalars and vectors/);
  });

  test("a normalized vertex field packs its components, at an offset WebGPU takes, and the stride stays a multiple of 4", () => {
    const Vertex = struct(
      "Vertex",
      {
        flag: wgsl.unorm8x2,
        normal: wgsl.snorm16x4,
        color: wgsl.unorm8x4,
        edge: wgsl.snorm8x2,
        uv: wgsl.unorm16x2,
        tail: wgsl.unorm8x2,
      },
      { layout: "vertex" },
    );
    expect(Vertex.offsets).toEqual({ flag: 0, normal: 4, color: 12, edge: 16, uv: 20, tail: 24 });
    expect(Vertex.size).toBe(28);
    expect(Vertex.toWGSL()).toContain("  normal: vec4<f32>,\n  color: vec4<f32>,\n  edge: vec2<f32>,");
    expect(Vertex.vertexLayout({ color: 0, normal: 1, edge: 2, uv: 3, flag: 4 }).attributes).toEqual([
      { format: "unorm8x4", offset: 12, shaderLocation: 0 },
      { format: "snorm16x4", offset: 4, shaderLocation: 1 },
      { format: "snorm8x2", offset: 16, shaderLocation: 2 },
      { format: "unorm16x2", offset: 20, shaderLocation: 3 },
      { format: "unorm8x2", offset: 0, shaderLocation: 4 },
    ]);

    const w = Vertex.writer(undefined, { count: 2 }).at(1);
    w.setAll({
      color: [0, 0.5, 1, 1.5],
      edge: { x: -1, y: -2 },
      normal: [-1, -0.5, 0.25, 1],
      uv: [0.5, -0.1],
      tail: [0.501 / 255, 1.5 / 255],
    });
    const bytes = new Uint8Array(w.buffer, 28, 28);
    expect([...bytes.slice(12, 16)]).toEqual([0, 128, 255, 255]);
    expect([...new Int8Array(w.buffer, 28 + 16, 2)]).toEqual([-127, -127]);
    expect([...new Int16Array(w.buffer, 28 + 4, 4)]).toEqual([-32767, -16384, 8192, 32767]);
    expect([...new Uint16Array(w.buffer, 28 + 20, 2)]).toEqual([32768, 0]);
    expect([...bytes.slice(24, 26)]).toEqual([1, 2]);
    expect([...new Uint8Array(w.buffer, 0, 28)].every((b) => b === 0)).toBe(true);
    expect(() => w.set("color", [1, 1, 1])).toThrow(RangeError);
    expect(() => w.set("color", [Number.NaN, 0, 0, 0])).toThrow(RangeError);
  });

  test("a buffer struct refuses a normalized field", () => {
    expect(() => struct("U", { color: wgsl.unorm8x4 })).toThrow(TypeError);
    expect(() => struct("S", { color: wgsl.snorm16x2 }, { layout: "storage" })).toThrow(TypeError);
    expect(() => wgsl.array(wgsl.unorm8x4, 4)).toThrow(TypeError);
  });

  test("a shader's structs write at the offsets and strides of its WGSL", () => {
    const shader = defineShader({
      key: "s",
      entryPoints: { vertexMain: { stage: "vertex" } },
      structs: {
        Frame: {
          layout: "uniform",
          size: 128,
          align: 16,
          fields: [
            ["m22", { array: "vec2<f32>", count: 2, stride: 16 }, 0],
            ["m33", "mat3x3<f32>", 32],
            ["light", { struct: "Light" }, 80],
            ["weights", { array: "f32", count: 2, stride: 16 }, 96],
          ],
        },
        Light: { layout: "uniform", size: 16, align: 16, fields: [["radius", "f32", 12]] },
        Vertex: {
          layout: "vertex",
          size: 12,
          align: 1,
          fields: [
            ["position", "vec2<f32>", 0],
            ["color", "unorm8x4", 8],
          ],
          locations: { position: 3, color: 5 },
          stepMode: "instance",
        },
      },
      bindGroups: { frame: ["frame"] },
    });
    const w = shader.structs.Frame!.writer();
    w.setAll({ m22: [1, 2, 3, 4], m33: [1, 2, 3, 4, 5, 6, 7, 8, 9], weights: [5, 6], light: { radius: 7 } });
    const f = f32s(w.buffer);
    expect([f[0], f[1], f[4], f[5]]).toEqual([1, 2, 3, 4]);
    expect([f[8], f[9], f[10], f[12], f[16], f[18]]).toEqual([1, 2, 3, 4, 7, 9]);
    expect([f[23], f[24], f[28]]).toEqual([7, 5, 6]);
    expect(shader.structs.Vertex!.vertexLayout()).toEqual({
      arrayStride: 12,
      stepMode: "instance",
      attributes: [
        { format: "float32x2", offset: 0, shaderLocation: 3 },
        { format: "unorm8x4", offset: 8, shaderLocation: 5 },
      ],
    });
    const Outer = struct("Outer", { light: shader.structs.Light! });
    const Many = struct("Many", { lights: wgsl.array(shader.structs.Light!, 2) });
    expect(() => Outer.toWGSL()).toThrow(TypeError);
    expect(() => Many.toWGSL()).toThrow(TypeError);
  });

  test("a writer of its own starts from the defaults, nested ones too, and reset() returns to them", () => {
    const shader = defineShader({
      key: "s",
      entryPoints: {},
      structs: {
        Params: {
          layout: "uniform",
          size: 64,
          align: 16,
          fields: [
            ["gain", "f32", 0],
            ["steps", "vec2<i32>", 8],
            ["tint", "vec4<f32>", 16],
            ["lights", { array: { struct: "Light" }, count: 2, stride: 16 }, 32],
          ],
          hints: {
            gain: { default: [1.5], range: [0, 4] },
            steps: { default: [2, -3] },
            tint: { default: [1, 0.5, 0, 1], color: true },
          },
        },
        Light: {
          layout: "uniform",
          size: 16,
          align: 16,
          fields: [["radius", "f32", 4]],
          hints: { radius: { default: [7] } },
        },
      },
      bindGroups: {},
    });
    const Params = shader.structs.Params!;
    expect(Params.hints.gain).toEqual({ default: [1.5], range: [0, 4] });
    const w = Params.writer(undefined, { count: 2 });
    const expected = [1.5, 0, 2, -3, 1, 0.5, 0, 1, 0, 7, 0, 0, 0, 7, 0, 0];
    const read = (buffer: ArrayBufferLike) =>
      [...new Float32Array(buffer)].map((v, i) => (i % 16 === 2 || i % 16 === 3 ? new Int32Array(buffer)[i]! : v));
    expect(read(w.buffer)).toEqual([...expected, ...expected]);
    w.at(1).set("gain", 3).set("tint", [0, 0, 0, 0]);
    expect(read(w.reset().buffer)).toEqual([...expected, ...expected]);
    expect(f32s(Params.writer(new ArrayBuffer(64)).buffer).every((v) => v === 0)).toBe(true);
  });

  test("a writer keeps one GPU buffer per device, with its layout's usage, and sends its bytes in one write", () => {
    const made: GPUBufferDescriptor[] = [];
    const writes: Array<[GPUBufferDescriptor, number[]]> = [];
    const device = () =>
      ({
        createBuffer(d: GPUBufferDescriptor) {
          made.push(d);
          return d;
        },
        queue: {
          writeBuffer(to: GPUBufferDescriptor, offset: number, bytes: Uint8Array) {
            expect(offset).toBe(0);
            writes.push([to, [...bytes]]);
          },
        },
      }) as unknown as GPUDevice;
    const [a, b] = [device(), device()];
    const Half = struct("Half", { h: wgsl.f16 }, { layout: "storage" });
    const w = Half.writer().set("h", 1);
    const first = w.gpuBuffer(a);
    expect(w.gpuBuffer(a)).toBe(first);
    expect(w.set("h", 2).upload(a)).toBe(first);
    expect(w.gpuBuffer(b)).not.toBe(first);
    // f16 1 and 2, padded to the 4 bytes a buffer write takes.
    expect(writes.map(([to, bytes]) => [made.indexOf(to), bytes])).toEqual([
      [0, [0x00, 0x3c, 0, 0]],
      [0, [0x00, 0x40, 0, 0]],
      [1, [0x00, 0x40, 0, 0]],
    ]);
    expect(made.map((d) => [d.size, d.usage])).toEqual([
      [4, 0x80 | 0x8 | 0x4],
      [4, 0x80 | 0x8 | 0x4],
    ]);
    const usage = (layout: "uniform" | "vertex") =>
      struct("P", { x: wgsl.f32 }, { layout }).writer().gpuBuffer(device()) as unknown as GPUBufferDescriptor;
    expect([usage("uniform").usage, usage("vertex").usage]).toEqual([0x40 | 0x8, 0x20 | 0x8]);
    // A shader struct bound both as uniform and as storage data gets both usages.
    const both = defineShader({
      key: "b",
      entryPoints: {},
      structs: {
        Data: {
          layout: "uniform",
          size: 16,
          align: 16,
          fields: [["v", "vec4<f32>", 0]],
          bound: ["storage", "uniform"],
        },
      },
      bindGroups: {},
    }).structs.Data!;
    expect((both.writer().gpuBuffer(device()) as unknown as GPUBufferDescriptor).usage).toBe(0x40 | 0x80 | 0x8 | 0x4);
    // What bindGroup calls: the bytes as they are now, into the same buffer.
    const key = Symbol.for("skathi.gpu.writerBuffer");
    const bind = (w as unknown as Record<symbol, (d: GPUDevice) => unknown>)[key]!;
    expect(bind.call(w.set("h", 1), a)).toBe(first);
    expect(writes.at(-1)).toEqual([made[0]!, [0x00, 0x3c, 0, 0]]);
  });

  test("a target that ends inside the last struct's padding: nothing past it is written or sent", () => {
    const Tail = struct("Tail", { v: wgsl.vec3(wgsl.f32), tail: wgsl.array(wgsl.u32) }, { layout: "storage" });
    const backing = new Uint8Array(32).fill(0xff);
    const w = Tail.writer(backing.subarray(0, 20));
    expect([w.elements, w.byteLength]).toEqual([2, 20]);
    w.clear().set("tail", [1, 2]);
    expect([...backing.subarray(20)]).toEqual(new Array(12).fill(0xff));
    let sent: number[] = [];
    const device = {
      createBuffer: (d: GPUBufferDescriptor) => d,
      queue: { writeBuffer: (_to: unknown, _at: number, bytes: Uint8Array) => (sent = [...bytes]) },
    } as unknown as GPUDevice;
    expect((w.gpuBuffer(device) as unknown as GPUBufferDescriptor).size).toBe(32);
    expect(sent).toEqual([...new Array(12).fill(0), 1, 0, 0, 0, 2, 0, 0, 0, ...new Array(12).fill(0)]);
    // A backing buffer of exactly the target's size.
    expect(() => Tail.writer(new ArrayBuffer(20)).clear().upload(device)).not.toThrow();
  });

  test("defaults reach structs inside arrays of arrays, in a new writer and after reset()", () => {
    const shader = defineShader({
      key: "g",
      entryPoints: {},
      structs: {
        Grid: {
          layout: "uniform",
          size: 64,
          align: 16,
          fields: [["cells", { array: { array: { struct: "Cell" }, count: 2, stride: 16 }, count: 2, stride: 32 }, 0]],
        },
        Cell: {
          layout: "uniform",
          size: 16,
          align: 16,
          fields: [["value", "f32", 0]],
          hints: { value: { default: [7] } },
        },
      },
      bindGroups: {},
    });
    const w = shader.structs.Grid!.writer();
    const values = () => [0, 4, 8, 12].map((i) => new Float32Array(w.buffer)[i]);
    expect(values()).toEqual([7, 7, 7, 7]);
    new Float32Array(w.buffer).fill(0);
    w.reset();
    expect(values()).toEqual([7, 7, 7, 7]);
  });
});
