// A render and a compute pass from shaders imported out of .slang files, read back pixel by pixel.
import { createApp, h } from "@skathi-native/runtime";
import { loadShader, readBuffer, readTexture } from "skathi:gpu";
import fill from "./shaders/fill.slang";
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

async function run() {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("no adapter");
  const device = await adapter.requestDevice();
  device.pushErrorScope("validation");
  const drawn = await render(device);
  const computed = await compute(device);
  const error = await device.popErrorScope();
  let missing = "";
  try {
    loadShader(device, { ...fill, key: "shaders/none" });
  } catch (e) {
    missing = (e as Error).name;
  }
  return { ...drawn, ...computed, validation: error?.message ?? null, missing };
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
