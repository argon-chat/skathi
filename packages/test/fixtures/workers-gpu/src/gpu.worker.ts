import { loadShader, readBuffer } from "skathi:gpu";
import type { Outcome } from "./messages";
import series from "./shaders/series.slang";

declare const self: DedicatedWorkerGlobalScope<number, Outcome>;

self.onmessage = (event) => {
  run(event.data).then(
    (outcome) => self.postMessage(outcome, "bytes" in outcome ? [outcome.bytes] : []),
    (error: unknown) => self.postMessage({ failed: String(error) }),
  );
};

async function run(count: number): Promise<Outcome> {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) throw new Error("no adapter");
  const device = await adapter.requestDevice();
  device.pushErrorScope("validation");
  const shader = loadShader(device, series);
  const params = series.structs.Series.writer().setAll({ stride: 3, first: 1 });
  const values = device.createBuffer({ size: count * 4, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const pipeline = device.createComputePipeline({
    layout: shader.pipelineLayout,
    compute: { module: shader.module, entryPoint: "fillSeries" },
  });
  const [workgroup] = series.entryPoints.fillSeries.workgroupSize;
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, shader.bindGroup("series", { series: params, values }));
  pass.dispatchWorkgroups(Math.ceil(count / workgroup));
  pass.end();
  device.queue.submit([encoder.finish()]);
  const bytes = await readBuffer(device, values);
  const error = await device.popErrorScope();
  device.destroy();
  return { bytes, workgroup, validation: error?.message ?? null };
}
