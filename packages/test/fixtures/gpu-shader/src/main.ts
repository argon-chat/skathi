// A render and a compute pass from shaders imported out of .slang files, read back pixel by pixel.
import { createApp, h } from "@skathi-native/runtime";
import { loadShader, readBuffer, readTexture } from "skathi:gpu";
import fill from "./shaders/fill.slang";
import grade from "./shaders/grade.slang";
import probe from "./shaders/probe.slang";
import triangle from "./shaders/triangle.slang";

createApp({ render: () => h("div", { id: "ready" }, "ready") }).mount();

async function render(device: GPUDevice) {
  const shader = loadShader(device, triangle);
  const vertices = triangle.structs.Vertex.writer(undefined, { count: 3 });
  const corners = [
    [-1, -1],
    [3, -1],
    [-1, 3],
  ];
  corners.forEach((position, i) => vertices.at(i).setAll({ position, color: [1, 0.5, 0, 1] }));
  const vertexBuffer = device.createBuffer({
    size: vertices.byteLength,
    usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
  });
  device.queue.writeBuffer(vertexBuffer, 0, vertices.buffer, vertices.byteOffset, vertices.byteLength);

  // The first instance covers the right half of the target, the second the left half, at half the red.
  const instances = triangle.structs.Instance.writer(undefined, { count: 2 });
  instances.at(0).setAll({ offset: [0, 0], shade: [1, 1, 1, 1] });
  instances.at(1).setAll({ offset: [-2, 0], shade: [0.5, 1, 1, 1] });
  const instanceBuffer = device.createBuffer({
    size: instances.byteLength,
    usage: GPUBufferUsage.VERTEX | GPUBufferUsage.COPY_DST,
  });
  device.queue.writeBuffer(instanceBuffer, 0, instances.buffer, instances.byteOffset, instances.byteLength);

  // Column-major: the translation is the fourth column, so the triangle moves right by one.
  const frame = triangle.structs.Frame.writer();
  frame.setAll({
    transform: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 1, 0, 0, 1],
    tint: [1, 0.5, 1, 1],
  });
  const uniform = device.createBuffer({
    size: frame.byteLength,
    usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
  });
  device.queue.writeBuffer(uniform, 0, frame.buffer, frame.byteOffset, frame.byteLength);

  const pattern = device.createTexture({
    size: [1, 1],
    format: "rgba8unorm",
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
  });
  device.queue.writeTexture({ texture: pattern }, new Uint8Array([255, 255, 255, 255]), { bytesPerRow: 4 }, [1, 1]);
  const nearest = device.createSampler();

  const frameGroup = shader.bindGroup("frame", { frame: { buffer: uniform, offset: 0, size: frame.byteLength } });
  const surfaceGroup = shader.bindGroup("surface", { pattern: pattern.createView(), nearest });

  // One vertex stage, and fragment stages that read all its outputs, the first and the position, or only the first.
  const draw = async (fragment: "fragmentMain" | "fragmentShaded" | "fragmentColor") => {
    const target = device.createTexture({
      size: [4, 4],
      format: "rgba8unorm",
      usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
    });
    const pipeline = device.createRenderPipeline({
      layout: shader.pipelineLayout,
      vertex: {
        module: shader.module,
        entryPoint: "vertexMain",
        buffers: [triangle.structs.Vertex.vertexLayout(), triangle.structs.Instance.vertexLayout()],
      },
      fragment: {
        module: shader.module,
        entryPoint: fragment,
        targets: [{ format: "rgba8unorm" }],
      },
    });
    const encoder = device.createCommandEncoder();
    const pass = encoder.beginRenderPass({
      colorAttachments: [
        {
          view: target.createView(),
          loadOp: "clear",
          storeOp: "store",
          clearValue: { r: 0, g: 0, b: 0, a: 0 },
        },
      ],
    });
    pass.setPipeline(pipeline);
    pass.setBindGroup(0, frameGroup);
    pass.setBindGroup(1, surfaceGroup);
    pass.setVertexBuffer(0, vertexBuffer);
    pass.setVertexBuffer(1, instanceBuffer);
    pass.draw(3, 2);
    pass.end();
    device.queue.submit([encoder.finish()]);
    const pixels = await readTexture(device, target);
    return [...pixels.data.slice(0, 16)];
  };
  return {
    row: await draw("fragmentMain"),
    shaded: await draw("fragmentShaded"),
    colored: await draw("fragmentColor"),
    layouts: Object.keys(shader.bindGroupLayouts),
  };
}

