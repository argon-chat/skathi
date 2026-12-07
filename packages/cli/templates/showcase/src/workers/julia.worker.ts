import { loadShader, readBuffer } from "skathi:gpu";
import julia from "../shaders/julia.slang";

export interface JuliaJob {
  width: number;
  height: number;
  limit: number;
  seed: [number, number];
}
export type JuliaReply =
  | { pixels: ArrayBuffer; width: number; height: number; ms: number; adapter: string }
  | { failed: string };

declare const self: DedicatedWorkerGlobalScope<JuliaJob, JuliaReply>;

async function start() {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("No GPU adapter on this machine");
  const device = await adapter.requestDevice();
  const shader = loadShader(device, julia);
  const pipeline = device.createComputePipeline({
    layout: shader.pipelineLayout,
    compute: { module: shader.module, entryPoint: "render" },
  });
  return { device, shader, pipeline, params: julia.structs.Julia.writer(), adapter: adapter.info.description };
}
const ready = start();

async function render(job: JuliaJob): Promise<JuliaReply> {
  const { device, shader, pipeline, params, adapter } = await ready;
  const started = performance.now();
  const { width, height } = job;
  params.setAll({ width, height, limit: job.limit, seedX: job.seed[0], seedY: job.seed[1] }).upload(device);
  const pixels = device.createBuffer({
    size: width * height * 4,
    usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC,
  });
  const [groupX, groupY] = julia.entryPoints.render.workgroupSize;
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, shader.bindGroup("julia", { julia: params, pixels }));
  pass.dispatchWorkgroups(Math.ceil(width / groupX), Math.ceil(height / groupY));
  pass.end();
  device.queue.submit([encoder.finish()]);
  const bytes = await readBuffer(device, pixels);
  pixels.destroy();
  return { pixels: bytes, width, height, ms: performance.now() - started, adapter };
}

self.onmessage = (event) => {
  render(event.data).then(
    (reply) => self.postMessage(reply, "pixels" in reply ? [reply.pixels] : []),
    (error: unknown) => self.postMessage({ failed: error instanceof Error ? error.message : String(error) }),
  );
};
