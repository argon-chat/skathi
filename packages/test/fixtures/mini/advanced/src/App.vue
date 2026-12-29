<script setup lang="ts">
import { ref } from "vue";

async function offline() {
  const ctx = new OfflineAudioContext(2, 4800, 48000);
  const oscillator = ctx.createOscillator();
  oscillator.type = "sine";
  oscillator.frequency.value = 1000;
  oscillator.connect(ctx.destination);
  oscillator.start(0);
  const buffer = await ctx.startRendering();
  const data = buffer.getChannelData(0);
  let first = 0;
  let last = 0;
  let rises = 0;
  let peak = 0;
  for (let i = 480; i < data.length; i++) {
    if (data[i - 1]! <= 0.2 && data[i]! > 0.2) {
      if (!rises) first = i;
      last = i;
      rises++;
    }
    if (data[i]! > peak) peak = data[i]!;
  }
  const hz = rises > 1 ? Math.round((buffer.sampleRate * (rises - 1)) / (last - first)) : 0;
  return data.length + " frames / " + hz + " Hz / " + (peak > 0.9 && peak < 1.01) + " / " + ctx.state;
}

async function compute() {
  const adapter = await navigator.gpu.requestAdapter();
  if (!adapter) return "No GPU adapter";
  const device = await adapter.requestDevice();
  const values = new Uint32Array([2, 5, 11, 37]);
  const size = values.byteLength;
  const source = device.createBuffer({ size, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  const result = device.createBuffer({ size, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const readback = device.createBuffer({ size, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  device.queue.writeBuffer(source, 0, values);
  const shader = device.createShaderModule({
    code: `
    @group(0) @binding(0) var<storage, read> x: array<u32>;
    @group(0) @binding(1) var<storage, read_write> y: array<u32>;
    @compute @workgroup_size(1)
    fn main(@builtin(global_invocation_id) id: vec3u) {
      y[id.x] = x[id.x] * x[id.x] + id.x + 1u;
    }
  `,
  });
  const pipeline = device.createComputePipeline({ layout: "auto", compute: { module: shader, entryPoint: "main" } });
  const bindings = device.createBindGroup({
    layout: pipeline.getBindGroupLayout(0),
    entries: [
      { binding: 0, resource: { buffer: source } },
      { binding: 1, resource: { buffer: result } },
    ],
  });
  const encoder = device.createCommandEncoder();
  const pass = encoder.beginComputePass();
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, bindings);
  pass.dispatchWorkgroups(values.length);
  pass.end();
  encoder.copyBufferToBuffer(result, 0, readback, 0, size);
  device.queue.submit([encoder.finish()]);
  await readback.mapAsync(GPUMapMode.READ);
  const words = new Uint32Array(readback.getMappedRange());
  const output = words[0] + " " + words[1] + " " + words[2] + " " + words[3];
  readback.unmap();
  readback.destroy();
  source.destroy();
  result.destroy();
  device.destroy();
  return output;
}

function aliases() {
  const buffer = new ArrayBuffer(12);
  const data = new DataView(buffer, 2, 8);
  const words = new Uint16Array(buffer, 4, 2);
  const bytes = new Uint8Array(buffer);
  data.setUint32(2, 0x11223344, true);
  const first = words[0];
  words[1] = 0x5678;
  return first + " " + bytes[6] + " " + data.getUint16(4) + " " + data.getUint16(4, true);
}

function transfer() {
  const buffer = new ArrayBuffer(12);
  const data = new DataView(buffer, 2, 8);
  const bytes = new Uint8Array(buffer, 4, 4);
  bytes[0] = 42;
  data.setUint16(4, 0xabcd);
  const out = structuredClone({ buffer, data, bytes }, { transfer: [buffer] });
  out.bytes[0] = 19;
  const shared = out.bytes.buffer === out.buffer && out.data.buffer === out.buffer;
  return buffer.byteLength + " " + bytes.length + " " + shared + " " + out.data.getUint8(2) + " " + out.bytes[3];
}

function paint() {
  const canvas = new OffscreenCanvas(4, 4);
  const ctx = canvas.getContext("2d");
  if (!ctx) return "No 2D context";
  ctx.fillStyle = "rgb(10, 20, 30)";
  ctx.fillRect(1, 1, 2, 2);
  ctx.clearRect(2, 2, 1, 1);
  const pixels = ctx.getImageData(0, 0, 4, 4).data;
  return pixels[20] + " " + pixels[21] + " " + pixels[22] + " " + pixels[23] + " / " + pixels[3] + " " + pixels[43];
}

function requestResult<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

function committed(tx: IDBTransaction): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error);
  });
}

async function database() {
  const name = "skathi-mini-probe-" + performance.now() + "-" + runs.value;
  const open = indexedDB.open(name, 1);
  open.onupgradeneeded = () => {
    open.result.createObjectStore("colors");
  };
  const db = await requestResult(open);
  const writer = db.transaction("colors", "readwrite");
  const source = { color: "mint", value: 81 };
  writer.objectStore("colors").put(source, 7);
  source.value = 0;
  await committed(writer);
  const reader = db.transaction("colors", "readonly");
  const done = committed(reader);
  const item = (await requestResult(reader.objectStore("colors").get(7))) as { color: string; value: number };
  await done;
  db.close();
  await requestResult(indexedDB.deleteDatabase(name));
  return item.color + " " + item.value + " / " + source.value;
}

interface Test {
  name: string;
  read: () => string | Promise<string>;
}
const tests: Test[] = [
  { name: "Offline audio", read: offline },
  { name: "WGSL compute", read: compute },
  { name: "Buffer aliases", read: aliases },
  { name: "Buffer transfer", read: transfer },
  { name: "Canvas 2D", read: paint },
  { name: "IndexedDB", read: database },
];
const runs = ref(0);
const heading = ref("Output");
const result = ref("Select a test");
async function run(test: Test) {
  const seq = ++runs.value;
  heading.value = test.name + " / " + seq;
  result.value = "Running";
  try {
    const value = await test.read();
    if (runs.value === seq) result.value = value;
  } catch (e) {
    if (runs.value === seq) result.value = "Error " + String(e);
  }
}
</script>

<template>
  <main>
    <h1>Web API Lab</h1>
    <section>
      <span>{{ heading }}</span>
      <strong>{{ result }}</strong>
    </section>
    <button v-for="test in tests" @click="run(test)">{{ test.name }}</button>
  </main>
</template>

<style>
main {
  display: flex;
  flex-direction: column;
  gap: 12px;
  height: 100%;
  padding: 28px;
  background: #101a25;
  color: #f2f6f7;
  font-size: 15px;
}
h1 {
  margin: 0;
  font-size: 32px;
  font-weight: 650;
}
section {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 16px;
  background: #173736;
  border-radius: 12px;
  margin-bottom: 12px;
}
span {
  color: #8ce5ce;
  font-size: 13px;
}
strong {
  font-size: 16px;
}
button {
  height: 46px;
  border-radius: 8px;
  color: #ecf4fd;
  background: #203046;
}
button:hover {
  background: #294669;
}
</style>