async function compute(device: GPUDevice) {
  const shader = loadShader(device, fill);
  const [x, y] = fill.entryPoints.fillCells.workgroupSize;
  const width = 2 * x;
  const height = 2 * y;
  // A dynamic binding: the parameters the pass reads lie at the offset it is given, others at 0.
  const offset = device.limits.minUniformBufferOffsetAlignment;
  const params = new ArrayBuffer(offset * 2);
  fill.structs.Fill.writer(params, { count: 1 }).setAll({ base: 1000, width: 1 });
  fill.structs.Fill.writer(params, { count: 1, byteOffset: offset }).setAll({ base: 7, width });
  const uniform = device.createBuffer({ size: offset * 2, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  device.queue.writeBuffer(uniform, 0, params);
  const values = device.createBuffer({
    size: width * height * 4,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC,
  });
  const image = device.createTexture({
    size: [width, height],
    format: "rgba8unorm",
    usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.COPY_SRC,
  });
  // `stamp` writes the image alone, into a texture of its own.
  const stamped = device.createTexture({
    size: [width, height],
    format: "rgba8unorm",
    usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.COPY_SRC,
  });
  const dispatch = (entryPoint: "fillCells" | "stamp", target: GPUTexture) => {
    const pipeline = device.createComputePipeline({
      layout: shader.pipelineLayout,
      compute: { module: shader.module, entryPoint },
    });
    const encoder = device.createCommandEncoder();
    const pass = encoder.beginComputePass();
    pass.setPipeline(pipeline);
    pass.setBindGroup(0, shader.bindGroup("fill", { fill: uniform, values, image: target.createView() }), [offset]);
    pass.dispatchWorkgroups(2, 2);
    pass.end();
    device.queue.submit([encoder.finish()]);
  };
  dispatch("fillCells", image);
  dispatch("stamp", stamped);
  const cells = [...new Uint32Array(await readBuffer(device, values))];
  const texels = await readTexture(device, image);
  const last = (width * height - 1) * 4;
  return {
    size: [width, height],
    cells,
    lastTexel: [...texels.data.slice(last, last + 4)],
    stamped: [...(await readTexture(device, stamped)).data],
  };
}

// A fullscreen pass over a 4x4 target, its parameters at the defaults the writer starts from.
async function pass(device: GPUDevice) {
  const shader = loadShader(device, grade);
  const source = device.createTexture({
    size: [4, 4],
    format: "rgba8unorm",
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
  });
  const texels = new Uint8Array(64);
  for (let i = 0; i < 16; i++) texels.set([0, 16 * i, 255, 255], i * 4);
  device.queue.writeTexture({ texture: source }, texels, { bytesPerRow: 16 }, [4, 4]);
  const target = device.createTexture({
    size: [4, 4],
    format: "rgba8unorm",
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.COPY_SRC,
  });

  const params = grade.structs.Grade.writer();
  const pipeline = device.createRenderPipeline({
    layout: shader.pipelineLayout,
    vertex: shader.vertex,
    fragment: { ...shader.fragment, targets: [{ format: "rgba8unorm" }] },
  });
  const group = shader.bindGroup("grade", {
    grade: params,
    source: source.createView(),
    nearest: device.createSampler(),
  });

  const draw = async () => {
    const encoder = device.createCommandEncoder();
    const render = encoder.beginRenderPass({
      colorAttachments: [{ view: target.createView(), loadOp: "clear", storeOp: "store" }],
    });
    render.setPipeline(pipeline);
    render.setBindGroup(0, group);
    render.draw(3);
    render.end();
    device.queue.submit([encoder.finish()]);
    return [...(await readTexture(device, target)).data];
  };
  (globalThis as Record<string, unknown>).__SK_GRADE__ = { params, draw };
  const graded = await draw();
  // A later write reaches the bound buffer through upload(), and the writer keeps one buffer per device.
  params.set("gain", 0.5).upload(device);
  const regraded = await draw();
  return {
    graded,
    regraded,
    sameBuffer: params.gpuBuffer(device) === params.upload(device),
    passHas: ["dispatchSize", "compute", "vertex", "fragment"].filter((k) => k in shader),
  };
}

// A compute kernel over a 6x3 grid, which workgroups of 4x2 cover with room to spare.
async function kernel(device: GPUDevice) {
  const shader = loadShader(device, probe);
  const size = [6, 3] as const;
  const cells = size[0] * size[1];
  const params = probe.structs.Probe.writer().set("size", size);
  // Room for every invocation the workgroups run, so a write past the grid would show.
  const values = device.createBuffer({ size: 64 * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const misses = device.createBuffer({ size: cells * 16, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const filtered = device.createBuffer({ size: cells * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const curves = device.createBuffer({ size: cells * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const ramp = device.createTexture({
    size: [16, 16],
    format: "rgba16float",
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
  });
  const texels = new Uint16Array(16 * 16 * 4);
  for (let y = 0; y < 16; y++) {
    for (let x = 0; x < 16; x++) texels.set([half(x), half(y), half(0.25), half(1)], (y * 16 + x) * 4);
  }
  device.queue.writeTexture({ texture: ramp }, texels, { bytesPerRow: 16 * 8 }, [16, 16]);
  const impulse = device.createTexture({
    size: [16, 16],
    format: "rgba16float",
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
  });
  const lone = new Uint16Array(16 * 16 * 4);
  lone[(8 * 16 + 8) * 4] = half(8);
  device.queue.writeTexture({ texture: impulse }, lone, { bytesPerRow: 16 * 8 }, [16, 16]);
  const hole = device.createTexture({
    size: [4, 4],
    format: "rgba16float",
    usage: GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST,
  });
  const white = new Uint16Array(4 * 4 * 4).fill(half(1));
  white.fill(0, (1 * 4 + 1) * 4, (1 * 4 + 2) * 4);
  device.queue.writeTexture({ texture: hole }, white, { bytesPerRow: 4 * 8 }, [4, 4]);
  const impulses = device.createBuffer({ size: cells * 32, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const linear = device.createSampler({ magFilter: "linear", minFilter: "linear" });

  const pipeline = device.createComputePipeline({ layout: shader.pipelineLayout, compute: shader.compute });
  const counts = shader.dispatchSize(...size);
  const encoder = device.createCommandEncoder();
  const compute = encoder.beginComputePass();
  compute.setPipeline(pipeline);
  compute.setBindGroup(
    0,
    shader.bindGroup("probe", {
      probe: params,
      cells: values,
      misses,
      filtered,
      curves,
      impulses,
      ramp: ramp.createView(),
      impulse: impulse.createView(),
      hole: hole.createView(),
      linear,
    }),
  );
  compute.dispatchWorkgroups(...counts);
  compute.end();
  device.queue.submit([encoder.finish()]);
  // How many cells miss by more than float error, per check: devices differ within it.
  const missed = new Float32Array(await readBuffer(device, misses));
  const bounds = [1e-6, 1e-5, 0, 0];
  const kernels = new Float32Array(await readBuffer(device, filtered));
  const toned = new Float32Array(await readBuffer(device, curves));
  const responses = new Float32Array(await readBuffer(device, impulses));
  const impulseMisses = new Array<number>(8).fill(0);
  for (let i = 0; i < cells; i++) {
    const want = impulseResponse(6 + (i % size[0]), 7 + Math.floor(i / size[0]));
    want.forEach((w, k) => {
      if (!(Math.abs(responses[i * 8 + k]! - w) <= 1e-5)) impulseMisses[k]!++;
    });
  }
  let refused = "";
  try {
    shader.dispatchSize(-1);
  } catch (e) {
    refused = (e as Error).name;
  }
  return {
    dispatch: counts,
    dispatchRounded: [shader.dispatchSize(6.5, 3, 2), shader.dispatchSize(9), shader.dispatchSize(0, 0.5)],
    dispatchRefused: refused,
    kernelHas: ["dispatchSize", "compute", "vertex", "fragment"].filter((k) => k in shader),
    impulseMisses,
    probed: [...new Uint32Array(await readBuffer(device, values))],
    misses: [
      ...bounds.map((bound, check) => {
        let over = 0;
        for (let i = check; i < missed.length; i += 4) if (!(missed[i]! <= bound)) over++;
        return over;
      }),
      kernels.filter((miss) => !(miss <= 1e-3)).length,
      toned.filter((miss) => !(miss <= 2e-4)).length,
    ],
  };
}

// What the probe's kernels give over a lone 8 at texel (8, 8), at texel corner (x, y) or the texel
// centre past it, from each filter's published weights and the bilinear weights of a read.
function impulseResponse(x: number, y: number): number[] {
  const read = (px: number, py: number) =>
    8 * Math.max(0, 1 - Math.abs(px - 8.5)) * Math.max(0, 1 - Math.abs(py - 8.5));
  // A 4x4-texel box average whose top-left texel is (bx, by).
  const box = (bx: number, by: number) => (bx <= 8 && 8 < bx + 4 && by <= 8 && 8 < by + 4 ? 8 / 16 : 0);
  // Downsample: the centre box at 1/2, the four overlapping corner boxes at 1/8 each.
  const centre = box(x - 2, y - 2);
  const corners = [box(x - 3, y - 3), box(x - 1, y - 3), box(x - 3, y - 1), box(x - 1, y - 1)];
  const down = centre / 2 + corners.reduce((s, b) => s + b / 8, 0);
  const karis = (b: number, base: number) => base / (1 + 0.2126 * b);
  const karisTotal = karis(centre, 0.5) + corners.reduce((s, b) => s + karis(b, 0.125), 0);
  const karisDown = (centre * karis(centre, 0.5) + corners.reduce((s, b) => s + b * karis(b, 0.125), 0)) / karisTotal;
  // Upsample: the 1 2 1 tent, its reads `r` apart.
  const tent = (cx: number, cy: number, r: number) => {
    let sum = 0;
    for (const i of [-1, 0, 1])
      for (const j of [-1, 0, 1]) sum += ((2 - Math.abs(i)) * (2 - Math.abs(j)) * read(cx + i * r, cy + j * r)) / 16;
    return sum;
  };
  // The smooth upsample: 4x4 reads, Gaussian weights exp(-2 (d / 2.12)²).
  const offsets = [-1.5, -0.5, 0.5, 1.5];
  const gauss = (o: number) => Math.exp((-2 * o * o) / (2.12 * 2.12));
  let smooth = 0;
  let total = 0;
  for (const ox of offsets) {
    for (const oy of offsets) {
      smooth += gauss(ox) * gauss(oy) * read(x + ox, y + oy);
      total += gauss(ox) * gauss(oy);
    }
  }
  // The dual filter: down is the centre at 4/8 and four diagonals at 1/8; up is four axis reads at
  // 1/12 and four half-way diagonals at 2/12.
  const diagonals = (cx: number, cy: number, d: number) =>
    read(cx - d, cy - d) + read(cx + d, cy - d) + read(cx - d, cy + d) + read(cx + d, cy + d);
  const axes = (cx: number, cy: number, d: number) =>
    read(cx - d, cy) + read(cx + d, cy) + read(cx, cy - d) + read(cx, cy + d);
  const cx = x + 0.5;
  const cy = y + 0.5;
  return [
    down,
    karisDown,
    tent(cx, cy, 1),
    tent(cx, cy, 1.5),
    smooth / total,
    (4 * read(x, y) + diagonals(x, y, 1)) / 8,
    (axes(cx, cy, 1) + 2 * diagonals(cx, cy, 0.5)) / 12,
    0,
  ];
}

// The half-float bits of a value a half holds exactly: 0, or a power of two times 1 + k/1024.
function half(value: number) {
  if (value === 0) return 0;
  const exponent = Math.floor(Math.log2(value));
  return ((exponent + 15) << 10) | Math.round((value / 2 ** exponent - 1) * 1024);
}

async function run() {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("no adapter");
  const device = await adapter.requestDevice();
  device.pushErrorScope("validation");
  const drawn = await render(device);
  const computed = await compute(device);
  const passed = await pass(device);
  const kernelled = await kernel(device);
  const error = await device.popErrorScope();
  let missing = "";
  try {
    loadShader(device, { ...fill, key: "shaders/none" });
  } catch (e) {
    missing = (e as Error).name;
  }
  return { ...drawn, ...computed, ...passed, ...kernelled, validation: error?.message ?? null, missing };
}

const state: { result: string | null } = { result: null };
(globalThis as Record<string, unknown>).__SK_TEST_GPU_SHADER__ = {
  state,
  start() {
    run().then(
      (r) => (state.result = JSON.stringify(r)),
      (e: unknown) => (state.result = JSON.stringify({ failed: String(e) })),
    );
  },
};
